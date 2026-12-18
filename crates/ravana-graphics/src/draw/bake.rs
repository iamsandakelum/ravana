//! Texture passes ahead of draws, spec 06 3.19 at its plainest. While it
//! loads, the title bakes its characters' skin and decorations into
//! textures with pixel shaders that pick their sources by index, and a
//! source that is not on the card is baked as nothing, once, for the run.
//! A bake draw is one of the listed bake shaders, or by its shape: no
//! depth, at least four colour targets, the first a square of at least
//! 512 texels. Ahead of one, every texture the draw can pick, a slot whose
//! number is a word of its constants or of the records its last stage
//! reads, is made on the card and brought up from title memory in the list's
//! lead-in, before the draw runs, the lead-in holding the bake a while for
//! the memory of a source no upload has filled, as
//! [`crate::resource::sources`] says. The first graphics draw of each frame
//! runs the heap texture pass as the early pass, and a bake runs it again
//! within what is left of the frame's bake time, both on the draw's own
//! list, whose lead-in lands their uploads before the draw runs; the first
//! bind of a frame of a view heap's stride table runs it as the frame's own
//! pass, with the frame's staging bytes, sharing the frame's time with the
//! early pass. After a frame's first graphics draw the early pass runs
//! again at a later graphics draw once the view heap's pick backlog was
//! written since its last pass and `RAVANA_TEXTURE_PASS_AGAIN_MS` (2; 0
//! never) have passed since the last such pass, so a slot the title writes
//! within a frame is made, its copy sent up and shown in milliseconds
//! rather than at the next frame's first draw; it shares the frame's time
//! as every pass does.
//! A bake never reads its own targets, nor a texture the title denies
//! shader reads of, and one whose colour targets are not all on the card
//! is dropped, as its outputs would go nowhere or into the wrong targets.
//! `RAVANA_EARLY_TEXTURES_MS` (16), `RAVANA_FRAME_TEXTURES_MS` (16) and
//! `RAVANA_BAKE_TEXTURES_MS` (1,500) give their budgets, 0 turning each
//! off; with `RAVANA_BAKE_EXACT` (on) a bake's pass runs marked as baking,
//! and after the frame's first draw only when the texture news changed
//! since a pass last served every due slot.

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use ravana_core::switches::{Flag, Number, Rule};

use super::heap_pass::{self, Budget, Publish, Served, texture_pass};
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc;
use crate::descriptor::record::{DEPTH_TAG, TARGET_TAG};
use crate::descriptor::view::TitleView;
use crate::descriptor::write::{target_record, view_at};
use crate::host::Host;
use crate::list::host::HostList;
use crate::list::state::{DrawState, Root};
use crate::list::thin::Laps;
use crate::object::Object;
use crate::pipeline::Pipeline;
use crate::pipeline::host_build::HostPipeline;
use crate::resource::copies::{self, Ask, DENY_SHADER};
use crate::resource::objects::{buffer_memory_at, description_at};
use crate::resource::placed::placed_texture;
use crate::resource::tokens;
use ravana_programs::native::{ResourceKind, RootKind};

/// The early pass's budget in milliseconds a frame.
static EARLY: Number = Number::new("RAVANA_EARLY_TEXTURES_MS");

/// The bake passes' budget in milliseconds a frame.
static BAKE: Number = Number::new("RAVANA_BAKE_TEXTURES_MS");

/// The frame's own pass's budget in milliseconds.
static FRAME_PASS: Number = Number::new("RAVANA_FRAME_TEXTURES_MS");

/// The early pass's budget when the switch is unset.
const EARLY_DEFAULT: i64 = 16;

/// The bake passes' budget when the switch is unset.
const BAKE_DEFAULT: i64 = 1_500;

/// The frame's own pass's budget when the switch is unset.
const FRAME_DEFAULT: i64 = 16;

/// The least milliseconds between two early passes run again after a
/// frame's first draw: `RAVANA_TEXTURE_PASS_AGAIN_MS`; 0 runs the early
/// pass only at a frame's first draw.
static AGAIN: Number = Number::new("RAVANA_TEXTURE_PASS_AGAIN_MS");

/// The least milliseconds between early passes run again when the switch
/// is unset.
const AGAIN_DEFAULT: i64 = 2;

/// When the last early pass run again began, in microseconds since
/// [`AGAIN_EPOCH`].
static AGAIN_AT: AtomicU64 = AtomicU64::new(0);

/// The instant [`AGAIN_AT`] counts from.
static AGAIN_EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Whether a bake's pass runs marked as baking, and after the frame's
/// first draw only on texture news: `RAVANA_BAKE_EXACT`, on unless 0.
static EXACT: Flag = Flag::new("RAVANA_BAKE_EXACT", Rule::OnUnlessZero);

