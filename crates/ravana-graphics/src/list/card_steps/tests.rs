//! How a submission's steps done on the card are laid out in its buffer.

use super::{JOIN, Place, Span, lay_out};

/// A place of copy `copy` at title address `from` of `length` bytes, at
/// level `level`.
const fn place(copy: usize, from: u64, length: u64, level: u32) -> Place {
    Place {
        copy,
        from,
        length,
        level,
        at: 0,
    }
}

/// Every place lies in a run of its copy and level as far from the run's
/// start as in title memory, on 256 bytes in the buffer; runs do not meet
/// and none passes `end`.
fn places_fit_spans(places: &[Place], spans: &[Span], end: u64) {
    for place in places {
        let held = spans.iter().any(|span| {
            span.copy == place.copy
                && span.level == place.level
                && span.from <= place.from
                && place.from + place.length <= span.from + span.length
                && span.at + (place.from - span.from) == place.at
        });
        assert!(held, "no run holds {place:?}: {spans:?}");
        assert!(place.at.is_multiple_of(256), "{place:?} is off 256 bytes");
    }
    let mut taken: Vec<(u64, u64)> = spans
        .iter()
        .map(|span| (span.at, span.at + span.length))
        .collect();
    taken.sort_unstable();
    assert!(
        taken.windows(2).all(|pair| pair[0].1 <= pair[1].0),
        "{taken:?}"
    );
    assert!(
        taken.iter().all(|&(_, to)| to <= end),
        "{taken:?} past {end}"
    );
}

/// A frame's constant buffers one after the other in the title's ring, read
/// in no order and some twice, are one copy into the buffer.
#[test]
fn neighbouring_fills_are_one_copy() {
    let mut places: Vec<Place> = (0..40_u64)
        .rev()
        .map(|number| place(3, 0x10_0000 + number * 0x300, 0x200, 0))
        .collect();
    places.push(place(3, 0x10_0000 + 7 * 0x300, 0x200, 0));
    let (spans, end) = lay_out(&mut places, JOIN);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].from, 0x10_0000);
    assert_eq!(end, 39 * 0x300 + 0x200);
    places_fit_spans(&places, &spans, end);
    assert_eq!(places[0].at, places[40].at + 32 * 0x300);
}

/// Places of other copies or levels, past the gap, or off 256 bytes in
/// title memory are copies of their own, each starting on 256 bytes.
#[test]
fn far_and_unaligned_fills_are_apart() {
    let mut places = vec![
        place(1, 0x1000, 0x100, 0),
        place(1, 0x1100, 0x100, 0),
        place(1, 0x1400 + JOIN + 0x100, 0x100, 0),
        place(2, 0x1300, 0x100, 0),
        place(1, 0x1210, 0x40, 0),
        place(1, 0x1300, 0x100, 0),
        place(1, 0x1200, 0x100, 1),
    ];
    let (spans, end) = lay_out(&mut places, JOIN);
    assert_eq!(spans.len(), 6, "{spans:?}");
    places_fit_spans(&places, &spans, end);
    assert_eq!(places[1].at, places[0].at + 0x100);
}

/// No places, no copies and no bytes.
#[test]
fn nothing_to_lay_out() {
    assert_eq!(lay_out(&mut [], JOIN), (Vec::new(), 0));
}

/// A flight held in the air behind a fence the queue waits for, let go as
/// it is dropped.
struct Holding(windows::Win32::Graphics::Direct3D12::ID3D12Fence);

impl Drop for Holding {
    /// Signals the fence the queue waits for.
    fn drop(&mut self) {
        let _ = unsafe { self.0.Signal(1) };
    }
}

/// Notes reservations as the game makes them: its large heaps, the alias
/// pool among them, and 20,000 commits of 64 KiB to 2 MiB in its 16 GiB
/// arena; the ranges noted.
fn note_like_the_game() -> Vec<(usize, usize)> {
    let mut noted = vec![
        (
            0x5_4c00_0000_usize,
            0x4_0000_0000_usize,
            (0x21_u64, 0x4_u32),
        ),
        (0x9_4c00_0000, 0x4_0000_0000, (0x3, 0x801)),
        (0xd_4c00_0000, 0x48a0_0000, (0x183, 0x2_2004)),
        (0xd_94a0_0000, 0x4fd0_0000, (0x283, 0x2404)),
        (0x1_0020_0000, 0xc20_0000, (0x183, 0x2_2004)),
        (0xe000_0000, 0xb90_0000, (0x7, 0x1)),
        (0xe_2470_0000, 0x4_0000_0000, (0x21, 0x4)),
        (0x13_27dd_0000, 0x6606_0000, (0x23, 0x2404)),
    ];
    let mut seed = 0x1234_5678_u64;
    for _ in 0..20_000 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let at = 0xe_2470_0000 + (usize::try_from(seed % 0x4_0000).unwrap() << 16);
        let pages = [1, 1, 1, 2, 3, 4, 8, 16, 32][usize::try_from((seed >> 20) % 9).unwrap()];
        noted.push((at, pages << 16, (0, 0x4)));
    }
    for &(at, len, asked) in &noted {
        ravana_watch::notices::reserved(at, len, asked);
    }
    noted.into_iter().map(|(at, len, _)| (at, len)).collect()
}

