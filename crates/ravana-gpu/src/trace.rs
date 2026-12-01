//! Traces of chosen frames, to see what a frame draws. For each of the
//! game's frames `RAVANA_CAPTURE` names, the draws, dispatches, clears,
//! copies and texture barriers recorded for it are logged at debug level,
//! and every texture it draws, clears or copies into is copied back once
//! its work is done and saved beside the frame itself.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::capture::Pending;
use crate::record::Snapshot;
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

/// What the traced frame's draws read, copied by the GPU.
static SNAPSHOTS: Mutex<Vec<Snapshot>> = Mutex::new(Vec::new());

/// Snapshots one frame keeps at most.
const MOST_SNAPSHOTS: usize = 64;

/// Descriptor writes Ravana made, by 4 KiB page, while frames are to be
/// traced: the slot, the call that wrote it and its first words.
static WRITES: Mutex<Option<HashMap<u64, Vec<Write>>>> = Mutex::new(None);

/// A descriptor write: the slot, the call that made it and its first
/// words.
type Write = (u64, &'static str, [u32; 4]);

/// Writes kept per page.
const WRITES_PER_PAGE: usize = 64;

/// Whether a draw of the traced frame may still take a snapshot: only the
/// first [`MOST_SNAPSHOTS`] or so do, as a frame of the world makes
/// thousands of draws.
pub(crate) fn snapshot_room() -> bool {
    SNAPSHOTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .len()
        < MOST_SNAPSHOTS
}

/// Keeps `snapshot`, what a draw of the traced frame read, until the frame
/// is read back: always, as its list writes into its buffer, which must
/// outlive the list's run.
pub(crate) fn snapshot(snapshot: Snapshot) {
    SNAPSHOTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(snapshot);
}

/// Notes that `call` wrote the descriptor at `slot`, starting with `words`,
/// while frames are to be traced.
pub(crate) fn note_descriptor(slot: u64, call: &'static str, words: [u32; 4]) {
    if crate::capture::wanted().is_empty() {
        return;
    }
    if let Some(frame) = frame() {
        let callers = crate::watch::callers();
        tracing::debug!(target: "d3d12", frame, slot = format_args!("{slot:#x}"), call, words = format_args!("{words:08x?}"), callers = format_args!("{callers:#x?}"), "traced descriptor write");
    }
    let mut writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let page = writes
        .get_or_insert_with(HashMap::new)
        .entry(slot >> 12)
        .or_default();
    if page.len() >= WRITES_PER_PAGE {
        page.remove(0);
    }
    page.push((slot, call, words));
}

/// The descriptor writes noted at `slot`, and how many others its page
/// had, for traces.
pub(crate) fn descriptor_history(slot: u64) -> String {
    let writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(page) = writes.as_ref().and_then(|map| map.get(&(slot >> 12))) else {
        return String::from("no descriptor written in its page");
    };
    let here: Vec<String> = page
        .iter()
        .filter(|write| write.0 == slot)
        .map(|write| format!("{} {:08x?}", write.1, write.2))
        .collect();
    format!("written here: {here:?}; {} writes in its page", page.len())
}

/// What each group of texture views shows, by its first slot, kept while
/// frames are to be traced.
static GROUPS: Mutex<Option<HashMap<u32, Shown>>> = Mutex::new(None);

/// What a group of texture views shows: the console texture, as an
/// address, the views' PC format, the texture's size, and whether the GPU
/// writes it rather than Ravana uploading it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Shown {
    /// The console texture, as an address.
    pub(crate) resource: u64,
    /// The views' PC format.
    pub(crate) format: u32,
    /// The texture's width and height.
    pub(crate) size: [u32; 2],
    /// Whether the GPU writes it.
    pub(crate) written: bool,
}

/// Notes that the group of views from slot `first` shows `shown`, when
/// frames are to be traced.
pub(crate) fn note_group(first: u32, shown: Shown) {
    if crate::capture::wanted().is_empty() {
        return;
    }
    GROUPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(first, shown);
}

/// What the group of views from slot `first` shows, if it was noted.
pub(crate) fn group(first: u32) -> Option<Shown> {
    GROUPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()?
        .get(&first)
        .copied()
}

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

/// What a traced frame left: the textures it touched, the copies made
/// within its lists, and what its draws read.
#[derive(Debug)]
pub(crate) struct Traced {
    /// The textures it drew, cleared or copied into.
    pub(crate) touched: Vec<Touched>,
    /// The copies of its runs of draws.
    pub(crate) checkpoints: Vec<Pending>,
    /// What its draws read.
    pub(crate) snapshots: Vec<Snapshot>,
}

/// The game presented its frame `number`: the frame after it is traced
/// when it is one to capture. Returns what frame `number` left, when it
/// was traced.
pub(crate) fn presented(number: u64) -> Option<Traced> {
    let next = if crate::capture::wanted().contains(&(number + 1)) {
        number + 1
    } else {
        0
    };
    let traced = FRAME.swap(next, Ordering::Relaxed) == number;
    if !traced {
        crate::watch::report();
    }
    if next != 0 {
        crate::watch::watch_wanted();
    }
    traced.then(|| Traced {
        touched: std::mem::take(&mut *touched()),
        checkpoints: std::mem::take(&mut *checkpoints()),
        snapshots: std::mem::take(&mut *SNAPSHOTS.lock().unwrap_or_else(PoisonError::into_inner)),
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
    if let Some(texture) = unsafe { crate::residency::current(console) } {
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
