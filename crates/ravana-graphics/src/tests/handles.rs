//! Image handles: a view named by many slots holds one handle; a handle no
//! slot names waits for every list live when it was let go, then its
//! number comes back, the oldest first, at its next generation; a view
//! made again keeps what it showed before alive for the lists live then;
//! every kind of null has a place of its own; the region lies at the top
//! of every view heap's scratch, below the cap and clear of the slots past
//! the scratch; slots named and let go from many threads at once keep every
//! count whole; and on the card and on WARP a view heap's region holds the
//! nulls, every view made, in heaps made before and after, and its kind's
//! null once the handle is retired. A bench times naming slots.

use std::collections::HashMap;
use std::sync::{Arc, Barrier, PoisonError};

use ravana_programs::emit::binding::{events_slot, report_slot};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_STATE_COMMON, D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12DescriptorHeap, ID3D12Device,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use crate::descriptor::VIEWS;
use crate::descriptor::handles::{
    Class, DEFAULT_HANDLES, Handle, KINDS, Layout, MOST_HANDLES, Named, Null, Reading, Registry,
    layout_for,
};
use crate::descriptor::pc::{PcHeap, make_heap, make_null, view_sizing};
use crate::descriptor::record::INDEX_MASK;
use crate::host::Host;
use crate::views::{CAPPED, ViewLimit};

/// What a test's views keep alive: a count of their own.
type Kept = Arc<()>;

/// A registry of `handles` numbers and no views on a card, what a view
/// kept alive dropped once let go.
fn registry_of(handles: u32) -> Arc<Registry<Kept>> {
    Arc::new(Registry::new(
        Layout {
            base: 900_000,
            handles,
        },
        drop,
    ))
}

/// The processor handle of test slot `at`: no heap's, as the registry
/// keeps slots by their handles alone.
const fn slot(at: usize) -> usize {
    0x7700_0000 + at * 32
}

/// The number of `named`'s handle.
fn number(named: Option<Named>) -> u32 {
    named.unwrap().handle.number
}

/// A view named by many slots holds one handle, assigned the first time
/// and found after; a slot named again with the view it names changes
/// nothing; the handle stays while any slot names it, and goes once the
/// last one names another view; key 0 names nothing.
#[test]
fn a_view_holds_one_handle_however_many_slots_name_it() {
    let registry = registry_of(8);
    let first = registry.name(slot(0), 11).unwrap();
    assert!(first.fresh);
    let second = registry.name(slot(1), 11).unwrap();
    assert_eq!((second.handle, second.fresh), (first.handle, false));
    let other = registry.name(slot(2), 12).unwrap();
    assert!(other.fresh);
    assert_ne!(other.handle.number, first.handle.number);
    let again = registry.name(slot(0), 11).unwrap();
    assert_eq!((again.handle, again.fresh), (first.handle, false));
    assert_eq!(registry.count_of(first.handle.number), 2);
    assert_eq!(registry.find(11), Some(first.handle));
    assert_eq!(registry.named_by(slot(1)), Some(first.handle));
    registry.unname(slot(0));
    assert_eq!(registry.find(11), Some(first.handle));
    assert_eq!(number(registry.name(slot(1), 12)), other.handle.number);
    assert_eq!(registry.find(11), None);
    assert_eq!(registry.count_of(other.handle.number), 2);
    let counts = registry.counts();
    assert_eq!(
        (counts.live, counts.assigned, counts.retired, counts.most),
        (1, 2, 1, 2)
    );
    assert_eq!(registry.name(slot(3), 0), None);
    assert_eq!(registry.named_by(slot(3)), None);
    registry.unname_within(slot(0), slot(3));
    assert_eq!(registry.counts().live, 0);
}

