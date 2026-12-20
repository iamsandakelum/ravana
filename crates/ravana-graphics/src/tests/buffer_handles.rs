//! Buffer handles named at the game's view writes, on the card: a buffer's
//! shader view read through a format, written into two slots and copied
//! into a third, names one handle, whose view in a view heap's region is
//! the one its slot's card side shows, the view a list reads; the handle
//! goes once the last slot naming it is rewritten, then shows its kind's
//! null; a view read raw names a handle too, made again in place when the
//! memory table's answers move over its buffer, before a submission, and
//! when its copy gives way; slots holding textures and buffers at once,
//! copied over each other, each name the handle of their own kind.

use std::ffi::c_void;
use std::sync::{Arc, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12DescriptorHeap,
};

use super::copy_slots::{pattern, title_texture};
use super::levels::{release, view_heap};
use super::table_lists::buffer;
use crate::descriptor::VIEWS;
use crate::descriptor::buffer_handles::{self, Buffers, TESTED, Tested};
use crate::descriptor::handles::{Class, Layout, Null, Registry};
use crate::descriptor::heap::{DescriptorHeap, heap_of};
use crate::descriptor::image_handles::{self, Images};
use crate::descriptor::pc::{self, Held, PcHeap, make_null};
use crate::descriptor::record::{self, Kind, kind_word};
use crate::descriptor::write::{constant, shader_resource};
use crate::host::Host;
use crate::object::Object;
use crate::resource::copies::{Ask, copy_of};

/// A buffer, as a description's dimension.
const BUFFER: u32 = 1;

/// D3D12's default component mapping.
const IDENTITY_MAPPING: u32 = 0x1688;

/// The bytes of the tests' buffers, as [`buffer`] makes them.
const BYTES: usize = 8192;

/// A test's registry of handles, its views copied into a view heap's
/// region, slots on this thread naming buffer handles, and image handles
/// too where asked, with it until it goes.
struct Named {
    /// The registry.
    registry: &'static Arc<Registry<Held>>,
    /// The processor handle of the region it sends views to.
    region: usize,
}

impl Named {
    /// A registry of `handles` on `host`'s card at the region of `card`,
    /// slots on this thread naming buffer handles with it, and image
    /// handles where `images`; none where the heap keeps no region or the
    /// card refuses the registry's heap.
    fn on(host: &Host, card: &PcHeap, handles: u32, images: bool) -> Option<Self> {
        let layout = card.handles()?;
        let ours = Layout {
            base: layout.base,
            handles,
        };
        let made = Registry::on_card(host.device(), ours, pc::let_go)?;
        let registry: &'static Arc<Registry<Held>> = Box::leak(Box::new(Arc::new(made)));
        let region = card.cpu(layout.base).ptr;
        assert!(registry.attach(region));
        TESTED.set(Tested::With(Buffers::of(registry)));
        if images {
            image_handles::TESTED.set(image_handles::Tested::With(Images::of(registry)));
        }
        Some(Self { registry, region })
    }
}

impl Drop for Named {
    /// Names slots on this thread as the switches say again, and sends the
    /// region nothing more.
    fn drop(&mut self) {
        TESTED.set(Tested::Switch);
        image_handles::TESTED.set(image_handles::Tested::Switch);
        self.registry.detach(self.region);
    }
}

/// The eight words of the view slot at `at`.
fn words(at: usize) -> [u32; 8] {
    unsafe { std::ptr::with_exposed_provenance::<[u32; 8]>(at).read_unaligned() }
}

/// The number of the buffer handle a slot's `words` name.
fn number_in(words: &[u32; 8]) -> Option<u32> {
    match record::kind_of(words[record::KIND_DWORD])? {
        (Kind::ByHandle, number) => Some(number),
        _ => None,
    }
}

