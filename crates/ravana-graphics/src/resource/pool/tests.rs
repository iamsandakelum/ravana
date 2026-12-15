//! The pool's free ranges and kept blocks, with values of its own, and the
//! blocks kept and leaving while the caches on the card give way.

use super::{Block, Found, Pool, cut, locked};
use super::{
    PACKED_KEPT, PC_KEPT, Ranges, SPARE, SPARE_KEPT, block_fits, chosen, kept_for, leave_each,
    leave_line, order, over, pc_grows, to_leave,
};
use crate::memory::way::{self, Cache};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::mpsc::{self, Sender};

/// A MiB.
const MIB: u64 = 1 << 20;

/// Ranges are cut at their alignment where least is left over, an exact
/// fit first, counted, and join their neighbours again as they come back,
/// until the block is whole.
#[test]
fn ranges_are_cut_tightly_and_join_again() {
    let mut ranges = Ranges::new(1024);
    assert_eq!(ranges.take(100, 64), Some(0));
    assert_eq!(ranges.take(100, 64), Some(128));
    assert_eq!(ranges.take(28, 4), Some(100));
    assert_eq!(ranges.take(2000, 4), None);
    assert_eq!(ranges.bytes, 1024 - 228);
    ranges.give(0, 100);
    assert_eq!(ranges.take(100, 1), Some(0));
    ranges.give(0, 100);
    ranges.give(128, 100);
    assert!(!ranges.whole(1024));
    ranges.give(100, 28);
    assert!(ranges.whole(1024));
    assert_eq!(ranges.bytes, 1024);
}

/// Of a free range of 300 bytes and one of 120, 100 bytes are cut from
/// the 120, which leaves less; an exact fit is taken over both.
#[test]
fn the_tightest_range_is_taken() {
    let mut ranges = Ranges::new(1024);
    assert_eq!(ranges.take(1024, 1), Some(0));
    ranges.give(0, 300);
    ranges.give(500, 120);
    assert_eq!(ranges.take(100, 4), Some(500));
    ranges.give(500, 100);
    assert_eq!(ranges.take(120, 4), Some(500));
}

/// With the pool's budget a card block is made only while the card's use
/// with it stays at or under its line, or with no line known; without the
/// budget whatever the use.
#[test]
fn card_blocks_stay_under_the_line() {
    let mib = 1_u64 << 20;
    let block = 64 * mib;
    assert!(block_fits(true, (6_000 * mib, 6_410 * mib), block));
    assert!(block_fits(true, (6_346 * mib, 6_410 * mib), block));
    assert!(!block_fits(true, (6_347 * mib, 6_410 * mib), block));
    assert!(!block_fits(true, (9_000 * mib, 6_410 * mib), block));
    assert!(block_fits(true, (9_000 * mib, 0), block));
    assert!(block_fits(false, (9_000 * mib, 6_410 * mib), block));
}

/// The blocks given back are those holding something whose every held
/// byte an idle copy holds, emptiest first and no more than asked; a block
/// a copy still in use shares is kept.
#[test]
fn emptiest_idle_blocks_are_given_back() {
    let held = [
        ((0, 0), 40),
        ((0, 1), 10),
        ((0, 2), 30),
        ((1, 0), 5),
        ((0, 3), 0),
    ];
    let idle = std::collections::HashMap::from([
        ((0, 0), 40),
        ((0, 1), 10),
        ((0, 2), 20),
        ((1, 0), 5),
        ((0, 3), 0),
    ]);
    assert_eq!(chosen(&held, &idle, 2), [(1, 0), (0, 1)]);
    assert_eq!(chosen(&held, &idle, 9), [(1, 0), (0, 1), (0, 0)]);
}

/// The PC's pool makes blocks up to 64, a GiB, and none while the PC is
/// short of memory or upload buffers are refused.
#[test]
fn pc_blocks_stop_at_a_gib() {
    assert!(pc_grows(0, false, false));
    assert!(pc_grows(63, false, false));
    assert!(!pc_grows(64, false, false));
    assert!(!pc_grows(10, true, false));
    assert!(!pc_grows(10, false, true));
}

/// The card keeps 64 empty blocks while it uses under 85 % of its budget,
/// else 2, and 2 with no figures read, or packed one, none while its use
/// stands past the kept textures' target, 6,410 MiB of a budget of 7,123
/// as its line holds it; the PC keeps at most 8, 1 while short and none
/// while its commit is critical, packed or not.
#[test]
fn blocks_kept_follow_the_cards_use() {
    let budget = 7_123 * MIB;
    assert_eq!(
        kept_for(Some((5_600 * MIB, budget)), false, false, false),
        (SPARE_KEPT, PC_KEPT)
    );
    assert_eq!(
        kept_for(Some((6_500 * MIB, budget)), false, false, false),
        (SPARE, SPARE)
    );
    assert_eq!(kept_for(None, false, false, false), (SPARE, SPARE));
    assert_eq!(
        kept_for(Some((700 * MIB, budget)), true, false, false),
        (SPARE_KEPT, 1)
    );
    assert_eq!(
        kept_for(Some((700 * MIB, budget)), true, true, false),
        (SPARE_KEPT, 0)
    );
    assert_eq!(
        kept_for(Some((6_400 * MIB, budget)), false, false, true),
        (PACKED_KEPT, SPARE)
    );
    assert_eq!(
        kept_for(Some((6_420 * MIB, budget)), false, false, true),
        (0, SPARE)
    );
    assert_eq!(kept_for(None, false, false, true), (PACKED_KEPT, SPARE));
    assert!(!over(6_400 * MIB, budget));
    assert!(over(6_420 * MIB, budget));
    assert!(!over(9_000 * MIB, 0));
}

/// While the caches on the card give way, the card's pools keep no empty
/// block past the spares' line, packed or not, the PC's keeping theirs, and
/// the emptiest blocks leave from the blocks' line, 5,743 MiB of the 8 GB
/// laptop GPU's planned budget of 6,611, under the kept textures' target;
/// with any other texture detail the pools keep at that use as before, and
/// blocks leave from the target.
#[test]
fn blocks_give_way_past_their_lines() {
    let budget = 6_611 * MIB;
    let aims = way::aims(budget);
    let past = way::line(Cache::Spares, aims) + 1;
    let keeping = kept_for(Some((past, budget)), false, false, true);
    assert_eq!(keeping, (PACKED_KEPT, PC_KEPT));
    assert_eq!(leave_line(budget), aims.0);
    way::TESTED.set(true);
    assert_eq!(
        kept_for(Some((past - 1, budget)), false, false, true),
        keeping
    );
    assert_eq!(
        kept_for(Some((past, budget)), false, false, true),
        (0, PC_KEPT)
    );
    assert_eq!(
        kept_for(Some((past, budget)), false, false, false),
        (0, PC_KEPT)
    );
    assert_eq!(leave_line(budget), way::line(Cache::Blocks, aims));
    assert_eq!(leave_line(budget) / MIB, 5_743);
    way::TESTED.set(false);
}