/// A handle no slot names waits for every list live when it was let go,
/// none begun after it and none ended before it, its key forgetting it at
/// once; a full region refuses a key meanwhile; once those lists end, or
/// are dropped, its number is assigned again at its next generation.
#[test]
fn a_handle_let_go_waits_for_the_lists_live_then() {
    let registry = registry_of(2);
    let mut ended = Reading::default();
    registry.begin(&mut ended);
    ended.end();
    assert!(!ended.is_live());
    let mut live = Reading::default();
    registry.begin(&mut live);
    let mut also = Reading::default();
    registry.begin(&mut also);
    let first = registry.name(slot(0), 21).unwrap().handle;
    let second = registry.name(slot(1), 22).unwrap().handle;
    registry.unname(slot(0));
    let mut later = Reading::default();
    registry.begin(&mut later);
    assert_eq!(registry.find(21), None);
    assert_eq!(registry.counts().waiting, 1);
    assert_eq!(registry.name(slot(2), 23), None);
    assert_eq!(registry.counts().refused, 1);
    registry.begin(&mut live);
    live.end();
    assert_eq!(registry.counts().waiting, 1);
    drop(also);
    let counts = registry.counts();
    assert_eq!((counts.waiting, counts.retired), (0, 1));
    let reused = registry.name(slot(2), 23).unwrap();
    assert!(reused.fresh);
    assert_eq!(
        reused.handle,
        Handle {
            number: first.number,
            generation: first.generation + 1
        }
    );
    assert!(later.is_live());
    assert_eq!(registry.find(22), Some(second));
}

/// Retired numbers come back the oldest first, before any never handed
/// out, each at its next generation; a generation goes from 65,535 back to
/// 1, never 0.
#[test]
fn retired_numbers_come_back_oldest_first_at_their_next_generation() {
    let registry = registry_of(6);
    let first: Vec<u32> = (0..4)
        .zip(31..)
        .map(|(at, key)| number(registry.name(slot(at), key)))
        .collect();
    assert_eq!(first, [0, 1, 2, 3]);
    for at in [2, 0, 3] {
        registry.unname(slot(at));
    }
    let again: Vec<Handle> = (10..14)
        .zip(41..)
        .map(|(at, key)| registry.name(slot(at), key).unwrap().handle)
        .collect();
    let numbers: Vec<u32> = again.iter().map(|handle| handle.number).collect();
    assert_eq!(numbers, [2, 0, 3, 4]);
    let generations: Vec<u16> = again.iter().map(|handle| handle.generation).collect();
    assert_eq!(generations, [2, 2, 2, 1]);
    let one = registry_of(1);
    for round in 1..=u32::from(u16::MAX) {
        let named = one.name(slot(0), 100 + u64::from(round)).unwrap();
        assert_eq!(u32::from(named.handle.generation), round);
        one.unname(slot(0));
    }
    assert_eq!(one.name(slot(0), 7).unwrap().handle.generation, 1);
}

/// A view made again over a handle keeps what it showed before alive until
/// every list live then has ended, the handle found by what it shows now;
/// a view made for a handle no longer live at its generation is given back
/// and nothing kept, and the number's next handle takes views of its own.
#[test]
fn a_view_made_again_keeps_what_it_showed_for_the_lists_live_then() {
    let registry = registry_of(2);
    let handle = registry.name(slot(0), 51).unwrap().handle;
    let first = Kept::default();
    assert_eq!(
        registry.show(handle, Null::PLAIN, None, Arc::clone(&first)),
        Ok(false)
    );
    let mut live = Reading::default();
    registry.begin(&mut live);
    let second = Kept::default();
    assert_eq!(
        registry.show(handle, Null::PLAIN, None, Arc::clone(&second)),
        Ok(true)
    );
    assert_eq!(Arc::strong_count(&first), 2);
    assert_eq!(
        registry.shown_where(|held| Arc::ptr_eq(held, &second)),
        [handle]
    );
    live.end();
    assert_eq!(Arc::strong_count(&first), 1);
    assert_eq!(registry.counts().repointed, 1);
    registry.unname(slot(0));
    assert_eq!(Arc::strong_count(&second), 1);
    let stale = Kept::default();
    let back = registry.show(handle, Null::PLAIN, None, Arc::clone(&stale));
    assert!(back.is_err());
    drop(back);
    assert_eq!(Arc::strong_count(&stale), 1);
    let next = registry.name(slot(1), 52).unwrap().handle;
    assert_eq!(next.number, handle.number);
    assert!(
        registry
            .show(handle, Null::PLAIN, None, Kept::default())
            .is_err()
    );
    assert_eq!(
        registry.show(next, Null::PLAIN, None, Kept::default()),
        Ok(false)
    );
}

