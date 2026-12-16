//! What a range of structures holds on the card, told by stamps, so a top
//! level never names a bottom level the card has not built yet. Each
//! build, update, copy or compaction into a range takes the next stamp,
//! which the book keeps with the structure; once the wait for every
//! unordered access after the work has passed on the card, a pass
//! (`stamps.hlsl`) writes it into the range's slot of a buffer of the
//! processor's memory the card reads and writes. The pass making a top
//! level's instances is given the slot and the stamp the book expects of
//! each bottom level and reads the slot: another stamp there means the
//! card has not built that structure yet in its order, and the instance
//! names none, counted as named before built (`instances`). A range takes
//! a slot while it lives; past [`SLOTS`] one has none and is not checked.
//! Past the stamps the buffer holds each slot's mark: the frame an
//! instance pass last found the bottom level of that slot in its table, a
//! top level naming it, which the slot takes as it is taken, so a
//! structure just made counts as named (`evict`). With
//! `RAVANA_RT_AT_CALL` on no stamp is written or read and no slot is
//! marked: the book names a bottom level only once the list building it is
//! sent, and the card runs it before the lists sent after.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{ID3D12PipelineState, ID3D12RootSignature};

use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

/// The pass's program.
const SOURCE: &str = include_str!("stamps.hlsl");

/// The slots of the buffer.
pub(super) const SLOTS: u32 = 1 << 18;

/// The slot a table gives a bottom level whose range has none.
pub(super) const NO_SLOT: u32 = u32::MAX;

/// The threads of a group.
const GROUP: u32 = 64;

/// The next stamp.
static NEXT: AtomicU32 = AtomicU32::new(1);

/// The next stamp; never 0, which a slot no stamp was written into holds.
pub(super) fn next() -> u32 {
    next_of(&NEXT)
}

/// The next stamp `counter` gives, passing over 0.
fn next_of(counter: &AtomicU32) -> u32 {
    loop {
        let stamp = counter.fetch_add(1, Ordering::Relaxed);
        if stamp != 0 {
            return stamp;
        }
    }
}

/// The buffer of slots, its free slots and the pass writing stamps.
struct Stamps {
    /// The buffer, in memory the processor reads, a dword a slot.
    buffer: Buffer,
    /// The slots given back, then the first never given out.
    free: Mutex<(Vec<u32>, u32)>,
    /// The root signature the pass declares.
    root: ID3D12RootSignature,
    /// The pass.
    pipeline: ID3D12PipelineState,
}

// SAFETY: D3D12 objects are free-threaded, the free slots are kept behind
// a lock, and a slot is written by the card alone once taken.
unsafe impl Send for Stamps {}
// SAFETY: as above.
unsafe impl Sync for Stamps {}

/// The buffer and its pass, made the first time a slot is asked for; none,
/// said once, when they cannot be.
static STAMPS: OnceLock<Option<Stamps>> = OnceLock::new();

/// The buffer and its pass on `host`, made the first time.
fn stamps(host: &Host) -> Option<&'static Stamps> {
    STAMPS
        .get_or_init(|| {
            made(host)
                .inspect_err(|error| {
                    tracing::warn!(target: "d3d12", %error, "the stamps of the ranges of structures cannot be made: top levels name bottom levels unchecked");
                })
                .ok()
        })
        .as_ref()
}

/// The buffer, zeroed, and the pass made on `host`.
///
/// # Errors
///
/// Returns the compiler's or the device's refusal.
fn made(host: &Host) -> Result<Stamps, String> {
    let device = host.device();
    let code = crate::helpers::code(SOURCE, "write_stamps", "cs_5_1")
        .map_err(|error| format!("write_stamps: {error}"))?;
    let root: ID3D12RootSignature =
        unsafe { device.CreateRootSignature(0, &code) }.map_err(|error| error.message())?;
    let bytes = 8 * u64::from(SLOTS);
    let buffer = factory::make(host, Kind::Shared, bytes)
        .filter(|buffer| buffer.cpu != 0)
        .ok_or_else(|| String::from("no buffer of slots in memory the processor reads"))?;
    let len = usize::try_from(bytes).map_err(|error| error.to_string())?;
    unsafe { std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu).write_bytes(0, len) };
    Ok(Stamps {
        pipeline: super::positions::pipeline(device, &root, &code)?,
        root,
        buffer,
        free: Mutex::new((Vec::new(), 0)),
    })
}

/// A slot of the buffer, a range's own while it lives.
#[derive(Debug)]
pub(super) struct Slot {
    /// Its place in the buffer.
    place: u32,
}

impl Slot {
    /// Its place in the buffer.
    pub(super) const fn place(&self) -> u32 {
        self.place
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(stamps) = STAMPS.get().and_then(Option::as_ref) {
            stamps
                .free
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .0
                .push(self.place);
        }
    }
}

