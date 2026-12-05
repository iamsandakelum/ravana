//! The card's own clock around each submission, `RAVANA_CARD_STAMPS=1`.
//! The frame line's card time runs from the call that hands a
//! submission's lists to the queue to the moment the waiting thread wakes
//! behind its signal, so the time Windows takes to hand a submission over
//! and to report it done is in it, once for every submission of a frame.
//! With the stamps on, a list holding one timestamp and its copy into a
//! read-back buffer goes in front of a submission's lists and another
//! behind its compare, both made once, in a ring of pairs; each pair's
//! stamps are read when the pair comes round again, so they lag the frames
//! by a round of the ring. A line a second tells, a frame, how many
//! submissions the card ran, how long it worked on them and how long it
//! stood between them, and the longest one.

use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
    D3D12_QUERY_TYPE_TIMESTAMP, ID3D12CommandAllocator, ID3D12CommandList,
    ID3D12GraphicsCommandList, ID3D12QueryHeap,
};
use windows::core::Interface;

use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// Whether submissions are stamped: `RAVANA_CARD_STAMPS`, only if 1.
static STAMPS: Flag = Flag::new("RAVANA_CARD_STAMPS", Rule::OnlyIfOne);

/// The pairs of lists in the ring: submissions stamped before a pair is
/// used again and its stamps read.
const PAIRS: usize = 512;

/// The bytes of one stamp.
const STAMP: u64 = 8;

/// What the stamps read so far come to, in card ticks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    /// Submissions read.
    pub submissions: u64,
    /// Ticks the card spent on them, none counted twice.
    pub working: u64,
    /// Ticks between the end of one and the start of the next.
    pub between: u64,
    /// The ticks of the longest one.
    pub longest: u64,
    /// The latest end read.
    pub end: u64,
}

impl Tally {
    /// Counts a submission the card ran from tick `start` to tick `end`.
    /// A start before the latest end read counts from that end, as the
    /// time before it was an earlier submission's; stamps never written,
    /// or out of order, count nothing.
    pub fn add(&mut self, start: u64, end: u64) {
        if start == 0 || end < start {
            return;
        }
        let from = start.max(self.end);
        if self.end != 0 {
            self.between += from - self.end;
        }
        let took = end.saturating_sub(from);
        self.submissions += 1;
        self.working += took;
        self.longest = self.longest.max(took);
        self.end = self.end.max(end);
    }
}

/// The ring of stamping lists and what they wrote.
struct Ring {
    /// The allocator the lists were recorded from, kept with them.
    _allocator: ID3D12CommandAllocator,
    /// The stamps' heap, two a pair.
    _heap: ID3D12QueryHeap,
    /// Where the stamps are copied for the processor.
    back: Buffer,
    /// The lists, the front and the back of each pair in turn.
    lists: Vec<ID3D12CommandList>,
    /// Card ticks a millisecond.
    ticks_in_a_ms: f64,
    /// The next pair.
    next: usize,
    /// What the stamps read since the last line come to.
    tally: Tally,
}

unsafe impl Send for Ring {}

/// The ring, once asked for: none when it could not be made.
static RING: OnceLock<Option<Mutex<Ring>>> = OnceLock::new();

