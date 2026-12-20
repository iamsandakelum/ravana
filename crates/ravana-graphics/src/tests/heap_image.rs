//! The view heaps' images on the card: the device's writes, descriptor
//! copies, the game's table fills and the records rounds find reach them;
//! a submission's lists wait for every mark made before them, a round's
//! after it too; and the check finds a slot that differs. Each runs in a
//! process of its own, as the fed heap is made once a process and an
//! image's marks go up with every send of it.

use std::ffi::c_void;
use std::sync::{Arc, MutexGuard, PoisonError};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::rounds::{heap, release};
use crate::descriptor::copy::simple;
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::heap_image::{self, Place, SLOT};
use crate::descriptor::record::VIEW_TAG;
use crate::descriptor::write;
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::copy::Copy;
use crate::memory::copy_queue::{self, Lane};
use crate::memory::factory::{Kind, make};
use crate::memory::feed;
use crate::memory::sender::decide_lane_tested;
use crate::object::{Object, S_OK};

/// The flag of a shader-visible heap.
const VISIBLE: u32 = 1;

/// The slots of the test heaps.
const SLOTS: u32 = 1_024;

/// The bytes of the fed heap's reservation.
const FED_BYTES: usize = 1 << 20;

/// Where the view heap lies in the fed heap.
const HEAP_AT: usize = 0x4_0000;

/// The card, the images turned on for this process, and the host; none
/// without a card.
fn begin() -> Option<(MutexGuard<'static, ()>, &'static Host)> {
    let turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let host = crate::host::host()?;
    heap_image::TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    Some((turn, host))
}

/// A fed heap of [`FED_BYTES`] over a reservation of the graphics heap's
/// flags, its card buffer made, zeros in it: its memory and its copy.
fn fed_heap(host: &Host) -> Option<(usize, Arc<Copy>)> {
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1D_8000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, FED_BYTES, 0x3000, 0x04, placement).ok()?;
    ravana_watch::notices::reserved(memory, FED_BYTES, (feed::HEAP_FLAGS, 0x04));
    feed::TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    feed::hooked();
    let base = u64::try_from(memory).ok()?;
    let copy = crate::memory::table::find(host, base + 0x1000, 0x100)?;
    Some((memory, copy))
}

/// A shader-visible view heap of [`SLOTS`] slots placed at `at`, or in
/// memory of its own for 0: the heap object and its state.
fn view_heap(at: usize) -> (*mut c_void, &'static DescriptorHeap) {
    let placement = if at == 0 {
        (0, 0)
    } else {
        (at as u64, u64::from(SLOTS) * SLOT)
    };
    let (made, object) = heap(0, SLOTS, VISIBLE, placement);
    assert_eq!(made, S_OK);
    (object, unsafe { Object::<DescriptorHeap>::state(object) })
}

/// The handle of slot `slot` of `heap`.
fn handle(heap: &DescriptorHeap, slot: u32) -> usize {
    heap.handle(slot).unwrap()
}

/// Writes a constant view of `size` bytes at `address` at slot `slot` of
/// `heap` through the device.
fn constant(heap: &DescriptorHeap, slot: u32, address: u64, size: u32) {
    let description = [
        u32::try_from(address & 0xFFFF_FFFF).unwrap(),
        u32::try_from(address >> 32).unwrap(),
        size,
        0,
    ];
    let at = handle(heap, slot);
    unsafe { write::constant(std::ptr::null_mut(), &raw const description, at) };
}

/// Copies `count` slots of `heap` from `from` to `to` through the device.
fn copy_slots(heap: &DescriptorHeap, count: u32, to: u32, from: u32) {
    let (to, from) = (handle(heap, to), handle(heap, from));
    unsafe { simple(std::ptr::null_mut(), count, to, from, 0) };
}

/// The bytes of `heap`'s slots in memory.
fn in_memory(heap: &DescriptorHeap) -> Vec<u8> {
    let length = usize::try_from(u64::from(SLOTS) * SLOT).unwrap();
    unsafe {
        std::slice::from_raw_parts(
            std::ptr::with_exposed_provenance::<u8>(heap.start()),
            length,
        )
    }
    .to_vec()
}

