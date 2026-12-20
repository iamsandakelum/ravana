//! Binding a draw or dispatch, spec 06 3.6: the PC heaps of the title
//! heaps bound, the host pipeline's root signature and state, then for
//! each stage its tables, its user data, its root constant buffer views,
//! and its root shader-resource and unordered-access views, each a table
//! of one view, or a root view with `RAVANA_ROOT_SRV_DIRECT` set. A table
//! holding a constant buffer, which the PC wants on 256 bytes where the
//! console has 16, or reaching past the slots the PC heap mirrors, is made
//! afresh in scratch slots for the draw, its user word giving their place;
//! any other has its declared entries readied in the PC heap, so a
//! texture they name has its copy. Ravana's own root slots get title
//! memory by address, readied for the stage, and the view heap's stride
//! table; a call that cannot have them is dropped. A stage whose program
//! reads buffers through their records (`super::records`) binds the
//! address map with no readying, unless its program guesses addresses too;
//! in a pipeline reading records every stage reads the image of the view
//! heap bound, the directory, the faults and the strides tables through one
//! table of Ravana's own views; an entry whose record reads by address is
//! readied for no table. A stage whose program reads textures through their
//! records (`super::images`) reads the image through that table too, its
//! list made live among the lists reading image handles, and an entry whose
//! record names a view is readied for no table. What the binder asks of
//! descriptor heaps and what it records go through traits, so its
//! decisions stand on their own.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_programs::emit::binding::{
    COPIES_POOL, DIRECTORY_SLOT, FAULTS_SLOT, FIRST_ARRAY, FIRST_STRUCTURE, HostWord, IMAGE_SLOT,
    LISTS_SLOT, STRIDES_SLOT, TABLE_STRIDES_SLOT, WordKind,
};
use ravana_programs::trace::View;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_INDEX_BUFFER_VIEW, D3D12_VERTEX_BUFFER_VIEW, ID3D12DescriptorHeap, ID3D12PipelineState,
    ID3D12RootSignature,
};

use super::buffers::{self, Copies};
use super::past_title::{self, Past};
use super::plan::{DESCRIPTOR_DWORDS, SlotPlan};
use super::records::Image;
use super::tables::Inline;
use super::words::{self, Bound, BoundHeap, HostWords};
use crate::list::state::{DrawState, Root};
use crate::list::thin::Laps;
use crate::memory::address::{Ready, ReadyInputs, Use};
use crate::pipeline::host_build::{HostPipeline, StageBinding};
use crate::pipeline::root::{RootView, TableCbv, ViewKind};

/// Whether a call dropped for want of what Ravana's own slots bind was
/// said.
static UNBOUND_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a call dropped for want of scratch slots was said.
static NO_SLOTS_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a table too wide to make afresh was said.
static TOO_WIDE_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a call dropped for a root shader-resource or unordered view
/// with no copy behind it was said.
static NOWHERE_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a call dropped for want of descriptor heaps was said.
static NO_HEAPS_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a call dropped for a host structure it cannot have was said.
static UNSTRUCTURED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a call dropped for copies of the triangles it cannot have was
/// said.
static UNCOPIED_SAID: AtomicBool = AtomicBool::new(false);

/// Ravana's own root view slots.
const OWN_SLOTS: [u32; 5] = [
    STRIDES_SLOT,
    TABLE_STRIDES_SLOT,
    DIRECTORY_SLOT,
    FAULTS_SLOT,
    LISTS_SLOT,
];

/// Whether a call dropped for want of the table of Ravana's own views was
/// said.
static NO_OWN_TABLE_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a call dropped for want of a table's list was said.
static UNLISTED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a call dropped for table constants read as a root constant view
/// that could bind none was said.
static CONSTANTS_UNBOUND_SAID: AtomicBool = AtomicBool::new(false);

/// The bytes of a view descriptor as the title's heaps and user words
/// count them.
pub const DESCRIPTOR_BYTES: u32 = DESCRIPTOR_DWORDS * 4;

/// The most scratch slots a table made afresh takes.
const MOST_FRESH: u32 = 1 << 18;

/// The parts of the binder the parts line times, all calls together, with
/// `RAVANA_THIN_COSTS=1`.
#[derive(Debug, Clone, Copy)]
enum Part {
    /// The heaps, root signature and pipeline set, with the tables of
    /// rasterizer-ordered views.
    Heaps = 0,
    /// A stage's table plan worked out.
    Plan = 1,
    /// The entries of tables read where they lie readied.
    Mirrored = 2,
    /// Tables made afresh.
    Fresh = 3,
    /// Title memory by address readied.
    Memory = 4,
    /// The user words worked out and set.
    Words = 5,
    /// The root views bound, Ravana's own among them, but for the strides
    /// table's bind, whose buffer pass the passes line tells, which no part
    /// counts.
    Views = 6,
    /// The host top levels ray queries trace bound.
    Structures = 7,
}

/// How many parts of the binder the parts line times.
pub const PARTS: usize = 8;

/// The parts' names on the parts line, in their order.
pub const PART_NAMES: [&str; PARTS] = [
    "heaps",
    "plan",
    "mirrored",
    "fresh",
    "memory",
    "words",
    "views",
    "structures",
];

/// Since the parts line: the nanoseconds of each part of the binder.
static SPENT: [AtomicU64; PARTS] = [const { AtomicU64::new(0) }; PARTS];

thread_local! {
    /// This thread's laps of the binder's parts not yet in [`SPENT`].
    static HELD: crate::list::thin::HeldLaps<PARTS> =
        const { std::cell::Cell::new(([0; PARTS], 0)) };
}

/// The nanoseconds each part of the binder took since the last ask, by
/// [`PART_NAMES`], each counted from zero again.
pub fn take_parts() -> [u64; PARTS] {
    crate::list::thin::take_laps(&SPENT)
}

/// A root argument a bind sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bind {
    /// 32-bit constants from the parameter's first.
    Constants {
        /// The host root parameter.
        parameter: u32,
        /// The dwords.
        words: Vec<u32>,
    },
    /// A root view at a card address.
    View {
        /// The host root parameter.
        parameter: u32,
        /// What it gives.
        kind: ViewKind,
        /// Its card address.
        gpu: u64,
    },
    /// A descriptor table at a PC descriptor handle.
    Table {
        /// The host root parameter.
        parameter: u32,
        /// The handle of its first descriptor.
        gpu: u64,
    },
}

/// What a bind records on the PC list.
pub trait Recorder {
    /// Sets the PC descriptor heaps, views then samplers.
    fn heaps(&mut self, heaps: [&ID3D12DescriptorHeap; 2]);
    /// Sets the root signature of compute when `compute`, else graphics.
    fn root_signature(&mut self, compute: bool, root: &ID3D12RootSignature);
    /// Sets the pipeline state.
    fn pipeline(&mut self, pipeline: &ID3D12PipelineState);
    /// Sets a root argument of compute when `compute`, else graphics.
    fn bind(&mut self, compute: bool, bind: Bind);
    /// Sets the vertex buffers from slot 0.
    fn vertex_buffers(&mut self, views: &[D3D12_VERTEX_BUFFER_VIEW]);
    /// Sets the index buffer.
    fn index_buffer(&mut self, view: &D3D12_INDEX_BUFFER_VIEW);
}

