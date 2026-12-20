//! Image handles named at the game's view writes, on the card: a texture's
//! shader view written, copied and filled names one handle, whose view in
//! a view heap's region is the one its slot's card side shows; the handle
//! goes once the last slot naming it is rewritten, given back to the pool
//! or its heap goes, then shows its kind's null; a full region leaves a
//! slot the kind of none; a round finds a slot copied as bytes naming a
//! handle retired since and writes its word again; a token's texture
//! exchanged repoints its handle in place; a handle assigned as its slot is
//! rewritten with a view of a texture placed elsewhere shows the old view
//! until its own copy is on the card. A bench times a texture view's
//! write with handles and without.

use std::ffi::c_void;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12DescriptorHeap,
};

use super::copy_slots::{pattern, title_texture};
use super::events::{copy_at, in_memory, landed, serve, texture_words, view_of};
use super::levels::{placed_gone, release, view_heap};
use super::rounds::heap;
use super::tokens::{description, drain, image, range, read};
use crate::descriptor::VIEWS;
use crate::descriptor::handles::{Class, Handle, Layout, Null, Reading, Registry};
use crate::descriptor::heap::{DescriptorHeap, heap_of};
use crate::descriptor::image_handles::{Images, TESTED, Tested};
use crate::descriptor::pc::{self, Held, PcHeap, make_null};
use crate::descriptor::record::{self, Kind, kind_word};
use crate::descriptor::shader_words::ImageFields;
use crate::descriptor::write::{constant, placed_resource, shader_resource};
use crate::draw::heap_pass::forget_heap;
use crate::host::Host;
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, PcTexture, copy_of};
use crate::resource::tokens;

/// A test's registry of handles, its views copied into a view heap's
/// region, slots on this thread named with it until it goes.
pub(super) struct Named {
    /// The registry.
    pub(super) registry: &'static Arc<Registry<Held>>,
    /// The processor handle of the region it sends views to.
    region: usize,
}

impl Named {
    /// A registry of `handles` on `host`'s card at the region of `card`,
    /// slots on this thread named with it; none where the heap keeps no
    /// region or the card refuses the registry's heap.
    pub(super) fn on(host: &Host, card: &PcHeap, handles: u32) -> Option<Self> {
        let layout = card.handles()?;
        let ours = Layout {
            base: layout.base,
            handles,
        };
        let made = Registry::on_card(host.device(), ours, pc::let_go)?;
        let registry: &'static Arc<Registry<Held>> = Box::leak(Box::new(Arc::new(made)));
        let region = card.cpu(layout.base).ptr;
        assert!(registry.attach(region));
        TESTED.set(Tested::With(Images::of(registry)));
        Some(Self { registry, region })
    }
}

impl Drop for Named {
    /// Names slots on this thread as the switch says again, and sends the
    /// region nothing more.
    fn drop(&mut self) {
        TESTED.set(Tested::Switch);
        self.registry.detach(self.region);
    }
}

/// The eight words of the view slot at `at`.
pub(super) fn words(at: usize) -> [u32; 8] {
    unsafe { std::ptr::with_exposed_provenance::<[u32; 8]>(at).read_unaligned() }
}

/// The handle a slot's `words` name.
pub(super) fn named_in(words: &[u32; 8]) -> Option<Handle> {
    let (Kind::Image, number) = record::kind_of(words[record::KIND_DWORD])? else {
        return None;
    };
    let fields = ImageFields::of([words[4], words[5], words[6], words[7]]);
    Some(Handle {
        number,
        generation: u16::try_from(fields.generation).ok()?,
    })
}

/// The bytes of a view on `host`'s card.
fn view_size(host: &Host) -> usize {
    let size = unsafe {
        host.device()
            .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
    };
    usize::try_from(size).unwrap()
}