/// Blocks leave the emptiest first, each while the free space in its
/// pool's blocks, less its own and what its pieces hold, is none short and
/// the free space of both pools so taken still leaves the reserve free, a
/// block that would cut into the reserve passed over and a later one that
/// would not taken; never more than asked; and a block of textures placed
/// on 4 KiB never leaves on the other pool's room.
#[test]
fn the_emptiest_blocks_leave_while_the_room_lasts() {
    let candidates = vec![
        ((0, 4), 30 * MIB, 30 * MIB),
        ((0, 1), 10 * MIB, 50 * MIB),
        ((1, 0), 20 * MIB, 40 * MIB),
        ((0, 9), 25 * MIB, 5 * MIB),
        ((0, 7), 0, 60 * MIB),
    ];
    assert_eq!(
        to_leave(candidates.clone(), [320 * MIB, 80 * MIB], 128 * MIB, 8),
        [(0, 7), (0, 1), (1, 0), (0, 9), (0, 4)]
    );
    assert_eq!(
        to_leave(candidates.clone(), [320 * MIB, 80 * MIB], 128 * MIB, 2),
        [(0, 7), (0, 1)]
    );
    assert_eq!(
        to_leave(candidates.clone(), [240 * MIB, 60 * MIB], 128 * MIB, 8),
        [(0, 7), (0, 1), (0, 9)]
    );
    assert_eq!(
        to_leave(candidates, [100 * MIB, 20 * MIB], 128 * MIB, 8),
        Vec::<(usize, usize)>::new()
    );
    let small = vec![((1, 0), 20 * MIB, 40 * MIB)];
    assert_eq!(
        to_leave(small.clone(), [400 * MIB, 50 * MIB], 128 * MIB, 8),
        Vec::<(usize, usize)>::new()
    );
    assert_eq!(
        to_leave(small, [400 * MIB, 70 * MIB], 128 * MIB, 8),
        [(1, 0)]
    );
}

/// A sweep chooses one block to leave just past the target, one more for
/// every 128 MiB further past it, and four at the most.
#[test]
fn more_blocks_leave_the_further_past_the_target() {
    assert_eq!(leave_each(MIB), 1);
    assert_eq!(leave_each(128 * MIB), 2);
    assert_eq!(leave_each(300 * MIB), 3);
    assert_eq!(leave_each(1_900 * MIB), 4);
    assert_eq!(leave_each(u64::MAX), 4);
}

/// Blocks are tried by their place, or packed the fullest first, a block
/// with too little free passed over and a tie taken by place; a block
/// let go is never tried.
#[test]
fn packed_pieces_come_from_the_fullest_block() {
    let free = [Some(30), Some(10), None, Some(50), Some(5), Some(10)];
    assert_eq!(order(&free, 8, false), [0, 1, 3, 4, 5]);
    assert_eq!(order(&free, 8, true), [1, 5, 0, 3]);
    assert_eq!(order(&free, 40, true), [3]);
    assert_eq!(order(&[None, None], 1, true), [] as [usize; 0]);
}

/// A piece given back by the card's progress may be cut again once the
/// card has finished its value, whatever the clock says; one given back by
/// the clock once its time has come, whatever the card has finished.
#[test]
fn pieces_rest_by_the_card_or_the_clock() {
    let piece = super::Piece {
        block: 0,
        start: 0,
        len: 64 << 10,
    };
    let by_card = super::Rest {
        piece,
        ready: 10_000,
        stamp: Some(7),
    };
    assert!(!by_card.due(20_000, 6));
    assert!(by_card.due(0, 7));
    let by_clock = super::Rest {
        piece,
        ready: 10_000,
        stamp: None,
    };
    assert!(!by_clock.due(9_999, u64::MAX));
    assert!(by_clock.due(10_000, 0));
}

/// A texture of 512 by 512 texels of four bytes, a mebibyte, so the card's
/// pool of larger textures takes it.
fn mebibyte_texture() -> windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 512,
        Height: 512,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    }
}

/// On the card, with pieces resting by the card's progress: a texture of
/// the card's pool let go while a submission given a value before has not
/// yet been signalled, as one published to be sent apart is, gives its
/// piece back to rest until the card has finished that value; a sweep
/// meanwhile leaves it resting, and one once a submission has taken that
/// value and the card has run it frees it, long before the 2.5 seconds the
/// clock would have kept it.
#[test]
fn pieces_rest_until_the_card_has_run_their_value() {
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COPY_DEST;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(texture) = super::texture(host, &mebibyte_texture(), D3D12_RESOURCE_STATE_COPY_DEST)
    else {
        return;
    };
    let waiting = std::time::Instant::now();
    while host.finished() < crate::host::signalled()
        && waiting.elapsed() < std::time::Duration::from_secs(5)
    {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let ahead = host.number_ahead();
    let begun = std::time::Instant::now();
    drop(texture);
    let resting = || {
        super::lock(&super::CARD)
            .resting
            .iter()
            .any(|rest| rest.stamp == Some(ahead))
    };
    let given = resting();
    let _ = super::sweep(None, false);
    let kept = resting();
    host.run_now(&[]).unwrap();
    let _ = super::sweep(None, false);
    let freed = !resting();
    let elapsed = begun.elapsed();
    assert!(given, "the piece did not rest until the value handed out");
    assert!(kept, "a sweep freed the piece before its value ran");
    assert!(freed, "the piece still rested once its value had run");
    assert!(elapsed.as_millis() < u128::from(super::REST_MS));
}

/// Past the target as many blocks leave a sweep as before, as the blocks
/// leaving allow; under it, with tidying on, one leaves while none is
/// leaving and more than 256 MiB lie free in the card's blocks, and none
/// otherwise or with tidying off.
#[test]
fn a_block_leaves_under_the_target_once_much_lies_free() {
    use super::{TIDY_ROOM, leave_each, leave_most};
    let mib = 1_u64 << 20;
    assert_eq!(
        leave_most(Some(300 * mib), 0, 0, true),
        leave_each(300 * mib)
    );
    assert_eq!(leave_most(Some(300 * mib), 0, 7, true), 1);
    assert_eq!(leave_most(None, TIDY_ROOM + mib, 0, true), 1);
    assert_eq!(leave_most(None, TIDY_ROOM, 0, true), 0);
    assert_eq!(leave_most(None, TIDY_ROOM + mib, 1, true), 0);
    assert_eq!(leave_most(None, TIDY_ROOM + mib, 0, false), 0);
}

/// Repeatable random draws for the bench (xorshift).
struct Draws {
    /// The state, never 0.
    state: u64,
}

impl Draws {
    /// Draws starting from `seed`, which must not be 0.
    const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// The next draw.
    fn next(&mut self) -> u64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        self.state
    }

    /// A draw below `bound`.
    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound.max(1)
    }
}