/// The bytes of the view at `at` on `host`'s card.
fn view_bytes(host: &Host, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> Vec<u8> {
    let size = unsafe {
        host.device()
            .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
    };
    let start = std::ptr::with_exposed_provenance::<u8>(at.ptr);
    unsafe { std::slice::from_raw_parts(start, usize::try_from(size).unwrap()) }.to_vec()
}

/// The bytes of the view slot `slot` of `card` shows.
fn slot_view(host: &Host, card: &PcHeap, slot: u32) -> Vec<u8> {
    view_bytes(host, card.cpu(slot))
}

/// The bytes of the view handle `number` shows in `card`'s region.
fn handle_view(host: &Host, card: &PcHeap, number: u32) -> Vec<u8> {
    slot_view(host, card, card.handles().unwrap().base + number)
}

/// The bytes of the null of kind `null` on `host`'s card.
fn null_view(host: &Host, null: Null) -> Vec<u8> {
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: 1,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
        NodeMask: 0,
    };
    let device = host.device();
    let own: ID3D12DescriptorHeap =
        unsafe { device.CreateDescriptorHeap(&raw const description) }.unwrap();
    let at = unsafe { own.GetCPUDescriptorHandleForHeapStart() };
    make_null(device, at, null);
    view_bytes(host, at)
}

/// The description of a shader view of a buffer, the PC's layout: `format`,
/// `count` elements from the first, raw where `raw`.
fn described(format: u32, count: u32, raw: bool) -> [u32; 10] {
    [
        format,
        BUFFER,
        IDENTITY_MAPPING,
        0,
        0,
        0,
        count,
        0,
        u32::from(raw),
        0,
    ]
}

/// Writes the shader view described by `words` of the buffer object
/// `object` at the slot `at`, as the game's device method does.
fn write_buffer(object: *mut c_void, words: &[u32; 10], at: usize) {
    unsafe { shader_resource(std::ptr::null_mut(), object, words, at) };
}

/// Writes a constant view of 256 bytes at the slot `at`, a view that takes
/// no handle.
fn write_constant(at: usize) {
    let description = [0xE000_0000_u32, 0, 256, 0];
    unsafe { constant(std::ptr::null_mut(), &raw const description, at) };
}

/// The memory of a buffer object of [`BYTES`] bytes and the object.
fn buffer_object() -> (Vec<u8>, *mut c_void) {
    let memory: Vec<u8> = (0..BYTES)
        .map(|at| u8::try_from(at % 251).unwrap())
        .collect();
    let object = buffer(u64::try_from(memory.as_ptr().expose_provenance()).unwrap());
    (memory, object)
}

/// A title view heap of `count` slots with its card side and the host,
/// none where either is missing, the heap let go then.
fn heap_and_host(count: u32) -> Option<(*mut c_void, Arc<PcHeap>, &'static Host)> {
    let views = view_heap(count);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return None;
    };
    let Some(host) = crate::host::host() else {
        drop(card);
        release(views);
        return None;
    };
    Some((views, card, host))
}

/// On the card: a buffer's shader view read through a format, written into
/// two slots and copied by the device's simple copy into a third, names one
/// handle, assigned once, whose view in the region is the one the first
/// slot's card side shows; as the slots are rewritten with views that take
/// none they go one by one, and the last retires the handle, which shows
/// the typed null of floats.
#[test]
fn typed_views_name_one_handle_until_every_slot_lets_go() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some((views, card, host)) = heap_and_host(8) else {
        return;
    };
    let Some(named) = Named::on(host, &card, 8, false) else {
        drop(card);
        release(views);
        return;
    };
    let registry = named.registry;
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let slot = |at: u32| title.handle(at).unwrap();
    let (memory, object) = buffer_object();
    let floats = described(41, 64, false);
    write_buffer(object, &floats, slot(1));
    let number = number_in(&words(slot(1))).unwrap();
    let handle = registry.named_by(slot(1)).unwrap();
    assert_eq!(handle.number, number);
    assert_eq!(registry.counts().assigned, 1);
    assert_eq!(handle_view(host, &card, number), slot_view(host, &card, 1));
    assert_ne!(
        handle_view(host, &card, number),
        null_view(host, Null::PLAIN)
    );
    write_buffer(object, &floats, slot(2));
    assert_eq!(number_in(&words(slot(2))), Some(number));
    unsafe { crate::descriptor::copy::simple(std::ptr::null_mut(), 1, slot(3), slot(1), VIEWS) };
    assert_eq!(words(slot(3)), words(slot(1)));
    assert_eq!(registry.named_by(slot(3)), Some(handle));
    assert_eq!(registry.count_of(number), 3);
    write_constant(slot(1));
    write_constant(slot(2));
    assert_eq!(registry.count_of(number), 1);
    assert_eq!(registry.counts().retired, 0);
    write_constant(slot(3));
    let counts = registry.counts();
    assert_eq!((counts.retired, counts.live), (1, 0));
    let null = Null {
        unordered: false,
        dimension: BUFFER,
        class: Class::Float,
        raw: false,
    };
    assert_eq!(handle_view(host, &card, number), null_view(host, null));
    drop(named);
    drop(card);
    release(views);
    assert_eq!(super::copy_slots::release(object), 0);
    drop(memory);
}

