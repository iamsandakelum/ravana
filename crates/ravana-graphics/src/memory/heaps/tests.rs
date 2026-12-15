//! Buffers cut from kept heaps: a table's pieces split, rest and join, the
//! fullest heap first, one empty heap kept, a refused memory staying
//! refused, a named table's pieces waiting to be cleared and the keeper's
//! rule for a heap ahead, a heap made ahead kept while the room swings
//! about that rule, a measured table's empty heap let go at the lean line,
//! the card's tables keeping a spare past the textures' target, so a heap
//! is not made and let go in turn, and none while the caches on the card
//! give way past the spares' line; and on the card, placed buffers that
//! carry bytes, share a heap across submissions, come back once destroyed,
//! rest behind submissions given a value and not yet signalled, and heaps
//! made resident once for many buffers.

use std::sync::PoisonError;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, ID3D12CommandAllocator, ID3D12GraphicsCommandList,
};
use windows::core::Interface;

use super::{
    Cut, Group, HEAP, LEAN_ROOM, LET_GO_ROOM, MOST, Place, RESERVE, STEP, Table, heap_bytes_for,
    piece_len, spares_for,
};
use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};
use crate::residency::{self, Maker};

/// A table of stand-in heaps numbered from 1.
fn table(heaps: u32) -> Table<u32> {
    let mut table = Table::new(false);
    for heap in 1..=heaps {
        table.add(heap);
    }
    table
}

/// A named buffers' table of stand-in heaps numbered from 1, its pieces
/// cleared before they are cut again.
fn named_table(heaps: u32) -> Table<u32> {
    let mut table = Table::new(true);
    for heap in 1..=heaps {
        table.add(heap);
    }
    table
}

/// A piece of `len` bytes cut from `table`, stand-in heaps numbered from
/// `next` added as the keeper would until one has room.
fn cut_adding(table: &mut Table<u32>, len: u64, next: &mut u32) -> Cut {
    loop {
        if let Some((cut, _)) = table.cut(Place::WriteBack, len) {
            return cut;
        }
        table.add(*next);
        *next += 1;
    }
}

/// The free room left in the write-back named tables, heaps of `heap`
/// bytes keeping `spares` empty ones, after 64 windows of 4 MiB were cut
/// between 16 long-lived named pieces of 1 MiB, every fourth window
/// followed by one, the windows in tables of their own when `apart`, and
/// the windows given back, cleared and swept twice.
fn room_after_windows(apart: bool, heap: u64, spares: usize) -> u64 {
    let mut named = Table::<u32>::sized(true, heap);
    let mut windows = Table::<u32>::of(Group::Windows, heap);
    let mut next = 1;
    let mut given = Vec::new();
    for at in 0..64 {
        let table = if apart { &mut windows } else { &mut named };
        given.push(cut_adding(table, 4 << 20, &mut next));
        if at % 4 == 3 {
            cut_adding(&mut named, 1 << 20, &mut next);
        }
    }
    for cut in given {
        let table = if apart { &mut windows } else { &mut named };
        table.give(cut, 1);
    }
    for table in [&mut named, &mut windows] {
        for _ in 0..2 {
            let (waiting, _) = table.take_uncleared(1);
            let cuts: Vec<Cut> = waiting.iter().map(|(cut, _)| *cut).collect();
            table.cleared(&cuts);
            table.rest_keeping(1, spares, None);
        }
    }
    named.figures().free + windows.figures().free
}

/// Windows cut from tables of their own empty their heaps once they go,
/// and the sweep lets those heaps go, so the write-back named tables keep
/// at most two heaps of free room: with a small PC's heaps of 32 MiB and no
/// spare, and with heaps of 128 MiB and one; in one table with heaps of
/// 128 MiB, as before, the long-lived pieces kept three heaps holding
/// 368 MiB free.
#[test]
fn windows_leave_their_heaps() {
    let mib = 1_u64 << 20;
    let together = room_after_windows(false, HEAP, 1);
    assert_eq!(together, 368 * mib);
    let small = room_after_windows(true, 32 * mib, 0);
    assert!(small <= 2 * 32 * mib, "{}", small >> 20);
    let large = room_after_windows(true, HEAP, 1);
    assert!(large <= 2 * HEAP, "{}", large >> 20);
}