/// A piece size for the small pool: 4 to 128 KiB, mostly small.
fn small_piece(draws: &mut Draws) -> u64 {
    let pick = draws.below(100);
    let kib = match pick {
        0..30 => 4,
        30..55 => 8,
        55..75 => 16,
        75..87 => 32,
        87..95 => 64,
        _ => 128,
    };
    kib << 10
}

/// A piece size for a small pool of mostly the smallest pieces: half of
/// them 4 KiB, the rest up to 128 KiB.
fn tiny_piece(draws: &mut Draws) -> u64 {
    if draws.below(2) == 0 {
        4 << 10
    } else {
        small_piece(draws)
    }
}

/// A piece size for the VRAM pool: 128 KiB to 16 MiB, rounded up to 64 KiB.
/// Each power of two is drawn equally often.
fn vram_piece(draws: &mut Draws) -> u64 {
    let shift = 17 + draws.below(8);
    let base = 1_u64 << shift;
    (base + draws.below(base)).next_multiple_of(64 << 10)
}

/// Churns `blocks` blocks of 64 MiB for `steps` steps, keeping them about
/// three quarters full. Each step takes a piece sized by `piece` at
/// `align`, or gives a random held piece back. A take uses the fullest
/// block with room, as the pool does. Prints the median, 99th percentile
/// and slowest take of the last quarter of the steps. Returns the blocks
/// and the number of pieces held.
#[expect(
    clippy::print_stdout,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a bench tells its numbers, its counts far below 2^52"
)]
fn churned(
    blocks: usize,
    piece: fn(&mut Draws) -> u64,
    align: u64,
    steps: usize,
) -> (Vec<Ranges>, usize) {
    let size = 64 * MIB;
    let total = size * blocks as u64;
    let mut ranges: Vec<Ranges> = (0..blocks).map(|_| Ranges::new(size)).collect();
    let mut held: Vec<(usize, u64, u64)> = Vec::new();
    let mut draws = Draws::new(0x9E37_79B9_7F4A_7C15);
    let mut bytes = 0;
    let mut takes = Vec::new();
    for step in 0..steps {
        if bytes * 4 < total * 3 || held.is_empty() {
            let len = piece(&mut draws);
            let begun = std::time::Instant::now();
            let free: Vec<Option<u64>> = ranges.iter().map(|block| Some(block.bytes())).collect();
            let found = order(&free, len, true)
                .into_iter()
                .find_map(|at| Some((at, ranges[at].take(len, align)?)));
            if step * 4 >= steps * 3 {
                takes.push(begun.elapsed().as_nanos());
            }
            if let Some((at, start)) = found {
                held.push((at, start, len));
                bytes += len;
            }
        } else {
            let index = usize::try_from(draws.below(held.len() as u64)).unwrap();
            let (at, start, len) = held.swap_remove(index);
            ranges[at].give(start, len);
            bytes -= len;
        }
    }
    takes.sort_unstable();
    let at = |share: f64| takes[((takes.len() - 1) as f64 * share) as usize];
    println!(
        "  takes while churning: median {} ns, 99th percentile {} ns, slowest {} ns, of {}",
        at(0.5),
        at(0.99),
        takes.last().copied().unwrap_or(0),
        takes.len()
    );
    (ranges, held.len())
}

/// The mean nanoseconds per call of `work`, over `calls` calls.
fn timed(calls: u32, mut work: impl FnMut()) -> f64 {
    let begun = std::time::Instant::now();
    for _ in 0..calls {
        work();
    }
    begun.elapsed().as_secs_f64() * 1e9 / f64::from(calls)
}

/// Prints what a take costs over `ranges`, for pieces sized by `piece` at
/// `align`. It reports the free ranges per block, the time to find a
/// place in a block, the time a block takes to refuse a piece wider than
/// its widest free range, and the time of a take across all blocks,
/// fullest first.
#[expect(
    clippy::print_stdout,
    clippy::cast_precision_loss,
    reason = "a bench tells its numbers, its counts far below 2^52"
)]
fn tell(
    name: &str,
    (ranges, pieces): (Vec<Ranges>, usize),
    piece: fn(&mut Draws) -> u64,
    align: u64,
) {
    let counts: Vec<usize> = ranges.iter().map(|block| block.free.len()).collect();
    let mean = counts.iter().sum::<usize>() as f64 / counts.len() as f64;
    let most = counts.iter().copied().max().unwrap_or(0);
    let mut draws = Draws::new(0xD1B5_4A32_D192_ED03);
    let sizes: Vec<u64> = (0..64).map(|_| piece(&mut draws)).collect();
    let mut found = Vec::new();
    let mut refused = Vec::new();
    for block in &ranges {
        let mut next = 0;
        found.push(timed(4_096, || {
            let len = sizes[next % sizes.len()];
            next += 1;
            std::hint::black_box(block.place(std::hint::black_box(len), align));
        }));
        let widest = block.free.values().copied().max().unwrap_or(0);
        let wide = widest + align;
        if wide <= block.bytes() {
            refused.push(timed(1_024, || {
                std::hint::black_box(block.place(std::hint::black_box(wide), align));
            }));
        }
    }
    let free: Vec<Option<u64>> = ranges.iter().map(|block| Some(block.bytes())).collect();
    let mut next = 0;
    let take = timed(4_096, || {
        let len = sizes[next % sizes.len()];
        next += 1;
        std::hint::black_box(
            order(&free, len, true)
                .into_iter()
                .find_map(|at| ranges[at].place(len, align)),
        );
    });
    let average = |times: &[f64]| times.iter().sum::<f64>() / times.len().max(1) as f64;
    let slowest = |times: &[f64]| times.iter().copied().fold(0.0, f64::max);
    println!(
        "{name}: {} blocks, {pieces} pieces, free ranges a block {mean:.0} (most {most}); place found {:.0} ns (slowest block {:.0}), refused {:.0} ns (slowest {:.0}, {} blocks); a take over the blocks {take:.0} ns",
        ranges.len(),
        average(&found),
        slowest(&found),
        average(&refused),
        slowest(&refused),
        refused.len(),
    );
}

/// Times takes from fragmented blocks. It churns 7 small-pool blocks and
/// 20 VRAM-pool blocks, the counts a ride's pool line shows, to about three
/// quarters full. Then it times finding a place, a refusal, and a take
/// across the blocks.
#[test]
#[ignore = "bench: cargo test --release -p ravana-graphics pool_walks -- --ignored --nocapture"]
fn pool_walks() {
    tell(
        "small pool",
        churned(7, small_piece, 4 << 10, 400_000),
        small_piece,
        4 << 10,
    );
    tell(
        "small pool, mostly 4 KiB, long churn",
        churned(7, tiny_piece, 4 << 10, 2_000_000),
        tiny_piece,
        4 << 10,
    );
    tell(
        "card pool",
        churned(20, vram_piece, 64 << 10, 100_000),
        vram_piece,
        64 << 10,
    );
}

