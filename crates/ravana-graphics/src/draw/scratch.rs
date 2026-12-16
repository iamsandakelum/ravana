//! A PC list's scratch, spec 03's scratch memory: memory the processor
//! fills and the list's commands read, cut in pieces on 256 bytes, so a
//! constant view may lie on any of them, from chunks the list holds until
//! it is reset. A list's first chunk is 256 KiB when what it first asks
//! fits, later ones 4 MiB, and a piece of more than 4 MiB is a buffer of
//! its own. Each chunk's buffer runs 64 KiB past what is cut from it, so
//! a constant view on any piece, which may read 64 KiB however few bytes
//! were filled, reads memory there. Chunks are shared through spare ones,
//! the last given back handed out first, at most 128 MiB kept, and go
//! back when the list is reset; `RAVANA_SCRATCH_POOL=0` keeps a list's
//! chunks for its life instead. Every ten seconds the spare chunks no list
//! took in that time go, the least recently given back first, all but
//! 16 MiB, unless `RAVANA_SCRATCH_TRIM=0`, and all at once when Windows
//! refuses the game a commit. They lie in write-back memory, so the
//! processor's fills hit its cache, or in the upload heap with
//! `RAVANA_SCRATCH_WB=0` or where write-back memory is refused. The list
//! remembers what it filled from title memory, so the same bytes are
//! filled once until it next writes title memory. A piece in write-back
//! memory may also take a copy the card makes in front of the list, over
//! what the processor filled (`crate::list::fills_after::behind`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_UPLOAD};
use windows::core::Interface;

use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// What a piece's start and bytes are multiples of: a constant view's
/// alignment.
pub const ALIGNMENT: u64 = 256;

/// A list's first chunk, when what it first asks fits.
const FIRST_CHUNK: u64 = 256 << 10;

/// Every other chunk; a piece of more is a buffer of its own.
const CHUNK: u64 = 4 << 20;

/// The bytes each chunk's buffer runs past what is cut from it: what a
/// constant view can read.
const GUARD: u64 = 64 << 10;

/// The most bytes of spare chunks kept.
const MOST_SPARE: u64 = 128 << 20;

/// Whether chunks are shared through spare ones: `RAVANA_SCRATCH_POOL`,
/// on unless 0.
static SCRATCH_POOL: Flag = Flag::new("RAVANA_SCRATCH_POOL", Rule::OnUnlessZero);

/// Whether the spare chunks no list took in ten seconds go:
/// `RAVANA_SCRATCH_TRIM`, on unless 0.
static SCRATCH_TRIM: Flag = Flag::new("RAVANA_SCRATCH_TRIM", Rule::OnUnlessZero);

/// The window over which spare chunks no list took are found, in
/// milliseconds.
const TRIM_WINDOW_MS: u64 = 10_000;

/// The spare bytes the trim keeps whatever it finds.
const TRIM_FLOOR: u64 = 16 << 20;

/// The fewest spare bytes since the trim's window began.
static SPARE_LOW: AtomicU64 = AtomicU64::new(u64::MAX);

/// When the trim's window began, in the room's milliseconds; 0 before the
/// first.
static TRIM_BEGAN: AtomicU64 = AtomicU64::new(0);

/// Spare bytes the trim let go since the start.
static TRIMMED: AtomicU64 = AtomicU64::new(0);

/// Whether chunks lie in write-back memory: `RAVANA_SCRATCH_WB`, on
/// unless 0.
static SCRATCH_WB: Flag = Flag::new("RAVANA_SCRATCH_WB", Rule::OnUnlessZero);

/// The spare chunks.
static SPARE: Mutex<Spare> = Mutex::new(Spare {
    chunks: Vec::new(),
    bytes: 0,
});

/// Chunks no list holds, each with the device it was made on, the one
/// given back last at the end.
#[derive(Debug)]
struct Spare {
    /// The chunks and their devices.
    chunks: Vec<(usize, Buffer)>,
    /// Their bytes.
    bytes: u64,
}

/// A piece of scratch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    /// Where the card reads it.
    pub gpu: u64,
    /// Where the processor writes it.
    pub cpu: usize,
}

/// A PC list's scratch.
#[derive(Debug, Default)]
pub struct Scratch {
    /// The device its chunks were made on, 0 before the first.
    device: usize,
    /// The chunks it holds, in the order taken.
    chunks: Vec<Buffer>,
    /// The chunk pieces are cut from now.
    current: usize,
    /// The bytes of it cut.
    used: u64,
    /// Pieces larger than a chunk, each a buffer of its own.
    own: Vec<Buffer>,
    /// The card address of each piece filled from title memory, by the
    /// title address and bytes filled.
    fills: HashMap<(u64, u64), u64>,
    /// The times the list wrote title memory.
    written: u64,
}

