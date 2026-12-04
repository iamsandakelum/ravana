//! Texture passes ahead of draws, spec 06 3.19 at its plainest. While it
//! loads, the title bakes its characters' skin and decorations into
//! textures with pixel shaders that pick their sources by index, and a
//! source that is not on the card is baked as nothing, once, for the run.
//! A bake draw is one of the listed bake shaders, or by its shape: no
//! depth, at least four colour targets, the first a square of at least
//! 512 texels. Ahead of one, every texture the draw can pick, a slot whose
//! number is a word of its constants or of its structured buffers' records,
//! is made on the card and brought up from title memory in the list's
//! lead-in, before the draw runs. The first graphics draw of each frame
//! runs the heap texture pass as the early pass, and a bake runs it again
//! within what is left of the frame's bake time, both on the draw's own
//! list, whose lead-in lands their uploads before the draw runs.
//! `RAVANA_EARLY_TEXTURES_MS` (12) and `RAVANA_BAKE_TEXTURES_MS` (1,500)
//! give their budgets, 0 turning each off; with `RAVANA_BAKE_EXACT` (on)
//! a bake's pass runs marked as baking, and after the frame's first draw
//! only when the texture news changed since a pass last served every due
//! slot.

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use ravana_core::switches::{Flag, Number, Rule};

use super::heap_pass::{self, Budget, Publish, Served, texture_pass};
use super::plan::{DESCRIPTOR_DWORDS, TablePlan};
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc;
use crate::descriptor::record::TARGET_TAG;
use crate::descriptor::view::TitleView;
use crate::descriptor::write::{target_record, view_at};
use crate::host::Host;
use crate::list::host::HostList;
use crate::list::state::{DrawState, Root};
use crate::object::Object;
use crate::pipeline::host_build::HostPipeline;
use crate::resource::objects::{buffer_memory_at, description_at};
use ravana_programs::native::ResourceKind;

/// The early pass's budget in milliseconds a frame.
static EARLY: Number = Number::new("RAVANA_EARLY_TEXTURES_MS");

/// The bake passes' budget in milliseconds a frame.
static BAKE: Number = Number::new("RAVANA_BAKE_TEXTURES_MS");

/// The early pass's budget when the switch is unset.
const EARLY_DEFAULT: i64 = 12;

/// The bake passes' budget when the switch is unset.
const BAKE_DEFAULT: i64 = 1_500;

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

/// The most records a bake reads of a structured buffer by its constants.
const MOST_RECORDS: u64 = 256;

/// The bytes of a structured buffer a bake reads when its constants name
/// no records.
const RECORD_BYTES: u64 = 64 << 10;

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

/// Early passes run.
static EARLY_PASSES: AtomicU64 = AtomicU64::new(0);

/// The bytes the passes ahead of draws asked uploads of.
static PASS_BYTES: AtomicU64 = AtomicU64::new(0);

