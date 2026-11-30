//! How often a texture the CPU writes is read for changes until a watch
//! says when it is written: at most once a presented frame. The first look
//! of a frame reads it whole and uploads it if it changed; the frame's
//! later submissions leave it as that look found or made it, so a write
//! after the look reaches the card a frame later. A look at a texture never
//! uploaded, or just uploaded for the first time, does not count, as the
//! CPU may still be filling it, and neither does any look before the first
//! present. Submissions do not even queue a texture whose frame is served.
//!
//! A large texture is also sampled at each look. Once its sample has shown
//! four of its changes in a row, each within four frames of the last, as a
//! playing video's planes, which are written whole, show every one, a look
//! goes by the sample alone: the same sample is the same texture, another
//! is a change, uploaded at once. Every eighth frame such a texture is also
//! read whole once its look is done, so no submission waits for that; a
//! change the sample did not show ends the trust, and the next look reads
//! it whole again. A texture that went by its sample before does again
//! after thirty looks in a row found it unchanged, as a video's planes stay
//! once it ends.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

/// Frames a texture's look is remembered for without another.
const FORGET_FRAMES: u64 = 1800;

/// Changes in a row a texture's sample must show before its looks go by
/// the sample.
const SHOWN: u32 = 4;

/// Frames at most from one change a sample shows to the next for both to
/// count in a row.
const CLOSE_FRAMES: u64 = 4;

/// Frames between whole reads of a texture whose looks go by its sample.
const RECHECK_FRAMES: u64 = 8;

/// Looks in a row that must find a texture unchanged before one that went
/// by its sample before does again.
const QUIET_LOOKS: u32 = 30;

/// What a job for a texture the CPU writes does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Nothing: a look earlier in its frame found the texture unchanged or
    /// uploaded it.
    Skip,
    /// Reads the texture and uploads it unless its digest is the last
    /// upload's.
    Check,
}

/// What looks found of one texture the CPU writes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Seen {
    /// The frame it was last served in.
    served: u64,
    /// Its sample at the last look, for a large texture.
    sample: Option<u64>,
    /// Changes in a row its sample showed.
    shown: u32,
    /// The frame of the last change its sample showed.
    shown_at: u64,
    /// Looks in a row that found it unchanged.
    quiet: u32,
    /// Whether its looks went by its sample before.
    trusted: bool,
    /// Its sample and digest when it was last read whole, and the frame.
    whole: Option<(u64, u64, u64)>,
}

/// How the look at a large texture goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Trust {
    /// Its sample at the last look.
    pub(crate) sample: Option<u64>,
    /// Whether the look goes by the sample alone.
    pub(crate) sampled: bool,
    /// Whether it is due a whole read, to check the sample.
    pub(crate) recheck: bool,
}

/// What looks found of each texture the CPU writes, by the game resource's
/// address, and when entries no longer looked at last went.
#[derive(Debug, Default)]
pub(crate) struct Served {
    /// The textures.
    frames: HashMap<usize, Seen>,
    /// The frame stale entries last went in.
    swept: u64,
}

/// The served frames.
static SERVED: LazyLock<Mutex<Served>> = LazyLock::new(|| Mutex::new(Served::default()));

/// The served frames, locked. Taken before the texture index's lock where
/// both are.
fn served_lock() -> MutexGuard<'static, Served> {
    SERVED.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Served {
    /// What a job of frame `frame` does with the texture of game resource
    /// `key`, `uploaded` once it has been.
    fn plan(&self, key: usize, frame: u64, uploaded: bool) -> Plan {
        let served = self.frames.get(&key).map(|seen| seen.served);
        if uploaded && frame > 0 && served == Some(frame) {
            Plan::Skip
        } else {
            Plan::Check
        }
    }

    /// Notes that a job of frame `frame` served the texture of `key`;
    /// `first` for its first upload, after which the frame's later jobs
    /// look again. Every [`FORGET_FRAMES`] frames, textures not served for
    /// as long are forgotten.
    fn note(&mut self, key: usize, frame: u64, first: bool) {
        if frame == 0 {
            return;
        }
        if first {
            self.frames.remove(&key);
        } else {
            self.frames.entry(key).or_default().served = frame;
        }
        if frame >= self.swept + FORGET_FRAMES {
            self.swept = frame;
            self.frames
                .retain(|_, seen| seen.served + FORGET_FRAMES > frame);
        }
    }

    /// How a look of frame `frame` at the large texture of `key` goes.
    fn trust(&self, key: usize, frame: u64) -> Trust {
        let seen = self.frames.get(&key).copied().unwrap_or_default();
        Trust {
            sample: seen.sample,
            sampled: seen.shown >= SHOWN || (seen.trusted && seen.quiet >= QUIET_LOOKS),
            recheck: seen
                .whole
                .is_none_or(|(_, _, at)| frame >= at + RECHECK_FRAMES),
        }
    }

    /// A look of frame `frame` at the large texture of `key` found sample
    /// `sample`, and `whole` when it read it whole; `changed` when the
    /// texture changed since its last upload. A change the sample showed
    /// counts towards going by it, after one shown [`CLOSE_FRAMES`] before
    /// at most; one it did not, or a whole read unlike the last with the
    /// same sample, starts the count again, and any change the count of
    /// looks that found it unchanged.
    fn looked(&mut self, key: usize, frame: u64, sample: u64, whole: Option<u64>, changed: bool) {
        let seen = self.frames.entry(key).or_default();
        if changed {
            seen.shown = if seen.sample == Some(sample) {
                0
            } else if frame.saturating_sub(seen.shown_at) <= CLOSE_FRAMES {
                seen.shown.saturating_add(1)
            } else {
                1
            };
            seen.shown_at = frame;
            seen.quiet = 0;
        } else {
            seen.quiet = seen.quiet.saturating_add(1);
        }
        if let Some(digest) = whole {
            if seen
                .whole
                .is_some_and(|(before, was, _)| before == sample && was != digest)
            {
                seen.shown = 0;
                seen.quiet = 0;
            }
            seen.whole = Some((sample, digest, frame));
        }
        seen.trusted |= seen.shown >= SHOWN;
        seen.sample = Some(sample);
    }
}