/// A block's free ranges as the pool kept them before they were kept by
/// length too: by start alone, every one looked at for a place. The
/// reference the ranges kept by length are held to.
#[derive(Debug)]
struct Scanned {
    /// Each free range's length by its start.
    free: BTreeMap<u64, u64>,
    /// The bytes free.
    bytes: u64,
}

impl Scanned {
    /// The ranges of a block of `size` bytes, all free.
    fn new(size: u64) -> Self {
        Self {
            free: BTreeMap::from([(0, size)]),
            bytes: size,
        }
    }

    /// The tightest place for `len` bytes at a multiple of `align`: the
    /// free range with the least left after it, the lowest on a tie, an
    /// exact fit ending the look; the range's start and length, and the
    /// place.
    fn place(&self, len: u64, align: u64) -> Option<(u64, u64, u64)> {
        let mut best: Option<(u64, u64, u64, u64)> = None;
        for (&start, &size) in &self.free {
            let at = start.next_multiple_of(align);
            if at + len > start + size {
                continue;
            }
            let left = start + size - at - len;
            if left == 0 {
                return Some((start, size, at));
            }
            if best.is_none_or(|(least, ..)| left < least) {
                best = Some((left, start, size, at));
            }
        }
        best.map(|(_, start, size, at)| (start, size, at))
    }

    /// Takes the tightest place for `len` bytes at a multiple of `align`:
    /// its start.
    fn take(&mut self, len: u64, align: u64) -> Option<u64> {
        let (start, size, at) = self.place(len, align)?;
        self.bytes -= len;
        self.free.remove(&start);
        if at > start {
            self.free.insert(start, at - start);
        }
        if at + len < start + size {
            self.free.insert(at + len, start + size - at - len);
        }
        Some(at)
    }

    /// Gives back the `len` bytes at `start`, joined to the free ranges
    /// they touch.
    fn give(&mut self, start: u64, len: u64) {
        self.bytes += len;
        let (mut start, mut len) = (start, len);
        if let Some((&before, &size)) = self.free.range(..start).next_back()
            && before + size == start
        {
            self.free.remove(&before);
            (start, len) = (before, len + size);
        }
        if let Some(size) = self.free.remove(&(start + len)) {
            len += size;
        }
        self.free.insert(start, len);
    }

    /// Whether the whole block of `size` bytes is free.
    fn whole(&self, size: u64) -> bool {
        self.free.get(&0) == Some(&size)
    }
}

/// The order the blocks with `free` bytes lying free, none where a block
/// was let go, were tried in before for a piece of `len` bytes: by their
/// place; with `pack`, the fullest first, those with fewer free bytes than
/// the piece passed over, a tie by place.
fn scanned_order(free: &[Option<u64>], len: u64, pack: bool) -> Vec<usize> {
    let mut order: Vec<(u64, usize)> = free
        .iter()
        .enumerate()
        .filter_map(|(at, bytes)| Some(((*bytes)?, at)))
        .filter(|&(bytes, _)| !pack || bytes >= len)
        .collect();
    if pack {
        order.sort_unstable();
    }
    order.into_iter().map(|(_, at)| at).collect()
}

/// The block and start a piece of `len` bytes at a multiple of `align`
/// took before among `blocks`, each its ranges and whether it is leaving,
/// none where a block was let go: of those leaving when `leaving`, else of
/// those staying, the first by place with a place for it, or with `pack`
/// the first so in [`scanned_order`].
fn scanned_cut(
    blocks: &mut [Option<(Scanned, bool)>],
    (len, align): (u64, u64),
    leaving: bool,
    pack: bool,
) -> Option<(usize, u64)> {
    if !pack {
        return blocks.iter_mut().enumerate().find_map(|(at, block)| {
            let (ranges, _) = block.as_mut().filter(|(_, gone)| *gone == leaving)?;
            Some((at, ranges.take(len, align)?))
        });
    }
    let free: Vec<Option<u64>> = blocks
        .iter()
        .map(|block| {
            block
                .as_ref()
                .filter(|(_, gone)| *gone == leaving)
                .map(|(ranges, _)| ranges.bytes)
        })
        .collect();
    scanned_order(&free, len, true).into_iter().find_map(|at| {
        let (ranges, _) = blocks.get_mut(at)?.as_mut()?;
        Some((at, ranges.take(len, align)?))
    })
}

/// A piece of `len` bytes at a multiple of `align` from `blocks` of `size`
/// bytes, as the pool cut it before once its rested pieces were back: from
/// a block staying, else, where one may be made, from a block leaving,
/// which stays then, else from a block made in the first place free.
fn scanned_take(
    blocks: &mut Vec<Option<(Scanned, bool)>>,
    size: u64,
    (len, align): (u64, u64),
    (pack, may_make): (bool, bool),
) -> Option<(usize, u64)> {
    if let Some(found) = scanned_cut(blocks, (len, align), false, pack) {
        return Some(found);
    }
    if !may_make {
        return None;
    }
    if let Some((at, start)) = scanned_cut(blocks, (len, align), true, true) {
        if let Some((_, leaving)) = blocks[at].as_mut() {
            *leaving = false;
        }
        return Some((at, start));
    }
    let at = made_in(blocks, (Scanned::new(size), false));
    Some((at, blocks[at].as_mut()?.0.take(len, align)?))
}

/// A piece of `len` bytes at a multiple of `align` from `blocks` of `size`
/// bytes, as [`super::Pool::take`] cuts it once its rested pieces are
/// back, the blocks kept by length when `indexed` and [`cut`] choosing as
/// `RAVANA_POOL_INDEX` has it then, else as with the switch at 0.
fn pool_take(
    blocks: &mut Vec<Option<Block<()>>>,
    size: u64,
    (len, align): (u64, u64),
    (pack, may_make, indexed): (bool, bool, bool),
) -> Option<(usize, u64)> {
    if let Some(found) = cut(blocks, (len, align), false, (pack, indexed)) {
        return Some(found);
    }
    if !may_make {
        return None;
    }
    if let Some((at, start)) = cut(blocks, (len, align), true, (true, indexed)) {
        if let Some(block) = blocks[at].as_mut() {
            block.leaving = None;
        }
        return Some((at, start));
    }
    let block = Block {
        heap: (),
        free: Ranges::kept(size, indexed),
        leaving: None,
        stayed: 0,
    };
    let at = made_in(blocks, block);
    Some((at, blocks[at].as_mut()?.free.take(len, align)?))
}

/// Puts `block` in the first place of `blocks` free, as the pool adds a
/// block made: its place.
fn made_in<T>(blocks: &mut Vec<Option<T>>, block: T) -> usize {
    if let Some(at) = blocks.iter().position(Option::is_none) {
        blocks[at] = Some(block);
        return at;
    }
    blocks.push(Some(block));
    blocks.len() - 1
}