/// What a draw or dispatch call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Call {
    /// A draw of vertices, indexed or not.
    Draw,
    /// A mesh dispatch.
    Mesh,
    /// A compute dispatch.
    Dispatch,
}

/// Whether `pipeline` runs `call`: a compute pipeline a dispatch, a mesh
/// pipeline a mesh dispatch, a vertex pipeline a draw (spec 06 3.7 step 1
/// and 3.8 step 4).
pub const fn fits(pipeline: &HostPipeline, call: Call) -> bool {
    match call {
        Call::Dispatch => pipeline.compute,
        Call::Mesh => pipeline.mesh,
        Call::Draw => !pipeline.compute && !pipeline.mesh,
    }
}

/// Binds what a draw reads by address besides its root arguments, spec
/// 06 3.7 steps 4 and 5: the vertex buffers in the slots of
/// `vertex_slots` a pipeline's inputs read, a bit each, and for an
/// `indexed` draw the index buffer, from `state` through `copies`; false,
/// dropping the draw, when no copy holds the index buffer.
pub fn prepare_draw(
    vertex_slots: u32,
    state: &DrawState,
    indexed: bool,
    copies: &mut dyn Copies,
    recorder: &mut dyn Recorder,
) -> bool {
    let views = buffers::vertex_views(&state.vertex_buffers, vertex_slots, copies);
    if !views.is_empty() {
        recorder.vertex_buffers(&views);
    }
    if indexed {
        let Some(view) = buffers::index_view(&state.index_buffer, copies) else {
            return false;
        };
        recorder.index_buffer(&view);
    }
    true
}

/// A table a draw makes afresh in scratch slots, spec 06 3.6.2 step 3.
#[derive(Debug, Clone, Copy)]
pub struct Fresh<'a> {
    /// The title handle of its first descriptor.
    pub handle: u64,
    /// How many descriptors it takes, from its first.
    pub count: u32,
    /// What the program reads of it.
    pub plan: &'a SlotPlan,
    /// The descriptors a root constant picks, by number in it, sorted.
    pub selected: &'a [u32],
    /// Whether the stage stores to buffers.
    pub stores: bool,
}

impl Fresh<'_> {
    /// Whether the program reads descriptor `number` of the table: one it
    /// declares or one a root constant picks.
    pub fn reads(&self, number: u32) -> bool {
        self.plan.entry(number).is_some() || self.selected.binary_search(&number).is_ok()
    }
}

