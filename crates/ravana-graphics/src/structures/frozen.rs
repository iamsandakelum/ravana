//! The inputs of the bottom levels the frame's budget holds back, kept as
//! they were at their call (`budget`), unless
//! `RAVANA_RT_HELD_SNAPSHOTS=0`. Recorded frames later, a held build would
//! read the title's vertices and indices as they stand then, which the
//! title may have written again or given back; so at the call the build is
//! made ready, and each byte range of title memory's copies its passes and
//! its build read is copied on the card, at the call's place on the calling
//! list, into a region of a ring of the card's own memory, 64 MiB; the held
//! build reads that region once recorded ([`Frozen`]). A snapshot is good
//! once its list is sent, which marks its [`Witness`] (`book`); a list
//! reset unsent leaves it never written, and the build it held is dropped,
//! counted. The calling list and the list that builds from a snapshot each
//! keep it until their reset, so its region is cut again only once neither
//! may still write or read it. With no room in the ring a build is not
//! held: it goes at its call past the frame's share, counted. The ring is
//! left in the common state after every use, so a list sent in one call
//! with another that used it finds it so.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, ID3D12GraphicsCommandList,
};

use super::Ready;
use super::decode::{self, Read, Unpack};
use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// Whether held builds keep their inputs as they were at their call:
/// `RAVANA_RT_HELD_SNAPSHOTS`, on unless 0.
static HELD_SNAPSHOTS: Flag = Flag::new("RAVANA_RT_HELD_SNAPSHOTS", Rule::OnUnlessZero);

/// The ring's bytes.
const RING: u64 = 64 << 20;

/// What a region of the ring starts on and is counted in.
const ALIGNMENT: u64 = 256;

/// The bytes one dispatch of the copy pass copies at most.
const PIECE: u64 = 4 << 20;

/// Snapshots taken, builds that went at their call past the frame's share
/// for want of room, and held builds dropped as their call's list was never
/// sent, since the start.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The ring: the card's memory and its free ranges, first fit.
#[derive(Debug)]
struct Ring {
    /// The memory, in the common state between uses.
    buffer: Buffer,
    /// The free ranges, by start, as (start, bytes), apart and in order.
    free: Mutex<Vec<(u64, u64)>>,
}

// SAFETY: D3D12 objects are free-threaded, and the free ranges are kept
// behind a lock.
unsafe impl Send for Ring {}
// SAFETY: as above.
unsafe impl Sync for Ring {}

/// The ring on the host device, made the first time; none, said once,
/// where the card gives no memory for it.
static THE_RING: OnceLock<Option<Ring>> = OnceLock::new();

/// Whether held builds keep their inputs, as `RAVANA_RT_HELD_SNAPSHOTS`
/// says.
pub(super) fn on() -> bool {
    HELD_SNAPSHOTS.on()
}

/// Whether snapshots can be taken on `host`: the ring and the copy pass
/// can be had.
pub(super) fn ready(host: &Host) -> bool {
    decode::ready(host) && ring(host).is_some()
}

/// The ring on `host`, made the first time.
fn ring(host: &Host) -> Option<&'static Ring> {
    THE_RING
        .get_or_init(|| {
            let made = factory::make(host, Kind::Unordered, RING).map(|buffer| Ring {
                buffer,
                free: Mutex::new(vec![(0, RING)]),
            });
            if made.is_none() {
                tracing::warn!(target: "d3d12", "the ring that keeps held structure builds' inputs cannot be made: builds the frame's share holds back read the title's memory once recorded");
            }
            made
        })
        .as_ref()
}

/// Cuts `bytes`, a multiple of [`ALIGNMENT`], from the first of the `free`
/// ranges that holds them; where it starts, none where none holds them.
fn cut(free: &mut Vec<(u64, u64)>, bytes: u64) -> Option<u64> {
    let place = free.iter().position(|&(_, len)| len >= bytes)?;
    let (start, len) = free[place];
    if len == bytes {
        free.remove(place);
    } else {
        free[place] = (start + bytes, len - bytes);
    }
    Some(start)
}