/// A slot of the buffer on `host`, its mark the frame now; none past
/// [`SLOTS`] or without the buffer.
pub(super) fn take(host: &Host) -> Option<Slot> {
    let stamps = stamps(host)?;
    let mut free = stamps.free.lock().unwrap_or_else(PoisonError::into_inner);
    let place = match free.0.pop() {
        Some(place) => place,
        None if free.1 < SLOTS => {
            free.1 += 1;
            free.1 - 1
        }
        None => return None,
    };
    drop(free);
    let at = stamps.buffer.cpu + 4 * usize::try_from(SLOTS + place).unwrap_or(0);
    unsafe { std::ptr::with_exposed_provenance_mut::<u32>(at).write_volatile(mark_now()) };
    Some(Slot { place })
}

/// The mark the frame now gives: its number's low 32 bits, never 0, which
/// tells the instance pass to mark nothing.
pub(super) fn mark_now() -> u32 {
    u32::try_from(crate::frames_begun() & u64::from(u32::MAX))
        .unwrap_or(1)
        .max(1)
}

/// The mark of the slot at `place`: the frame an instance pass last found
/// its bottom level, or the frame it was taken, read without a lock; none
/// past the slots or without the buffer.
pub(super) fn marked(place: u32) -> Option<u32> {
    STAMPS
        .get()
        .and_then(Option::as_ref)
        .filter(|_| place < SLOTS)
        .map(|stamps| {
            let at = stamps.buffer.cpu + 4 * usize::try_from(SLOTS + place).unwrap_or(0);
            unsafe { std::ptr::with_exposed_provenance::<u32>(at).read_volatile() }
        })
}

/// The card address of the buffer, which the instance pass reads; none
/// before it is made.
pub(super) fn address() -> Option<u64> {
    STAMPS
        .get()
        .and_then(Option::as_ref)
        .map(|stamps| stamps.buffer.gpu)
}

/// The stamp the card wrote into the slot at `place`, read without a lock;
/// 0 where none was written or there is no buffer.
#[cfg(test)]
pub(super) fn read(place: u32) -> u32 {
    STAMPS
        .get()
        .and_then(Option::as_ref)
        .filter(|_| place < SLOTS)
        .map_or(0, |stamps| {
            let at = stamps.buffer.cpu + 4 * usize::try_from(place).unwrap_or(0);
            unsafe { std::ptr::with_exposed_provenance::<u32>(at).read_volatile() }
        })
}

/// Records on `list` of `host` the writes of `written`, each slot's new
/// stamp, after what was recorded before them once the card waits for
/// every unordered access; the pairs read from upload memory `list` holds.
/// Nothing without the pass or upload memory, or with `RAVANA_RT_AT_CALL`
/// on, where no instance pass reads a stamp.
pub(super) fn record(host: &Host, list: &mut HostList, written: &[(u32, u32)]) {
    if super::at_call() {
        return;
    }
    #[cfg(test)]
    for &pair in written {
        super::ledger::note(list.number(), true, pair);
    }
    let pairs: Vec<u8> = written
        .iter()
        .filter(|(place, _)| *place < SLOTS)
        .flat_map(|(place, stamp)| [place.to_le_bytes(), stamp.to_le_bytes()])
        .flatten()
        .collect();
    let count = u32::try_from(pairs.len() / 8).unwrap_or(0);
    if count == 0 {
        return;
    }
    let Some(stamps) = stamps(host) else {
        return;
    };
    let Some(upload) = factory::upload(host, u64::try_from(pairs.len()).unwrap_or(u64::MAX)) else {
        return;
    };
    super::write(&upload, 0, &pairs);
    let recording = list.list().clone();
    unsafe { recording.SetComputeRootSignature(&stamps.root) };
    unsafe { recording.SetPipelineState(&stamps.pipeline) };
    unsafe { recording.SetComputeRoot32BitConstants(0, 1, (&raw const count).cast(), 0) };
    unsafe { recording.SetComputeRootShaderResourceView(1, upload.gpu) };
    unsafe { recording.SetComputeRootUnorderedAccessView(2, stamps.buffer.gpu) };
    unsafe { recording.Dispatch(count.div_ceil(GROUP), 1, 1) };
    list.hold_pooled(upload);
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use super::next_of;

    /// The pass compiles, with the compiler's words where it does not.
    #[test]
    fn the_pass_compiles() {
        let made = ravana_d3d::compile_hlsl(super::SOURCE, "write_stamps", "cs_5_1");
        assert!(made.is_ok(), "{:?}", made.err());
    }

    /// The pass leaves a slot past the buffer's, bounding slots by as many
    /// as the buffer holds.
    #[test]
    fn the_pass_writes_only_within_the_buffer() {
        assert!(super::SOURCE.contains(&format!("SLOTS = {}u;", super::SLOTS)));
    }

    /// Stamps go up one at a time and never give 0, which a slot never
    /// written holds, even where the count passes its end.
    #[test]
    fn stamps_are_never_zero() {
        let counter = AtomicU32::new(7);
        assert_eq!(next_of(&counter), 7);
        assert_eq!(next_of(&counter), 8);
        let ending = AtomicU32::new(u32::MAX);
        assert_eq!(next_of(&ending), u32::MAX);
        assert_eq!(next_of(&ending), 1);
    }
}