/// The bytes of the view at `at` on `host`'s card.
fn view_bytes(host: &Host, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> Vec<u8> {
    let start = std::ptr::with_exposed_provenance::<u8>(at.ptr);
    unsafe { std::slice::from_raw_parts(start, view_size(host)) }.to_vec()
}

/// The bytes of the view slot `slot` of `card` shows.
fn slot_view(host: &Host, card: &PcHeap, slot: u32) -> Vec<u8> {
    view_bytes(host, card.cpu(slot))
}

/// The bytes of the view handle `handle` shows in `card`'s region.
pub(super) fn handle_view(host: &Host, card: &PcHeap, handle: Handle) -> Vec<u8> {
    slot_view(host, card, card.handles().unwrap().base + handle.number)
}

/// The bytes of the null of kind `null` on `host`'s card.
pub(super) fn null_view(host: &Host, null: Null) -> Vec<u8> {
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

/// Whether `handle`'s view keeps `texture` alive, the only handle of
/// `registry` whose view does.
pub(super) fn shows(registry: &Registry<Held>, handle: Handle, texture: &Arc<PcTexture>) -> bool {
    registry.shown_where(|held| matches!(held, Held::Texture(shown) if Arc::ptr_eq(shown, texture)))
        == [handle]
}

/// A title texture holding the test pattern `seed` makes, with its copy
/// made: its memory and its object.
pub(super) fn copied_texture(seed: u8) -> (Vec<u8>, *mut c_void) {
    let (memory, texture) = title_texture(&pattern(seed));
    assert!(unsafe { copy_of(texture.expose_provenance(), Ask::Make) }.is_some());
    (memory, texture)
}

/// Writes the undescribed shader view of the texture object `texture` at
/// the slot `at`, as the game's device method does.
pub(super) fn write_texture(texture: *mut c_void, at: usize) {
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), at) };
}

/// Writes a constant view of 256 bytes at the slot `at`, a view that takes
/// no handle.
pub(super) fn write_constant(at: usize) {
    let description = [0xE000_0000_u32, 0, 256, 0];
    unsafe { constant(std::ptr::null_mut(), &raw const description, at) };
}

/// Gives the view slot at `at` back to the game's pool as its free does,
/// the pool's link over its first word, held back until no list in flight
/// may read it and given back on `host`: whether it was.
fn freed_and_given_back(host: &Host, at: usize) -> bool {
    use crate::descriptor::freed;
    freed::tests::cleared();
    crate::resource::events::placing::TESTED.store(0, Ordering::Relaxed);
    freed::WAIT_TESTED.set(Some(true));
    freed::FRAMES_TESTED.store(10, Ordering::Relaxed);
    unsafe { std::ptr::with_exposed_provenance_mut::<u32>(at).write(0x0001_2345) };
    freed::freeing(at);
    freed::FRAMES_TESTED.store(13, Ordering::Relaxed);
    let mut given = None;
    for _ in 0..64 {
        freed::give_back();
        given = freed::tests::handed_out();
        if given.is_some() || host.run_now(&[]).is_err() {
            break;
        }
    }
    freed::FRAMES_TESTED.store(0, Ordering::Relaxed);
    freed::WAIT_TESTED.set(None);
    freed::tests::cleared();
    given == Some(at)
}

/// On the card: a texture's shader view written into two slots, copied by
/// the device's simple copy into a third and filled as bytes into a table
/// of a heap of its own names one handle, assigned once, whose view in the
/// region is the one the first slot's card side shows; as the table's heap
/// goes, a slot is given back to the pool, its kind word then of none, and
/// the last two are rewritten with views that take none, the slots naming
/// it go one by one; then it is retired and shows its kind's null.
#[test]
fn texture_views_name_one_handle_until_every_slot_lets_go() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(8);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(named) = Named::on(host, &card, 8) else {
        drop(card);
        release(views);
        return;
    };
    let registry = named.registry;
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let slot = |at: u32| title.handle(at).unwrap();
    let (memory, texture) = copied_texture(11);
    write_texture(texture, slot(1));
    let handle = named_in(&words(slot(1))).unwrap();
    assert_eq!(registry.named_by(slot(1)), Some(handle));
    assert_eq!(registry.counts().assigned, 1);
    assert_eq!(handle_view(host, &card, handle), slot_view(host, &card, 1));
    write_texture(texture, slot(2));
    assert_eq!(named_in(&words(slot(2))), Some(handle));
    unsafe { crate::descriptor::copy::simple(std::ptr::null_mut(), 1, slot(3), slot(1), VIEWS) };
    assert_eq!(words(slot(3)), words(slot(1)));
    assert_eq!(registry.named_by(slot(3)), Some(handle));
    let tables = view_heap(4);
    let table = unsafe { Object::<DescriptorHeap>::state(tables) };
    for at in 0..2 {
        let to = std::ptr::with_exposed_provenance_mut::<[u32; 8]>(table.handle(at).unwrap());
        unsafe { to.write_unaligned(words(slot(1))) };
    }
    let mut layout = [0_u8; 16];
    layout[8] = 2;
    let laid = u64::try_from(layout.as_ptr().expose_provenance()).unwrap();
    crate::descriptor::fills::filled(u64::try_from(table.start()).unwrap(), laid);
    assert_eq!(registry.named_by(table.handle(1).unwrap()), Some(handle));
    assert_eq!(registry.count_of(handle.number), 5);
    release(tables);
    assert_eq!(registry.count_of(handle.number), 3);
    assert!(freed_and_given_back(host, slot(2)));
    assert_eq!(registry.named_by(slot(2)), None);
    assert_eq!(words(slot(2))[record::KIND_DWORD], kind_word(Kind::None, 0));
    assert_eq!(registry.count_of(handle.number), 2);
    let retired = registry.counts().retired;
    write_constant(slot(1));
    assert_eq!(registry.named_by(slot(1)), None);
    assert_eq!(registry.counts().retired, retired);
    write_constant(slot(3));
    let counts = registry.counts();
    assert_eq!((counts.retired, counts.live), (retired + 1, 0));
    let null = Null {
        unordered: false,
        dimension: 4,
        class: Class::Float,
        raw: false,
    };
    assert_eq!(handle_view(host, &card, handle), null_view(host, null));
    drop(named);
    drop(card);
    release(views);
    assert_eq!(super::copy_slots::release(texture), 0);
    drop(memory);
}

