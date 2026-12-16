//! The inputs of the bottom levels the frame's budget holds back, kept as
//! they were at their call (`budget`), unless
//! `RAVANA_RT_HELD_SNAPSHOTS=0`; with `RAVANA_RT_AT_CALL` on no build is
//! held, and nothing here is used. Recorded frames later, a held build would
//! read the title's vertices and indices as they stand then, which the
//! title may have written again or given back; so at the call the build is
//! made ready, and each byte range of title memory's copies its passes and
//! its build read is copied on the card, at the call's place on the calling
//! list, into the ring of the card's own memory, 64 MiB at most: a chunk
//! of its own a recording of a list, a buffer of at least 1 MiB its
//! snapshots are carved from, so no buffer is written by one list and read
//! by another of one submission ([`Chunk`]); the held build reads its region
//! once recorded ([`Frozen`]). A snapshot is good once its list is sent,
//! which marks its [`Witness`] (`book`); a list reset unsent leaves it
//! never written, and the build it held is dropped, counted. The calling
//! list and the list that builds from a snapshot each keep it until their
//! reset, so its chunk goes back to the ring only once neither may still
//! write or read it. With no room in the ring a build is not held: it goes
//! at its call past the frame's share, counted. A chunk is left in the
//! common state after every use, so a list sent in one call with another
//! that used it finds it so.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_ALIASING_BARRIER, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, ID3D12GraphicsCommandList,
};

use super::Ready;
use super::decode::{self, Read, Unpack};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

/// Whether held builds keep their inputs as they were at their call:
/// `RAVANA_RT_HELD_SNAPSHOTS`, on unless 0.
static HELD_SNAPSHOTS: Flag = Flag::new("RAVANA_RT_HELD_SNAPSHOTS", Rule::OnUnlessZero);

/// The ring's bytes.
const RING: u64 = 64 << 20;

/// What a region of a chunk starts on and is counted in.
const ALIGNMENT: u64 = 256;

/// The bytes a chunk is made with at least, so the snapshots of one list's
/// calls share one.
const CHUNK: u64 = 1 << 20;

/// The bytes one dispatch of the copy pass copies at most.
const PIECE: u64 = 4 << 20;

/// Snapshots taken, builds that went at their call past the frame's share
/// for want of room, and held builds dropped as their call's list was never
/// sent, since the start.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The bytes of the chunks the ring's snapshots lie in now, at most
/// [`RING`].
static HELD: Mutex<u64> = Mutex::new(0);

/// Whether held builds keep their inputs, as `RAVANA_RT_HELD_SNAPSHOTS`
/// says.
pub(super) fn on() -> bool {
    HELD_SNAPSHOTS.on()
}

/// Whether snapshots can be taken on `host`: the copy pass can be had.
pub(super) fn ready(host: &Host) -> bool {
    decode::ready(host)
}

/// What the ring's chunks hold with `bytes` more than `held`; none past
/// the ring.
fn room_after(held: u64, bytes: u64) -> Option<u64> {
    held.checked_add(bytes).filter(|&after| after <= RING)
}

/// Takes `bytes` of the ring's room, where it has them; whether it had.
fn reserve(bytes: u64) -> bool {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    match room_after(*held, bytes) {
        Some(after) => {
            *held = after;
            true
        }
        None => false,
    }
}

/// Gives `bytes` of the ring's room back.
fn unreserve(bytes: u64) {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    *held = held.saturating_sub(bytes);
}

/// A chunk of the ring: a buffer of the card's own memory of its own, its
/// snapshots carved from its start, written by the snapshots of one
/// recording of one list alone and read by the lists sent after it, so no
/// buffer is written in one list and read in another of one submission. It
/// counts against the ring's room while anything holds it.
pub(super) struct Chunk {
    /// The memory, in the common state between uses; none once let go.
    buffer: Option<Buffer>,
    /// The bytes carved from its start so far.
    carved: Mutex<u64>,
    /// Whether its first use, behind a wait for any memory it shares with
    /// a buffer before it, is still to come.
    fresh: AtomicBool,
}

impl Chunk {
    /// A chunk of `bytes` on `host`, counted against the ring's room; none
    /// past the room or where the card gives no memory for it.
    fn made(host: &Host, bytes: u64) -> Option<Arc<Self>> {
        if !reserve(bytes) {
            return None;
        }
        let Some(buffer) = factory::make(host, Kind::Unordered, bytes) else {
            unreserve(bytes);
            return None;
        };
        Some(Arc::new(Self {
            buffer: Some(buffer),
            carved: Mutex::new(0),
            fresh: AtomicBool::new(true),
        }))
    }

