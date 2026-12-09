//! Clears of unordered views, list slots 53 and 54. The title names the
//! view twice, as D3D12 does: at a card handle in the shader-visible heap
//! it bound and at a processor handle in a heap of its own, both holding
//! records of the same view. The record at the processor handle is read at
//! the call, as D3D12 reads that descriptor there, the card handle's when
//! the processor handle holds none, each through probed loads, which come
//! back empty where the memory is not there instead of faulting, whatever
//! fault handlers the process has. On the PC list the view is made in a
//! processor-only slot and in a scratch slot of the card side of the view
//! heap the title bound, or else of the heap holding its card handle, that
//! heap bound with the sampler heap the title bound, and the clear names
//! both slots and the copy the view writes; the copy is made written as a
//! dispatch storing through the view makes it. The list's next draw or
//! dispatch binds its own heaps again. The first eight clears recorded are
//! told, with the shape of what they clear.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_GPU_DESCRIPTOR_HANDLE, ID3D12DescriptorHeap, ID3D12Resource,
};

use super::host::HostList;
use super::object::{List, ListState};
use crate::descriptor::heap::{self, DescriptorHeap};
use crate::descriptor::pc;
use crate::descriptor::record::VIEW_TAG;
use crate::descriptor::table;
use crate::descriptor::view::TitleView;
use crate::object::Object;

/// The most rectangles a clear takes from the title.
const MOST_RECTANGLES: usize = 1024;

/// Whether a clear naming handles with no view record was said.
static UNNAMED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a clear with no shader-visible view heap to put its view in
/// was said.
static NO_HEAP_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a clear of a view the PC cannot clear was said.
static UNCLEARED_SAID: AtomicBool = AtomicBool::new(false);

/// How many clears are told, the first ones recorded.
const TOLD: u32 = 8;

/// The clears recorded so far, up to [`TOLD`].
static RECORDED: AtomicU32 = AtomicU32::new(0);

/// What a clear writes: four integers, each channel's low bits, or four
/// floats converted to the view's format.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Values {
    /// `ClearUnorderedAccessViewUint`'s.
    Integers([u32; 4]),
    /// `ClearUnorderedAccessViewFloat`'s.
    Floats([f32; 4]),
}

/// The first `count` rectangles at `rectangles`, at most
/// [`MOST_RECTANGLES`]; none for null, which clears the whole view.
///
/// # Safety
///
/// `rectangles` is null or `count` readable rectangles.
unsafe fn given<'a>(rectangles: *const RECT, count: u32) -> &'a [RECT] {
    if rectangles.is_null() {
        return &[];
    }
    let length = usize::try_from(count).unwrap_or(0).min(MOST_RECTANGLES);
    unsafe { std::slice::from_raw_parts(rectangles, length) }
}

/// The view the record at `handle` names, its three words read by probed
/// loads, each of which comes back empty where its memory is not there
/// rather than faulting, with no fault handler of the process's needed;
/// none for handle 0, memory that cannot be read, a process whose reads
/// are not probed, or no view record.
fn view_record(handle: usize) -> Option<TitleView> {
    if handle == 0 {
        return None;
    }
    let word = |offset: usize| ravana_sys::probe::read_u32(handle.checked_add(offset)?);
    if word(0)? != VIEW_TAG {
        return None;
    }
    table::decode(word(4)?, word(8)?)
}

/// The view the record at `processor` names, else the one at `card`;
/// none when neither holds a record or neither can be read.
pub(crate) fn named(card: usize, processor: usize) -> Option<TitleView> {
    view_record(processor).or_else(|| view_record(card))
}

/// The title heap the clear's card slot is taken from: the view heap the
/// list bound, else the registered heap holding the title's card handle
/// `card`; 0 for none.
fn view_heap(bound: usize, card: usize) -> usize {
    if bound != 0 {
        return bound;
    }
    heap::holding(card, |heap, _| Object::<DescriptorHeap>::address_of(heap)).unwrap_or(0)
}

/// A clear of an unordered view, as a title call, written down with
/// `RAVANA_THIN`: the view read at the call from the title's card handle
/// `card` and processor handle `processor`, then cleared to `values` over
/// `rectangles` on the list's PC side as [`clear_now`] records it. A clear
/// naming no view record is left out and said once.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn clear(
    this: *mut c_void,
    (card, processor): (usize, usize),
    values: Values,
    rectangles: &[RECT],
) {
    let Some(view) = named(card, processor) else {
        if !UNNAMED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", card = format_args!("{card:#x}"), processor = format_args!("{processor:#x}"), "a clear of an unordered view names handles with no view record: it is left out");
        }
        return;
    };
    let cleared = move |this: *mut c_void, rectangles: &[RECT]| {
        unsafe { clear_now(this, (card, &view), values, rectangles) };
    };
    unsafe { crate::list::thin::write_copied(this, rectangles, cleared) };
}