/// On the card, with a region of one handle: a second texture's view finds
/// every handle taken, its slot's kind word of none and its fields zero,
/// counted refused; once the first slot is rewritten its handle is retired,
/// and the second view takes it at its next generation.
#[test]
fn a_full_region_leaves_the_kind_of_none() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(named) = Named::on(host, &card, 1) else {
        drop(card);
        release(views);
        return;
    };
    let registry = named.registry;
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let slot = |at: u32| title.handle(at).unwrap();
    let (first_memory, first) = copied_texture(21);
    let (second_memory, second) = copied_texture(22);
    write_texture(first, slot(1));
    let taken = named_in(&words(slot(1))).unwrap();
    assert_eq!(
        taken,
        Handle {
            number: 0,
            generation: 1
        }
    );
    write_texture(second, slot(2));
    let refused = words(slot(2));
    assert_eq!(refused[record::KIND_DWORD], kind_word(Kind::None, 0));
    assert_eq!(refused[4..], [0; 4]);
    assert_eq!(registry.named_by(slot(2)), None);
    assert_eq!(registry.counts().refused, 1);
    write_constant(slot(1));
    write_texture(second, slot(2));
    assert_eq!(
        named_in(&words(slot(2))),
        Some(Handle {
            number: 0,
            generation: 2
        })
    );
    assert_eq!(
        handle_view(
            host,
            &card,
            Handle {
                number: 0,
                generation: 2
            }
        ),
        slot_view(host, &card, 2)
    );
    drop(named);
    drop(card);
    release(views);
    for texture in [first, second] {
        assert_eq!(super::copy_slots::release(texture), 0);
    }
    drop((first_memory, second_memory));
}

/// On the card, in a heap placed in memory of the test's own: a texture's
/// record copied as bytes, its kind word naming the handle of the slot it
/// came from, which is then rewritten, so the handle is retired and its
/// number taken by another texture's view at its next generation; a round
/// finds the copied slot's record new, names it with a handle assigned to
/// its record now and writes its word again, the handle's view the one the
/// slot's card side shows; the other texture's slot keeps its word.
#[test]
fn rounds_write_again_a_word_naming_a_handle_retired_since() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let _calm = crate::descriptor::aside::hold_off();
    let mut memory = vec![0_u64; 8 * 4];
    let at = memory.as_mut_ptr().expose_provenance();
    let (made, views) = heap(VIEWS, 8, 1, (u64::try_from(at).unwrap(), 8 * 32));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    assert!(title.placed());
    let Some(card) = title.card_side() else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(named) = Named::on(host, &card, 8) else {
        drop(card);
        release(views);
        return;
    };
    let registry = named.registry;
    let slot = |at: u32| title.handle(at).unwrap();
    let (first_memory, first) = copied_texture(31);
    let (second_memory, second) = copied_texture(32);
    write_texture(first, slot(1));
    let stale = named_in(&words(slot(1))).unwrap();
    let copied = words(slot(1));
    let to = std::ptr::with_exposed_provenance_mut::<[u32; 8]>(slot(5));
    unsafe { to.write_unaligned(copied) };
    write_constant(slot(1));
    write_texture(second, slot(3));
    let other = named_in(&words(slot(3))).unwrap();
    assert_eq!(
        other,
        Handle {
            number: stale.number,
            generation: stale.generation + 1
        }
    );
    assert_eq!(named_in(&words(slot(5))), Some(stale));
    crate::descriptor::round::round(host);
    let found = named_in(&words(slot(5))).unwrap();
    assert_ne!(found.number, stale.number);
    assert_eq!(registry.named_by(slot(5)), Some(found));
    assert_eq!(words(slot(5))[..3], copied[..3]);
    let key = crate::descriptor::handles::key(copied[1], copied[2]);
    assert_eq!(registry.find(key), Some(found));
    assert_eq!(handle_view(host, &card, found), slot_view(host, &card, 5));
    assert_eq!(named_in(&words(slot(3))), Some(other));
    assert_eq!(registry.named_by(slot(3)), Some(other));
    drop(named);
    drop(card);
    forget_heap(title);
    assert_eq!(super::rounds::release(views), 0);
    for texture in [first, second] {
        assert_eq!(super::copy_slots::release(texture), 0);
    }
    drop((first_memory, second_memory, memory));
}