/// Lets go of the whole blocks of `blocks` as the pool's reclaim does,
/// `whole` and `leaving` telling of each: every one leaving, and those
/// staying past the first `kept`.
fn let_go_whole<T>(
    blocks: &mut [Option<T>],
    kept: usize,
    (whole, leaving): (impl Fn(&T) -> bool, impl Fn(&T) -> bool),
) {
    let mut empty = 0;
    for block in blocks {
        let Some(found) = block.as_ref().filter(|block| whole(block)) else {
            continue;
        };
        if leaving(found) {
            *block = None;
            continue;
        }
        empty += 1;
        if empty > kept {
            *block = None;
        }
    }
}

/// Asserts that `ranges`, kept by length, hold by length the ranges they
/// hold by start, with the longest and the counts of their starts'
/// trailing zero bits, that their bytes are the ranges' sum, and that no
/// two ranges touch.
fn kept_in_step(ranges: &Ranges) {
    let lengths = ranges.lengths.as_ref().unwrap();
    let by_length: BTreeSet<(u64, u64)> = ranges
        .free
        .iter()
        .map(|(&start, &len)| (len, start))
        .collect();
    assert_eq!(lengths.ranges, by_length);
    assert_eq!(
        lengths.longest,
        ranges.free.values().copied().max().unwrap_or(0)
    );
    let mut zeros = [0_u32; 64];
    let mut seen = 0_u64;
    for &start in ranges.free.keys().filter(|&&start| start != 0) {
        zeros[start.trailing_zeros() as usize] += 1;
        seen |= 1 << start.trailing_zeros();
    }
    assert_eq!(lengths.zeros, zeros);
    assert_eq!(lengths.seen, seen);
    assert_eq!(ranges.bytes, ranges.free.values().sum::<u64>());
    for ((&start, &len), &next) in ranges.free.iter().zip(ranges.free.keys().skip(1)) {
        assert!(
            start + len < next,
            "free ranges at {start} and {next} touch"
        );
    }
}

/// One draw's blocks three ways: kept by length and cut as
/// `RAVANA_POOL_INDEX` has it, kept by start alone and cut as with the
/// switch at 0, and as the pool kept and cut them before; with the pieces
/// they hold.
#[derive(Debug)]
struct Three {
    /// The bytes of a block.
    size: u64,
    /// The blocks kept by length.
    indexed: Vec<Option<Block<()>>>,
    /// The blocks kept by start alone.
    plain: Vec<Option<Block<()>>>,
    /// The blocks as the pool kept them before, each with whether it is
    /// leaving.
    reference: Vec<Option<(Scanned, bool)>>,
    /// The pieces held, each its block, start and bytes.
    held: Vec<(usize, u64, u64)>,
    /// The bytes they hold.
    bytes: u64,
}

impl Three {
    /// No blocks of `size` bytes yet.
    const fn new(size: u64) -> Self {
        Self {
            size,
            indexed: Vec::new(),
            plain: Vec::new(),
            reference: Vec::new(),
            held: Vec::new(),
            bytes: 0,
        }
    }

    /// Takes a piece of `len` bytes at a multiple of `align` all three ways,
    /// packed or not, a block made where none has a place and `may_make`,
    /// and asserts each found the same block and start, or none.
    fn take(&mut self, (len, align): (u64, u64), (pack, may_make): (bool, bool)) {
        let size = self.size;
        let reference = scanned_take(&mut self.reference, size, (len, align), (pack, may_make));
        let indexed = pool_take(
            &mut self.indexed,
            size,
            (len, align),
            (pack, may_make, true),
        );
        let plain = pool_take(&mut self.plain, size, (len, align), (pack, may_make, false));
        assert_eq!(indexed, reference, "kept by length, {len} bytes at {align}");
        assert_eq!(plain, reference, "kept by start, {len} bytes at {align}");
        if let Some((at, start)) = reference {
            self.held.push((at, start, len));
            self.bytes += len;
        }
    }

    /// Gives back the piece held at `index` all three ways, and lets go of
    /// the whole blocks past `kept` when its block became whole.
    fn give(&mut self, index: usize, kept: usize) {
        let (at, start, len) = self.held.swap_remove(index);
        self.bytes -= len;
        let reference = &mut self.reference[at].as_mut().unwrap().0;
        reference.give(start, len);
        let whole = reference.whole(self.size);
        for blocks in [&mut self.indexed, &mut self.plain] {
            blocks[at].as_mut().unwrap().free.give(start, len);
        }
        if whole {
            self.let_go(kept);
        }
    }

    /// Lets go of the whole blocks all three ways, as the pool's reclaim
    /// does: each leaving, and those staying past the first `kept`.
    fn let_go(&mut self, kept: usize) {
        let size = self.size;
        let_go_whole(
            &mut self.reference,
            kept,
            (
                |(ranges, _): &(Scanned, bool)| ranges.whole(size),
                |&(_, leaving): &(Scanned, bool)| leaving,
            ),
        );
        for blocks in [&mut self.indexed, &mut self.plain] {
            let_go_whole(
                blocks,
                kept,
                (
                    |block: &Block<()>| block.free.whole(size),
                    |block: &Block<()>| block.leaving.is_some(),
                ),
            );
        }
    }

    /// Has the block at `at`, where there is one, leave the card when
    /// `leaving`, else stay, all three ways.
    fn mark(&mut self, at: usize, leaving: bool) {
        if let Some(Some((_, gone))) = self.reference.get_mut(at) {
            *gone = leaving;
        }
        for blocks in [&mut self.indexed, &mut self.plain] {
            if let Some(Some(block)) = blocks.get_mut(at) {
                block.leaving = leaving.then_some(0);
            }
        }
    }

    /// Asserts the three ways hold the same blocks in the same places, each
    /// with the same bytes free, whole or not and leaving or not alike;
    /// with `full`, the same free ranges too, those kept by length in step.
    fn check(&self, full: bool) {
        assert_eq!(self.indexed.len(), self.reference.len());
        assert_eq!(self.plain.len(), self.reference.len());
        for (at, reference) in self.reference.iter().enumerate() {
            let (indexed, plain) = (&self.indexed[at], &self.plain[at]);
            let Some((ranges, leaving)) = reference else {
                assert!(indexed.is_none() && plain.is_none(), "block {at} let go");
                continue;
            };
            for block in [indexed, plain] {
                let block = block.as_ref().unwrap();
                assert_eq!(block.free.bytes(), ranges.bytes, "block {at}'s bytes");
                assert_eq!(
                    block.free.whole(self.size),
                    ranges.whole(self.size),
                    "block {at} whole"
                );
                assert_eq!(block.leaving.is_some(), *leaving, "block {at} leaving");
                if full {
                    assert_eq!(block.free.free, ranges.free, "block {at}'s ranges");
                }
            }
            assert!(plain.as_ref().unwrap().free.lengths.is_none());
            if full {
                kept_in_step(&indexed.as_ref().unwrap().free);
            }
        }
    }
}

