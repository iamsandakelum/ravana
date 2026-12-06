//! Held levels, spec 07 3.5 at its plainest. A title that places a texture
//! in its own memory describes every level but views it from the first
//! level it holds, the larger levels' memory being the next texture's or
//! not mapped at all; the copy of such a texture holds only the levels from
//! the first one viewed. A view asking a level its copy does not hold grows
//! it: the copy leaves the texture's slot for one holding the levels asked,
//! the slots showing the old copy keep it until the new one is filled, and
//! once the submission that filled it has run they are made again. The
//! copy taken out is kept beside the texture's own until then, so a
//! texture made later at a freed one's address never shows its copy.

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use ravana_core::switches::{Flag, Rule};
use ravana_formats::layout::Layout;

use super::copies::{DEPTH_STENCIL, PcTexture, RENDER_TARGET, UNORDERED};
use super::formats::{ResourceDescription, layout, levels};
use crate::host::Host;

/// Whether copies hold only the levels viewed: `RAVANA_HELD_LEVELS`, on
/// unless 0.
static HELD: Flag = Flag::new("RAVANA_HELD_LEVELS", Rule::OnUnlessZero);

/// The most detailed level a view may name as its first.
pub const MOST_FIRST: u32 = 15;

/// Copies made in place of ones with fewer levels whose slots wait to be
/// made again once they are filled, with their title textures.
static GROWN: Mutex<Vec<(usize, Weak<PcTexture>)>> = Mutex::new(Vec::new());

/// Copies made holding fewer levels than their textures, the bytes they
/// took, and the bytes whole copies would have taken.
static HELD_MADE: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// Why a copy of a title texture starts at the level it starts at, for
/// the census of held levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// The texture lies in a block of its own, not memory the title placed
    /// it in.
    NotPlaced,
    /// Held levels are off, or the texture is the alias of one the card
    /// writes.
    Off,
    /// The texture is rendered to, holds depth or is written.
    Written,
    /// Not 2D, more than one slice, one level, or more than one sample.
    Shape,
    /// Without a console layout, or with more than one plane.
    Planes,
    /// Laid out in a mode whose addresses hang on the console's pipes.
    Pipes,
    /// No view asked for a level and no slot of a view heap views it.
    Unknown,
    /// A view asked for the first level.
    Wanted,
    /// A slot of a view heap views it from the first level.
    Viewed,
    /// Its first level asked is above 0, but no level above 0 is one the
    /// host can have as its first.
    Rounded,
    /// Held from a level above 0.
    Held,
}

impl Start {
    /// Whether a copy starting for this cause may hold only some levels:
    /// placed, held levels on, no alias the card writes, and a shape that
    /// can.
    pub const fn may_hold(self) -> bool {
        matches!(
            self,
            Self::Unknown | Self::Wanted | Self::Viewed | Self::Rounded | Self::Held
        )
    }
}

/// The largest side, in texels, a copy made while the card has no room
/// starts at: 1024, as a face or a beard at 256 loses its detail and the
/// cover of its hair.
const COARSE_SIDE: u64 = 1024;

/// The copies of a sweep that grow from a coarse start at most.
pub const MOST_GROWN: usize = 256;

/// Copies made coarse while the card had no room, with their title
/// textures, to grow once it has room again.
static COARSE: Mutex<Vec<(usize, Weak<PcTexture>)>> = Mutex::new(Vec::new());

/// Copies made coarse so far, and those a sweep grew.
static COARSE_COUNTS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Copies made from a coarser level than their views ask, the memory of
/// the finer levels not all there, with their title textures, to grow as
/// it comes.
static FLOORED: Mutex<Vec<(usize, Weak<PcTexture>)>> = Mutex::new(Vec::new());

/// Copies so made since the start, and those a sweep grew.
static FLOORED_COUNTS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// The copies made so that one sweep looks at, at most, whether the memory
/// of their finer levels came.
pub const MOST_LOOKED: usize = 256;

/// The frames between two sweeps of those copies after submissions run.
const FLOORED_FRAMES: u64 = 4;

