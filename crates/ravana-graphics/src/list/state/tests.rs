//! Target records copied at the title's call stand for their slots; the
//! quad sample mask holds until a pipeline is set; the newer layout's slot
//! 142 takes it.

use super::{DrawState, kept_records, set_quad_mask};
use crate::descriptor::record::{DEPTH_TAG, TARGET_TAG};
use crate::descriptor::write::{TargetRecord, target_record};

/// A slot written again after the call still reads, through the handle of
/// its copy, as it did at the call; handle 0 stays 0 and a copy is kept for
/// the depth's place too.
#[test]
fn kept_records_stand_for_their_slots() {
    let given = TargetRecord {
        tag: TARGET_TAG,
        described: 1,
        resource: 0x5151_0000,
        words: [10, 4, 0, 0, 0, 0],
    };
    let depth = TargetRecord {
        tag: DEPTH_TAG,
        ..given
    };
    let mut slots = [given, depth];
    let (colour_at, depth_at) = (
        std::ptr::from_ref(&slots[0]).expose_provenance(),
        std::ptr::from_ref(&slots[1]).expose_provenance(),
    );
    let (targets, kept_depth, kept) = kept_records(&[colour_at, 0], depth_at);
    slots = [TargetRecord::default(); 2];
    assert_eq!(unsafe { target_record(colour_at, TARGET_TAG) }, None);
    assert_eq!(targets[1], 0);
    assert_eq!(kept.len(), 3);
    assert_eq!(
        unsafe { target_record(targets[0], TARGET_TAG) },
        Some(given)
    );
    assert_eq!(unsafe { target_record(kept_depth, DEPTH_TAG) }, Some(depth));
    assert_eq!(slots, [TargetRecord::default(); 2]);
}

/// A mask leaving pixels out is kept, all ones is none, and a change counts
/// as a rebind; setting a pipeline, even the one bound, puts the mask back
/// to none, as the console's pipeline set puts back the pipeline's own.
#[test]
fn the_quad_mask_holds_until_a_pipeline_is_set() {
    let mut state = DrawState::default();
    assert_eq!(state.quad_mask, None);
    state.bind_pipeline(0x4000);
    let rebinds = state.rebinds;
    let fading = 0x0000_FFFF_FFFF_0000;
    state.bind_quad_mask(fading);
    assert_eq!(
        (state.quad_mask, state.rebinds),
        (Some(fading), rebinds + 1)
    );
    state.bind_quad_mask(fading);
    assert_eq!(state.rebinds, rebinds + 1);
    state.bind_pipeline(0x4000);
    assert_eq!((state.quad_mask, state.rebinds), (None, rebinds + 1));
    state.bind_quad_mask(!fading);
    state.bind_quad_mask(u64::MAX);
    assert_eq!(state.quad_mask, None);
    state.bind_quad_mask(0);
    assert_eq!(state.quad_mask, Some(0));
    state.bind_pipeline(0x5000);
    assert_eq!((state.quad_mask, state.pipeline), (None, 0x5000));
}

/// The newer layout's slot 142 is the quad sample mask's method; the older
/// layout has none there.
#[test]
fn slot_142_takes_the_quad_mask() {
    use crate::list::methods::{list_table, newer_only};
    let method = set_quad_mask as *const ();
    assert_eq!(newer_only::QUAD_SAMPLE_MASK, 142);
    assert_eq!(list_table(true).0[newer_only::QUAD_SAMPLE_MASK], method);
    assert!(
        list_table(false)
            .0
            .iter()
            .all(|&slot| !std::ptr::eq(slot, method))
    );
}

/// The draws each bench writer binds for in a round.
const BENCH_DRAWS: u32 = 12_000;

/// The draws a bench writer's list takes before it is closed and started
/// again, as the game's lists take.
const BENCH_PER_LIST: u32 = 50;

/// The binds the bench writes down for a draw: three tables, three root
/// views and a constant.
const BENCH_BINDS: u32 = 7;

/// The rounds of each way, in turn.
const BENCH_ROUNDS: usize = 12;

/// The words of the memory each bench writer works through beside its
/// calls, as the game's threads work through their own: 8 MiB.
const BENCH_GAME_WORDS: usize = 1 << 20;

/// What a bench writer does before each draw: `touches` words of `game`
/// stepped to in turn from `seed`, each added to, standing for the game's
/// own work between its draws; the seed for the next.
fn game_work(game: &mut [u64], seed: u64, touches: u32) -> u64 {
    let mut seed = seed;
    for _ in 0..touches {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let at = usize::try_from(seed).unwrap_or(0) & (game.len() - 1);
        game[at] = game[at].wrapping_add(1);
    }
    seed
}

/// A bench writer's title allocator and list.
struct BenchList {
    /// The allocator.
    allocator: *mut std::ffi::c_void,
    /// The list.
    list: *mut std::ffi::c_void,
}

impl BenchList {
    /// A new allocator and list.
    fn made() -> Self {
        use crate::list::object::{create_allocator, create_list};
        use crate::object::S_OK;
        use windows::Win32::Graphics::Direct3D12::{
            ID3D12CommandAllocator, ID3D12GraphicsCommandList,
        };
        use windows::core::Interface;

        let null = std::ptr::null_mut();
        let mut allocator = null;
        let id = ID3D12CommandAllocator::IID;
        assert_eq!(
            unsafe { create_allocator(null, 0, &raw const id, &raw mut allocator) },
            S_OK
        );
        let mut list = null;
        let id = ID3D12GraphicsCommandList::IID;
        assert_eq!(
            unsafe { create_list(null, 0, 0, allocator, null, &raw const id, &raw mut list) },
            S_OK
        );
        Self { allocator, list }
    }