/// A piece the pool of textures placed on 4 KiB cuts: 4 to 128 KiB on
/// 4 KiB.
fn small_draw(draws: &mut Draws) -> (u64, u64) {
    (small_piece(draws), 4 << 10)
}

/// A piece the card's own pool cuts: 64 KiB to 4 MiB on 64 KiB, the
/// smaller the likelier.
fn card_draw(draws: &mut Draws) -> (u64, u64) {
    let shift = draws.below(7);
    ((1 + draws.below(1 << shift)) << 16, 64 << 10)
}

/// A piece the PC's pool cuts, which takes both: half of them one, half
/// the other.
fn mixed_draw(draws: &mut Draws) -> (u64, u64) {
    if draws.below(2) == 0 {
        small_draw(draws)
    } else {
        card_draw(draws)
    }
}

/// A piece no pool asks: any length up to 256 KiB at alignments powers of
/// two or not.
fn odd_draw(draws: &mut Draws) -> (u64, u64) {
    const ALIGNS: [u64; 10] = [1, 2, 3, 8, 48, 256, 1000, 4096, 6144, 65536];
    let pick = usize::try_from(draws.below(ALIGNS.len() as u64)).unwrap();
    (1 + draws.below(256 << 10), ALIGNS[pick])
}

/// Runs `steps` steps of the draw `seed` through [`Three`] with blocks of
/// 8 MiB and pieces drawn by `piece`, asserting at each that the three
/// ways agree. The bytes the draw holds are steered between a tenth of
/// four blocks and four blocks, so blocks fill, empty, are let go and made
/// again. Each step takes a piece, a block made for it where none has a
/// place but on one take in ten, or gives a held one back; now and then a
/// block chooses to leave or stays, and a sweep lets go of whole blocks.
/// Even seeds pack, odd ones take the first block with a place; the empty
/// blocks kept are the seed's remainder by 3.
fn differ(seed: u64, piece: fn(&mut Draws) -> (u64, u64), steps: u64) {
    let size = 8 * MIB;
    let mut draws = Draws::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let pack = seed.is_multiple_of(2);
    let kept = usize::try_from(seed % 3).unwrap();
    let mut three = Three::new(size);
    for step in 0..steps {
        let phase = step % 4_000;
        let swing = if phase < 2_000 { phase } else { 4_000 - phase };
        let target = 4 * size * (200 + 1_800 * swing / 2_000) / 2_000;
        let roll = draws.below(100);
        let taking = if three.bytes < target {
            roll < 85
        } else {
            roll < 15
        };
        if taking || three.held.is_empty() {
            let (len, align) = piece(&mut draws);
            three.take((len, align), (pack, draws.below(10) != 0));
        } else {
            let index = usize::try_from(draws.below(three.held.len() as u64)).unwrap();
            three.give(index, kept);
        }
        let roll = draws.below(1_000);
        if roll < 5 {
            let at = usize::try_from(draws.below(three.reference.len().max(1) as u64)).unwrap();
            three.mark(at, roll < 3);
        }
        if step % 64 == 63 {
            three.let_go(kept);
        }
        three.check(step.is_multiple_of(512));
    }
    three.check(true);
}

/// The pool of textures placed on 4 KiB, its blocks filling and emptying:
/// kept by length, the switch at 0 and the pool as it was take the same
/// pieces from the same blocks at the same starts, fail alike, and leave
/// the same bytes free and the same blocks whole, over 12 draws of 20,000
/// steps.
#[test]
fn small_pieces_land_where_they_did() {
    for seed in 1..=12 {
        differ(seed, small_draw, 20_000);
    }
}

/// The same for the card's own pool, its pieces on 64 KiB.
#[test]
fn card_pieces_land_where_they_did() {
    for seed in 101..=112 {
        differ(seed, card_draw, 20_000);
    }
}

/// The same for the PC's pool, its pieces on 4 KiB and 64 KiB in the same
/// blocks, so a piece on 64 KiB meets free ranges starting between its
/// multiples and the walk by length looks past its first fit.
#[test]
fn mixed_pieces_land_where_they_did() {
    for seed in 201..=212 {
        differ(seed, mixed_draw, 20_000);
    }
}

/// The same for pieces of any length at alignments no pool asks, powers
/// of two or not.
#[test]
fn odd_pieces_land_where_they_did() {
    for seed in 301..=312 {
        differ(seed, odd_draw, 20_000);
    }
}

/// The same for crumbs of small textures, 4 KiB most often, which leave
/// the most free ranges in a block.
#[test]
fn crumbs_land_where_they_did() {
    for seed in 401..=408 {
        differ(seed, crumb_draw, 20_000);
    }
}

/// One block kept by length against one kept as before, taking pieces of
/// any length up to the whole block at alignments of every kind and giving
/// them back in any order: the same starts, failures and free ranges, over
/// 16 draws of 20,000 steps.
#[test]
fn ranges_by_length_place_as_the_scan_did() {
    for seed in 1..=16_u64 {
        let size = 2 * MIB;
        let mut draws = Draws::new(seed.wrapping_mul(0xD1B5_4A32_D192_ED03) | 1);
        let mut indexed = Ranges::kept(size, true);
        let mut reference = Scanned::new(size);
        let mut held: Vec<(u64, u64)> = Vec::new();
        for step in 0..20_000_u64 {
            if held.is_empty() || draws.below(100) < 55 {
                let len = match draws.below(10) {
                    0 => 1 + draws.below(size),
                    1..=3 => 1 + draws.below(64 << 10),
                    _ => (1 + draws.below(16)) << 12,
                };
                let (_, align) = odd_draw(&mut draws);
                let found = indexed.take(len, align);
                assert_eq!(found, reference.take(len, align), "{len} bytes at {align}");
                if let Some(start) = found {
                    held.push((start, len));
                }
            } else {
                let index = usize::try_from(draws.below(held.len() as u64)).unwrap();
                let (start, len) = held.swap_remove(index);
                indexed.give(start, len);
                reference.give(start, len);
            }
            assert_eq!(indexed.bytes(), reference.bytes);
            assert_eq!(indexed.whole(size), reference.whole(size));
            if step.is_multiple_of(256) {
                assert_eq!(indexed.free, reference.free);
                kept_in_step(&indexed);
            }
        }
        assert_eq!(indexed.free, reference.free);
        kept_in_step(&indexed);
    }
}

/// Of a free range of 100 bytes on a multiple of 64 and one of 154 at 10,
/// a piece of 100 bytes on 64 is cut from the longer one at 64, an exact
/// fit after 54 bytes of padding and the lower, as the scan by start
/// takes it: the walk by length goes on past its first exact fit.
#[test]
fn a_lower_exact_fit_after_padding_wins() {
    for by_length in [false, true] {
        let mut ranges = Ranges::kept(1024, by_length);
        assert_eq!(ranges.take(1024, 1), Some(0));
        ranges.give(10, 154);
        ranges.give(512, 100);
        assert_eq!(ranges.take(100, 64), Some(64));
        assert_eq!(ranges.free, BTreeMap::from([(10, 54), (512, 100)]));
    }
}