/// The bytes the early pass may ask uploads of.
const EARLY_BYTES: u64 = 64 << 20;

/// The bytes a bake's pass may ask uploads of.
const BAKE_BYTES: u64 = 2 << 30;

/// The short hashes of the bake shaders: the pixel shaders, then the full
/// screen baker's vertex stage and the decoration projection mesh.
pub const BAKE_SHADERS: [&str; 9] = [
    "c0a7fe77b1862e10",
    "0d1575a396dfe513",
    "b7cfd8dda91ebb6b",
    "280967ad158cee0b",
    "fa455c8a3c32577b",
    "d126bcae5d5d8d26",
    "fcee612943c008e0",
    "089d6271be6650ef",
    "d4111a6e6ea49d91",
];

/// The colour targets a bake draw has at least, by its shape.
const BAKE_TARGETS: usize = 4;

/// The side of a bake draw's square first target at least, in texels.
const BAKE_SIDE: u64 = 512;

/// The most sources a bake brings up.
pub const MOST_SOURCES: usize = 1_024;

/// The byte of a constant buffer holding the first record a bake reads.
const RECORDS_FIRST: usize = 0x78;

/// The most records a bake reads of a buffer by its constants.
const MOST_RECORDS: u32 = 256;

/// The most bytes a bake reads of one constant buffer or buffer view.
const MOST_READ: u64 = 64 << 10;

/// What the draw path gives the hook ahead of a graphics draw.
#[derive(Debug)]
pub struct Ahead<'a> {
    /// The host.
    pub host: &'a Host,
    /// The PC list the draw records into.
    pub list: &'a mut HostList,
    /// The host pipeline bound.
    pub pipeline: &'a HostPipeline,
    /// What the title's list binds.
    pub state: &'a DrawState,
    /// The title's view heap bound, as an address; 0 for none.
    pub view_heap: usize,
}

/// The frame the last graphics draw belonged to.
static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);

/// Bake draws met.
static BAKES: AtomicU64 = AtomicU64::new(0);

/// Sources brought up.
static SOURCES: AtomicU64 = AtomicU64::new(0);

/// The microseconds bakes spent this frame.
static BAKE_SPENT: AtomicU64 = AtomicU64::new(0);

/// The texture news when a bake's pass last served every due slot.
static SERVED_NEWS: AtomicU64 = AtomicU64::new(u64::MAX);

/// Passes run ahead of bakes.
static BAKE_PASSES: AtomicU64 = AtomicU64::new(0);

/// Bake draws dropped for a colour target with no PC copy.
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Early passes run.
static EARLY_PASSES: AtomicU64 = AtomicU64::new(0);

/// The frame's own passes run.
static FRAME_PASSES: AtomicU64 = AtomicU64::new(0);

/// The bytes the passes ahead of draws asked uploads of.
static PASS_BYTES: AtomicU64 = AtomicU64::new(0);

/// How many kinds of pass the parts line times.
pub const PASSES: usize = 3;

/// The kinds of pass on the parts line, in their order: the early pass,
/// the frame's own pass and the passes ahead of bakes.
pub const PASS_NAMES: [&str; PASSES] = ["early", "frame", "bake"];

/// Since the parts line, with `RAVANA_THIN_COSTS=1`: the nanoseconds each
/// kind of pass took.
static PASS_SPENT: [AtomicU64; PASSES] = [const { AtomicU64::new(0) }; PASSES];

thread_local! {
    /// This thread's laps of the texture passes not yet in [`PASS_SPENT`].
    static PASS_HELD: crate::list::thin::HeldLaps<PASSES> =
        const { std::cell::Cell::new(([0; PASSES], 0)) };
}

/// The nanoseconds each kind of pass took since the last ask, by
/// [`PASS_NAMES`], each counted from zero again.
pub fn take_passes() -> [u64; PASSES] {
    crate::list::thin::take_laps(&PASS_SPENT)
}

/// A switch's budget in milliseconds, `default` when it is unset; 0 off.
fn budget(switch: &Number, default: i64) -> u64 {
    u64::try_from(switch.or(default)).unwrap_or(0)
}

/// Whether draws with `pipeline` bake, as a list's order is judged at its
/// bind: the bake's budget is on and a stage of it is a bake shader, as
/// the pipeline worked it out when it was made where pipelines keep their
/// facts (`RAVANA_PIPELINE_FACTS_KEPT`), else each stage's hash compared
/// with the bake shaders' at every bind.
pub fn bakes_with(pipeline: &Pipeline) -> bool {
    budget(&BAKE, BAKE_DEFAULT) > 0
        && if crate::pipeline::facts_kept() {
            pipeline.bake_stage()
        } else {
            pipeline
                .stages()
                .iter()
                .any(|shader| is_bake_shader(&shader.short))
        }
}