/// The frame those copies were last swept in after a submission ran.
static FLOORED_SWEPT: AtomicU64 = AtomicU64::new(0);

/// The causes [`Start`] tells apart.
const STARTS: usize = 11;

/// Copies made since the start, by why they start where they do.
static STARTED: [AtomicU64; STARTS] = [const { AtomicU64::new(0) }; STARTS];

/// The title's views of placed textures with more than one level since
/// the start: 2D ones from level 0, 1, 2 and 3 or more; 2D arrays from 0
/// and above it; others from 0 and above it.
static VIEWED: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// Whether the census of held levels was given to the meter.
static TELLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Gives the census to the meter, once.
fn tell() {
    if !TELLING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
}

/// Counts a copy made starting where it does for `start`.
pub fn note_start(start: Start) {
    tell();
    STARTED[start as usize].fetch_add(1, Ordering::Relaxed);
}

/// Copies made whole as a view asked for level 0 of a texture every slot
/// of a view heap views from a level above it.
static WANTED_BELOW_VIEWED: AtomicU64 = AtomicU64::new(0);

/// The first copies so made told one by one.
const BELOW_TOLD: u64 = 16;

/// Notes a copy of the placed texture at `address` described as
/// `description` made whole as a view asked for its level 0 while every
/// slot of a view heap views it from level `viewed`: counted, the first
/// 16 told.
pub fn note_wanted_below(address: u64, description: &ResourceDescription, viewed: u32) {
    let seen = WANTED_BELOW_VIEWED.fetch_add(1, Ordering::Relaxed) + 1;
    if seen <= BELOW_TOLD {
        tracing::info!(target: "d3d12", seen, address = format_args!("{address:#x}"), format = description.format, width = description.width, height = description.height, levels = description.mips, viewed, "a copy made whole as a view asked for level 0 of a texture the heaps view from above it");
    }
}

/// Counts a view the title wrote of a placed texture of `levels` levels,
/// of view dimension `dimension` from level `first`; textures of one level
/// are left out.
pub fn note_view(dimension: u32, first: u32, levels: u32) {
    if levels <= 1 {
        return;
    }
    tell();
    if let Some(count) = VIEWED.get(view_bucket(dimension, first)) {
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// Where the census counts a view of dimension `dimension` from level
/// `first`: 2D views at their first level, 3 for any from 3 on; 2D arrays
/// at 4 from level 0 and 5 above it; others at 6 from level 0 and 7 above
/// it.
pub fn view_bucket(dimension: u32, first: u32) -> usize {
    match (dimension, first) {
        (4, first) => usize::try_from(first.min(3)).unwrap_or(3),
        (5, 0) => 4,
        (5, _) => 5,
        (_, 0) => 6,
        _ => 7,
    }
}

/// Tells, on the meter's longer lines, the census of held levels: copies
/// made by why they start where they do, those made whole while every
/// slot viewed the texture above level 0, those whose stand-ins were let
/// show them still unfilled, those made from coarser levels than their
/// views ask as the finer ones' memory was not there and those of them
/// grown since, those taken out unfilled for coarser ones, those whose
/// blank a list read before any upload filled them, and those still
/// unfilled two seconds after their making; and the
/// title's views of placed textures with levels by their first level;
/// nothing before either was counted.
fn speak(_frames: u64, long: bool) {
    if !long {
        return;
    }
    let started = STARTED
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed));
    let viewed = VIEWED.each_ref().map(|count| count.load(Ordering::Relaxed));
    tracing::info!(
        target: "d3d12",
        not_placed = started[Start::NotPlaced as usize],
        off = started[Start::Off as usize],
        written = started[Start::Written as usize],
        shape = started[Start::Shape as usize],
        planes = started[Start::Planes as usize],
        pipes = started[Start::Pipes as usize],
        first_unknown = started[Start::Unknown as usize],
        wanted_first = started[Start::Wanted as usize],
        viewed_first = started[Start::Viewed as usize],
        rounded_down = started[Start::Rounded as usize],
        held = started[Start::Held as usize],
        wanted_below_viewed = WANTED_BELOW_VIEWED.load(Ordering::Relaxed),
        stand_ins_released_unfilled = super::ahead::released_unfilled(),
        coarse_for_memory = FLOORED_COUNTS[0].load(Ordering::Relaxed),
        coarse_for_memory_grown = FLOORED_COUNTS[1].load(Ordering::Relaxed),
        taken_out_unfilled = super::copies::coarsened_count(),
        blanked = super::copies::blanked_count(),
        stuck_unfilled = super::copies::stuck_count(),
        "copies of the title's textures made since the start, by why they start at the level they do"
    );
    tracing::info!(
        target: "d3d12",
        d2_from_0 = viewed[0],
        d2_from_1 = viewed[1],
        d2_from_2 = viewed[2],
        d2_from_3_on = viewed[3],
        array_from_0 = viewed[4],
        array_above_0 = viewed[5],
        other_from_0 = viewed[6],
        other_above_0 = viewed[7],
        "views of placed textures with levels the title wrote since the start, by their first level"
    );
}