/// The time at the half and at the 90th percentile of `times`, in
/// microseconds.
fn spread(times: &mut [std::time::Duration]) -> (f64, f64) {
    times.sort_unstable();
    let at = |share: usize| times[(times.len() - 1) * share / 100].as_secs_f64() * 1e6;
    (at(50), at(90))
}

/// The lists of the lookups bench's submission.
const LISTS: u64 = 16;

/// The table fills of each of its lists.
const FILLS: u64 = 10;

/// The flights held in the air while it is prepared.
const FLIGHTS: u64 = 6;

/// The ranges each flight is declared to write.
const RANGES: u64 = 40;

/// What the lookups bench stands on: title memory with a copy of its own,
/// flights held in the air writing some of it, table slots, and the
/// reservations noted as the game makes them.
struct Stage {
    /// The title memory.
    memory: usize,
    /// Its address.
    base: u64,
    /// Its buffer object.
    object: usize,
    /// Its copy.
    copy: std::sync::Arc<crate::memory::copy::Copy>,
    /// What holds the flights in the air.
    holding: Option<Holding>,
    /// The table slots.
    slots: windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap,
    /// The first slot's processor handle and the step between slots.
    handles: (usize, usize),
    /// The reservations noted.
    noted: Vec<(usize, usize)>,
}

impl Stage {
    /// Sets the stage on `host` for this thread: 4 MiB of title memory
    /// with a copy, steps on the card at stage 2 of flights taken group by
    /// group, the alias pool the card's, the game's reservations noted and
    /// [`FLIGHTS`] flights held in the air, each declared to write
    /// [`RANGES`] ranges of the memory's third megabyte; none where the
    /// memory or its card side cannot be had.
    fn set(host: &crate::host::Host) -> Option<Self> {
        use crate::list::flights;
        use crate::list::handoff::{Run, Side};
        use crate::list::host::HostList;
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            D3D12_FENCE_FLAG_NONE, ID3D12Fence,
        };
        let size = 4 << 20;
        let placement = ravana_sys::vm::Placement {
            lowest: 0x1E_0000_0000,
            highest: (1 << 37) - 1,
            alignment: 64 << 10,
            top_down: false,
        };
        let memory = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement).ok()?;
        assert!(ravana_sys::safe::write(memory, &vec![0x5A; size]));
        let base = u64::try_from(memory).unwrap();
        let object = 0x5150_00F0_usize;
        crate::memory::table::register(base, 4 << 20, object);
        let copy = crate::memory::table::find(host, base, 4 << 20)?;
        copy.card()?;
        flights::force_stage(2);
        super::force(Some(2));
        super::force_each(Some(true));
        crate::memory::owned::TESTED.set(true);
        crate::memory::owned::as_if_made();
        copy.refresh(base, 4 << 20);
        let noted = note_like_the_game();
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        let holding = Some(Holding(blocker));
        for flight in 0..FLIGHTS {
            let mut list = HostList::fresh(host).unwrap();
            for range in 0..RANGES {
                let at = base + (2 << 20) + (flight * RANGES + range) * 0x400;
                list.declare_written(&copy, at, 0x200);
            }
            assert!(list.close().is_ok());
            Run {
                sides: vec![Side {
                    host: list,
                    uploads: Vec::new(),
                }],
                order: vec![0],
            }
            .run(host);
        }
        let description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 256,
            ..Default::default()
        };
        let slots: windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap =
            unsafe { host.device().CreateDescriptorHeap(&raw const description) }.ok()?;
        let start = unsafe { slots.GetCPUDescriptorHandleForHeapStart() }.ptr;
        let step = unsafe {
            host.device()
                .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        };
        Some(Self {
            memory,
            base,
            object,
            copy,
            holding,
            slots,
            handles: (start, usize::try_from(step).unwrap()),
            noted,
        })
    }

    /// A submission's lists on `host`: [`LISTS`] lists of [`FILLS`] table
    /// fills each, of 256 bytes each, one in 25 reading what the flights
    /// write.
    fn sides(&self, host: &crate::host::Host) -> Vec<crate::list::handoff::Side> {
        let (start, step) = self.handles;
        (0..LISTS)
            .map(|index| {
                let mut list = crate::list::host::HostList::fresh(host).unwrap();
                for fill in 0..FILLS {
                    let number = index * FILLS + fill;
                    let from = if number % 25 == 7 {
                        self.base + (2 << 20) + (number % (FLIGHTS * RANGES)) * 0x400
                    } else {
                        self.base + number * 0x200
                    };
                    let slot = start + usize::try_from(number).unwrap() * step;
                    assert!(
                        list.fill_for_slot(host, (from, 256), (slot, 256, 256))
                            .is_some()
                    );
                }
                assert!(list.close().is_ok());
                crate::list::handoff::Side {
                    host: list,
                    uploads: Vec::new(),
                }
            })
            .collect()
    }

    /// Lets the flights land, forgets the reservations noted and gives the
    /// memory back, this thread's words on the switches taken back.
    fn end(mut self) {
        use crate::list::flights;
        drop(self.holding.take());
        for (at, len) in std::mem::take(&mut self.noted) {
            ravana_watch::notices::freed(at, len);
        }
        crate::memory::census::force_pool_apart(None);
        crate::memory::owned::TESTED.set(false);
        flights::drain();
        super::force_each(None);
        super::force(None);
        flights::force(false);
        let Self {
            memory,
            object,
            copy,
            slots,
            ..
        } = self;
        drop((slots, copy));
        crate::memory::table::unregister(self.base, object);
        let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    }
}