/// Makes the ring on `host`: the heap, the read-back buffer, zeroed, and
/// the lists, each its stamp and that stamp's copy; the line's speaker
/// added.
fn make(host: &Host) -> Option<Ring> {
    let device = host.device();
    let count = u32::try_from(2 * PAIRS).ok()?;
    let description = D3D12_QUERY_HEAP_DESC {
        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
        Count: count,
        NodeMask: 0,
    };
    let mut heap: Option<ID3D12QueryHeap> = None;
    unsafe { device.CreateQueryHeap(&raw const description, &raw mut heap) }.ok()?;
    let heap = heap?;
    let bytes = u64::from(count) * STAMP;
    let back = factory::make(host, Kind::ReadBack, bytes)?;
    if back.cpu == 0 {
        return None;
    }
    let length = usize::try_from(bytes).ok()?;
    let start = std::ptr::with_exposed_provenance_mut::<u8>(back.cpu);
    unsafe { std::ptr::write_bytes(start, 0, length) };
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.ok()?;
    let mut lists = Vec::with_capacity(2 * PAIRS);
    for index in 0..count {
        let list: ID3D12GraphicsCommandList = unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
        }
        .ok()?;
        crate::removal::name(&list, || format!("the card clock's list {index}"));
        unsafe { list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, index) };
        let at = u64::from(index) * STAMP;
        unsafe {
            list.ResolveQueryData(
                &heap,
                D3D12_QUERY_TYPE_TIMESTAMP,
                index,
                1,
                &back.resource,
                at,
            );
        }
        unsafe { list.Close() }.ok()?;
        lists.push(list.cast().ok()?);
    }
    let frequency = unsafe { host.queue().GetTimestampFrequency() }.ok()?;
    crate::output::meter::add_speaker(speak);
    #[expect(
        clippy::cast_precision_loss,
        reason = "a card's clock runs far below 2^52 ticks a second"
    )]
    let ticks_in_a_ms = frequency as f64 / 1_000.0;
    Some(Ring {
        _allocator: allocator,
        _heap: heap,
        back,
        lists,
        ticks_in_a_ms,
        next: 0,
        tally: Tally::default(),
    })
}

/// The two lists to stand in front of and behind a submission's lists,
/// when stamps are asked for and the ring could be made: the next pair,
/// whose stamps of its last round are read and cleared first.
pub fn pair(host: &Host) -> Option<[ID3D12CommandList; 2]> {
    if !STAMPS.on() {
        return None;
    }
    let made = RING.get_or_init(|| make(host).map(Mutex::new)).as_ref()?;
    let mut ring = made.lock().unwrap_or_else(PoisonError::into_inner);
    let index = ring.next;
    ring.next = (index + 1) % PAIRS;
    let at = std::ptr::with_exposed_provenance_mut::<u64>(ring.back.cpu).wrapping_add(2 * index);
    let later = at.wrapping_add(1);
    let start = unsafe { at.read_volatile() };
    let end = unsafe { later.read_volatile() };
    unsafe { at.write_volatile(0) };
    unsafe { later.write_volatile(0) };
    ring.tally.add(start, end);
    let front = ring.lists.get(2 * index)?.clone();
    let back = ring.lists.get(2 * index + 1)?.clone();
    Some([front, back])
}

/// Tells, a frame over the second's `frames`, the submissions the stamps
/// read, the milliseconds the card worked on them and stood between them,
/// and the longest one; nothing in a second without any.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's ticks and frames are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let Some(Some(made)) = RING.get() else {
        return;
    };
    let mut ring = made.lock().unwrap_or_else(PoisonError::into_inner);
    let end = ring.tally.end;
    let tally = std::mem::replace(
        &mut ring.tally,
        Tally {
            end,
            ..Tally::default()
        },
    );
    if tally.submissions == 0 {
        return;
    }
    let frames = frames.max(1) as f64;
    let ms = |ticks: u64| ticks as f64 / ring.ticks_in_a_ms;
    tracing::info!(
        target: "d3d12",
        submissions = format_args!("{:.1}", tally.submissions as f64 / frames),
        working_ms = format_args!("{:.1}", ms(tally.working) / frames),
        between_ms = format_args!("{:.1}", ms(tally.between) / frames),
        longest_ms = format_args!("{:.1}", ms(tally.longest)),
        "the card's own clock around submissions, a frame"
    );
}

#[cfg(test)]
mod tests {
    use super::Tally;

    /// Submissions add up with no tick counted twice: one that starts
    /// before the last ended counts from that end, the gaps between them
    /// count apart, and stamps never written or out of order count
    /// nothing.
    #[test]
    fn submissions_add_up_once() {
        let mut tally = Tally::default();
        tally.add(1_000, 1_400);
        tally.add(1_300, 1_900);
        tally.add(2_500, 2_600);
        assert_eq!(
            tally,
            Tally {
                submissions: 3,
                working: 1_000,
                between: 600,
                longest: 500,
                end: 2_600,
            }
        );
        tally.add(0, 0);
        tally.add(3_000, 2_900);
        assert_eq!(tally.submissions, 3);
        tally.add(2_550, 2_580);
        assert_eq!(
            (tally.submissions, tally.working, tally.between),
            (4, 1_000, 600)
        );
    }
}