/// What a bind asks of descriptor heaps.
pub trait Heaps: Copies {
    /// The PC heaps to set for the title heaps `title` bound, view heap
    /// first: each title heap's PC side, or a stand-in where the title
    /// bound none of its kind, borrowed, as the list keeps them while it
    /// may run; none when they cannot be had.
    fn pc_heaps(&mut self, title: [usize; 2]) -> Option<[&'static ID3D12DescriptorHeap; 2]>;
    /// The title heap `title` as user data count in it.
    fn bound(&self, title: usize) -> Option<BoundHeap>;
    /// A table of one raw view of the PC copy holding title `address`,
    /// unordered access when `writes`, or of nothing when none holds it or
    /// it is not on 16 bytes: the handle of its slot; none when no slot is
    /// free.
    fn one_view(&mut self, address: Option<u64>, writes: bool) -> Option<u64>;
    /// Declares the copy holding title `address` written by the shaders of
    /// the list from `address` to its end, as a root unordered view of a
    /// program that stores reaches all of it: brought back into title
    /// memory once the list's submission has run and kept from refreshes
    /// meanwhile, spec 01 3.7; nothing where no copy holds it.
    fn declare(&mut self, address: u64);
    /// Readies the PC slot of the descriptor at dword `dword` of the table
    /// starting at title handle `handle` for a draw to read, by a stage
    /// that `stores` to buffers or not: a texture's made over its copy at
    /// once, as the draw's list asks for the upload in its own submission.
    fn ready(&mut self, handle: u64, dword: u32, stores: bool);
    /// The slots the PC heap of the title view heap bound mirrors; none
    /// without one.
    fn mirrored(&self) -> Option<u32>;
    /// The PC view heap's null slot, which a table read as the null slot
    /// starts at; none without one, such a table then read where it lies.
    fn null_slot(&self) -> Option<u32> {
        None
    }
    /// Why the descriptor at dword `dword` of the table from title `handle`
    /// shows the null view, as [`super::null_reads`] names the reasons:
    /// read from PC slot `pc_slot` where the table was made afresh or
    /// listed, or where it lies with none; 0 for one that shows a view, or
    /// where no reasons are kept.
    fn null_read(&self, _handle: u64, _dword: u32, _pc_slot: Option<u32>) -> u8 {
        0
    }
    /// Makes `table` afresh in scratch slots of the PC heap of the view
    /// heap bound, its entries readied: the byte offset of its first slot
    /// from the heap's start, in the title's descriptor size; none when no
    /// slots are free.
    fn fresh(&mut self, table: &Fresh<'_>) -> Option<u32>;
    /// The list of `table`, read through lists, its entries readied: for
    /// each of its descriptors the heap slot showing its view, with
    /// `RAVANA_LIST_WORDS_READ` the null slot for one no reader reads
    /// ([`super::listing`]); none when the list cannot be had.
    fn list(&mut self, _table: &Fresh<'_>) -> Option<Arc<[u32]>> {
        None
    }
    /// The card address of `words`, written for the call to read as its
    /// tables' lists; none when no memory can be had.
    fn place_lists(&mut self, _words: &[u32]) -> Option<u64> {
        None
    }
    /// The card address of the stride table of the view heap bound, after
    /// the heap buffer pass when `sweep`, as the strides slot 255 asks;
    /// none without one.
    fn strides(&mut self, sweep: bool) -> Option<u64>;
    /// Readies title memory by address for a stage as `inputs` say: what
    /// to bind, none when it cannot be had.
    fn memory(&mut self, inputs: &ReadyInputs<'_>) -> Option<Ready>;
    /// What a stage whose program reads buffers through their records binds
    /// to read them by address in the view heap bound, nothing readied, the
    /// list noted as reading records so its submission keeps the address
    /// map's places current (`crate::memory::address::bind_records`); none
    /// when it cannot be had.
    fn record_memory(&mut self) -> Option<Ready> {
        None
    }
    /// The image of the view heap bound and the fed heap, as a stage whose
    /// program reads buffers or textures through their records binds them
    /// ([`Image::of`]); none of either without.
    fn image(&mut self) -> Image {
        Image::default()
    }
    /// The handle of the table of Ravana's own views of the view heap bound
    /// (`crate::pipeline::root::OWN_TABLE`), its image as `image` gives it:
    /// made once for the heap and the image and never written again, the
    /// address map made for it; none when it cannot be had.
    fn own_table(&mut self, _image: &Image) -> Option<u64> {
        None
    }
    /// Whether the descriptor at dword `dword` of the table from title
    /// handle `handle` is a buffer whose record reads by address, in a view
    /// heap whose image is on the card: a program reading it through its
    /// record reads no view of it, so nothing is readied for it.
    fn by_record(&self, _handle: u64, _dword: u32) -> bool {
        false
    }
    /// Whether the descriptor at dword `dword` of the table from title
    /// handle `handle` holds a record whose kind word names an image handle,
    /// in a view heap whose image is on the card, with nothing readied for
    /// such records ([`super::images::unreadied`]): a program reading its
    /// texture through its record reads the handle's view and no list word
    /// or view of the slot, so nothing is readied for it.
    fn by_image(&self, _handle: u64, _dword: u32) -> bool {
        false
    }
    /// Makes the list live among the lists reading handles, before a stage
    /// whose program reads textures or buffers through their records is
    /// bound, so no handle it may read is given again before the card has
    /// run it.
    fn read_handles(&mut self) {}
    /// The card address of 64 KiB of zeros, for a root view that names no
    /// memory; none without.
    fn zeros(&mut self) -> Option<u64>;
    /// The card address the constant buffer of entry `number` of the table
    /// from title handle `table` binds at as a root constant view: its
    /// constants' where they lie on 256 bytes with 64 KiB of room, else a
    /// fill's of them, or 64 KiB of zeros' for an entry naming none. None
    /// when nothing can be had.
    fn table_constants(&mut self, _table: Option<u64>, _number: u32) -> Option<u64> {
        None
    }
    /// The handle of the first of consecutive slots showing constant views
    /// of the constant buffers of `entries`, each an entry's number in the
    /// table from a title handle, a null constant view for one naming no
    /// constants, for a table of them. None when no slots can be had.
    fn constant_table(&mut self, _entries: &[(Option<u64>, u32)]) -> Option<u64> {
        None
    }
    /// The card address of the host top level built at title `address`,
    /// which the list keeps alive, or of the empty top level where none
    /// was; none where host structures are not on.
    fn structure(&mut self, address: Option<u64>) -> Option<u64>;
    /// The card address of the instance array of the host top level built
    /// at title `address`, which the list keeps alive with the copies it
    /// names, or of the array of no instances where it has none; none
    /// without the pool of copies.
    fn array(&mut self, address: Option<u64>) -> Option<u64>;
    /// The card address of the pool of the host's copies of the triangles;
    /// none without it.
    fn pool(&mut self) -> Option<u64>;
}

/// What a bind binds from.
#[derive(Debug)]
pub struct Inputs<'a> {
    /// The root arguments of the bind's kind.
    pub roots: &'a [Root],
    /// The title view and sampler heaps bound, 0 for none.
    pub title_heaps: [usize; 2],
    /// Whether it binds a dispatch.
    pub compute: bool,
    /// Whether root views are root descriptors, not one-view tables.
    pub direct: bool,
}

/// The root argument at `slot` of `roots`.
fn root(roots: &[Root], slot: u32) -> &Root {
    usize::try_from(slot)
        .ok()
        .and_then(|slot| roots.get(slot))
        .unwrap_or(&Root::None)
}

/// How a draw makes a table of a stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Table {
    /// From the title's slots the PC heap mirrors, its entries readied.
    Mirrored,
    /// Afresh, in scratch slots.
    Fresh {
        /// How many descriptors it takes, from its first.
        count: u32,
        /// The descriptors a root constant picks, by number in it, sorted.
        selected: Vec<u32>,
    },
    /// Neither: read where the title's slots are.
    Skipped,
    /// Read as the null slot: a table the PC heap cannot make afresh,
    /// starting at or past the title slots it mirrors, of which it has none.
    Null,
}

/// The first and last title slots the table of `slot` starting at title
/// `handle` reaches in the title view heap `heap`, its declared entries
/// counted; none where the heap does not hold it.
fn reach(slot: &SlotPlan, handle: u64, heap: BoundHeap) -> Option<(u64, u64)> {
    let offset = heap.offset(handle)?;
    let first = u64::from(offset) / heap.descriptor.max(1);
    Some((first, first + u64::from(slot.highest / DESCRIPTOR_DWORDS)))
}

/// Whether the table of `slot` starting at title `handle` in the title
/// view heap `views` reaches title slots at or past `from`, the mirrored
/// ones its PC heap shows or fewer, its declared entries counted; not
/// without a bound heap or a place to count from.
fn reaches_past(slot: &SlotPlan, handle: u64, views: Option<BoundHeap>, from: Option<u32>) -> bool {
    let (Some(heap), Some(from)) = (views, from) else {
        return false;
    };
    reach(slot, handle, heap).is_some_and(|(_, last)| last >= u64::from(from))
}

/// A table the PC heap cannot make afresh, starting at title slot
/// `first`: read as the null slot where that is at or past the `mirrored`
/// title slots it shows, else where it lies.
fn unmade(first: u64, mirrored: u32) -> Table {
    if first >= u64::from(mirrored) {
        Table::Null
    } else {
        Table::Skipped
    }
}

/// The descriptor of its table `view` picks: its byte offset and the root
/// constant it names from `roots`, shifted, added with wrapping, over the
/// descriptor's bytes.
fn picked(view: &View, roots: &[Root]) -> u32 {
    let constant = match root(roots, u32::from(view.constant)) {
        Root::Constants(words) => usize::try_from(view.dword)
            .ok()
            .and_then(|dword| words.get(dword))
            .copied()
            .unwrap_or(0),
        _ => 0,
    };
    view.offset
        .wrapping_add(constant.checked_shl(view.shift).unwrap_or(0))
        / DESCRIPTOR_BYTES
}

/// How the table of `slot` starting at title `handle` is made, spec 06
/// 3.6.2 steps 1 and 3.1 to 3.2, in the title view heap `views`, whose PC
/// heap mirrors `mirrored` slots, the views picked by a root constant read
/// from `roots`: afresh when it holds a constant buffer or reaches past
/// the mirrored slots; then, when it is not on a descriptor's boundary or
/// would take more than 2^18 slots or reach past the heap, said once, read
/// as the null slot where it starts past the mirrored slots, as the title
/// slots there have no slot of their own, else where it lies. Mirrored
/// otherwise, and when no bound view heap with a PC heap holds it.
pub fn table_of(
    slot: &SlotPlan,
    handle: u64,
    roots: &[Root],
    views: Option<BoundHeap>,
    mirrored: Option<u32>,
) -> Table {
    let (Some(heap), Some(mirrored)) = (views, mirrored) else {
        return Table::Mirrored;
    };
    let Some((first, last)) = reach(slot, handle, heap) else {
        return Table::Mirrored;
    };
    if !slot.cbv && last < u64::from(mirrored) {
        return Table::Mirrored;
    }
    if !(handle - heap.start).is_multiple_of(heap.descriptor.max(1)) {
        return unmade(first, mirrored);
    }
    let mut selected: Vec<u32> = slot.views.iter().map(|view| picked(view, roots)).collect();
    selected.sort_unstable();
    selected.dedup();
    let highest = selected
        .last()
        .copied()
        .unwrap_or(0)
        .max(slot.highest / DESCRIPTOR_DWORDS);
    let count = highest.saturating_add(1);
    if count > MOST_FRESH || first + u64::from(count) > heap.count {
        if !TOO_WIDE_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", count, first, mirrored, "a table to make afresh reaches past what scratch slots or its heap hold: it is read where it lies, or as the null slot where it starts past the mirrored slots");
        }
        return unmade(first, mirrored);
    }
    Table::Fresh { count, selected }
}

