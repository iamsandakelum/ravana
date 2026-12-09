//! The pool's free ranges and kept blocks, with values of its own.

use super::{
    PACKED_KEPT, PC_KEPT, Ranges, SPARE, SPARE_KEPT, block_fits, chosen, kept_for, leave_each,
    order, over, pc_grows, to_leave,
};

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
fn card_piece(draws: &mut Draws) -> u64 {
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
        churned(20, card_piece, 64 << 10, 100_000),
        card_piece,
        64 << 10,
    );
}