/// Gives the `bytes` at `start` back to the `free` ranges, joined to those
/// it touches.
fn give(free: &mut Vec<(u64, u64)>, (start, bytes): (u64, u64)) {
    let place = free.partition_point(|&(other, _)| other < start);
    free.insert(place, (start, bytes));
    if place + 1 < free.len() && free[place].0 + free[place].1 == free[place + 1].0 {
        free[place].1 += free[place + 1].1;
        free.remove(place + 1);
    }
    if place > 0 && free[place - 1].0 + free[place - 1].1 == free[place].0 {
        free[place - 1].1 += free[place].1;
        free.remove(place);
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

/// The bytes a held build reads as they were at its call: a region of the
/// ring and where each byte range read lies in it, the region given back
/// once nothing holds the snapshot.
#[derive(Debug)]
pub(super) struct Snapshot {
    /// The region: where it starts in the ring and its bytes.
    region: (u64, u64),
    /// Whether the region was cut from the ring, and goes back to it.
    ringed: bool,
    /// Each range: its card address in title memory's copy, its bytes and
    /// its card address in the region.
    parts: Vec<(u64, u64, u64)>,
    /// Where its list stands.
    sent: Arc<Sent>,
    /// The number of the list that copies it.
    writer: u64,
}

impl Snapshot {
    /// Where the snapshot holds the `len` bytes at card address `at` of
    /// title memory's copy: their card address in the region, where one of
    /// its ranges holds them whole. The region keeps each range's place in
    /// a dword, so what lay on two or four bytes still does.
    pub(super) fn find(&self, at: u64, len: u64) -> Option<u64> {
        self.parts.iter().find_map(|&(start, bytes, into)| {
            let offset = at.checked_sub(start)?;
            (offset.saturating_add(len) <= bytes).then_some(into + offset)
        })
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

    /// A snapshot of `parts` in `region`, copied on the list numbered
    /// `writer`, for the tests.
    #[cfg(test)]
    pub(super) fn written(
        region: (u64, u64),
        parts: Vec<(u64, u64, u64)>,
        writer: u64,
    ) -> (Self, Witness) {
        let sent = Arc::new(Sent::default());
        let witness = Witness(Arc::clone(&sent));
        (
            Self {
                region,
                ringed: false,
                parts,
                sent,
                writer,
            },
            witness,
        )
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        if let Some(ring) = THE_RING
            .get()
            .and_then(Option::as_ref)
            .filter(|_| self.ringed)
        {
            give(
                &mut ring.free.lock().unwrap_or_else(PoisonError::into_inner),
                self.region,
            );
        }
    }
}

/// A held build's inputs as they were at its call: its snapshot, and the
/// build made ready at its call, reading the snapshot.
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

/// Copies on `list` of `host`, numbered `writer`, at this place, after a
/// wait for every unordered access, the byte `reads` a build makes, each
/// a card address in title memory's copy and its bytes, into one region of
/// the ring: the snapshot, with the witness its list's book changes are to
/// hold; none of no bytes, or without the ring or room in it.
pub(super) fn take(
    host: &Host,
    (list, writer): (&ID3D12GraphicsCommandList, u64),
    reads: &[(u64, u64)],
) -> Option<(Arc<Snapshot>, Witness)> {
    let ring = ring(host)?;
    let ranges = joined(reads);
    let sizes: Vec<u64> = ranges
        .iter()
        .map(|&(_, len)| len.next_multiple_of(ALIGNMENT))
        .collect();
    let bytes = sizes.iter().copied().fold(0, u64::saturating_add);
    if bytes == 0 {
        return None;
    }
    let start = cut(
        &mut ring.free.lock().unwrap_or_else(PoisonError::into_inner),
        bytes,
    )?;
    let mut parts = Vec::with_capacity(ranges.len());
    let mut copies = Vec::with_capacity(ranges.len());
    let mut at = start;
    for (&(card, len), size) in ranges.iter().zip(sizes) {
        let into = ring.buffer.gpu + at;
        copies.extend(pieces((card, len), into));
        parts.push((card, len, into));
        at += size;
    }
    let before = [
        crate::list::barrier::every_access(),
        crate::draw::clamp::moved(
            &ring.buffer.resource,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        ),
    ];
    unsafe { list.ResourceBarrier(&before) };
    decode::record(host, list, &copies);
    moved(
        list,
        ring,
        (
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COMMON,
        ),
    );
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    let sent = Arc::new(Sent::default());
    let witness = Witness(Arc::clone(&sent));
    let snapshot = Snapshot {
        region: (start, bytes),
        ringed: true,
        parts,
        sent,
        writer,
    };
    Some((Arc::new(snapshot), witness))
}

/// Records on `list` the ring's move from the common state to one its held
/// builds' passes and builds read it in, when `reading`, or back.
pub(super) fn read_on(host: &Host, list: &ID3D12GraphicsCommandList, reading: bool) {
    let Some(ring) = ring(host) else {
        return;
    };
    let states = if reading {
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
    moved(list, ring, states);
}

/// Records on `list` the ring's move from one state to another.
fn moved(
    list: &ID3D12GraphicsCommandList,
    ring: &Ring,
    (before, after): (D3D12_RESOURCE_STATES, D3D12_RESOURCE_STATES),
) {
    let barrier = crate::draw::clamp::moved(&ring.buffer.resource, before, after);
    unsafe { list.ResourceBarrier(std::slice::from_ref(&barrier)) };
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
    let free = THE_RING.get().and_then(Option::as_ref).map_or(0, |ring| {
        ring.free
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|&(_, len)| len)
            .sum()
    });
    (
        COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed)),
        free,
    )
}

#[cfg(test)]
mod tests {
    use std::sync::PoisonError;

    use super::{
        PIECE, RING, Snapshot, Stand, Usable, cut, figures, give, joined, pieces, ready, take,
    };
    use crate::list::host::HostList;
    use crate::memory::factory::{Kind, make};

    /// On the card: the ring fills: four snapshots of 16 MiB each, copied
    /// in pieces of 4 MiB, take its 64 MiB, and one more finds no room; one
    /// given back makes room for the next, which keeps its bytes' place in
    /// a dword; the copies run without a fault, and once all are let go the
    /// ring is free again.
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
        let mut list = HostList::fresh(host).unwrap();
        let mut taken: Vec<_> = (0..4)
            .map(|_| take(host, (list.list(), list.number()), &[(source.gpu, quarter)]).unwrap())
            .collect();
        assert_eq!(figures().1, 0);
        assert!(take(host, (list.list(), list.number()), &[(source.gpu, 4)]).is_none());
        drop(taken.remove(1));
        assert_eq!(figures().1, quarter);
        let (again, _witness) = take(
            host,
            (list.list(), list.number()),
            &[(source.gpu + 6, 1000)],
        )
        .unwrap();
        let at = again.find(source.gpu + 6, 1000).unwrap();
        assert_eq!(at % 4, 2);
        assert_eq!(figures().1, quarter - 1024);
        assert!(list.close().is_ok());
        assert!(host.run_now(&[list.command_list()]).is_ok());
        assert_eq!(host.removed(), None);
        list.recycle();
        drop((taken, again));
        assert_eq!(figures().1, RING);
        assert_eq!(crate::removal::layer_messages(host.device()), None);
    }

    /// The ring is cut first fit and fills: a cut past what is free gives
    /// none; ranges given back join those they touch, so a ring cut whole
    /// and given back in any order is one free range again.
    #[test]
    fn the_ring_fills_and_joins() {
        let mut free = vec![(0, 1024)];
        assert_eq!(cut(&mut free, 512), Some(0));
        assert_eq!(cut(&mut free, 256), Some(512));
        assert_eq!(cut(&mut free, 512), None);
        assert_eq!(cut(&mut free, 256), Some(768));
        assert_eq!(cut(&mut free, 256), None);
        give(&mut free, (512, 256));
        give(&mut free, (0, 512));
        assert_eq!(free, [(0, 768)]);
        assert_eq!(cut(&mut free, 768), Some(0));
        give(&mut free, (0, 768));
        give(&mut free, (768, 256));
        assert_eq!(free, [(0, 1024)]);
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

    /// A snapshot finds a range it holds whole, at its place in the region,
    /// and no other; it waits until its list is sent, and is abandoned
    /// where the list is let go unsent.
    #[test]
    fn snapshots_find_their_ranges_and_wait_for_their_list() {
        let (snapshot, witness) = Snapshot::written(
            (0, 512),
            vec![(0x1000, 100, 0x9_0000), (0x2000, 64, 0x9_0100)],
            7,
        );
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
        let (unsent, witness) = Snapshot::written((512, 256), vec![(0x4000, 8, 0x9_0200)], 7);
        drop(witness);
        assert_eq!(unsent.stand(), Stand::Abandoned);
        assert_eq!(unsent.usable_on(7), Usable::Never);
    }
}