    /// Lets both go, the list's calls applied first.
    fn release(self) {
        use crate::list::object::{Allocator, List, close};
        use crate::object::{S_OK, release};

        assert_eq!(unsafe { close(self.list) }, S_OK);
        unsafe { crate::list::thin::settle(self.list) };
        assert_eq!(unsafe { release::<List>(self.list) }, 0);
        assert_eq!(unsafe { release::<Allocator>(self.allocator) }, 0);
    }
}

/// One bench writer's round: binds for [`BENCH_DRAWS`] draws on `list`,
/// closed and started again every [`BENCH_PER_LIST`], `touches` words of
/// its own `game` worked through before each draw, once `met` lets every
/// writer go, binds written lean as `lean` says; the binds left out when
/// `binding` is false, so the work alone is timed. Its time.
fn bind_round(
    (met, list, game): (&std::sync::Barrier, &BenchList, &mut [u64]),
    (binding, lean, touches): (bool, bool, u32),
    seed: u64,
) -> std::time::Duration {
    use crate::list::object::{close, reset};
    use crate::list::state::{set_graphics_constant, set_graphics_table, set_graphics_view};
    use crate::object::S_OK;

    super::LEAN_TESTED.set(Some(lean));
    let mut seed = seed;
    met.wait();
    let began = std::time::Instant::now();
    for draw in 0..BENCH_DRAWS {
        seed = game_work(game, seed, touches);
        if !binding {
            continue;
        }
        let at = 0x1_0000_0000 + u64::from(draw) * 256;
        for slot in 2..5 {
            unsafe { set_graphics_table(list.list, slot, at + u64::from(slot) * 32) };
        }
        for slot in 5..8 {
            unsafe { set_graphics_view(list.list, slot, at + u64::from(slot) * 64) };
        }
        unsafe { set_graphics_constant(list.list, 0, draw, 0) };
        if draw % BENCH_PER_LIST == BENCH_PER_LIST - 1 {
            assert_eq!(unsafe { close(list.list) }, S_OK);
            assert_eq!(
                unsafe { reset(list.list, list.allocator, std::ptr::null_mut()) },
                S_OK
            );
        }
    }
    let spent = began.elapsed();
    super::LEAN_TESTED.set(None);
    spent
}

/// The cost of the game's binds written down, a bench: with `--ignored
/// --nocapture` in release, eight threads each bind for 12,000 draws a
/// round, three tables, three root views and a constant a draw, on a list
/// of its own closed and started again every 50 draws, the threads applying
/// list calls taking the calls as they come; the binds written down as
/// before and lean (`RAVANA_LEAN_BINDS`) in turn, twelve rounds of each,
/// with the writers doing nothing else and with 64 words of their own
/// 8 MiB touched before each draw as the game's threads work through their
/// own memory, that work timed alone and taken away. It tells the
/// nanoseconds a bind took a writer at the median of its rounds both ways,
/// and the median of the rounds' differences, a round of each way run
/// back to back, so what else the processor does meanwhile weighs on both.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn binds_written_down_cost() {
    let writers = 8_usize;
    let met = std::sync::Arc::new(std::sync::Barrier::new(writers + 1));
    let (orders, results): (Vec<_>, Vec<_>) = (0..writers)
        .map(|_| {
            let (order, taken) = std::sync::mpsc::channel::<(bool, bool, u32)>();
            let (told, result) = std::sync::mpsc::channel::<std::time::Duration>();
            (order, (taken, told, result))
        })
        .unzip();
    let mut threads = Vec::new();
    let mut answers = Vec::new();
    for (writer, (taken, told, result)) in results.into_iter().enumerate() {
        let met = std::sync::Arc::clone(&met);
        answers.push(result);
        threads.push(std::thread::spawn(move || {
            let list = BenchList::made();
            let mut game = vec![0_u64; BENCH_GAME_WORDS];
            let seed = 0x9E37_79B9_7F4A_7C15_u64 ^ (writer as u64 + 1);
            while let Ok(way) = taken.recv() {
                let spent = bind_round((&met, &list, &mut game), way, seed);
                if told.send(spent).is_err() {
                    break;
                }
            }
            list.release();
        }));
    }
    let round = |way: (bool, bool, u32)| -> f64 {
        for order in &orders {
            order.send(way).unwrap();
        }
        met.wait();
        let mut each: Vec<f64> = answers
            .iter()
            .map(|answer| answer.recv().unwrap().as_secs_f64() * 1e9)
            .collect();
        each.sort_by(f64::total_cmp);
        each[each.len() / 2]
    };
    let calls = f64::from(BENCH_DRAWS * BENCH_BINDS);
    let median = |mut values: Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values[values.len() / 2]
    };
    for touches in [0, 64] {
        let mut plain = Vec::new();
        let mut lean = Vec::new();
        let mut saved = Vec::new();
        for _ in 0..BENCH_ROUNDS {
            let work = if touches == 0 {
                0.0
            } else {
                round((false, true, touches))
            };
            let before = (round((true, false, touches)) - work) / calls;
            let after = (round((true, true, touches)) - work) / calls;
            plain.push(before);
            lean.push(after);
            saved.push(before - after);
        }
        println!(
            "binds written down, 8 writers, {} words of their own touched a draw: {:.1} ns a bind as before, {:.1} lean, {:.1} saved at the median of {BENCH_ROUNDS} paired rounds",
            touches,
            median(plain),
            median(lean),
            median(saved),
        );
    }
    drop(orders);
    for thread in threads {
        thread.join().unwrap();
    }
}