/// A switch's budget in milliseconds, `default` when it is unset; 0 off.
fn budget(switch: &Number, default: i64) -> u64 {
    u64::try_from(switch.or(default)).unwrap_or(0)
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

/// The records a bake reads of a structured buffer of `bytes` with
/// `stride`, by the first and end record the constants `words` name at
/// byte 0x78 and 0x7c: their byte range when end is past first, by at
/// most 256 records, inside the buffer; else its first 64 KiB.
pub fn record_bytes(words: &[u32], stride: u64, bytes: u64) -> (u64, u64) {
    let at = RECORDS_FIRST / 4;
    let named = words.get(at).zip(words.get(at + 1));
    if let Some((&first, &end)) = named {
        let (first, end) = (u64::from(first), u64::from(end));
        if end > first && end - first <= MOST_RECORDS && stride > 0 && end * stride <= bytes {
            return (first * stride, end * stride);
        }
    }
    (0, bytes.min(RECORD_BYTES))
}

/// The words of title memory `[address, address + bytes)`, none where it
/// cannot be read.
fn words_at(address: u64, bytes: u64) -> Vec<u32> {
    let length = usize::try_from(bytes / 4 * 4).unwrap_or(0);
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

/// A structured buffer a bake reads: its title address and bytes and the
/// stride of its records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Records {
    /// Where its first element lies.
    address: u64,
    /// Its bytes from there.
    bytes: u64,
    /// The bytes of a record.
    stride: u64,
}

/// The structured buffer `view` shows, when it shows one: a buffer view
/// with a stride, its first element and count.
fn records_of(view: &TitleView) -> Option<Records> {
    let (TitleView::Resource {
        resource,
        description: Some(words),
    }
    | TitleView::Unordered {
        resource,
        description: Some(words),
        ..
    }) = view
    else {
        return None;
    };
    let (start, length) = unsafe { buffer_memory_at(*resource) }?;
    let first = u64::from(words[4]) | u64::from(words[5]) << 32;
    let stride = u64::from(words[7]);
    let address = start.checked_add(first.checked_mul(stride)?)?;
    let bytes = (u64::from(words[6]) * stride).min(length.saturating_sub(address - start));
    (stride > 0).then_some(Records {
        address,
        bytes,
        stride,
    })
}

/// The words a bake draw's sources are named by: its root constants, the
/// constant buffers its stages read through tables, and the records of
/// the structured buffers they read through tables.
fn candidate_words(ahead: &Ahead<'_>) -> Vec<u32> {
    let roots = &ahead.state.graphics;
    let mut words: Vec<u32> = roots
        .iter()
        .filter_map(|root| match root {
            Root::Constants(values) => Some(values.iter().copied()),
            _ => None,
        })
        .flatten()
        .collect();
    let mut constants = Vec::new();
    let mut buffers = Vec::new();
    for stage in &ahead.pipeline.stages {
        let plan = TablePlan::of(
            &stage.translation.resources,
            &stage.translation.program.views,
        );
        for slot in &plan.slots {
            let Some(Root::Table(table)) = roots.get(usize::from(slot.slot)) else {
                continue;
            };
            for entry in &slot.entries {
                let number = u64::from(entry.offset / DESCRIPTOR_DWORDS);
                let handle = usize::try_from(table + number * 32).unwrap_or(0);
                let Some(view) = (unsafe { view_at(handle) }) else {
                    continue;
                };
                match (entry.kind, &view) {
                    (ResourceKind::Cbv, TitleView::Constant { address, size }) => {
                        constants.push(words_at(*address, u64::from(*size)));
                    }
                    (ResourceKind::Srv | ResourceKind::Uav, view) => {
                        buffers.extend(records_of(view));
                    }
                    _ => {}
                }
            }
        }
    }
    let named = constants.first().cloned().unwrap_or_default();
    for read in &constants {
        words.extend_from_slice(read);
    }
    for records in buffers {
        let (from, to) = record_bytes(&named, records.stride, records.bytes);
        words.extend(words_at(records.address + from, to - from));
    }
    words
}

/// Whether slot `slot` of the title view heap `heap` holds a shader view
/// of a texture: of a texture object, or of a texture placed in title
/// memory.
fn holds_texture(heap: &DescriptorHeap, slot: u32) -> bool {
    let Some(handle) = heap.handle(slot) else {
        return false;
    };
    match unsafe { view_at(handle) } {
        Some(TitleView::Resource { resource, .. }) => unsafe { description_at(resource) }
            .is_some_and(|description| description.dimension != 1),
        Some(TitleView::Placed {
            unordered: false,
            resource,
            ..
        }) => resource[0] != 1,
        _ => false,
    }
}

/// Brings up the sources `slots` of the title view heap at `view_heap`
/// for a bake recorded into `list` on `host`: each slot made on the card
/// for a draw, which makes its texture's copy, and made readable by the
/// list, its texture asked to be uploaded from title memory in the list's
/// lead-in and wanted in the shader-read states. The slots brought up;
/// none for no view heap.
pub fn bring_up(host: &Host, list: &mut HostList, view_heap: usize, slots: &[u32]) -> usize {
    if view_heap == 0 {
        return 0;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(view_heap);
    let heap = unsafe { Object::<DescriptorHeap>::state(object) };
    let Some(card) = heap.card_side() else {
        return 0;
    };
    for &slot in slots {
        pc::rebuild_slot(host, &card, heap, slot, true);
        pc::readable(host, list, heap, slot, false);
    }
    slots.len()
}

/// The sources of the bake draw `ahead`: the slots of its view heap that
/// hold a texture view and whose numbers are among its candidate words.
fn bake_sources(ahead: &Ahead<'_>) -> Vec<u32> {
    let object = std::ptr::with_exposed_provenance::<c_void>(ahead.view_heap);
    let heap = unsafe { Object::<DescriptorHeap>::state(object) };
    sources(candidate_words(ahead), |word| holds_texture(heap, word))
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

/// The early pass, spec 06 3.19 step 7: the heap texture pass over the
/// title view heap at `view_heap` on `list` with `early` milliseconds and
/// 64 MiB, its uploads landing in the list's lead-in.
///
/// # Safety
///
/// `view_heap` is 0 or a live title descriptor heap.
pub unsafe fn early_pass(host: &Host, list: &mut HostList, view_heap: usize, early: u64) -> Served {
    let budget = Budget {
        milliseconds: millis(early.saturating_mul(1_000)),
        bytes: EARLY_BYTES,
        bake: false,
    };
    let served = unsafe { texture_pass(host, list, view_heap, budget, None) };
    if served.ran {
        count(&EARLY_PASSES, served, false);
    }
    served
}

/// Whether a bake's pass runs, spec 06 3.19 step 6: with time `left`, at
/// the frame's `first` draw, when not `exact`, or when the texture news
/// `now` differ from those `served` when a pass last served every due slot.
pub fn bake_pass_runs(left: u64, first: bool, exact: bool, (now, served): (u64, u64)) -> bool {
    left > 0 && (first || !exact || now != served)
}

/// The pass ahead of a bake, spec 06 3.19 step 6 on the draw's own `list`
/// over the title view heap at `view_heap`: marked as baking when exact,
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
    let spent = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    BAKE_SPENT.fetch_add(spent, Ordering::Relaxed);
    let bakes = BAKES.fetch_add(1, Ordering::Relaxed) + 1;
    let total = SOURCES.fetch_add(brought, Ordering::Relaxed) + brought;
    if bakes.is_power_of_two() {
        tracing::info!(target: "d3d12", bakes, sources = total, "a bake draw's sources are brought up from title memory");
    }
    served
}

/// The hook ahead of a graphics draw, spec 06 3.19: the first graphics
/// draw of a frame runs the early pass, and a bake draw the pass ahead of
/// a bake with its sources brought up, the frame's bake time starting
/// again at its first draw; nothing without a view heap. Whether to draw.
pub fn ahead(ahead: &mut Ahead<'_>) -> bool {
    let (early, bake) = (budget(&EARLY, EARLY_DEFAULT), budget(&BAKE, BAKE_DEFAULT));
    if (early == 0 && bake == 0) || ahead.pipeline.compute {
        return true;
    }
    let frame = crate::queue::presents();
    let first = FRAME.swap(frame, Ordering::Relaxed) != frame;
    if first {
        BAKE_SPENT.store(0, Ordering::Relaxed);
    }
    let shaders = ahead
        .pipeline
        .stages
        .iter()
        .map(|stage| stage.shader.short.as_str());
    let baking = bake > 0 && is_bake(shaders, &shape_of(ahead.state));
    if !(baking || first && early > 0) || ahead.view_heap == 0 {
        return true;
    }
    let (host, view_heap) = (ahead.host, ahead.view_heap);
    if baking {
        let sources = bake_sources(ahead);
        unsafe { bake_pass(host, ahead.list, view_heap, (bake, first), &sources) };
    } else {
        unsafe { early_pass(host, ahead.list, view_heap, early) };
    }
    true
}
