//! Slots waiting for their texture's PC copy, spec 05 3.22. A title
//! texture gets its PC copy on first use, and the title writes each
//! texture's views into its view heap when it makes the texture: making
//! their copies then would make every copy at once, so such a slot shows
//! nothing and waits for its texture. Once the texture's copy is made, by
//! a draw or a copy or anything else, the next submission makes the
//! slots still naming it again on the card for a draw, before its lists
//! run. A
//! texture with more than 64 slots waiting, or a small one that only
//! shaders write, has its copy made at once (`RAVANA_UNORDERED_NOW_KB`,
//! 1,024 KiB, bounds the small one's texel bytes, a third more when it has
//! levels). A slot of a token's texture waits for its token alike, made
//! again once the token's texture is ahead of every list that reads it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use ravana_core::switches::Number;

use super::pc;
use super::view::TitleView;
use super::write::view_at;
use crate::resource::copies::{self, Ask, DEPTH_STENCIL, RENDER_TARGET, UNORDERED};
use crate::resource::formats::element;
use crate::resource::objects::description_at;
use crate::resource::tokens;

/// The size in KiB up to which a texture only shaders write has its copy
/// made at once.
static UNORDERED_NOW: Number = Number::new("RAVANA_UNORDERED_NOW_KB");

/// [`UNORDERED_NOW`] when the switch is unset.
const UNORDERED_NOW_DEFAULT: i64 = 1_024;

/// The slots a texture may have waiting before its copy is made at once.
pub const MOST_WAITING: usize = 64;

/// The slots waiting, by texture object: their title handles, each once.
static WAITING: LazyLock<Mutex<HashMap<usize, Vec<usize>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Textures whose copy was made since the last release.
static MADE_LATE: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Whether [`MADE_LATE`] may hold any.
static ANY_LATE: AtomicBool = AtomicBool::new(false);

/// Held through a release, so one returns only once every texture made
/// late before it has its waiting slots made again, whoever took them.
static RELEASING: Mutex<()> = Mutex::new(());

/// Small textures only shaders write whose copies were made at once.
static MADE_NOW: AtomicU64 = AtomicU64::new(0);

/// Whether `texture` is small and only shaders write it: unordered access
/// without target or depth, and its texel bytes, of every array slice and
/// sample with a third more when it has more than one level, within
/// [`UNORDERED_NOW`].
fn small_unordered(texture: usize) -> bool {
    let Some(description) = (unsafe { description_at(texture) }) else {
        return false;
    };
    let flags = description.flags;
    if flags & UNORDERED == 0 || flags & (RENDER_TARGET | DEPTH_STENCIL) != 0 {
        return false;
    }
    let Some((bytes, side)) = element(description.format) else {
        return false;
    };
    let side = side.max(1);
    let level = description
        .width
        .div_ceil(side)
        .saturating_mul(u64::from(description.height).div_ceil(side))
        .saturating_mul(bytes)
        .saturating_mul(u64::from(description.depth_or_array.max(1)))
        .saturating_mul(u64::from(description.samples.max(1)));
    let all = if description.mips == 1 {
        level
    } else {
        level.saturating_add(level / 3)
    };
    let most = u64::try_from(UNORDERED_NOW.or(UNORDERED_NOW_DEFAULT)).unwrap_or(0) << 10;
    all <= most
}

/// Notes that the slot at `handle` holds a view of `texture`, which had no
/// copy when the slot was made: the slot waits for it, once. With more than
/// [`MOST_WAITING`] waiting, or a small texture only shaders write, its copy
/// is made now; a copy made meanwhile counts as made late.
pub fn note(texture: usize, handle: usize) {
    let count = {
        let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
        let handles = waiting.entry(texture).or_default();
        if !handles.contains(&handle) {
            handles.push(handle);
        }
        handles.len()
    };
    if count > MOST_WAITING || small_unordered(texture) {
        if unsafe { copies::copy_of(texture, Ask::Make) }.is_some() {
            let made = MADE_NOW.fetch_add(1, Ordering::Relaxed) + 1;
            if made.is_power_of_two() {
                tracing::info!(target: "d3d12", made, "textures whose slots wait have their copies made at once");
            }
        }
        return;
    }
    if unsafe { copies::copy_of(texture, Ask::Peek) }.is_some() {
        made(texture);
    }
}

/// The texture object a shader or unordered view names, when it is one of
/// Ravana's textures, or the token a placed shader view of a token's
/// texture names, whose slots wait for its texture alike.
fn texture_of(view: &TitleView) -> Option<usize> {
    if let TitleView::Placed {
        unordered: false,
        resource,
        view,
    } = view
    {
        let token = super::view::placed_address(view);
        return (resource[0] != 1 && tokens::is_token(token))
            .then(|| usize::try_from(token).ok())
            .flatten();
    }
    let (TitleView::Resource { resource, .. } | TitleView::Unordered { resource, .. }) = view
    else {
        return None;
    };
    unsafe { description_at(*resource) }
        .is_some_and(|title| title.dimension != 1)
        .then_some(*resource)
}

/// Notes that the slot at `handle`, made not for a draw and showing
/// nothing, holds `view`: a slot whose shader or unordered view names a
/// texture with no PC copy yet waits for it, as [`note`] says.
pub fn note_view(view: &TitleView, handle: usize) {
    if let Some(texture) = texture_of(view)
        && unsafe { copies::copy_of(texture, Ask::Peek) }.is_none()
    {
        note(texture, handle);
    }
}

/// Notes that `texture` got its PC copy: the slots waiting for it are made
/// again at the next release.
pub fn made(texture: usize) {
    MADE_LATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(texture);
    ANY_LATE.store(true, Ordering::Release);
}

/// Makes again on the card for a draw, before a submission's lists run,
/// the slots waiting for the textures whose copies were made since the
/// last release: each in the first registered heap holding it, when that
/// heap has its card side and the slot still names the texture. One
/// release runs at a time, so another thread's that took the textures
/// first has made their slots when this one returns. The image handles
/// waiting for those textures are made again too.
pub fn release() {
    let _releasing = RELEASING.lock().unwrap_or_else(PoisonError::into_inner);
    if !ANY_LATE.swap(false, Ordering::AcqRel) {
        return;
    }
    let late = std::mem::take(&mut *MADE_LATE.lock().unwrap_or_else(PoisonError::into_inner));
    let Some(host) = crate::host::host() else {
        return;
    };
    super::image_handles::made_late(host, &late);
    for texture in late {
        let handles = WAITING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&texture)
            .unwrap_or_default();
        for handle in handles {
            super::heap::holding(handle, |heap, slot| {
                let names = unsafe { view_at(handle) }
                    .as_ref()
                    .and_then(texture_of)
                    .is_some_and(|named| named == texture);
                if names && let Some(card) = heap.made_card_side() {
                    pc::rebuild_slot(host, &card, heap, slot, true);
                }
            });
        }
    }
}

/// Forgets what waits for `texture`, as its object goes: an object made
/// later at its address starts with nothing waiting and nothing made late,
/// no image handle waiting either.
pub fn forget(texture: usize) {
    super::image_handles::forget(texture);
    WAITING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&texture);
    MADE_LATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|&late| late != texture);
}

/// The slots waiting for `texture`.
pub fn waiting(texture: usize) -> usize {
    WAITING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&texture)
        .map_or(0, Vec::len)
}
