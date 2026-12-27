//! What a list sets on its PC list as the title records: topology,
//! viewports, scissors, blend factor, stencil reference and depth bounds
//! are set on the PC list at once and kept, so a PC list that continues
//! the title's list after a cut is given them again. A PC list starting
//! a title list's recording is given a scissor over everything a target
//! can hold, as the console's lists start with one and the PC's start
//! with none, which clips every draw away. Clears of targets go through
//! views of their textures' copies. Without a PC list nothing is set or
//! kept. With `RAVANA_FIXED_ONCE`, on unless 0, a value the same as the PC
//! list was given last goes unsent, as the title sets the same viewports,
//! scissors and topology over and over; what a PC list was given is
//! forgotten at its reset and wherever the title's state is given again
//! whole after a pass of Ravana's set its own.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule, Text};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CLEAR_FLAGS, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_VIEWPORT,
};

use super::host::HostList;
use super::object::{List, ListState};
use crate::descriptor::record::{DEPTH_TAG, TARGET_TAG};
use crate::descriptor::write::{TargetRecord, target_record};
use crate::object::Object;
use crate::resource::targets::{DEPTH_WRITE, target_view};

/// `D3D12_DISCARD_REGION`: the rectangles, and the subresources from the
/// first.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DiscardRegion {
    /// How many rectangles.
    pub rectangles: u32,
    /// The rectangles.
    pub rectangle_list: usize,
    /// The first subresource.
    pub first: u32,
    /// How many subresources.
    pub count: u32,
}

/// `DiscardResource(resource, region)`: nothing, as what a discard leaves
/// is undefined and what the resource held is as good as any, but for a
/// copy in the alias pool's heaps (`crate::resource::shared`), whose memory
/// another copy may have held: the subresources the region names, or all
/// of them, taken from no layout to the one they have with the discard
/// flag, so its compression starts afresh; a region of rectangles discards
/// nothing.
///
/// # Safety
///
/// `this` is a live list; `resource` is 0, a live object, or memory that is
/// no object of Ravana's; `region` is null or a discard region.
pub unsafe extern "system" fn discard_resource(
    this: *mut c_void,
    resource: usize,
    region: *const DiscardRegion,
) {
    let region = (!region.is_null()).then(|| unsafe { region.read_unaligned() });
    if region.is_some_and(|region| region.rectangles != 0) {
        return;
    }
    let found =
        unsafe { crate::resource::copies::copy_of(resource, crate::resource::copies::Ask::Peek) };
    let Some((copy, _)) = found.filter(|(copy, _)| copy.shared()) else {
        return;
    };
    let ranges: Vec<[u32; 6]> = region.map_or_else(
        || vec![crate::list::barrier::layouts::WHOLE],
        |region| {
            (region.first..region.first.saturating_add(region.count))
                .map(|index| [index, 0, 0, 0, 0, 0])
                .collect()
        },
    );
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    let Some(pc) = fields.host.as_mut() else {
        return;
    };
    pc.title_call();
    pc.discard(&copy, &ranges);
}

/// The most viewports or scissors a call sets.
pub const MOST_RECTANGLES: usize = 16;

/// The console's triangle fan.
pub const TRIANGLE_FAN: u32 = 6;

/// The console's rectangle list.
pub const RECTANGLE_LIST: u32 = 17;

/// The console's line loop.
pub const LINE_LOOP: u32 = 18;

/// The console's quads.
pub const QUADS: u32 = 19;

/// The console's quad strip.
pub const QUAD_STRIP: u32 = 20;

/// A triangle list.
pub const TRIANGLE_LIST: u32 = 4;

/// A scissor over everything a target can hold, for
/// `RAVANA_SCISSOR_TEST=full`.
pub const WHOLE: RECT = RECT {
    left: 0,
    top: 0,
    right: 16_384,
    bottom: 16_384,
};

/// The blend factor lists start with.
pub const DEFAULT_BLEND: [f32; 4] = [1.0; 4];

/// `RAVANA_SCISSOR_TEST`: `full` widens every scissor to the whole
/// target, to tell geometry that is clipped from geometry never drawn.
static SCISSOR_TEST: Text = Text::new("RAVANA_SCISSOR_TEST");

/// The topologies drawn as triangle lists that were said, a bit each.
static ODD_SAID: AtomicU32 = AtomicU32::new(0);