/// Binds the root view `view` of `kind`: a table of one view when it is
/// tabled, else a root descriptor as `buffers::root_view` finds it. A
/// constant view the title set none for, or that no copy or fill holds,
/// reads 64 KiB of zeros, all a constant view can read. Nothing bounds
/// what a root shader-resource or unordered view reads, so one with no
/// copy behind it drops the call, said once. A root unordered view bound
/// over a copy, tabled on 16 bytes or direct, of a stage that `stores` is
/// declared written from its address to the copy's end. False when no
/// slot is free for its table, there are no zeros, or the call is
/// dropped.
fn bind_view(
    view: &RootView,
    kind: ViewKind,
    (inputs, stores): (&Inputs<'_>, bool),
    (heaps, recorder): (&mut dyn Heaps, &mut dyn Recorder),
) -> bool {
    let address = match root(inputs.roots, view.slot) {
        Root::View(address) => Some(*address),
        _ => None,
    };
    let declares = stores && kind == ViewKind::Uav;
    if view.tabled && !inputs.direct {
        let Some(gpu) = heaps.one_view(address, kind == ViewKind::Uav) else {
            return false;
        };
        recorder.bind(
            inputs.compute,
            Bind::Table {
                parameter: view.parameter,
                gpu,
            },
        );
        if let Some(address) = address.filter(|&address| declares && address.is_multiple_of(16)) {
            heaps.declare(address);
        }
        return true;
    }
    let found = address
        .and_then(|address| buffers::root_view(address, kind == ViewKind::Cbv, None, &mut *heaps));
    let gpu = match (found, kind) {
        (Some(gpu), _) => gpu,
        (None, ViewKind::Cbv) => {
            let Some(zeros) = heaps.zeros() else {
                return false;
            };
            zeros
        }
        (None, _) => {
            if !NOWHERE_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", slot = view.slot, "a call whose root shader-resource or unordered view has no copy behind it is dropped, as nothing bounds what it reads");
            }
            return false;
        }
    };
    recorder.bind(
        inputs.compute,
        Bind::View {
            parameter: view.parameter,
            kind,
            gpu,
        },
    );
    if let Some(address) = address.filter(|_| declares && found.is_some()) {
        heaps.declare(address);
    }
    true
}

/// Binds the constant buffers `stage`'s program reads from its tables'
/// entries as root constant views, from the tables their root slots hold in
/// `inputs`: each root one at the card address
/// [`Heaps::table_constants`] finds, and those the layout had no room for
/// in one table of constant views [`Heaps::constant_table`] makes. False
/// when nothing can be had, the call then dropped, said once.
fn bind_table_cbvs(
    stage: &StageBinding,
    inputs: &Inputs<'_>,
    (heaps, recorder): (&mut dyn Heaps, &mut dyn Recorder),
) -> bool {
    let mut tabled: Vec<(Option<u64>, u32)> = Vec::new();
    let mut table_parameter = None;
    for view in &stage.roots.table_cbvs {
        let table = match root(inputs.roots, u32::from(view.entry.0)) {
            Root::Table(handle) => Some(*handle),
            _ => None,
        };
        if view.tabled.is_some() {
            tabled.push((table, view.entry.1));
            table_parameter = Some(view.parameter);
            continue;
        }
        let Some(gpu) = heaps.table_constants(table, view.entry.1) else {
            return unbound_constants(view);
        };
        let bind = Bind::View {
            parameter: view.parameter,
            kind: ViewKind::Cbv,
            gpu,
        };
        recorder.bind(inputs.compute, bind);
    }
    if let Some(parameter) = table_parameter {
        let Some(gpu) = heaps.constant_table(&tabled) else {
            return stage
                .roots
                .table_cbvs
                .iter()
                .find(|view| view.tabled.is_some())
                .is_some_and(unbound_constants);
        };
        recorder.bind(inputs.compute, Bind::Table { parameter, gpu });
    }
    true
}

/// False, said once, for table constants `view` read as a root constant
/// view that could bind nothing, the call then dropped.
fn unbound_constants(view: &TableCbv) -> bool {
    if !CONSTANTS_UNBOUND_SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", entry = ?view.entry, "a call whose table constants read as a root constant view can bind none is dropped");
    }
    false
}

/// Binds the root view `view` of `kind` at one of Ravana's own slots,
/// spec 06 3.6 steps 8.8 and 8.9: the directory and the fault buffer of
/// title memory by address as `memory` readied them, the call's tables'
/// lists where they lie, `lists`, or zeros where the call read no table
/// through one, and the stride table of the view heap bound at both
/// strides slots. False, said once, when what it binds is not there, as
/// the program would read whatever the parameter held.
fn bind_own(
    view: &RootView,
    kind: ViewKind,
    (memory, lists, compute): (Option<Ready>, Option<u64>, bool),
    (heaps, recorder): (&mut dyn Heaps, &mut dyn Recorder),
) -> bool {
    let gpu = match view.slot {
        DIRECTORY_SLOT => memory.map(|ready| ready.directory),
        FAULTS_SLOT => memory.map(|ready| ready.faults),
        LISTS_SLOT => lists.or_else(|| heaps.zeros()),
        _ => heaps.strides(view.slot == STRIDES_SLOT),
    };
    let Some(gpu) = gpu else {
        if !UNBOUND_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", slot = view.slot, "a call whose program reads title memory by address or the strides tables, with nothing to bind for them, is dropped");
        }
        return false;
    };
    recorder.bind(
        compute,
        Bind::View {
            parameter: view.parameter,
            kind,
            gpu,
        },
    );
    true
}

