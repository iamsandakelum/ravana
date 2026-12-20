//! The textures image handles show, kept with no draw readying them, as a
//! program reading textures through their records names none to its bind
//! where nothing is readied for them (`crate::draw::images::unreadied`).
//! Each submission whose lists read handles keeps them on the first such
//! list, ahead of its lead-in:
//!
//! - a texture whose copy a handle's view waited for, one of the game's
//!   texture objects or a placed texture the texture events leave alone, a
//!   token's apart: its copy is made and its upload asked ahead of the
//!   lists, as the events make a placed texture's; the handle is made again
//!   once the copy is made (`super::super::waits`) and shown once its
//!   upload is on the card (`RAVANA_SHOW_AFTER`). A copy left unfilled is
//!   asked again at the submissions after, 256 at most each;
//! - a texture the processor fills, in the game's write-combined memory,
//!   whose copy a handle shows: its upload is asked in the list's lead-in
//!   and decided there, as a draw's readying asked it, so the picture
//!   follows the processor's writes with no draw asking for it;
//! - a placed texture a handle shows: once a frame 32 such handles are
//!   looked at in turn, and one whose memory is unmapped keeps what it
//!   shows until `RAVANA_TEXTURE_AWAY_MS` has passed with the same record
//!   (`crate::draw::away`), then shows its kind's null, its copy let go
//!   once no list may read it. The handles so nulled are looked at each
//!   frame, and one whose memory is mapped again is made again, its copy's
//!   upload asked.
//!
//! A texture object that goes forgets what was kept of it. A line a second
//! counts the copies made for handles, the uploads asked of the processor's
//! textures, the handles nulled for memory away and made again on its
//! return, and the textures kept now.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError, Weak};
use std::time::Instant;

use super::{AGAIN, Images, waited_for};
use crate::descriptor::handles::Handle;
use crate::descriptor::view::{TitleView, placed_address};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::census::Class;
use crate::resource::copies::{self, Ask, DEPTH_STENCIL, PcTexture, RENDER_TARGET, UNORDERED};
use crate::resource::tokens;

/// The unfilled copies a submission asks again for at most.
const MOST_AGAIN: usize = 256;

/// The handles showing placed textures looked at for memory away a frame.
const LOOKS: usize = 32;

/// The heap the handles' notes of memory away are kept under, beside the
/// title heaps' slots' (`crate::draw::away`).
const AWAY_HEAP: usize = usize::MAX;

/// A handle showing a placed texture: the handle, the texture's address and
/// its object.
type PlacedShown = (Handle, u64, usize);

/// The handles showing placed textures and those made null for their
/// memory away.
#[derive(Debug, Default)]
struct Placed {
    /// The handles showing placed textures, by number, looked at in turn.
    shown: BTreeMap<u32, PlacedShown>,
    /// The number the next look starts at.
    next: u32,
    /// The handles made null for memory away, looked at each frame.
    away: Vec<PlacedShown>,
}

impl Placed {
    /// The next `count` handles showing placed textures, in turn from where
    /// the last look ended, wrapping round once.
    fn next_looks(&mut self, count: usize) -> Vec<PlacedShown> {
        let mut looked: Vec<PlacedShown> = self
            .shown
            .range(self.next..)
            .take(count)
            .map(|(_, &shown)| shown)
            .collect();
        if looked.len() < count {
            let more = count - looked.len();
            let first = looked
                .first()
                .map_or(u32::MAX, |&(handle, ..)| handle.number);
            looked.extend(
                self.shown
                    .range(..first.min(self.next))
                    .take(more)
                    .map(|(_, &shown)| shown),
            );
        }
        self.next = looked
            .last()
            .map_or(0, |&(handle, ..)| handle.number.saturating_add(1));
        looked
    }
}

/// What is kept of the textures the handles show.
#[derive(Debug, Default)]
pub(super) struct Textures {
    /// The texture objects whose copies handles' views waited for, each
    /// once.
    wanted: Mutex<Vec<usize>>,
    /// Whether any may be wanted, read with no lock.
    any_wanted: AtomicBool,
    /// Copies whose uploads were asked and have not filled them, with
    /// their texture objects.
    unfilled: Mutex<Vec<(usize, Weak<PcTexture>)>>,
    /// The processor's textures in write-combined memory whose copies
    /// handles show, with those copies.
    written: Mutex<Vec<(usize, Weak<PcTexture>)>>,
    /// Whether any may be kept for the processor's writes, read with no
    /// lock.
    any_written: AtomicBool,
    /// The handles showing placed textures.
    placed: Mutex<Placed>,
    /// The frame the last look for memory away ran in, plus one.
    looked: AtomicU64,
}

