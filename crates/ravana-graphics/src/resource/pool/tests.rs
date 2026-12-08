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