/// Binds the host top level the structure view at root SRV `view` of
/// `stage` traces: the one built at the title address of the view its
/// translation names, the descriptor at its dword of the table its root
/// parameter holds, read through `host`, or the empty one where none was.
/// False, said once, where host structures are not on, as the program's
/// queries would trace whatever the parameter held, and on an AMD card
/// where the top level it names is not built yet
/// (`crate::structures::bound`).
fn bind_structure(
    stage: &StageBinding,
    view: &RootView,
    inputs: &Inputs<'_>,
    (heaps, host, recorder): (&mut dyn Heaps, &dyn HostWords, &mut dyn Recorder),
) -> bool {
    let Some(gpu) = heaps.structure(structure_address(stage, view.slot, inputs, host)) else {
        if !UNSTRUCTURED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "a call of a program whose ray queries trace host structures is dropped: none are on, or on an AMD card the top level it names is not built yet");
        }
        return false;
    };
    recorder.bind(
        inputs.compute,
        Bind::View {
            parameter: view.parameter,
            kind: ViewKind::Srv,
            gpu,
        },
    );
    true
}

/// The title address of the structure view whose host top level the root
/// SRV `register` of `stage` takes: the descriptor at its dword of the
/// table its translation names, read through `host`; none where it names
/// none.
fn structure_address(
    stage: &StageBinding,
    register: u32,
    inputs: &Inputs<'_>,
    host: &dyn HostWords,
) -> Option<u64> {
    stage
        .translation
        .program
        .structures
        .iter()
        .find(|traced| traced.register == register)
        .and_then(|traced| match root(inputs.roots, traced.slot) {
            Root::Table(handle) => host.view_address(*handle, traced.dword),
            _ => None,
        })
}

/// Binds the root UAV `view` of `stage` of the host's copies of the
/// triangles: the pool, or the instance array of the top level its
/// structure view binds. False, said once, without the pool, as the
/// program's corners would be read from whatever the parameter held.
fn bind_copies(
    stage: &StageBinding,
    view: &RootView,
    inputs: &Inputs<'_>,
    (heaps, host, recorder): (&mut dyn Heaps, &dyn HostWords, &mut dyn Recorder),
) -> bool {
    let gpu = if view.slot == COPIES_POOL {
        heaps.pool()
    } else {
        let register = FIRST_STRUCTURE + view.slot.saturating_sub(FIRST_ARRAY);
        heaps.array(structure_address(stage, register, inputs, host))
    };
    let Some(gpu) = gpu else {
        if !UNCOPIED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "a call of a program reading the corners of its hits, with no copies of the triangles, is dropped");
        }
        return false;
    };
    recorder.bind(
        inputs.compute,
        Bind::View {
            parameter: view.parameter,
            kind: ViewKind::Uav,
            gpu,
        },
    );
    true
}

/// Whether `stage` reads title memory by address: its root views take the
/// directory, or its program does through the table of Ravana's own views.
fn reads_memory(stage: &StageBinding) -> bool {
    stage
        .roots
        .srvs
        .iter()
        .any(|view| view.slot == DIRECTORY_SLOT)
        || owns(stage, DIRECTORY_SLOT)
}

/// Whether `stage` reads records, buffers' or textures': its program reads
/// the image of the view heap through the table of Ravana's own views.
fn reads_records(stage: &StageBinding) -> bool {
    owns(stage, IMAGE_SLOT)
}

/// Whether `stage` reads its own view at root SRV `slot` through the table
/// of Ravana's own views.
fn owns(stage: &StageBinding, slot: u32) -> bool {
    stage.roots.own.is_some() && stage.translation.program.finished.root_srvs.contains(&slot)
}

/// Binds the table of Ravana's own views at `parameter` for `stage`: the
/// one `heaps` has for the view heap bound and its image, `image`, the
/// strides table's bind first asked for its heap buffer pass where the
/// stage's program reads the strides table at 255, the pass's time left
/// out of `laps`. False, said once, where none can be had.
fn bind_own_table(
    (stage, parameter, image): (&StageBinding, u32, &Image),
    compute: bool,
    (heaps, recorder): (&mut dyn Heaps, &mut dyn Recorder),
    laps: &mut Laps<'_, PARTS>,
) -> bool {
    if owns(stage, STRIDES_SLOT) {
        laps.lap(Part::Views as usize);
        let _ = heaps.strides(true);
        laps.lap(PARTS);
    }
    let Some(gpu) = heaps.own_table(image) else {
        if !NO_OWN_TABLE_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "a call whose pipeline reads buffers or textures through their records, with no table of Ravana's own views to bind, is dropped");
        }
        return false;
    };
    recorder.bind(compute, Bind::Table { parameter, gpu });
    true
}

/// Whether `stage`'s program guesses title memory by address besides what
/// its records name, so a bind places the pages it names as before: it
/// stores by address, or reads the title address of a root view, a buffer
/// view or a table, as the programs reaching a spilled table's root views
/// by address, the builder and those taking a view's address do.
fn guesses(stage: &StageBinding) -> bool {
    stage.translation.stores.by_address
        || stage.translation.program.user_words.iter().any(|word| {
            matches!(
                word.kind,
                WordKind::Host(
                    HostWord::RootAddressLow
                        | HostWord::RootAddressHigh
                        | HostWord::ViewAddressLow
                        | HostWord::ViewAddressHigh
                        | HostWord::TableAddressLow
                        | HostWord::TableAddressHigh
                )
            )
        })
}

/// Binds title memory by address for `stage` from `inputs`: through the
/// address map with nothing readied for a program reading buffers through
/// their records alone, its list noted as reading records; else readied as
/// [`ready_memory`] readies it, the list noted after where the program
/// reads records too. What to bind; none when it cannot be had.
fn stage_memory(
    stage: &StageBinding,
    inputs: &Inputs<'_>,
    heaps: &mut dyn Heaps,
    host: &dyn HostWords,
) -> Option<Ready> {
    if !reads_records(stage) {
        return ready_memory(stage, inputs, heaps, host);
    }
    let guessing = guesses(stage);
    super::records::stage_bound(guessing);
    if guessing {
        ready_memory(stage, inputs, heaps, host)?;
    }
    heaps.record_memory()
}

/// Readies title memory by address for `stage` from `inputs`, spec 06 3.6
/// step 8.6: a stage that stores by address writes, any other reads; what
/// it hands over are the addresses of its root views when it writes, of
/// its root unordered views when it stores, every root constant, the
/// buffer views its user words take the address of, read through `host`,
/// and its thread-group size.
fn ready_memory(
    stage: &StageBinding,
    inputs: &Inputs<'_>,
    heaps: &mut dyn Heaps,
    host: &dyn HostWords,
) -> Option<Ready> {
    let stores = stage.translation.stores;
    let used = if stores.any && stores.by_address {
        Use::Writes
    } else {
        Use::Reads
    };
    let address_of = |view: &RootView| match root(inputs.roots, view.slot) {
        Root::View(address) => *address,
        _ => 0,
    };
    let theirs = |view: &&RootView| !OWN_SLOTS.contains(&view.slot);
    let roots: Vec<u64> = if used == Use::Reads {
        Vec::new()
    } else {
        stage
            .roots
            .cbvs
            .iter()
            .chain(&stage.roots.srvs)
            .chain(&stage.roots.uavs)
            .filter(theirs)
            .map(address_of)
            .collect()
    };
    let written: Vec<u64> = if stores.any {
        stage
            .roots
            .uavs
            .iter()
            .filter(theirs)
            .map(address_of)
            .filter(|&address| address != 0)
            .collect()
    } else {
        Vec::new()
    };
    let constants: Vec<&[u32]> = inputs
        .roots
        .iter()
        .filter_map(|argument| match argument {
            Root::Constants(words) => Some(words.as_slice()),
            _ => None,
        })
        .collect();
    let views: Vec<u64> = stage
        .translation
        .program
        .user_words
        .iter()
        .filter(|word| word.kind == WordKind::Host(HostWord::ViewAddressLow))
        .filter_map(|word| match root(inputs.roots, word.slot) {
            Root::Table(table) => host.view_address(*table, word.dword),
            _ => None,
        })
        .collect();
    heaps.memory(&ReadyInputs {
        roots: &roots,
        written: &written,
        constants: &constants,
        views: &views,
        used,
        group: stage.translation.group,
    })
}