    /// Carves `bytes`, a multiple of [`ALIGNMENT`], from what is left of
    /// it: where they start, none where too little is left.
    fn carve(&self, bytes: u64) -> Option<u64> {
        let size = self.buffer.as_ref()?.size;
        let mut carved = self.carved.lock().unwrap_or_else(PoisonError::into_inner);
        let at = *carved;
        (at + bytes <= size).then(|| {
            *carved = at + bytes;
            at
        })
    }

    /// Its memory.
    fn buffer(&self) -> Option<&Buffer> {
        self.buffer.as_ref()
    }
}

impl std::fmt::Debug for Chunk {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Chunk")
            .field("bytes", &self.buffer.as_ref().map(|buffer| buffer.size))
            .finish_non_exhaustive()
    }
}

// SAFETY: D3D12 objects are free-threaded, and what is carved is kept
// behind a lock.
unsafe impl Send for Chunk {}
// SAFETY: as above.
unsafe impl Sync for Chunk {}

impl Drop for Chunk {
    fn drop(&mut self) {
        if let Some(buffer) = self.buffer.take() {
            unreserve(buffer.size);
            crate::resource::release::elsewhere(buffer);
        }
    }
}

/// `reads`, each a card address and its bytes, each from the start of its
/// dword, in order and those that overlap joined; none of no bytes.
fn joined(reads: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut sorted: Vec<(u64, u64)> = reads
        .iter()
        .filter(|&&(_, len)| len > 0)
        .map(|&(at, len)| (at & !3, len + (at & 3)))
        .collect();
    sorted.sort_unstable();
    let mut joined: Vec<(u64, u64)> = Vec::with_capacity(sorted.len());
    for (at, len) in sorted {
        match joined.last_mut() {
            Some((start, bytes)) if at < *start + *bytes => {
                *bytes = (*bytes).max(at + len - *start);
            }
            _ => joined.push((at, len)),
        }
    }
    joined
}

/// The copies of the `len` bytes at card address `card` to `into`, a
/// dispatch for each [`PIECE`] of them.
fn pieces((card, len): (u64, u64), into: u64) -> impl Iterator<Item = (Unpack, u64)> {
    (0..len.div_ceil(PIECE)).filter_map(move |piece| {
        let offset = piece * PIECE;
        let read = Read {
            at: card + offset,
            len: (len - offset).min(PIECE),
        };
        Unpack::copied_bytes(read).map(|copy| (copy, into + offset))
    })
}

/// Whether a snapshot's list was sent, is waiting to be, or was reset
/// unsent.
#[derive(Debug, Default)]
pub(super) struct Sent(AtomicU8);

/// What [`Sent`] holds before its list is sent.
const WAITING: u8 = 0;

/// What [`Sent`] holds once its list is sent.
const SENT: u8 = 1;

/// What [`Sent`] holds where its list was reset unsent.
const ABANDONED: u8 = 2;

/// Whether a held build may read its snapshot on a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Usable {
    /// Yes: its list was sent, so the card writes it first, or the list
    /// is the one that copies it, earlier.
    Yes,
    /// Not yet: its list, another, is not sent yet.
    NotYet,
    /// Never: its list was let go unsent.
    Never,
}

/// Where a snapshot's list stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stand {
    /// Not sent yet.
    Waiting,
    /// Sent: the card writes the snapshot before any list sent after.
    Sent,
    /// Reset unsent: the snapshot is never written.
    Abandoned,
}

/// Held with what a list did to the book of structures until the list is
/// sent, which marks its snapshot good; let go unsent, it marks the
/// snapshot abandoned.
#[derive(Debug)]
pub(crate) struct Witness(Arc<Sent>);

impl Witness {
    /// Marks the snapshot good, its list sent.
    pub(crate) fn sent(&self) {
        let _ = (self.0)
            .0
            .compare_exchange(WAITING, SENT, Ordering::AcqRel, Ordering::Relaxed);
    }
}

impl Drop for Witness {
    fn drop(&mut self) {
        let _ =
            (self.0)
                .0
                .compare_exchange(WAITING, ABANDONED, Ordering::AcqRel, Ordering::Relaxed);
    }
}