/// The card buffer holding `heap`'s image and where its slot 0 lies in it.
fn card_of(heap: &DescriptorHeap) -> (ID3D12Resource, u64) {
    let (resource, at) = heap_image::card_of(heap.image().unwrap()).unwrap();
    (resource.clone(), at)
}

/// The bytes of `heap`'s image on the card, read back by a list on the
/// host's queue behind every send so far, the fed heap's pass `need`
/// waited for where one is given, an owed pass made by the wait.
fn on_card(host: &Host, heap: &DescriptorHeap, need: Option<u64>) -> Vec<u8> {
    let bytes = u64::from(SLOTS) * SLOT;
    let (resource, at) = card_of(heap);
    let back = make(host, Kind::ReadBack, bytes).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, back.at, &resource, at, bytes);
    }
    assert!(list.close().is_ok());
    host.queue_lists_needing(
        (crate::host::HostQueue::Main, None),
        &[list.command_list()],
        need,
    );
    assert!(host.signal_next().is_ok());
    assert!(host.run_now(&[]).is_ok());
    list.recycle();
    let length = usize::try_from(bytes).unwrap();
    unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), length) }
        .to_vec()
}

/// Asserts that `heap`'s image holds its slots' bytes, telling the first
/// slot that differs and `what` was sent.
fn holds(host: &Host, heap: &DescriptorHeap, need: Option<u64>, what: &str) {
    let card = on_card(host, heap, need);
    let memory = in_memory(heap);
    let step = usize::try_from(SLOT).unwrap();
    let first = card
        .chunks_exact(step)
        .zip(memory.chunks_exact(step))
        .position(|(card, memory)| card != memory);
    assert_eq!(
        first,
        None,
        "{what}: slot {first:?} differs: card {:?} memory {:?}",
        first.map(|slot| &card[slot * step..slot * step + step]),
        first.map(|slot| &memory[slot * step..slot * step + step])
    );
}

/// Copies the bytes of slot `from` of `heap` into slot `to` as the game's
/// own code does, with no call.
fn copied_as_bytes(heap: &DescriptorHeap, from: u32, to: u32) {
    let bytes = unsafe { heap_image::slot_bytes(handle(heap, from)) };
    assert!(ravana_sys::safe::write(handle(heap, to), &bytes));
}

/// A layout of a table of `count` slots, as the game's fills read it.
fn layout(count: u16) -> [u8; 16] {
    let mut layout = [0_u8; 16];
    layout[8..10].copy_from_slice(&count.to_le_bytes());
    layout
}

/// The child test of the fed heap's image, in a process of its own.
const FED_CHILD: &str = "tests::heap_image::fed_child";

/// In a process of its own: a heap placed in the fed heap has it for its
/// image, [`fed_child`].
#[test]
fn a_heap_placed_in_the_fed_heap_is_imaged_there() {
    crate::tests::in_own_process(FED_CHILD);
}

/// The body of [`a_heap_placed_in_the_fed_heap_is_imaged_there`]: a view
/// heap placed in the fed heap's reservation has the fed heap's buffer for
/// its image, at its own address. The device's writes, a write of the same
/// view again, which announces nothing, and descriptor copies reach it with
/// the next send; records the game copies as bytes and a table it fills do
/// once a round has run and the copies were sent after it.
#[test]
fn fed_child() {
    if !crate::tests::own_process(FED_CHILD) {
        return;
    }
    let Some((_turn, host)) = begin() else {
        return;
    };
    let Some((memory, copy)) = fed_heap(host) else {
        return;
    };
    let (object, title) = view_heap(memory + HEAP_AT);
    let image = title.image().unwrap();
    assert_eq!(image.place(), Place::Fed);
    let start = u64::try_from(memory + HEAP_AT).unwrap();
    let (gpu, bytes) = heap_image::placement(title).unwrap();
    assert_eq!(
        (gpu, bytes),
        (copy.gpu_at(start).unwrap(), u64::from(SLOTS) * SLOT)
    );
    for slot in [0, 1, 7, 500, SLOTS - 1] {
        constant(title, slot, 0x1_0000 + u64::from(slot) * 256, 256);
    }
    feed::send(host);
    holds(host, title, None, "device writes");
    constant(title, 7, 0x1_0000 + 7 * 256, 256);
    assert!(
        !feed::queued(),
        "a write of the same view announced its slot"
    );
    copy_slots(title, 3, 20, 0);
    copy_slots(title, 1, 900, 500);
    feed::send(host);
    holds(host, title, None, "copies");
    assert!(title.card_side().is_some());
    copied_as_bytes(title, 7, 300);
    copied_as_bytes(title, 1, SLOTS - 2);
    let table = layout(4);
    for slot in 600..604 {
        copied_as_bytes(title, 0, slot);
    }
    crate::descriptor::fills::filled(
        handle(title, 600) as u64,
        table.as_ptr().expose_provenance() as u64,
    );
    let noted = heap_image::rounds();
    crate::descriptor::round::round(host);
    assert!(heap_image::rounds() > noted);
    heap_image::after_round(host, noted, None, true);
    holds(host, title, None, "records rounds found and a fill");
    assert_eq!(release(object), 0);
}

