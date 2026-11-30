//! Traces of chosen frames, to see what a frame draws. For each of the
//! game's frames `RAVANA_CAPTURE` names, the draws, dispatches, clears,
//! copies and texture barriers recorded for it are logged at debug level,
//! and every texture it draws, clears or copies into is copied back once
//! its work is done and saved beside the frame itself.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::capture::Pending;
use crate::texture::HostTexture;

/// Textures one frame's copies keep at most.
const MOST_TOUCHED: usize = 24;

/// Checkpoints one frame keeps at most.
const MOST_CHECKPOINTS: usize = 16;

/// The game's frame being recorded while it is one to trace; 0 for none.
static FRAME: AtomicU64 = AtomicU64::new(0);

/// The textures the traced frame drew, cleared or copied into.
static TOUCHED: Mutex<Vec<Touched>> = Mutex::new(Vec::new());

/// The copies made within the traced frame's lists.
static CHECKPOINTS: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

/// A texture a traced frame wrote.
#[derive(Debug, Clone)]
pub(crate) struct Touched {
    /// The console resource, as an address.
    pub(crate) resource: u64,
    /// Its PC texture.
    pub(crate) texture: Arc<HostTexture>,
    /// The PC format its pixels are read in.
    pub(crate) format: u32,
    /// How the frame first wrote it.
    pub(crate) how: &'static str,
}

/// The textures touched, locked.
fn touched() -> MutexGuard<'static, Vec<Touched>> {
    TOUCHED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The checkpoints, locked.
fn checkpoints() -> MutexGuard<'static, Vec<Pending>> {
    CHECKPOINTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The number the next checkpoint of the traced frame takes, while it has
/// room for one.
pub(crate) fn checkpoint_room() -> Option<usize> {
    frame()?;
    let taken = checkpoints().len();
    (taken < MOST_CHECKPOINTS).then_some(taken)
}

/// Keeps `pending`, a copy made within the traced frame's lists.
pub(crate) fn checkpoint(pending: Pending) {
    checkpoints().push(pending);
}

/// The game's frame being recorded, when it is one to trace.
pub(crate) fn frame() -> Option<u64> {
    match FRAME.load(Ordering::Relaxed) {
        0 => None,
        number => Some(number),
    }
}

/// The game presented its frame `number`: the frame after it is traced
/// when it is one to capture. Returns what frame `number` touched and the
/// copies made within its lists, when it was traced.
pub(crate) fn presented(number: u64) -> Option<(Vec<Touched>, Vec<Pending>)> {
    let next = if crate::capture::wanted().contains(&(number + 1)) {
        number + 1
    } else {
        0
    };
    let traced = FRAME.swap(next, Ordering::Relaxed) == number;
    traced.then(|| {
        (
            std::mem::take(&mut *touched()),
            std::mem::take(&mut *checkpoints()),
        )
    })
}

/// Notes that the traced frame wrote console resource `resource`, read in
/// PC format `format` or its own when 0, by `how`.
pub(crate) fn touch(resource: u64, format: u32, how: &'static str) {
    if resource == 0 {
        return;
    }
    let mut list = touched();
    if list.len() >= MOST_TOUCHED || list.iter().any(|touched| touched.resource == resource) {
        return;
    }
    let console = std::ptr::with_exposed_provenance_mut(usize::try_from(resource).unwrap_or(0));
    if let Some(texture) = unsafe { crate::resource::host_texture(console) } {
        let format = if format == 0 {
            texture.view_format(0)
        } else {
            format
        };
        list.push(Touched {
            resource,
            texture,
            format,
            how,
        });
    }
}
