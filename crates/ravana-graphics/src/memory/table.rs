//! The tables of copies. Buffer objects register their ranges as the
//! title makes them, keyed by start address and the object, as several
//! may share a start; a range is found in the innermost buffer object
//! holding it, looking back at no more than 64 entries, and that object's
//! copy is made when first asked for. Memory outside buffer objects is
//! copied in windows: from the ask's start rounded down to a 4 MiB line
//! to its end rounded up to one; windows live until let go. Every change
//! of the buffer table moves a change counter.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use super::copy::Copy;
use super::factory::{self, Kind};
use crate::host::Host;

/// The grid windows are cut on.
pub const WINDOW: u64 = 4 << 20;

/// The entries looked back at for the buffer object holding a range.
const LOOK_BACK: usize = 64;

/// A buffer object's entry: where it ends and its copy, once made.
#[derive(Debug, Clone)]
struct Entry {
    /// The title address past its end.
    end: u64,
    /// Its copy, once asked for.
    copy: Option<Arc<Copy>>,
}

/// Buffer objects by (start, object).
type Buffers = BTreeMap<(u64, usize), Entry>;

/// Windows by (start, length).
type Windows = BTreeMap<(u64, u64), Arc<Copy>>;

/// The buffer objects.
static BUFFERS: LazyLock<RwLock<Buffers>> = LazyLock::new(|| RwLock::new(BTreeMap::new()));

/// The windows.
static WINDOWS: LazyLock<RwLock<Windows>> = LazyLock::new(|| RwLock::new(BTreeMap::new()));

/// Moved whenever the buffer table changes.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// The buffer table's changes so far.
pub fn changes() -> u64 {
    CHANGES.load(Ordering::SeqCst)
}

/// Registers the buffer object `object` over `[start, start + width)`.
pub fn register(start: u64, width: u64, object: usize) {
    let mut buffers = BUFFERS.write().unwrap_or_else(PoisonError::into_inner);
    CHANGES.fetch_add(1, Ordering::SeqCst);
    buffers.insert(
        (start, object),
        Entry {
            end: start.saturating_add(width),
            copy: None,
        },
    );
}

/// Forgets the buffer object `object` at `start`; lists and slots that
/// hold its copy keep it until they let go.
pub fn unregister(start: u64, object: usize) {
    let mut buffers = BUFFERS.write().unwrap_or_else(PoisonError::into_inner);
    CHANGES.fetch_add(1, Ordering::SeqCst);
    buffers.remove(&(start, object));
}

/// The key of the innermost buffer object in `buffers` holding
/// `[address, end)`, looking back at 64 entries at most.
fn holder(buffers: &Buffers, address: u64, end: u64) -> Option<(u64, usize)> {
    buffers
        .range(..=(address, usize::MAX))
        .rev()
        .take(LOOK_BACK)
        .filter(|(_, entry)| entry.end >= end)
        .min_by_key(|((start, _), entry)| entry.end - start)
        .map(|(&key, _)| key)
}

/// The buffer object holding `[address, address + length)`, as its start,
/// end and object, without making a copy.
pub fn containing(address: u64, length: u64) -> Option<(u64, u64, usize)> {
    let end = address.checked_add(length.max(1))?;
    let buffers = BUFFERS.read().unwrap_or_else(PoisonError::into_inner);
    let key = holder(&buffers, address, end)?;
    buffers.get(&key).map(|entry| (key.0, entry.end, key.1))
}

/// The copy of the buffer object holding `[address, address + length)`
/// when one was made; never makes one.
pub fn peek(address: u64, length: u64) -> Option<Arc<Copy>> {
    let end = address.checked_add(length.max(1))?;
    let buffers = BUFFERS.read().unwrap_or_else(PoisonError::into_inner);
    let key = holder(&buffers, address, end)?;
    buffers.get(&key).and_then(|entry| entry.copy.clone())
}

