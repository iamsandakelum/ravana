//! A bench of the title's own calls run on its lists, with `--ignored
//! --nocapture` in release and `RAVANA_THIN=0`, so each call is applied in
//! the call on the bench's threads, which bind as main does: frames of
//! 4,000 dispatches, direct or indirect, each after the title's calls that
//! bind what it reads, constants, three tables filled anew in the ring by
//! copies of a material's records and three root views, in lists of 200, on
//! one thread and on eight at once, each with lists of its own. It tells
//! the microseconds a dispatch took with the calls before it, the share of
//! the threads' time they were on a processor, and with
//! `RAVANA_THIN_COSTS=1` the parts of running it a call: what the binds
//! bench leaves out, the list's lock, the pipeline asked for, an indirect
//! execution's records found and ordered and the call recorded. A second
//! bench runs frames shaped as the game's busy streets are: 2,048
//! materials over 1,024 buffers picked evenly, eight frames, each call
//! reading two tables of its material's own where they lie for good, as
//! the game binds them again, and a third filled anew whose one entry is a
//! view the title makes anew at the call, as the game makes the views of
//! its per-draw memory anew each frame. Unless `RAVANA_LISTS_BY_ADDRESS`
//! is 0 the program reads its first and third tables' constant buffers
//! as root constant views, bound at their constants' address at each
//! call, rather than through views its lists name. Both run
//! draws too, direct and indirect, into one render target, their pixel
//! program bound as the dispatches' program is, and the indirect draws
//! again beside threads streaming through memory of their own, as the
//! game's threads keep the processor's caches full. A third, run with
//! `RAVANA_THIN` on, writes the game-shaped frames down for the threads
//! applying list calls, as the game's lists are, and tells what those
//! threads spent a call, their processor time, the share on efficiency
//! cores and how the tables read through lists were had. A fourth, also
//! with `RAVANA_THIN` on and the run's threads placed as the game's are,
//! writes whole game-shaped frames down while every thread applying list
//! calls is held, 8,000 indirect draws in 160 lists, as many as the busy
//! streets draw, then lets the threads go: it tells how long they took to
//! apply a frame, what they spent a draw, the share on efficiency cores,
//! how late threads at below normal woke meanwhile, standing for the
//! game's own threads there, its streaming among them, and with the fast
//! cores crowded by threads at normal priority, as the game's keep them,
//! streaming through memory or computing in their registers, how fast
//! those went while the lists were applied and in a rest after; idle,
//! streaming and computing in turn, twice, so runs with
//! `RAVANA_THIN_THREADS` at each count tell what more threads buy and what
//! they cost the game's own threads. As the game views its per-draw
//! memory anew for every draw, each draw's third table names a placed raw
//! view of the next 256 bytes of a 64 MiB ring, which comes round after 32
//! frames, and each frame ends as a present ends one, the views no list
//! asked for in eight frames then ended: about 70,000 stand, as in the busy
//! streets. Unless `RAVANA_BENCH_STREETS` is 0, the whole frames' tables
//! are shaped as the busy streets' are: the game's heap of 1,245,184 slots,
//! of which the card mirrors 737,855; each draw fills its first and third
//! tables anew in a ring over most of the mirrored slots, each with a view
//! of the draw's own memory, 16,000 tables and views a frame, so the staged
//! region runs full and refuses views as in play; and the materials' second
//! tables lie for good spread over the heap past the ring, most past the
//! mirrored slots. With `RAVANA_BENCH_FED=1` the game-shaped scene's buffers lie
//! in the title's graphics heap fed on the card, as most of the game's
//! buffers do, so the copy every find of them gives is the heap's one, in
//! memory below 128 GiB, as the game's is; with `RAVANA_BENCH_FED_DRAWS=1`
//! besides, the ring of per-draw memory the whole frames view lies there
//! too, as the game's per-draw memory does; with
//! `RAVANA_BENCH_SAMPLES=1` the whole-frames bench samples the list
//! threads' stacks (`super::sampler`). The game-shaped scene's view heaps
//! keep images as `RAVANA_HEAP_IMAGE` says. With `RAVANA_BUFFER_RECORDS=1`
//! its programs read every shader view of their tables through its record,
//! as programs translated so do, and the address map places the scene's
//! memory: the fed heap before the materials' records are written, the
//! per-draw memory as the warming frames view it. With
//! `RAVANA_BENCH_TEXTURES=1` the game-shaped materials' tables hold
//! textures in their places, as the game's do, and with
//! `RAVANA_IMAGE_RECORDS=1` too the programs read those textures through
//! their records, the slots naming image handles, nothing readied for them.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CULL_MODE_NONE, D3D12_FILL_MODE_SOLID, D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, D3D12_SHADER_BYTECODE, ID3D12CommandAllocator,
    ID3D12CommandSignature, ID3D12GraphicsCommandList, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::binds::{
    Named, PIECE, RECORDS, RING, Scene, Span, TEXTURE_ENTRIES, Ways, buffer_description, fill,
    heap_at, materials, object_at, pipeline_reading, pipeline_with, raw_words, reading_root,
    ring_heap, scene_shaped, texture_description, view_heap, write_material,
};
use crate::descriptor::copy::simple;
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc::PcHeap;
use crate::descriptor::signature::{
    CommandDescription, CommandSignature, create_command_signature,
};
use crate::descriptor::write::{placed_resource, shader_resource};
use crate::draw::heap_pass::forget_heap;
use crate::list::object::{Allocator, List, close, create_allocator, create_list, reset};
use crate::object::{Object, S_OK, release};
use crate::pipeline::host_build::HostPipeline;
use crate::pipeline::{Pipeline, intern, made_for_bench};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::Resource;

/// Dispatches a frame on each thread.
const DISPATCHES: usize = 4_000;

/// Dispatches a list holds.
const PER_LIST: usize = 200;

/// Frames run, the first warming what binding keeps.
const FRAMES: usize = 4;

/// Frames run in the game-shaped bench, past the staged views' idle end.
const GAME_FRAMES: usize = 8;

/// Threads running lists at once in the crowded frames.
const THREADS: usize = 8;

/// Threads streaming through memory of their own beside the bench's in
/// the pressed runs, as the game's own threads keep the processor's caches
/// full of their memory.
const PRESSING: usize = 4;

/// The words each pressing thread streams through: 64 MiB.
const PRESSED_WORDS: usize = 8 << 20;

/// The materials of the game-shaped frames.
const GAME_MATERIALS: u32 = 2_048;

/// Whether the game-shaped scene's buffers lie in the title's graphics heap
/// fed on the card: `RAVANA_BENCH_FED=1`.
static BENCH_FED: ravana_core::switches::Flag =
    ravana_core::switches::Flag::new("RAVANA_BENCH_FED", ravana_core::switches::Rule::OnlyIfOne);

/// Whether the ring of per-draw memory lies in the fed heap with the
/// scene's buffers: `RAVANA_BENCH_FED_DRAWS=1`, with `RAVANA_BENCH_FED=1`.
static BENCH_FED_DRAWS: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_BENCH_FED_DRAWS",
    ravana_core::switches::Rule::OnlyIfOne,
);

/// Where the fed scene's memory may lie: below 128 GiB, where the game's
/// memory lies and the address map places pages.
const FED_PLACEMENT: ravana_sys::vm::Placement = ravana_sys::vm::Placement {
    lowest: 0x10_0000_0000,
    highest: (1 << 37) - 1,
    alignment: 64 << 10,
    top_down: false,
};

/// The first byte of the ring of per-draw memory where it lies in the fed
/// heap, `RAVANA_BENCH_FED_DRAWS`; 0 where it lies apart.
static FED_RING: AtomicU64 = AtomicU64::new(0);

/// Whether the whole frames' tables are shaped as the busy streets' are:
/// `RAVANA_BENCH_STREETS`, on unless 0 ([`Shape::Streets`]).
static BENCH_STREETS: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_BENCH_STREETS",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// The slots of the title's view heap in the busy streets: the game's, of
/// which a card capped at a million views mirrors 737,855.
const STREETS_SLOTS: u32 = 1_245_184;

/// The slots of the ring the busy streets' draws fill two tables each into,
/// from the heap's first: most of the slots the card mirrors, coming round
/// after about seven frames, as the game writes some 185,000 records a
/// frame into its heap.
const STREETS_RING: u32 = 655_360;

/// The slots between two materials' records laid for good in the busy
/// streets, which spreads them over the heap past the ring, most past the
/// mirrored slots.
const STREETS_APART: u32 = 288;

/// The records of a draw's first table in the busy streets, filled anew
/// from its material's first eight.
const STREETS_FIRST: u32 = 8;

/// The entry of a draw's first table in the busy streets that views the
/// draw's own memory: the first of its two buffers.
const STREETS_ENTRY: u32 = 4;

/// The buffers they read.
const GAME_BUFFERS: u32 = 1_024;

/// The buffers written by the game-shaped frames' unordered views.
const GAME_WRITTEN: u32 = 8;

/// The entry of a call's tables the title makes anew at each call in the
/// game-shaped frames: the second of the third table.
const FRESH_ENTRY: u32 = 17;

/// The byte of the first buffer where the indirect dispatches' record lies.
const RECORD_AT: u64 = 0x8000;

/// The byte of the first buffer where the indirect draws' record lies.
const DRAW_RECORD_AT: u64 = 0x8100;

/// The argument of a command signature for a draw, as D3D12 numbers it.
const DRAW_ARGUMENT: u32 = 0;

/// The title address of the texture the draws draw into, past every
/// other bench's and test's.
const TARGET_ADDRESS: u64 = 0x7731_0000_0000;