/// Whether fixed-function state the same as a PC list was given last goes
/// unsent: `RAVANA_FIXED_ONCE`, on unless 0.
static FIXED_ONCE: Flag = Flag::new("RAVANA_FIXED_ONCE", Rule::OnUnlessZero);

/// The title's fixed-function calls sent to PC lists and those that went
/// unsent as the same as before, from lists closed since the line last
/// took them.
static FIXED_CALLS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// What a PC list was given last of the fixed-function state, so the same
/// again goes unsent with `RAVANA_FIXED_ONCE`: nothing known at its start
/// and at its reset, and forgotten where the title's state is given again
/// whole after a pass of Ravana's set its own; with the calls sent and
/// unsent until the list closes.
#[derive(Debug, Clone, Default)]
pub struct Fixed {
    /// The PC topology.
    topology: Option<u32>,
    /// The viewports, by their bits.
    viewports: Option<Vec<[u32; 6]>>,
    /// The scissors as sent.
    scissors: Option<Vec<[i32; 4]>>,
    /// The blend factor, by its bits.
    blend: Option<[u32; 4]>,
    /// The stencil reference.
    stencil: Option<u32>,
    /// The depth bounds, by their bits.
    depth_bounds: Option<(u32, u32)>,
    /// The calls sent and those that went unsent.
    calls: [u64; 2],
}

impl Fixed {
    /// Forgets what the list was given, its calls kept.
    pub fn forget(&mut self) {
        *self = Self {
            calls: self.calls,
            ..Self::default()
        };
    }

    /// Hands the calls counted to the line's tally, as the list closes.
    pub fn tally(&mut self) {
        for (count, calls) in FIXED_CALLS.iter().zip(std::mem::take(&mut self.calls)) {
            if calls > 0 {
                count.fetch_add(calls, Ordering::Relaxed);
            }
        }
    }

    /// Whether `value` must be sent: not what `kept` holds, or the same is
    /// sent again without `RAVANA_FIXED_ONCE`; kept then, counted either
    /// way.
    fn sends<T: PartialEq>(kept: &mut Option<T>, value: T, calls: &mut [u64; 2]) -> bool {
        if FIXED_ONCE.on() && kept.as_ref() == Some(&value) {
            calls[1] += 1;
            return false;
        }
        *kept = Some(value);
        calls[0] += 1;
        true
    }

    /// Whether the run `items` must be sent, as [`Fixed::sends`] says, each
    /// item kept by its `bits`, reusing what held the run before.
    fn sends_run<I, B: PartialEq + Copy>(
        kept: &mut Option<Vec<B>>,
        items: &[I],
        bits: impl Fn(&I) -> B,
        calls: &mut [u64; 2],
    ) -> bool {
        let same = kept.as_ref().is_some_and(|kept| {
            kept.len() == items.len()
                && kept
                    .iter()
                    .zip(items)
                    .all(|(kept, item)| *kept == bits(item))
        });
        if FIXED_ONCE.on() && same {
            calls[1] += 1;
            return false;
        }
        let run = kept.get_or_insert_with(Vec::new);
        run.clear();
        run.extend(items.iter().map(bits));
        calls[0] += 1;
        true
    }
}

/// The bits of `viewport`, as it is compared.
fn viewport_bits(viewport: &D3D12_VIEWPORT) -> [u32; 6] {
    [
        viewport.TopLeftX.to_bits(),
        viewport.TopLeftY.to_bits(),
        viewport.Width.to_bits(),
        viewport.Height.to_bits(),
        viewport.MinDepth.to_bits(),
        viewport.MaxDepth.to_bits(),
    ]
}

/// The corners of `rectangle`, as it is compared.
const fn rectangle_bits(rectangle: &RECT) -> [i32; 4] {
    [
        rectangle.left,
        rectangle.top,
        rectangle.right,
        rectangle.bottom,
    ]
}

/// The title's fixed-function calls sent to PC lists and those that went
/// unsent, from lists closed since the last take.
pub fn fixed_calls() -> [u64; 2] {
    FIXED_CALLS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// A blend factor a list set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Blend {
    /// The default.
    Default,
    /// These four.
    Factor([f32; 4]),
}