/// Whether the shader of short hash `short` is a bake shader.
pub fn is_bake_shader(short: &str) -> bool {
    BAKE_SHADERS.contains(&short)
}

/// What a bake draw's shape is judged by: whether a depth target is
/// bound, and the width and height of each colour target, none for one
/// whose texture is unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shape {
    /// Whether a depth target is bound.
    pub depth: bool,
    /// Each colour target's width and height.
    pub targets: Vec<Option<(u64, u32)>>,
}

/// Whether a draw is a bake: a stage of one of the `shaders` is a bake
/// shader, or by `shape` no depth, at least four colour targets, the first
/// a square of at least 512 texels.
pub fn is_bake<'a>(shaders: impl IntoIterator<Item = &'a str>, shape: &Shape) -> bool {
    if shaders
        .into_iter()
        .any(|short| BAKE_SHADERS.contains(&short))
    {
        return true;
    }
    !shape.depth
        && shape.targets.len() >= BAKE_TARGETS
        && shape.targets[0]
            .is_some_and(|(width, height)| width == u64::from(height) && width >= BAKE_SIDE)
}

/// The shape of the targets `state` binds, their sizes read only when the
/// shape could make a bake, with no depth and at least four targets, so
/// other draws pay for nothing but the look at their shaders.
fn shape_of(state: &DrawState) -> Shape {
    let depth = state.depth != 0;
    if depth || state.targets.len() < BAKE_TARGETS {
        return Shape {
            depth,
            targets: Vec::new(),
        };
    }
    let size = |handle: usize| {
        let record = unsafe { target_record(handle, TARGET_TAG) }?;
        let resource = usize::try_from(record.resource).ok()?;
        let description = unsafe { description_at(resource) }?;
        Some((description.width, description.height))
    };
    Shape {
        depth,
        targets: state.targets.iter().map(|&handle| size(handle)).collect(),
    }
}

/// The candidate words of a bake, in the order first met, at most
/// [`MOST_SOURCES`] distinct non-zero ones kept, each of which `holds`
/// says names a slot holding a texture view.
pub fn sources(words: impl IntoIterator<Item = u32>, holds: impl Fn(u32) -> bool) -> Vec<u32> {
    let mut met = HashSet::new();
    let mut found = Vec::new();
    for word in words {
        if found.len() >= MOST_SOURCES {
            break;
        }
        if word != 0 && met.insert(word) && holds(word) {
            found.push(word);
        }
    }
    found
}

/// The records a constant buffer's `words` name for a bake, the first
/// and the end at bytes 0x78 and 0x7c: when end is past first by 256
/// records at most.
pub fn record_range(words: &[u32]) -> Option<(u32, u32)> {
    let at = RECORDS_FIRST / 4;
    match words.get(at..at + 2) {
        Some(&[first, end]) if end > first && end - first <= MOST_RECORDS => Some((first, end)),
        _ => None,
    }
}

/// The bytes a bake reads of a buffer view of `bytes` whose records are
/// `stride` apart: from the first to the end record of `range` when they
/// lie inside it, else from its start; 64 KiB at most.
pub fn record_bytes(range: Option<(u32, u32)>, stride: u64, bytes: u64) -> (u64, u64) {
    let (from, to) = match range {
        Some((first, end)) if stride > 0 && u64::from(end) * stride <= bytes => {
            (u64::from(first) * stride, u64::from(end) * stride)
        }
        _ => (0, bytes),
    };
    (from, to.min(from + MOST_READ))
}

/// The words of title memory `[address, address + bytes)`, 64 KiB at
/// most, none where it cannot be read.
fn words_at(address: u64, bytes: u64) -> Vec<u32> {
    let length = usize::try_from(bytes.min(MOST_READ) / 4 * 4).unwrap_or(0);
    let mut read = vec![0_u8; length];
    if length == 0 || !ravana_sys::safe::read(usize::try_from(address).unwrap_or(0), &mut read) {
        return Vec::new();
    }
    read.as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect()
}