/// The draws' programs: a triangle over the target, the pixel program
/// under the dispatches' root signature.
const PAINT: &str = r#"
#define BENCH_ROOT "RootConstants(num32BitConstants=8, b0), CBV(b1), DescriptorTable(SRV(t0)), DescriptorTable(UAV(u0))"
[RootSignature(BENCH_ROOT)]
float4 corner(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
[RootSignature(BENCH_ROOT)]
float4 paint() : SV_Target { return float4(0, 1, 0, 1); }
"#;

/// The draws' programs under a root signature the bench defines before
/// them as `BENCH_ROOT`.
const PAINT_BODY: &str = r"
[RootSignature(BENCH_ROOT)]
float4 corner(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
[RootSignature(BENCH_ROOT)]
float4 paint() : SV_Target { return float4(0, 1, 0, 1); }
";

/// [`PAINT`] under the rooted bench program's root signature, two root
/// constant views more.
const PAINT_ROOTED: &str = r#"
#define BENCH_ROOT "RootConstants(num32BitConstants=8, b0), CBV(b1), DescriptorTable(SRV(t0)), DescriptorTable(UAV(u0)), CBV(b128, space=1), CBV(b129, space=1)"
[RootSignature(BENCH_ROOT)]
float4 corner(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
[RootSignature(BENCH_ROOT)]
float4 paint() : SV_Target { return float4(0, 1, 0, 1); }
"#;

/// The argument of a command signature for a dispatch, as D3D12 numbers it.
const DISPATCH_ARGUMENT: u32 = 2;

/// Threads writing the whole frames down, each its own lists.
const FRAME_WRITERS: usize = 8;

/// Draws each writes down a whole frame: 8,000 a frame in all, as the
/// busy streets draw.
const FRAME_DRAWS: usize = 1_000;

/// Draws a list of the whole frames holds: 160 lists a frame, near the
/// streams the busy streets' frames hand the threads.
const LIST_DRAWS: usize = 50;

/// Whole frames run first, not told, warming what binding keeps until the
/// ring of per-draw memory came round once, each piece of it copied, and
/// its views stand as many as they do in play.
const FRAMES_WARMING: usize = 40;

/// Whole frames run idle, then crowded, in each of [`FRAME_BLOCKS`].
const FRAMES_EACH: usize = 24;

/// The blocks of idle and crowded whole frames, in turn.
const FRAME_BLOCKS: usize = 2;

/// Whole frames at the start of each block not told, the threads settling
/// to the processors' load.
const FRAMES_SETTLING: usize = 2;

/// The first record of a material's third table, the one a whole frame's
/// draws fill anew.
const FRESH_FROM: u32 = 16;

/// The records of a material's third table.
const FRESH_RECORDS: u32 = 4;

/// The bytes between the views of per-draw memory the whole frames make,
/// one a draw, over the ring of per-draw memory.
const PER_DRAW_BYTES: u64 = 256;

/// The bytes of the ring of per-draw memory: 64 MiB, which comes round
/// after 32 frames of 8,000 draws.
const PER_DRAW_RING: u64 = 64 << 20;

/// Where the ring of per-draw memory may lie: below 2^40, as the game's
/// memory does, so a placed view of it is named by a record of its address
/// as the game's are.
const PER_DRAW_PLACEMENT: ravana_sys::vm::Placement = ravana_sys::vm::Placement {
    lowest: 0x20_0000_0000,
    highest: (1 << 40) - 1,
    alignment: 64 << 10,
    top_down: false,
};

/// The ring of per-draw memory the whole frames view: its start, below
/// 2^40, the buffer objects over it, by address, and whether its memory is
/// its own.
#[derive(Debug)]
struct PerDraw {
    /// Its start.
    start: u64,
    /// The buffer objects over it, one a [`PIECE`].
    objects: Vec<usize>,
    /// Whether it took its memory itself, rather than the fed scene's.
    own: bool,
}

impl PerDraw {
    /// The ring: in the fed heap where the scene laid it there
    /// ([`FED_RING`]), else written-watched title memory below 2^40, with a
    /// buffer object over each [`PIECE`] of it; none where Windows gives no
    /// memory there.
    fn made() -> Option<Self> {
        let bytes = usize::try_from(PER_DRAW_RING).ok()?;
        let fed = FED_RING.load(Ordering::Relaxed);
        let start = if fed == 0 {
            let start =
                ravana_sys::vm::allocate(None, bytes, 0x20_3000, 0x04, PER_DRAW_PLACEMENT).ok()?;
            u64::try_from(start).ok()?
        } else {
            fed
        };
        let objects = (0..PER_DRAW_RING / PIECE)
            .map(|piece| {
                object_at(start + piece * PIECE, &buffer_description(false)).expose_provenance()
            })
            .collect();
        Some(Self {
            start,
            objects,
            own: fed == 0,
        })
    }

    /// Lets the objects go, and the memory where it is its own.
    fn release(self) {
        for object in self.objects {
            assert_eq!(
                unsafe { release::<Resource>(std::ptr::with_exposed_provenance_mut(object)) },
                0
            );
        }
        if self.own {
            let start = usize::try_from(self.start).unwrap_or(0);
            assert!(unsafe { ravana_sys::vm::free(start, 0, 0x8000) }.is_ok());
        }
    }
}

/// The words each thread crowding the fast cores streams through: 4 MiB,
/// so the crowd together holds more than the processor's last cache.
const CROWD_WORDS: usize = 1 << 19;

/// The words a crowding thread streaming memory goes through between
/// counts.
const CROWD_BLOCK: usize = 1 << 13;

/// The steps a crowding thread computing takes between counts.
const CROWD_STEPS: u64 = 64_000;

/// The rest after each whole frame is applied, the threads applying list
/// calls idle, in which the crowd's work is counted alone.
const FRAME_REST: Duration = Duration::from_millis(3);

/// Threads at below normal standing for the game's own there, as many as
/// the game's threads that ask for idle priority and are run at below
/// normal.
const PROBES: usize = 6;

/// How often each of [`PROBES`] wakes.
const PROBE_EVERY: Duration = Duration::from_millis(2);

/// The work each does at each wake.
const PROBE_WORK: Duration = Duration::from_micros(200);

/// How a dispatch is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// `Dispatch(1, 1, 1)`.
    Direct,
    /// `ExecuteIndirect` of one record of one group, with no count.
    Indirect,
    /// `DrawInstanced(3, 1, 0, 0)` into a render target.
    Draw,
    /// `ExecuteIndirect` of one draw record of three vertices, with no
    /// count.
    DrawIndirect,
}

impl Way {
    /// Whether it draws, binding the graphics root arguments.
    const fn draws(self) -> bool {
        matches!(self, Self::Draw | Self::DrawIndirect)
    }
}

/// The frames a bench runs: the binds bench's materials, or the game's
/// shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// 64 materials, low ones picked more often, four frames.
    Bench,
    /// [`GAME_MATERIALS`] materials picked evenly, [`GAME_FRAMES`] frames,
    /// the entry [`FRESH_ENTRY`] of each call made anew.
    Game,
    /// The game's shape, its whole frames' tables as the busy streets'
    /// are: the game's heap of [`STREETS_SLOTS`], two tables of each draw
    /// filled anew in a ring over most of the mirrored slots, each with a
    /// view of the draw's own memory, and the materials' records laid for
    /// good [`STREETS_APART`] slots apart past it.
    Streets,
}

/// What each thread's dispatches run with: the title pipeline, the
/// signature and buffer of the indirect ones, and the ring of `scene`.
#[derive(Clone, Copy)]
struct Calls<'a> {
    /// The scene the tables are filled from and into.
    scene: &'a Scene,
    /// The title pipeline, by address.
    pipeline: usize,
    /// The command signature of one dispatch, by address.
    signature: usize,
    /// The buffer holding the record of one group, by address.
    arguments: usize,
    /// The frames' shape.
    shape: Shape,
    /// The title pipeline drawing into one target, by address.
    painter: usize,
    /// The command signature of one draw, by address.
    draw_signature: usize,
    /// The render target slot the draws draw into, by address.
    target: usize,
}

/// What a thread's frames took: the time inside the title's calls, each
/// frame, and the processor time the thread had over all of them, in
/// units of 100 nanoseconds, beside their wall time.
type Spent = (Vec<Duration>, u64, Duration);

/// The materials of a game-shaped frame of part `part`: runs of one to six
/// calls of one material, the materials picked evenly.
fn game_materials(part: usize) -> Vec<u32> {
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15 ^ u64::try_from(part).unwrap_or(0);
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut picked = Vec::with_capacity(DISPATCHES);
    while picked.len() < DISPATCHES {
        let run = 1 + next() % 6;
        let material = u32::try_from(next() % u64::from(GAME_MATERIALS)).unwrap_or(0);
        for _ in 0..run {
            picked.push(material);
        }
    }
    picked.truncate(DISPATCHES);
    picked
}

/// The first title slot of the ring of the game-shaped scene where each
/// material's first two tables lie for good, past the slots the calls'
/// tables are filled into.
const PERSISTENT: u32 = RING;

/// The first title slot of the records of `material`'s first two tables
/// laid for good: one material's after another past the ring in the game's
/// shape, [`STREETS_APART`] slots apart past the busy streets' ring.
const fn persistent_slot(material: u32, streets: bool) -> u32 {
    if streets {
        STREETS_RING + material * STREETS_APART
    } else {
        PERSISTENT + material * 16
    }
}

/// The handles of the three tables call `numbered` of `material` reads, of
/// part `part` of `parts` of the ring's slots `span`: in the binds bench's
/// shape all three filled anew in the ring; in the game's, the first two
/// where the material's lie for good, as the game binds a material's own
/// tables again, and the third filled anew with its entry [`FRESH_ENTRY`]
/// a view made anew.
fn game_tables(
    calls: Calls<'_>,
    (part, parts, span): (usize, usize, Span),
    numbered: usize,
    material: u32,
) -> [u64; 3] {
    let mut tables = fill(calls.scene, (part, parts, span), numbered, material);
    if calls.shape != Shape::Bench {
        made_anew(calls.scene, tables, numbered * 7 + part * 131);
        let ring = heap_at(calls.scene.ring);
        let laid = persistent_slot(material, calls.shape == Shape::Streets);
        for (table, offset) in [(0, 0), (1, 8)] {
            tables[table] = ring.handle(laid + offset).map_or(0, |handle| handle as u64);
        }
    }
    tables
}

/// Copies every material's first two tables, sixteen records, from the
/// records of `scene` into its ring where [`persistent_slot`] lays them,
/// as `streets` says, where the game-shaped calls read them for good.
fn lay_persistent(scene: &Scene, streets: bool) {
    let records = heap_at(scene.records);
    let ring = heap_at(scene.ring);
    for material in 0..GAME_MATERIALS {
        let destination = ring.handle(persistent_slot(material, streets)).unwrap_or(0);
        let source = records.handle(material * RECORDS).unwrap_or(0);
        unsafe { simple(std::ptr::null_mut(), 16, destination, source, 0) };
    }
}