/// The heaps of the PC's memory hold 128 MiB, or 32 MiB with 16 GiB of
/// memory or less, a switch set winning down to the most a piece takes;
/// the card's hold 128 MiB whatever the tier.
#[test]
fn pc_heaps_follow_the_tier() {
    use ravana_sys::memory::Tier;
    let mib = 1_u64 << 20;
    assert_eq!(
        heap_bytes_for(Place::WriteBack, Tier::Large, None),
        128 * mib
    );
    assert_eq!(
        heap_bytes_for(Place::Upload, Tier::Limited, None),
        128 * mib
    );
    assert_eq!(
        heap_bytes_for(Place::WriteBack, Tier::Small, None),
        32 * mib
    );
    assert_eq!(heap_bytes_for(Place::ReadBack, Tier::Small, None), 32 * mib);
    assert_eq!(heap_bytes_for(Place::Card, Tier::Small, None), HEAP);
    assert_eq!(
        heap_bytes_for(Place::Upload, Tier::Large, Some(64)),
        64 * mib
    );
    assert_eq!(heap_bytes_for(Place::Upload, Tier::Large, Some(8)), MOST);
    assert_eq!(heap_bytes_for(Place::Card, Tier::Large, Some(64)), HEAP);
}

/// In a named buffers' table, a piece the card is done with waits to be
/// cleared, counted, instead of joining the free ranges; taken out to be
/// cleared with its heap, it is still counted, and only once given back
/// cleared is it free and cut again, from its heap's start.
#[test]
fn named_pieces_wait_to_be_cleared() {
    let mut table = named_table(1);
    let (cut, _) = table.cut(Place::Card, HEAP).unwrap();
    table.give(cut, 3);
    assert_eq!(table.rest(2), Vec::<u32>::new());
    assert_eq!(table.figures().uncleared, 0);
    assert_eq!(table.rest(3), Vec::<u32>::new());
    assert_eq!((table.figures().uncleared, table.figures().free), (HEAP, 0));
    assert_eq!(table.cut(Place::Card, STEP), None);
    let (waiting, gone) = table.take_uncleared(3);
    assert_eq!(gone, Vec::<u32>::new());
    assert_eq!(waiting, vec![(cut, 1)]);
    assert_eq!(table.figures().uncleared, HEAP);
    table.cleared(&[cut]);
    assert_eq!((table.figures().uncleared, table.figures().free), (0, HEAP));
    let (again, heap) = table.cut(Place::Card, STEP).unwrap();
    assert_eq!((again.start(), heap), (0, 1));
}

/// The keeper makes a table a heap ahead only while the table is in use,
/// holding a heap or wanted by a taker that found no room, takes heaps, is
/// past the wait after a refused heap, and has less than the reserve free.
#[test]
fn the_keeper_makes_heaps_for_tables_short_of_room() {
    let mut table: Table<u32> = Table::new(true);
    assert!(!table.short_of_room(0));
    table.wanted = true;
    assert!(table.short_of_room(0));
    table.add(1);
    table.wanted = false;
    assert!(!table.short_of_room(0));
    let (cut, _) = table.cut(Place::Upload, HEAP - RESERVE + STEP).unwrap();
    assert!(table.short_of_room(0));
    table.retry_at = 10;
    assert!(!table.short_of_room(9));
    assert!(table.short_of_room(10));
    table.put_back(cut);
    assert!(!table.short_of_room(10));
    let (_, _) = table.cut(Place::Upload, HEAP).unwrap();
    assert!(table.short_of_room(10));
    table.refused = true;
    assert!(!table.short_of_room(10));
}

/// A buffer's bytes take whole 64 KiB in a heap, one step at least, and a
/// buffer past 32 MiB takes none, being committed.
#[test]
fn pieces_are_whole_steps() {
    assert_eq!(piece_len(0), Some(STEP));
    assert_eq!(piece_len(1), Some(STEP));
    assert_eq!(piece_len(STEP), Some(STEP));
    assert_eq!(piece_len(STEP + 1), Some(2 * STEP));
    assert_eq!(piece_len(MOST), Some(MOST));
    assert_eq!(piece_len(MOST + 1), None);
}

