//! Textures whose memory changes after they were made. The pages each
//! uploaded texture lies in are noted; a write to those pages, or a page
//! mapped there, queues a fresh upload of the texture, once until that
//! upload starts, so data the game streams in or maps later reaches the
//! card. Linear textures, which the CPU writes with no event (video frames),
//! are uploaded again at each submission of the game's work, and the upload
//! leaves them as they are while their bytes are those it last uploaded.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

/// Bytes of a page the textures are noted by.
const PAGE_BITS: u32 = 16;

/// One noted texture.
#[derive(Debug, Clone, Copy)]
struct Noted {
    /// Its first page.
    first: u64,
    /// Its last page.
    last: u64,
    /// Whether an upload of it is queued and has not started.
    queued: bool,
    /// Whether it is linear, which the CPU writes, and uploaded again at
    /// each submission.
    cpu_written: bool,
    /// The digest of the bytes last uploaded to it, for those the CPU
    /// writes.
    uploaded: Option<u64>,
}

/// The noted textures, by the game resource's address, and the textures in
/// each page.
#[derive(Debug, Default)]
struct Index {
    /// Each noted texture.
    textures: HashMap<usize, Noted>,
    /// The game resource behind each noted state.
    states: HashMap<usize, usize>,
    /// The textures lying in each page.
    pages: HashMap<u64, Vec<usize>>,
    /// The textures the CPU writes.
    cpu_written: Vec<usize>,
}

/// The noted textures.
static INDEX: LazyLock<Mutex<Index>> = LazyLock::new(|| Mutex::new(Index::default()));

/// The index, locked.
fn index() -> MutexGuard<'static, Index> {
    INDEX.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes the texture of game resource `resource`, whose state lies at
/// `state`, as `bytes` of memory from `address`; `cpu_written` for a linear
/// texture, uploaded again at each submission.
pub(crate) fn note(
    resource: *mut c_void,
    state: usize,
    address: u64,
    bytes: u64,
    cpu_written: bool,
) {
    if bytes == 0 {
        return;
    }
    let key = resource.addr();
    let first = address >> PAGE_BITS;
    let last = (address + bytes - 1) >> PAGE_BITS;
    let mut index = index();
    if index.textures.contains_key(&key) {
        return;
    }
    index.textures.insert(
        key,
        Noted {
            first,
            last,
            queued: false,
            cpu_written,
            uploaded: None,
        },
    );
    index.states.insert(state, key);
    if cpu_written {
        index.cpu_written.push(key);
    }
    for page in first..=last {
        index.pages.entry(page).or_default().push(key);
    }
}

/// Forgets the texture whose game resource's state lies at `state`, which
/// is being dropped.
pub(crate) fn forget(state: usize) {
    let mut index = index();
    let Some(key) = index.states.remove(&state) else {
        return;
    };
    let Some(noted) = index.textures.remove(&key) else {
        return;
    };
    if noted.cpu_written {
        index.cpu_written.retain(|&other| other != key);
    }
    for page in noted.first..=noted.last {
        if let Some(keys) = index.pages.get_mut(&page) {
            keys.retain(|&other| other != key);
            if keys.is_empty() {
                index.pages.remove(&page);
            }
        }
    }
}

/// `bytes` of memory from `va` changed: queues an upload of every noted
/// texture lying there that has none queued.
pub(crate) fn touched(va: u64, bytes: u64) {
    if bytes == 0 {
        return;
    }
    let first = va >> PAGE_BITS;
    let last = (va + bytes - 1) >> PAGE_BITS;
    let mut held = Vec::new();
    {
        let mut index = index();
        let mut keys: Vec<usize> = (first..=last)
            .filter_map(|page| index.pages.get(&page))
            .flatten()
            .copied()
            .collect();
        keys.sort_unstable();
        keys.dedup();
        for key in keys {
            let Some(noted) = index.textures.get_mut(&key) else {
                continue;
            };
            if noted.queued || !crate::partial::admit(key, va, bytes) {
                continue;
            }
            if let Some(reference) = unsafe { crate::resource::Held::try_new(key as *mut c_void) } {
                noted.queued = true;
                held.push(reference);
            }
        }
    }
    upload_again(held);
}

/// The game submits work: queues an upload of every texture the CPU writes
/// that has none queued, so the work reads what the CPU last wrote.
pub(crate) fn submitted() {
    let mut held = Vec::new();
    {
        let due = crate::cadence::served();
        let mut index = index();
        let Index {
            textures,
            cpu_written,
            ..
        } = &mut *index;
        for &key in cpu_written.iter() {
            let Some(noted) = textures.get_mut(&key) else {
                continue;
            };
            if noted.queued || !due.due(key) {
                continue;
            }
            if let Some(reference) = unsafe { crate::resource::Held::try_new(key as *mut c_void) } {
                noted.queued = true;
                held.push(reference);
            }
        }
    }
    upload_again(held);
}

/// Queues an upload of each texture `held` holds, outside the index's lock:
/// letting a reference go may drop its texture, which forgets it.
fn upload_again(held: Vec<crate::resource::Held>) {
    for reference in held {
        let resource = reference.resource();
        if !crate::resource::upload_again(reference) {
            started(resource);
        }
    }
}

/// Whether the texture of game resource `resource` is one the CPU writes.
pub(crate) fn cpu_written(resource: *mut c_void) -> bool {
    index()
        .textures
        .get(&resource.addr())
        .is_some_and(|noted| noted.cpu_written)
}

/// The digest of the bytes last uploaded to the texture of game resource
/// `resource`, if it is one the CPU writes and has been uploaded.
pub(crate) fn uploaded(resource: *mut c_void) -> Option<u64> {
    index()
        .textures
        .get(&resource.addr())
        .and_then(|noted| noted.uploaded)
}

/// Notes bytes of digest `digest` as uploaded to the texture of game
/// resource `resource`.
pub(crate) fn set_uploaded(resource: *mut c_void, digest: u64) {
    if let Some(noted) = index().textures.get_mut(&resource.addr()) {
        noted.uploaded = Some(digest);
    }
}

/// An upload of the texture of game resource `resource` starts: later
/// changes queue another.
pub(crate) fn started(resource: *mut c_void) {
    if let Some(noted) = index().textures.get_mut(&resource.addr()) {
        noted.queued = false;
    }
}