/// The title memory the buffer view `view` reads, from its first element
/// over its elements: a shader or unordered view of a buffer object, or a
/// placed buffer's; none for any other view.
fn viewed_bytes(view: &TitleView) -> Option<(u64, u64)> {
    let (base, words, unordered) = match view {
        TitleView::Resource {
            resource,
            description: Some(words),
        } => (unsafe { buffer_memory_at(*resource) }?.0, *words, false),
        TitleView::Unordered {
            resource,
            description: Some(words),
            ..
        } => (unsafe { buffer_memory_at(*resource) }?.0, *words, true),
        TitleView::Placed {
            unordered,
            resource,
            view,
        } if resource[0] == 1 => (
            u64::from(view[11]) << 32 | u64::from(view[10]),
            view[..10].try_into().ok()?,
            *unordered,
        ),
        _ => return None,
    };
    if words[1] != 1 {
        return None;
    }
    let buffer = pc::BufferView::of(&words, unordered);
    let element = buffer.element();
    Some((
        base.checked_add(buffer.first.checked_mul(element)?)?,
        u64::from(buffer.count) * element,
    ))
}

/// The words a bake draw's sources are named by, each stage's in turn:
/// the constant buffers it reads through tables, then its root constants,
/// and for the last stage the buffer views it reads through tables, from
/// the first to the end record the last of its constant buffers to name
/// them picks, else from their start, 64 KiB of each at most.
fn candidate_words(ahead: &Ahead<'_>) -> Vec<u32> {
    let roots = &ahead.state.graphics;
    let entry = |slot: u8, offset: u32| {
        let Some(Root::Table(table)) = roots.get(usize::from(slot)) else {
            return None;
        };
        let handle = usize::try_from(table.checked_add(u64::from(offset) * 4)?).ok()?;
        unsafe { view_at(handle) }
    };
    let mut words = Vec::new();
    let last = ahead.pipeline.stages.len().saturating_sub(1);
    for (place, stage) in ahead.pipeline.stages.iter().enumerate() {
        let bindings = &stage.translation.resources;
        let mut range = None;
        for binding in bindings
            .iter()
            .filter(|binding| binding.root == RootKind::Table && binding.kind == ResourceKind::Cbv)
        {
            if let Some(TitleView::Constant { address, size }) =
                entry(binding.slot, binding.table_offset)
            {
                let read = words_at(address, u64::from(size));
                range = record_range(&read).or(range);
                words.extend(read);
            }
        }
        for binding in bindings
            .iter()
            .filter(|binding| binding.root == RootKind::Constants)
        {
            if let Some(Root::Constants(values)) = roots.get(usize::from(binding.slot)) {
                words.extend(values.iter().copied());
            }
        }
        if place != last {
            continue;
        }
        for binding in bindings
            .iter()
            .filter(|binding| binding.root == RootKind::Table && binding.kind == ResourceKind::Srv)
        {
            let viewed = entry(binding.slot, binding.table_offset);
            let Some((address, bytes)) = viewed.as_ref().and_then(viewed_bytes) else {
                continue;
            };
            let (from, to) = record_bytes(range, u64::from(binding.stride), bytes);
            words.extend(words_at(address.saturating_add(from), to - from));
        }
    }
    words
}

/// Whether slot `slot` of the title view heap `heap` shows a placed texture
/// the registry serves, whose host texture a drain filled ahead of the
/// lists, so no upload is asked for it.
fn registry_serves(heap: &DescriptorHeap, slot: u32) -> bool {
    let Some(handle) = heap.handle(slot) else {
        return false;
    };
    match unsafe { view_at(handle) } {
        Some(TitleView::Placed {
            unordered: false,
            resource,
            view,
        }) => crate::resource::events::placing::lookup(&resource, &view).is_some(),
        _ => false,
    }
}

/// The texture object slot `slot` of the title view heap `heap` shows
/// through a shader view: a texture object, or the object standing for a
/// texture placed in title memory; none for anything else, a token's
/// texture among them, which no object stands for.
pub fn texture_in(heap: &DescriptorHeap, slot: u32) -> Option<usize> {
    let handle = heap.handle(slot)?;
    match unsafe { view_at(handle) }? {
        TitleView::Resource { resource, .. } => unsafe { description_at(resource) }
            .filter(|description| description.dimension != 1)
            .map(|_| resource),
        TitleView::Placed {
            unordered: false,
            resource,
            view,
        } if resource[0] != 1 => {
            placed_texture(u64::from(view[11]) << 32 | u64::from(view[10]), &resource)
        }
        _ => None,
    }
}

/// Whether the texture object `texture` may be a source of a bake drawing
/// into the texture objects `targets`: not one of them, as a texture is
/// not read and rendered to at once, and not one the title denies shader
/// reads of.
pub fn may_source(texture: usize, targets: &[usize]) -> bool {
    !targets.contains(&texture)
        && unsafe { description_at(texture) }
            .is_none_or(|description| description.flags & DENY_SHADER == 0)
}