/// Host words of a stage: as the draw works them out, the memory copies'
/// base as title memory by address was readied for the stage, 0 without,
/// and the image and the fed heap as a stage reading records binds them.
struct StageWords<'a> {
    /// The draw's.
    host: &'a dyn HostWords,
    /// The view heap slot of the memory copies' views.
    base: u32,
    /// The image of the view heap bound and the fed heap.
    image: Image,
}

impl HostWords for StageWords<'_> {
    fn copies_base(&self) -> u32 {
        self.base
    }

    fn view_address(&self, table: u64, dword: u32) -> Option<u64> {
        self.host.view_address(table, dword)
    }

    fn root_skew(&self, address: u64) -> u32 {
        self.host.root_skew(address)
    }

    fn dispatch_threads(&self) -> u32 {
        self.host.dispatch_threads()
    }

    fn dispatch_fold(&self) -> u32 {
        self.host.dispatch_fold()
    }

    fn quad_mask(&self) -> u32 {
        self.host.quad_mask()
    }

    fn image_slots(&self) -> u32 {
        self.image.slots
    }

    fn fed(&self) -> (u32, u32) {
        (self.image.fed_start, self.image.fed_length)
    }
}

/// What a bind asks of: descriptor heaps with the PC copies, and host
/// words.
pub type Sources<'a> = (&'a mut dyn Heaps, &'a dyn HostWords);

/// Binds `pipeline` for a draw or dispatch from `inputs`, asking
/// `sources`, recording through `recorder`: both descriptor heaps first,
/// as every root signature lets programs index them directly and they
/// must be set before it, then each stage's table of rasterizer-ordered
/// views at the view heap's start, as its programs index that table by
/// heap slot; false when the call must be dropped, said once when the
/// heaps cannot be had.
pub fn bind(
    pipeline: &HostPipeline,
    inputs: &Inputs<'_>,
    sources: Sources<'_>,
    recorder: &mut dyn Recorder,
) -> bool {
    let (heaps, host) = sources;
    let mut laps = Laps::begin(&SPENT, &HELD);
    let Some(pc) = heaps.pc_heaps(inputs.title_heaps) else {
        if !NO_HEAPS_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "a call that cannot have both descriptor heaps set before its root signature is dropped");
        }
        return false;
    };
    if super::census::on() {
        super::census::call();
    }
    recorder.heaps(pc);
    recorder.root_signature(inputs.compute, &pipeline.root);
    recorder.pipeline(&pipeline.pipeline);
    let views = unsafe { pc[0].GetGPUDescriptorHandleForHeapStart() }.ptr;
    for table in ordered_tables(&pipeline.stages, views) {
        recorder.bind(inputs.compute, table);
    }
    laps.lap(Part::Heaps as usize);
    let bound = inputs
        .title_heaps
        .map(|title| (title != 0).then(|| heaps.bound(title)).flatten());
    pipeline
        .stages
        .iter()
        .all(|stage| bind_stage(stage, inputs, bound, (&mut *heaps, host), recorder))
}

/// The binds of each of `stages`' tables of rasterizer-ordered views at
/// the view heap's start `views`, as their programs index such a table by
/// heap slot; none for a stage without one.
fn ordered_tables(stages: &[StageBinding], views: u64) -> Vec<Bind> {
    stages
        .iter()
        .filter_map(|stage| stage.roots.ordered)
        .map(|parameter| Bind::Table {
            parameter,
            gpu: views,
        })
        .collect()
}

/// Makes the tables of `stage` for a draw from `inputs`, the bound heaps
/// being `bound`, spec 06 3.6.2: those made afresh, as (root slot, byte
/// offset of the first slot), and those read as the null slot, as the
/// null slot's, the rest readied, each part timed on `laps`, each table
/// first told to the mesh records' notes, and what they were told to the
/// census when it is taken; the tables reaching title slots past the
/// mirrored ones, and those read from the mirrored slots past the ones a
/// heap keeping the spec's scratch would show, noted by program. A table the
/// stage's program reads through its list, `RAVANA_TABLE_LISTS`, has its list
/// taken, and is made as before only where the program also reads it the
/// plain way; the lists of the stage are written together for the call.
/// None when a table made afresh finds no free scratch slots, or a list or
/// its memory cannot be had, said once, dropping the call.
fn tables(
    stage: &StageBinding,
    inputs: &Inputs<'_>,
    (bound, heaps): ([Option<BoundHeap>; 2], &mut dyn Heaps),
    laps: &mut Laps<'_, PARTS>,
) -> Option<Made> {
    let stores = stage.translation.stores.any;
    let plan = &stage.plan;
    let mirrored = heaps.mirrored();
    let between = mirrored
        .zip(heaps.null_slot())
        .and_then(|(mirrored, null)| past_title::between_from(null, mirrored));
    laps.lap(Part::Plan as usize);
    let mut made = Made::default();
    let mut words = CALL_WORDS.take();
    words.clear();
    let census = super::census::on();
    let mut met = super::census::Stage::default();
    for slot in &plan.slots {
        let Root::Table(handle) = root(inputs.roots, u32::from(slot.slot)) else {
            continue;
        };
        super::mesh_records::tabled(&stage.shader.short, *handle, slot);
        let (through_list, through_table) = reads_of(stage, u32::from(slot.slot));
        if through_list {
            let table_words = list_of(slot, (*handle, stores), heaps, &stage.shader.short)?;
            let place = u32::try_from(words.len()).ok()?;
            made.lists
                .push((u32::from(slot.slot), place.checked_mul(DESCRIPTOR_BYTES)?));
            words.extend_from_slice(&table_words);
            laps.lap(Part::Fresh as usize);
            if !through_table {
                continue;
            }
        }
        if census {
            met.reads += u64::try_from(slot.entries.len()).unwrap_or(0);
            met.picked += u64::try_from(slot.views.len()).unwrap_or(0);
            met.words += super::census::read_as_words(slot);
        }
        match table_of(slot, *handle, inputs.roots, bound[0], mirrored) {
            Table::Mirrored => {
                met.mirrored += 1;
                if reaches_past(slot, *handle, bound[0], between) {
                    past_title::note(&stage.shader.short, Past::Between);
                }
                ready_mirrored(slot, (*handle, stores), heaps);
                laps.lap(Part::Mirrored as usize);
            }
            Table::Fresh { count, selected } => {
                met.fresh += 1;
                met.slots += u64::from(count);
                if reaches_past(slot, *handle, bound[0], mirrored) {
                    past_title::note(&stage.shader.short, Past::Afresh);
                }
                let table = Fresh {
                    handle: *handle,
                    count,
                    plan: slot,
                    selected: &selected,
                    stores,
                };
                let Some(offset) = heaps.fresh(&table) else {
                    if !NO_SLOTS_SAID.swap(true, Ordering::Relaxed) {
                        tracing::warn!(target: "d3d12", count, "a call whose table finds no free scratch slots is dropped; such calls are counted by program each second they are");
                    }
                    return None;
                };
                made.fresh.push((u32::from(slot.slot), offset));
                laps.lap(Part::Fresh as usize);
            }
            Table::Skipped => {
                met.skipped += 1;
                if reaches_past(slot, *handle, bound[0], mirrored) {
                    past_title::note(&stage.shader.short, Past::InPlace);
                }
            }
            Table::Null => {
                met.skipped += 1;
                past_title::note(&stage.shader.short, Past::Null);
                if let Some(null) = heaps.null_slot() {
                    made.fresh
                        .push((u32::from(slot.slot), null.saturating_mul(DESCRIPTOR_BYTES)));
                }
            }
        }
    }
    if census {
        super::census::stage(&stage.shader.short, met);
    }
    if !words.is_empty() {
        let Some(gpu) = heaps.place_lists(&words) else {
            if !UNLISTED_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", words = words.len(), "a call whose tables' lists find no memory is dropped");
            }
            return None;
        };
        made.lists_at = Some(gpu);
    }
    CALL_WORDS.set(words);
    Some(made)
}