/// The bytes a held build reads as they were at its call: where each byte
/// range read lies in a chunk of the ring, the chunk given back once
/// nothing holds it.
#[derive(Debug)]
pub(super) struct Snapshot {
    /// The chunk it lies in; none for the tests' own.
    chunk: Option<Arc<Chunk>>,
    /// Each range: its card address in title memory's copy, its bytes and
    /// its card address in the chunk.
    parts: Vec<(u64, u64, u64)>,
    /// Where its list stands.
    sent: Arc<Sent>,
    /// The number of the list that copies it.
    writer: u64,
}

impl Snapshot {
    /// Where the snapshot holds the `len` bytes at card address `at` of
    /// title memory's copy: their card address in its chunk, where one of
    /// its ranges holds them whole. The chunk keeps each range's place in
    /// a dword, so what lay on two or four bytes still does.
    pub(super) fn find(&self, at: u64, len: u64) -> Option<u64> {
        self.parts.iter().find_map(|&(start, bytes, into)| {
            let offset = at.checked_sub(start)?;
            (offset.saturating_add(len) <= bytes).then_some(into + offset)
        })
    }

    /// The chunk it lies in, which a list reading it moves to a state to
    /// read it in ([`read_on`]).
    pub(super) fn chunk(&self) -> Option<&Arc<Chunk>> {
        self.chunk.as_ref()
    }

    /// Whether a held build may read it on the list numbered `list`.
    pub(super) fn usable_on(&self, list: u64) -> Usable {
        match self.stand() {
            Stand::Sent => Usable::Yes,
            Stand::Abandoned => Usable::Never,
            Stand::Waiting if list == self.writer => Usable::Yes,
            Stand::Waiting => Usable::NotYet,
        }
    }

    /// Where its list stands.
    pub(super) fn stand(&self) -> Stand {
        match self.sent.0.load(Ordering::Acquire) {
            SENT => Stand::Sent,
            ABANDONED => Stand::Abandoned,
            _ => Stand::Waiting,
        }
    }

    /// A snapshot of `parts` in no chunk, copied on the list numbered
    /// `writer`, for the tests.
    #[cfg(test)]
    pub(super) fn written(parts: Vec<(u64, u64, u64)>, writer: u64) -> (Self, Witness) {
        let sent = Arc::new(Sent::default());
        let witness = Witness(Arc::clone(&sent));
        (
            Self {
                chunk: None,
                parts,
                sent,
                writer,
            },
            witness,
        )
    }
}

/// A held build's inputs as they were at its call: its snapshot, and the
/// build made ready at its call, reading the snapshot.
#[derive(Clone)]
pub(super) struct Frozen {
    /// The bytes it reads.
    pub(super) snapshot: Arc<Snapshot>,
    /// The build, made ready.
    pub(super) made: Ready,
}

impl Frozen {
    /// Whether the build may be recorded on the list numbered `list`.
    pub(super) fn usable_on(&self, list: u64) -> Usable {
        self.snapshot.usable_on(list)
    }
}

impl std::fmt::Debug for Frozen {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Frozen")
            .field("snapshot", &self.snapshot)
            .finish_non_exhaustive()
    }
}

/// Copies on `list` of `host`, at this place, after a wait for every
/// unordered access, the byte `reads` a build makes, each a card address in
/// title memory's copy and its bytes, into the list's open chunk of the
/// ring, or into a new one of at least [`CHUNK`] made its open chunk where
/// too little is left in it, the list keeping the chunk until its reset, so
/// its copies never write a buffer let go: the snapshot, with the witness
/// the list's book changes are to hold; none of no bytes, or without
/// room in the ring.
pub(super) fn take(
    host: &Host,
    list: &mut HostList,
    reads: &[(u64, u64)],
) -> Option<(Arc<Snapshot>, Witness)> {
    let ranges = joined(reads);
    let sizes: Vec<u64> = ranges
        .iter()
        .map(|&(_, len)| len.next_multiple_of(ALIGNMENT))
        .collect();
    let bytes = sizes.iter().copied().fold(0, u64::saturating_add);
    if bytes == 0 {
        return None;
    }
    let open = super::book::open_chunk(list);
    let carved = open
        .as_ref()
        .and_then(|chunk| chunk.carve(bytes).map(|at| (Arc::clone(chunk), at)));
    let (chunk, start) = if let Some(carved) = carved {
        carved
    } else {
        let chunk = Chunk::made(host, bytes.max(CHUNK))?;
        let at = chunk.carve(bytes)?;
        *open = Some(Arc::clone(&chunk));
        (chunk, at)
    };
    let buffer = chunk.buffer()?;
    let mut parts = Vec::with_capacity(ranges.len());
    let mut copies = Vec::with_capacity(ranges.len());
    let mut at = start;
    for (&(card, len), size) in ranges.iter().zip(sizes) {
        let into = buffer.gpu + at;
        copies.extend(pieces((card, len), into));
        parts.push((card, len, into));
        at += size;
    }
    let mut before = vec![crate::list::barrier::every_access()];
    if chunk.fresh.swap(false, Ordering::AcqRel) {
        before.push(any_aliasing());
    }
    before.push(crate::draw::clamp::moved(
        &buffer.resource,
        D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    ));
    let commands = list.list();
    unsafe { commands.ResourceBarrier(&before) };
    decode::record(host, commands, &copies);
    let after = crate::draw::clamp::moved(
        &buffer.resource,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_COMMON,
    );
    unsafe { commands.ResourceBarrier(std::slice::from_ref(&after)) };
    list.keep_alive(Arc::clone(&chunk) as super::Kept);
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    let sent = Arc::new(Sent::default());
    let witness = Witness(Arc::clone(&sent));
    let snapshot = Snapshot {
        chunk: Some(chunk),
        parts,
        sent,
        writer: list.number(),
    };
    Some((Arc::new(snapshot), witness))
}