/// Makes the view of entry [`FRESH_ENTRY`] of the tables `tables` filled
/// in `scene`'s ring anew, a raw view of one of its buffers picked by
/// `turn`, as the title makes a view of a draw's own memory.
fn made_anew(scene: &Scene, tables: [u64; 3], turn: usize) {
    let ring = heap_at(scene.ring);
    let Some(first) = usize::try_from(tables[2])
        .ok()
        .and_then(|handle| ring.slot(handle))
    else {
        return;
    };
    let Some(handle) = ring.handle(first + FRESH_ENTRY - 16) else {
        return;
    };
    let object = scene.objects[turn % scene.buffers.len()];
    let words = raw_words(false);
    unsafe {
        shader_resource(
            std::ptr::null_mut(),
            std::ptr::with_exposed_provenance_mut(object),
            &raw const words,
            handle,
        );
    }
}

/// A title allocator and a direct list made with it, by address.
fn title_list() -> (*mut c_void, *mut c_void) {
    let mut allocator = std::ptr::null_mut();
    let id = ID3D12CommandAllocator::IID;
    let made =
        unsafe { create_allocator(std::ptr::null_mut(), 0, &raw const id, &raw mut allocator) };
    assert_eq!(made, S_OK);
    let mut list = std::ptr::null_mut();
    let id = ID3D12GraphicsCommandList::IID;
    let made = unsafe {
        create_list(
            std::ptr::null_mut(),
            0,
            0,
            allocator,
            std::ptr::null_mut(),
            &raw const id,
            &raw mut list,
        )
    };
    assert_eq!(made, S_OK);
    (allocator, list)
}

/// Starts `list` of `allocator` again for calls of `way`: the ring of
/// `calls`' scene its view heap, and its pipeline, with the render target
/// for draws.
fn start_list((allocator, list): (*mut c_void, *mut c_void), calls: Calls<'_>, way: Way) {
    let place = std::ptr::with_exposed_provenance_mut::<c_void>;
    let ring = place(calls.scene.ring);
    assert_eq!(
        unsafe { reset(list, allocator, std::ptr::null_mut()) },
        S_OK
    );
    unsafe { crate::list::record::set_heaps(list, 1, &raw const ring) };
    if !way.draws() {
        unsafe { crate::list::state::set_pipeline(list, place(calls.pipeline)) };
        return;
    }
    let target = calls.target;
    unsafe { crate::list::state::set_pipeline(list, place(calls.painter)) };
    unsafe {
        crate::list::state::set_render_targets(list, 1, &raw const target, 0, std::ptr::null());
    }
}

/// The calls binding what a dispatch or draw of `material` reads on
/// `list`, its constants holding `index`, the tables at `tables`: for a
/// draw the graphics forms, else the compute forms.
fn bind_calls(
    list: *mut c_void,
    calls: Calls<'_>,
    way: Way,
    (index, material, tables): (u32, u32, [u64; 3]),
) {
    bind_constants(list, way, (index, material));
    for (slot, handle) in (2..).zip(tables) {
        bind_table(list, way, (slot, handle));
    }
    bind_views(list, calls, way, material);
}

/// The call binding the constants of a call of `material` on `list`,
/// holding `index`: the graphics form for a draw, else the compute form.
fn bind_constants(list: *mut c_void, way: Way, (index, material): (u32, u32)) {
    let constants = [index, index ^ 0x55, material, 0];
    if way.draws() {
        unsafe { crate::list::state::set_graphics_constants(list, 0, 4, constants.as_ptr(), 0) };
    } else {
        unsafe { crate::list::state::set_compute_constants(list, 0, 4, constants.as_ptr(), 0) };
    }
}

/// The call binding the table at `handle` to root slot `slot` on `list`:
/// the graphics form for a draw, else the compute form.
fn bind_table(list: *mut c_void, way: Way, (slot, handle): (u32, u64)) {
    if way.draws() {
        unsafe { crate::list::state::set_graphics_table(list, slot, handle) };
    } else {
        unsafe { crate::list::state::set_compute_table(list, slot, handle) };
    }
}

/// The calls binding the root views of a call of `material` on `list`: two
/// of its buffers and the buffer it writes, the graphics forms for a draw,
/// else the compute forms.
fn bind_views(list: *mut c_void, calls: Calls<'_>, way: Way, material: u32) {
    let buffers = &calls.scene.buffers;
    let buffer = |index: u32| buffers[usize::try_from(index).unwrap_or(0) % buffers.len()];
    let written =
        calls.scene.written[usize::try_from(material).unwrap_or(0) % calls.scene.written.len()];
    let views = [buffer(material) + 512, buffer(material + 1), written];
    for (slot, address) in (5..).zip(views) {
        if way.draws() {
            unsafe { crate::list::state::set_graphics_view(list, slot, address) };
        } else {
            unsafe { crate::list::state::set_compute_view(list, slot, address) };
        }
    }
}

/// The dispatch or draw itself on `list`, called `way`.
fn run_call(list: *mut c_void, calls: Calls<'_>, way: Way) {
    let place = std::ptr::with_exposed_provenance_mut::<c_void>;
    let indirect = |signature: usize, at: u64| unsafe {
        crate::draw::run::execute_indirect(
            list,
            place(signature),
            1,
            place(calls.arguments),
            at,
            std::ptr::null_mut(),
            0,
        );
    };
    match way {
        Way::Direct => unsafe { crate::draw::run::dispatch(list, 1, 1, 1) },
        Way::Indirect => indirect(calls.signature, RECORD_AT),
        Way::Draw => unsafe { crate::draw::run::draw_instanced(list, 3, 1, 0, 0) },
        Way::DrawIndirect => indirect(calls.draw_signature, DRAW_RECORD_AT),
    }
}

/// Runs the frames of `calls`' shape, [`DISPATCHES`] dispatches called
/// `way` each, on a list of this thread's own, part `part` of `parts` of
/// the ring's slots `span`, binding with `ways`.
fn run_part(
    calls: Calls<'_>,
    (way, ways): (Way, Ways),
    (part, parts, span): (usize, usize, Span),
) -> Spent {
    ways.take();
    let clock = ravana_sys::cpu::ThreadClock::current().ok();
    let before = clock.as_ref().and_then(ravana_sys::cpu::ThreadClock::spent);
    let whole = Instant::now();
    let (mut picked, count) = match calls.shape {
        Shape::Bench => (materials(), FRAMES),
        Shape::Game | Shape::Streets => (game_materials(part), GAME_FRAMES),
    };
    let turn = part * 97 % picked.len();
    picked.rotate_left(turn);
    picked.truncate(DISPATCHES);
    let (allocator, list) = title_list();
    let mut frames = Vec::with_capacity(count);
    for frame in 0..count {
        let mut spent = Duration::ZERO;
        for (call, &material) in picked.iter().enumerate() {
            if call % PER_LIST == 0 {
                if call > 0 {
                    assert_eq!(unsafe { close(list) }, S_OK);
                }
                start_list((allocator, list), calls, way);
            }
            let numbered = frame * DISPATCHES + call;
            let tables = game_tables(calls, (part, parts, span), numbered, material);
            let index = u32::try_from(call).unwrap_or(0);
            let began = Instant::now();
            bind_calls(list, calls, way, (index, material, tables));
            run_call(list, calls, way);
            spent += began.elapsed();
        }
        assert_eq!(unsafe { close(list) }, S_OK);
        frames.push(spent);
    }
    assert_eq!(
        unsafe { reset(list, allocator, std::ptr::null_mut()) },
        S_OK
    );
    assert_eq!(unsafe { close(list) }, S_OK);
    assert_eq!(unsafe { release::<List>(list) }, 0);
    assert_eq!(unsafe { release::<Allocator>(allocator) }, 0);
    let after = clock.as_ref().and_then(ravana_sys::cpu::ThreadClock::spent);
    let processor = after
        .zip(before)
        .map_or(0, |(after, before)| after.saturating_sub(before));
    Ways::NONE.take();
    (frames, processor, whole.elapsed())
}

/// Writes down the frames of `calls`' shape, [`DISPATCHES`] dispatches
/// called `way` each, on a list of this thread's own, part `part` of
/// `parts` of the ring's slots `span`, for the threads applying list calls
/// to apply: each list of [`PER_LIST`] closed and waited for before it
/// starts again, as a reset drops what no submission named.
fn write_part(calls: Calls<'_>, way: Way, (part, parts, span): (usize, usize, Span)) {
    let (mut picked, count) = match calls.shape {
        Shape::Bench => (materials(), FRAMES),
        Shape::Game | Shape::Streets => (game_materials(part), GAME_FRAMES),
    };
    let turn = part * 97 % picked.len();
    picked.rotate_left(turn);
    picked.truncate(DISPATCHES);
    let (allocator, list) = title_list();
    for frame in 0..count {
        for (call, &material) in picked.iter().enumerate() {
            if call % PER_LIST == 0 {
                if call > 0 {
                    assert_eq!(unsafe { close(list) }, S_OK);
                    unsafe { crate::list::thin::settle(list) };
                }
                start_list((allocator, list), calls, way);
            }
            let numbered = frame * DISPATCHES + call;
            let tables = game_tables(calls, (part, parts, span), numbered, material);
            let index = u32::try_from(call).unwrap_or(0);
            bind_calls(list, calls, way, (index, material, tables));
            run_call(list, calls, way);
        }
        assert_eq!(unsafe { close(list) }, S_OK);
        unsafe { crate::list::thin::settle(list) };
    }
    assert_eq!(
        unsafe { reset(list, allocator, std::ptr::null_mut()) },
        S_OK
    );
    assert_eq!(unsafe { close(list) }, S_OK);
    unsafe { crate::list::thin::settle(list) };
    assert_eq!(unsafe { release::<List>(list) }, 0);
    assert_eq!(unsafe { release::<Allocator>(allocator) }, 0);
}

/// `part` of `whole` in hundredths.
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's microseconds are far below 2^52"
)]
fn share(part: u64, whole: u64) -> f64 {
    part as f64 * 100.0 / whole.max(1) as f64
}