/// [`clear`] applied on the list at `this`: on its PC side, the view made
/// in a staging slot and a scratch slot of the card side of the view heap
/// the title bound, or of the heap holding the title's card handle `card`,
/// that heap bound with the title's sampler heap, and the clear recorded.
/// Nothing without a PC list; a clear with no such heap, or of a view the
/// PC cannot clear, is left out and said once. The card's clock is stamped
/// for the title's clears before the view is made, with card times on.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn clear_now(
    this: *mut c_void,
    (card, view): (usize, &TitleView),
    values: Values,
    rectangles: &[RECT],
) {
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    let ListState { host, heaps, .. } = &mut *fields;
    let Some(pc) = host.as_mut() else {
        return;
    };
    pc.title_call();
    pc.title_write();
    let Some(host) = crate::host::host() else {
        return;
    };
    let views = view_heap(heaps[0], card);
    let title = (views != 0).then(|| {
        let object = std::ptr::with_exposed_provenance::<c_void>(views);
        let title: &'static DescriptorHeap = unsafe { Object::<DescriptorHeap>::state(object) };
        title
    });
    let Some((title, card_side)) = title.and_then(|title| Some((title, title.card_ref()?))) else {
        if !NO_HEAP_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", card = format_args!("{card:#x}"), "a clear of an unordered view has no shader-visible view heap to put its view in: it is left out");
        }
        return;
    };
    let Some(slot) = pc.take_from(card_side, 1, || title.made_card_side()) else {
        crate::descriptor::scratch::note_if_refused("unordered view clears");
        return;
    };
    pc.time_title(crate::output::card_times::TITLE_CLEARS);
    let Some((processor, resource)) = pc::clear_view(host, pc, view, (card_side, slot)) else {
        if !UNCLEARED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", ?view, "a clear of an unordered view the PC cannot clear is left out");
        }
        return;
    };
    let Some(bound) = pc::heaps_bound(host, pc, [views, heaps[1]]) else {
        return;
    };
    record(
        pc,
        bound,
        (card_side.gpu(slot), processor),
        (&resource, values, rectangles),
    );
    pc.twins_written();
    pc.note_work();
    tell(&resource, values, rectangles.len());
}

/// Tells the first [`TOLD`] clears recorded, with the values, the
/// rectangles and the shape of the PC resource cleared, so a run shows the
/// clears its title makes.
fn tell(resource: &ID3D12Resource, values: Values, rectangles: usize) {
    let told = RECORDED.try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
        (count < TOLD).then_some(count + 1)
    });
    if told.is_err() {
        return;
    }
    let shape = unsafe { resource.GetDesc() };
    tracing::info!(target: "d3d12", ?values, rectangles, dimension = shape.Dimension.0, width = shape.Width, height = shape.Height, format = shape.Format.0, "a clear of an unordered view was recorded");
}

/// Records on `pc` the clear of the view at card handle `gpu` and
/// processor handle `processor` over `resource` to `values` within
/// `rectangles`, the whole view for none, with `bound`, the view heap
/// holding `gpu` and a sampler heap, set first.
fn record(
    pc: &HostList,
    bound: [&ID3D12DescriptorHeap; 2],
    (gpu, processor): (u64, D3D12_CPU_DESCRIPTOR_HANDLE),
    (resource, values, rectangles): (&ID3D12Resource, Values, &[RECT]),
) {
    let list = pc.list();
    let set = bound.map(|heap| Some(heap.clone()));
    unsafe { list.SetDescriptorHeaps(&set) };
    let gpu = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu };
    match values {
        Values::Integers(values) => unsafe {
            list.ClearUnorderedAccessViewUint(gpu, processor, resource, &values, rectangles);
        },
        Values::Floats(values) => unsafe {
            list.ClearUnorderedAccessViewFloat(gpu, processor, resource, &values, rectangles);
        },
    }
}

/// `ClearUnorderedAccessViewUint(card, processor, resource, values, count,
/// rectangles)`, list slot 53: the view cleared to the four integers, each
/// channel taking its low bits, as `clear` records it; nothing for no
/// values.
///
/// # Safety
///
/// `this` is a live list; each handle is 0 or a descriptor slot; `values`
/// is null or four integers; `rectangles` is null or `count` rectangles.
pub unsafe extern "system" fn clear_integers(
    this: *mut c_void,
    card: usize,
    processor: usize,
    _resource: *mut c_void,
    values: *const [u32; 4],
    count: u32,
    rectangles: *const RECT,
) {
    if values.is_null() {
        return;
    }
    let values = Values::Integers(unsafe { values.read_unaligned() });
    let rectangles = unsafe { given(rectangles, count) };
    unsafe { clear(this, (card, processor), values, rectangles) };
}

/// `ClearUnorderedAccessViewFloat(card, processor, resource, values, count,
/// rectangles)`, list slot 54: the view cleared to the four floats in its
/// format, as `clear` records it; nothing for no values.
///
/// # Safety
///
/// `this` is a live list; each handle is 0 or a descriptor slot; `values`
/// is null or four floats; `rectangles` is null or `count` rectangles.
pub unsafe extern "system" fn clear_floats(
    this: *mut c_void,
    card: usize,
    processor: usize,
    _resource: *mut c_void,
    values: *const [f32; 4],
    count: u32,
    rectangles: *const RECT,
) {
    if values.is_null() {
        return;
    }
    let values = Values::Floats(unsafe { values.read_unaligned() });
    let rectangles = unsafe { given(rectangles, count) };
    unsafe { clear(this, (card, processor), values, rectangles) };
}