/// On the card: a buffer's shader view read raw names a handle whose view
/// is its slot's card side's; the memory table's answers moving over its
/// buffer make the view again in place at the next look before a
/// submission, and so does its copy giving way, the view the same; a region
/// of one handle refuses a second buffer's view, its slot keeping the kind
/// of a buffer not exact.
#[test]
fn raw_views_are_made_again_as_their_memory_moves() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some((views, card, host)) = heap_and_host(8) else {
        return;
    };
    let Some(named) = Named::on(host, &card, 1, false) else {
        drop(card);
        release(views);
        return;
    };
    let registry = named.registry;
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let slot = |at: u32| title.handle(at).unwrap();
    let (memory, object) = buffer_object();
    let (other_memory, other) = buffer_object();
    let raw = described(39, u32::try_from(BYTES / 4).unwrap(), true);
    write_buffer(object, &raw, slot(1));
    let number = number_in(&words(slot(1))).unwrap();
    assert_eq!(handle_view(host, &card, number), slot_view(host, &card, 1));
    buffer_handles::keep(host);
    let repointed = registry.counts().repointed;
    let start = u64::try_from(memory.as_ptr().expose_provenance()).unwrap();
    crate::memory::table::answers_moved_over(start + 64, 16);
    buffer_handles::keep(host);
    let moved = registry.counts().repointed;
    assert!(moved > repointed);
    assert_eq!(handle_view(host, &card, number), slot_view(host, &card, 1));
    pc::remake_holding_memory(host, |copy| copy.range().0 == start);
    assert!(registry.counts().repointed > moved);
    assert_eq!(handle_view(host, &card, number), slot_view(host, &card, 1));
    write_buffer(other, &raw, slot(2));
    assert_eq!(
        words(slot(2))[record::KIND_DWORD],
        kind_word(Kind::Inexact, 0)
    );
    assert_eq!(registry.counts().refused, 1);
    write_constant(slot(1));
    write_constant(slot(2));
    drop(named);
    drop(card);
    release(views);
    for made in [object, other] {
        assert_eq!(super::copy_slots::release(made), 0);
    }
    drop((memory, other_memory));
}

/// On the card, with image handles named too: a texture's view and a
/// buffer's in two slots, copied together into two more, name an image
/// handle and a buffer handle each; the buffer's slot copied over the
/// texture's lets go of the image handle and names the buffer handle, and
/// a texture's view written over a buffer's slot the other way round.
#[test]
fn textures_and_buffers_name_handles_of_their_own_kind() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some((views, card, host)) = heap_and_host(8) else {
        return;
    };
    let Some(named) = Named::on(host, &card, 8, true) else {
        drop(card);
        release(views);
        return;
    };
    let registry = named.registry;
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let slot = |at: u32| title.handle(at).unwrap();
    let (texels, texture) = title_texture(&pattern(31));
    assert!(unsafe { copy_of(texture.expose_provenance(), Ask::Make) }.is_some());
    let (memory, object) = buffer_object();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), slot(1)) };
    write_buffer(object, &described(41, 64, false), slot(2));
    let image = registry.named_by(slot(1)).unwrap();
    let buffer_handle = registry.named_by(slot(2)).unwrap();
    assert_ne!(image.number, buffer_handle.number);
    assert_eq!(
        record::kind_of(words(slot(1))[record::KIND_DWORD]).map(|(kind, _)| kind),
        Some(Kind::Image)
    );
    unsafe { crate::descriptor::copy::simple(std::ptr::null_mut(), 2, slot(3), slot(1), VIEWS) };
    assert_eq!(registry.named_by(slot(3)), Some(image));
    assert_eq!(registry.named_by(slot(4)), Some(buffer_handle));
    unsafe { crate::descriptor::copy::simple(std::ptr::null_mut(), 1, slot(3), slot(2), VIEWS) };
    assert_eq!(registry.named_by(slot(3)), Some(buffer_handle));
    assert_eq!(registry.count_of(image.number), 1);
    assert_eq!(registry.count_of(buffer_handle.number), 3);
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), slot(4)) };
    assert_eq!(registry.named_by(slot(4)), Some(image));
    assert_eq!(registry.count_of(buffer_handle.number), 2);
    assert_eq!(
        handle_view(host, &card, buffer_handle.number),
        slot_view(host, &card, 2)
    );
    for at in 1..5 {
        write_constant(slot(at));
    }
    assert_eq!(registry.counts().live, 0);
    drop(named);
    drop(card);
    release(views);
    assert_eq!(super::copy_slots::release(object), 0);
    assert_eq!(super::copy_slots::release(texture), 0);
    drop((memory, texels));
}