/// A block whose longest free range is under a piece is passed over for
/// it, though it has the bytes; packed, the fullest block with a range
/// long enough gives it.
#[test]
fn a_block_without_a_long_enough_range_is_passed_over() {
    for indexed in [false, true] {
        let mut blocks: Vec<Option<Block<()>>> = (0..3)
            .map(|_| {
                Some(Block {
                    heap: (),
                    free: Ranges::kept(1 << 20, indexed),
                    leaving: None,
                    stayed: 0,
                })
            })
            .collect();
        for block in blocks.iter_mut().flatten() {
            assert_eq!(block.free.take(1 << 20, 1), Some(0));
        }
        let free = |blocks: &mut [Option<Block<()>>], at: usize, ranges: &[(u64, u64)]| {
            for &(start, len) in ranges {
                blocks[at].as_mut().unwrap().free.give(start, len);
            }
        };
        free(&mut blocks, 0, &[(0, 4 << 10), (8 << 10, 4 << 10)]);
        free(&mut blocks, 1, &[(64 << 10, 16 << 10)]);
        free(&mut blocks, 2, &[(0, 32 << 10)]);
        assert_eq!(
            cut(&mut blocks, (8 << 10, 4 << 10), false, (true, indexed)),
            Some((1, 64 << 10))
        );
        assert_eq!(
            cut(&mut blocks, (8 << 10, 4 << 10), false, (false, indexed)),
            Some((1, 72 << 10))
        );
        assert_eq!(
            cut(&mut blocks, (64 << 10, 4 << 10), false, (true, indexed)),
            None
        );
    }
}

/// Fills one block of 64 MiB, kept by length when `by_length`, with pieces
/// drawn by `piece` until one finds no place, then gives a random half of
/// them back, the same draws every time: a block of thousands of free
/// ranges.
fn crumbled(piece: fn(&mut Draws) -> (u64, u64), by_length: bool) -> Vec<Option<Block<()>>> {
    let mut ranges = Ranges::kept(64 * MIB, by_length);
    let mut draws = Draws::new(0x2545_F491_4F6C_DD1D);
    let mut held = Vec::new();
    loop {
        let (len, align) = piece(&mut draws);
        let Some(start) = ranges.take(len, align) else {
            break;
        };
        held.push((start, len));
    }
    for (start, len) in held {
        if draws.below(2) == 0 {
            ranges.give(start, len);
        }
    }
    vec![Some(Block {
        heap: (),
        free: ranges,
        leaving: None,
        stayed: 0,
    })]
}

/// A crumb of a small texture: 4 KiB most often, up to 32 KiB, on 4 KiB.
fn crumb_draw(draws: &mut Draws) -> (u64, u64) {
    let kib = match draws.below(20) {
        0..12 => 4,
        12..17 => 8,
        17..19 => 16,
        _ => 32,
    };
    (kib << 10, 4 << 10)
}

/// `count` blocks of `size` bytes, kept by length when `by_length`, churned
/// packed by [`cut`] for `steps` steps with pieces drawn by `piece` to
/// about three quarters full, the same draws every time, a piece given
/// back at random once they are.
fn churned_blocks(
    (count, size): (usize, u64),
    piece: fn(&mut Draws) -> (u64, u64),
    steps: usize,
    by_length: bool,
) -> Vec<Option<Block<()>>> {
    let mut blocks: Vec<Option<Block<()>>> = (0..count)
        .map(|_| {
            Some(Block {
                heap: (),
                free: Ranges::kept(size, by_length),
                leaving: None,
                stayed: 0,
            })
        })
        .collect();
    let total = size * count as u64;
    let mut draws = Draws::new(0x9E37_79B9_7F4A_7C15);
    let mut held: Vec<(usize, u64, u64)> = Vec::new();
    let mut bytes = 0;
    for _ in 0..steps {
        if bytes * 4 < total * 3 || held.is_empty() {
            let (len, align) = piece(&mut draws);
            if let Some((at, start)) = cut(&mut blocks, (len, align), false, (true, by_length)) {
                held.push((at, start, len));
                bytes += len;
            }
        } else {
            let index = usize::try_from(draws.below(held.len() as u64)).unwrap();
            let (at, start, len) = held.swap_remove(index);
            blocks[at].as_mut().unwrap().free.give(start, len);
            bytes -= len;
        }
    }
    blocks
}

/// The processor's time stamp counter, in its ticks.
fn ticks() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// The time stamp counter's ticks in a nanosecond, by the clock over
/// 50 ms, and the fewest ticks a reading of it takes.
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's counts are far below 2^52"
)]
fn counter() -> (f64, u64) {
    let begun = std::time::Instant::now();
    let first = ticks();
    while begun.elapsed() < std::time::Duration::from_millis(50) {}
    let rate = (ticks() - first) as f64 / begun.elapsed().as_nanos() as f64;
    let reading = (0..1_000)
        .map(|_| {
            let at = ticks();
            ticks() - at
        })
        .min()
        .unwrap_or(0);
    (rate, reading)
}

/// The median and the 99th percentile of `times`, in ticks of the counter,
/// as nanoseconds at `rate` ticks a nanosecond.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a bench's counts are far below 2^52"
)]
fn spread(mut times: Vec<u64>, rate: f64) -> (f64, f64) {
    times.sort_unstable();
    let at = |share: f64| times[((times.len() - 1) as f64 * share) as usize] as f64 / rate;
    (at(0.5), at(0.99))
}

/// The median and 99th percentile nanoseconds of a take and of a give, and
/// the share of takes that found a place.
type Timed = ((f64, f64), (f64, f64), f64);

/// Times `rounds` rounds over `blocks`, kept by length when `indexed`, each
/// taking 256 pieces drawn by `piece`, the same draws every time, packed
/// as the pool takes them, then giving them back the other way round,
/// which leaves the blocks as they were. Each take and give is timed on
/// its own by the counter, at `rate` ticks a nanosecond, a reading's own
/// `reading` ticks left out.
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's counts are far below 2^52"
)]
fn rounds_timed(
    blocks: &mut [Option<Block<()>>],
    piece: fn(&mut Draws) -> (u64, u64),
    (indexed, rounds): (bool, usize),
    (rate, reading): (f64, u64),
) -> Timed {
    const ROUND: usize = 256;
    let mut draws = Draws::new(0xB5AD_4ECE_DA1C_E2A9);
    let (mut take_times, mut give_times) = (Vec::new(), Vec::new());
    let mut taken = Vec::with_capacity(ROUND);
    for _ in 0..rounds {
        taken.clear();
        for _ in 0..ROUND {
            let (len, align) = piece(&mut draws);
            let begun = ticks();
            let found = cut(
                std::hint::black_box(&mut *blocks),
                (len, align),
                false,
                (true, indexed),
            );
            take_times.push((ticks() - begun).saturating_sub(reading));
            if let Some((at, start)) = found {
                taken.push((at, start, len));
            }
        }
        for &(at, start, len) in taken.iter().rev() {
            let block = blocks[at].as_mut().unwrap();
            let begun = ticks();
            block.free.give(start, len);
            give_times.push((ticks() - begun).saturating_sub(reading));
        }
    }
    let placed = give_times.len() as f64 / take_times.len() as f64;
    (spread(take_times, rate), spread(give_times, rate), placed)
}