/// What a job of frame `frame` does with the texture of game resource
/// `resource`, which the CPU writes and which was uploaded before when
/// `uploaded`.
pub(crate) fn plan(resource: *mut c_void, frame: u64, uploaded: bool) -> Plan {
    served_lock().plan(resource.addr(), frame, uploaded)
}

/// Notes that a job of frame `frame` found the texture of `resource`
/// unchanged or uploaded it; `first` for its first upload.
pub(crate) fn note(resource: *mut c_void, frame: u64, first: bool) {
    served_lock().note(resource.addr(), frame, first);
}

/// How a look of frame `frame` at the large texture of `resource` goes.
pub(crate) fn trust(resource: *mut c_void, frame: u64) -> Trust {
    served_lock().trust(resource.addr(), frame)
}

/// A look of frame `frame` at the large texture of `resource` found sample
/// `sample`, and `whole` when it read it whole; `changed` when the texture
/// changed since its last upload.
pub(crate) fn looked(
    resource: *mut c_void,
    frame: u64,
    sample: u64,
    whole: Option<u64>,
    changed: bool,
) {
    served_lock().looked(resource.addr(), frame, sample, whole, changed);
}

/// The served frames for a submission's look at every texture the CPU
/// writes; hold it outside the texture index's lock.
pub(crate) fn served() -> Due {
    Due {
        served: served_lock(),
        frame: crate::vram::frames(),
    }
}

/// The served frames as of the frame a submission belongs to.
#[derive(Debug)]
pub(crate) struct Due {
    /// The frames.
    served: MutexGuard<'static, Served>,
    /// The frame.
    frame: u64,
}

impl Due {
    /// Whether the texture of game resource `key` is due a look: its frame
    /// is not served yet.
    pub(crate) fn due(&self, key: usize) -> bool {
        self.served.plan(key, self.frame, true) == Plan::Check
    }
}

#[cfg(test)]
mod tests {
    use super::{Plan, Served};

    /// A look serves the rest of its frame: once it found the texture
    /// unchanged or uploaded it, the frame's later jobs are left out, and
    /// the next frame looks again.
    #[test]
    fn looks_once_a_frame() {
        let mut served = Served::default();
        assert_eq!(served.plan(1, 7, true), Plan::Check);
        served.note(1, 7, false);
        assert_eq!(served.plan(1, 7, true), Plan::Skip);
        assert_eq!(served.plan(2, 7, true), Plan::Check);
        assert_eq!(served.plan(1, 8, true), Plan::Check);
        served.note(1, 8, false);
        assert_eq!(served.plan(1, 8, true), Plan::Skip);
    }

    /// Jobs before the first present and for a texture never uploaded
    /// always look, and so does the job after a texture's first upload,
    /// as the CPU may still be filling it; looks long past are forgotten.
    #[test]
    fn new_textures_look_again() {
        let mut served = Served::default();
        served.note(1, 0, false);
        assert_eq!(served.plan(1, 0, true), Plan::Check);
        served.note(1, 3, false);
        assert_eq!(served.plan(1, 3, false), Plan::Check);
        served.note(1, 3, true);
        assert_eq!(served.plan(1, 3, true), Plan::Check);
        served.note(1, 3, false);
        assert_eq!(served.plan(1, 3, true), Plan::Skip);
        served.note(2, 5000, false);
        assert!(!served.frames.contains_key(&1));
    }

    /// A plane of a ring of three, changed whole every third look, goes by
    /// its sample once it showed four changes, unchanged looks between
    /// them; it is read whole every eighth frame, and a change the sample
    /// missed, or a change it did not show, ends the trust, as do changes
    /// far apart; once trusted, thirty unchanged looks in a row trust it
    /// again, and a texture never trusted stays read whole.
    #[test]
    fn looks_go_by_the_sample_once_it_shows_changes() {
        let mut served = Served::default();
        let mut sample = 100;
        for frame in 1..=12 {
            assert!(!served.trust(1, frame).sampled);
            let changed = frame % 3 == 0;
            if changed {
                sample += 1;
            }
            served.looked(1, frame, sample, Some(sample * 7), changed);
        }
        assert_eq!(served.trust(1, 13).sample, Some(sample));
        assert!(served.trust(1, 13).sampled);
        assert!(!served.trust(1, 13).recheck);
        assert!(served.trust(1, 20).recheck);
        served.looked(1, 20, sample, Some(sample * 7 + 1), false);
        assert!(!served.trust(1, 21).sampled);
        for frame in 21..50 {
            served.looked(1, frame, sample, None, false);
            assert!(!served.trust(1, frame + 1).sampled);
        }
        served.looked(1, 50, sample, None, false);
        assert!(served.trust(1, 51).sampled);
        let mut text = Served::default();
        for frame in 1..=8 {
            text.looked(2, frame, 5, Some(frame), true);
            assert!(!text.trust(2, frame + 1).sampled);
        }
        let mut rare = Served::default();
        for change in 1..=8 {
            rare.looked(3, change * 6, change, Some(change), true);
            assert!(!rare.trust(3, change * 6 + 1).sampled);
        }
        for frame in 49..100 {
            rare.looked(3, frame, 8, None, false);
            assert!(!rare.trust(3, frame + 1).sampled);
        }
    }
}