/// Writes down `way` on [`THREADS`] threads at once, each over its own part
/// of the ring, for the threads applying list calls to apply binding with
/// `ways`, and tells the microseconds those threads spent applying a
/// dispatch with its calls.
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn bench_written(calls: Calls<'_>, (way, ways): (Way, Ways)) {
    crate::list::thin::on_every_thread(move || ways.take());
    let _ = crate::list::thin::take_applied();
    let _ = crate::list::thin::take_processor_ms();
    let _ = crate::list::thin::take_by_core();
    let _ = crate::draw::lists::take_had();
    let _ = crate::draw::run::told_run_parts();
    let span = (0, RING);
    let began = Instant::now();
    std::thread::scope(|scope| {
        let writing: Vec<_> = (0..THREADS)
            .map(|part| scope.spawn(move || write_part(calls, way, (part, THREADS, span))))
            .collect();
        for thread in writing {
            thread.join().unwrap();
        }
    });
    let wall = began.elapsed();
    let (applied, micros) = crate::list::thin::take_applied();
    let processor = crate::list::thin::take_processor_ms();
    let [fast, slow, _] = crate::list::thin::take_by_core();
    let had = crate::draw::lists::take_had();
    crate::list::thin::on_every_thread(|| Ways::NONE.take());
    let count = match calls.shape {
        Shape::Bench => FRAMES,
        Shape::Game | Shape::Streets => GAME_FRAMES,
    };
    let dispatches = u32::try_from(DISPATCHES * THREADS * count).unwrap_or(u32::MAX);
    #[expect(
        clippy::cast_precision_loss,
        reason = "a bench's counts are far below 2^52"
    )]
    let (per, micros) = (micros as f64 / f64::from(dispatches), micros as f64);
    println!(
        "written down, {:?} frames, {way:?} from {THREADS} threads, {}: the list threads spent {per:.2} us a call with the calls binding it ({applied} calls applied), {:.0} ms applying, {processor:.0} ms on a processor, of the applying {:.0}% on efficiency cores, {:.0} ms in all",
        calls.shape,
        ways.told(),
        micros / 1e3,
        share(slow, fast + slow),
        wall.as_secs_f64() * 1e3
    );
    println!(
        "tables read through lists, written down: at their place {}, by their records {}, made {}",
        had[crate::draw::lists::Had::AtPlace as usize],
        had[crate::draw::lists::Had::ByRecords as usize],
        had[crate::draw::lists::Had::Made as usize],
    );
    if crate::list::thin::costs_on() {
        println!(
            "parts, written down, {way:?}: {}",
            crate::draw::run::told_run_parts()
        );
    }
}

/// The microseconds a dispatch took with the calls before it, each frame,
/// over the threads' `spent`, and the share of the threads' wall time they
/// had a processor.
fn told(spent: &[Spent]) -> (Vec<f64>, f64) {
    let dispatches = f64::from(u32::try_from(DISPATCHES * spent.len()).unwrap_or(u32::MAX));
    let count = spent.first().map_or(0, |(frames, _, _)| frames.len());
    let frames = (0..count)
        .map(|frame| {
            let took: Duration = spent.iter().map(|(frames, _, _)| frames[frame]).sum();
            took.as_secs_f64() * 1e6 / dispatches
        })
        .collect();
    let processor: u64 = spent.iter().map(|&(_, processor, _)| processor).sum();
    let wall: Duration = spent.iter().map(|&(_, _, wall)| wall).sum();
    #[expect(
        clippy::cast_precision_loss,
        reason = "a bench's processor time is far below 2^52"
    )]
    let share = processor as f64 * 1e-7 / wall.as_secs_f64().max(1e-9);
    (frames, share)
}

/// Runs `way` on `threads` threads at once, each over its own part of the
/// ring, and tells what a dispatch took, with the parts of running it when
/// `RAVANA_THIN_COSTS=1`.
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn bench(calls: Calls<'_>, (way, ways): (Way, Ways), (threads, pressed): (usize, bool)) {
    let _ = crate::draw::run::told_run_parts();
    let span = (0, RING);
    let stop = AtomicBool::new(false);
    let spent: Vec<Spent> = std::thread::scope(|scope| {
        let stop = &stop;
        let pressing: Vec<_> = (0..if pressed { PRESSING } else { 0 })
            .map(|_| scope.spawn(move || press(stop)))
            .collect();
        let running: Vec<_> = (0..threads)
            .map(|part| {
                scope.spawn(move || {
                    ravana_watch::place_helper();
                    run_part(calls, (way, ways), (part, threads, span))
                })
            })
            .collect();
        let spent = running
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        stop.store(true, Ordering::Relaxed);
        for thread in pressing {
            thread.join().unwrap();
        }
        spent
    });
    let (frames, share) = told(&spent);
    let shown: Vec<String> = frames.iter().map(|us| format!("{us:.2}")).collect();
    let form = calls.shape;
    let beside = if pressed { ", memory pressed" } else { "" };
    println!(
        "calls, {form:?} frames{beside}, {way:?} on {threads} threads, {}: {} us a call with the calls binding it, frame by frame; the threads on a processor {:.0}% of their time",
        ways.told(),
        shown.join(" "),
        share * 100.0
    );
    if crate::list::thin::costs_on() {
        println!(
            "parts, {form:?} frames{beside}, {way:?} on {threads} threads, {}: {}",
            ways.told(),
            crate::draw::run::told_run_parts()
        );
    }
}

/// Streams through memory of its own, a write to every line, until `stop`.
fn press(stop: &AtomicBool) {
    let mut memory = vec![0_u64; PRESSED_WORDS];
    let mut round = 0_u64;
    while !stop.load(Ordering::Relaxed) {
        for line in memory.chunks_mut(8) {
            line[0] = line[0].wrapping_add(round);
        }
        round += 1;
    }
    std::hint::black_box(&memory);
}

/// The layout of the tables a whole frame's draws fill anew, as the game's
/// runtime gives a fill's layout: their slot count at byte 8.
static FRESH_LAYOUT: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0];

/// The layout of the first table each draw fills anew in the busy streets,
/// [`STREETS_FIRST`] slots.
static FIRST_LAYOUT: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0];

/// Views per-draw memory for view `drawn` of the run as the game views a
/// draw's own memory, the next [`PER_DRAW_BYTES`] of the ring of per-draw
/// memory from `ring_start`: a placed raw view of 16 words written into
/// slot `slot` of the writer's heap `staging`, which no list reads, then
/// copied to `destination`, an entry of a table filled in the ring, as the
/// game's runtime fills a table with the views made for it.
fn placed_anew(ring_start: u64, (staging, slot): (usize, u32), destination: usize, drawn: usize) {
    let Some(handle) = heap_at(staging).handle(slot) else {
        return;
    };
    let offset = u64::try_from(drawn).unwrap_or(0) * PER_DRAW_BYTES % PER_DRAW_RING;
    let address = ring_start + offset;
    let mut resource = [0_u32; 14];
    resource[0] = 1;
    resource[4] = 64;
    let mut view = [0_u32; 16];
    view[..10].copy_from_slice(&[39, 1, 0x1688, 0, 0, 0, 16, 0, 1, 0]);
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap_or(0);
    view[11] = u32::try_from(address >> 32).unwrap_or(0);
    unsafe {
        placed_resource(
            std::ptr::null_mut(),
            &raw const resource,
            &raw const view,
            handle,
        );
    }
    if destination != 0 {
        unsafe { simple(std::ptr::null_mut(), 1, destination, handle, 0) };
    }
}

/// The number among the whole frames' draws of draw `numbered` of writer
/// `part` of `parts`, counted over every writer's.
const fn drawn_of(numbered: usize, (part, parts): (usize, usize)) -> usize {
    (numbered / FRAME_DRAWS * parts + part) * FRAME_DRAWS + numbered % FRAME_DRAWS
}