/// What a list set that a PC list continuing it is given again.
#[derive(Debug, Clone, Default)]
pub struct Recorded {
    /// The title's topology, once set.
    pub topology: Option<u32>,
    /// The viewports.
    pub viewports: Vec<D3D12_VIEWPORT>,
    /// The scissors as the title gave them.
    pub scissors: Vec<RECT>,
    /// The blend factor, once set.
    pub blend: Option<Blend>,
    /// The stencil reference, once set.
    pub stencil: Option<u32>,
    /// The depth bounds, once set.
    pub depth_bounds: Option<(f32, f32)>,
}

/// The PC topology the console's `topology` is drawn with, and whether it
/// stands for one the PC has not: a rectangle list is a triangle list
/// whose third corners a stage of the draw makes; fans, line loops, quads
/// and quad strips are drawn as triangle lists; anything else is the same.
pub const fn host_topology(topology: u32) -> (u32, bool) {
    match topology {
        RECTANGLE_LIST => (TRIANGLE_LIST, false),
        TRIANGLE_FAN | LINE_LOOP | QUADS | QUAD_STRIP => (TRIANGLE_LIST, true),
        other => (other, false),
    }
}

/// The first `count` items at `items`, at most 16; none for null.
///
/// # Safety
///
/// `items` is null or `count` readable items, aligned, that outlive `'a`.
unsafe fn given<'a, T>(items: *const T, count: u32) -> &'a [T] {
    if items.is_null() {
        return &[];
    }
    let length = usize::try_from(count).unwrap_or(0).min(MOST_RECTANGLES);
    unsafe { std::slice::from_raw_parts(items, length) }
}

/// Runs `set` with the PC list of the list at `this` and what the list
/// set, as a title call; nothing without a PC list; written down with
/// `RAVANA_THIN`, what it reads taken at the call.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn with_host(
    this: *mut c_void,
    set: impl FnOnce(&mut HostList, &mut Recorded) + Send + 'static,
) {
    unsafe { with_host_given::<u32>(this, &[], move |host, recorded, _| set(host, recorded)) };
}

/// As [`with_host`], for a call that reads `given` too, the title's items,
/// copied at the call with `RAVANA_THIN`.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn with_host_given<T: Clone + Send + 'static>(
    this: *mut c_void,
    given: &[T],
    set: impl FnOnce(&mut HostList, &mut Recorded, &[T]) + Send + 'static,
) {
    let applied = move |this: *mut c_void, given: &[T]| {
        let list = unsafe { Object::<List>::state(this) };
        let mut fields = list.lock();
        let ListState { host, recorded, .. } = &mut *fields;
        if let Some(host) = host.as_mut() {
            host.title_call();
            set(host, recorded, given);
        }
    };
    unsafe { crate::list::thin::write_copied(this, given, applied) };
}

/// Sets `topology` on `host` as the PC draws it, unless it holds that
/// already, saying once for each topology the PC has not that it is drawn
/// as a triangle list.
fn apply_topology(host: &mut HostList, topology: u32) {
    let (pc, odd) = host_topology(topology);
    let bit = 1_u32 << (topology & 31);
    if odd && ODD_SAID.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        tracing::warn!(target: "d3d12", topology, "a topology the PC has not is drawn as a triangle list");
    }
    let Fixed {
        topology: kept,
        calls,
        ..
    } = &mut host.fixed;
    if !Fixed::sends(kept, pc, calls) {
        return;
    }
    let pc = D3D_PRIMITIVE_TOPOLOGY(i32::try_from(pc).unwrap_or_default());
    unsafe { host.state_list().IASetPrimitiveTopology(pc) };
}

/// Sets `viewports` on `host`, when there are any and it holds others.
fn apply_viewports(host: &mut HostList, viewports: &[D3D12_VIEWPORT]) {
    if viewports.is_empty() {
        return;
    }
    crate::output::capture::targets::op(host.number(), || viewports_line(viewports));
    let Fixed {
        viewports: kept,
        calls,
        ..
    } = &mut host.fixed;
    if Fixed::sends_run(kept, viewports, viewport_bits, calls) {
        unsafe { host.state_list().RSSetViewports(viewports) };
    }
}

/// The kept frame's line for viewports set: each as its corner, size
/// and depth range, so a draw is found in the part of its target it
/// renders to.
fn viewports_line(viewports: &[D3D12_VIEWPORT]) -> String {
    let each: Vec<String> = viewports
        .iter()
        .map(|viewport| {
            format!(
                "{},{} {}x{} {}-{}",
                viewport.TopLeftX,
                viewport.TopLeftY,
                viewport.Width,
                viewport.Height,
                viewport.MinDepth,
                viewport.MaxDepth
            )
        })
        .collect();
    format!("viewports {}", each.join(" "))
}

