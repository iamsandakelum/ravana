//! Held levels, spec 07 3.5 at its plainest. A title that places a texture
//! in its own memory describes every level but views it from the first
//! level it holds, the larger levels' memory being the next texture's or
//! not mapped at all; the copy of such a texture holds only the levels from
//! the first one viewed. A view asking a level its copy does not hold grows
//! it: the copy leaves the texture's slot for one holding the levels asked,
//! the slots showing the old copy keep it until the new one is filled, and
//! once the submission that filled it has run they are made again. Copies
//! taken out are kept a second and four frames, as a thread that has just
//! looked one up may yet record a use of it.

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

/// How long a copy taken out is kept, in milliseconds.
const HELD_COPY_MS: u64 = 1_000;

/// The frames a copy taken out is kept at least.
const HELD_COPY_FRAMES: u64 = 4;

/// A copy taken out of its texture's slot for a copy with more levels.
#[derive(Debug)]
struct Taken {
    /// The title texture.
    resource: usize,
    /// The copy.
    copy: Arc<PcTexture>,
    /// When it was taken out, in the sweep's milliseconds.
    at: u64,
    /// The frame it was taken out in.
    frame: u64,
}

/// Copies taken out of their textures' slots for copies with more levels.
static REPLACED: Mutex<Vec<Taken>> = Mutex::new(Vec::new());

/// Copies made in place of ones with fewer levels whose slots wait to be
/// made again once they are filled, with their title textures.
static GROWN: Mutex<Vec<(usize, Weak<PcTexture>)>> = Mutex::new(Vec::new());

/// Copies made holding fewer levels than their textures, the bytes they
/// took, and the bytes whole copies would have taken.
static HELD_MADE: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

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
    let filled = description.flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) == 0;
    filled
        && description.dimension == 3
        && description.depth_or_array <= 1
        && levels(description) > 1
        && description.samples <= 1
        && layout(description)
            .is_some_and(|texture| texture.planes.len() == 1 && !texture.swizzle.xor())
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

/// Keeps `copy`, taken out of the slot of the title texture at
/// `resource` for one with more levels, a second and four frames.
pub fn replaced(resource: usize, copy: Arc<PcTexture>) {
    let now = super::room::now_ms();
    let frame = crate::queue::presents();
    REPLACED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Taken {
            resource,
            copy,
            at: now,
            frame,
        });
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

/// The copy taken out last of the slot of the title texture at
/// `resource`, while it is kept.
pub fn latest(resource: usize) -> Option<Arc<PcTexture>> {
    REPLACED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .rev()
        .find(|taken| taken.resource == resource)
        .map(|taken| Arc::clone(&taken.copy))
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

/// After a submission has run: the slots showing copies that grown copies,
/// filled now, replaced are made again from their records, and the copies
/// taken out a second and four frames ago are let go, but for those whose
/// grown copies wait to be filled.
pub fn settle(host: &Host) {
    let (filled, waiting) = {
        let mut grown = GROWN.lock().unwrap_or_else(PoisonError::into_inner);
        let mut filled = HashSet::new();
        let mut waiting = HashSet::new();
        grown.retain(|(resource, copy)| match copy.upgrade() {
            Some(copy) if copy.filled() => {
                copy.settle();
                filled.insert(*resource);
                false
            }
            Some(_) => {
                waiting.insert(*resource);
                true
            }
            None => false,
        });
        (filled, waiting)
    };
    let now = super::room::now_ms();
    let frame = crate::queue::presents();
    let old: HashSet<usize> = {
        let mut replaced = REPLACED.lock().unwrap_or_else(PoisonError::into_inner);
        let old = replaced
            .iter()
            .filter(|taken| filled.contains(&taken.resource))
            .map(|taken| Arc::as_ptr(&taken.copy).addr())
            .collect();
        replaced.retain(|taken| {
            waiting.contains(&taken.resource)
                || now < taken.at.saturating_add(HELD_COPY_MS)
                || frame < taken.frame.saturating_add(HELD_COPY_FRAMES)
        });
        old
    };
    if !old.is_empty() {
        crate::descriptor::pc::remake_holding(host, |copy| old.contains(&Arc::as_ptr(copy).addr()));
    }
}