/// Fills a table anew for a draw as the game's runtime does: `count`
/// records of material `material` from its record `from` copied into the
/// ring's slot `slot`, its entry `entry` then a view of the draw's own
/// memory made in slot `staged` of the writer's heap ([`placed_anew`]),
/// view `drawn` of the run, and the fill noted with `layout` before the
/// bind takes it: the table's handle.
fn fill_anew(
    (calls, writer): (Calls<'_>, &Writer),
    (slot, material): (u32, u32),
    (from, count, entry): (u32, u32, u32),
    (staged, drawn, layout): (u32, usize, &'static [u8; 16]),
) -> u64 {
    let records = heap_at(calls.scene.records);
    let ring = heap_at(calls.scene.ring);
    let destination = ring.handle(slot).unwrap_or(0);
    let source = records.handle(material * RECORDS + from).unwrap_or(0);
    unsafe { simple(std::ptr::null_mut(), count, destination, source, 0) };
    let viewed = ring.handle(slot + entry).unwrap_or(0);
    placed_anew(writer.per_draw, (writer.staging, staged), viewed, drawn);
    crate::descriptor::fills::filled(
        destination as u64,
        layout.as_ptr().expose_provenance() as u64,
    );
    destination as u64
}

/// The handles of the three tables call `numbered` of `material` reads in
/// a whole frame, written down by writer `part` of `parts` over the ring's
/// slots `span`: the first two where the material's lie for good, the
/// third filled anew with its entry [`FRESH_ENTRY`] a view of per-draw
/// memory made anew in the writer's heap ([`fill_anew`]), the fill noted
/// as the game's runtime notes it before the bind. Only the third is
/// filled, so a whole frame's fills fit the writer's part of the ring
/// before it wraps.
fn frame_tables(
    (calls, writer): (Calls<'_>, &Writer),
    (part, parts, span): (usize, usize, Span),
    numbered: usize,
    material: u32,
) -> [u64; 3] {
    let ring = heap_at(calls.scene.ring);
    let room = usize::try_from(span.1).unwrap_or(0) / parts;
    let each = usize::try_from(FRESH_RECORDS).unwrap_or(1);
    let from = usize::try_from(span.0).unwrap_or(0);
    let place = from + part * room + numbered % (room / each) * each;
    let staged = u32::try_from(numbered % FRAME_DRAWS).unwrap_or(0);
    let third = fill_anew(
        (calls, writer),
        (u32::try_from(place).unwrap_or(0), material),
        (FRESH_FROM, FRESH_RECORDS, FRESH_ENTRY - FRESH_FROM),
        (staged, drawn_of(numbered, (part, parts)), &FRESH_LAYOUT),
    );
    let laid = persistent_slot(material, false);
    let at = |offset: u32| ring.handle(laid + offset).map_or(0, |handle| handle as u64);
    [at(0), at(8), third]
}

/// Writes down the binds of call `numbered` of `material` in the busy
/// streets on `list`, writer `part` of `parts` over the ring's slots
/// `span`, its constants holding `index`, as the game binds a draw's
/// tables, each filled just before its bind: the first filled anew from
/// the material's first [`STREETS_FIRST`] records with its entry
/// [`STREETS_ENTRY`] a view of the draw's own memory; the second where the
/// material's lie for good; the third filled anew as [`frame_tables`]
/// fills it; then its root views.
fn street_binds(
    list: *mut c_void,
    (calls, writer): (Calls<'_>, &Writer),
    (part, parts, span): (usize, usize, Span),
    (numbered, index, material): (usize, u32, u32),
) {
    let ring = heap_at(calls.scene.ring);
    let room = usize::try_from(span.1).unwrap_or(0) / parts;
    let each = usize::try_from(STREETS_FIRST + FRESH_RECORDS).unwrap_or(1);
    let from = usize::try_from(span.0).unwrap_or(0);
    let place = from + part * room + numbered % (room / each) * each;
    let first = u32::try_from(place).unwrap_or(0);
    let drawn = 2 * drawn_of(numbered, (part, parts));
    let staged = 2 * u32::try_from(numbered % FRAME_DRAWS).unwrap_or(0);
    let way = Way::DrawIndirect;
    bind_constants(list, way, (index, material));
    let filled = fill_anew(
        (calls, writer),
        (first, material),
        (0, STREETS_FIRST, STREETS_ENTRY),
        (staged, drawn, &FIRST_LAYOUT),
    );
    bind_table(list, way, (2, filled));
    let laid = ring
        .handle(persistent_slot(material, true) + 8)
        .map_or(0, |handle| handle as u64);
    bind_table(list, way, (3, laid));
    let filled = fill_anew(
        (calls, writer),
        (first + STREETS_FIRST, material),
        (FRESH_FROM, FRESH_RECORDS, FRESH_ENTRY - FRESH_FROM),
        (staged + 1, drawn + 1, &FRESH_LAYOUT),
    );
    bind_table(list, way, (4, filled));
    bind_views(list, calls, way, material);
}

/// A thread writing whole frames down: its lists, each its allocator and
/// itself by address, the materials its draws take in turn, and the heap
/// no list reads it views each draw's memory in, by address.
#[derive(Debug)]
struct Writer {
    /// Its lists.
    lists: Vec<(usize, usize)>,
    /// The materials its draws take in turn.
    picked: Vec<u32>,
    /// The heap it views each draw's memory in, two slots a draw.
    staging: usize,
    /// The start of the ring of per-draw memory its draws view.
    per_draw: u64,
}

/// Writes down `writer`'s share of whole frame `frame`, writer `part` of
/// `parts` over the ring's slots `span`: [`FRAME_DRAWS`] indirect draws of
/// its materials in turn over its lists, each list started again, given
/// [`LIST_DRAWS`] draws and closed, so its calls go to the threads, each
/// draw's tables filled and bound as the frames' shape says; the writer's
/// thread takes the ways the game binds with as the threads applying its
/// calls do, and views of placed buffers are made at its calls as
/// `RAVANA_VIEWS_AHEAD` says, on the views' own thread as
/// `RAVANA_VIEWS_APART` says.
fn write_frame_part(
    calls: Calls<'_>,
    writer: &Writer,
    (part, parts, span): (usize, usize, Span),
    frame: usize,
) {
    Ways::GAME.take();
    crate::descriptor::staged::ahead::TESTED.set(crate::descriptor::staged::ahead::switched());
    crate::descriptor::staged::ahead::apart::TESTED
        .set(crate::descriptor::staged::ahead::apart::switched());
    let place = std::ptr::with_exposed_provenance_mut::<c_void>;
    let picked = &writer.picked;
    for (number, &(allocator, list)) in writer.lists.iter().enumerate() {
        let list = place(list);
        start_list((place(allocator), list), calls, Way::DrawIndirect);
        for draw in 0..LIST_DRAWS {
            let call = number * LIST_DRAWS + draw;
            let numbered = frame * FRAME_DRAWS + call;
            let material = picked[numbered % picked.len()];
            let index = u32::try_from(call).unwrap_or(0);
            if calls.shape == Shape::Streets {
                street_binds(
                    list,
                    (calls, writer),
                    (part, parts, span),
                    (numbered, index, material),
                );
            } else {
                let tables = frame_tables((calls, writer), (part, parts, span), numbered, material);
                bind_calls(list, calls, Way::DrawIndirect, (index, material, tables));
            }
            run_call(list, calls, Way::DrawIndirect);
        }
        assert_eq!(unsafe { close(list) }, S_OK);
    }
}

/// Threads at below normal with no wake boosts, as the game's own run
/// there, its streaming among them: each wakes every [`PROBE_EVERY`] for
/// [`PROBE_WORK`] of work and notes how late it woke while the threads
/// applying list calls apply a whole frame.
#[derive(Debug, Default)]
struct Probes {
    /// Set to end them.
    stop: AtomicBool,
    /// The load of the frame being applied now, its place in
    /// [`Load::ALL`] after 1; 0 for none.
    window: AtomicUsize,
    /// The microseconds each wake came late, by the load of the frame.
    late: [Mutex<Vec<u64>>; LOADS],
}

/// How the fast cores are kept busy in a block of whole frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Load {
    /// Not at all.
    Idle,
    /// By threads at normal priority streaming through memory of their
    /// own.
    Streaming,
    /// By threads at normal priority computing in their registers alone.
    Computing,
}

/// The loads the blocks of whole frames run with.
const LOADS: usize = 3;

impl Load {
    /// Every load, in the order the blocks run them.
    const ALL: [Self; LOADS] = [Self::Idle, Self::Streaming, Self::Computing];

    /// What the bench's lines call it.
    const fn told(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Streaming => "fast cores crowded, streaming memory",
            Self::Computing => "fast cores crowded, computing",
        }
    }

    /// What its crowd counts as it works.
    const fn unit(self) -> &'static str {
        match self {
            Self::Idle => "nothing",
            Self::Streaming => "lines of memory",
            Self::Computing => "thousand steps",
        }
    }
}

/// One of the probes' threads, until they are stopped, at full speed as
/// the threads of the game in front are run.
fn probe(probes: &Probes) {
    let _ = ravana_sys::cpu::set_current_thread_level(-1);
    let _ = ravana_sys::cpu::set_boosts_of(ravana_sys::cpu::current_thread_id(), false);
    let _ = ravana_sys::cpu::set_current_thread_eco(false);
    let mut due = Instant::now();
    while !probes.stop.load(Ordering::Relaxed) {
        due += PROBE_EVERY;
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        let woke = Instant::now();
        let window = probes.window.load(Ordering::Relaxed);
        if let Some(late) = window.checked_sub(1).and_then(|at| probes.late.get(at)) {
            let micros = woke.saturating_duration_since(due).as_micros();
            late.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(u64::try_from(micros).unwrap_or(u64::MAX));
        }
        while woke.elapsed() < PROBE_WORK {
            std::hint::spin_loop();
        }
        due = due.max(woke);
    }
}

/// Threads standing for the game's own on the fast cores: one at normal
/// priority kept to each of the sets the game's threads keep to, each
/// working as its load says until stopped and counting its work.
#[derive(Debug, Default)]
struct Crowd {
    /// Set to end them.
    stop: AtomicBool,
    /// The work done so far, all of them, in its load's unit.
    work: AtomicU64,
}

/// One of the crowd's threads, kept to `sets` at full speed, as the
/// threads of the game in front are run, until the crowd is stopped:
/// streaming through [`CROWD_WORDS`] of memory of its own, a write to each
/// line, or computing [`CROWD_STEPS`] steps of a random sequence in its
/// registers at a time, as `load` says.
fn crowding(crowd: &Crowd, sets: &[u32], load: Load) {
    let _ = ravana_sys::cpu::set_current_thread_level(0);
    let _ = ravana_sys::cpu::keep_current_thread_on(sets);
    let _ = ravana_sys::cpu::set_current_thread_eco(false);
    if load == Load::Computing {
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64 ^ u64::from(ravana_sys::cpu::current_thread_id());
        while !crowd.stop.load(Ordering::Relaxed) {
            for _ in 0..CROWD_STEPS {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
            }
            crowd.work.fetch_add(CROWD_STEPS / 1_000, Ordering::Relaxed);
        }
        std::hint::black_box(seed);
        return;
    }
    let mut memory = vec![0_u64; CROWD_WORDS];
    let mut round = 0_u64;
    while !crowd.stop.load(Ordering::Relaxed) {
        for block in memory.chunks_mut(CROWD_BLOCK) {
            for line in block.chunks_mut(8) {
                line[0] = line[0].wrapping_add(round);
            }
            let lines = u64::try_from(block.len() / 8).unwrap_or(0);
            crowd.work.fetch_add(lines, Ordering::Relaxed);
        }
        round += 1;
    }
    std::hint::black_box(&memory);
}

/// What a whole frame took the threads applying list calls once let go.
#[derive(Debug, Clone, Copy, Default)]
struct FrameSpent {
    /// The wall time until every list was applied.
    wall: Duration,
    /// The microseconds applying, the holds' own left out.
    micros: u64,
    /// The threads' processor time, in milliseconds.
    processor: f64,
    /// The microseconds applying on a thread that began on a performance
    /// core, and on an efficiency core.
    by_core: [u64; 2],
    /// The work the crowd did meanwhile.
    work: u64,
    /// The rest after the lists were applied, with the threads applying
    /// them idle, and the work the crowd did in it.
    rest: (Duration, u64),
    /// The time the writers took to write the frame down, the threads
    /// applying list calls held.
    writing: Duration,
    /// The writers' microseconds inside list calls and making views at
    /// their binds and writes, each one in 16 timed.
    inside: [u64; 2],
}

/// Runs whole frame `frame` of `writers`: the threads applying list calls
/// held while each writer writes its share down on a thread of its own,
/// then let go, and what the threads took until every list was applied,
/// the probes and `crowd` counting for `window`; then a rest of
/// [`FRAME_REST`] with the threads idle, the crowd's work in it counted.
fn whole_frame(
    calls: Calls<'_>,
    writers: &[Writer],
    frame: usize,
    (probes, crowd, window): (&Probes, &Crowd, usize),
) -> FrameSpent {
    let _ = crate::list::thin::take_processor_ms();
    let hold = crate::list::thin::hold_every_thread();
    let ring = if calls.shape == Shape::Streets {
        STREETS_RING
    } else {
        RING
    };
    let (parts, span) = (writers.len(), (0, ring));
    let before = ravana_core::held::read();
    let writing = Instant::now();
    std::thread::scope(|scope| {
        for (part, writer) in writers.iter().enumerate() {
            scope.spawn(move || {
                ravana_watch::place_helper();
                write_frame_part(calls, writer, (part, parts, span), frame);
            });
        }
    });
    let writing = writing.elapsed();
    let after = ravana_core::held::read();
    let inside = [
        ravana_core::held::Held::ListCalls,
        ravana_core::held::Held::ViewsAhead,
    ]
    .map(|kind| after[kind as usize].saturating_sub(before[kind as usize]));
    let work = crowd.work.load(Ordering::Relaxed);
    probes.window.store(window, Ordering::Relaxed);
    let began = Instant::now();
    super::sampler::APPLYING.store(window != 0, Ordering::Relaxed);
    hold.release();
    for writer in writers {
        for &(_, list) in &writer.lists {
            unsafe { crate::list::thin::settle(std::ptr::with_exposed_provenance_mut(list)) };
        }
    }
    super::sampler::APPLYING.store(false, Ordering::Relaxed);
    let wall = began.elapsed();
    probes.window.store(0, Ordering::Relaxed);
    let quiet = crowd.work.load(Ordering::Relaxed);
    let resting = Instant::now();
    crate::queue::count_present();
    if let Some(region) = heap_at(calls.scene.ring)
        .made_card_side()
        .as_deref()
        .and_then(PcHeap::staged)
    {
        region.sweep_idle(crate::queue::presents());
    }
    std::thread::sleep(FRAME_REST.saturating_sub(resting.elapsed()));
    let rest = (
        resting.elapsed(),
        crowd.work.load(Ordering::Relaxed).saturating_sub(quiet),
    );
    let holding = hold.spent();
    let (_, micros) = crate::list::thin::take_applied();
    let [fast, slow, _] = crate::list::thin::take_by_core();
    FrameSpent {
        wall,
        micros: micros.saturating_sub(holding.iter().sum()),
        processor: crate::list::thin::take_processor_ms(),
        by_core: [
            fast.saturating_sub(holding[0]),
            slow.saturating_sub(holding[1]),
        ],
        work: quiet.saturating_sub(work),
        rest,
        writing,
        inside,
    }
}

/// Runs [`FRAMES_EACH`] whole frames of `writers` from frame `first`, the
/// fast cores `sets` kept busy as `load` says, the probes counting them:
/// what each took.
fn frame_block(
    calls: Calls<'_>,
    writers: &[Writer],
    (first, load): (usize, Load),
    (probes, sets): (&Probes, &[u32]),
) -> Vec<FrameSpent> {
    let crowd = Crowd::default();
    std::thread::scope(|scope| {
        let crowding: Vec<_> = if load == Load::Idle {
            Vec::new()
        } else {
            sets.iter()
                .map(|_| scope.spawn(|| crowding(&crowd, sets, load)))
                .collect()
        };
        let window = 1 + Load::ALL
            .iter()
            .position(|&known| known == load)
            .unwrap_or(0);
        let spent = (first..first + FRAMES_EACH)
            .map(|frame| whole_frame(calls, writers, frame, (probes, &crowd, window)))
            .collect();
        crowd.stop.store(true, Ordering::Relaxed);
        for thread in crowding {
            thread.join().unwrap();
        }
        spent
    })
}

/// The value at `percent` of `sorted`, none when it is empty.
fn at_percent<T: Copy>(sorted: &[T], percent: usize) -> Option<T> {
    let last = sorted.len().checked_sub(1)?;
    sorted.get(last * percent / 100).copied()
}

/// Tells the whole frames `spent` with the fast cores kept busy as `load`
/// says, with the microseconds the probes' wakes came late meanwhile,
/// `late`.
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's counts and microseconds are far below 2^52"
)]
fn tell_frames(spent: &[FrameSpent], load: Load, late: &mut [u64]) {
    let threads = crate::list::thin::threads();
    let mut walls: Vec<f64> = spent
        .iter()
        .map(|frame| frame.wall.as_secs_f64() * 1e3)
        .collect();
    walls.sort_by(f64::total_cmp);
    let wall: f64 = walls.iter().sum();
    let draws = (spent.len() * FRAME_WRITERS * FRAME_DRAWS).max(1) as f64;
    let micros: u64 = spent.iter().map(|frame| frame.micros).sum();
    let processor: f64 = spent.iter().map(|frame| frame.processor).sum();
    let fast: u64 = spent.iter().map(|frame| frame.by_core[0]).sum();
    let slow: u64 = spent.iter().map(|frame| frame.by_core[1]).sum();
    let work: u64 = spent.iter().map(|frame| frame.work).sum();
    let rested: f64 = spent
        .iter()
        .map(|frame| frame.rest.0.as_secs_f64() * 1e6)
        .sum();
    let alone: u64 = spent.iter().map(|frame| frame.rest.1).sum();
    let writing: f64 = spent
        .iter()
        .map(|frame| frame.writing.as_secs_f64() * 1e3)
        .sum::<f64>()
        / spent.len().max(1) as f64;
    let inside = [0, 1].map(|kind| {
        spent.iter().map(|frame| frame.inside[kind]).sum::<u64>() as f64
            / 1e3
            / spent.len().max(1) as f64
    });
    late.sort_unstable();
    let busy = micros as f64 / 1e3 / (wall * threads as f64).max(1e-9);
    let crowd = if load == Load::Idle {
        String::new()
    } else {
        format!(
            ", the fast cores' own threads doing {:.1} {} a microsecond while the lists were applied and {:.1} with the threads applying them idle",
            work as f64 / (wall * 1e3).max(1e-9),
            load.unit(),
            alone as f64 / rested.max(1e-9),
        )
    };
    println!(
        "whole frames, {threads} list threads, {}: {:.2} ms a frame at the median (p10 {:.2}, p90 {:.2}), the threads applying {:.0}% of it, {:.2} us a draw applying and {:.2} on a processor, {:.1} ms on a processor a frame, of the applying {:.0}% on efficiency cores; threads at below normal woke {} us late at the median, {} at the 99th percentile, {} at most, of {} wakes; the writers took {writing:.2} ms a frame, on their threads {:.2} ms inside list calls and {:.2} making views at their binds and writes, one in 16 timed{crowd}",
        load.told(),
        at_percent(&walls, 50).unwrap_or(0.0),
        at_percent(&walls, 10).unwrap_or(0.0),
        at_percent(&walls, 90).unwrap_or(0.0),
        busy * 100.0,
        micros as f64 / draws,
        processor * 1e3 / draws,
        processor / spent.len().max(1) as f64,
        share(slow, fast + slow),
        at_percent(late, 50).unwrap_or(0),
        at_percent(late, 99).unwrap_or(0),
        late.last().copied().unwrap_or(0),
        late.len(),
        inside[0],
        inside[1],
    );
}