thread_local! {
    /// Whether the view this thread made last showed a copy other than its
    /// texture's own, one taken out for a grown copy not yet filled.
    static INTERIM: Cell<bool> = const { Cell::new(false) };
}

/// Notes whether the view this thread just made showed a copy other than
/// its texture's own.
pub fn note_interim(interim: bool) {
    INTERIM.with(|cell| cell.set(interim));
}

/// Whether the view this thread made last showed a copy other than its
/// texture's own, the note cleared; such a slot is made again at its next
/// asking.
pub fn take_interim() -> bool {
    INTERIM.with(|cell| cell.replace(false))
}

/// Whether copies hold only the levels viewed.
pub fn on() -> bool {
    HELD.on()
}

/// Whether a texture of `description` may hold only some of its levels:
/// game-filled, with no target, depth or unordered access asked; 2D, one
/// slice, more than one level, single-sampled, one plane, and laid out in
/// a mode whose addresses do not hang on the console's pipes.
pub fn shape_fits(description: &ResourceDescription) -> bool {
    unfit(description).is_none()
}

/// Which rule of [`shape_fits`] a texture of `description` breaks first:
/// written, its shape, its planes or its pipes; none when it fits.
pub fn unfit(description: &ResourceDescription) -> Option<Start> {
    if description.flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) != 0 {
        return Some(Start::Written);
    }
    if description.dimension != 3
        || description.depth_or_array > 1
        || levels(description) <= 1
        || description.samples > 1
    {
        return Some(Start::Shape);
    }
    let Some(texture) = layout(description).filter(|texture| texture.planes.len() == 1) else {
        return Some(Start::Planes);
    };
    texture.swizzle.xor().then_some(Start::Pipes)
}

/// The level a view from `first` reads title memory from, spec 07 3.5: 0
/// unless `plane` has one slice and levels; else `first`, held to the
/// first level of the tail and the last level, when the bytes from it on
/// are fewer than the plane's; else 0.
pub fn read_from(plane: &Layout, first: u32) -> u32 {
    let Some(last) = plane.mips.len().checked_sub(1) else {
        return 0;
    };
    if plane.slices != 1 || last == 0 {
        return 0;
    }
    let last = u32::try_from(last).unwrap_or(0);
    let first = first.min(plane.first_tail_mip).min(last);
    if plane.bytes_from(first) < plane.size {
        first
    } else {
        0
    }
}

/// The level a copy of a texture of `description` starts at for views
/// from `first`, spec 07 3.5: 0 for views from the first level or a shape
/// that does not fit; else the level title memory is read from, held to
/// the last level and stepped down until both its sides are whole blocks
/// of the format.
pub fn base_level(description: &ResourceDescription, first: u32) -> u32 {
    if first == 0 || !shape_fits(description) {
        return 0;
    }
    let Some(texture) = layout(description) else {
        return 0;
    };
    let Some(plane) = texture.planes.first().map(|plane| &plane.layout) else {
        return 0;
    };
    let block = u64::from(plane.desc.block.max(1));
    let last = levels(description).saturating_sub(1);
    let mut base = read_from(plane, first.min(MOST_FIRST)).min(last);
    while base > 0 {
        let width = description.width >> base;
        let height = u64::from(description.height >> base);
        if width > 0 && height > 0 && width.is_multiple_of(block) && height.is_multiple_of(block) {
            break;
        }
        base -= 1;
    }
    base
}

