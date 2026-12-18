//! The records of a kept frame's indirect executions, read back: with
//! `RAVANA_CAPTURE_TARGETS` on, right after a list of a frame
//! `RAVANA_CAPTURE` keeps records an indirect execution, its first
//! record is copied from where its clamp read it, the card's copy of
//! title memory, and from where the clamp wrote it, the place the
//! execution read, into memory the processor reads, and the record
//! title memory held as the list recorded is kept beside them. Once the
//! frame is shown, `frame-<process>-<frame>-indirect.txt` gives each by
//! its number, which the calls file names after its call, with its list,
//! so a count the clamp cut, a record read before its writer ran or one
//! title memory holds stale shows beside its call.

use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT, ID3D12Resource,
};

use super::targets::listing;
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

/// The bytes of a record kept, at most: a draw's four words, an indexed
/// draw's five, a dispatch's three, and room to spare.
const RECORD_BYTES: u64 = 32;

/// [`RECORD_BYTES`] as a length in memory.
const RECORD_LENGTH: usize = 32;

/// The most executions one kept frame keeps.
const MOST: u64 = 8_192;

/// An indirect execution kept: its number, list, kind and stride, the
/// words title memory held, and where its two copies lie in the frame's
/// buffer.
#[derive(Debug, Clone)]
struct Entry {
    /// The execution's number, as the calls file names it.
    number: u64,
    /// Its list's number.
    list: u64,
    /// Its records' kind, as D3D12 numbers the argument.
    kind: u32,
    /// The bytes it copied of each record.
    bytes: u64,
    /// The record as title memory held it while the list recorded.
    title: [u8; RECORD_LENGTH],
    /// The byte of its copies in the frame's buffer: where the clamp read
    /// it, then where the clamp wrote it.
    at: u64,
}

/// A kept frame's executions and the buffer their records are copied to.
#[derive(Debug)]
struct Kept {
    /// The frame.
    frame: u64,
    /// The buffer the processor reads.
    buffer: Buffer,
    /// The executions, in the order recorded.
    entries: Vec<Entry>,
}

/// The kept frames not shown yet.
static KEPT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

/// Copies, on `list` of `host`, the first record of the indirect
/// execution of records of `kind`, `stride` bytes apart, numbered
/// `number`, which the list just recorded, when the frame being built is
/// one kept with its order of calls: from the card address `card` of title
/// address `title`, where its clamp read it, and from byte `clamped_at`
/// of `clamped`, which the execution read and which is left readable as
/// arguments; title memory's record is read now.
pub fn note(
    host: &Host,
    list: &HostList,
    (number, kind, stride): (u64, u32, u32),
    (title, card): (u64, u64),
    (clamped, clamped_at): (&ID3D12Resource, u64),
) {
    let frame = crate::queue::presents() + 1;
    if !listing(frame) {
        return;
    }
    super::targets::op(list.number(), || format!("  number {number}"));
    let Some(copy) = crate::memory::table::find(host, title, 1) else {
        return;
    };
    let shader = copy.shader_buffer();
    let Some(card_at) = card.checked_sub(shader.gpu) else {
        return;
    };
    let bytes = u64::from(stride).clamp(4, RECORD_BYTES);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if !kept.iter().any(|held| held.frame == frame) {
        let Some(buffer) = factory::make(host, Kind::ReadBack, MOST * RECORD_BYTES * 2) else {
            return;
        };
        kept.push(Kept {
            frame,
            buffer,
            entries: Vec::new(),
        });
    }
    let Some(held) = kept.iter_mut().find(|held| held.frame == frame) else {
        return;
    };
    let count = u64::try_from(held.entries.len()).unwrap_or(u64::MAX);
    if count >= MOST {
        return;
    }
    let at = count * RECORD_BYTES * 2;
    let commands = list.list();
    let device = host.device();
    crate::list::barrier::everything(device, commands);
    unsafe {
        commands.CopyBufferRegion(
            &held.buffer.resource,
            at,
            &shader.resource,
            shader.at + card_at,
            bytes,
        );
    }
    crate::list::barrier::everything(device, commands);
    let readable = D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT.0.cast_unsigned();
    let source = D3D12_RESOURCE_STATE_COPY_SOURCE.0.cast_unsigned();
    crate::resource::copies::transition(commands, clamped, readable, source);
    unsafe {
        commands.CopyBufferRegion(
            &held.buffer.resource,
            at + RECORD_BYTES,
            clamped,
            clamped_at,
            bytes,
        );
    }
    crate::resource::copies::transition(commands, clamped, source, readable);
    let mut words = [0_u8; RECORD_LENGTH];
    if let (Ok(address), Ok(length)) = (usize::try_from(title), usize::try_from(bytes)) {
        crate::memory::copy::read_title(address, &mut words[..length]);
    }
    held.entries.push(Entry {
        number,
        list: list.number(),
        kind,
        bytes,
        title: words,
        at,
    });
}

/// The words of the first `bytes` of `record`, in hex.
pub(super) fn words(record: &[u8], bytes: u64) -> String {
    let length = usize::try_from(bytes).unwrap_or(0).min(record.len());
    record[..length]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| format!("{:x}", u32::from_le_bytes(*word)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Writes, once frame `number` has been shown and the card has run its
/// lists, the records of its indirect executions as
/// `frame-<process>-<frame>-indirect.txt`, each line an execution's
/// number, list and kind, then its record as title memory held it, as the
/// card's copy held it after the execution and as the clamp wrote it, a
/// difference between the last two marked; those of earlier frames are
/// let go.
pub fn write(number: u64) {
    let taken = {
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        let (now, later): (Vec<Kept>, Vec<Kept>) =
            kept.drain(..).partition(|held| held.frame <= number);
        *kept = later;
        now.into_iter().find(|held| held.frame == number)
    };
    let Some(held) = taken else {
        return;
    };
    if held.buffer.cpu == 0 {
        return;
    }
    let mut text = String::new();
    for entry in &held.entries {
        let read = |offset: u64| -> [u8; RECORD_LENGTH] {
            let mut bytes = [0_u8; RECORD_LENGTH];
            if let Ok(start) = usize::try_from(entry.at + offset) {
                let from = std::ptr::with_exposed_provenance::<u8>(held.buffer.cpu + start);
                for (index, byte) in bytes.iter_mut().enumerate() {
                    *byte = unsafe { from.wrapping_add(index).read_volatile() };
                }
            }
            bytes
        };
        let card = read(0);
        let clamped = read(RECORD_BYTES);
        let (card, clamped) = (words(&card, entry.bytes), words(&clamped, entry.bytes));
        let cut = if card == clamped { "" } else { " CUT" };
        let _ = writeln!(
            text,
            "number {} list {} kind {} | title {} | card {card} | clamped {clamped}{cut}",
            entry.number,
            entry.list,
            entry.kind,
            words(&entry.title, entry.bytes)
        );
    }
    let Ok(config) = ravana_core::Config::load(&ravana_core::ConfigOverrides::default()) else {
        return;
    };
    let name = format!("frame-{}-{number}-indirect.txt", std::process::id());
    if let Err(error) = std::fs::write(config.logs_dir().join(name), text) {
        tracing::warn!(target: "host", %error, "the indirect records of a kept frame could not be written");
    }
}