/// The window holding `[address, end)` on the grid: its start and length.
pub const fn window_of(address: u64, end: u64) -> (u64, u64) {
    let from = address / WINDOW * WINDOW;
    let to = end.div_ceil(WINDOW) * WINDOW;
    (from, to - from)
}

/// The copy for `[address, address + length)`, asked for the same way
/// every time: a length of 0 or 1 reads from the address to the end of
/// its copy. Inside a buffer object, that object's copy, made when it has
/// none; outside, the window holding the range, made when there is none.
/// `None` when the range overflows or no buffer can be made.
pub fn find(host: &Host, address: u64, length: u64) -> Option<Arc<Copy>> {
    let end = address.checked_add(length.max(1))?;
    let found = {
        let buffers = BUFFERS.read().unwrap_or_else(PoisonError::into_inner);
        holder(&buffers, address, end)
            .map(|key| buffers.get(&key).and_then(|entry| entry.copy.clone()))
    };
    match found {
        None => return window(host, address, end),
        Some(Some(copy)) => return Some(copy),
        Some(None) => {}
    }
    let mut buffers = BUFFERS.write().unwrap_or_else(PoisonError::into_inner);
    CHANGES.fetch_add(1, Ordering::SeqCst);
    let Some(key) = holder(&buffers, address, end) else {
        drop(buffers);
        return window(host, address, end);
    };
    let entry = buffers.get_mut(&key)?;
    if let Some(copy) = &entry.copy {
        return Some(Arc::clone(copy));
    }
    let length = entry.end - key.0;
    let size = length.div_ceil(super::copy::PAGE) * super::copy::PAGE;
    let buffer = factory::make(host, Kind::Shared, size)?;
    crate::removal::name(&buffer.resource, || {
        format!(
            "copy of the title's buffer object at {:#x}, {length} bytes",
            key.0
        )
    });
    let copy = made(host, key.0, length, buffer, false);
    if size >= 16 << 20 {
        tracing::info!(target: "d3d12", start = format_args!("{:#x}", key.0), length, "a copy of a buffer object");
    } else {
        tracing::debug!(target: "d3d12", start = format_args!("{:#x}", key.0), length, "a copy of a buffer object");
    }
    entry.copy = Some(Arc::clone(&copy));
    Some(copy)
}

/// A copy of `length` bytes from `start` in `buffer`, a window when
/// `window`, given a card side when the card has room; one given a card
/// side waits for the card in the first-show meter until that side is
/// first sent to, as one without a side is shown from its PC buffer.
fn made(host: &Host, start: u64, length: u64, buffer: factory::Buffer, window: bool) -> Arc<Copy> {
    let card = super::card::grant(host, buffer.size, window);
    let sided = card.is_some();
    let copy =
        Arc::new_cyclic(|myself| Copy::new(start, length, (buffer, card), window, myself.clone()));
    if sided {
        super::meter::requested(copy.serial());
    }
    copy
}

/// The window holding `[address, end)`, made when there is none.
fn window(host: &Host, address: u64, end: u64) -> Option<Arc<Copy>> {
    let key = window_of(address, end);
    if let Some(copy) = WINDOWS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
    {
        return Some(Arc::clone(copy));
    }
    let mut windows = WINDOWS.write().unwrap_or_else(PoisonError::into_inner);
    if let Some(copy) = windows.get(&key) {
        return Some(Arc::clone(copy));
    }
    let buffer = factory::make(host, Kind::Shared, key.1)?;
    crate::removal::name(&buffer.resource, || {
        format!("window on title memory at {:#x}, {} bytes", key.0, key.1)
    });
    let copy = made(host, key.0, key.1, buffer, true);
    windows.insert(key, Arc::clone(&copy));
    Some(copy)
}

/// How many buffer objects and windows the tables hold.
pub fn sizes() -> (usize, usize) {
    let buffers = BUFFERS.read().unwrap_or_else(PoisonError::into_inner).len();
    let windows = WINDOWS.read().unwrap_or_else(PoisonError::into_inner).len();
    (buffers, windows)
}