/// The blocks the threads applying list calls took so far, all of them.
fn blocks_taken() -> u64 {
    let total = Arc::new(AtomicU64::new(0));
    let summed = Arc::clone(&total);
    crate::list::thin::on_every_thread(move || {
        summed.fetch_add(super::allocator::taken(), Ordering::Relaxed);
    });
    total.load(Ordering::Relaxed)
}

/// Tells what the staged views did a frame in the block of whole frames
/// just run with `load`: made, of them at the game's calls, found, of them
/// made at its calls, the game's calls whose view stood already, its
/// writes into no heap with a staged region, its calls handed to the views'
/// own thread, those that found no slot, those named for mirrored slots and
/// those named again by lists that had found them; and the tables read
/// through lists by how their lists were had.
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's counts are far below 2^52"
)]
fn tell_staged(load: Load) {
    let told = crate::descriptor::staged::take_told();
    let [at_place, by_records, made, moved, _, _] = crate::draw::lists::take_had();
    let per = |count: u64| count as f64 / FRAMES_EACH as f64;
    println!(
        "staged views, whole frames, {}: {:.0} made a frame, {:.0} of them at the game's calls, {:.0} found, {:.0} of them made at its calls; {:.0} calls found theirs standing, {:.0} writes went into no staged region, {:.0} calls went to the views' own thread, {:.0} found no free slot, {:.0} named for mirrored slots, {:.0} named again by lists that had found them; tables read through lists a frame: {:.0} found at their place, {:.0} by their records, {:.0} made, {:.0} of them made again",
        load.told(),
        per(told.made),
        per(told.made_ahead),
        per(told.found),
        per(told.found_ahead),
        per(told.ahead_standing),
        per(told.ahead_elsewhere),
        per(told.handed),
        per(told.refused),
        per(told.for_mirrored),
        per(told.named_again),
        per(at_place),
        per(by_records),
        per(made),
        per(moved),
    );
}

/// Tells the blocks of memory the threads applying list calls took a draw
/// in the block of whole frames just run with `load`, `taken` in all.
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's counts are far below 2^52"
)]
fn tell_blocks(load: Load, taken: u64) {
    let draws = (FRAMES_EACH * FRAME_WRITERS * FRAME_DRAWS) as f64;
    println!(
        "blocks taken, whole frames, {}: {:.2} a draw by the threads applying list calls",
        load.told(),
        taken as f64 / draws
    );
}

/// Runs [`FRAMES_WARMING`] whole frames of `writers` untold, the probes
/// waking beside, the address map's helper passing after each where records
/// are read, as its thread would, so the per-draw memory they view is
/// placed by the frames told.
fn warm(calls: Calls<'_>, writers: &[Writer], probes: &Probes) {
    let warming = Crowd::default();
    for frame in 0..FRAMES_WARMING {
        let _ = whole_frame(calls, writers, frame, (probes, &warming, 0));
        if let Some(host) = crate::host::host().filter(|_| crate::draw::records::on()) {
            crate::memory::address::pass(host);
        }
    }
}