/// Sets `scissors` on `host`, unless it holds the same: as given, or with
/// `RAVANA_SCISSOR_TEST=full` as many each over the whole target; none
/// given, one over everything a target can hold.
fn apply_scissors(host: &mut HostList, scissors: &[RECT]) {
    if !scissors.is_empty() {
        crate::output::capture::targets::op(host.number(), || scissors_line(scissors));
    }
    let wide = [WHOLE; MOST_RECTANGLES];
    let sent: &[RECT] = if scissors.is_empty() {
        &wide[..1]
    } else if SCISSOR_TEST.get() == Some("full") {
        &wide[..scissors.len().min(MOST_RECTANGLES)]
    } else {
        scissors
    };
    let Fixed {
        scissors: kept,
        calls,
        ..
    } = &mut host.fixed;
    if Fixed::sends_run(kept, sent, rectangle_bits, calls) {
        unsafe { host.state_list().RSSetScissorRects(sent) };
    }
}

/// The kept frame's line for scissors set: each as its corners, so a
/// draw clipped away is found by the rectangle its list set.
fn scissors_line(scissors: &[RECT]) -> String {
    let each: Vec<String> = scissors
        .iter()
        .map(|rect| format!("{},{}-{},{}", rect.left, rect.top, rect.right, rect.bottom))
        .collect();
    format!("scissors {}", each.join(" "))
}

/// Gives `host`, a PC list starting a title list's recording, what the
/// console's lists start with and the PC's do not: a scissor over
/// everything a target can hold.
pub fn start(host: &mut HostList) {
    apply_scissors(host, &[]);
}

/// Sets the blend factor on `host`, unless it holds the same, the default
/// one given in full: the driver does not take a null factor.
fn apply_blend(host: &mut HostList, blend: Blend) {
    let factor = match blend {
        Blend::Default => DEFAULT_BLEND,
        Blend::Factor(factor) => factor,
    };
    let Fixed {
        blend: kept, calls, ..
    } = &mut host.fixed;
    if Fixed::sends(kept, factor.map(f32::to_bits), calls) {
        unsafe { host.state_list().OMSetBlendFactor(Some(&factor)) };
    }
}

/// Sets the stencil reference on `host`, unless it holds the same.
fn apply_stencil(host: &mut HostList, reference: u32) {
    let Fixed {
        stencil: kept,
        calls,
        ..
    } = &mut host.fixed;
    if Fixed::sends(kept, reference, calls) {
        unsafe { host.state_list().OMSetStencilRef(reference) };
    }
}

/// Sets the depth bounds on `host` when the card tests them, unless it
/// holds the same.
fn apply_depth_bounds(host: &mut HostList, (least, most): (f32, f32)) {
    if !crate::host::made().is_some_and(crate::host::Host::depth_bounds) {
        return;
    }
    let Fixed {
        depth_bounds: kept,
        calls,
        ..
    } = &mut host.fixed;
    if !Fixed::sends(kept, (least.to_bits(), most.to_bits()), calls) {
        return;
    }
    if let Some(newest) = host.state_newest() {
        unsafe { newest.OMSetDepthBounds(least, most) };
    }
}

/// Sets what a list set again on `host`, a PC list continuing it or one a
/// pass of Ravana's left its own state in, what it was given forgotten
/// first, so all of it is sent.
pub fn replay(host: &mut HostList, recorded: &Recorded) {
    host.fixed.forget();
    if let Some(topology) = recorded.topology {
        apply_topology(host, topology);
    }
    apply_viewports(host, &recorded.viewports);
    apply_scissors(host, &recorded.scissors);
    if let Some(blend) = recorded.blend {
        apply_blend(host, blend);
    }
    if let Some(reference) = recorded.stencil {
        apply_stencil(host, reference);
    }
    if let Some(bounds) = recorded.depth_bounds {
        apply_depth_bounds(host, bounds);
    }
}

/// `IASetPrimitiveTopology(topology)`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn set_topology(this: *mut c_void, topology: u32) {
    unsafe {
        with_host(this, move |host, recorded| {
            recorded.topology = Some(topology);
            apply_topology(host, topology);
        });
    }
}