/// The identity of `host`'s device.
fn device_of(host: &Host) -> usize {
    host.device().as_raw().addr()
}

/// A new buffer of `bytes` on `host`: in write-back memory unless asked
/// otherwise or refused, else in the upload heap.
fn make(host: &Host, bytes: u64) -> Option<Buffer> {
    if SCRATCH_WB.on()
        && let Some(made) = factory::make(host, Kind::WriteBack, bytes)
    {
        return Some(made);
    }
    factory::make(host, Kind::Upload, bytes)
}

/// The spare chunk of `bytes` made on `device` given back last, taken.
fn take_spare(device: usize, bytes: u64) -> Option<Buffer> {
    let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
    let at = spare
        .chunks
        .iter()
        .rposition(|(made_on, chunk)| *made_on == device && chunk.size == bytes)?;
    let (_, chunk) = spare.chunks.remove(at);
    spare.bytes -= chunk.size;
    SPARE_LOW.fetch_min(spare.bytes, Ordering::Relaxed);
    Some(chunk)
}

/// The spare bytes to let go at the end of a window in which the spare
/// held `low` bytes at its fewest and holds `now`: those no list took the
/// whole window, keeping 16 MiB.
pub const fn surplus(low: u64, now: u64) -> u64 {
    let spare = if low < now { low } else { now };
    spare.saturating_sub(TRIM_FLOOR)
}

/// Once every ten seconds at `now`, unless `RAVANA_SCRATCH_TRIM=0`: lets
/// go of the spare chunks no list took in that time, the least recently
/// given back first, as many bytes as the spare never went below, keeping
/// 16 MiB. The spare chunks are no list's, so nothing the card runs reads
/// them. The bytes let go.
pub fn trim_spare(now: u64) -> u64 {
    let began = TRIM_BEGAN.load(Ordering::Relaxed);
    if began == 0 {
        TRIM_BEGAN.store(now.max(1), Ordering::Relaxed);
        return 0;
    }
    if now < began.saturating_add(TRIM_WINDOW_MS) {
        return 0;
    }
    TRIM_BEGAN.store(now.max(1), Ordering::Relaxed);
    let low = SPARE_LOW.swap(u64::MAX, Ordering::Relaxed);
    let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
    let held = spare.bytes;
    SPARE_LOW.store(held, Ordering::Relaxed);
    if !SCRATCH_TRIM.on() {
        return 0;
    }
    let mut over = surplus(low.min(held), held);
    let mut gone = Vec::new();
    while over > 0
        && let Some((_, chunk)) = spare.chunks.first()
        && chunk.size <= over
    {
        let (_, chunk) = spare.chunks.remove(0);
        spare.bytes -= chunk.size;
        over -= chunk.size;
        gone.push(chunk);
    }
    drop(spare);
    let bytes: u64 = gone.iter().map(|chunk| chunk.size).sum();
    TRIMMED.fetch_add(bytes, Ordering::Relaxed);
    bytes
}

/// Lets go of every spare chunk, as Windows refused the game a commit: no
/// list holds them, so nothing the card runs reads them. The bytes let go.
pub(crate) fn give_spare() -> u64 {
    let gone = {
        let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
        spare.bytes = 0;
        std::mem::take(&mut spare.chunks)
    };
    SPARE_LOW.store(0, Ordering::Relaxed);
    gone.iter().map(|(_, chunk)| chunk.size).sum()
}

/// The spare bytes held now and those the trim let go since the start.
pub fn spare_figures() -> (u64, u64) {
    (
        SPARE.lock().unwrap_or_else(PoisonError::into_inner).bytes,
        TRIMMED.load(Ordering::Relaxed),
    )
}

/// A chunk of `bytes` on `host`: a spare one when they are shared, else a
/// new one.
fn chunk_of(host: &Host, bytes: u64) -> Option<Buffer> {
    let spare = if SCRATCH_POOL.on() {
        take_spare(device_of(host), bytes)
    } else {
        None
    };
    spare.or_else(|| make(host, bytes))
}

/// Gives `chunk`, made on `device`, back to the spare ones; it goes when
/// they hold enough.
fn give_back(device: usize, chunk: Buffer) {
    let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
    if spare.bytes + chunk.size <= MOST_SPARE {
        spare.bytes += chunk.size;
        spare.chunks.push((device, chunk));
    }
}