/// Runs whole frames of `calls`, [`FRAMES_WARMING`] first ([`warm`]), then
/// idle and
/// with the fast cores crowded in turn, [`FRAME_BLOCKS`] times, the probes
/// waking beside, and tells each kind; lets the lists, the writers' heaps
/// and the ring of per-draw memory go after.
#[expect(
    clippy::print_stdout,
    reason = "a bench tells its parts and why it crowds nothing"
)]
fn bench_frames(calls: Calls<'_>) {
    let Some(per_draw) = PerDraw::made() else {
        println!("whole frames: Windows gave no memory below 2^40 for the per-draw ring");
        return;
    };
    let ways = Ways::GAME;
    crate::output::tally::GAME_BATCHES.store(true, Ordering::Relaxed);
    crate::descriptor::staged::AHEAD_IDLE_TESTED
        .set(crate::descriptor::staged::ahead_idle_switched());
    crate::list::thin::on_every_thread(move || ways.take());
    let writers: Vec<Writer> = (0..FRAME_WRITERS)
        .map(|part| Writer {
            lists: (0..FRAME_DRAWS / LIST_DRAWS)
                .map(|_| {
                    let (allocator, list) = title_list();
                    (allocator.expose_provenance(), list.expose_provenance())
                })
                .collect(),
            picked: game_materials(part),
            staging: view_heap(u32::try_from(2 * FRAME_DRAWS).unwrap_or(0), false)
                .expose_provenance(),
            per_draw: per_draw.start,
        })
        .collect();
    let sets = ravana_watch::title_sets().to_vec();
    if sets.is_empty() {
        println!(
            "whole frames: the game's threads are placed on no fast cores here, so none are crowded"
        );
    }
    let loads: Vec<Load> = Load::ALL
        .into_iter()
        .filter(|&load| load == Load::Idle || !sets.is_empty())
        .collect();
    let probes = Probes::default();
    let mut spent: [Vec<FrameSpent>; LOADS] = Default::default();
    std::thread::scope(|scope| {
        let probing: Vec<_> = (0..PROBES)
            .map(|_| scope.spawn(|| probe(&probes)))
            .collect();
        warm(calls, &writers, &probes);
        let _ = crate::draw::run::told_run_parts();
        let _ = crate::descriptor::staged::take_told();
        let _ = crate::draw::lists::take_had();
        let sampler = super::sampler::Sampler::started();
        let mut first = FRAMES_WARMING;
        for _ in 0..FRAME_BLOCKS {
            for (&load, told) in loads.iter().zip(spent.iter_mut()) {
                let taken = blocks_taken();
                let block = frame_block(calls, &writers, (first, load), (&probes, &sets));
                told.extend(block.into_iter().skip(FRAMES_SETTLING));
                tell_staged(load);
                tell_blocks(load, blocks_taken().saturating_sub(taken));
                if crate::list::thin::costs_on() {
                    println!(
                        "parts, whole frames, {}: {}",
                        load.told(),
                        crate::draw::run::told_run_parts()
                    );
                }
                first += FRAMES_EACH;
            }
        }
        probes.stop.store(true, Ordering::Relaxed);
        for thread in probing {
            thread.join().unwrap();
        }
        if let Some(sampler) = sampler {
            sampler.tell();
        }
    });
    for ((&load, told), late) in loads.iter().zip(&spent).zip(&probes.late) {
        let mut late = late.lock().unwrap_or_else(PoisonError::into_inner);
        tell_frames(told, load, &mut late);
    }
    crate::list::thin::on_every_thread(|| Ways::NONE.take());
    crate::output::tally::GAME_BATCHES.store(false, Ordering::Relaxed);
    crate::descriptor::staged::AHEAD_IDLE_TESTED.set(false);
    let place = std::ptr::with_exposed_provenance_mut::<c_void>;
    for &(allocator, list) in writers.iter().flat_map(|writer| &writer.lists) {
        let (allocator, list) = (place(allocator), place(list));
        assert_eq!(
            unsafe { reset(list, allocator, std::ptr::null_mut()) },
            S_OK
        );
        assert_eq!(unsafe { close(list) }, S_OK);
        unsafe { crate::list::thin::settle(list) };
        assert_eq!(unsafe { release::<List>(list) }, 0);
        assert_eq!(unsafe { release::<Allocator>(allocator) }, 0);
    }
    for writer in &writers {
        assert_eq!(
            unsafe { release::<DescriptorHeap>(place(writer.staging)) },
            0
        );
    }
    per_draw.release();
}

/// A title command signature of one argument of `kind`, `stride` bytes
/// apart.
fn one_signature(kind: u32, stride: u32) -> *mut c_void {
    let argument = [kind, 0, 0, 0];
    let description = CommandDescription {
        stride,
        count: 1,
        arguments: &raw const argument,
        node_mask: 0,
    };
    let id = ID3D12CommandSignature::IID;
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_command_signature(
            std::ptr::null_mut(),
            &raw const description,
            std::ptr::null_mut(),
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// Whether the bench's programs read buffers through their records:
/// `RAVANA_BUFFER_RECORDS` as the runtime reads it.
fn reads_records() -> bool {
    ravana_programs::emit::switches::buffer_records(|name| std::env::var(name).ok())
}

/// Whether the game-shaped materials' tables hold textures in their places:
/// `RAVANA_BENCH_TEXTURES`, only with 1.
static BENCH_TEXTURES: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_BENCH_TEXTURES",
    ravana_core::switches::Rule::OnlyIfOne,
);

/// Whether the bench's programs read the textures the game-shaped tables
/// hold through their records: `RAVANA_IMAGE_RECORDS` at `1` with
/// `RAVANA_BENCH_TEXTURES=1`, nothing readied for them.
fn reads_images() -> bool {
    BENCH_TEXTURES.on() && std::env::var("RAVANA_IMAGE_RECORDS").as_deref() == Ok("1")
}

/// Textures the game-shaped materials' tables name, with
/// `RAVANA_BENCH_TEXTURES=1`.
const GAME_TEXTURES: u32 = 256;

/// The game-shaped scene on `host`'s card: [`GAME_BUFFERS`] buffers to read
/// and [`GAME_WRITTEN`] to write in fresh title memory, which with
/// `RAVANA_BENCH_FED=1` is a reservation of the title's graphics heap, fed
/// on the card, [`GAME_MATERIALS`] materials' records over them, and a ring
/// of `slots` slots with a staged region, the materials' first two tables
/// laid in it for good as [`persistent_slot`] says for the busy streets or
/// not, `streets`. The view heaps keep images as `RAVANA_HEAP_IMAGE` says,
/// as in play; with records read, the fed heap is made and placed in the
/// address map before any record is written.
fn game_scene(host: &crate::host::Host, slots: u32, streets: bool) -> Scene {
    let records = reads_records();
    let images = reads_images();
    crate::draw::records::TESTED.store(records, Ordering::Relaxed);
    crate::draw::images::TESTED[0].store(images, Ordering::Relaxed);
    crate::draw::images::TESTED[1].store(images, Ordering::Relaxed);
    crate::descriptor::heap_image::TESTED.store(true, Ordering::Relaxed);
    let ring = ring_heap(slots, true).expose_provenance();
    let held_textures = if BENCH_TEXTURES.on() {
        GAME_TEXTURES
    } else {
        0
    };
    let pieces = u64::from(GAME_BUFFERS + GAME_WRITTEN + held_textures) + 1;
    let (memory, first) = scene_memory(pieces * PIECE);
    if BENCH_FED.on() {
        let bytes = u64::from(GAME_BUFFERS + GAME_WRITTEN) * PIECE;
        let fed_ring = FED_RING.load(Ordering::Relaxed);
        let reserved = if fed_ring == 0 {
            bytes
        } else {
            fed_ring + PER_DRAW_RING - first
        };
        ravana_watch::notices::reserved(
            usize::try_from(first).unwrap_or(0),
            usize::try_from(reserved).unwrap_or(0),
            (crate::memory::feed::HEAP_FLAGS, 0x04),
        );
        crate::memory::feed::TESTED.store(true, Ordering::Relaxed);
        crate::memory::feed::hooked();
        if records {
            let _ = crate::memory::table::find(host, first, PIECE);
            crate::memory::address::pass(host);
        }
    }
    let at = |piece: u32| first + u64::from(piece) * PIECE;
    let buffers: Vec<u64> = (0..GAME_BUFFERS).map(at).collect();
    let written: Vec<u64> = (GAME_BUFFERS..GAME_BUFFERS + GAME_WRITTEN)
        .map(at)
        .collect();
    let readable: Vec<*mut c_void> = buffers
        .iter()
        .map(|&address| object_at(address, &buffer_description(false)))
        .collect();
    let writable: Vec<*mut c_void> = written
        .iter()
        .map(|&address| object_at(address, &buffer_description(true)))
        .collect();
    let first_texture = GAME_BUFFERS + GAME_WRITTEN;
    let textures: Vec<*mut c_void> = (first_texture..first_texture + held_textures)
        .map(|piece| object_at(at(piece), &texture_description()))
        .collect();
    let records = view_heap(GAME_MATERIALS * RECORDS, false);
    let heap = unsafe { Object::<DescriptorHeap>::state(records) };
    let named = Named {
        readable: &readable,
        buffers: &buffers,
        writable: &writable,
        textures: &textures,
        bindless: textures.is_empty(),
    };
    for material in 0..GAME_MATERIALS {
        write_material(heap, material, &named);
    }
    let objects = [readable, writable, textures]
        .concat()
        .into_iter()
        .map(<*mut c_void>::expose_provenance)
        .collect();
    let scene = Scene {
        _memory: memory,
        buffers,
        written,
        objects,
        records: records.expose_provenance(),
        ring,
    };
    lay_persistent(&scene, streets);
    scene
}

/// The game-shaped scene's memory of `bytes` bytes and its first byte on
/// 64 KiB: with `RAVANA_BENCH_FED=1` memory of its own below 128 GiB, with
/// the ring of per-draw memory after it where `RAVANA_BENCH_FED_DRAWS=1`
/// ([`FED_RING`]), kept while the process runs, as the fed heap made over
/// it is; else, or where Windows gives no such memory, the process's
/// heap's.
fn scene_memory(bytes: u64) -> (Vec<u8>, u64) {
    if BENCH_FED.on() {
        let ring = if BENCH_FED_DRAWS.on() {
            PER_DRAW_RING
        } else {
            0
        };
        let whole = bytes + ring;
        if let Ok(start) = ravana_sys::vm::allocate(
            None,
            usize::try_from(whole).unwrap_or(0),
            0x3000,
            0x04,
            FED_PLACEMENT,
        ) {
            let start = start as u64;
            if ring != 0 {
                FED_RING.store(start + bytes, Ordering::Relaxed);
            }
            return (Vec::new(), start);
        }
    }
    let memory = vec![0_u8; usize::try_from(bytes).unwrap_or(0)];
    let first = (memory.as_ptr().expose_provenance() as u64).next_multiple_of(PIECE);
    (memory, first)
}

/// The bench's compute pipeline on `host`, its three tables read through
/// lists, their constant buffers as root constant views unless
/// `RAVANA_LISTS_BY_ADDRESS` is 0, their buffers' views through their
/// records where buffers are read so, and their textures' where textures
/// are.
fn pipeline_of(host: &crate::host::Host) -> HostPipeline {
    let (buffers, textures) = (
        crate::draw::records::on(),
        crate::draw::images::on() && BENCH_TEXTURES.on(),
    );
    let rooted = crate::draw::lists::by_address();
    if buffers || textures {
        let read: &[(u8, u32)] = if textures { &TEXTURE_ENTRIES } else { &[] };
        return pipeline_reading(host, rooted, (buffers, read));
    }
    pipeline_with(host, [true; 3], true, rooted)
}

/// A graphics pipeline on `host` drawing [`PAINT`] into a target of
/// eight-bit RGBA, its pixel stage bound as `made`'s one stage is, with
/// [`PAINT_ROOTED`]'s two root constant views more where that stage reads
/// its tables' constant buffers so, and under [`reading_root`] where it
/// reads their buffers or textures through their records.
fn painter(host: &crate::host::Host, made: HostPipeline) -> HostPipeline {
    let rooted = made
        .stages
        .first()
        .is_some_and(|stage| !stage.roots.table_cbvs.is_empty());
    let records = made
        .stages
        .first()
        .is_some_and(|stage| stage.roots.own.is_some());
    let source = match (records, rooted) {
        (true, _) => format!(
            "#define BENCH_ROOT \"{}\"\n{PAINT_BODY}",
            reading_root(rooted)
        ),
        (false, true) => PAINT_ROOTED.to_owned(),
        (false, false) => PAINT.to_owned(),
    };
    let vertex = ravana_d3d::compile_hlsl(&source, "corner", "vs_5_1").unwrap();
    let pixel = ravana_d3d::compile_hlsl(&source, "paint", "ps_5_1").unwrap();
    let root: ID3D12RootSignature =
        unsafe { host.device().CreateRootSignature(0, &vertex) }.unwrap();
    let mut description = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
        VS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: vertex.as_ptr().cast(),
            BytecodeLength: vertex.len(),
        },
        PS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: pixel.as_ptr().cast(),
            BytecodeLength: pixel.len(),
        },
        SampleMask: u32::MAX,
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    description.RasterizerState.FillMode = D3D12_FILL_MODE_SOLID;
    description.RasterizerState.CullMode = D3D12_CULL_MODE_NONE;
    description.BlendState.RenderTarget[0].RenderTargetWriteMask = 0xF;
    description.RTVFormats[0] = DXGI_FORMAT(28);
    let state = unsafe {
        host.device()
            .CreateGraphicsPipelineState(&raw const description)
    }
    .unwrap();
    HostPipeline {
        compute: false,
        pipeline: state,
        root,
        name: "bench painter".to_owned(),
        key: "bench painter".to_owned(),
        ..made
    }
}

