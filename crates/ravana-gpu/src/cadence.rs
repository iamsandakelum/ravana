//! How often a texture the CPU writes is read for changes until a watch
//! says when it is written: at most once a presented frame. The first look
//! of a frame reads it whole and uploads it if it changed; the frame's
//! later submissions leave it as that look found or made it, so a write
//! after the look reaches the card a frame later. A look at a texture never
//! uploaded, or just uploaded for the first time, does not count, as the
//! CPU may still be filling it, and neither does any look before the first
//! present. Submissions do not even queue a texture whose frame is served.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

/// Frames a texture's look is remembered for without another.
const FORGET_FRAMES: u64 = 1800;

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

/// The frame each texture the CPU writes was last served in, by the game
/// resource's address, and when entries no longer looked at last went.
#[derive(Debug, Default)]
pub(crate) struct Served {
    /// The frames.
    frames: HashMap<usize, u64>,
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
        if uploaded && frame > 0 && self.frames.get(&key) == Some(&frame) {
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
            self.frames.insert(key, frame);
        }
        if frame >= self.swept + FORGET_FRAMES {
            self.swept = frame;
            self.frames
                .retain(|_, served| *served + FORGET_FRAMES > frame);
        }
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
}