/// Readies the entries of the table of `slot` read where it lies from
/// title handle `handle`, for a stage that `stores` or not, but those its
/// program reads through records whose records read by address, or whose
/// textures' records name a view, which read no view of the slot.
fn ready_mirrored(slot: &SlotPlan, (handle, stores): (u64, bool), heaps: &mut dyn Heaps) {
    for entry in &slot.entries {
        let number = entry.offset / DESCRIPTOR_DWORDS;
        if slot.reads_record(number) {
            let given = heaps.by_record(handle, entry.offset);
            super::records::entry_read(given);
            if given {
                continue;
            }
        }
        if slot.reads_image(number) && heaps.by_image(handle, entry.offset) {
            continue;
        }
        heaps.ready(handle, entry.offset, stores);
    }
}

thread_local! {
    /// The words of the lists of the stage a bind on this thread makes the
    /// tables of, kept for the next bind, so a bind takes no allocation for
    /// them once a bind before took as many.
    static CALL_WORDS: std::cell::Cell<Vec<u32>> = const { std::cell::Cell::new(Vec::new()) };
}

/// What a bind made of a stage's tables: those made afresh or read as the
/// null slot, as root slot and user word; those read through lists, as root
/// slot and list word, the place of the table's list among the call's in
/// steps of 32; and the card address the call's lists lie at.
#[derive(Debug, Default)]
struct Made {
    /// The tables made afresh or read as the null slot.
    fresh: Inline<(u32, u32), 16>,
    /// The tables read through lists.
    lists: Inline<(u32, u32), 16>,
    /// Where the call's lists lie on the card.
    lists_at: Option<u64>,
}

/// Whether `stage`'s program reads the table of root slot `slot` through its
/// list, as its list word says, and whether it reads it the plain way, as
/// its table word says.
fn reads_of(stage: &StageBinding, slot: u32) -> (bool, bool) {
    let words = &stage.translation.program.user_words;
    let reads = |kind: WordKind| {
        words
            .iter()
            .any(|word| word.slot == slot && word.kind == kind)
    };
    (
        reads(WordKind::Host(HostWord::TableList)),
        reads(WordKind::Table),
    )
}

/// The list of the table of `slot` starting at title `handle`, as `heaps`
/// gives it for a stage that `stores` or not, a word for each descriptor up
/// to the last its bindings declare, those a list reads; none, said once,
/// when it cannot be had, as no scratch slot is free for a view it makes.
/// With `RAVANA_NULL_READS=1`, each entry the stage's program `short`
/// reads that shows the null view is noted by why.
fn list_of(
    slot: &SlotPlan,
    (handle, stores): (u64, bool),
    heaps: &mut dyn Heaps,
    short: &str,
) -> Option<Arc<[u32]>> {
    let count = slot.highest / DESCRIPTOR_DWORDS + 1;
    let table = Fresh {
        handle,
        count,
        plan: slot,
        selected: &[],
        stores,
    };
    let list = heaps.list(&table);
    if list.is_none() && !UNLISTED_SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", count, "a call whose table's list cannot be had is dropped; such calls are counted by program each second they are");
    }
    if let Some(words) = list.as_deref()
        && super::null_reads::on()
    {
        for entry in &slot.entries {
            let read = entry.offset / DESCRIPTOR_DWORDS;
            if (slot.reads_record(read) && heaps.by_record(handle, entry.offset))
                || (slot.reads_image(read) && heaps.by_image(handle, entry.offset))
            {
                continue;
            }
            let number = usize::try_from(read).unwrap_or(usize::MAX);
            let why = words.get(number).map_or(super::null_reads::PAST, |&word| {
                heaps.null_read(handle, entry.offset, Some(word))
            });
            let at = handle.saturating_add(u64::from(entry.offset) * 4);
            super::null_reads::note(short, (slot.slot, entry.offset), at, why);
        }
    }
    list
}

/// Notes, with `RAVANA_NULL_READS=1`, each entry `stage`'s program reads
/// of its tables made afresh, mirrored or read as the null slot that shows
/// the null view, by why, as `heaps` tells it, the tables made as `made`
/// says in the view heap `bound`. Tables read only through their lists are
/// noted where their lists are taken.
fn note_null_reads(
    stage: &StageBinding,
    inputs: &Inputs<'_>,
    (bound, made): (Option<BoundHeap>, &Made),
    heaps: &dyn Heaps,
) {
    if !super::null_reads::on() {
        return;
    }
    let mirrored = heaps.mirrored();
    for slot in &stage.plan.slots {
        let root_slot = u32::from(slot.slot);
        let Root::Table(handle) = root(inputs.roots, root_slot) else {
            continue;
        };
        if reads_of(stage, root_slot) == (true, false) {
            continue;
        }
        let first = made
            .fresh
            .as_slice()
            .iter()
            .find(|&&(at, _)| at == root_slot)
            .map(|&(_, offset)| offset / DESCRIPTOR_BYTES);
        let table = table_of(slot, *handle, inputs.roots, bound, mirrored);
        for entry in &slot.entries {
            let number = entry.offset / DESCRIPTOR_DWORDS;
            let why = match (&table, first) {
                (Table::Mirrored, _) => heaps.null_read(*handle, entry.offset, None),
                (Table::Fresh { .. }, Some(first)) => {
                    heaps.null_read(*handle, entry.offset, Some(first + number))
                }
                (Table::Null, _) => super::null_reads::PAST,
                _ => continue,
            };
            let at = handle.saturating_add(u64::from(entry.offset) * 4);
            super::null_reads::note(&stage.shader.short, (slot.slot, entry.offset), at, why);
        }
    }
}