/// The child test of images of their own, in a process of its own.
const OWN_CHILD: &str = "tests::heap_image::own_child";

/// In a process of its own, with the fed heap's copies in the copy
/// queue's shared lane: a heap in memory of its own has an image of its
/// own, [`own_child`].
#[test]
fn a_heap_of_its_own_has_an_image_of_its_own() {
    crate::tests::in_own_process_with(OWN_CHILD, &[("RAVANA_FEED_PROMISED", "0")]);
}

/// [`a_heap_of_its_own_has_an_image_of_its_own`] with the fed heap's
/// passes promised to submissions.
#[test]
fn a_heap_of_its_own_has_an_image_of_its_own_in_promised_passes() {
    crate::tests::in_own_process_with(OWN_CHILD, &[("RAVANA_FEED_PROMISED", "1")]);
}

/// The body of [`a_heap_of_its_own_has_an_image_of_its_own`]: a view heap
/// in memory of its own has a card buffer of its own for its image, made
/// with it. The device's writes, descriptor copies and the game's fill of
/// a table in it reach the image with the next send, made before any fed
/// heap is, and so do they after the fed heap is made, in its sends; a
/// sampler heap has no image.
#[test]
fn own_child() {
    if !crate::tests::own_process(OWN_CHILD) {
        return;
    }
    let Some((_turn, host)) = begin() else {
        return;
    };
    let promised = decide_lane_tested();
    let (object, title) = view_heap(0);
    let image = title.image().unwrap();
    assert_eq!(image.place(), Place::Own);
    assert!(heap_image::placement(title).is_some());
    let (samplers_made, samplers) = heap(1, 16, VISIBLE, (0, 0));
    assert_eq!(samplers_made, S_OK);
    assert!(
        unsafe { Object::<DescriptorHeap>::state(samplers) }
            .image()
            .is_none()
    );
    for slot in [0, 3, 64, 65, SLOTS - 1] {
        constant(title, slot, 0x2_0000 + u64::from(slot) * 512, 512);
    }
    copy_slots(title, 2, 100, 64);
    let table = layout(8);
    for slot in 700..708 {
        copied_as_bytes(title, 3, slot);
    }
    crate::descriptor::fills::filled(
        handle(title, 700) as u64,
        table.as_ptr().expose_provenance() as u64,
    );
    let need = promised.then(|| feed::promised_for(host));
    if !promised {
        feed::send(host);
    }
    holds(host, title, need, "before the fed heap");
    let Some(_fed) = fed_heap(host) else {
        return;
    };
    constant(title, 3, 0x9_0000, 256);
    copied_as_bytes(title, 64, 900);
    crate::descriptor::fills::filled(
        handle(title, 900) as u64,
        layout(1).as_ptr().expose_provenance() as u64,
    );
    let need = promised.then(|| feed::promised_for(host));
    if !promised {
        feed::send(host);
    }
    holds(host, title, need, "with the fed heap");
    assert_eq!((release(object), release(samplers)), (0, 0));
}

/// The child test of the order of marks and submissions, in a process of
/// its own.
const ORDER_CHILD: &str = "tests::heap_image::order_child";