/// Writes the title's shader view of `token`'s texture, of the test
/// description from level 0, at the slot `at`, as the game writes a
/// streamed texture's view.
fn write_token(token: u64, at: usize) {
    let mut view = [0_u32; 16];
    view[..6].copy_from_slice(&[28, 4, 0x1688, 0, 0, u32::MAX]);
    view[10] = u32::try_from(token & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(token >> 32).unwrap();
    let words = description();
    unsafe { placed_resource(std::ptr::null_mut(), &raw const words, &raw const view, at) };
}

/// On the card: the view of a token's texture names a handle showing the
/// token's texture, as the slot's card side does; once the game takes a
/// level off and a drain sends the token's new texture, the settle that
/// makes the token's slots again makes the handle's view again in place,
/// a repoint, with a list live meanwhile: the slot's word as it was, the
/// handle showing the new texture as the slot's card side does.
#[test]
fn a_token_s_exchange_repoints_its_handle_in_place() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(named) = Named::on(host, &card, 8) else {
        drop(card);
        release(views);
        return;
    };
    let registry = named.registry;
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let at = title.handle(1).unwrap();
    let layer = tokens::layer();
    let token = layer.hand_out(&range(tokens::Kind::InPlace, 0));
    read(layer, token, 0, &image());
    layer.issued(token);
    drain(layer, host);
    let first = Arc::clone(layer.shown(token).unwrap().levels.made().unwrap());
    write_token(token, at);
    let handle = named_in(&words(at)).unwrap();
    assert!(shows(registry, handle, &first));
    assert_eq!(handle_view(host, &card, handle), slot_view(host, &card, 1));
    let mut reading = Reading::default();
    registry.begin(&mut reading);
    let repointed = registry.counts().repointed;
    layer.set_levels(token, 1);
    layer.issued(token);
    drain(layer, host);
    tokens::settle(host);
    crate::descriptor::waits::release();
    let second = Arc::clone(layer.shown(token).unwrap().levels.made().unwrap());
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(named_in(&words(at)), Some(handle));
    assert!(shows(registry, handle, &second));
    assert_eq!(registry.counts().repointed, repointed + 1);
    assert_eq!(handle_view(host, &card, handle), slot_view(host, &card, 1));
    reading.end();
    layer.release(token);
    drop((first, second));
    drop(named);
    drop(card);
    release(views);
}