/// The texture objects the colour and depth targets `state` binds show,
/// a slot with no record or a null view left out, and whether every
/// colour target's texture has its PC copy.
///
/// # Safety
///
/// Each of `state`'s target handles is 0 or a title target slot's 40
/// bytes, whose resource is 0, a live object or memory that is no object
/// of Ravana's.
pub unsafe fn bound_targets(state: &DrawState) -> (Vec<usize>, bool) {
    let colours = state.targets.iter().map(|&handle| (handle, TARGET_TAG));
    let depth = (state.depth != 0).then_some((state.depth, DEPTH_TAG));
    let mut textures = Vec::with_capacity(state.targets.len() + 1);
    let mut on_card = true;
    for (handle, tag) in colours.chain(depth) {
        let Some(record) = (unsafe { target_record(handle, tag) }) else {
            continue;
        };
        let resource = usize::try_from(record.resource).unwrap_or(0);
        if resource == 0 {
            continue;
        }
        let texture = unsafe { description_at(resource) }.is_some_and(|title| title.dimension != 1);
        if tag == TARGET_TAG && texture && unsafe { copies::copy_of(resource, Ask::Peek) }.is_none()
        {
            on_card = false;
        }
        textures.push(resource);
    }
    (textures, on_card)
}

/// Brings up the sources `slots` of the title view heap at `view_heap`
/// for a bake recorded into `list` on `host`: each slot made again on the
/// card for a draw, which makes its texture's copy holding exactly the levels
/// its view asks, a coarser one taken out, never coarse for want of room
/// or for memory not there yet, as the bake keeps what it makes of its
/// sources for the run, and made readable by the list, its texture asked
/// to be uploaded from title memory in the list's own lead-in whatever the
/// staging window has spent, the lead-in holding the bake for the memory
/// of a source no upload filled and keeping a filled one whose memory is
/// partly gone as it is, as [`crate::resource::sources`] says, and wanted
/// in the shader-read states; a texture the registry serves is held for
/// the list as its drain filled it, with no upload asked. The slots
/// brought up; none for no view heap.
pub fn bring_up(host: &Host, list: &mut HostList, view_heap: usize, slots: &[u32]) -> usize {
    if view_heap == 0 {
        return 0;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(view_heap);
    let heap = unsafe { Object::<DescriptorHeap>::state(object) };
    let Some(card) = heap.card_side() else {
        return 0;
    };
    copies::exact_levels(|| {
        for &slot in slots {
            pc::remake_slot(host, &card, heap, slot, true);
            pc::readable(host, list, heap, slot, false);
            if !registry_serves(heap, slot)
                && let Some(texture) = texture_in(heap, slot)
            {
                unsafe { copies::ask_bake_source(list, texture) };
            }
        }
    });
    tell_missing_views(heap, slots);
    slots.len()
}

/// Bake sources found with their memory not all there as their bake was
/// recorded, told by their view, since the start.
static RECORD_TOLD: AtomicU64 = AtomicU64::new(0);

/// The first level, level count and clamp on the level of detail a 2D
/// shader view of a texture asks, from its description's words; none for
/// another view.
fn view_levels(view: &TitleView) -> Option<(u32, u32, f32)> {
    let words: &[u32] = match view {
        TitleView::Resource {
            description: Some(words),
            ..
        } => words,
        TitleView::Placed {
            unordered: false,
            view,
            ..
        } => view,
        _ => return None,
    };
    (words.get(1) == Some(&4)).then(|| (words[4], words[5], f32::from_bits(words[7])))
}

/// Tells, among the first 32, the sources in `slots` of the title view
/// heap `heap` whose memory is not all there as the bake is recorded: the
/// slot, the memory its copy's levels take, and the first level, level
/// count and clamp on the level of detail its view asks.
fn tell_missing_views(heap: &DescriptorHeap, slots: &[u32]) {
    for &slot in slots {
        if RECORD_TOLD.load(Ordering::Relaxed) >= 32 {
            return;
        }
        let Some(texture) = texture_in(heap, slot) else {
            continue;
        };
        let Some((address, size)) = (unsafe { copies::held_span(texture) }) else {
            continue;
        };
        if crate::memory::copy::whole_there(address, size) {
            continue;
        }
        let view = heap
            .handle(slot)
            .and_then(|handle| unsafe { view_at(handle) });
        let (first, levels, clamp) = view.as_ref().and_then(view_levels).unwrap_or((0, 0, 0.0));
        let told = RECORD_TOLD.fetch_add(1, Ordering::Relaxed) + 1;
        tracing::warn!(target: "d3d12", told, slot, address = format_args!("{address:#x}"), size, first, levels, clamp, "a bake's source is not all there as its bake is recorded");
    }
}

/// The words of each constant buffer of the bake draw `ahead`'s last stage
/// that names decoration records, the material's own: all of them, the one
/// at 0x20, the slot of the base texture it starts its colour target from,
/// and those at 0x40 and 0x60, the slots of the bases of its material and
/// specular targets.
fn material_words(ahead: &Ahead<'_>) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    let roots = &ahead.state.graphics;
    let Some(stage) = ahead.pipeline.stages.last() else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    let (mut words, mut bases, mut matte) = (Vec::new(), Vec::new(), Vec::new());
    for binding in stage
        .translation
        .resources
        .iter()
        .filter(|binding| binding.root == RootKind::Table && binding.kind == ResourceKind::Cbv)
    {
        let Some(Root::Table(table)) = roots.get(usize::from(binding.slot)) else {
            continue;
        };
        let Some(handle) = table
            .checked_add(u64::from(binding.table_offset) * 4)
            .and_then(|at| usize::try_from(at).ok())
        else {
            continue;
        };
        if let Some(TitleView::Constant { address, size }) = unsafe { view_at(handle) } {
            let read = words_at(address, u64::from(size));
            if record_range(&read).is_some() {
                bases.extend(read.get(0x20).copied());
                matte.extend([0x40, 0x60].iter().filter_map(|&at| read.get(at).copied()));
                words.extend(read);
            }
        }
    }
    (words, bases, matte)
}

/// Notes the textures of the bake draw `ahead`'s `sources` that its
/// material's constants name, and those that are its base textures, as
/// [`material_words`] names them, so a colour target's base that reads as
/// nothing takes the neutral blank rather than black, and the base of a
/// material or specular target zeros, never the neutral grey.
fn note_bases(ahead: &Ahead<'_>, sources: &[u32]) {
    if ahead.view_heap == 0 {
        return;
    }
    let heap = unsafe {
        Object::<DescriptorHeap>::state(std::ptr::with_exposed_provenance::<c_void>(
            ahead.view_heap,
        ))
    };
    let (words, bases, matte) = material_words(ahead);
    for slot in sources.iter().copied().filter(|slot| words.contains(slot)) {
        let Some(texture) = texture_in(heap, slot) else {
            continue;
        };
        if let Some((address, _)) = unsafe { copies::held_span(texture) } {
            crate::resource::sources::note_material(address as u64);
            if matte.contains(&slot) {
                crate::resource::sources::note_matte(address as u64);
            } else if bases.contains(&slot) {
                crate::resource::sources::note_base(address as u64);
            }
        }
    }
}

/// The sources of the bake draw `ahead` drawing into the texture objects
/// `targets`: the slots of its view heap whose numbers are among its
/// candidate words and that show a texture it may read, a token's texture
/// among them, which is never a target.
fn bake_sources(ahead: &Ahead<'_>, targets: &[usize]) -> Vec<u32> {
    let object = std::ptr::with_exposed_provenance::<c_void>(ahead.view_heap);
    let heap = unsafe { Object::<DescriptorHeap>::state(object) };
    sources(candidate_words(ahead), |word| {
        texture_in(heap, word).is_some_and(|texture| may_source(texture, targets))
            || token_in(heap, word)
    })
}

/// Whether slot `slot` of the title view heap `heap` shows a token's
/// texture through a shader view.
fn token_in(heap: &DescriptorHeap, slot: u32) -> bool {
    let Some(handle) = heap.handle(slot) else {
        return false;
    };
    matches!(
        unsafe { view_at(handle) },
        Some(TitleView::Placed { unordered: false, resource, view })
            if resource[0] != 1 && tokens::is_token(u64::from(view[11]) << 32 | u64::from(view[10]))
    )
}

/// The milliseconds a pass is given for `micros` left, a part of one
/// counting whole.
fn millis(micros: u64) -> u32 {
    u32::try_from(micros.div_ceil(1_000)).unwrap_or(u32::MAX)
}

/// Counts a pass ahead of draws, by `passes`, that `served`; the passes
/// and the bytes asked so far said at powers of two.
fn count(passes: &AtomicU64, served: Served, bake: bool) {
    let bytes = PASS_BYTES.fetch_add(served.bytes, Ordering::Relaxed) + served.bytes;
    let run = passes.fetch_add(1, Ordering::Relaxed) + 1;
    if run.is_power_of_two() {
        tracing::info!(target: "d3d12", bake, passes = run, bytes, complete = served.complete, "texture passes ran ahead of draws");
    }
}

/// The early pass, spec 06 3.19 step 7: the texture events waiting served
/// for `early` milliseconds at most, then the heap texture pass over the
/// title view heap at `view_heap` on `list` with `early` milliseconds and
/// 64 MiB, its uploads landing in the list's lead-in; timed for the parts line.
///
/// # Safety
///
/// `view_heap` is 0 or a live title descriptor heap.
pub unsafe fn early_pass(host: &Host, list: &mut HostList, view_heap: usize, early: u64) -> Served {
    let mut laps = Laps::begin(&PASS_SPENT, &PASS_HELD);
    let budget = Budget {
        milliseconds: millis(early.saturating_mul(1_000)),
        bytes: EARLY_BYTES,
        bake: false,
        frame: false,
    };
    drain_events(host, list, budget.milliseconds);
    let served = unsafe { texture_pass(host, list, view_heap, budget, None) };
    if served.ran {
        count(&EARLY_PASSES, served, false);
    }
    laps.lap(0);
    served
}

/// Sends again the uploads ahead that landed with their copies unfilled,
/// then serves the texture events waiting, in their order, on `list` of
/// `host` for `milliseconds` at most, ahead of a pass.
fn drain_events(host: &Host, list: &mut HostList, milliseconds: u32) {
    crate::resource::ahead::retry();
    let until = Instant::now() + std::time::Duration::from_millis(u64::from(milliseconds));
    crate::resource::events::drain(host, list, Some(until), false);
}

/// The frame's own pass, at the first bind of a frame of the stride table
/// of the title view heap at `view_heap`, as the buffer pass over it runs:
/// the texture events waiting served for its milliseconds at most, then
/// the heap texture pass on `list` with `RAVANA_FRAME_TEXTURES_MS` and the
/// frame's staging bytes, what the frame's other passes asked counted in;
/// timed for the parts line.
///
/// # Safety
///
/// `view_heap` is 0 or a live title descriptor heap.
pub unsafe fn frame_pass(host: &Host, list: &mut HostList, view_heap: usize) -> Served {
    let milliseconds = budget(&FRAME_PASS, FRAME_DEFAULT);
    if milliseconds == 0 {
        return Served::default();
    }
    let mut laps = Laps::begin(&PASS_SPENT, &PASS_HELD);
    let budget = Budget {
        milliseconds: millis(milliseconds.saturating_mul(1_000)),
        bytes: copies::window_bytes(),
        bake: false,
        frame: true,
    };
    drain_events(host, list, budget.milliseconds);
    let served = unsafe { texture_pass(host, list, view_heap, budget, None) };
    if served.ran {
        count(&FRAME_PASSES, served, false);
    }
    laps.lap(1);
    served
}

/// Whether the early pass runs again at a graphics draw after the frame's
/// first, by [`again_due`]: the view heap at `view_heap`'s pick backlog
/// written since its last pass, and the least time between such passes
/// passed since the last, the thread that finds it so taking the turn.
///
/// # Safety
///
/// `view_heap` is 0 or a live title descriptor heap.
unsafe fn again(view_heap: usize) -> bool {
    let every = AGAIN.or(AGAIN_DEFAULT);
    if every <= 0 || !unsafe { heap_pass::has_news(view_heap) } {
        return false;
    }
    let now = u64::try_from(AGAIN_EPOCH.elapsed().as_micros()).unwrap_or(u64::MAX);
    let last = AGAIN_AT.load(Ordering::Relaxed);
    again_due(every, true, (now, last))
        && AGAIN_AT
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
}

/// Whether an early pass runs again `every` milliseconds at least after
/// the last, at `now` microseconds against `last`, the backlog having
/// `news`: never for `every` of 0 or less, nor without news.
pub fn again_due(every: i64, news: bool, (now, last): (u64, u64)) -> bool {
    let Ok(every) = u64::try_from(every) else {
        return false;
    };
    every > 0 && news && now >= last.saturating_add(every.saturating_mul(1_000))
}

/// Whether a bake's pass runs, spec 06 3.19 step 6: with time `left`, at
/// the frame's `first` draw, when not `exact`, or when the texture news
/// `now` differ from those `served` when a pass last served every due slot.
pub fn bake_pass_runs(left: u64, first: bool, exact: bool, (now, served): (u64, u64)) -> bool {
    left > 0 && (first || !exact || now != served)
}

/// The pass ahead of a bake, spec 06 3.19 step 6 on the draw's own `list`
/// over the title view heap at `view_heap`: every texture event waiting
/// served first, its uploads in the list's own submission; marked as
/// baking when exact,
/// the heap texture pass runs as [`bake_pass_runs`] says with what is left
/// of the frame's `bake` milliseconds and 2 GiB, the slots it made shown,
/// the news remembered when it served every due slot; then the bake's
/// `sources` are brought up and the time spent counted. What the pass did.
///
/// # Safety
///
/// `view_heap` is 0 or a live title descriptor heap.
pub unsafe fn bake_pass(
    host: &Host,
    list: &mut HostList,
    view_heap: usize,
    (bake, first): (u64, bool),
    sources: &[u32],
) -> Served {
    let started = Instant::now();
    let mut laps = Laps::begin(&PASS_SPENT, &PASS_HELD);
    crate::resource::events::drain(host, list, None, true);
    let exact = EXACT.on();
    if exact {
        heap_pass::set_baking(true);
    }
    let left = bake
        .saturating_mul(1_000)
        .saturating_sub(BAKE_SPENT.load(Ordering::Relaxed));
    let news = heap_pass::news();
    let mut served = Served::default();
    if bake_pass_runs(
        left,
        first,
        exact,
        (news, SERVED_NEWS.load(Ordering::Relaxed)),
    ) {
        let mut publish = Publish::default();
        let budget = Budget {
            milliseconds: millis(left),
            bytes: BAKE_BYTES,
            bake: true,
            frame: false,
        };
        served = unsafe { texture_pass(host, list, view_heap, budget, Some(&mut publish)) };
        publish.show(host);
        if served.ran {
            count(&BAKE_PASSES, served, true);
        }
        if served.ran && served.complete && exact {
            SERVED_NEWS.store(news, Ordering::Relaxed);
        }
    }
    let brought = bring_up(host, list, view_heap, sources) as u64;
    heap_pass::set_baking(false);
    laps.lap(2);
    let spent = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    BAKE_SPENT.fetch_add(spent, Ordering::Relaxed);
    let bakes = BAKES.fetch_add(1, Ordering::Relaxed) + 1;
    let total = SOURCES.fetch_add(brought, Ordering::Relaxed) + brought;
    if bakes.is_power_of_two() {
        let [
            there,
            waited,
            missing,
            kept,
            partly,
            waited_ms,
            came,
            never,
            mapping,
            ahead,
        ] = crate::resource::sources::counts();
        tracing::info!(target: "d3d12", bakes, sources = total, all_there = there, waited, ran_missing = missing, kept_filled = kept, partly_read = partly, waited_ms, came_later = came, never_came = never, mapping_pending = mapping, through_pending = ahead, "a bake draw's sources are brought up from title memory");
    }
    served
}

/// The hook ahead of a graphics draw, spec 06 3.19: the first graphics
/// draw of a frame runs the early pass, and a bake draw the pass ahead of
/// a bake with its sources brought up, the frame's bake time starting
/// again at its first draw; nothing without a view heap. A bake whose
/// colour targets are not all on the card is dropped, said at powers of
/// two. Whether to draw.
pub fn ahead(ahead: &mut Ahead<'_>) -> bool {
    let (early, bake) = (budget(&EARLY, EARLY_DEFAULT), budget(&BAKE, BAKE_DEFAULT));
    if (early == 0 && bake == 0) || ahead.pipeline.compute {
        return true;
    }
    let frame = crate::queue::presents();
    let first = FRAME.swap(frame, Ordering::Relaxed) != frame;
    if first {
        BAKE_SPENT.store(0, Ordering::Relaxed);
        crate::resource::sources::look_again();
        crate::descriptor::freed::give_back();
    }
    let shaders = ahead
        .pipeline
        .stages
        .iter()
        .map(|stage| stage.shader.short.as_str());
    let baking = bake > 0 && is_bake(shaders, &shape_of(ahead.state));
    let (host, view_heap) = (ahead.host, ahead.view_heap);
    if !baking {
        if early > 0 && view_heap != 0 && (first || unsafe { again(view_heap) }) {
            unsafe { early_pass(host, ahead.list, view_heap, early) };
        }
        return true;
    }
    let (targets, on_card) = unsafe { bound_targets(ahead.state) };
    if !on_card {
        let dropped = DROPPED.fetch_add(1, Ordering::Relaxed) + 1;
        if dropped.is_power_of_two() {
            tracing::warn!(target: "d3d12", dropped, "a bake draw whose targets are not on the card is dropped");
        }
        return false;
    }
    if view_heap != 0 {
        let sources = bake_sources(ahead, &targets);
        note_bases(ahead, &sources);
        unsafe { bake_pass(host, ahead.list, view_heap, (bake, first), &sources) };
    }
    true
}