/// Pieces split a heap from its start, one after the other, and the heap's
/// free bytes and the bytes held follow.
#[test]
fn pieces_split_a_heap() {
    let mut table = table(1);
    let (first, heap) = table.cut(Place::Upload, STEP).unwrap();
    let (second, _) = table.cut(Place::Upload, 2 * STEP).unwrap();
    assert_eq!((heap, first.start(), second.start()), (1, 0, STEP));
    let figures = table.figures();
    assert_eq!((figures.held, figures.free), (3 * STEP, HEAP - 3 * STEP));
}

/// A piece given back rests until the card has finished the submission
/// whose value it came back with, and only then is cut again; one put
/// back unused is free at once.
#[test]
fn pieces_rest_until_the_card_is_done() {
    let mut table = table(1);
    let (first, _) = table.cut(Place::Upload, HEAP).unwrap();
    table.give(first, 7);
    assert_eq!(table.rest(6), Vec::<u32>::new());
    assert_eq!(table.cut(Place::Upload, STEP), None);
    assert_eq!(table.figures().resting, HEAP);
    assert_eq!(table.rest(7), Vec::<u32>::new());
    let (again, _) = table.cut(Place::Upload, STEP).unwrap();
    assert_eq!(again.start(), 0);
    table.put_back(again);
    assert_eq!(table.figures().free, HEAP);
}

/// Pieces given back join both their neighbours: two holes a step apart
/// take no piece of two steps until the piece between comes back, and then
/// one of three steps lies at the heap's start.
#[test]
fn pieces_join_both_neighbours() {
    let mut table = table(1);
    let cuts: Vec<Cut> = (0..3)
        .map(|_| table.cut(Place::Card, STEP).unwrap().0)
        .collect();
    let (rest, _) = table.cut(Place::Card, HEAP - 3 * STEP).unwrap();
    assert_eq!(table.cut(Place::Card, STEP), None);
    table.give(cuts[0], 1);
    table.give(cuts[2], 1);
    table.rest(1);
    assert_eq!(table.cut(Place::Card, 2 * STEP), None);
    table.give(cuts[1], 1);
    table.rest(1);
    let (whole, _) = table.cut(Place::Card, 3 * STEP).unwrap();
    assert_eq!(whole.start(), 0);
    table.put_back(whole);
    table.put_back(rest);
    assert_eq!(table.figures().free, HEAP);
}

/// A piece goes to the fullest heap with room for it, not the first: with
/// half of the first heap free and a quarter of the second, a step goes to
/// the second, and a piece only the first has room for to the first.
#[test]
fn pieces_go_to_the_fullest_heap() {
    let mut table = table(2);
    let (_, first) = table.cut(Place::WriteBack, HEAP / 2).unwrap();
    let (_, second) = table.cut(Place::WriteBack, 3 * HEAP / 4).unwrap();
    assert_eq!((first, second), (1, 2));
    let (step, heap) = table.cut(Place::WriteBack, STEP).unwrap();
    assert_eq!((heap, step.start()), (2, 3 * HEAP / 4));
    let (larger, heap) = table.cut(Place::WriteBack, HEAP / 4 + STEP).unwrap();
    assert_eq!((heap, larger.start()), (1, HEAP / 2));
}

/// Of the heaps left empty, one is kept and the rest are taken out of the
/// table, their places used again by the next heap added.
#[test]
fn one_empty_heap_is_kept() {
    let mut table = table(3);
    let (cut, _) = table.cut(Place::ReadBack, STEP).unwrap();
    assert_eq!(table.rest(0), vec![3]);
    assert_eq!(table.figures().heaps, 2);
    table.give(cut, 0);
    assert_eq!(table.rest(0), vec![2]);
    assert_eq!(table.add(4), 1);
    assert_eq!(table.figures().heaps, 2);
}

/// A memory whose placed buffer the device refused stays refused, its
/// piece free again.
#[test]
fn a_refused_memory_stays_refused() {
    let mut table = table(1);
    let (cut, _) = table.cut(Place::Upload, STEP).unwrap();
    table.refuse(cut);
    assert!(table.refused);
    assert_eq!(table.figures().free, HEAP);
    assert_eq!(table.rest(0), Vec::<u32>::new());
    assert!(table.refused);
}

/// The first `len` bytes of `buffer`, mapped, read.
fn read(buffer: &Buffer, len: usize) -> Vec<u8> {
    let at = std::ptr::with_exposed_provenance::<u8>(buffer.cpu);
    unsafe { std::slice::from_raw_parts(at, len) }.to_vec()
}