/// A wait for any memory a buffer shares with one before it, before its
/// first use.
fn any_aliasing() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Aliasing: ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                pResourceBefore: ManuallyDrop::new(None),
                pResourceAfter: ManuallyDrop::new(None),
            }),
        },
    }
}

/// Records on `list` the moves of `chunks` from the common state to one
/// their held builds' passes and builds read them in, when `reading`, or
/// back.
pub(super) fn read_on(list: &ID3D12GraphicsCommandList, chunks: &[Arc<Chunk>], reading: bool) {
    let (before, after) = if reading {
        (
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        )
    } else {
        (
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            D3D12_RESOURCE_STATE_COMMON,
        )
    };
    let moves: Vec<D3D12_RESOURCE_BARRIER> = chunks
        .iter()
        .filter_map(|chunk| chunk.buffer())
        .map(|buffer| crate::draw::clamp::moved(&buffer.resource, before, after))
        .collect();
    if !moves.is_empty() {
        unsafe { list.ResourceBarrier(&moves) };
    }
}

/// Counts a build that went at its call past the frame's share for want of
/// room in the ring.
pub(super) fn went_past() {
    COUNTS[1].fetch_add(1, Ordering::Relaxed);
}

/// Counts a held build dropped as its call's list was never sent.
pub(super) fn dropped() {
    COUNTS[2].fetch_add(1, Ordering::Relaxed);
}