/// `RSSetViewports(count, viewports)`.
///
/// # Safety
///
/// `this` is a live list; `viewports` is null or `count` viewports.
pub unsafe extern "system" fn set_viewports(
    this: *mut c_void,
    count: u32,
    viewports: *const D3D12_VIEWPORT,
) {
    let viewports = unsafe { given(viewports, count) };
    unsafe {
        with_host_given(this, viewports, |host, recorded, viewports| {
            recorded.viewports.clear();
            recorded.viewports.extend_from_slice(viewports);
            apply_viewports(host, viewports);
        });
    }
}

/// `RSSetScissorRects(count, rectangles)`.
///
/// # Safety
///
/// `this` is a live list; `rectangles` is null or `count` rectangles.
pub unsafe extern "system" fn set_scissors(this: *mut c_void, count: u32, rectangles: *const RECT) {
    let scissors = unsafe { given(rectangles, count) };
    unsafe {
        with_host_given(this, scissors, |host, recorded, scissors| {
            recorded.scissors.clear();
            recorded.scissors.extend_from_slice(scissors);
            apply_scissors(host, scissors);
        });
    }
}

/// `OMSetBlendFactor(factor)`: null for the default.
///
/// # Safety
///
/// `this` is a live list; `factor` is null or four floats.
pub unsafe extern "system" fn set_blend_factor(this: *mut c_void, factor: *const [f32; 4]) {
    let blend = if factor.is_null() {
        Blend::Default
    } else {
        Blend::Factor(unsafe { factor.read_unaligned() })
    };
    unsafe {
        with_host(this, move |host, recorded| {
            recorded.blend = Some(blend);
            apply_blend(host, blend);
        });
    }
}

/// `OMSetStencilRef(reference)`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn set_stencil_reference(this: *mut c_void, reference: u32) {
    unsafe {
        with_host(this, move |host, recorded| {
            recorded.stencil = Some(reference);
            apply_stencil(host, reference);
        });
    }
}

/// `OMSetDepthBoundsX(least, most)`: set when the card tests depth bounds.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn set_depth_bounds(this: *mut c_void, least: f32, most: f32) {
    unsafe {
        with_host(this, move |host, recorded| {
            recorded.depth_bounds = Some((least, most));
            apply_depth_bounds(host, (least, most));
        });
    }
}

/// Whether a clear naming a handle with no target record was said.
static CLEAR_SAID: AtomicBool = AtomicBool::new(false);

/// `SetDescriptorHeaps(count, heaps)`, binding only: both heap slots
/// cleared, then each heap given put in the view or the sampler slot by
/// its kind; nothing is recorded. Without a PC list nothing is kept.
///
/// # Safety
///
/// `this` is a live list; `heaps` is null or `count` pointers, each null
/// or a live descriptor heap.
pub unsafe extern "system" fn set_heaps(this: *mut c_void, count: u32, heaps: *const *mut c_void) {
    let given: Vec<usize> = if heaps.is_null() {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(heaps, usize::try_from(count).unwrap_or(0)) }
            .iter()
            .map(|heap| heap.expose_provenance())
            .collect()
    };
    let bound = move |this| unsafe { set_heaps_now(this, &given) };
    unsafe { crate::list::thin::write(this, bound) };
}

/// [`set_heaps`] applied on the list at `this` with the heaps it was given,
/// by address.
///
/// # Safety
///
/// `this` is a live list; each of `given` is 0 or a live descriptor heap.
unsafe fn set_heaps_now(this: *mut c_void, given: &[usize]) {
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    if fields.host.is_none() {
        return;
    }
    fields.heaps = [0; 2];
    let heaps = given
        .iter()
        .map(|&heap| std::ptr::with_exposed_provenance_mut::<c_void>(heap));
    for heap in heaps.filter(|heap| !heap.is_null()) {
        let kind = unsafe { Object::<crate::descriptor::heap::DescriptorHeap>::state(heap) }.kind();
        if let Some(slot) = fields
            .heaps
            .get_mut(usize::try_from(kind).unwrap_or(usize::MAX))
        {
            *slot = heap.expose_provenance();
        }
    }
}