/// Writes `bytes` at the start of `buffer`, mapped.
fn write(buffer: &Buffer, bytes: &[u8]) {
    let at = std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu);
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len()) };
}

/// Runs a list on `host`'s queue that copies `len` bytes from `from` to
/// `to`, and waits for it.
fn copy_now(host: &Host, from: &Buffer, to: &Buffer, len: u64) {
    let device = host.device();
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .unwrap();
    unsafe { list.CopyBufferRegion(&to.resource, 0, &from.resource, 0, len) };
    unsafe { list.Close() }.unwrap();
    host.run_now(&[Some(list.cast().unwrap())]).unwrap();
}

/// On the card: two buffers the processor writes, cut from a kept heap
/// of write-back memory, carry their bytes in two submissions through a
/// card buffer cut from another into a read-back buffer; heaps were made
/// resident once each, however many buffers they hold; and the written
/// buffers' pieces rest once destroyed and come back once the card has run
/// everything sent before. Nothing else in the run cuts write-back memory,
/// so no other test's pieces rest in that table meanwhile, as they do in
/// the upload table, where the releasing thread gives back earlier tests'
/// buffers whenever it gets to them.
#[test]
fn placed_buffers_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let len: u64 = 3 * STEP + 100;
    let size = usize::try_from(len).unwrap();
    let heaps_before = residency::made_by(Maker::Heap);
    let uploads: Vec<Buffer> = (0..2)
        .map(|_| factory::cut(host, Kind::WriteBack, len).unwrap())
        .collect();
    let card = factory::cut(host, Kind::Unordered, len).unwrap();
    let back = factory::make(host, Kind::ReadBack, len).unwrap();
    let made = residency::made_by(Maker::Heap) - heaps_before;
    assert!(made <= 2, "{made} heaps made resident for three buffers");
    for (round, upload) in uploads.iter().enumerate() {
        let seed = u8::try_from(round * 37 + 11).unwrap();
        let sent: Vec<u8> = (0..size)
            .map(|at| u8::try_from(at % 251).unwrap() ^ seed)
            .collect();
        write(upload, &sent);
        copy_now(host, upload, &card, len);
        copy_now(host, &card, &back, len);
        assert_eq!(read(&back, size), sent, "round {round}");
    }
    let resting = super::figures(Place::WriteBack).resting;
    drop(uploads);
    let rested = super::figures(Place::WriteBack).resting;
    assert!(rested >= resting + 2 * piece_len(len).unwrap(), "{rested}");
    host.run_now(&[]).unwrap();
    super::sweep(host, (false, false));
    let again = factory::cut(host, Kind::WriteBack, len);
    let figures = super::figures(Place::WriteBack);
    assert!(figures.resting < rested, "{figures:?}");
    assert!(again.is_some());
    drop((card, back, again));
}

/// On the card, eight threads each cutting a piece of the most bytes from
/// read-back memory at once make the two heaps the pieces fill between
/// them, one after another, not one heap each.
#[test]
fn heaps_are_made_one_at_a_time() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let before = super::counts()[0];
    let pieces: Vec<Buffer> = std::thread::scope(|scope| {
        let cutting: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| factory::cut(host, Kind::ReadBack, MOST)))
            .collect();
        cutting
            .into_iter()
            .filter_map(|cut| cut.join().ok().flatten())
            .collect()
    });
    let made = super::counts()[0] - before;
    assert_eq!(pieces.len(), 8);
    assert!(made <= 2, "{made} heaps made for eight pieces of two heaps");
    drop(pieces);
    super::sweep(host, (false, false));
}

/// On the card: a placed buffer destroyed while a submission given a value
/// before has not yet been signalled, as one published to be sent apart
/// is, gives its piece back to rest until the card has finished that
/// value, counted: a sweep meanwhile leaves it resting, and one once a
/// submission has taken that value and the card has run it joins it again.
/// The buffer is never sent to the card.
#[test]
fn pieces_rest_behind_published_submissions() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let buffer = factory::cut(host, Kind::WriteBack, 2 * STEP).unwrap();
    let waiting = std::time::Instant::now();
    while host.finished() < crate::host::signalled()
        && waiting.elapsed() < std::time::Duration::from_secs(5)
    {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let (behind, ahead) = (super::counts()[3], host.number_ahead());
    drop(buffer);
    let resting = |stamp: u64| {
        super::lock(Place::WriteBack)
            .resting
            .iter()
            .any(|&(rests, _)| rests == stamp)
    };
    let given = resting(ahead);
    let counted = super::counts()[3] - behind;
    super::sweep(host, (false, false));
    let kept = resting(ahead);
    host.run_now(&[]).unwrap();
    super::sweep(host, (false, false));
    assert!(given, "the piece did not rest until the value handed out");
    assert!(counted >= 1);
    assert!(kept, "a sweep let the piece go before its value ran");
    assert!(!resting(ahead));
}