/// On the card, with placed views served at their events: a slot showing
/// one placed texture is rewritten with a view of another of the same
/// description placed elsewhere, whose copy is not made yet; the handle
/// assigned shows the view the slot's handle showed, keeping its copy
/// alive, and goes on showing it as the new copy is made and while its
/// upload is not on the card, then shows the new copy, as the slot's card
/// side does.
#[test]
fn a_handle_keeps_its_slot_s_old_view_until_its_copy_is_on_the_card() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    crate::resource::events::TESTED.set(true);
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(named) = Named::on(host, &card, 8) else {
        drop(card);
        release(views);
        return;
    };
    let registry = named.registry;
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let at = title.handle(1).unwrap();
    let words_of = texture_words(256, 256);
    let (first_memory, first_at) = in_memory(&words_of);
    let (second_memory, second_at) = in_memory(&words_of);
    let write = |address: u64| {
        let view = view_of(address, 0);
        let null = std::ptr::null_mut();
        unsafe { placed_resource(null, &raw const words_of, &raw const view, at) };
    };
    let made_late = |address: u64| {
        let object = crate::resource::placed::placed_texture(address, &words_of).unwrap();
        crate::descriptor::waits::made(object);
        crate::descriptor::waits::release();
    };
    write(first_at);
    let first = named_in(&words(at)).unwrap();
    serve(host);
    let first_copy = copy_at(first_at, &words_of);
    landed(host, &first_copy);
    made_late(first_at);
    assert!(shows(registry, first, &first_copy));
    assert_eq!(handle_view(host, &card, first), slot_view(host, &card, 1));
    let old_view = handle_view(host, &card, first);
    write(second_at);
    let second = named_in(&words(at)).unwrap();
    assert_ne!(second.number, first.number);
    assert!(shows(registry, second, &first_copy));
    assert_eq!(handle_view(host, &card, second), old_view);
    serve(host);
    let second_copy = copy_at(second_at, &words_of);
    made_late(second_at);
    assert!(shows(registry, second, &first_copy));
    assert_eq!(handle_view(host, &card, second), old_view);
    landed(host, &second_copy);
    assert!(shows(registry, second, &second_copy));
    assert_eq!(handle_view(host, &card, second), slot_view(host, &card, 1));
    assert_ne!(handle_view(host, &card, second), old_view);
    crate::resource::events::TESTED.set(false);
    drop((first_copy, second_copy));
    drop(named);
    drop(card);
    forget_heap(title);
    release(views);
    placed_gone(first_at, &words_of);
    placed_gone(second_at, &words_of);
    drop((first_memory, second_memory));
}

/// The writes of each round of the bench.
const BENCH_WRITES: u32 = 200_000;

/// The rounds of each way.
const BENCH_ROUNDS: u32 = 15;

/// The median of `times`.
fn median(mut times: Vec<f64>) -> f64 {
    times.sort_unstable_by(f64::total_cmp);
    times[times.len() / 2]
}

/// A bench, with `--ignored --nocapture` in release, on the card: one
/// thread writes [`BENCH_WRITES`] described shader views of 16 textures
/// through the device's method into 4,096 slots of memory of its own,
/// without handles and with their handles standing in turn,
/// [`BENCH_ROUNDS`] rounds each, and then views of one texture at 1,024
/// clamps into one slot, each one's handle assigned, its view made and let
/// go; it tells the nanoseconds a write took at the median round of each.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its times")]
fn texture_view_writes_bench() {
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
    let images = Images::of(registry);
    let textures: Vec<(Vec<u8>, *mut c_void)> =
        (0..16).map(|seed| copied_texture(40 + seed)).collect();
    let mut slots = vec![[0_u32; 8]; 4_096];
    let base = slots.as_mut_ptr().expose_provenance();
    let mut view = [0_u32; 10];
    view[..6].copy_from_slice(&[28, 4, 0x1688, 0, 0, u32::MAX]);
    let write = |number: u32, described: &[u32; 10]| {
        let slot = usize::try_from(number % 4_096).unwrap();
        let texture = textures[usize::try_from(number % 16).unwrap()].1;
        unsafe { shader_resource(std::ptr::null_mut(), texture, described, base + 32 * slot) };
    };
    let mut taken = [Vec::new(), Vec::new()];
    for round in 0..2 * BENCH_ROUNDS {
        let named = round % 2 == 1;
        TESTED.set(if named {
            Tested::With(images)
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
    TESTED.set(Tested::With(images));
    let mut fresh = Vec::new();
    for _ in 0..BENCH_ROUNDS {
        let began = std::time::Instant::now();
        for clamp in 0..1_024_u16 {
            let mut clamped = view;
            clamped[7] = (f32::from(clamp) / 64.0).to_bits();
            let (null, texture) = (std::ptr::null_mut(), textures[0].1);
            unsafe { shader_resource(null, texture, &raw const clamped, base) };
        }
        fresh.push(began.elapsed().as_secs_f64() * 1e9 / 1_024.0);
    }
    TESTED.set(Tested::Switch);
    let fresh = median(fresh);
    println!(
        "texture views written, one thread: {off:.1} ns a write without handles, {on:.1} ns with their handles standing, {:+.1} ns; {fresh:.0} ns a view never seen, its handle assigned, its view made and let go",
        on - off
    );
    drop(slots);
    for (memory, texture) in textures {
        assert_eq!(super::copy_slots::release(texture), 0);
        drop(memory);
    }
}