/// The level a copy of a texture of `description` that would start at
/// `base` starts at while the card has no room, blurred rather than left
/// out until room comes back: the first level from `base` on whose sides
/// are 1024 texels or fewer, as [`base_level`] holds it; `base` for a shape
/// that cannot hold some levels.
pub fn coarse_base(description: &ResourceDescription, base: u32) -> u32 {
    if !shape_fits(description) {
        return base;
    }
    let last = levels(description).saturating_sub(1);
    let mut first = base;
    while first < last
        && (description.width >> first).max(u64::from(description.height >> first)) > COARSE_SIDE
    {
        first += 1;
    }
    base_level(description, first).max(base)
}

/// The most bytes of the console's layout a copy made small for want of
/// room holds: 256 KiB, a 256 by 256 texture of a byte a texel with its
/// smaller levels.
pub const SMALL_MOST: u64 = 256 << 10;

/// The level a copy of a texture of `description` that would start at
/// `base` starts at while the card has no room and textures the title
/// shows are never held back: the first level from
/// `base` on whose levels, with every smaller one, take [`SMALL_MOST`] or
/// fewer bytes of the console's layout, as [`base_level`] holds it, the
/// last level when none does; `base` for a shape that cannot hold some
/// levels, which is made whole.
pub fn small_base(description: &ResourceDescription, base: u32) -> u32 {
    if !shape_fits(description) {
        return base;
    }
    let Some(texture) = layout(description) else {
        return base;
    };
    let Some(plane) = texture.planes.first().map(|plane| &plane.layout) else {
        return base;
    };
    let last = levels(description).saturating_sub(1);
    let first = (base..=last)
        .find(|&level| plane.bytes_from(read_from(plane, level)) <= SMALL_MOST)
        .unwrap_or(last);
    base_level(description, first).max(base)
}

/// Notes `copy` of the title texture at `resource`, made coarse while the
/// card had no room, to grow once it has room; told at the first and each
/// power of two.
pub fn note_coarse(resource: usize, copy: &Arc<PcTexture>) {
    COARSE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((resource, Arc::downgrade(copy)));
    let made = COARSE_COUNTS[0].fetch_add(1, Ordering::Relaxed) + 1;
    if made.is_power_of_two() {
        tracing::info!(target: "d3d12", made, grown = COARSE_COUNTS[1].load(Ordering::Relaxed), "copies of the title's textures made coarse while the card had no room");
    }
}

/// Grows the copies made coarse while the card had no room, the card
/// having room again: the slots of the visible view heaps showing those
/// their textures still name are made again for draws, which takes each
/// out for one holding the levels its views ask, shown once filled, as a
/// view asking a level its copy lacks does; up to `most` of them, the rest
/// kept for the next sweep, those gone or let go forgotten. The descriptor
/// rounds stay held off by the caller, the sweep inside a submission's
/// turn, whose hold taken again here waited for itself and stopped the
/// line for good (combined-17 at 62.5 s); none while the pool's budget
/// lets no card block be made, as copies grown then could take no block
/// and would be made small again. The copies grown.
pub fn grow_coarse(host: &Host, most: usize) -> usize {
    if !super::pool::card_block_fits() {
        return 0;
    }
    let listed = std::mem::take(&mut *COARSE.lock().unwrap_or_else(PoisonError::into_inner));
    let mut alive = Vec::new();
    let mut kept = Vec::new();
    for (resource, weak) in listed {
        let Some(copy) = weak.upgrade() else {
            continue;
        };
        if !unsafe { super::copies::names(resource, &copy) } {
            continue;
        }
        if alive.len() < most {
            alive.push(copy);
        } else {
            kept.push((resource, weak));
        }
    }
    COARSE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(kept);
    if alive.is_empty() {
        return 0;
    }
    let picked: HashSet<usize> = alive.iter().map(|copy| Arc::as_ptr(copy).addr()).collect();
    crate::descriptor::pc::remake_holding(host, |copy| picked.contains(&Arc::as_ptr(copy).addr()));
    drop(alive);
    let grown = picked.len();
    COARSE_COUNTS[1].fetch_add(u64::try_from(grown).unwrap_or(u64::MAX), Ordering::Relaxed);
    grown
}