/// Every kind of null has a place of its own below the block's slots, in
/// the order [`Null::all`] gives; each is described with its dimension and
/// a format of its class, one level, slice or element; an unordered 2D
/// multisampled null is 2D's and an unknown dimension 2D's; a buffer's
/// class is unread where it is raw.
#[test]
fn every_kind_of_null_has_a_place_of_its_own() {
    let places: Vec<u32> = Null::all().map(Null::number).collect();
    assert_eq!(places, (0..KINDS).collect::<Vec<_>>());
    for null in Null::all() {
        let words = null.description();
        assert_eq!(words[1], null.dimension, "{null:?}");
        let format = match (null.raw, null.class, null.unordered || null.dimension == 1) {
            (true, ..) => 39,
            (false, Class::Float, false) => 28,
            (false, Class::Float, true) => 41,
            (false, Class::Unsigned, _) => 42,
            (false, Class::Signed, _) => 43,
        };
        assert_eq!(words[0], format, "{null:?}");
        assert_eq!(words[2] == 0x1688, !null.unordered, "{null:?}");
        if null.dimension == 1 {
            let elements = if null.unordered { words[4] } else { words[6] };
            assert_eq!((elements, words[8]), (1, u32::from(null.raw)), "{null:?}");
        }
    }
    assert_eq!(
        Null::PLAIN.description(),
        [28, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0]
    );
    let multisampled = Null {
        unordered: true,
        dimension: 7,
        class: Class::Signed,
        raw: false,
    };
    assert_eq!(
        multisampled.number(),
        Null {
            dimension: 5,
            ..multisampled
        }
        .number()
    );
    assert_eq!(multisampled.description()[1], 5);
    let unknown = Null {
        dimension: 11,
        ..Null::PLAIN
    };
    assert_eq!(unknown.number(), Null::PLAIN.number());
    let raw = |class| Null {
        unordered: false,
        dimension: 1,
        class,
        raw: true,
    };
    assert_eq!(raw(Class::Signed).number(), raw(Class::Float).number());
    let layout = Layout {
        base: 1_000,
        handles: 10,
    };
    assert_eq!(layout.null_slot(Null::PLAIN), 1_010 + Null::PLAIN.number());
    assert_eq!((layout.slot(9), layout.slot(10)), (Some(1_009), None));
}

/// On a capped card and on cards of 2^21 views, with twins or not, the
/// region ends at the slot of the programs' events, below the slots of the
/// reports and the null and, on a capped card, the cap; its numbers fit a
/// kind word; it holds what is asked, at most 131,072, none for 0. A view
/// heap's scratch ends at the region where it reached it, the mirrored
/// slots and the ring's first slot as they were, whatever the title's heap.
#[test]
fn the_region_lies_at_the_top_of_the_scratch_below_the_cap() {
    for (null, twins) in [(999_999, false), (2_097_151, false), (2_097_151, true)] {
        let limit = ViewLimit {
            views: null + 1,
            twins,
        };
        assert_eq!(Layout::of(limit, 0), None);
        for asked in [1, 4_096, DEFAULT_HANDLES, MOST_HANDLES, u32::MAX] {
            let layout = Layout::of(limit, asked).unwrap();
            assert_eq!(layout.handles, asked.min(MOST_HANDLES));
            assert_eq!(layout.end(), events_slot(null));
            assert!(layout.end() < report_slot(null) && report_slot(null) < null);
            assert!(layout.handles - 1 <= INDEX_MASK);
            if null < CAPPED {
                assert!(layout.end() < CAPPED);
            }
            if twins {
                assert!(layout.end() <= limit.twin_base());
            }
            for count in [512, 167_936, 1_245_184, u32::MAX] {
                for asked_scratch in [None, Some(393_216)] {
                    let laid = view_sizing(count, Some(null), twins, asked_scratch);
                    let short = laid.keeping_report().keeping_events(null);
                    let kept = short.keeping_handles(Some(layout));
                    assert_eq!(
                        (kept.slots, kept.mirrored, kept.ring),
                        (laid.slots, laid.mirrored, laid.ring)
                    );
                    assert!(kept.mirrored <= layout.base);
                    assert_eq!(
                        kept.ring + kept.scratch,
                        (short.ring + short.scratch).min(layout.base),
                        "{null} {twins} {asked} {count} {asked_scratch:?}"
                    );
                    assert_eq!(short.keeping_handles(None), short);
                }
            }
        }
    }
    let capped = ViewLimit {
        views: CAPPED,
        twins: false,
    };
    let layout = Layout::of(capped, DEFAULT_HANDLES).unwrap();
    assert_eq!(
        (layout.base, layout.nulls(), layout.end()),
        (967_165, 999_933, 999_997)
    );
    if std::env::var_os("RAVANA_HANDLE_SLOTS").is_none() {
        assert_eq!(layout_for(capped), Some(layout));
    }
}