/// The snapshots taken, the builds that went past the frame's share for
/// want of room and the held builds dropped unsent, since the start; and
/// the ring's free bytes.
pub(super) fn figures() -> ([u64; 3], u64) {
    let held = *HELD.lock().unwrap_or_else(PoisonError::into_inner);
    (
        COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed)),
        RING.saturating_sub(held),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, PoisonError};

    use super::{
        CHUNK, PIECE, RING, Snapshot, Stand, Usable, figures, joined, pieces, ready, room_after,
        take,
    };
    use crate::list::host::HostList;
    use crate::memory::factory::{Kind, make};

    /// The ring's room is counted in the bytes of its chunks: one fits
    /// while what is held and it stay within the ring, the room left told,
    /// and none past it.
    #[test]
    fn the_ring_counts_its_room() {
        let quarter = RING / 4;
        assert_eq!(room_after(0, quarter), Some(quarter));
        assert_eq!(room_after(3 * quarter, quarter), Some(RING));
        assert_eq!(room_after(3 * quarter + 1, quarter), None);
        assert_eq!(room_after(RING, 1), None);
    }

    /// On the card: the snapshots of one list's recording share its open
    /// chunk while it has room, another list's lie in a chunk of their own,
    /// so no chunk is written by two lists; the ring fills: four snapshots
    /// of 16 MiB each, copied in pieces of 4 MiB, take its 64 MiB in four
    /// chunks, and one more finds no room; one let go gives its chunk back
    /// once its list, which keeps the chunks it writes, is reset, making room
    /// for the next, in a new chunk of 1 MiB, which keeps its
    /// bytes' place in a dword; the copies run without a fault, and once
    /// all are let go and the lists reset the ring is free again.
    #[test]
    fn the_ring_fills_on_the_card() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(host) = crate::host::host() else {
            return;
        };
        if !ready(host) {
            return;
        }
        assert_eq!(figures().1, RING);
        let quarter = RING / 4;
        let source = make(host, Kind::Shared, quarter).unwrap();
        let mut other = HostList::fresh(host).unwrap();
        let (one, _first) = take(host, &mut other, &[(source.gpu, 64)]).unwrap();
        let (two, _second) = take(host, &mut other, &[(source.gpu + 4096, 64)]).unwrap();
        let shared = |left: &Snapshot, right: &Snapshot| match (left.chunk(), right.chunk()) {
            (Some(left), Some(right)) => Arc::ptr_eq(left, right),
            _ => false,
        };
        assert!(shared(&one, &two));
        let mut list = HostList::fresh(host).unwrap();
        let (three, _third) = take(host, &mut list, &[(source.gpu, 64)]).unwrap();
        assert!(!shared(&one, &three));
        drop((one, two, three));
        other.recycle();
        list.recycle();
        assert_eq!(figures().1, RING);
        let mut list = HostList::fresh(host).unwrap();
        let mut taken: Vec<_> = (0..4)
            .map(|_| take(host, &mut list, &[(source.gpu, quarter)]).unwrap())
            .collect();
        assert_eq!(figures().1, 0);
        assert!(take(host, &mut list, &[(source.gpu, 4)]).is_none());
        assert!(list.close().is_ok());
        assert!(host.run_now(&[list.command_list()]).is_ok());
        drop(taken.remove(1));
        assert_eq!(figures().1, 0);
        list.recycle();
        assert_eq!(figures().1, quarter);
        let mut next = HostList::fresh(host).unwrap();
        let (again, _witness) = take(host, &mut next, &[(source.gpu + 6, 1000)]).unwrap();
        let at = again.find(source.gpu + 6, 1000).unwrap();
        assert_eq!(at % 4, 2);
        assert_eq!(figures().1, quarter - CHUNK);
        assert!(next.close().is_ok());
        assert!(host.run_now(&[next.command_list()]).is_ok());
        assert_eq!(host.removed(), None);
        next.recycle();
        drop((taken, again));
        assert_eq!(figures().1, RING);
        assert_eq!(crate::removal::layer_messages(host.device()), None);
    }

    /// The reads a snapshot copies start on their dword, sorted, those
    /// that overlap joined and those of no bytes left out; touching ones
    /// stay apart.
    #[test]
    fn reads_are_joined_where_they_overlap() {
        let reads = [
            (0x2002, 10),
            (0x1000, 64),
            (0x1020, 64),
            (0x3000, 0),
            (0x1060, 4),
        ];
        assert_eq!(joined(&reads), [(0x1000, 0x60), (0x1060, 4), (0x2000, 12)]);
        assert_eq!(joined(&[]).len(), 0);
    }

    /// A range past one dispatch's bytes is copied in pieces, each to its
    /// own place.
    #[test]
    fn great_ranges_are_copied_in_pieces() {
        let copies: Vec<u64> = pieces((0x10_0000, 2 * PIECE + 8), 0x900_0000)
            .map(|(_, into)| into)
            .collect();
        assert_eq!(
            copies,
            [0x900_0000, 0x900_0000 + PIECE, 0x900_0000 + 2 * PIECE]
        );
    }

    /// A snapshot finds a range it holds whole, at its place in its chunk,
    /// and no other; it waits until its list is sent, and is abandoned
    /// where the list is let go unsent.
    #[test]
    fn snapshots_find_their_ranges_and_wait_for_their_list() {
        let (snapshot, witness) =
            Snapshot::written(vec![(0x1000, 100, 0x9_0000), (0x2000, 64, 0x9_0100)], 7);
        assert_eq!(snapshot.find(0x1000, 100), Some(0x9_0000));
        assert_eq!(snapshot.find(0x1010, 40), Some(0x9_0010));
        assert_eq!(snapshot.find(0x1010, 100), None);
        assert_eq!(snapshot.find(0x2000, 64), Some(0x9_0100));
        assert_eq!(snapshot.find(0x3000, 4), None);
        assert_eq!(snapshot.stand(), Stand::Waiting);
        assert_eq!(snapshot.usable_on(7), Usable::Yes);
        assert_eq!(snapshot.usable_on(8), Usable::NotYet);
        witness.sent();
        drop(witness);
        assert_eq!(snapshot.stand(), Stand::Sent);
        assert_eq!(snapshot.usable_on(8), Usable::Yes);
        let (unsent, witness) = Snapshot::written(vec![(0x4000, 8, 0x9_0200)], 7);
        drop(witness);
        assert_eq!(unsent.stand(), Stand::Abandoned);
        assert_eq!(unsent.usable_on(7), Usable::Never);
    }
}