/// A clear of a target the title recorded, as a title call, spec 06
/// 3.14: the record at `handle` with `tag`, read at the call as D3D12
/// reads it there, made into a view of its texture's copy in its ring,
/// the copy wanted in `state`, or in the view's own state for none, and
/// `record` given the PC list, the view and the rectangles `given`, none
/// for the whole target, copied at the call with `RAVANA_THIN`. Nothing
/// without a PC list or a copy; a handle with no record of its kind is
/// said once.
///
/// # Safety
///
/// `this` is a live list; `handle` is 0 or 40 readable bytes.
unsafe fn clear(
    this: *mut c_void,
    (handle, tag): (usize, u32),
    (state, given): (Option<u32>, &[RECT]),
    record: impl FnOnce(&HostList, D3D12_CPU_DESCRIPTOR_HANDLE, Option<&[RECT]>) + Send + 'static,
) {
    let found = unsafe { target_record(handle, tag) };
    let cleared = move |this: *mut c_void, rectangles: &[RECT]| {
        let rectangles = (!rectangles.is_empty()).then_some(rectangles);
        let recorded = |pc: &HostList, at| record(pc, at, rectangles);
        unsafe { clear_now(this, (handle, found), state, recorded) };
    };
    unsafe { crate::list::thin::write_copied(this, given, cleared) };
}

/// [`clear`] applied on the list at `this` with the record `found` at
/// `handle`, read at the call. The card's clock is stamped for the title's
/// clears first, with card times on.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn clear_now(
    this: *mut c_void,
    (handle, found): (usize, Option<TargetRecord>),
    state: Option<u32>,
    record: impl FnOnce(&HostList, D3D12_CPU_DESCRIPTOR_HANDLE),
) {
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    let Some(pc) = fields.host.as_mut() else {
        return;
    };
    pc.title_call();
    pc.title_write();
    let Some(found) = found else {
        if !CLEAR_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", handle = format_args!("{handle:#x}"), "a clear names a handle with no target record: it is left out");
        }
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(target) = (unsafe { target_view(host, &found) }) else {
        return;
    };
    let Some(copy) = &target.copy else {
        return;
    };
    pc.time_title(crate::output::card_times::TITLE_CLEARS);
    pc.want(copy, state.unwrap_or(target.state));
    record(pc, target.at);
}

/// `ClearRenderTargetView(handle, colour, count, rectangles)`, spec 06
/// 3.14: the render target's copy cleared through a view of it in the
/// ring, in the render-target state; nothing for no colour.
///
/// # Safety
///
/// `this` is a live list; `handle` is 0 or a target slot; `colour` is
/// null or four floats; `rectangles` is null or `count` rectangles.
pub unsafe extern "system" fn clear_target(
    this: *mut c_void,
    handle: usize,
    colour: *const [f32; 4],
    count: u32,
    rectangles: *const RECT,
) {
    if colour.is_null() {
        return;
    }
    let colour = unsafe { colour.read_unaligned() };
    let rectangles = unsafe { given(rectangles, count) };
    let record = move |pc: &HostList, at, rectangles: Option<&[RECT]>| unsafe {
        pc.list().ClearRenderTargetView(at, &colour, rectangles);
    };
    unsafe { clear(this, (handle, TARGET_TAG), (None, rectangles), record) };
}

/// `ClearDepthStencilView(handle, flags, depth, stencil, count,
/// rectangles)`, spec 06 3.14: the depth texture's copy cleared through a
/// view of it in the ring, in the depth-write state, the depth for flag 1
/// and the stencil for flag 2.
///
/// # Safety
///
/// `this` is a live list; `handle` is 0 or a target slot; `rectangles` is
/// null or `count` rectangles.
pub unsafe extern "system" fn clear_depth(
    this: *mut c_void,
    handle: usize,
    flags: u32,
    depth: f32,
    stencil: u8,
    count: u32,
    rectangles: *const RECT,
) {
    let rectangles = unsafe { given(rectangles, count) };
    let which = D3D12_CLEAR_FLAGS((flags & 3).cast_signed());
    let record = move |pc: &HostList, at, rectangles: Option<&[RECT]>| unsafe {
        pc.list()
            .ClearDepthStencilView(at, which, depth, stencil, rectangles);
    };
    let state = (Some(DEPTH_WRITE), rectangles);
    unsafe { clear(this, (handle, DEPTH_TAG), state, record) };
}

#[cfg(test)]
mod tests;