/// The first base level from `base` on of a copy of a texture of
/// `description` laid out as `texture` whose memory `there` finds all
/// there, asked with the bytes from the texture's start that such a copy
/// reads, which hold that level and every smaller one: each first level
/// from `base` to the last tried in turn as [`base_level`] holds it, a base
/// it steps below `base` passed over; none when no level's memory is all
/// there.
pub fn first_there(
    description: &ResourceDescription,
    texture: &ravana_formats::Texture,
    base: u32,
    there: impl Fn(u64) -> bool,
) -> Option<u32> {
    let last = levels(description).saturating_sub(1);
    let mut tried = u32::MAX;
    for first in base..=last {
        let held = base_level(description, first);
        if held < base || held == tried {
            continue;
        }
        tried = held;
        if there(super::copies::held_bytes(texture, held)) {
            return Some(held);
        }
    }
    None
}

/// Notes `copy` of the title texture at `resource`, made from a coarser
/// level than its views ask as the memory of the finer levels was not all
/// there, to grow as it comes; told at the first and each power of two.
pub fn note_floored(resource: usize, copy: &Arc<PcTexture>) {
    tell();
    FLOORED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((resource, Arc::downgrade(copy)));
    let made = FLOORED_COUNTS[0].fetch_add(1, Ordering::Relaxed) + 1;
    if made.is_power_of_two() {
        tracing::info!(target: "d3d12", made, grown = FLOORED_COUNTS[1].load(Ordering::Relaxed), "copies of the title's textures made from coarser levels as the finer ones' memory was not all there");
    }
}

/// Grows the copies made from coarser levels than their views ask whose
/// finer levels' memory came, looking at up to `most` of them, those not
/// looked at first next time: each whose texture's floor
/// [`super::copies::floor_lifted`] lifts has the slots of the visible view
/// heaps showing it made again for draws, which takes it out for one
/// holding the levels now there, shown once filled, as a view asking a
/// level its copy lacks does; those gone, let go or no longer held coarse
/// are forgotten. The copies grown.
pub fn grow_floored(host: &Host, most: usize) -> usize {
    let listed = std::mem::take(&mut *FLOORED.lock().unwrap_or_else(PoisonError::into_inner));
    let mut unlooked = Vec::new();
    let mut waiting = Vec::new();
    let mut alive = Vec::new();
    for (resource, weak) in listed {
        let Some(copy) = weak.upgrade() else {
            continue;
        };
        if alive.len() + waiting.len() >= most {
            unlooked.push((resource, weak));
            continue;
        }
        match unsafe { super::copies::floor_lifted(resource, &copy) } {
            Some(true) => alive.push(copy),
            Some(false) => waiting.push((resource, weak)),
            None => {}
        }
    }
    {
        let mut floored = FLOORED.lock().unwrap_or_else(PoisonError::into_inner);
        let newer = std::mem::take(&mut *floored);
        floored.extend(unlooked);
        floored.extend(waiting);
        floored.extend(newer);
    }
    if alive.is_empty() {
        return 0;
    }
    let picked: HashSet<usize> = alive.iter().map(|copy| Arc::as_ptr(copy).addr()).collect();
    crate::descriptor::pc::remake_holding(host, |copy| picked.contains(&Arc::as_ptr(copy).addr()));
    drop(alive);
    let grown = picked.len();
    FLOORED_COUNTS[1].fetch_add(u64::try_from(grown).unwrap_or(u64::MAX), Ordering::Relaxed);
    grown
}