/// A title texture of 64 by 32 texels of eight-bit RGBA at
/// [`TARGET_ADDRESS`], drawn into.
fn target_texture() -> *mut c_void {
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 32,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        flags: crate::resource::copies::RENDER_TARGET,
        ..ResourceDescription::default()
    };
    object_at(TARGET_ADDRESS, &description)
}

/// What a bench of a scene runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    /// Each way of calling, on one thread and on [`THREADS`] at once, then
    /// the indirect draws beside threads pressing memory.
    Each,
    /// The indirect draws written down for the threads applying list
    /// calls, three times.
    Written,
    /// Whole frames of indirect draws written down while the threads
    /// applying list calls are held, then applied by all of them at once.
    Frames,
}

/// Runs the benches `run` names of `shape` over `scene` on `host`'s card,
/// then lets the scene go.
fn bench_scene(host: &crate::host::Host, scene: &Scene, (shape, run): (Shape, Run)) {
    let made = Arc::new(pipeline_of(host));
    let pipeline = made_for_bench(vec![intern("compute", &[0xC6; 32])], made);
    let painted = Arc::new(painter(host, pipeline_of(host)));
    let drawing = made_for_bench(
        vec![intern("vertex", &[0xD1; 32]), intern("pixel", &[0xD2; 32])],
        painted,
    );
    let signature = one_signature(DISPATCH_ARGUMENT, 12);
    let draw_signature = one_signature(DRAW_ARGUMENT, 16);
    let words = |at: u64, values: &[u32]| {
        for (offset, &value) in (0_u64..).step_by(4).zip(values) {
            let word = std::ptr::with_exposed_provenance_mut::<u32>(
                usize::try_from(scene.buffers[0] + at + offset).unwrap_or(0),
            );
            unsafe { word.write(value) };
        }
    };
    words(RECORD_AT, &[1, 1, 1]);
    words(DRAW_RECORD_AT, &[3, 1, 0, 0]);
    let colour = target_texture();
    let mut slot = [0_u64; 5];
    let target = slot.as_mut_ptr().expose_provenance();
    unsafe {
        crate::descriptor::write::render_target(
            std::ptr::null_mut(),
            colour,
            std::ptr::null(),
            target,
        );
    }
    let calls = Calls {
        scene,
        pipeline: pipeline.expose_provenance(),
        signature: signature.expose_provenance(),
        arguments: scene.objects[0],
        shape,
        painter: drawing.expose_provenance(),
        draw_signature: draw_signature.expose_provenance(),
        target,
    };
    match run {
        Run::Written => {
            for _ in 0..3 {
                bench_written(calls, (Way::DrawIndirect, Ways::MAIN));
            }
        }
        Run::Frames => bench_frames(calls),
        Run::Each => {
            for threads in [1, THREADS] {
                for way in [Way::Direct, Way::Indirect, Way::Draw, Way::DrawIndirect] {
                    bench(calls, (way, Ways::MAIN), (threads, false));
                }
            }
            for _ in 0..2 {
                for pressed in [false, true] {
                    bench(calls, (Way::DrawIndirect, Ways::MAIN), (THREADS, pressed));
                }
            }
        }
    }
    release_scene(
        scene,
        [signature, draw_signature],
        [pipeline, drawing],
        colour,
    );
}

/// Lets `scene` go with the command signatures, pipelines and target
/// `colour` its benches ran with.
fn release_scene(
    scene: &Scene,
    signatures: [*mut c_void; 2],
    pipelines: [*mut c_void; 2],
    colour: *mut c_void,
) {
    let place = std::ptr::with_exposed_provenance_mut::<c_void>;
    for signature in signatures {
        assert_eq!(unsafe { release::<CommandSignature>(signature) }, 0);
    }
    for pipeline in pipelines {
        assert_eq!(unsafe { release::<Pipeline>(pipeline) }, 0);
    }
    assert_eq!(unsafe { release::<Resource>(colour) }, 0);
    forget_heap(heap_at(scene.ring));
    assert_eq!(unsafe { release::<DescriptorHeap>(place(scene.ring)) }, 0);
    assert_eq!(
        unsafe { release::<DescriptorHeap>(place(scene.records)) },
        0
    );
    for &object in &scene.objects {
        assert_eq!(unsafe { release::<Resource>(place(object)) }, 0);
    }
}

/// The bench of the binds bench's materials: dispatches direct and
/// indirect, on one thread and on [`THREADS`] at once.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release, with RAVANA_THIN=0"]
#[expect(clippy::print_stdout, reason = "a bench tells why it does not run")]
fn calls_through_title_lists() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if crate::list::thin::THIN.on() {
        println!(
            "calls through title lists: run with RAVANA_THIN=0, so each call is applied on the bench's threads"
        );
        return;
    }
    let Some(host) = crate::host::host() else {
        return;
    };
    ravana_watch::place_helper();
    let scene = scene_shaped(host.views().views, true, true);
    bench_scene(host, &scene, (Shape::Bench, Run::Each));
}

/// The bench of frames shaped as the game's busy streets: dispatches direct
/// and indirect, on one thread and on [`THREADS`] at once.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release, with RAVANA_THIN=0"]
#[expect(clippy::print_stdout, reason = "a bench tells why it does not run")]
fn calls_through_title_lists_game_shaped() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if crate::list::thin::THIN.on() {
        println!(
            "calls through title lists: run with RAVANA_THIN=0, so each call is applied on the bench's threads"
        );
        return;
    }
    let Some(host) = crate::host::host() else {
        return;
    };
    ravana_watch::place_helper();
    let scene = game_scene(host, host.views().views, false);
    bench_scene(host, &scene, (Shape::Game, Run::Each));
}

/// The game-shaped frames written down for the threads applying list
/// calls, as the game's own are: what those threads spend a call, three
/// times.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release, with RAVANA_THIN on"]
#[expect(clippy::print_stdout, reason = "a bench tells why it does not run")]
fn calls_written_down_game_shaped() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !crate::list::thin::THIN.on() {
        println!("calls written down: run with RAVANA_THIN on");
        return;
    }
    let Some(host) = crate::host::host() else {
        return;
    };
    ravana_watch::place_helper();
    let scene = game_scene(host, host.views().views, false);
    bench_scene(host, &scene, (Shape::Game, Run::Written));
}

/// Whole game-shaped frames written down while the threads applying list
/// calls are held, then applied by all of them at once, idle and with the
/// fast cores crowded, the run's threads placed as the game's are and each
/// draw viewing per-draw memory anew, the views' own thread
/// (`RAVANA_VIEWS_APART`) taking the game's ways as the writers do: run
/// once for each `RAVANA_THIN_THREADS` to tell what more threads buy.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release, with RAVANA_THIN on"]
#[expect(clippy::print_stdout, reason = "a bench tells why it does not run")]
fn game_frames_through_the_list_threads() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !crate::list::thin::THIN.on() {
        println!("whole frames: run with RAVANA_THIN on");
        return;
    }
    ravana_watch::plan_placement();
    let Some(host) = crate::host::host() else {
        return;
    };
    ravana_watch::place_helper();
    let streets = BENCH_STREETS.on();
    let (slots, shape) = if streets {
        (STREETS_SLOTS, Shape::Streets)
    } else {
        (host.views().views, Shape::Game)
    };
    let scene = game_scene(host, slots, streets);
    let ways = &crate::descriptor::staged::ahead::apart::WAYS;
    *ways.lock().unwrap_or_else(PoisonError::into_inner) = Some(|| Ways::GAME.take());
    bench_scene(host, &scene, (shape, Run::Frames));
    *ways.lock().unwrap_or_else(PoisonError::into_inner) = None;
}