/// `mutex` locked, its poison ignored.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `copy` holds a texture the processor fills, in the game's
/// write-combined memory, uploads filling the copy.
fn processor_filled(copy: &PcTexture) -> bool {
    filled_by_uploads(copy)
        && crate::memory::census::of(copy.title_address(), 1, false) == Class::WriteCombined
}

impl Textures {
    /// Notes that a handle's view waits for the copy of the texture object
    /// `texture`, made at the next submission reading handles.
    pub(super) fn want(&self, texture: usize) {
        let mut wanted = lock(&self.wanted);
        if !wanted.contains(&texture) {
            wanted.push(texture);
        }
        self.any_wanted.store(true, Ordering::Release);
    }

    /// Notes that `handle` shows its view of `view` over `copy`, where
    /// nothing is readied for handles: kept for the processor's writes where
    /// its texture is one it fills in write-combined memory, and for memory
    /// away where it is placed.
    pub(super) fn shown(&self, handle: Handle, view: &TitleView, copy: &Arc<PcTexture>) {
        if !crate::draw::images::unreadied() {
            return;
        }
        let Some(texture) = waited_for(view) else {
            return;
        };
        if u64::try_from(texture).is_ok_and(tokens::is_token) {
            return;
        }
        if let TitleView::Placed { view: words, .. } = view {
            let address = placed_address(words);
            lock(&self.placed)
                .shown
                .insert(handle.number, (handle, address, texture));
        }
        if processor_filled(copy) {
            let mut written = lock(&self.written);
            written.retain(|&(known, _)| known != texture);
            written.push((texture, Arc::downgrade(copy)));
            self.any_written.store(true, Ordering::Release);
        }
    }

    /// Forgets the copies and uploads kept of the texture object
    /// `texture`, as it goes; the placed handles showing it are let go at
    /// their next look once retired.
    pub(super) fn forget(&self, texture: usize) {
        lock(&self.wanted).retain(|&known| known != texture);
        lock(&self.unfilled).retain(|&(known, _)| known != texture);
        lock(&self.written).retain(|&(known, _)| known != texture);
        lock(&self.placed)
            .away
            .retain(|&(.., known)| known != texture);
    }

    /// Keeps the textures of `images` on `host` for a submission whose
    /// first list reading handles is `list`: the copies wanted made and
    /// their uploads asked ahead, those unfilled asked again, the uploads of
    /// the processor's textures asked in its lead-in, and once a frame the
    /// placed ones looked at for memory away.
    pub(super) fn keep(&self, images: &Images, host: &Host, list: &mut HostList) {
        self.make_wanted(list);
        self.ask_again(list);
        self.ask_written(list);
        let frame = crate::queue::presents() + 1;
        if self.looked.swap(frame, Ordering::AcqRel) != frame {
            self.look_away(images, host, Instant::now());
        }
    }

    /// Makes the copies wanted and asks their uploads of `list` ahead of
    /// the lists, a copy left unfilled kept to ask again.
    fn make_wanted(&self, list: &mut HostList) {
        if !self.any_wanted.swap(false, Ordering::AcqRel) {
            return;
        }
        let wanted = std::mem::take(&mut *lock(&self.wanted));
        for texture in wanted {
            let had = unsafe { copies::copy_of(texture, Ask::Peek) }.is_some();
            unsafe { copies::ask_upload_ahead(list, texture) };
            let Some((copy, _)) = (unsafe { copies::copy_of(texture, Ask::Peek) }) else {
                continue;
            };
            if !had {
                count(Counted::Made);
            }
            if !copy.filled() && filled_by_uploads(&copy) {
                lock(&self.unfilled).push((texture, Arc::downgrade(&copy)));
            }
        }
    }

    /// Asks `list` again for the uploads of copies not filled yet, 256 at
    /// most, those on their way ahead of the lists kept for later and those
    /// filled, let go or no longer their textures' forgotten.
    fn ask_again(&self, list: &mut HostList) {
        let listed = std::mem::take(&mut *lock(&self.unfilled));
        if listed.is_empty() {
            return;
        }
        let mut kept = Vec::with_capacity(listed.len());
        let mut asked = 0;
        for (texture, weak) in listed {
            let Some(copy) = weak.upgrade() else {
                continue;
            };
            if copy.filled() || !unsafe { copies::names(texture, &copy) } {
                continue;
            }
            if asked < MOST_AGAIN && !crate::resource::ahead::on_way(&copy) {
                asked += 1;
                unsafe { copies::ask_upload_ahead(list, texture) };
            }
            kept.push((texture, weak));
        }
        lock(&self.unfilled).extend(kept);
    }