/// Eight threads each name sixteen slots of their own with 48 keys shared
/// by all, let slots go and end and begin lists, so keys are held, let go,
/// retired and assigned again on every thread at once: a slot's handle is
/// its key's while the slot names it; once all have stopped, every handle
/// is counted as many times as slots name it, nothing waits, and the live
/// handles are those named; once every slot is let go, every handle
/// assigned is retired.
#[test]
fn slots_named_from_many_threads_keep_every_count_whole() {
    const THREADS: usize = 8;
    const SLOTS: usize = 16;
    const ROUNDS: u32 = 20_000;
    const KEYS: u64 = 48;
    let registry = registry_of(96);
    let barrier = Barrier::new(THREADS + 1);
    std::thread::scope(|scope| {
        for thread in 0..THREADS {
            let (registry, barrier) = (&registry, &barrier);
            scope.spawn(move || {
                let mut seed = 0x9E37_79B9_7F4A_7C15_u64 ^ (u64::try_from(thread).unwrap() + 1);
                let mut reading = Reading::default();
                for round in 0..ROUNDS {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let own = slot(thread * SLOTS + usize::try_from(seed).unwrap() % SLOTS);
                    if (seed >> 32).is_multiple_of(4) {
                        registry.unname(own);
                        assert_eq!(registry.named_by(own), None);
                    } else {
                        let key = 1 + (seed >> 40) % KEYS;
                        match registry.name(own, key) {
                            Some(named) => {
                                assert_eq!(registry.find(key), Some(named.handle));
                                assert_eq!(registry.named_by(own), Some(named.handle));
                            }
                            None => assert_eq!(registry.named_by(own), None),
                        }
                    }
                    if round.is_multiple_of(97) {
                        reading.end();
                        registry.begin(&mut reading);
                    }
                }
                reading.end();
                barrier.wait();
                barrier.wait();
                for at in 0..SLOTS {
                    registry.unname(slot(thread * SLOTS + at));
                }
            });
        }
        barrier.wait();
        let mut named = HashMap::new();
        for (_, number) in registry.names() {
            *named.entry(number).or_insert(0_u32) += 1;
        }
        for (&number, &count) in &named {
            assert_eq!(registry.count_of(number), count, "{number}");
        }
        let counts = registry.counts();
        assert_eq!(
            (counts.live, counts.waiting),
            (u64::try_from(named.len()).unwrap(), 0)
        );
        barrier.wait();
    });
    let counts = registry.counts();
    assert_eq!((counts.live, counts.waiting), (0, 0));
    assert_eq!(counts.assigned, counts.retired);
    assert!(counts.assigned > KEYS && counts.most <= 96);
}

/// The rounds of each run of the bench.
const BENCH_ROUNDS: u32 = 1_000_000;

/// A bench, with `--ignored --nocapture` in release: the nanoseconds one
/// thread takes, at the median of three runs of a million each, to name one
/// of 1,024 slots with one of 256 views whose handles stand; to name a slot
/// with a view never seen and let it go, the handle assigned and retired
/// with no list live; and to let go a slot that names nothing.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its times")]
fn names_bench() {
    let registry = registry_of(4_096);
    let timed = |work: &dyn Fn(u32)| {
        let mut runs = [0.0_f64; 3];
        for run in &mut runs {
            let began = std::time::Instant::now();
            for round in 0..BENCH_ROUNDS {
                work(round);
            }
            *run = began.elapsed().as_secs_f64() * 1e9 / f64::from(BENCH_ROUNDS);
        }
        runs.sort_unstable_by(f64::total_cmp);
        runs[1]
    };
    let place = |round: u32| usize::try_from(round % 1_024).unwrap();
    let standing = timed(&|round| {
        let key = 1 + u64::from(round.wrapping_mul(2_654_435_761) % 256);
        std::hint::black_box(registry.name(slot(place(round)), key));
    });
    for at in 0..1_024 {
        registry.unname(slot(at));
    }
    let fresh = timed(&|round| {
        std::hint::black_box(registry.name(slot(2_048), 1_000 + u64::from(round)));
        registry.unname(slot(2_048));
    });
    let nothing = timed(&|round| registry.unname(slot(4_096 + place(round))));
    println!(
        "image handles, one thread: {standing:.1} ns a slot named with a view whose handle stands, {fresh:.1} ns a view never seen named and let go, {nothing:.1} ns a slot naming nothing let go"
    );
}