/// The coarsest base level of a copy of a texture of `description`: that
/// of its last level, as [`base_level`] holds it.
pub fn coarsest(description: &ResourceDescription) -> u32 {
    base_level(description, levels(description).saturating_sub(1))
}

/// `description` cut to start at level `base`: its sides halved that many
/// times, at least 1, and the levels from `base` on.
pub fn cut(description: &ResourceDescription, base: u32) -> ResourceDescription {
    if base == 0 {
        return *description;
    }
    let levels = levels(description).saturating_sub(base).max(1);
    ResourceDescription {
        width: (description.width >> base).max(1),
        height: (description.height >> base).max(1),
        mips: u16::try_from(levels).unwrap_or(1),
        ..*description
    }
}

/// Counts a copy made holding the levels from `base` on, which took
/// `bytes` where the whole texture of `description` would have taken
/// `whole`; told at the first and each power of two.
pub fn count(base: u32, bytes: u64, whole: u64) {
    if base == 0 {
        return;
    }
    let made = HELD_MADE[0].fetch_add(1, Ordering::Relaxed) + 1;
    let held = HELD_MADE[1].fetch_add(bytes, Ordering::Relaxed) + bytes;
    let wholes = HELD_MADE[2].fetch_add(whole, Ordering::Relaxed) + whole;
    if made.is_power_of_two() {
        tracing::info!(target: "d3d12", made, mib = held >> 20, whole_mib = wholes >> 20, "copies holding only the levels the title views");
    }
}

/// Notes `copy`, made in place of one with fewer levels for the title
/// texture at `resource`, so the slots showing the old one are made again
/// once it is filled.
pub fn grown(resource: usize, copy: &Arc<PcTexture>) {
    GROWN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((resource, Arc::downgrade(copy)));
}

/// The copy taken out last of the slot of the live title texture at
/// `resource`, while the copy that replaced it waits to be filled.
pub fn latest(resource: usize) -> Option<Arc<PcTexture>> {
    unsafe { super::copies::replaced_of(resource) }
}

/// The copy views of the title texture at `resource` show while its copy
/// is `copy`: the copy it replaced while `copy` is a grown one no upload
/// has filled yet, else `copy`.
pub fn shown(resource: usize, copy: &Arc<PcTexture>) -> Arc<PcTexture> {
    if !copy.is_grown() || copy.filled() {
        return Arc::clone(copy);
    }
    latest(resource).unwrap_or_else(|| Arc::clone(copy))
}

/// After a submission has run: the copies made coarse while their finer
/// levels' memory was not there grow once it is, looked at every 4 frames
/// at most; the slots showing copies that grown copies, filled now,
/// replaced are made again from their records, the copies replaced given
/// up by their textures; grown copies of textures let go or no longer
/// named are forgotten.
pub fn settle(host: &Host) {
    let frame = crate::queue::presents();
    let swept = FLOORED_SWEPT.load(Ordering::Relaxed);
    if frame >= swept + FLOORED_FRAMES
        && FLOORED_SWEPT
            .compare_exchange(swept, frame, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        grow_floored(host, MOST_LOOKED);
    }
    let filled: Vec<(usize, Arc<PcTexture>)> = {
        let mut grown = GROWN.lock().unwrap_or_else(PoisonError::into_inner);
        let mut filled = Vec::new();
        grown.retain(|(resource, copy)| match copy.upgrade() {
            Some(copy) if copy.filled() => {
                copy.settle();
                filled.push((*resource, copy));
                false
            }
            Some(_) => true,
            None => false,
        });
        filled
    };
    let old: Vec<Arc<PcTexture>> = filled
        .iter()
        .filter_map(|(resource, copy)| unsafe { super::copies::give_up_replaced(*resource, copy) })
        .collect();
    if old.is_empty() {
        return;
    }
    let picked: HashSet<usize> = old.iter().map(|copy| Arc::as_ptr(copy).addr()).collect();
    crate::descriptor::pc::remake_holding(host, |copy| picked.contains(&Arc::as_ptr(copy).addr()));
    drop(old);
}