/// A table keeps its empty heap only while the free room of its other
/// heaps is under the reserve, when one is given: with half a heap free
/// beside it the empty heap goes, with a step less it stays, and without a
/// reserve it stays.
#[test]
fn an_empty_heap_stays_only_while_the_room_is_short() {
    let mut roomy = table(2);
    for _ in 0..2 {
        roomy.cut(Place::Upload, MOST).unwrap();
    }
    assert_eq!(roomy.rest_keeping(0, 1, Some(RESERVE)).len(), 1);
    let mut short = table(2);
    for _ in 0..2 {
        short.cut(Place::Upload, MOST).unwrap();
    }
    short.cut(Place::Upload, STEP).unwrap();
    assert_eq!(short.rest_keeping(0, 1, Some(RESERVE)), Vec::<u32>::new());
    assert_eq!(short.rest_keeping(0, 1, None), Vec::<u32>::new());
}

/// On the card: of a table of upload heaps, one holding a piece and half a
/// heap free and the other empty, the rest that keeps a spare only while
/// the room is short lets the empty heap go and keeps the other.
#[test]
fn an_empty_upload_heap_goes_while_the_room_holds() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let (Some(first), Some(second)) = (
        super::make(host, Place::Upload, Group::Lists),
        super::make(host, Place::Upload, Group::Lists),
    ) else {
        return;
    };
    let mut kept: Table<windows::Win32::Graphics::Direct3D12::ID3D12Heap> = Table::new(false);
    kept.add(first);
    kept.add(second);
    for _ in 0..2 {
        kept.cut(Place::Upload, MOST).unwrap();
    }
    let gone = kept.rest_keeping(0, 1, Some(RESERVE));
    assert_eq!(gone.len(), 1);
    assert_eq!(kept.figures().heaps, 1);
}

/// The keeper's line and the sweep's stand apart: a table whose room
/// swings between 54 and 69 MiB, as an upload table's did, makes one heap
/// ahead and keeps it, with the sweep's line a heap or a heap and a half,
/// where with the sweep letting the empty heap go at the keeper's line, as
/// before, it made and let go one at each swing; and a table keeps an
/// empty heap five seconds after one came to it.
#[test]
fn a_heap_made_ahead_stays_while_the_room_swings() {
    let swings = |line: u64| {
        let mut table = table(1);
        table.cut(Place::Upload, MOST).unwrap();
        table.cut(Place::Upload, 27 << 20).unwrap();
        let (mut made, mut gone, mut next) = (0, 0, 2);
        for _ in 0..10 {
            let (swing, _) = table.cut(Place::Upload, 15 << 20).unwrap();
            if table.short_of_room(0) {
                table.add(next);
                next += 1;
                made += 1;
            }
            table.give(swing, 0);
            gone += table.rest_keeping(0, 1, Some(line)).len();
        }
        (made, gone)
    };
    assert_eq!(swings(LET_GO_ROOM), (1, 0));
    assert_eq!(swings(LEAN_ROOM), (1, 0));
    assert_eq!(swings(RESERVE), (10, 10));
    let mut settling = table(1);
    settling.added_at = 1_000;
    assert!(!settling.settled(5_999));
    assert!(settling.settled(6_000));
    assert_eq!(settling.churn, [1, 0]);
}