/// What `sides` reach by their fills, as a submission's reach gives them.
fn fills_reach(sides: &[crate::list::handoff::Side]) -> Vec<(super::Reached, (u64, u64))> {
    use crate::list::host::Step;
    sides
        .iter()
        .flat_map(|side| side.host.steps().iter().map(move |step| (side, step)))
        .filter_map(|(side, step)| match step {
            Step::Fill { from, into, length } => {
                let read = side.host.fill_read(*into, *length);
                Some((super::Reached::Fill, (*from, from + read)))
            }
            _ => None,
        })
        .collect()
}

/// Bench, on the card, of the lookups a submission's steps cost the
/// submitting thread with the alias pool the card's and the game's
/// reservations noted as it makes them: a submission of 16 lists of 10
/// table fills each, six flights in the air writing what some of them read,
/// its steps on the card planned and recorded, then its lists' fills done
/// on the processor, rounds with the pool's reservations kept apart
/// (`RAVANA_POOL_APART`) taking turns with rounds without. Prints each
/// part's median and 90th percentile each way.
#[test]
#[ignore = "bench: cargo test --release -p ravana-graphics steps_lookups_cost -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn steps_lookups_cost() {
    use std::time::{Duration, Instant};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(stage) = Stage::set(host) else {
        return;
    };
    let order: Vec<usize> = (0..usize::try_from(LISTS).unwrap()).collect();
    let mut times: [[Vec<Duration>; 2]; 2] = Default::default();
    let mut went = [false; 2];
    for round in 0..60 {
        let apart = round % 2 == 1;
        crate::memory::census::force_pool_apart(Some(apart));
        let mut sides = stage.sides(host);
        let reach = fills_reach(&sides);
        let began = Instant::now();
        let done = super::take(host, &mut sides, &order, &reach, true);
        times[0][usize::from(apart)].push(began.elapsed());
        let began = Instant::now();
        for side in &sides {
            side.host.prepare();
        }
        times[1][usize::from(apart)].push(began.elapsed());
        if let Some(done) = done {
            went[usize::from(apart)] = true;
            done.landed();
        }
        for side in sides {
            side.host.recycle();
        }
    }
    stage.end();
    assert!(went.iter().all(|&went| went), "no steps went to the card");
    let parts = [
        "steps on the card planned and recorded",
        "fills on the processor",
    ];
    for (part, ways) in parts.iter().zip(&mut times) {
        for (way, spans) in ["looked up", "kept apart"].iter().zip(ways.iter_mut()) {
            let (half, ninetieth) = spread(spans);
            println!(
                "{part}, the pool's reservations {way}: {half:.1} us at the half, {ninetieth:.1} at the 90th"
            );
        }
    }
}