/// In a process of its own, with the fed heap's passes promised to
/// submissions: a submission sees every mark made before it,
/// [`order_child`].
#[test]
fn a_submission_sees_every_mark_before_it() {
    crate::tests::in_own_process_with(ORDER_CHILD, &[("RAVANA_FEED_PROMISED", "1")]);
}

/// [`a_submission_sees_every_mark_before_it`] with the fed heap's copies
/// in the copy queue's shared lane.
#[test]
fn a_submission_sees_every_mark_before_it_in_the_shared_lane() {
    crate::tests::in_own_process_with(ORDER_CHILD, &[("RAVANA_FEED_PROMISED", "0")]);
}

/// The body of [`a_submission_sees_every_mark_before_it`]: rounds of marks
/// in a heap in the fed heap and one of its own, each followed by a
/// submission's taking of its copies' pass as a submission prepared apart
/// takes it, promised or sent as the lanes go, and lists read back behind
/// it: every mark made before shows. Then a round run after the pass was
/// taken marks records the game copied: the lists wait for the pass
/// promised for the round's marks too, where passes are promised, or the
/// copies are sent after the round, and the records show.
#[test]
fn order_child() {
    if !crate::tests::own_process(ORDER_CHILD) {
        return;
    }
    let Some((_turn, host)) = begin() else {
        return;
    };
    let promised = decide_lane_tested();
    let Some((memory, _copy)) = fed_heap(host) else {
        return;
    };
    let (fed_object, fed) = view_heap(memory + HEAP_AT);
    let (own_object, own) = view_heap(0);
    assert!(fed.card_side().is_some());
    for round in 0..6_u32 {
        for slot in (round..SLOTS).step_by(37) {
            constant(
                fed,
                slot,
                0x10_0000 + u64::from(round) * 0x1000 + u64::from(slot),
                256,
            );
            constant(
                own,
                slot,
                0x20_0000 + u64::from(round) * 0x1000 + u64::from(slot),
                256,
            );
        }
        copy_slots(own, 4, 400 + round, round);
        let noted = heap_image::rounds();
        let need = if promised {
            Some(feed::promised_for(host))
        } else {
            feed::send(host);
            None
        };
        holds(host, fed, need, "the fed heap's marks before the pass");
        holds(
            host,
            own,
            need,
            "an image of its own's marks before the pass",
        );
        copied_as_bytes(fed, round, 800 + round);
        crate::descriptor::round::round(host);
        let after = heap_image::after_round(host, noted, need, !promised);
        if let Some(need) = need {
            assert!(after.is_some_and(|after| after >= need), "round {round}");
        }
        holds(host, fed, after, "a round's marks after the pass");
    }
    assert_eq!(copy_queue::owed_fed(), 0);
    assert!(copy_queue::finished_on(Lane::Fed) <= copy_queue::sent_on(Lane::Fed));
    assert_eq!((release(fed_object), release(own_object)), (0, 0));
}

/// The child test of the check, in a process of its own.
const CHECK_CHILD: &str = "tests::heap_image::check_child";

/// In a process of its own: the check finds a slot written with no mark,
/// [`check_child`].
#[test]
fn the_check_finds_a_planted_slot() {
    crate::tests::in_own_process(CHECK_CHILD);
}

