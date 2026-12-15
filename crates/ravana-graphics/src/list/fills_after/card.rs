//! The card memory a list copies its fills after a write of their own
//! bytes into, `RAVANA_FILLS_AFTER_WRITES`: pieces on 256 bytes cut from
//! chunks of 256 KiB of the card's own memory, each chunk running 64 KiB
//! past what is cut from it, as a root constant view may read 64 KiB from
//! where it binds. The chunks a list took go back as it is reset, after the
//! card has run it, to at most 16 spare ones for the lists to come. A list
//! keeps the piece each fill took by the bytes filled, until it writes them
//! again. A copy into a piece waits for everything recorded before it where
//! the list was given a write since the last such wait, and the chunk and
//! the buffer it read go back to the common state behind it, as the steps
//! on the card leave theirs: what reads the piece after it sees what it
//! wrote, and what writes that buffer after it waits for its read.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12GraphicsCommandList};
use windows::core::Interface;

use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// What a piece's start is a multiple of: a constant view's alignment.
const ALIGNMENT: u64 = 256;

/// The bytes of a chunk pieces are cut from, its guard left out.
const CHUNK: u64 = 256 << 10;

/// The bytes a chunk runs past what is cut from it: what a root constant
/// view may read from where it binds.
const GUARD: u64 = 64 << 10;

/// The most spare chunks kept.
const KEPT: usize = 16;

/// `D3D12_RESOURCE_STATE_COPY_DEST`.
const COPY_DEST: u32 = 0x400;

/// `D3D12_RESOURCE_STATE_COPY_SOURCE`.
const COPY_SOURCE: u32 = 0x800;

/// The common state, which a buffer is promoted out of on its next use.
const COMMON: u32 = 0;

/// Chunks no list holds, each with the device it was made on.
static SPARE: Mutex<Vec<(usize, Buffer)>> = Mutex::new(Vec::new());

/// A list's card memory for fills after its own writes.
#[derive(Debug, Default)]
pub struct Pieces {
    /// The device its chunks were made on, 0 before the first.
    device: usize,
    /// The chunks it took, pieces cut from the last.
    chunks: Vec<Buffer>,
    /// The bytes of the last chunk cut.
    used: u64,
    /// The card address of the piece each fill took, by the title address
    /// and bytes filled.
    taken: HashMap<(u64, u64), u64>,
    /// The writes the list was given so far.
    writes: u64,
    /// The writes the list had been given at the last wait in front of a
    /// copy into a piece; none before the first.
    waited: Option<u64>,
}

impl Pieces {
    /// The card address of the piece `length` bytes of title memory at
    /// `from` were copied into since the list last wrote them.
    pub fn taken(&self, from: u64, length: u64) -> Option<u64> {
        self.taken.get(&(from, length)).copied()
    }

    /// Notes that the list writes title `[from, to)` from here on: the
    /// pieces holding any of those bytes are forgotten, and the next copy
    /// waits for what was recorded before it.
    pub fn written(&mut self, from: u64, to: u64) {
        self.writes = self.writes.wrapping_add(1);
        if !self.taken.is_empty() {
            self.taken
                .retain(|&(start, length), _| start >= to || start.saturating_add(length) <= from);
        }
    }

    /// Forgets every piece, as the list writes title memory at its
    /// submission.
    pub fn forget(&mut self) {
        self.writes = self.writes.wrapping_add(1);
        self.taken.clear();
    }

    /// Copies on the card, recorded on `list` of `host`'s device, `copied`
    /// bytes from `offset` of `source`, the buffer shaders bind of a copy
    /// of title memory, into a piece of `length` bytes, at least `copied`,
    /// noted as holding `length` bytes of title memory at `from`: the card
    /// address of the piece. None when no card memory can be had.
    pub fn copy(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        (source, offset): (&Buffer, u64),
        (from, length, copied): (u64, u64, u64),
    ) -> Option<u64> {
        let (chunk, at) = self.cut(host, length)?;
        let lead = self.waited != Some(self.writes);
        record(
            host.device(),
            list,
            lead,
            (source, offset),
            (&chunk, at),
            copied,
        );
        self.waited = Some(self.writes);
        let gpu = chunk.gpu + at;
        self.taken.insert((from, length), gpu);
        Some(gpu)
    }

    /// A piece of `length` bytes on 256 with 64 KiB of its chunk after its
    /// start, on `host`: the chunk it lies in, held until the list is
    /// reset, and its offset there. None when no card memory can be had.
    fn cut(&mut self, host: &Host, length: u64) -> Option<(Buffer, u64)> {
        let bytes = length.max(1).checked_next_multiple_of(ALIGNMENT)?;
        if let Some(chunk) = self.chunks.last()
            && chunk.size.saturating_sub(GUARD + self.used) >= bytes
        {
            let at = self.used;
            self.used += bytes;
            return Some((chunk.clone(), at));
        }
        self.device = device_of(host);
        let chunk = chunk_of(self.device, host, bytes.max(CHUNK) + GUARD)?;
        self.used = bytes;
        self.chunks.push(chunk.clone());
        Some((chunk, 0))
    }
}

impl Drop for Pieces {
    /// Gives its chunks back to the spare ones, as the list is reset once
    /// the card has run it.
    fn drop(&mut self) {
        let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
        for chunk in self.chunks.drain(..) {
            if spare.len() < KEPT {
                spare.push((self.device, chunk));
            }
        }
    }
}

/// The identity of `host`'s device.
fn device_of(host: &Host) -> usize {
    host.device().as_raw().addr()
}

/// A chunk of `bytes` on `host`, whose device is `device`: a spare one made
/// on that device, else a new one in the card's own memory.
fn chunk_of(device: usize, host: &Host, bytes: u64) -> Option<Buffer> {
    let kept = {
        let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
        spare
            .iter()
            .rposition(|(made_on, chunk)| *made_on == device && chunk.size == bytes)
            .map(|at| spare.remove(at).1)
    };
    kept.or_else(|| factory::make_for_lists(host, Kind::Unordered, bytes))
}

/// Records on `list` of `device` a copy of `length` bytes from `offset` of
/// `source` into `into` at `at`: behind a wait for everything recorded
/// before it where `lead`, the destination and the source moved back to
/// the common state behind it, which waits for the copy before what reads
/// the destination or writes the source after it, the constant view
/// reading the destination finding it promoted again.
fn record(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    lead: bool,
    (source, offset): (&Buffer, u64),
    (into, at): (&Buffer, u64),
    length: u64,
) {
    if lead {
        crate::list::barrier::everything(device, list);
    }
    unsafe {
        list.CopyBufferRegion(
            &into.resource,
            into.at + at,
            &source.resource,
            source.at + offset,
            length,
        );
    }
    crate::resource::copies::transitions(
        list,
        &[
            (&into.resource, COPY_DEST, COMMON),
            (&source.resource, COPY_SOURCE, COMMON),
        ],
    );
}

#[cfg(test)]
mod tests;