/// A processor-only view heap of `count` slots on `device`.
fn processor_heap(device: &ID3D12Device, count: u32) -> ID3D12DescriptorHeap {
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: count,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
        NodeMask: 0,
    };
    unsafe { device.CreateDescriptorHeap(&raw const description) }.unwrap()
}

/// The processor handle of slot `slot` of `heap`, slots `step` bytes apart.
fn at(heap: &ID3D12DescriptorHeap, slot: u32, step: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
    let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr;
    D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: start + usize::try_from(slot * step).unwrap(),
    }
}

/// The `step` bytes of the view at `handle`.
fn bytes(handle: D3D12_CPU_DESCRIPTOR_HANDLE, step: u32) -> Vec<u8> {
    let at = std::ptr::with_exposed_provenance::<u8>(handle.ptr);
    unsafe { std::slice::from_raw_parts(at, usize::try_from(step).unwrap()) }.to_vec()
}

/// A 2D texture of 4 by 4 texels in the card's memory.
fn texture(device: &ID3D12Device) -> ID3D12Resource {
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 4,
        Height: 4,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &raw mut made,
        )
    }
    .unwrap();
    made.unwrap()
}

/// On `host`'s device: a view heap's scratch ends at its region, whose
/// nulls are each of its kind; a handle's view made from a slot of the
/// test's own lands in the region of a view heap made before and of one
/// made after; once retired, the handle shows the null of the kind its
/// view was made with in both.
fn heaps_hold_the_nulls_and_every_view_made(host: &Host) {
    let Some(layout) = layout_for(host.views()) else {
        return;
    };
    let device = host.device();
    let step =
        unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };
    let own = processor_heap(device, 2);
    let registry = Arc::new(Registry::<Kept>::on_card(device, layout, drop).unwrap());
    let region = |pc: &PcHeap| pc.cpu(layout.base).ptr;
    let before = make_heap(host, VIEWS, 16).unwrap();
    assert_eq!(before.handles(), Some(layout));
    let sizing = before.sizing();
    assert!(sizing.ring + sizing.scratch <= layout.base);
    assert!(registry.attach(region(&before)));
    for null in Null::all() {
        make_null(device, at(&own, 0, step), null);
        assert_eq!(
            bytes(before.cpu(layout.null_slot(null)), step),
            bytes(at(&own, 0, step), step),
            "{null:?}"
        );
    }
    let shown = texture(device);
    unsafe { device.CreateShaderResourceView(&shown, None, at(&own, 1, step)) };
    let view = bytes(at(&own, 1, step), step);
    let handle = registry.name(slot(0), 61).unwrap().handle;
    let kind = Null {
        class: Class::Unsigned,
        ..Null::PLAIN
    };
    assert_eq!(
        registry.show(handle, kind, Some(at(&own, 1, step)), Kept::default()),
        Ok(false)
    );
    let place = layout.slot(handle.number).unwrap();
    assert_eq!(bytes(before.cpu(place), step), view);
    let after = make_heap(host, VIEWS, 64).unwrap();
    assert!(registry.attach(region(&after)));
    assert_eq!(bytes(after.cpu(place), step), view);
    registry.unname(slot(0));
    make_null(device, at(&own, 0, step), kind);
    let null = bytes(at(&own, 0, step), step);
    assert_eq!(bytes(before.cpu(place), step), null);
    assert_eq!(bytes(after.cpu(place), step), null);
    registry.detach(region(&before));
    registry.detach(region(&after));
}

/// [`heaps_hold_the_nulls_and_every_view_made`] on the card.
#[test]
fn view_heaps_hold_the_nulls_and_every_view_made() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    heaps_hold_the_nulls_and_every_view_made(host);
}

/// [`heaps_hold_the_nulls_and_every_view_made`] on WARP, whose heaps take
/// no views of the process's registry and make their nulls themselves.
#[test]
fn view_heaps_on_warp_hold_the_nulls_and_every_view_made() {
    super::hold_warp();
    let factory: IDXGIFactory4 =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
    let adapter: IDXGIAdapter1 = unsafe { factory.EnumWarpAdapter() }.unwrap();
    let host = Host::on(Some(&adapter)).unwrap();
    heaps_hold_the_nulls_and_every_view_made(&host);
}