/// The writes a bench's round times.
const BENCH_WRITES: u32 = 200_000;

/// The rounds of each way.
const BENCH_ROUNDS: u32 = 15;

/// The median of `times`.
fn median(mut times: Vec<f64>) -> f64 {
    times.sort_unstable_by(f64::total_cmp);
    times[times.len() / 2]
}

/// A bench, with `--ignored --nocapture` in release, on the card: one
/// thread writes [`BENCH_WRITES`] shader views of 16 buffer objects read
/// through a format into 4,096 slots, without buffer handles and with
/// them standing, rounds of each way alternating, and the median of
/// [`BENCH_ROUNDS`] rounds a write is told; then a view never seen, of
/// another count each time, written into one slot, its handle assigned,
/// its view made over the object's copy and let go as the slot is written
/// again.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its times")]
fn buffer_view_writes_bench() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(_host) = crate::host::host() else {
        return;
    };
    let layout = Layout {
        base: 900_000,
        handles: 4_096,
    };
    let registry: &'static Arc<Registry<Held>> =
        Box::leak(Box::new(Arc::new(Registry::new(layout, pc::let_go))));
    let buffers = Buffers::of(registry);
    let objects: Vec<(Vec<u8>, *mut c_void)> = (0..16).map(|_| buffer_object()).collect();
    let mut slots = vec![[0_u32; 8]; 4_096];
    let base = slots.as_mut_ptr().expose_provenance();
    let view = described(41, 64, false);
    let write = |number: u32, view: &[u32; 10]| {
        let slot = usize::try_from(number % 4_096).unwrap();
        let object = objects[usize::try_from(number % 16).unwrap()].1;
        write_buffer(object, view, base + 32 * slot);
    };
    let mut taken = [Vec::new(), Vec::new()];
    for round in 0..2 * BENCH_ROUNDS {
        let named = round % 2 == 1;
        TESTED.set(if named {
            Tested::With(buffers)
        } else {
            Tested::Off
        });
        let began = std::time::Instant::now();
        for number in 0..BENCH_WRITES {
            write(number, &view);
        }
        let nanos = began.elapsed().as_secs_f64() * 1e9 / f64::from(BENCH_WRITES);
        taken[usize::from(named)].push(nanos);
    }
    let [off, on] = taken.map(median);
    TESTED.set(Tested::With(buffers));
    let mut fresh = Vec::new();
    for _ in 0..BENCH_ROUNDS {
        let began = std::time::Instant::now();
        for count in 1..=1_024 {
            write_buffer(objects[0].1, &described(41, count, false), base);
        }
        fresh.push(began.elapsed().as_secs_f64() * 1e9 / 1_024.0);
    }
    TESTED.set(Tested::Switch);
    let fresh = median(fresh);
    println!(
        "typed buffer views written, one thread: {off:.1} ns a write without handles, {on:.1} ns with their handles standing, {:+.1} ns; {fresh:.0} ns a view never seen, its handle assigned, its view made and let go",
        on - off
    );
    drop(slots);
    for (memory, object) in objects {
        assert_eq!(super::copy_slots::release(object), 0);
        drop(memory);
    }
}