/// The body of [`the_check_finds_a_planted_slot`]: with views written in a
/// heap in the fed heap and one of its own and sent, the check finds every
/// slot as in memory. A record copied into a slot of each with no mark and
/// no round is found differing, the first named, a record in memory; once
/// a round has run and the image of its own is written through the device
/// again, nothing differs.
#[test]
fn check_child() {
    if !crate::tests::own_process(CHECK_CHILD) {
        return;
    }
    let Some((_turn, host)) = begin() else {
        return;
    };
    let Some((memory, _copy)) = fed_heap(host) else {
        return;
    };
    let (fed_object, fed) = view_heap(memory + HEAP_AT);
    let (own_object, own) = view_heap(0);
    assert!(fed.card_side().is_some());
    for slot in (0..SLOTS).step_by(5) {
        constant(fed, slot, 0x30_0000 + u64::from(slot) * 256, 256);
        constant(own, slot, 0x40_0000 + u64::from(slot) * 256, 256);
    }
    crate::descriptor::round::round(host);
    let clean = heap_image::check(host, false).unwrap();
    assert_eq!(clean.compared, u64::from(SLOTS) * 2);
    assert_eq!((clean.differ, clean.first), (0, None));
    copied_as_bytes(own, 5, 3);
    let planted = heap_image::check(host, false).unwrap();
    assert_eq!((planted.differ, planted.records), (1, 1));
    let (start, slot, words, card) = planted.first.unwrap();
    assert_eq!((start, slot), (own.start(), 3));
    assert_eq!(words[0], VIEW_TAG);
    assert_ne!(words, card);
    copied_as_bytes(fed, 10, 12);
    let both = heap_image::check(host, false).unwrap();
    assert_eq!(both.differ, 2);
    crate::descriptor::round::round(host);
    constant(own, 3, 0x50_0000, 256);
    let mended = heap_image::check(host, false).unwrap();
    assert_eq!((mended.differ, mended.moved), (0, 0));
    assert_eq!((release(fed_object), release(own_object)), (0, 0));
}

/// The child of the bench, in a process of its own.
const BENCH_CHILD: &str = "tests::heap_image::bench_child";

/// A bench, with `--ignored --nocapture` in release, in a process of its
/// own: [`bench_child`].
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its times")]
fn image_marks_bench() {
    print!("{}", crate::tests::in_own_process_told(BENCH_CHILD, &[]));
}

/// The views the bench writes a round.
const BENCH_WRITES: u32 = 200_000;

/// The rounds of each way.
const BENCH_ROUNDS: u32 = 15;

/// The body of [`image_marks_bench`]: one thread writes constant views
/// through the device into the slots of a heap in the fed heap and one of
/// its own, each write of a size other than the slot's last so every write
/// changes its slot, then the same views again, which change nothing, with
/// the images on and off in turn, [`BENCH_ROUNDS`] rounds of each, a send
/// after every round; it tells the nanoseconds a write took at the median
/// round of each way and what the image added, and the microseconds the
/// send after an imaged round took.
#[test]
#[expect(clippy::print_stdout, reason = "a bench tells its times")]
fn bench_child() {
    if !crate::tests::own_process(BENCH_CHILD) {
        return;
    }
    let Some((_turn, host)) = begin() else {
        return;
    };
    let Some((memory, _copy)) = fed_heap(host) else {
        return;
    };
    let (fed_object, fed) = view_heap(memory + HEAP_AT);
    let (own_object, own) = view_heap(0);
    let cases: [(&str, &DescriptorHeap); 2] = [("fed heap", fed), ("own image", own)];
    for (name, title) in cases {
        for changing in [true, false] {
            let mut taken = [Vec::new(), Vec::new()];
            let mut sends = Vec::new();
            for round in 0..2 * BENCH_ROUNDS {
                let imaged = round % 2 == 0;
                heap_image::TESTED.store(imaged, std::sync::atomic::Ordering::Relaxed);
                let began = std::time::Instant::now();
                for number in 0..BENCH_WRITES {
                    let slot = number % SLOTS;
                    let size = if changing {
                        256 + 16 * (number / SLOTS % 2)
                    } else {
                        256
                    };
                    constant(title, slot, 0x60_0000 + u64::from(slot) * 512, size);
                }
                let nanos = began.elapsed().as_secs_f64() * 1e9 / f64::from(BENCH_WRITES);
                taken[usize::from(imaged)].push(nanos);
                heap_image::TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
                let sending = std::time::Instant::now();
                feed::send(host);
                if imaged {
                    sends.push(sending.elapsed().as_secs_f64() * 1e6);
                }
            }
            let [off, on] = taken.map(|mut times| {
                times.sort_unstable_by(f64::total_cmp);
                times[times.len() / 2]
            });
            sends.sort_unstable_by(f64::total_cmp);
            let way = if changing { "changing" } else { "the same" };
            println!(
                "{name}, writes {way}: {off:.1} ns a write without the image, {on:.1} ns with it, {:+.1} ns; a send after {SLOTS} slots marked {:.0} us",
                on - off,
                sends[sends.len() / 2]
            );
        }
    }
    assert_eq!((release(fed_object), release(own_object)), (0, 0));
}