/// With `RAVANA_RECORD_CENSUS=1`, tells the records' census the slots of
/// each of `stage`'s tables in the view heap `bound` that its program
/// reads, as its plan names them.
fn note_records(stage: &StageBinding, inputs: &Inputs<'_>, bound: Option<BoundHeap>) {
    if !crate::descriptor::census::on() {
        return;
    }
    let Some(heap) = bound else {
        return;
    };
    for slot in &stage.plan.slots {
        if let Root::Table(handle) = root(inputs.roots, u32::from(slot.slot)) {
            crate::descriptor::census::table(*handle, slot, heap, &stage.shader.short);
        }
    }
}

/// Makes the list live among the lists reading handles before `stage` is
/// bound, where its program reads textures or buffers through their
/// records, a buffer's record naming a buffer handle where buffers name
/// them (`crate::descriptor::buffer_handles`); a stage reading textures so
/// is counted.
fn reads_handles(stage: &StageBinding, heaps: &mut dyn Heaps) {
    let images = stage.plan.reads_images();
    if images {
        super::images::stage_bound();
    }
    if images || reads_records(stage) {
        heaps.read_handles();
    }
}

/// What `stage` binds of title memory by address from `inputs`, as
/// [`stage_memory`] binds it where its program reads the directory, none
/// where it reads none, and of the image of the view heap bound and the fed
/// heap where its pipeline reads records. None, said once, dropping the
/// call, where the memory cannot be had.
fn memory_of(
    stage: &StageBinding,
    inputs: &Inputs<'_>,
    heaps: &mut dyn Heaps,
    host: &dyn HostWords,
) -> Option<(Option<Ready>, Image)> {
    let memory = if reads_memory(stage) {
        let ready = stage_memory(stage, inputs, heaps, host);
        if ready.is_none() && !UNBOUND_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "a call whose program reads title memory by address, which could not be readied, is dropped");
        }
        Some(ready?)
    } else {
        None
    };
    let image = if stage.roots.own.is_some() {
        heaps.image()
    } else {
        Image::default()
    };
    Some((memory, image))
}

/// Binds the stage `stage` from `inputs`, the bound heaps being `bound`:
/// its tables, title memory by address when it reads it, its user data,
/// its root views, then the host top levels its ray queries trace, each
/// part timed for the parts line; false when a table or a root view's
/// table has no free slot or Ravana's own slots or a top level cannot be
/// bound, the call then dropped counted by the stage's program when it was
/// for want of scratch slots.
pub fn bind_stage(
    stage: &StageBinding,
    inputs: &Inputs<'_>,
    bound: [Option<BoundHeap>; 2],
    sources: Sources<'_>,
    recorder: &mut dyn Recorder,
) -> bool {
    let bound = bind_stage_parts(stage, inputs, bound, sources, recorder);
    if !bound {
        crate::descriptor::scratch::note_if_refused(&stage.shader.short);
    }
    bound
}

/// [`bind_stage`] but for the count of calls dropped for want of scratch
/// slots.
fn bind_stage_parts(
    stage: &StageBinding,
    inputs: &Inputs<'_>,
    bound: [Option<BoundHeap>; 2],
    sources: Sources<'_>,
    recorder: &mut dyn Recorder,
) -> bool {
    let (heaps, host) = sources;
    let mut laps = Laps::begin(&SPENT, &HELD);
    reads_handles(stage, heaps);
    let Some(made) = tables(stage, inputs, (bound, &mut *heaps), &mut laps) else {
        return false;
    };
    note_null_reads(stage, inputs, (bound[0], &made), &*heaps);
    note_records(stage, inputs, bound[0]);
    let Some((memory, image)) = memory_of(stage, inputs, heaps, host) else {
        return false;
    };
    laps.lap(Part::Memory as usize);
    if let Some((parameter, dwords)) = stage.roots.user {
        let words = StageWords {
            host,
            base: memory.map_or(0, |ready| ready.slot_base),
            image,
        };
        let data = words::user_data(
            &stage.translation.program.user_words,
            dwords,
            &Bound {
                roots: inputs.roots,
                heaps: bound,
                fresh: made.fresh.as_slice(),
                lists: made.lists.as_slice(),
            },
            &words,
        );
        recorder.bind(
            inputs.compute,
            Bind::Constants {
                parameter,
                words: data,
            },
        );
    }
    laps.lap(Part::Words as usize);
    if let Some(parameter) = stage.roots.own
        && !bind_own_table(
            (stage, parameter, &image),
            inputs.compute,
            (&mut *heaps, &mut *recorder),
            &mut laps,
        )
    {
        return false;
    }
    let views = stage
        .roots
        .cbvs
        .iter()
        .map(|view| (view, ViewKind::Cbv))
        .chain(stage.roots.srvs.iter().map(|view| (view, ViewKind::Srv)))
        .chain(stage.roots.uavs.iter().map(|view| (view, ViewKind::Uav)));
    for (view, kind) in views {
        let set = if OWN_SLOTS.contains(&view.slot) && kind != ViewKind::Cbv {
            let sweeps = view.slot == STRIDES_SLOT;
            if sweeps {
                laps.lap(Part::Views as usize);
            }
            let set = bind_own(
                view,
                kind,
                (memory, made.lists_at, inputs.compute),
                (&mut *heaps, &mut *recorder),
            );
            if sweeps {
                laps.lap(PARTS);
            }
            set
        } else {
            let stores = stage.translation.stores.any;
            bind_view(view, kind, (inputs, stores), (&mut *heaps, &mut *recorder))
        };
        if !set {
            return false;
        }
    }
    if !bind_table_cbvs(stage, inputs, (&mut *heaps, &mut *recorder)) {
        return false;
    }
    laps.lap(Part::Views as usize);
    let structured = stage
        .roots
        .structures
        .iter()
        .all(|view| bind_structure(stage, view, inputs, (&mut *heaps, host, &mut *recorder)))
        && stage
            .roots
            .copies
            .iter()
            .all(|view| bind_copies(stage, view, inputs, (&mut *heaps, host, &mut *recorder)));
    laps.lap(Part::Structures as usize);
    structured
}

#[cfg(test)]
mod tests;