/// The upload table of a 31-minute run, six heaps, five holding 486 MiB of
/// pieces with 154 MiB free among them and one empty: a heap and a half
/// keeps the empty heap, a heap lets it go, and the room left stands over
/// the keeper's line, so no heap is made again for it.
#[test]
fn the_lean_line_lets_the_measured_spare_go() {
    let measured = || {
        let mut table = table(6);
        for heap in 0..3 {
            for _ in 0..4 {
                table.cut_in(Place::Upload, heap, MOST).unwrap();
            }
        }
        for _ in 0..2 {
            table.cut_in(Place::Upload, 3, MOST).unwrap();
        }
        table.cut_in(Place::Upload, 4, MOST).unwrap();
        table.cut_in(Place::Upload, 4, 6 << 20).unwrap();
        table
    };
    let mut kept = measured();
    assert_eq!(kept.figures().held, 486 << 20);
    assert_eq!(kept.figures().free, (154 << 20) + HEAP);
    assert_eq!(
        kept.rest_keeping(0, 1, Some(LET_GO_ROOM)),
        Vec::<u32>::new()
    );
    let mut lean = measured();
    assert_eq!(lean.rest_keeping(0, 1, Some(LEAN_ROOM)), vec![6]);
    assert_eq!(lean.figures().heaps, 5);
    assert!(!lean.short_of_room(0));
}

/// Past the kept textures' target a table of the card's keeps one empty
/// heap with the card's spare and none without it, and one under the
/// target; a table of the PC's keeps none while the PC is short and its
/// tier's otherwise, one or none with 16 GiB of memory or less, whatever
/// the card's spare.
#[test]
fn the_card_keeps_a_spare_past_its_target() {
    assert_eq!(spares_for(Place::Card, (true, false, false), true, 1), 1);
    assert_eq!(spares_for(Place::Card, (true, false, false), false, 1), 0);
    assert_eq!(spares_for(Place::Card, (false, true, false), false, 1), 1);
    assert_eq!(spares_for(Place::Upload, (true, true, false), true, 1), 0);
    assert_eq!(
        spares_for(Place::WriteBack, (true, false, false), true, 1),
        1
    );
    assert_eq!(
        spares_for(Place::ReadBack, (false, false, false), false, 1),
        1
    );
    assert_eq!(
        spares_for(Place::WriteBack, (false, false, false), true, 0),
        0
    );
    assert_eq!(spares_for(Place::Card, (false, false, false), true, 0), 1);
}

/// While the caches give way past the spares' line, a table of the card's
/// keeps no empty heap whatever the card's spare and the target, and lets
/// go of the one it kept; the PC's tables keep theirs.
#[test]
fn the_card_keeps_no_spare_while_its_spares_give_way() {
    for (over, card_spare) in [(false, false), (false, true), (true, true)] {
        assert_eq!(
            spares_for(Place::Card, (over, false, true), card_spare, 1),
            0
        );
    }
    assert_eq!(spares_for(Place::Upload, (false, false, true), true, 1), 1);
    assert_eq!(
        spares_for(Place::WriteBack, (true, false, true), true, 1),
        1
    );
    let gone = |giving: bool| {
        let mut card = table(2);
        let spares = spares_for(Place::Card, (false, false, giving), true, 1);
        let gone = card.rest_keeping(0, spares, None).len();
        (gone, card.figures().heaps)
    };
    assert_eq!((gone(false), gone(true)), ((1, 1), (2, 0)));
}

/// The card's named table of a 31-minute run, its pieces standing at
/// 976 MiB in eight heaps with 48 MiB free: the keeper made a heap while
/// the card stood under the kept textures' target, the heap took the card
/// past it, and the sweep let the heap go, ten times in ten turns; with the
/// card's spare kept past the target, the heap is made once and stays.
#[test]
fn the_card_spare_ends_the_remaking() {
    let turns = |card_spare: bool| {
        let mut table = named_table(8);
        for heap in 0..7 {
            for _ in 0..4 {
                table.cut_in(Place::Card, heap, MOST).unwrap();
            }
        }
        for _ in 0..2 {
            table.cut_in(Place::Card, 7, MOST).unwrap();
        }
        table.cut_in(Place::Card, 7, 16 << 20).unwrap();
        assert_eq!(table.figures().free, 48 << 20);
        let (mut made, mut gone, mut next) = (0, 0, 9);
        for _ in 0..10 {
            if table.figures().heaps <= 8 && table.short_of_room(0) {
                table.add(next);
                next += 1;
                made += 1;
            }
            let over = table.figures().heaps > 8;
            let spares = spares_for(Place::Card, (over, false, false), card_spare, 1);
            gone += table.rest_keeping(0, spares, None).len();
        }
        (made, gone)
    };
    assert_eq!(turns(false), (10, 10));
    assert_eq!(turns(true), (1, 0));
}