    /// Asks `list` for the uploads of the processor's textures whose copies
    /// handles show, decided in its lead-in; those let go or no longer
    /// their textures' forgotten. No texture's lock is taken under the
    /// list's own.
    fn ask_written(&self, list: &mut HostList) {
        if !self.any_written.load(Ordering::Acquire) {
            return;
        }
        let listed = std::mem::take(&mut *lock(&self.written));
        let kept: Vec<(usize, Weak<PcTexture>)> = listed
            .into_iter()
            .filter(|(texture, weak)| {
                weak.upgrade()
                    .is_some_and(|copy| unsafe { copies::names(*texture, &copy) })
            })
            .collect();
        for &(texture, _) in &kept {
            if unsafe { copies::ask_upload(list, texture) } {
                count(Counted::Asked);
            }
        }
        let mut written = lock(&self.written);
        for entry in kept {
            if !written.iter().any(|&(known, _)| known == entry.0) {
                written.push(entry);
            }
        }
        self.any_written
            .store(!written.is_empty(), Ordering::Release);
    }

    /// Looks at `now` at the next 32 handles showing placed textures for
    /// memory away, and at every handle made null for it: one whose memory
    /// is unmapped past the wait shows its kind's null, one whose memory is
    /// mapped again is made again on `host`, its copy wanted.
    pub(super) fn look_away(&self, images: &Images, host: &Host, now: Instant) {
        let (looked, away) = {
            let mut placed = lock(&self.placed);
            (placed.next_looks(LOOKS), placed.away.clone())
        };
        for (handle, address, texture) in looked {
            let Some(key) = images.registry.key_of(handle) else {
                let mut placed = lock(&self.placed);
                if placed
                    .shown
                    .get(&handle.number)
                    .is_some_and(|&(known, ..)| known == handle)
                {
                    placed.shown.remove(&handle.number);
                }
                continue;
            };
            if mapped(address) {
                crate::draw::away::back(AWAY_HEAP, handle.number);
                continue;
            }
            if crate::draw::away::gone(AWAY_HEAP, handle.number, key, now) {
                images.null(handle, images.null_of(handle));
                count(Counted::Nulled);
                let mut placed = lock(&self.placed);
                placed.shown.remove(&handle.number);
                placed.away.push((handle, address, texture));
            }
        }
        for (handle, address, texture) in away {
            let live = images.registry.key_of(handle).is_some();
            if live && !mapped(address) {
                continue;
            }
            lock(&self.placed)
                .away
                .retain(|&(known, ..)| known != handle);
            if live {
                images.remake(host, handle, AGAIN);
                self.want(texture);
                count(Counted::Back);
            }
        }
    }

    /// The textures kept now: wanted, unfilled, the processor's and placed.
    fn kept(&self) -> [usize; 4] {
        [
            lock(&self.wanted).len(),
            lock(&self.unfilled).len(),
            lock(&self.written).len(),
            lock(&self.placed).shown.len(),
        ]
    }
}

/// Whether `copy` is one uploads fill: no target, depth or unordered
/// texture, and none the card wrote.
fn filled_by_uploads(copy: &PcTexture) -> bool {
    copy.flags() & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) == 0 && !copy.is_written()
}

/// Whether the texture memory at `address` is mapped.
fn mapped(address: u64) -> bool {
    usize::try_from(address).is_ok_and(|at| ravana_watch::hooks::mapped(at, 1))
}

/// What [`COUNTS`] counts.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Copies made for handles waiting for them.
    Made = 0,
    /// Uploads asked of the processor's textures.
    Asked = 1,
    /// Handles made null for memory away.
    Nulled = 2,
    /// Handles made again on their memory's return.
    Back = 3,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 4;

/// What was counted since the line last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: Once = Once::new();

/// Counts one of `what`, the line given to the meter the first time.
fn count(what: Counted) {
    SPEAKING.call_once(|| crate::output::meter::add_speaker(speak));
    COUNTS[what as usize].fetch_add(1, Ordering::Relaxed);
}

/// What was counted since the last take, for the tests.
#[cfg(test)]
pub(crate) fn take_counts() -> [u64; COUNTED] {
    std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed))
}

/// Tells, in a second when anything was counted, the copies made for
/// handles, the uploads asked of the processor's textures, the handles
/// nulled for memory away and made again on its return, and the textures
/// kept now: wanted, unfilled, the processor's and placed.
fn speak(_frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&count| count == 0) {
        return;
    }
    let Some(images) = super::IMAGES.get() else {
        return;
    };
    let [wanted, unfilled, written, placed] = images.textures.kept();
    tracing::info!(
        target: "d3d12",
        made = counts[Counted::Made as usize],
        asked = counts[Counted::Asked as usize],
        nulled = counts[Counted::Nulled as usize],
        back = counts[Counted::Back as usize],
        wanted,
        unfilled,
        written,
        placed,
        "textures image handles show, kept with no draw: copies made, uploads asked of the processor's textures, handles nulled for memory away and made again on its return, in the second; textures wanted, unfilled, the processor's and placed now (RAVANA_IMAGE_HANDLES)"
    );
}