/// Tells what a take and a give cost over the blocks `made` makes, kept by
/// start alone and cut as with `RAVANA_POOL_INDEX=0`, then kept by length
/// and cut as the switch has it, the pieces drawn by `piece` and timed by
/// `counter`: the median and 99th percentile nanoseconds of each, and the
/// free ranges a block holds.
#[expect(
    clippy::print_stdout,
    clippy::cast_precision_loss,
    reason = "a bench tells its numbers, its counts far below 2^52"
)]
fn compared(
    name: &str,
    made: impl Fn(bool) -> Vec<Option<Block<()>>>,
    piece: fn(&mut Draws) -> (u64, u64),
    counter: (f64, u64),
) {
    let mut plain = made(false);
    let mut indexed = made(true);
    let ranges: Vec<usize> = plain
        .iter()
        .flatten()
        .map(|block| block.free.free.len())
        .collect();
    for (plain, indexed) in plain.iter().zip(&indexed) {
        let (plain, indexed) = (plain.as_ref().unwrap(), indexed.as_ref().unwrap());
        assert_eq!(plain.free.free, indexed.free.free);
    }
    let by_start = rounds_timed(&mut plain, piece, (false, 400), counter);
    let by_length = rounds_timed(&mut indexed, piece, (true, 400), counter);
    assert!((by_start.2 - by_length.2).abs() < f64::EPSILON);
    let ((take, take_tail), (give, give_tail), placed) = by_start;
    let ((indexed_take, indexed_take_tail), (indexed_give, indexed_give_tail), _) = by_length;
    println!(
        "{name}: {} blocks, {:.0} free ranges a block (most {}), {:.0} % of takes placed\n  take: median {take:.0} ns by start, {indexed_take:.0} ns by length ({:.1}x); 99th percentile {take_tail:.0} ns, {indexed_take_tail:.0} ns ({:.1}x)\n  give: median {give:.0} ns by start, {indexed_give:.0} ns by length; 99th percentile {give_tail:.0} ns, {indexed_give_tail:.0} ns",
        ranges.len(),
        ranges.iter().sum::<usize>() as f64 / ranges.len().max(1) as f64,
        ranges.iter().copied().max().unwrap_or(0),
        placed * 100.0,
        take / indexed_take,
        take_tail / indexed_take_tail,
    );
}

/// Times takes and gives by start alone, as before, and by length, each on
/// its own: on one block of 64 MiB crumbled to thousands of free ranges,
/// crumbs taken and then small textures, which seldom fit a range exactly;
/// across the small pool's 7 blocks and the card pool's 20 churned as a
/// ride leaves them; and across 16 blocks of 16 MiB of the PC's pool, its
/// pieces on 4 KiB and 64 KiB.
#[test]
#[ignore = "bench: cargo test --release -p ravana-graphics --lib pool_index_times -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn pool_index_times() {
    let counter = counter();
    println!(
        "counter: {:.3} ticks a ns, a reading's {} ticks left out",
        counter.0, counter.1
    );
    compared(
        "one block of 64 MiB crumbled, crumbs taken",
        |by_length| crumbled(crumb_draw, by_length),
        crumb_draw,
        counter,
    );
    compared(
        "the same block, small textures taken",
        |by_length| crumbled(crumb_draw, by_length),
        small_draw,
        counter,
    );
    compared(
        "small pool, 7 blocks of 64 MiB",
        |by_length| churned_blocks((7, 64 * MIB), small_draw, 400_000, by_length),
        small_draw,
        counter,
    );
    compared(
        "card pool, 20 blocks of 64 MiB",
        |by_length| churned_blocks((20, 64 * MIB), card_draw, 100_000, by_length),
        card_draw,
        counter,
    );
    compared(
        "PC pool, 16 blocks of 16 MiB, pieces on 4 KiB and 64 KiB",
        |by_length| churned_blocks((16, 16 * MIB), mixed_draw, 200_000, by_length),
        mixed_draw,
        counter,
    );
}

/// A block's memory in [`PROBED`] that tells, as it is dropped, whether
/// the pool's lock was free then.
#[derive(Debug, Clone)]
struct Probe(Sender<bool>);

impl Drop for Probe {
    /// Sends whether [`PROBED`]'s lock is free.
    fn drop(&mut self) {
        let _ = self.0.send(PROBED.try_lock().is_ok());
    }
}

/// A pool of blocks of 64 MiB over probes.
static PROBED: Mutex<Pool<Probe>> = Mutex::new(Pool::new(64 * MIB));

/// An empty block a sweep lets go is dropped once the pool's lock is let
/// go, as `RAVANA_HEAPS_UNLOCKED` has it; without, under the lock.
#[test]
fn blocks_let_go_drop_after_the_lock() {
    for unlocked in [true, false] {
        let (tell, heard) = mpsc::channel();
        locked(&PROBED, unlocked, |pool| {
            pool.add(Probe(tell), 64 * MIB);
            pool.reclaim(0, 0, true);
        });
        let free = heard
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the block was not dropped");
        assert_eq!(free, unlocked);
    }
}

/// With no place for a piece the pool says a block may be made, and a
/// block made with its lock let go and given then holds the piece, held;
/// a pool that may make none says nothing, as does one the host refused a
/// block within the wait, and one asked for more than half a block.
#[test]
fn a_block_made_with_the_lock_let_go_holds_the_piece() {
    let probed: Mutex<Pool<u32>> = Mutex::new(Pool::new(64 * MIB));
    let found = locked(&probed, true, |pool| pool.find((MIB, 1), (10, 1), true));
    assert!(matches!(found, Found::Room));
    let taken = locked(&probed, true, |pool| pool.take_made(7, MIB, 1));
    assert!(matches!(taken, Some((piece, 7)) if piece.start == 0 && piece.len == MIB));
    let mut pool = probed.lock().unwrap();
    assert_eq!(pool.figures().2, MIB);
    assert!(matches!(
        pool.find((33 * MIB, 1), (10, 1), true),
        Found::Nothing
    ));
    let mut fresh: Pool<u32> = Pool::new(64 * MIB);
    assert!(matches!(
        fresh.find((MIB, 1), (10, 1), false),
        Found::Nothing
    ));
    fresh.refused(10);
    assert!(matches!(
        fresh.find((MIB, 1), (11, 1), true),
        Found::Nothing
    ));
}