impl Scratch {
    /// A piece of `bytes`, rounded up to 256 and at least 256, on `host`,
    /// held until the list is reset, with at least 64 KiB of memory after
    /// its start: cut from the chunk in use, else from the next the list
    /// holds, else from a chunk taken; a buffer of its own past 4 MiB. None
    /// when no memory can be had.
    pub fn take(&mut self, host: &Host, bytes: u64) -> Option<Piece> {
        let length = bytes.max(1).checked_next_multiple_of(ALIGNMENT)?;
        self.device = device_of(host);
        if length > CHUNK {
            let own = make(host, length)?;
            let piece = Piece {
                gpu: own.gpu,
                cpu: own.cpu,
            };
            self.own.push(own);
            return Some(piece);
        }
        while let Some(chunk) = self.chunks.get(self.current) {
            if chunk.size.saturating_sub(GUARD + self.used) >= length {
                let piece = Piece {
                    gpu: chunk.gpu + self.used,
                    cpu: chunk.cpu + usize::try_from(self.used).ok()?,
                };
                self.used += length;
                return Some(piece);
            }
            self.current += 1;
            self.used = 0;
        }
        let size = if self.chunks.is_empty() && SCRATCH_POOL.on() && length <= FIRST_CHUNK {
            FIRST_CHUNK
        } else {
            CHUNK
        };
        let chunk = chunk_of(host, size + GUARD)?;
        let piece = Piece {
            gpu: chunk.gpu,
            cpu: chunk.cpu,
        };
        self.current = self.chunks.len();
        self.used = length;
        self.chunks.push(chunk);
        Some(piece)
    }

    /// A piece as [`Scratch::take`] cuts it, with the buffer it lies in and
    /// its offset there, for a copy on the card to read from.
    pub fn take_in(&mut self, host: &Host, bytes: u64) -> Option<(Piece, Buffer, u64)> {
        let piece = self.take(host, bytes)?;
        let holder = self
            .chunks
            .iter()
            .chain(&self.own)
            .find(|chunk| chunk.gpu <= piece.gpu && piece.gpu < chunk.gpu + chunk.size)?;
        Some((piece, holder.clone(), piece.gpu - holder.gpu))
    }

    /// The buffer the piece at processor address `cpu` lies in, with the
    /// piece's offset there, where the card may write it: none for a piece
    /// in the upload heap, which the card only reads, or one this scratch
    /// does not hold.
    pub fn holder(&self, cpu: usize) -> Option<(Buffer, u64)> {
        let holder = self.chunks.iter().chain(&self.own).find(|chunk| {
            chunk.cpu != 0
                && cpu >= chunk.cpu
                && u64::try_from(cpu - chunk.cpu).is_ok_and(|offset| offset < chunk.size)
        })?;
        let mut properties = D3D12_HEAP_PROPERTIES::default();
        let writable = unsafe {
            holder
                .resource
                .GetHeapProperties(Some(&raw mut properties), None)
        }
        .is_ok_and(|()| properties.Type != D3D12_HEAP_TYPE_UPLOAD);
        let offset = u64::try_from(cpu - holder.cpu).ok()?;
        writable.then(|| (holder.clone(), offset))
    }

    /// The card address of the piece `bytes` of title memory at `from`
    /// were filled into, when they were since the list last wrote title
    /// memory.
    pub fn filled(&self, from: u64, bytes: u64) -> Option<u64> {
        self.fills.get(&(from, bytes)).copied()
    }

    /// Notes that `bytes` of title memory at `from` are filled into the
    /// piece the card reads at `gpu`.
    pub fn note_fill(&mut self, from: u64, bytes: u64, gpu: u64) {
        self.fills.insert((from, bytes), gpu);
    }

    /// Forgets what was filled, as the list writes title memory.
    pub fn forget_fills(&mut self) {
        self.fills.clear();
        self.written += 1;
    }

    /// The times the list wrote title memory since it was reset.
    pub const fn written(&self) -> u64 {
        self.written
    }

    /// Lets every piece go once the list has run: the chunks back to the
    /// spare ones, or kept for the list's next recording with
    /// `RAVANA_SCRATCH_POOL=0`, and the buffers of their own let go.
    pub fn reset(&mut self) {
        self.current = 0;
        self.used = 0;
        self.own.clear();
        self.fills.clear();
        self.written = 0;
        if SCRATCH_POOL.on() {
            for chunk in self.chunks.drain(..) {
                give_back(self.device, chunk);
            }
        }
    }
}

impl Drop for Scratch {
    /// Gives the chunks back to the spare ones.
    fn drop(&mut self) {
        self.reset();
    }
}

/// Fills `bytes` of scratch at processor address `into` from title memory
/// at `from`, with zeros where it cannot be read, as a list is submitted.
pub fn fill(from: u64, into: usize, bytes: u64) {
    let (Ok(source), Ok(length)) = (usize::try_from(from), usize::try_from(bytes)) else {
        return;
    };
    if into == 0 {
        return;
    }
    let out = std::ptr::with_exposed_provenance_mut::<u8>(into);
    let out = unsafe { std::slice::from_raw_parts_mut(out, length) };
    crate::memory::copy::read_title(source, out);
}

#[cfg(test)]
mod tests;
