//! The title's draws and dispatches run on the card, spec 06 3.7 and 3.8:
//! the host pipeline of the bound pipeline, waited for as every pipeline
//! is until frames get budgets, must fit the call; the binder sets the PC
//! heaps of the title heaps bound, the pipeline, each stage's tables'
//! slots, user data and root views, and a draw's vertex and index buffers;
//! then the call is recorded on the PC list, which keeps the pipeline
//! until it has run. A call the binder refuses is dropped and counted. A
//! dispatch counted in threads, by the console's flag, runs the groups
//! covering its threads and tells the program how many threads along X
//! run; mesh dispatches are one-dimensional, cut at 65,535 groups. A
//! draw under the console's quad sample mask runs its pipeline's
//! quad-mask variant, or none when it keeps no pixel (`quad_mask`).
//! Indirect executions run through the clamp: the records are copied and
//! bounded into the list's scratch first, then executed from there with
//! the PC copy of the count, by a command signature of one argument.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Once};
use std::time::Instant;

use ravana_core::switches::Flag;
use ravana_core::switches::Rule;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAG_RAW, D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAG_RAW,
    D3D12_CONSTANT_BUFFER_VIEW_DESC, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_INDEX_BUFFER_VIEW,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER,
    D3D12_UAV_DIMENSION_BUFFER, D3D12_UNORDERED_ACCESS_VIEW_DESC,
    D3D12_UNORDERED_ACCESS_VIEW_DESC_0, D3D12_VERTEX_BUFFER_VIEW, ID3D12CommandSignature,
    ID3D12DescriptorHeap, ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;
use windows::core::Interface;

use super::backlog::Batch;
use super::bake::{self, Ahead};
use super::batch::RunRecord;
use super::binder::{self, Bind, Call, DESCRIPTOR_BYTES, Fresh, Heaps, Inputs, Recorder};
use super::buffers::{Copies, Held};
use super::clamp::Records;
use super::clamped::Closed;
use super::constants;
use super::dispatch::{counts_threads, groups, mesh_groups};
use super::drops::{self, Why};
use super::fill_light;
use super::fold;
use super::heap_pass;
use super::indirect::{DISPATCH, DRAW, INDEXED, MESH, signature};
use super::listing::{self, Listing};
use super::lists::{Had, Moves, RecordsKey, Stood};
use super::plan::{DESCRIPTOR_DWORDS, SlotPlan};
use super::primitive::{Element, Expansion};
use super::reads::{ByAddress, Reads};
use super::records::{self, Given, Image};
use super::runs::{OpenRun, Way};
use super::seen::Lasts;
use super::stand_ins;
use super::tables::{FreshKey, Inline, Owing, ReadyAt, records_hash_at, records_hash_of};
use super::trail::{self, Note, What};
use super::words::{BoundHeap, HostWords};
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc::{
    PcHeap, constant_view, constants_marked, heaps_bound, make_slot_at, make_slot_kept,
    make_slot_staged, readied_by_list, rebuild_slot, slot_word, view_address,
};
use crate::descriptor::pc::{Rests, memory_span, readable_decoded, readable_kept, readable_staged};
use crate::descriptor::record::{self, VIEW_TAG};
use crate::descriptor::staged;
use crate::descriptor::view::TitleView;
use crate::host::Host;
use crate::list::host::{HostList, OneView};
use crate::list::object::{List, ListState};
use crate::list::record::{RECTANGLE_LIST, Recorded};
use crate::list::state::DrawState;
use crate::list::thin::{Laps, take_laps};
use crate::memory::address::{self, Ready, ReadyInputs};
use crate::memory::table;
use crate::object::Object;
use crate::output::capture::at::Watch;
use crate::output::capture::views;
use crate::pipeline::Pipeline;
use crate::pipeline::build_queue;
use crate::pipeline::builder;
use crate::pipeline::host_build::HostPipeline;
use crate::pipeline::root::{self, ViewKind};
use crate::resource::copies::PcTexture;

/// Whether a staged view a check found to differ was said.
static LIST_DIFFERED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a staged slot found readied that asked something new when
/// readied again was said.
static SEEN_DIFFERED_SAID: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The words of the table list being made on this thread, kept for the
    /// next, so making one takes one allocation, its own.
    static LIST_WORDS: std::cell::Cell<Vec<u32>> = const { std::cell::Cell::new(Vec::new()) };

    /// The keys of the records of the table list being made on this thread,
    /// kept for the next.
    static LIST_KEYS: std::cell::Cell<Vec<u64>> = const { std::cell::Cell::new(Vec::new()) };

    /// The keys of the records of a table looked up by them on this thread,
    /// kept for the next.
    static LOOKED_KEYS: std::cell::Cell<Vec<u64>> = const { std::cell::Cell::new(Vec::new()) };
}

/// A record's words where it carries the view tag, and the constant view
/// it names, address and bytes, where it is one.
type Record = (Option<(u32, u32)>, Option<(u64, u32)>);

/// The constant view, address and bytes, the record at title handle
/// `handle` names; none for another view or no record.
fn record_constant(handle: usize) -> Option<(u64, u32)> {
    if super::tables::records_once() {
        unsafe { record::read(handle, VIEW_TAG) }.and_then(|(i, g)| record::named_constant(i, g))
    } else {
        unsafe { constant_view(handle) }
    }
}

/// The title slot of entry `number` of the table from title handle `table`
/// in `heap` and the constant view, address and bytes, its record names;
/// none past the heap, for no table, or for a record of another view.
fn entry_constants(
    heap: &DescriptorHeap,
    table: Option<u64>,
    number: u32,
) -> Option<(u32, (u64, u32))> {
    let first = heap.slot(usize::try_from(table?).ok()?)?;
    let slot = first
        .checked_add(number)
        .filter(|&slot| slot < heap.count())?;
    Some((slot, record_constant(heap.handle(slot)?)?))
}

/// Whether a table's list found by its records that differed from the one
/// made for it again was said.
static BY_RECORDS_DIFFERED_SAID: AtomicBool = AtomicBool::new(false);

/// A table's list just made: its words, the keys of its records where a
/// table of the same records elsewhere may name them, and whether a staged
/// view it names shows a texture's copy or a registry texture.
#[derive(Debug)]
struct MadeList {
    /// Its words.
    words: Arc<[u32]>,
    /// Its records' keys, where a table of the same records elsewhere may
    /// name its words.
    keys: Option<Box<[u64]>>,
    /// Whether a staged view it names shows a texture.
    textures: bool,
}

/// What making the words of a table's list reads once for the list: the
/// card side and the title heap, the staged region, the moves read before
/// the words were taken with `RAVANA_RECORD_SLOTS`, the memory table's
/// answers, the frame, the switches the making reads, the slots the card
/// mirrors, the table's first title slot and how many of its descriptors
/// lie in the heap, and the null slot.
#[derive(Clone, Copy)]
struct Making<'a> {
    /// The card side of the view heap.
    pc: &'a PcHeap,
    /// The title view heap.
    heap: &'a DescriptorHeap,
    /// The staged region of the card side, when it has one.
    region: Option<&'a staged::Region>,
    /// The moves read before the words were taken, with
    /// `RAVANA_RECORD_SLOTS`.
    moves: Option<Moves>,
    /// The memory table's answers.
    answers: u64,
    /// The frame.
    frame: u64,
    /// Whether records are read once, `RAVANA_RECORDS_ONCE`.
    records_once: bool,
    /// Whether staged views stand for mirrored slots showing older
    /// records, `RAVANA_STAGED_MIRRORED`.
    mirroring: bool,
    /// Whether lists found by their records are checked,
    /// `RAVANA_LISTS_BY_RECORDS_CHECK`.
    checked: bool,
    /// The title slots the card mirrors.
    mirrored: u32,
    /// The table's first title slot.
    first_title: u32,
    /// How many of the table's descriptors lie in the heap.
    inside: u32,
    /// The null slot.
    null: u32,
}

impl<'a> Making<'a> {
    /// The making of the words of a table's list from title slot
    /// `first_title` of `heap`, whose card side is `pc`, `inside` of its
    /// descriptors lying in the heap, `null` the null slot, read now.
    fn now(
        (pc, heap): (&'a PcHeap, &'a DescriptorHeap),
        (first_title, inside): (u32, u32),
        null: u32,
    ) -> Self {
        Self {
            pc,
            heap,
            region: pc.staged(),
            moves: super::lists::record_slots().then(Moves::now),
            answers: table::answers(),
            frame: crate::queue::presents(),
            records_once: super::tables::records_once(),
            mirroring: staged::mirrored(),
            checked: super::lists::check_on(),
            mirrored: pc.sizing().mirrored,
            first_title,
            inside,
            null,
        }
    }
}

/// The word a table's list gives one entry, with what bears on the list:
/// the key of the entry's record where the entry lies in the heap, whether
/// the word is the table's own alone, a title slot named by its place or a
/// scratch slot made for a view other than constants, which a table of the
/// same records elsewhere may not name, and whether a staged view it names
/// shows a texture.
#[derive(Debug, Clone, Copy)]
struct EntryWord {
    /// The word.
    word: u32,
    /// The key of the entry's record, 0 for none; none past the heap.
    key: Option<u64>,
    /// Whether the word is the table's own alone.
    placed: bool,
    /// Whether a staged view it names shows a texture.
    texture: bool,
}

impl EntryWord {
    /// `word` for an entry whose record's key is `key`, none past the heap,
    /// shared by tables of the same records, naming no texture.
    const fn plain(word: u32, key: Option<u64>) -> Self {
        Self {
            word,
            key,
            placed: false,
            texture: false,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The words the lists made on this test thread made for their entries.
    pub(crate) static WORDS_MADE_TESTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };

    /// The entries the lists on this test thread readied.
    pub(crate) static READIED_TESTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A table's list as a bind had it: its words, the key the list holds it
/// under, when its views were last made readable, whether it is new at the
/// table's place, its slots there noted as made, whether it was made now,
/// and whether it was found by its records elsewhere.
#[derive(Debug)]
struct HadList {
    /// Its words.
    words: Arc<[u32]>,
    /// The key the list holds it under.
    key: FreshKey,
    /// When its views were last made readable.
    ready: Option<ReadyAt>,
    /// Whether it is new at the table's place.
    here: bool,
    /// Whether it was made now.
    made: bool,
    /// Whether it was found by its records elsewhere.
    by_records: bool,
}

impl HadList {
    /// A list found, not made: `words` held as `key`, its views last made
    /// readable at `ready`, found by its records elsewhere, and so new at
    /// the table's place, when `by_records`.
    const fn found(
        words: Arc<[u32]>,
        key: FreshKey,
        ready: Option<ReadyAt>,
        by_records: bool,
    ) -> Self {
        Self {
            words,
            key,
            ready,
            here: by_records,
            made: false,
            by_records,
        }
    }
}

/// Counts a dispatch flagged as counted in threads as groups at `0`.
static THREAD_DIMENSIONS: Flag = Flag::new("RAVANA_THREAD_DIMENSIONS", Rule::OnUnlessZero);

/// Whether what shaders store through root unordered views is declared
/// written over the rest of the copy, brought back and kept from
/// refreshes: `RAVANA_ROOT_UAV_WRITES`, on unless 0.
static ROOT_UAV_WRITES: Flag = Flag::new("RAVANA_ROOT_UAV_WRITES", Rule::OnUnlessZero);

/// Whether an indirect execution reads its record from the copy its list
/// found the record in and a root unordered view's writes are declared over
/// the copy its bind found, neither asked of the memory table again:
/// `RAVANA_FINDS_ONCE`, on unless 0.
static FINDS_ONCE: Flag = Flag::new("RAVANA_FINDS_ONCE", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`finds_once`] says on this test thread; as the switch says
    /// where none.
    pub(crate) static FINDS_ONCE_TESTED: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Whether finds are asked once, `RAVANA_FINDS_ONCE`; in tests the test
/// thread's word first.
fn finds_once() -> bool {
    #[cfg(test)]
    if let Some(tested) = FINDS_ONCE_TESTED.get() {
        return tested;
    }
    FINDS_ONCE.on()
}

/// Calls recorded on the card, then indirect executions among them, by
/// [`RAN`] and [`INDIRECT`].
static CALLS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The place in [`CALLS`] of calls recorded on the card.
const RAN: usize = 0;

/// The place in [`CALLS`] of indirect executions recorded on the card.
const INDIRECT: usize = 1;

thread_local! {
    /// This thread's counts not yet added to [`CALLS`].
    static HELD_CALLS: crate::output::tally::Held<2> =
        const { crate::output::tally::Held::new() };
}

/// Counts a call recorded on the card, an indirect execution when
/// `indirect`, held on this thread a while.
fn count_ran(indirect: bool) {
    crate::output::tally::add(&HELD_CALLS, &CALLS, RAN);
    if indirect {
        crate::output::tally::add(&HELD_CALLS, &CALLS, INDIRECT);
    }
}

/// Calls dropped.
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Whether a pipeline that does not fit its call was said.
static MISFIT_SAID: AtomicBool = AtomicBool::new(false);

/// Whether an indirect mesh dispatch was said.
static INDIRECT_MESH_SAID: AtomicBool = AtomicBool::new(false);

/// Whether rectangles not drawn were said.
static RECTANGLES_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a dispatch cut to what the card takes was said.
static CUT_SAID: AtomicBool = AtomicBool::new(false);

/// Whether an indirect signature not run was said.
static SIGNATURE_SAID: AtomicBool = AtomicBool::new(false);

/// The console's argument type of a dispatch in one pass, run as a
/// dispatch.
const ONE_PASS_DISPATCH: u32 = 105;

/// Whether a root unordered-access view over a copy shaders cannot write
/// was said.
static UNWRITABLE_SAID: AtomicBool = AtomicBool::new(false);

/// The largest constant view a slot makes: what a shader can index.
const MOST_CONSTANT: u32 = 65_536;

/// Declares the copy holding title `address` on `host` written by the
/// shaders of `list` from `address` to its end, spec 01 3.7, as a root
/// unordered view of a program that stores reaches all of it; nothing
/// where no copy holds it. The range is declared after the view's own
/// refresh, as `HostList::find` asked it when the view was bound. With
/// `RAVANA_FINDS_ONCE` the copy is the one the bind found, through the
/// list's kept answers, else it is asked of the memory table again: both
/// answer the address from it to its copy's end alike.
pub(crate) fn declare_root(host: &Host, list: &mut HostList, address: u64) {
    let found = if finds_once() {
        list.copy_at(host, address, 0)
    } else {
        table::find(host, address, 1)
    };
    let Some(copy) = found else {
        return;
    };
    let (start, bytes) = copy.range();
    if let Some(rest) = (start + bytes)
        .checked_sub(address)
        .filter(|&rest| rest > 0)
    {
        list.declare_written(&copy, address, rest);
    }
}

/// Calls recorded on the card and calls dropped so far.
pub fn counts() -> (u64, u64) {
    (
        CALLS[RAN].load(Ordering::Relaxed),
        DROPPED.load(Ordering::Relaxed),
    )
}

/// Indirect executions recorded on the card so far.
pub fn indirect_executions() -> u64 {
    CALLS[INDIRECT].load(Ordering::Relaxed)
}

/// What a bind records, on a PC list, leaving unsent what the list holds
/// already where it is given what the list was given,
/// [`super::sent::Sent`].
#[derive(Debug)]
struct CardRecorder<'a> {
    /// The PC list.
    list: ID3D12GraphicsCommandList,
    /// What the list was given last of the bind state, when kept.
    sent: Option<&'a mut super::sent::Sent>,
}

impl Recorder for CardRecorder<'_> {
    fn heaps(&mut self, heaps: [&ID3D12DescriptorHeap; 2]) {
        if self
            .sent
            .as_deref_mut()
            .is_some_and(|sent| !sent.heaps(heaps))
        {
            return;
        }
        let set: [ManuallyDrop<Option<ID3D12DescriptorHeap>>; 2] =
            heaps.map(|heap| ManuallyDrop::new(Some(unsafe { std::mem::transmute_copy(heap) })));
        let slice = unsafe {
            std::slice::from_raw_parts(set.as_ptr().cast::<Option<ID3D12DescriptorHeap>>(), 2)
        };
        unsafe { self.list.SetDescriptorHeaps(slice) };
    }

    fn root_signature(&mut self, compute: bool, root: &ID3D12RootSignature) {
        if self
            .sent
            .as_deref_mut()
            .is_some_and(|sent| !sent.root(compute, root))
        {
            return;
        }
        if compute {
            unsafe { self.list.SetComputeRootSignature(root) };
        } else {
            unsafe { self.list.SetGraphicsRootSignature(root) };
        }
    }

    fn pipeline(&mut self, pipeline: &ID3D12PipelineState) {
        if self
            .sent
            .as_deref_mut()
            .is_some_and(|sent| !sent.pipeline(pipeline))
        {
            return;
        }
        unsafe { self.list.SetPipelineState(pipeline) };
    }

    fn bind(&mut self, compute: bool, bind: Bind) {
        let unsent = match (&bind, self.sent.as_deref_mut()) {
            (
                &Bind::View {
                    parameter,
                    kind,
                    gpu,
                },
                Some(sent),
            ) => !sent.view(compute, parameter, kind, gpu),
            (&Bind::Table { parameter, gpu }, Some(sent)) => !sent.table(compute, parameter, gpu),
            _ => false,
        };
        if unsent {
            return;
        }
        let list = &self.list;
        match bind {
            Bind::Constants { parameter, words } => {
                let (offset, sent) = match self.sent.as_deref_mut() {
                    Some(held) => match held.words(compute, parameter, &words) {
                        Some(span) => span,
                        None => return,
                    },
                    None => (0, words.as_slice()),
                };
                let count = u32::try_from(sent.len()).unwrap_or(0);
                let data = sent.as_ptr().cast();
                if compute {
                    unsafe { list.SetComputeRoot32BitConstants(parameter, count, data, offset) };
                } else {
                    unsafe { list.SetGraphicsRoot32BitConstants(parameter, count, data, offset) };
                }
            }
            Bind::View {
                parameter,
                kind,
                gpu,
            } => match (kind, compute) {
                (ViewKind::Cbv, true) => unsafe {
                    list.SetComputeRootConstantBufferView(parameter, gpu);
                },
                (ViewKind::Cbv, false) => unsafe {
                    list.SetGraphicsRootConstantBufferView(parameter, gpu);
                },
                (ViewKind::Srv, true) => unsafe {
                    list.SetComputeRootShaderResourceView(parameter, gpu);
                },
                (ViewKind::Srv, false) => unsafe {
                    list.SetGraphicsRootShaderResourceView(parameter, gpu);
                },
                (ViewKind::Uav, true) => unsafe {
                    list.SetComputeRootUnorderedAccessView(parameter, gpu);
                },
                (ViewKind::Uav, false) => unsafe {
                    list.SetGraphicsRootUnorderedAccessView(parameter, gpu);
                },
            },
            Bind::Table { parameter, gpu } => {
                let handle = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu };
                if compute {
                    unsafe { list.SetComputeRootDescriptorTable(parameter, handle) };
                } else {
                    unsafe { list.SetGraphicsRootDescriptorTable(parameter, handle) };
                }
            }
        }
    }

    fn vertex_buffers(&mut self, views: &[D3D12_VERTEX_BUFFER_VIEW]) {
        if self
            .sent
            .as_deref_mut()
            .is_some_and(|sent| !sent.vertex(views))
        {
            return;
        }
        unsafe { self.list.IASetVertexBuffers(0, Some(views)) };
    }

    fn index_buffer(&mut self, view: &D3D12_INDEX_BUFFER_VIEW) {
        if self
            .sent
            .as_deref_mut()
            .is_some_and(|sent| !sent.index(view))
        {
            return;
        }
        unsafe { self.list.IASetIndexBuffer(Some(view)) };
    }
}

/// The title's heaps as a bind asks for them, on a PC list.
pub(crate) struct CardHeaps<'a> {
    /// The host the heaps are on.
    pub(crate) host: &'a Host,
    /// The PC list that holds the scratch slots it takes.
    pub(crate) list: &'a mut HostList,
    /// The title view and sampler heaps bound, 0 for none.
    pub(crate) title: [usize; 2],
}

/// The title heap object at `heap`.
///
/// # Safety
///
/// `heap` is a live title descriptor heap.
unsafe fn title_heap<'a>(heap: usize) -> &'a DescriptorHeap {
    unsafe { Object::<DescriptorHeap>::state(std::ptr::with_exposed_provenance::<c_void>(heap)) }
}

impl CardHeaps<'_> {
    /// Notes on the list, with `RAVANA_RACED_CONSTANTS=1`, that a bind
    /// reads `size` bytes of constants at title `address` in place, where
    /// they lie in the fed heap, `crate::list::raced`.
    fn note_raced(&mut self, address: u64, size: u32) {
        if crate::list::raced::on()
            && crate::memory::feed::on()
            && crate::memory::feed::holds(address, u64::from(size).max(1))
        {
            self.list.raced.note(address, size);
        }
    }

    /// The title view heap bound and its PC heap, when there are both, the
    /// PC heap borrowed, as the list keeps it while it may run.
    fn view_heap(&self) -> Option<(&'static DescriptorHeap, &'static PcHeap)> {
        let views = self.title[0];
        if views == 0 {
            return None;
        }
        let heap: &'static DescriptorHeap = unsafe { title_heap(views) };
        Some((heap, heap.card_ref()?))
    }

    /// Makes the view of title slot `title_slot` of `heap` into slot
    /// `pc_slot` of `pc`, a scratch slot of a table made afresh: a constant
    /// view where its copy holds it when that is on 256 bytes with room for
    /// the view and constants are bound in place, `super::constants`,
    /// else over a copy of its bytes on 256 filled into the list's scratch
    /// at submission, as the PC wants constant buffers there where the
    /// console has 16, and a null one when there is no scratch; any other
    /// as the PC heap makes it, a texture's over its copy at once, as the
    /// draw's list asks for the upload in its own submission. The copy the
    /// list brings up to date for the whole view can be another than the
    /// one its first byte showed on 256 (a buffer taken as the card's, say),
    /// so a view is bound only where that copy holds all of it at the same
    /// card address, and filled otherwise: the PC refuses a constant view
    /// off 256 bytes, and a copy's buffer past its end holds no game bytes.
    ///
    /// With `kept`, a slot of the heap of kept tables, the view is made
    /// there too, and the entry's rest given back when the kept table can
    /// stand for it: a view made whole, or a constant view in its copy,
    /// never one over bytes filled into the list's scratch.
    fn make_fresh_slot(
        &mut self,
        pc: &PcHeap,
        heap: &DescriptorHeap,
        (title_slot, pc_slot): (u32, u32),
        kept: Option<D3D12_CPU_DESCRIPTOR_HANDLE>,
    ) -> Option<super::kept_tables::Rest> {
        let constant = heap
            .handle(title_slot)
            .and_then(|handle| unsafe { constant_view(handle) });
        let Some((address, size)) = constant else {
            let Some(at) = kept else {
                let (_, shown) = make_slot_at(self.host, pc, heap, title_slot, pc_slot, true);
                self.list.keep_shown(shown);
                return None;
            };
            let made = make_slot_kept(self.host, pc, heap, (title_slot, pc_slot), at);
            self.list.keep_shown(made.shown.clone());
            let stride = made.whole?;
            let held = made.shown;
            let answers = if matches!(held, Some(crate::descriptor::pc::Held::Memory(_))) {
                table::answers()
            } else {
                0
            };
            return Some(super::kept_tables::Rest {
                stride,
                held,
                answers,
            });
        };
        let bytes = size.clamp(1, MOST_CONSTANT).next_multiple_of(256);
        let slot = pc.cpu(pc_slot).ptr;
        let place = constants::place(self.locate(address), u64::from(bytes), constants::aligned());
        let found = match place {
            constants::Place::InCopy(_) => self.list.find(self.host, address, u64::from(bytes)),
            _ => None,
        };
        let settled = constants::settled(place, found, u64::from(bytes));
        constants::counted(settled);
        let found = match settled {
            constants::Place::InCopy(gpu) => Some(gpu),
            _ => None,
        };
        let in_copy = found.is_some();
        if in_copy {
            self.note_raced(address, size.clamp(1, MOST_CONSTANT));
        }
        let gpu = found.or_else(|| {
            self.list.fill_for_slot(
                self.host,
                (address, u64::from(bytes)),
                (slot, bytes, size.clamp(1, MOST_CONSTANT)),
            )
        });
        let description = gpu.map(|gpu| D3D12_CONSTANT_BUFFER_VIEW_DESC {
            BufferLocation: gpu,
            SizeInBytes: bytes,
        });
        let described = description
            .as_ref()
            .map(|description| &raw const *description);
        let device = self.host.device();
        unsafe { device.CreateConstantBufferView(described, pc.cpu(pc_slot)) };
        let stride = slot_word(
            Some(&TitleView::Constant { address, size }),
            constants_marked(),
        );
        pc.set_stride(pc_slot, stride);
        pc.note_null(
            pc_slot,
            if described.is_some() {
                0
            } else {
                super::null_reads::UNFIT
            },
        );
        let at = kept.filter(|_| in_copy)?;
        unsafe { device.CreateConstantBufferView(described, at) };
        Some(super::kept_tables::Rest {
            stride,
            held: None,
            answers: table::answers(),
        })
    }

    /// Makes the `count` slots of a table made afresh from title slot
    /// `first_title` of `heap` into slots `first` on of `pc`: with
    /// `RAVANA_KEPT_TABLES=1` copied in from the table another list kept of
    /// the same records, `hash`, where one stands, else made and kept when
    /// every entry can be; else each made.
    fn fresh_slots(
        &mut self,
        pc: &PcHeap,
        heap: &DescriptorHeap,
        (hash, count): (u64, u32),
        (first_title, first): (u32, u32),
    ) {
        let kept = super::kept_tables::on().then_some((hash, count));
        let host = self.host;
        let list = &mut *self.list;
        let copied = kept.is_some_and(|key| {
            super::kept_tables::copy_into(host, key, (pc, first), |number, rest| {
                pc.set_stride(first + number, rest.stride);
                pc.note_null(first + number, 0);
                list.keep_shown(rest.held.clone());
            })
        });
        if copied {
            if let Some(key) = kept.filter(|_| super::kept_tables::check_due()) {
                self.check_kept_table(pc, heap, key, (first_title, first));
            }
            return;
        }
        let run = kept.and_then(|key| super::kept_tables::reserve(self.host, key));
        let mut rests = Vec::new();
        let mut whole = run.is_some();
        for number in 0..count {
            let at = run
                .filter(|_| whole)
                .and_then(|run| run.at(self.host, number));
            let rest = self.make_fresh_slot(pc, heap, (first_title + number, first + number), at);
            match rest {
                Some(rest) if whole => rests.push(rest),
                _ => whole = false,
            }
        }
        match run {
            Some(run) if whole => super::kept_tables::publish(self.host, run, rests),
            Some(run) => super::kept_tables::abandon(self.host, run),
            None => {}
        }
    }

    /// The kept table of records `key` just copied into slots `first` on of
    /// `pc`, checked: each entry made again from title slot `first_title` on
    /// of `heap` into those slots and, beside, into a run of the heap of
    /// kept tables, and compared with the kept table, which a difference
    /// lets go; the slots show the views made.
    fn check_kept_table(
        &mut self,
        pc: &PcHeap,
        heap: &DescriptorHeap,
        key: (u64, u32),
        (first_title, first): (u32, u32),
    ) {
        let Some(run) = super::kept_tables::reserve(self.host, key) else {
            return;
        };
        let made: Vec<Option<super::kept_tables::Rest>> = (0..key.1)
            .map(|number| {
                let at = run.at(self.host, number);
                self.make_fresh_slot(pc, heap, (first_title + number, first + number), at)
            })
            .collect();
        super::kept_tables::compare(self.host, run, &made);
        super::kept_tables::abandon(self.host, run);
    }

    /// Makes the view of title slot `slot` of `heap`, whose card side is
    /// `pc`, readable by the list's commands. `handle` is the slot's record,
    /// and `stores` says whether a storing stage reads it. Constant views are
    /// skipped, because their table fills them. So are views the list
    /// readied since their inputs last changed. With `RAVANA_RECORDS_ONCE=1`
    /// the record is read once, and decoded once unless its staged view
    /// kept what readying it takes, `RAVANA_STAGED_READY`: the view the list
    /// found is live while the list is. Otherwise it is read again for the
    /// constant check and again for the view. What a view readied rests on
    /// is noted with it. Returns what the view depends on.
    fn ready_entry(
        &mut self,
        (pc, heap, slot): (&PcHeap, &DescriptorHeap, u32),
        handle: usize,
        stores: bool,
    ) -> Rests {
        if super::tables::records_once() {
            let words = unsafe { record::read(handle, VIEW_TAG) };
            let key = words.map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i));
            if words.is_some_and(|(i, g)| record::named_constant(i, g).is_some()) {
                return Rests::Memory;
            }
            if let Some(rests) = self.list.readied(key, stores) {
                return rests;
            }
            let readying = self.list.readying();
            let kept = pc
                .staged()
                .and_then(|region| region.kept(key, &self.list.live, readying.answers()));
            let rested = if let Some(kept) = kept {
                let (view, held) = unsafe { kept.parts() };
                let parts = (view, held, kept.span());
                let rests = readable_kept(self.host, self.list, (heap, slot), parts, stores);
                self.list.rested(readying, rests, Some(view))
            } else {
                let view = words.and_then(|(i, g)| crate::descriptor::table::decode(i, g));
                let rests =
                    readable_decoded(self.host, self.list, (heap, slot), view.as_ref(), stores);
                self.list.rested(readying, rests, view.as_ref())
            };
            let rests = rested.kind();
            self.list.rests(key, stores, rested);
            return rests;
        }
        let key = unsafe { record::read(handle, VIEW_TAG) }
            .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i));
        if unsafe { constant_view(handle) }.is_some() {
            return Rests::Memory;
        }
        if let Some(rests) = self.list.readied(key, stores) {
            return rests;
        }
        self.ready_record(key, (heap, slot), Some(handle), stores)
    }

    /// Makes the view of title slot `slot` of `heap`, whose record `key`
    /// lies at `handle`, readable by the list's commands as
    /// [`crate::descriptor::pc::readable`] makes it, its record decoded
    /// where it lies, nothing for no handle, for a storing stage or not as
    /// `stores` says, and notes what it rests on with it. Returns what the
    /// view depends on.
    fn ready_record(
        &mut self,
        key: u64,
        (heap, slot): (&DescriptorHeap, u32),
        handle: Option<usize>,
        stores: bool,
    ) -> Rests {
        let readying = self.list.readying();
        let view = handle.and_then(|handle| unsafe { crate::descriptor::write::view_at(handle) });
        let rests = readable_decoded(self.host, self.list, (heap, slot), view.as_ref(), stores);
        let rested = self.list.rested(readying, rests, view.as_ref());
        let rests = rested.kind();
        self.list.rests(key, stores, rested);
        rests
    }

    /// Makes the view of title slot `slot` of `heap`, whose card side is
    /// `pc` and whose record lies at `handle`, readable by the list's
    /// commands where the list names staged slot `word` of `region` for it,
    /// the list's serial there being `serial`, for a storing stage or not
    /// as `stores` says, `RAVANA_STAGED_SEEN`: nothing where the list
    /// readied the slot already and what keeps it ready stands; else a
    /// buffer view readied from the view made into the slot, which the slot
    /// shows while the list is live, and a constant view left to its
    /// table, the slot noted as readied with what keeps it so, the buffer
    /// object behind a copy fed on the card noted too; any other view
    /// readied from its record as [`CardHeaps::ready_entry`] readies it.
    /// With `RAVANA_STAGED_SEEN_CHECK=1`, a slot found readied is readied
    /// again and what that asked compared. Returns what the view depends on.
    fn ready_staged(
        &mut self,
        (pc, heap, slot): (&PcHeap, &DescriptorHeap, u32),
        handle: usize,
        (region, serial, word): (&staged::Region, u64, u32),
        stores: bool,
    ) -> Rests {
        let under = (region.id(), serial);
        let n = word.saturating_sub(region.span().0);
        if self
            .list
            .seen
            .ready(under, n, (stores, self.list.scratch.written()))
        {
            if super::seen::check_on() {
                self.check_staged(region, word, stores);
            }
            return Rests::Memory;
        }
        let Some(named) = region.named(word, &self.list.live) else {
            return self.ready_entry((pc, heap, slot), handle, stores);
        };
        let (constant, view, held, span) = unsafe { named.parts() };
        let written = self.list.scratch.written();
        if constant {
            self.list
                .seen
                .readied(under, n, (Lasts::List, true), written);
            return Rests::Memory;
        }
        let (Some(view), Some(crate::descriptor::pc::Held::Memory(copy))) = (view, held) else {
            return self.ready_entry((pc, heap, slot), handle, stores);
        };
        let Some(unordered) = readable_staged(self.list, view, (copy, span), stores) else {
            return self.ready_entry((pc, heap, slot), handle, stores);
        };
        let lasts = if copy.is_fed() {
            if let Some(object) = copy.object() {
                self.list.seen.read_object(object);
            }
            Lasts::List
        } else {
            Lasts::Written
        };
        super::seen::note_readied();
        self.list
            .seen
            .readied(under, n, (lasts, !unordered || stores), written);
        Rests::Memory
    }

    /// Makes the views of the entries `read` of `table` its program reads,
    /// those of its entries in the heap but those its records read by
    /// address, `given`, from title slot `first_title` of
    /// `heap`, whose card side is `pc`, on, readable by the list's commands
    /// as its list `words` names them, the list held as `key`, `null` the
    /// null slot: a slot the PC heap mirrors that the list names in place
    /// made again for the draw; the views of the entries the list readied
    /// at `ready` not readied again where nothing they rest on moved, as
    /// the readying of another program's entries stands for those alone,
    /// else a staged slot through what the list readied there,
    /// `RAVANA_STAGED_SEEN`, the buffer objects such slots read noted open
    /// again first where a lock opened since, and any other entry as
    /// [`CardHeaps::ready_entry`] readies it, the table noted as readied at
    /// the stamp read before for the entries readied then and now.
    fn ready_listed(
        &mut self,
        (pc, heap): (&PcHeap, &DescriptorHeap),
        (table, given): (&Fresh<'_>, &Given),
        (read, first_title, null): (Reads<'_>, u32, u32),
        (words, key, ready): (&[u32], &FreshKey, Option<ReadyAt>),
    ) {
        let telling = views::telling();
        let mut by_address = ByAddress::of(table.plan);
        let mut by_record = given.walk();
        let seen_in = if super::seen::on() {
            self.list.seen_opened();
            pc.staged().and_then(|region| {
                region
                    .serial(&self.list.live)
                    .map(|serial| (region, serial))
            })
        } else {
            None
        };
        let before = self.list.ready_stamp(None);
        let by_kind = super::tables::ready_by_kind();
        let mut owing = Owing::begin(before, ready, (table.stores, by_kind));
        for number in read {
            let slot = first_title + number;
            let Some(handle) = heap.handle(slot) else {
                continue;
            };
            if by_address.at(number) || by_record.at(number) {
                if owing.owes(number) {
                    owing.readied(number, Rests::Memory);
                }
                if telling {
                    unsafe { views::slot(self.list.number(), handle) };
                }
                continue;
            }
            let place = usize::try_from(number).unwrap_or(usize::MAX);
            let word = words.get(place).copied();
            if word == Some(slot) {
                readied_by_list(|| rebuild_slot(self.host, pc, heap, slot, true));
            }
            if owing.owes(number) {
                #[cfg(test)]
                READIED_TESTED.set(READIED_TESTED.get() + 1);
                let staged = word
                    .zip(seen_in)
                    .filter(|&(word, (region, _))| word != null && region.holds(word));
                let rests = match staged {
                    Some((word, (region, serial))) => self.ready_staged(
                        (pc, heap, slot),
                        handle,
                        (region, serial, word),
                        table.stores,
                    ),
                    None => self.ready_entry((pc, heap, slot), handle, table.stores),
                };
                owing.readied(number, rests);
            }
            if telling {
                unsafe { views::slot(self.list.number(), handle) };
            }
        }
        if owing.any()
            && let Some(stamp) = self.list.ready_stamp(before)
        {
            self.list
                .listed
                .readied(key, owing.ready_at(stamp, table.stores));
        }
    }

    /// Readies again staged slot `word` of `region`, which the list found
    /// readied, for a storing stage or not as `stores` says, and counts it,
    /// the first said, where that asked something new of the copy the slot
    /// shows: another step, a wider range or a range its shaders write,
    /// `RAVANA_STAGED_SEEN_CHECK=1`.
    fn check_staged(&mut self, region: &staged::Region, word: u32, stores: bool) {
        let Some(named) = region.named(word, &self.list.live) else {
            return;
        };
        let (_, view, held, span) = unsafe { named.parts() };
        let (Some(view), Some(crate::descriptor::pc::Held::Memory(copy))) = (view, held) else {
            return;
        };
        super::seen::note_checked();
        let before = self.list.asks_of(copy);
        let _ = readable_staged(self.list, view, (copy, span), stores);
        let after = self.list.asks_of(copy);
        if after != before {
            super::seen::note_differed();
            if !SEEN_DIFFERED_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", word, stores, ?before, ?after, "a staged slot a list found readied asked something new when readied again (RAVANA_STAGED_SEEN_CHECK; the first is said)");
            }
        }
    }

    /// The words of the list of `table`, read through lists, from title slot
    /// `first_title` of `heap`, `inside` of its descriptors lying in the
    /// heap, each naming the slot of `pc` that shows the descriptor's view,
    /// those of the entries [`Listing`] gives made as
    /// [`CardHeaps::entry_word`] makes each, the null slot `null` for the
    /// rest, `RAVANA_LIST_WORDS_READ`, and for the entries `given` whose
    /// records read by address, their key 0 as the list's key leaves their
    /// records out; and whether a staged view it names
    /// shows a texture's copy or a registry texture. With `keep`, the keys
    /// of the records of the entries made too, 0 for a slot of none, where
    /// the table lies whole in the heap and the list names no slot by its
    /// place and no view that can go unseen: no title slot where it lies and
    /// no scratch slot but a constant view's, so a table of the same records
    /// elsewhere may name the same words while the moves they stand on stand
    /// and no texture of theirs went. None when no scratch slot can be had.
    fn list_words(
        &mut self,
        (pc, heap): (&PcHeap, &DescriptorHeap),
        (table, given): (&Fresh<'_>, &Given),
        (first_title, inside): (u32, u32),
        (null, keep): (u32, bool),
    ) -> Option<MadeList> {
        let making = Making::now((pc, heap), (first_title, inside), null);
        let mut by_address = ByAddress::of(table.plan);
        let mut by_record = given.walk();
        let mut words = LIST_WORDS.take();
        words.clear();
        words.resize(usize::try_from(table.count).ok()?, null);
        let mut keys = LIST_KEYS.take();
        keys.clear();
        let mut anywhere = keep && inside == table.count;
        let mut textures = false;
        for number in Listing::of(table, table.count) {
            let made = if by_record.at(number) {
                EntryWord::plain(null, Some(0))
            } else {
                self.entry_word(&making, number, by_address.at(number))?
            };
            keys.extend(made.key);
            anywhere &= !made.placed;
            textures |= made.texture;
            if let Some(word) = words.get_mut(usize::try_from(number).ok()?) {
                *word = made.word;
            }
            #[cfg(test)]
            WORDS_MADE_TESTED.set(WORDS_MADE_TESTED.get() + 1);
        }
        let made = MadeList {
            words: Arc::from(words.as_slice()),
            keys: anywhere.then(|| Box::from(keys.as_slice())),
            textures,
        };
        LIST_WORDS.set(words);
        LIST_KEYS.set(keys);
        Some(made)
    }

    /// The word a table's list gives its entry `number`, its making read
    /// once for the list as `making` holds, the entry's constants read by
    /// address where `given`: the null slot past the heap and for a
    /// descriptor of no record; an entry whose constant buffer the table's
    /// program reads as a root constant view, `RAVANA_LISTS_BY_ADDRESS`, the
    /// null slot too, no view made for it; a constant view the staged one
    /// over the copy holding it on 256 bytes ([`CardHeaps::staged_constant`]),
    /// or one made into a scratch slot of the list as a table made afresh
    /// makes it, over constants filled into its scratch; a title slot the PC
    /// heap mirrors, itself; any other the staged view of its record, made
    /// the first time a list asks for it, or into a scratch slot of the list
    /// where it cannot be staged. None when no scratch slot can be had.
    fn entry_word(&mut self, making: &Making<'_>, number: u32, given: bool) -> Option<EntryWord> {
        let Making {
            pc,
            heap,
            region,
            null,
            ..
        } = *making;
        let title_slot = making.first_title + number;
        let Some(handle) = heap.handle(title_slot).filter(|_| number < making.inside) else {
            return Some(EntryWord::plain(null, None));
        };
        let read = unsafe { record::read(handle, VIEW_TAG) };
        let key = read.map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i));
        let constant = if making.records_once {
            read.and_then(|(i, g)| record::named_constant(i, g))
        } else {
            unsafe { constant_view(handle) }
        };
        if given {
            return Some(EntryWord::plain(null, Some(key)));
        }
        let in_slot = constant.is_none() && title_slot < making.mirrored;
        if in_slot
            && (key == 0
                || region.is_none()
                || !making.mirroring
                || pc.built_key(title_slot) == key)
        {
            return Some(EntryWord {
                placed: true,
                ..EntryWord::plain(title_slot, Some(key))
            });
        }
        if key == 0 {
            return Some(EntryWord::plain(null, Some(key)));
        }
        let found = self.staged_or_named(
            (pc, heap, region),
            (title_slot, handle, key),
            (read, constant),
            (making.frame, making.answers, making.moves),
        );
        let made = match found {
            Some((slot, texture)) => {
                if in_slot {
                    staged::named_for_mirrored();
                }
                EntryWord {
                    texture,
                    ..EntryWord::plain(slot, Some(key))
                }
            }
            None if in_slot => EntryWord {
                placed: true,
                ..EntryWord::plain(title_slot, Some(key))
            },
            None => {
                let slot = self.list.take_from(pc, 1, || heap.made_card_side())?;
                self.make_fresh_slot(pc, heap, (title_slot, slot), None);
                if making.checked {
                    self.list.listed.made_for(slot, constant);
                }
                EntryWord {
                    placed: constant.is_none(),
                    ..EntryWord::plain(slot, Some(key))
                }
            }
        };
        Some(made)
    }

    /// The word the list of `plan`'s table of `count` descriptors from
    /// title handle `table` gives its entry `number`, made now as
    /// [`CardHeaps::list_words`] makes it, for a reader of an entry the
    /// list made no word for, `RAVANA_LIST_WORDS_READ`: the passes after a
    /// program that look in its tables. None when the view heap bound does
    /// not hold the table's start or no scratch slot can be had.
    pub(crate) fn listed_word(
        &mut self,
        (table, count): (u64, u32),
        plan: &SlotPlan,
        number: u32,
    ) -> Option<u32> {
        let (heap, pc) = self.view_heap()?;
        let first_title = heap.slot(usize::try_from(table).ok()?)?;
        let inside = count.min(heap.count() - first_title);
        let null = self.host.views().null_slot();
        let making = Making::now((pc, heap), (first_title, inside), null);
        let made = self.entry_word(&making, number, plan.by_address(number))?;
        Some(made.word)
    }

    /// [`CardHeaps::staged_found`], with `RAVANA_RECORD_SLOTS`, the moves
    /// read before the list's words were taken being `moves`: for a record
    /// of no constant view, the staged slot the list found for it while the
    /// moves stood there, named again with no look at the region and
    /// counted, as no move came since; else the one found, noted for the
    /// record where its view shows no texture.
    fn staged_or_named(
        &mut self,
        (pc, heap, region): (&PcHeap, &DescriptorHeap, Option<&staged::Region>),
        (title_slot, handle, key): (u32, usize, u64),
        (read, constant): Record,
        (frame, answers, moves): (u64, u64, Option<Moves>),
    ) -> Option<(u32, bool)> {
        let moves = moves.filter(|_| constant.is_none());
        if let Some(moves) = moves
            && let Some(slot) = self.list.listed.record_slot(key, moves)
        {
            staged::named_again();
            return Some((slot, false));
        }
        let found = self.staged_found(
            (pc, heap, region),
            (title_slot, handle, key),
            (read, constant),
            (frame, answers),
        );
        if let (Some(moves), Some((slot, false))) = (moves, found) {
            self.list.listed.found_slot(key, slot, moves);
        }
        found
    }

    /// The staged slot showing the view of the record `read` of key `key`
    /// at title slot `title_slot` of `heap`, whose record lies at `handle`
    /// and whose constant view is `constant` where it is one, in `region`
    /// of `pc`, at `frame` with the table's answers at `answers`, and
    /// whether it shows a texture's copy or a registry texture: a constant
    /// view over the copy holding its constants on 256 bytes
    /// ([`CardHeaps::staged_constant`]); any other view made from its
    /// record the first time a list asks for it. None where it cannot be
    /// staged.
    fn staged_found(
        &mut self,
        (pc, heap, region): (&PcHeap, &DescriptorHeap, Option<&staged::Region>),
        (title_slot, handle, key): (u32, usize, u64),
        (read, constant): Record,
        (frame, answers): (u64, u64),
    ) -> Option<(u32, bool)> {
        if let Some(view) = constant {
            let view = if super::tables::records_once() {
                Some(view)
            } else {
                unsafe { constant_view(handle) }
            };
            return self
                .staged_constant((region, pc), view, (key, frame, answers))
                .map(|slot| (slot, false));
        }
        let host = self.host;
        region?.take_shown(
            key,
            (&mut self.list.live, frame, answers, 0),
            |held, made_at, span| staged::stands(held, made_at, answers, span),
            |slot| {
                let (kept, shown) = make_slot_staged(host, pc, heap, (title_slot, slot));
                let view = read.and_then(|(i, g)| crate::descriptor::table::decode(i, g));
                let span = memory_span(view.as_ref());
                Some((shown, kept, span, view))
            },
        )
    }

    /// The list of `table`, read through lists, from title slot
    /// `first_title` of `heap`, whose card side is `pc`, `inside` of its
    /// descriptors lying in the heap, `null` the null slot, the entries
    /// `given` read by address, the table held
    /// as `key`: the one the list made for it at its place, else made. With
    /// `RAVANA_LISTS_BY_RECORDS`, the one at its place only where the moves
    /// it stands on stand, else the latest one the list made for the same
    /// records elsewhere, its keys compared whole, where it names no slot by
    /// its place and stands, else made and kept standing on the moves read
    /// before; one naming a texture's staged view only where no such
    /// texture went since. With `RAVANA_LISTS_BY_RECORDS_CHECK=1` one found
    /// by its records is made again too, and the one made used where the
    /// two differ. None when no scratch slot can be had.
    fn had_list(
        &mut self,
        (pc, heap): (&PcHeap, &DescriptorHeap),
        (table, given): (&Fresh<'_>, &Given),
        (first_title, inside, null): (u32, u32, u32),
        key: FreshKey,
    ) -> Option<HadList> {
        let shape = (first_title, inside);
        if !super::lists::by_records() {
            if let Some((words, ready)) = self.list.listed.get(&key) {
                return Some(HadList::found(words, key, ready, false));
            }
            let made = self.list_words((pc, heap), (table, given), shape, (null, false))?;
            return Some(self.keep_list((pc, heap), first_title, (key, made.words), None));
        }
        let moves = Moves::now();
        let outdated = match self.list.listed.standing(&key, moves) {
            super::lists::Standing::Stands(words, ready, textures)
                if !textures || !self.went(pc, &words) =>
            {
                super::lists::count(Had::AtPlace);
                return Some(HadList::found(words, key, ready, false));
            }
            super::lists::Standing::Stands(..) | super::lists::Standing::Moved => true,
            super::lists::Standing::Absent => false,
        };
        let records = RecordsKey {
            heap: std::ptr::from_ref(pc).addr(),
            count: table.count,
            hash: key.hash,
            written: key.written,
        };
        if inside == table.count
            && let Some(found) =
                self.by_records((heap, first_title), (table, given, &records), moves)
            && (!found.3 || !self.went(pc, &found.1))
        {
            return self.checked_list(
                (pc, heap),
                (table, given),
                (shape, null),
                (key, found, moves),
            );
        }
        let made = self.list_words((pc, heap), (table, given), shape, (null, true))?;
        super::lists::count(Had::Made);
        if outdated {
            super::lists::count(Had::Moved);
        }
        let stood = Stood {
            at: moves,
            textures: made.textures,
            records: made.keys.map(|keys| (records, keys)),
        };
        Some(self.keep_list((pc, heap), first_title, (key, made.words), Some(stood)))
    }

    /// Whether a staged view `words` name in `pc`'s region shows a
    /// texture's copy taken out or a registry texture that left since:
    /// `words` are a list's the list made, which named their staged slots
    /// while live, as it is still.
    fn went(&self, pc: &PcHeap, words: &[u32]) -> bool {
        pc.staged().is_some_and(|region| {
            words.iter().any(|&word| {
                region.holds(word)
                    && region
                        .named(word, &self.list.live)
                        .is_some_and(|named| unsafe { named.gone() })
            })
        })
    }

    /// The list the list made for the records `records` names elsewhere, as
    /// it stands at `moves`, the records of `table` read from title slot
    /// `first_title` of `heap` on to compare with its keys whole, those of
    /// the entries its list makes words for ([`Listing`]), 0 for those
    /// `given` read by address, only where a list was made for those
    /// records.
    fn by_records(
        &mut self,
        (heap, first_title): (&DescriptorHeap, u32),
        (table, given, records): (&Fresh<'_>, &Given, &RecordsKey),
        moves: Moves,
    ) -> Option<super::lists::FoundByRecords> {
        if !self.list.listed.has_records(records) {
            return None;
        }
        let mut keys = LOOKED_KEYS.take();
        keys.clear();
        let mut by_record = given.walk();
        for number in Listing::of(table, records.count) {
            let key = if by_record.at(number) {
                0
            } else {
                heap.handle(first_title + number)
                    .and_then(|handle| unsafe { record::read(handle, VIEW_TAG) })
                    .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i))
            };
            keys.push(key);
        }
        let found = self.list.listed.by_records(records, &keys, moves);
        LOOKED_KEYS.set(keys);
        found
    }

    /// The list `found`, which the list made for the records of `table`
    /// elsewhere, for the table from title slot `first_title` of `heap`,
    /// whose card side is `pc`, `inside` of its descriptors lying in the
    /// heap and `null` the null slot, held as `key`, counted; with
    /// `RAVANA_LISTS_BY_RECORDS_CHECK=1` the list is made again too and the
    /// two compared, as [`CardHeaps::same_words`] does, a difference
    /// counted, the first said, and the one made kept at the table's place
    /// and used, standing on whether a staged view it names shows a
    /// texture. None when no scratch slot can be had for the one made again.
    fn checked_list(
        &mut self,
        (pc, heap): (&PcHeap, &DescriptorHeap),
        (table, given): (&Fresh<'_>, &Given),
        ((first_title, inside), null): ((u32, u32), u32),
        (key, found, moves): (FreshKey, super::lists::FoundByRecords, Moves),
    ) -> Option<HadList> {
        let (made_as, words, ready, _) = found;
        super::lists::count(Had::ByRecords);
        if !super::lists::check_on() {
            return Some(HadList::found(words, made_as, ready, true));
        }
        let shape = (first_title, inside);
        let again = self.list_words((pc, heap), (table, given), shape, (null, false))?;
        super::lists::count(Had::Checked);
        if self.same_words(pc, first_title, (&words, &again.words)) {
            return Some(HadList::found(words, made_as, ready, true));
        }
        super::lists::count(Had::Differed);
        if !BY_RECORDS_DIFFERED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", first_title, found = ?&*words, made = ?&*again.words, "a table's list found by its records differs from the one made for it again: the one made is used (RAVANA_LISTS_BY_RECORDS_CHECK; the first is said)");
        }
        let stood = Stood {
            at: moves,
            textures: again.textures,
            records: None,
        };
        Some(self.keep_list((pc, heap), first_title, (key, again.words), Some(stood)))
    }

    /// Whether `found`, a table's list found by its records, and `again`,
    /// the list made for the table from title slot `first_title` again,
    /// name the same views in `pc`, for `RAVANA_LISTS_BY_RECORDS_CHECK`,
    /// word by word: the same slot; two of the same stride word that are
    /// slots of the list's own made for the same constant view, as one is
    /// made in a slot of its own each time; a staged view and the title slot
    /// in place, as the card's view there was made from its record since; or
    /// two staged views made from the same record at the same card address,
    /// as a view raced, or ended idle and made again, is. Both lists are
    /// the list's own, which named their staged slots while live, as it is
    /// still.
    fn same_words(&self, pc: &PcHeap, first_title: u32, (found, again): (&[u32], &[u32])) -> bool {
        let listed = &self.list.listed;
        let live = &self.list.live;
        let constants = |was: u32, now: u32| {
            pc.is_scratch(was)
                && pc.is_scratch(now)
                && listed
                    .constant_of(was)
                    .is_some_and(|view| listed.constant_of(now) == Some(view))
        };
        let staged = |number: u32, was: u32, now: u32| {
            pc.staged().is_some_and(|region| {
                region.holds(was)
                    && (now == first_title + number
                        || region
                            .named(was, live)
                            .zip(region.named(now, live))
                            .is_some_and(|(was, now)| {
                                let made = unsafe { was.made_from() };
                                made == unsafe { now.made_from() }
                            }))
            })
        };
        found.len() == again.len()
            && (0_u32..)
                .zip(found.iter().zip(again))
                .all(|(number, (&was, &now))| {
                    was == now
                        || (pc.stride(was) == pc.stride(now)
                            && (constants(was, now) || staged(number, was, now)))
                })
    }

    /// Keeps `words`, the list just made for the table held as `key` from
    /// title slot `first_title` of `heap`, whose card side is `pc`, in the
    /// list, standing on what `stood` says, its staged views checked first
    /// where a check is due: the list as had, made.
    fn keep_list(
        &mut self,
        (pc, heap): (&PcHeap, &DescriptorHeap),
        first_title: u32,
        (key, words): (FreshKey, Arc<[u32]>),
        stood: Option<Stood>,
    ) -> HadList {
        if staged::check_due() {
            self.check_list((pc, heap), &words, first_title);
        }
        self.list.listed.insert(key, Arc::clone(&words), stood);
        HadList {
            words,
            key,
            ready: None,
            here: true,
            made: true,
            by_records: false,
        }
    }

    /// The staged slot for the constant view `view` (address and size) of
    /// record `key`, where its constants lie on 256 bytes in the copy this
    /// list
    /// brings up to date for all of them, the list asking for that copy as a
    /// table made afresh asks for it: made once into `region` of `pc` over
    /// the copy, and found by every list whose own copy of them lies at the
    /// same card address while the table's answers are those it was made at,
    /// at `frame` with the answers at `answers`. None where they are filled
    /// into the list's scratch instead, or no region or slot is free.
    fn staged_constant(
        &mut self,
        (region, pc): (Option<&staged::Region>, &PcHeap),
        view: Option<(u64, u32)>,
        (key, frame, answers): (u64, u64, u64),
    ) -> Option<u32> {
        let region = region?;
        let (address, size) = view?;
        let bytes = size.clamp(1, MOST_CONSTANT).next_multiple_of(256);
        let length = u64::from(bytes);
        let place = constants::place(self.locate(address), length, constants::aligned());
        let found = match place {
            constants::Place::InCopy(_) => self.list.find(self.host, address, length),
            _ => None,
        };
        let constants::Place::InCopy(gpu) = constants::settled(place, found, length) else {
            return None;
        };
        let device = self.host.device();
        let stride = slot_word(
            Some(&TitleView::Constant { address, size }),
            constants_marked(),
        );
        let slot = region.take(
            key,
            (&mut self.list.live, frame, answers, gpu),
            |held, made_at, span| staged::stands(held, made_at, answers, span),
            |slot| {
                let description = D3D12_CONSTANT_BUFFER_VIEW_DESC {
                    BufferLocation: gpu,
                    SizeInBytes: bytes,
                };
                unsafe {
                    device.CreateConstantBufferView(Some(&raw const description), pc.cpu(slot));
                }
                pc.set_stride(slot, stride);
                pc.note_null(slot, 0);
                Some((None, true, (address, length), None))
            },
        )?;
        constants::counted(constants::Place::InCopy(gpu));
        self.note_raced(address, size.clamp(1, MOST_CONSTANT));
        Some(slot)
    }

    /// The staged views `words` name for the table from title slot
    /// `first_title` of `heap`, checked, `RAVANA_TABLE_LISTS_CHECK=1`: each
    /// made again into a scratch slot of the list as a table made afresh
    /// makes it and compared with the staged view of its record, its stride
    /// word and what it shows; a difference counted and said, and the
    /// staged view ended, so the lists after make it again, the list's own
    /// words naming it still, as the ended view waits for the list.
    fn check_list(
        &mut self,
        (pc, heap): (&PcHeap, &DescriptorHeap),
        words: &[u32],
        first_title: u32,
    ) {
        let Some(region) = pc.staged() else {
            return;
        };
        for (number, &word) in (0_u32..).zip(words) {
            let title_slot = first_title + number;
            let Some(handle) = heap.handle(title_slot).filter(|_| region.holds(word)) else {
                continue;
            };
            let key = unsafe { record::read(handle, VIEW_TAG) }
                .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i));
            let Some((_, held)) = region.shown(key).filter(|(slot, _)| *slot == word) else {
                continue;
            };
            let Some(again) = self.list.take_from(pc, 1, || heap.made_card_side()) else {
                return;
            };
            let (_, shown) = make_slot_at(self.host, pc, heap, title_slot, again, true);
            let strides = (pc.stride(word), pc.stride(again));
            let differs = strides.0 != strides.1
                || !super::kept_tables::same_held(held.as_ref(), shown.as_ref());
            staged::checked(differs);
            if differs {
                if !LIST_DIFFERED_SAID.swap(true, Ordering::Relaxed) {
                    tracing::warn!(target: "d3d12", title_slot, staged = super::kept_tables::told(held.as_ref()), made = super::kept_tables::told(shown.as_ref()), staged_stride = strides.0, made_stride = strides.1, "a staged view differs from its view made afresh: it is let go (RAVANA_TABLE_LISTS_CHECK)");
                }
                region.end_key(key);
            }
            self.list.keep_shown(shown);
        }
    }

    /// The shader buffer of the PC copy holding title `address` for a raw
    /// view, unordered where it `writes`, all of the copy from there asked
    /// to be brought up to date at submission: the address of the buffer's
    /// interface, whether shaders may write it, and the byte offset and
    /// bytes of the view in it as [`skewed`] places them; none when no copy
    /// holds it.
    fn raw_range(&mut self, address: u64, writes: bool) -> Option<(usize, bool, u64, u64)> {
        let (resource, writable, offset, rest) = self.list.raw_at(self.host, address)?;
        let (offset, rest) = skewed(offset, rest, writes)?;
        Some((resource, writable, offset, rest))
    }
}

impl Copies for CardHeaps<'_> {
    fn find(&mut self, address: u64, length: u64) -> Option<(u64, u64)> {
        self.list.find(self.host, address, length)
    }

    fn locate(&mut self, address: u64) -> Option<Held> {
        let (gpu, rest, room) = self.list.held_at(self.host, address)?;
        Some(Held { gpu, rest, room })
    }

    fn fill(&mut self, address: u64, length: u64) -> Option<u64> {
        self.list.fill(self.host, address, length)
    }
}

impl Heaps for CardHeaps<'_> {
    fn pc_heaps(&mut self, title: [usize; 2]) -> Option<[&'static ID3D12DescriptorHeap; 2]> {
        heaps_bound(self.host, self.list, title)
    }

    fn bound(&self, title: usize) -> Option<BoundHeap> {
        let heap = unsafe { title_heap(title) };
        Some(BoundHeap {
            start: u64::try_from(heap.start()).ok()?,
            descriptor: u64::from(heap.increment()),
            count: u64::from(heap.count()),
        })
    }

    fn one_view(&mut self, address: Option<u64>, writes: bool) -> Option<u64> {
        let (title, pc) = self.view_heap()?;
        let device = self.host.device();
        let range = address.and_then(|address| self.raw_range(address, writes));
        let range = range.filter(|&(_, writable, _, _)| {
            if writes && !writable && !UNWRITABLE_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", "a root unordered-access view over a copy shaders cannot write binds nothing");
            }
            writable || !writes
        });
        let (shown, first, elements) = range.map_or((0, 0, 0), |(shown, _, offset, rest)| {
            (
                shown,
                offset / 4,
                u32::try_from(rest / 4).unwrap_or(u32::MAX),
            )
        });
        let view = OneView {
            heap: std::ptr::from_ref(pc).addr(),
            address: address.unwrap_or(0),
            writes,
            resource: shown,
            first,
            elements,
        };
        if let Some(slot) = self.list.one_view(&view) {
            return Some(pc.gpu(slot));
        }
        let resource = address
            .filter(|_| shown != 0)
            .and_then(|address| self.list.copy_at(self.host, address, 0))
            .map(|copy| copy.shader_buffer().resource.clone())
            .filter(|resource| resource.as_raw().addr() == shown);
        let (view, first, elements) = if resource.is_none() && shown != 0 {
            let none = OneView {
                resource: 0,
                first: 0,
                elements: 0,
                ..view
            };
            (none, 0, 0)
        } else {
            (view, first, elements)
        };
        let resource = resource.as_ref();
        let slot = self.list.take_from(pc, 1, || title.made_card_side())?;
        let at = pc.cpu(slot);
        if writes {
            let description = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: first,
                        NumElements: elements,
                        StructureByteStride: 0,
                        CounterOffsetInBytes: 0,
                        Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                    },
                },
            };
            unsafe {
                device.CreateUnorderedAccessView(
                    resource,
                    None::<&ID3D12Resource>,
                    Some(&raw const description),
                    at,
                );
            }
        } else {
            let description = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: first,
                        NumElements: elements,
                        StructureByteStride: 0,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                    },
                },
            };
            unsafe {
                device.CreateShaderResourceView(resource, Some(&raw const description), at);
            }
        }
        self.list.keep_one_view(view, slot, resource.cloned());
        Some(pc.gpu(slot))
    }

    fn declare(&mut self, address: u64) {
        if ROOT_UAV_WRITES.on() {
            declare_root(self.host, self.list, address);
        }
    }

    fn ready(&mut self, handle: u64, dword: u32, stores: bool) {
        let Ok(address) = usize::try_from(handle.saturating_add(u64::from(dword) * 4)) else {
            return;
        };
        for title in self.title.into_iter().filter(|&heap| heap != 0) {
            let heap = unsafe { title_heap(title) };
            let Some(slot) = heap.slot(address) else {
                continue;
            };
            if let Some(pc) = heap.card_ref() {
                readied_by_list(|| rebuild_slot(self.host, pc, heap, slot, true));
            }
            if crate::list::raced::on()
                && let Some((constants, size)) = unsafe { constant_view(address) }
                && constants.is_multiple_of(256)
            {
                self.note_raced(constants, size.clamp(1, MOST_CONSTANT));
            }
            let words = unsafe { record::read(address, VIEW_TAG) };
            let key = words.map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i));
            if self.list.readied(key, stores).is_none() {
                if super::tables::records_once() {
                    let readying = self.list.readying();
                    let view = words.and_then(|(i, g)| crate::descriptor::table::decode(i, g));
                    let rests =
                        readable_decoded(self.host, self.list, (heap, slot), view.as_ref(), stores);
                    let rested = self.list.rested(readying, rests, view.as_ref());
                    self.list.rests(key, stores, rested);
                } else {
                    self.ready_record(key, (heap, slot), heap.handle(slot), stores);
                }
            }
            table_slot(heap, slot, true, self.list.backlog_batch(heap));
            unsafe { views::slot(self.list.number(), address) };
            return;
        }
    }

    fn mirrored(&self) -> Option<u32> {
        self.view_heap().map(|(_, pc)| pc.sizing().mirrored)
    }

    fn null_read(&self, handle: u64, dword: u32, pc_slot: Option<u32>) -> u8 {
        let Some((heap, pc)) = self.view_heap() else {
            return 0;
        };
        let address = handle.saturating_add(u64::from(dword) * 4);
        let address = usize::try_from(address).unwrap_or(usize::MAX);
        let title_slot = heap.slot(address);
        match pc_slot {
            Some(slot) if slot == self.host.views().null_slot() => {
                if title_slot.is_some() && unsafe { record::read(address, VIEW_TAG) }.is_none() {
                    super::null_reads::UNWRITTEN
                } else {
                    super::null_reads::PAST
                }
            }
            Some(slot) => pc.null_why(slot),
            None => title_slot.map_or(super::null_reads::PAST, |slot| pc.null_why(slot)),
        }
    }

    fn null_slot(&self) -> Option<u32> {
        self.view_heap().map(|_| self.host.views().null_slot())
    }

    fn fresh(&mut self, table: &Fresh<'_>) -> Option<u32> {
        let mut laps = Laps::begin(&FRESH_SPENT, &FRESH_HELD);
        let (heap, pc) = self.view_heap()?;
        let start = usize::try_from(table.handle).ok()?;
        let first_title = heap.slot(start)?;
        let last = usize::try_from(table.count.checked_sub(1)? * DESCRIPTOR_BYTES).ok()?;
        heap.slot(start.checked_add(last)?)?;
        let key = FreshKey {
            handle: if super::tables::by_records() {
                0
            } else {
                table.handle
            },
            count: table.count,
            hash: unsafe { records_hash_at(start, table.count) },
            written: self.list.scratch.written(),
        };
        laps.lap(FreshPart::Hashed as usize);
        let (first, made, moved, ready) =
            if let Some((first, from, ready)) = self.list.tables.get(&key) {
                (first, false, from != table.handle, ready)
            } else {
                let first = self
                    .list
                    .take_from(pc, table.count, || heap.made_card_side())?;
                self.fresh_slots(pc, heap, (key.hash, table.count), (first_title, first));
                if super::census::on() {
                    super::census::table(heap, first_title, table.count);
                }
                self.list.tables.insert(key, (first, table.handle));
                (first, true, false, None)
            };
        laps.lap(FreshPart::Found as usize);
        if made || moved {
            let made_slots = (0..table.count)
                .filter(|&number| !table.reads(number))
                .map(|number| first_title + number);
            let batch = self.list.backlog_batch(heap);
            heap_pass::table_slots(heap, made_slots, (false, false), batch);
        }
        constants::table(made);
        self.list.tables.took(table.plan.slot, first, table.count);
        let given = Given::of(table.plan, heap, (first_title, table.count));
        let read = (0..table.count)
            .filter(|&number| table.reads(number))
            .map(|number| first_title + number);
        let picked = read
            .clone()
            .filter(|&slot| !given.has_image(slot - first_title));
        let batch = self.list.backlog_batch(heap);
        heap_pass::table_slots(heap, picked.clone(), (true, false), batch);
        laps.lap(FreshPart::Noted as usize);
        if made || moved {
            for slot in picked {
                let batch = self.list.backlog_batch(heap);
                heap_pass::mirror_tabled(self.host, (pc, heap), slot, batch);
            }
        }
        laps.lap(FreshPart::Mirrored as usize);
        let before = self.list.ready_stamp(None);
        let by_kind = super::tables::ready_by_kind();
        let mut owing = Owing::begin(before, ready, (table.stores, by_kind));
        let mut by_record = given.walk();
        for slot in read {
            let Some(handle) = heap.handle(slot) else {
                continue;
            };
            let number = slot - first_title;
            if owing.owes(number) {
                let rests = if by_record.at(number) {
                    Rests::Memory
                } else {
                    self.ready_entry((pc, heap, slot), handle, table.stores)
                };
                owing.readied(number, rests);
            }
            unsafe { views::slot(self.list.number(), handle) };
        }
        if owing.any()
            && let Some(stamp) = self.list.ready_stamp(before)
        {
            self.list
                .tables
                .readied(&key, owing.ready_at(stamp, table.stores));
        }
        laps.lap(FreshPart::Readied as usize);
        first.checked_mul(DESCRIPTOR_BYTES)
    }

    fn list(&mut self, table: &Fresh<'_>) -> Option<Arc<[u32]>> {
        let mut laps = Laps::begin(&FRESH_SPENT, &FRESH_HELD);
        let (heap, pc) = self.view_heap()?;
        let null = self.host.views().null_slot();
        let count = usize::try_from(table.count).ok()?;
        let start = usize::try_from(table.handle).ok()?;
        let Some(first_title) = heap.slot(start) else {
            return Some(std::iter::repeat_n(null, count).collect());
        };
        let inside = table.count.min(heap.count() - first_title);
        if heap.handle(first_title) != Some(start) {
            let mirrored = pc.sizing().mirrored;
            let in_place = |number: u32| {
                let slot = first_title + number;
                if number < inside && slot < mirrored {
                    slot
                } else {
                    null
                }
            };
            return Some((0..table.count).map(in_place).collect());
        }
        let given = Given::of(table.plan, heap, (first_title, inside));
        let key = self.key_of(table, (start, inside), &given);
        laps.lap(FreshPart::Hashed as usize);
        let had = self.had_list(
            (pc, heap),
            (table, &given),
            (first_title, inside, null),
            key,
        )?;
        let HadList {
            words,
            key: held_as,
            ready,
            here,
            made,
            by_records,
        } = had;
        let read = Reads::of(table, inside);
        if crate::list::thin::costs_on() {
            let elsewhere = made && self.list.listed.made_elsewhere(&key);
            let listed = Listing::of(table, inside).count();
            list_counted(
                (made, elsewhere, by_records),
                (read.clone().count(), inside, listed),
            );
        }
        if super::census::on() {
            let listed = super::census::entries::Listed {
                handle: table.handle,
                slot: table.plan.slot,
                slots: (first_title, inside),
                reads: &|number| table.reads(number),
            };
            super::census::entries::table((pc, heap), &listed, (self.list.number(), made));
        }
        laps.lap(FreshPart::Found as usize);
        let (in_place, elsewhere) = listed_places(pc, read.clone(), (first_title, &words), &given);
        let mut batch = self.list.backlog_batch(heap);
        if here {
            let made_slots = read.clone().unread().map(|number| first_title + number);
            heap_pass::table_slots(heap, made_slots, (false, false), batch.as_deref_mut());
        }
        heap_pass::table_slots(
            heap,
            in_place.as_slice().iter().copied(),
            (true, false),
            batch.as_deref_mut(),
        );
        heap_pass::table_slots(
            heap,
            elsewhere.as_slice().iter().copied(),
            (true, true),
            batch,
        );
        laps.lap(FreshPart::Noted as usize);
        self.ready_listed(
            (pc, heap),
            (table, &given),
            (read, first_title, null),
            (&words, &held_as, ready),
        );
        self.list.listed.took(table.plan.slot, Arc::clone(&words));
        laps.lap(FreshPart::Readied as usize);
        Some(words)
    }

    fn place_lists(&mut self, words: &[u32]) -> Option<u64> {
        let list = &mut *self.list;
        list.listed.place(self.host, &mut list.scratch, words)
    }

    fn strides(&mut self, sweep: bool) -> Option<u64> {
        let (heap, pc) = self.view_heap()?;
        if sweep {
            let mut laps = Laps::begin(&SWEEP_SPENT, &SWEEP_HELD);
            let passed = heap_pass::buffer_pass(self.host, self.list, heap);
            laps.lap(0);
            if passed {
                unsafe { bake::frame_pass(self.host, self.list, self.title[0]) };
            }
            heap_pass::note_open_objects(self.list, heap);
        }
        pc.strides()
    }

    fn memory(&mut self, inputs: &ReadyInputs<'_>) -> Option<Ready> {
        let pc = self.view_heap()?.0.made_card_side()?;
        address::ready(self.host, self.list, &pc, inputs)
    }

    fn record_memory(&mut self) -> Option<Ready> {
        let pc = self.view_heap()?.0.made_card_side()?;
        address::bind_records(self.host, self.list, &pc)
    }

    fn image(&mut self) -> Image {
        if self.title[0] == 0 {
            return Image::default();
        }
        Image::of(unsafe { title_heap(self.title[0]) })
    }

    fn own_table(&mut self, image: &Image) -> Option<u64> {
        let (heap, _) = self.view_heap()?;
        let pc = heap.made_card_side()?;
        address::bind(self.host, self.list, &pc)?;
        records::own_table(self.host, (&pc, heap), image)
    }

    fn by_record(&self, handle: u64, dword: u32) -> bool {
        self.imaged_word(handle, dword) == Some(ravana_programs::emit::binding::BY_ADDRESS)
    }

    fn by_image(&self, handle: u64, dword: u32) -> bool {
        super::images::unreadied()
            && self
                .imaged_word(handle, dword)
                .is_some_and(|word| super::images::names_handle(word, super::images::handles()))
    }

    fn read_handles(&mut self) {
        super::images::begin(self.list);
    }

    fn zeros(&mut self) -> Option<u64> {
        stand_ins::zeros(self.host)
    }

    fn table_constants(&mut self, table: Option<u64>, number: u32) -> Option<u64> {
        let (heap, _) = self.view_heap()?;
        let Some((_, (address, size))) = entry_constants(heap, table, number) else {
            constants::rooted(constants::Rooted::Nothing);
            return self.zeros();
        };
        let rows = u64::from(size.clamp(1, MOST_CONSTANT).next_multiple_of(256));
        self.note_raced(address, size.clamp(1, MOST_CONSTANT));
        let (gpu, in_place) = super::buffers::table_constants(address, rows, self)?;
        constants::rooted(if in_place {
            constants::Rooted::InPlace
        } else {
            constants::Rooted::Filled
        });
        Some(gpu)
    }

    fn constant_table(&mut self, entries: &[(Option<u64>, u32)]) -> Option<u64> {
        let (heap, pc) = self.view_heap()?;
        let count = u32::try_from(entries.len()).ok()?;
        let first = self.list.take_from(pc, count, || heap.made_card_side())?;
        for (slot, &(table, number)) in (first..).zip(entries) {
            constants::rooted(constants::Rooted::Tabled);
            if let Some((title_slot, _)) = entry_constants(heap, table, number) {
                self.make_fresh_slot(pc, heap, (title_slot, slot), None);
            } else {
                let device = self.host.device();
                unsafe { device.CreateConstantBufferView(None, pc.cpu(slot)) };
            }
        }
        Some(pc.gpu(first))
    }

    fn structure(&mut self, address: Option<u64>) -> Option<u64> {
        crate::structures::bound(self.host, self.list, address)
    }

    fn array(&mut self, address: Option<u64>) -> Option<u64> {
        crate::structures::array(self.list, address)
    }

    fn pool(&mut self) -> Option<u64> {
        crate::structures::pool()
    }
}

impl CardHeaps<'_> {
    /// The kind word of the descriptor at dword `dword` of the table from
    /// title handle `handle`, where the view heap bound holds it and its
    /// image is on the card, as a stage reading records binds it; none
    /// otherwise.
    fn imaged_word(&self, handle: u64, dword: u32) -> Option<u32> {
        let views = self.title[0];
        if views == 0 {
            return None;
        }
        let heap = unsafe { title_heap(views) };
        let address = usize::try_from(handle.saturating_add(u64::from(dword) * 4)).ok()?;
        heap.slot(address)?;
        records::imaged(heap).then(|| unsafe { records::kind_at(address) })
    }

    /// The key the list holds the list of `table` under at its place, its
    /// first descriptor at title handle `start`, `inside` of them in the
    /// heap: the hash of the records of the entries its list makes words
    /// for but the entries `given` read by address, whose numbers the key
    /// names instead, with the keys of the constants its program reads by
    /// address and of the entries it lists ([`listing::key`]), and the
    /// list's writes of title memory so far.
    fn key_of(&self, table: &Fresh<'_>, (start, inside): (usize, u32), given: &Given) -> FreshKey {
        let read_as = table.plan.by_address_key() ^ listing::key(table) ^ given.key();
        let mut by_record = given.walk();
        let hashed = Listing::of(table, inside).filter(|&number| !by_record.at(number));
        let records = unsafe { records_hash_of(start, inside, hashed) };
        FreshKey {
            handle: table.handle,
            count: table.count,
            hash: records ^ read_as,
            written: self.list.scratch.written(),
        }
    }

    /// The key the list holds the list of `table` under at its place, as
    /// [`Heaps::list`] keys it; none where the view heap bound does not hold
    /// the table's first descriptor at a slot's start.
    #[cfg(test)]
    pub(crate) fn list_key(&self, table: &Fresh<'_>) -> Option<FreshKey> {
        let (heap, _) = self.view_heap()?;
        let start = usize::try_from(table.handle).ok()?;
        let first_title = heap.slot(start)?;
        (heap.handle(first_title) == Some(start)).then_some(())?;
        let inside = table.count.min(heap.count() - first_title);
        let given = Given::of(table.plan, heap, (first_title, inside));
        Some(self.key_of(table, (start, inside), &given))
    }
}

/// The title slots of the entries `read` of a table from title slot
/// `first_title` whose list gives `words`, sorted in one pass: those the
/// list names in place, and those it names elsewhere, a staged view for a
/// slot the PC heap `pc` mirrors, `RAVANA_STAGED_MIRRORED`; each ascending.
/// The texture entries `given` reads through records with no view are in
/// neither: their slots stay with the texture pass.
fn listed_places(
    pc: &PcHeap,
    read: Reads<'_>,
    (first_title, words): (u32, &[u32]),
    given: &Given,
) -> (Inline<u32, 32>, Inline<u32, 32>) {
    let mirrored = pc.sizing().mirrored;
    let mirroring = staged::mirrored();
    let mut in_place = Inline::default();
    let mut elsewhere = Inline::default();
    for number in read.filter(|&number| !given.has_image(number)) {
        let slot = first_title + number;
        let place = usize::try_from(number).unwrap_or(usize::MAX);
        if mirroring && slot < mirrored && words.get(place) != Some(&slot) {
            elsewhere.push(slot);
        } else {
            in_place.push(slot);
        }
    }
    (in_place, elsewhere)
}

/// Notes a table's making of slot `slot` of the title view heap `heap`,
/// or its read when `read`, as [`heap_pass::table_slot`] does, the slot's
/// way out of the pick backlog held in `batch` when there is one.
fn table_slot(heap: &DescriptorHeap, slot: u32, read: bool, batch: Option<&mut Batch<'_>>) {
    match batch {
        Some(batch) => heap_pass::table_slot_held(heap, slot, read, batch),
        None => heap_pass::table_slot(heap, slot, read),
    }
}

/// The byte offset and bytes of a raw view, which must start on 16 bytes,
/// over the `rest` bytes of a copy from byte `offset`: an unordered view's,
/// as `writes` says, from the 16-byte line `offset` lies in, its skew
/// longer, which the translated program adds back through its skew word,
/// as the spec biases its root unordered views; a shader view's as it is,
/// none off 16 bytes, as its program reads no skew.
fn skewed(offset: u64, rest: u64, writes: bool) -> Option<(u64, u64)> {
    let skew = offset % 16;
    if skew == 0 {
        return Some((offset, rest));
    }
    writes.then(|| (offset - skew, rest + skew))
}

/// Host words as a draw works them out: the title address of the buffer
/// view a table's dword lies in, in the view heap bound, the bytes a root
/// unordered view's raw view begins before its address, the threads of a
/// dispatch counted in threads and the groups along X a folded dispatch
/// asked for; the memory copies' base comes from the binder.
#[derive(Debug, Clone, Copy)]
struct DrawWords<'a> {
    /// The host the copies are on.
    host: &'a Host,
    /// The title view heap bound, 0 for none.
    views: usize,
    /// The threads along X of a dispatch counted in threads, 0 for all.
    threads: u32,
    /// The groups along X a folded dispatch asked for, 0 for one not
    /// folded.
    fold: u32,
    /// The pixels of each quad a draw under the quad sample mask keeps.
    quad: u32,
}

impl HostWords for DrawWords<'_> {
    fn copies_base(&self) -> u32 {
        0
    }

    fn view_address(&self, table: u64, dword: u32) -> Option<u64> {
        if self.views == 0 {
            return None;
        }
        let descriptor = u64::from(dword / DESCRIPTOR_DWORDS) * u64::from(DESCRIPTOR_BYTES);
        let handle = usize::try_from(table.checked_add(descriptor)?).ok()?;
        unsafe { title_heap(self.views) }.slot(handle)?;
        unsafe { view_address(handle) }
    }

    fn root_skew(&self, address: u64) -> u32 {
        table::find(self.host, address, 1)
            .and_then(|copy| copy.gpu_at(address)?.checked_sub(copy.shader_buffer().gpu))
            .map_or(0, |offset| u32::try_from(offset % 16).unwrap_or(0))
    }

    fn dispatch_threads(&self) -> u32 {
        self.threads
    }

    fn dispatch_fold(&self) -> u32 {
        self.fold
    }

    fn quad_mask(&self) -> u32 {
        self.quad
    }
}

/// Counts a call dropped for `why`.
fn dropped(why: Why) {
    DROPPED.fetch_add(1, Ordering::Relaxed);
    drops::count(why);
}

/// Gives back, before a draw or dispatch on `pc`, of `host`'s device, the
/// depth copies whose twins the list wrote or whose 24-bit planes wait
/// for their pass, as [`HostList::give_twins_back`] says; where a pass
/// was recorded, the title's recorded state and its targets, in the
/// list's draw `state`, are set again as after a cut at a wait.
fn twins_back(host: &Host, pc: &mut HostList, (state, recorded): (&DrawState, &Recorded)) {
    if pc.twins_pending() && pc.give_twins_back() {
        crate::list::record::replay(pc, recorded);
        unsafe { crate::draw::targets::bind_targets(host, pc, &state.targets, state.depth) };
    }
}

/// Binds `made` for `call` on `pc`, of `host`'s device, from the list's
/// draw `state` and title `heaps`: the binder's root arguments and, for a
/// draw, its buffers, `indexed` or not, the dispatch threads word holding
/// `threads`, the folded dispatch's `fold` and the quad-mask word `quad`,
/// the twins its views write then noted written, and a draw's targets
/// taken back to the states it renders in; false when the binder refuses
/// the call.
pub(crate) fn bind_call(
    host: &Host,
    pc: &mut HostList,
    (state, heaps): (&DrawState, [usize; 2]),
    made: &HostPipeline,
    words: (Call, bool, u32, u32, u32),
) -> bool {
    bind_call_into(host, pc, (state, heaps), made, words, None)
}

/// As [`bind_call`], the root arguments, state and buffers the binder sets
/// kept in `kept`, when given, to be recorded later, rather than recorded
/// on the list; what binding does besides is done as it is.
fn bind_call_into(
    host: &Host,
    pc: &mut HostList,
    (state, heaps): (&DrawState, [usize; 2]),
    made: &HostPipeline,
    (call, indexed, threads, fold, quad): (Call, bool, u32, u32, u32),
    kept: Option<&mut super::runs::Captured>,
) -> bool {
    let compute = call == Call::Dispatch;
    let mut timing = Laps::begin(&BIND_SPENT, &BIND_HELD);
    pc.tables.begin_bind();
    pc.listed.begin_bind();
    let inputs = Inputs {
        roots: if compute {
            &state.compute
        } else {
            &state.graphics
        },
        title_heaps: heaps,
        compute,
        direct: root::direct(),
    };
    views::roots(pc.number(), inputs.roots);
    if !compute {
        let mut ahead = Ahead {
            host,
            list: &mut *pc,
            pipeline: made,
            state,
            view_heap: heaps[0],
        };
        if !bake::ahead(&mut ahead) {
            return false;
        }
    }
    if !compute {
        pc.targets.begin();
    }
    timing.lap(BindPart::Ahead as usize);
    let mut sent = std::mem::take(&mut pc.binds);
    sent.meet(pc.touched());
    let mut on_card;
    let recorder: &mut dyn Recorder = if let Some(kept) = kept {
        kept
    } else {
        on_card = CardRecorder {
            list: pc.state_list().clone(),
            sent: super::sent::on().then_some(&mut sent),
        };
        &mut on_card
    };
    let words = DrawWords {
        host,
        views: heaps[0],
        threads,
        fold,
        quad,
    };
    if let Some(stage) = made.stages.first() {
        pc.bind_for(&stage.shader.hash);
    }
    let mut card = CardHeaps {
        host,
        list: pc,
        title: heaps,
    };
    let bound = binder::bind(made, &inputs, (&mut card, &words), recorder);
    timing.lap(BindPart::Binder as usize);
    let bound = bound
        && (call != Call::Draw
            || binder::prepare_draw(made.vertex_slots, state, indexed, &mut card, recorder));
    timing.lap(BindPart::Buffers as usize);
    if bound {
        card.list.twins_written();
        if !compute {
            crate::draw::targets::take_back(card.list);
        }
    }
    pc.binds = sent;
    bound
}

/// The parts of binding what a call reads that the parts line times, all
/// kinds together, with `RAVANA_THIN_COSTS=1`.
#[derive(Debug, Clone, Copy)]
enum BindPart {
    /// The pass ahead of a draw: its texture slots and bakes, its targets.
    Ahead = 0,
    /// The binder: tables, root views, constants and pages read by
    /// address.
    Binder = 1,
    /// A draw's vertex and index buffers.
    Buffers = 2,
}

/// How many [`BindPart`] there are.
const BIND_PARTS: usize = 3;

/// The binding parts' names on the line, in their order.
const BIND_PART_NAMES: [&str; BIND_PARTS] = ["ahead", "binder", "buffers"];

/// Since the parts line: the nanoseconds of each part of binding.
static BIND_SPENT: [AtomicU64; BIND_PARTS] = [const { AtomicU64::new(0) }; BIND_PARTS];

thread_local! {
    /// This thread's laps of binding's parts not yet in [`BIND_SPENT`].
    static BIND_HELD: crate::list::thin::HeldLaps<BIND_PARTS> =
        const { std::cell::Cell::new(([0; BIND_PARTS], 0)) };
}

/// The parts of a table made afresh the parts line times, with
/// `RAVANA_THIN_COSTS=1`.
#[derive(Debug, Clone, Copy)]
enum FreshPart {
    /// The table's records read where they lie and hashed.
    Hashed = 0,
    /// The table found in the list or made.
    Found = 1,
    /// The slots' stamps noted and their backlog changes held.
    Noted = 2,
    /// The texture slots read made in the PC heap for programs picking
    /// them by index.
    Mirrored = 3,
    /// The views read made readable and noted for kept frames.
    Readied = 4,
}

/// How many `FreshPart`s there are.
pub const FRESH_PARTS: usize = 5;

/// The parts' names of a table made afresh on the line, in their order.
pub const FRESH_PART_NAMES: [&str; FRESH_PARTS] =
    ["hashed", "found", "noted", "mirrored", "readied"];

/// Since the parts line: the nanoseconds of each part of the tables made
/// afresh.
static FRESH_SPENT: [AtomicU64; FRESH_PARTS] = [const { AtomicU64::new(0) }; FRESH_PARTS];

thread_local! {
    /// This thread's laps of the tables made afresh not yet in
    /// [`FRESH_SPENT`].
    static FRESH_HELD: crate::list::thin::HeldLaps<FRESH_PARTS> =
        const { std::cell::Cell::new(([0; FRESH_PARTS], 0)) };
}

/// The nanoseconds each part of the tables made afresh took since the last
/// ask, by [`FRESH_PART_NAMES`], each counted from zero again.
pub fn take_fresh_parts() -> [u64; FRESH_PARTS] {
    take_laps(&FRESH_SPENT)
}

/// The counts of the tables read through lists the parts line tells, in
/// their order.
const LIST_COUNT_NAMES: [&str; 8] = [
    "calls",
    "held",
    "made",
    "elsewhere",
    "entries",
    "by_records",
    "spanned",
    "listed",
];

/// Since the parts line, with `RAVANA_THIN_COSTS=1`: the tables read through
/// lists, those whose list the list held already, those it made, those made
/// whose records it had made a list of at another place, the entries read,
/// of those held the lists found by their records elsewhere, the entries
/// the tables held in the heap, read or not, and of those the entries
/// whose words their lists make and whose records their keys hash,
/// `RAVANA_LIST_WORDS_READ`, by [`LIST_COUNT_NAMES`].
static LIST_COUNTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

thread_local! {
    /// This thread's counts of the tables read through lists not yet in
    /// [`LIST_COUNTS`].
    static LIST_HELD: crate::output::tally::Held<8> = const { crate::output::tally::Held::new() };
}

/// Counts a table read through a list: made or held already, made where
/// the list had made one for the same records at another place
/// (`elsewhere`), held as found by its records elsewhere (`by_records`),
/// its `entries` read, the entries it holds in the heap, `spanned`, and of
/// those the entries its list makes words for, `listed`.
fn list_counted(
    (made, elsewhere, by_records): (bool, bool, bool),
    (entries, spanned, listed): (usize, u32, usize),
) {
    use crate::output::tally::{add, add_many};
    add(&LIST_HELD, &LIST_COUNTS, 0);
    add(&LIST_HELD, &LIST_COUNTS, if made { 2 } else { 1 });
    if elsewhere {
        add(&LIST_HELD, &LIST_COUNTS, 3);
    }
    if by_records {
        add(&LIST_HELD, &LIST_COUNTS, 5);
    }
    let many = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
    add_many(&LIST_HELD, &LIST_COUNTS, 4, many(entries));
    add_many(&LIST_HELD, &LIST_COUNTS, 6, u64::from(spanned));
    add_many(&LIST_HELD, &LIST_COUNTS, 7, many(listed));
}

/// Since the parts line, with `RAVANA_THIN_COSTS=1`: the nanoseconds the
/// buffer passes over view heaps took, at the first binds of their stride
/// tables in a frame.
static SWEEP_SPENT: [AtomicU64; 1] = [const { AtomicU64::new(0) }; 1];

thread_local! {
    /// This thread's laps of the buffer passes not yet in [`SWEEP_SPENT`].
    static SWEEP_HELD: crate::list::thin::HeldLaps<1> = const { std::cell::Cell::new(([0; 1], 0)) };
}

/// The parts of running a draw, a dispatch or an indirect execution the
/// parts line times, with `RAVANA_THIN_COSTS=1`.
#[derive(Debug, Clone, Copy)]
enum Part {
    /// Taking the list and asking its pipeline, a wait for one being made
    /// within the frame's budget among it.
    Asked = 0,
    /// Bringing depth twins back.
    Twins = 1,
    /// Finding an indirect execution's records, count and signature.
    Found = 2,
    /// Clamping an indirect execution's records or batching them.
    Clamped = 3,
    /// Binding what the call reads: tables, views, constants and pages.
    Bound = 4,
    /// Recording the call itself.
    Recorded = 5,
    /// What follows it: the fill light behind a dispatch, an indirect
    /// execution's read-back, a batch's close.
    After = 6,
}

/// How many [`Part`] there are.
const PARTS: usize = 7;

/// The parts' names on the line, in their order.
const PART_NAMES: [&str; PARTS] = [
    "asked", "twins", "found", "clamped", "bound", "recorded", "after",
];

/// The kinds of call the parts line tells apart: draws, mesh dispatches,
/// dispatches and indirect executions.
const RUN_KINDS: usize = 4;

/// The kinds' names on the line, in their order.
const RUN_KIND_NAMES: [&str; RUN_KINDS] = ["draws", "mesh", "dispatches", "indirect"];

/// The place of indirect executions among the kinds.
const INDIRECT_KIND: usize = 3;

/// Since the parts line, for each kind: the calls run, then the
/// nanoseconds of each part.
static PART_SPENT: [[AtomicU64; PARTS + 1]; RUN_KINDS] =
    [const { [const { AtomicU64::new(0) }; PARTS + 1] }; RUN_KINDS];

/// Gives the parts line to the meter, once.
static PARTS_TELLING: Once = Once::new();

/// The place of `call` among the kinds the parts line tells apart.
const fn run_kind(call: Call) -> usize {
    match call {
        Call::Draw => 0,
        Call::Mesh => 1,
        Call::Dispatch => 2,
    }
}

thread_local! {
    /// This thread's calls run and parts' laps, by kind, not yet in
    /// [`PART_SPENT`], and the calls it holds them for.
    static PART_HELD: std::cell::Cell<([[u64; PARTS + 1]; RUN_KINDS], u32)> =
        const { std::cell::Cell::new(([[0; PARTS + 1]; RUN_KINDS], 0)) };
}

/// A call's parts timed as it runs, with `RAVANA_THIN_COSTS=1`: its kind,
/// when the part being timed began, its laps and whether it was run;
/// handed to the thread's held laps when it goes, which reach the totals
/// every [`crate::output::tally::batch`]th call of the thread's; nothing
/// timed without the switch.
struct Timed {
    /// Its place among the kinds.
    kind: usize,
    /// When the part being timed began.
    at: Option<Instant>,
    /// Whether the call was run, and so counted.
    run: bool,
    /// Its laps, by part.
    laps: [u64; PARTS],
}

impl Timed {
    /// Begins timing a call of `kind` when the switch is on.
    fn begin(kind: usize) -> Self {
        Self {
            kind,
            at: crate::list::thin::costs_on().then(Instant::now),
            run: false,
            laps: [0; PARTS],
        }
    }

    /// Counts the time since the last part, or the beginning, as `part`.
    fn part(&mut self, part: Part) {
        let Some(at) = self.at.as_mut() else {
            return;
        };
        let now = Instant::now();
        let nanos = u64::try_from(now.duration_since(*at).as_nanos()).unwrap_or(u64::MAX);
        if let Some(lap) = self.laps.get_mut(part as usize) {
            *lap += nanos;
        }
        *at = now;
    }

    /// Counts the time since the last part as what follows the call, and
    /// the call run, the line given to the meter once.
    fn done(mut self) {
        self.part(Part::After);
        if self.at.is_none() {
            return;
        }
        self.run = true;
        PARTS_TELLING.call_once(|| crate::output::meter::add_speaker(speak_parts));
    }
}

impl Drop for Timed {
    /// Hands the call's laps, and the call when it was run, to the
    /// thread's held ones, adding those to the totals at every
    /// [`crate::output::tally::batch`]th call.
    fn drop(&mut self) {
        if self.at.is_none() {
            return;
        }
        let (kind, run, laps) = (self.kind, self.run, self.laps);
        PART_HELD.with(|cell| {
            let (mut held, mut calls) = cell.get();
            if let Some(kept) = held.get_mut(kind) {
                kept[0] += u64::from(run);
                for (part, lap) in kept.iter_mut().skip(1).zip(laps) {
                    *part += lap;
                }
            }
            calls += 1;
            if calls >= crate::output::tally::batch() {
                for (totals, kept) in PART_SPENT.iter().zip(&mut held) {
                    for (total, value) in totals.iter().zip(kept.iter_mut()) {
                        if *value != 0 {
                            total.fetch_add(*value, Ordering::Relaxed);
                            *value = 0;
                        }
                    }
                }
                calls = 0;
            }
            cell.set((held, calls));
        });
    }
}

/// The parts line each meter second, with `RAVANA_THIN_COSTS=1`: for each
/// kind of call run on Ravana's threads, its calls a frame and the
/// milliseconds a frame each part of running them took; then the
/// milliseconds a frame of binding's parts, of the binder's, of the
/// tables made afresh, the tables read through lists a frame by how their
/// lists were had, and the milliseconds of the texture passes ahead of
/// draws and the buffer passes over view heaps.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and nanoseconds are far below 2^52"
)]
fn speak_parts(frames: u64, _long: bool) {
    let frames = frames.max(1) as f64;
    let kinds: Vec<String> = PART_SPENT
        .iter()
        .zip(RUN_KIND_NAMES)
        .filter_map(|(spent, name)| {
            let counts = spent
                .each_ref()
                .map(|count| count.swap(0, Ordering::Relaxed));
            let (calls, parts) = counts.split_first()?;
            if *calls == 0 {
                return None;
            }
            let parts: Vec<String> = parts
                .iter()
                .zip(PART_NAMES)
                .filter(|&(&nanos, _)| nanos > 0)
                .map(|(&nanos, part)| format!("{part} {:.2}", nanos as f64 / 1e6 / frames))
                .collect();
            Some(format!(
                "{name}: {:.0} calls, ms {}",
                *calls as f64 / frames,
                parts.join(" ")
            ))
        })
        .collect();
    let told = |names: &[&str], nanos: &[u64]| -> String {
        names
            .iter()
            .zip(nanos)
            .map(|(part, &nanos)| format!("{part} {:.2}", nanos as f64 / 1e6 / frames))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let binding = told(&BIND_PART_NAMES, &take_laps(&BIND_SPENT));
    let binder = told(&binder::PART_NAMES, &binder::take_parts());
    let fresh = told(&FRESH_PART_NAMES, &take_fresh_parts());
    let lists = LIST_COUNT_NAMES
        .iter()
        .zip(take_laps(&LIST_COUNTS))
        .map(|(name, count)| format!("{name} {:.1}", count as f64 / frames))
        .collect::<Vec<_>>()
        .join(" ");
    let [buffers] = take_laps(&SWEEP_SPENT);
    let passes = format!(
        "{} buffers {:.2}",
        told(&bake::PASS_NAMES, &bake::take_passes()),
        buffers as f64 / 1e6 / frames
    );
    if kinds.is_empty() {
        return;
    }
    tracing::info!(target: "host", parts = %kinds.join("; "), binding_ms = %binding, binder_ms = %binder, fresh_ms = %fresh, lists = %lists, passes_ms = %passes, "the parts of running the game's draws and dispatches on Ravana's threads, a frame, with the tables read through lists (RAVANA_THIN_COSTS)");
}

/// The parts of running calls since the last ask, with
/// `RAVANA_THIN_COSTS=1`, each kind's calls and the microseconds of each
/// part a call, then binding's parts and the binder's a call of all kinds,
/// and the tables read through lists a call by how their lists were had,
/// each counted from zero again: for the benches.
#[cfg(test)]
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's counts and nanoseconds are far below 2^52"
)]
pub(crate) fn told_run_parts() -> String {
    let mut all = 0_u64;
    let mut kinds: Vec<String> = Vec::new();
    for (spent, name) in PART_SPENT.iter().zip(RUN_KIND_NAMES) {
        let counts = spent
            .each_ref()
            .map(|count| count.swap(0, Ordering::Relaxed));
        let Some((&calls, parts)) = counts.split_first() else {
            continue;
        };
        if calls == 0 {
            continue;
        }
        all += calls;
        let parts: Vec<String> = parts
            .iter()
            .zip(PART_NAMES)
            .map(|(&nanos, part)| format!("{part} {:.2}", nanos as f64 / 1e3 / calls as f64))
            .collect();
        kinds.push(format!(
            "{name} {calls} calls, us a call: {}",
            parts.join(" ")
        ));
    }
    let per = |names: &[&str], nanos: &[u64]| -> String {
        names
            .iter()
            .zip(nanos)
            .map(|(part, &nanos)| format!("{part} {:.2}", nanos as f64 / 1e3 / all.max(1) as f64))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let binding = per(&BIND_PART_NAMES, &take_laps(&BIND_SPENT));
    let binder = per(&binder::PART_NAMES, &binder::take_parts());
    let fresh = per(&FRESH_PART_NAMES, &take_fresh_parts());
    let tables = LIST_COUNT_NAMES
        .iter()
        .zip(take_laps(&LIST_COUNTS))
        .map(|(name, count)| format!("{name} {:.2}", count as f64 / all.max(1) as f64))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{}; binding {binding}; binder {binder}; lists {fresh}; tables a call {tables}",
        kinds.join("; ")
    )
}

/// The host pipeline of `pipeline` for a call, and whether it is the
/// ray-tracing structure builder's; none, the call dropped and counted,
/// while the builder does not run or the pipeline has no host pipeline.
fn asked(pipeline: &Pipeline) -> Option<(Arc<HostPipeline>, bool)> {
    let builds = pipeline.record().builds();
    if builds {
        builder::dispatched();
    }
    if builds && !builder::runs(crate::frames_begun()) {
        dropped(Why::Builder);
        return None;
    }
    let Some(made) = build_queue::ask(pipeline.record()) else {
        dropped(Why::Unmade);
        return None;
    };
    Some((made, builds))
}

/// The host pipeline a `call` of the title's `pipeline` runs with under
/// the list `state`'s quad sample mask, its own host pipeline being
/// `made`, and the quad-mask word it binds, as
/// [`super::quad_mask::chosen`] says for a draw or mesh dispatch: none for
/// one that leaves nothing. A dispatch takes `made` as it is.
fn masked(
    call: Call,
    state: &DrawState,
    pipeline: &Pipeline,
    made: Arc<HostPipeline>,
) -> Option<(Arc<HostPipeline>, u32)> {
    if call == Call::Dispatch {
        return Some((made, super::quad_mask::WHOLE));
    }
    super::quad_mask::chosen(state.quad_mask, pipeline, made)
}

/// Runs `call` on the list at `this`: the bound pipeline's host pipeline
/// asked for, bound with the list's state, a draw's buffers bound for an
/// `indexed` one or not, the call recorded by `record`, the dispatch
/// threads word holding `threads` and the folded dispatch's word what
/// `fold` gives for the host pipeline; a draw or mesh dispatch under a
/// quad sample mask runs as [`masked`] says, left out when it leaves
/// nothing; dropped and counted when anything is missing, or when the
/// pipeline is the ray-tracing structure builder's and the builder does not
/// run, which a call of it that cannot be bound rests.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn run(
    this: *mut c_void,
    call: Call,
    (indexed, threads, fold): (bool, u32, impl FnOnce(&HostPipeline) -> u32),
    record: impl FnOnce(&mut HostList, &DrawState, Option<u32>, &Arc<HostPipeline>) -> bool,
) {
    let Some(host) = crate::host::made() else {
        return;
    };
    let mut timed = Timed::begin(run_kind(call));
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    let ListState {
        host: pc,
        state,
        heaps,
        recorded,
        ..
    } = &mut *fields;
    let Some(pc) = pc.as_mut() else {
        return;
    };
    if state.pipeline == 0 {
        dropped(Why::NoPipeline);
        return;
    }
    let pipeline = unsafe {
        Object::<Pipeline>::state(std::ptr::with_exposed_provenance::<c_void>(state.pipeline))
    };
    let Some((made, builds)) = asked(pipeline) else {
        return;
    };
    let Some((made, quad)) = masked(call, state, pipeline, made) else {
        return;
    };
    if !binder::fits(&made, call) {
        if !MISFIT_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", ?call, compute = made.compute, mesh = made.mesh, "a call whose pipeline does not fit it is dropped");
        }
        dropped(Why::Misfit);
        return;
    }
    timed.part(Part::Asked);
    let fold = fold(&made);
    twins_back(host, pc, (state, recorded));
    timed.part(Part::Twins);
    let Some(watched) = bind_watched(
        host,
        pc,
        (state, *heaps),
        (&made, pipeline),
        (call, indexed, threads, fold, quad),
    ) else {
        if builds {
            builder::rest(
                crate::frames_begun(),
                "a dispatch of it found nothing to bind",
            );
        }
        dropped(Why::Unbound);
        return;
    };
    pc.indirect.keep(&made);
    note_call(pc, pipeline, || format!("{call:?}"));
    snap(host, pc, &watched, "before");
    if crate::output::card_times::on() {
        pc.time_work(
            host,
            crate::output::card_times::Program::Title(Arc::clone(&made)),
        );
    }
    timed.part(Part::Bound);
    super::canvas::tell(pc, state, recorded, made.composite);
    let fitted = super::canvas::fit_stage(pc, recorded, made.composite)
        || super::canvas::fit_movie(pc, recorded, made.movie);
    let recorded_call = record(pc, state, recorded.topology, &made);
    super::gathers::at(host, pc, call, &made);
    super::canvas::after(pc, recorded, fitted);
    timed.part(Part::Recorded);
    snap(host, pc, &watched, "after");
    if recorded_call {
        pc.note_work();
        pc.recorded_work();
        count_ran(false);
        crate::phase::ran(call == Call::Dispatch);
        if call == Call::Dispatch {
            fill_light::after_dispatch(host, pc, (state, *heaps), &made, false);
        }
    } else {
        dropped(Why::Unrecorded);
    }
    if matches!(call, Call::Dispatch) {
        pc.indirect.dispatched();
    } else if stores(&made) {
        pc.indirect.close_batch(Closed::Store);
    }
    timed.done();
}

/// A watched call, `RAVANA_CAPTURE_AT`, with the copies it named; none
/// and no copies for a call not watched.
type Watched = (Option<Watch>, Vec<Arc<PcTexture>>);

/// Binds `made` for `call` on `pc` as [`bind_call`] does, noting the
/// copies it names when the call of the title's `pipeline` is watched:
/// the watch with them; none when the call cannot be bound. A bound call
/// gets the full barrier `RAVANA_BARRIER_EVERY` puts before it, if any, a
/// light gather's on an AMD card the full barrier [`super::gathers`] puts
/// before it, and a dispatch of the exposure histogram's sums the barrier
/// the title leaves out before it, [`super::exposure`].
fn bind_watched(
    host: &Host,
    pc: &mut HostList,
    (state, heaps): (&DrawState, [usize; 2]),
    (made, pipeline): (&HostPipeline, &Pipeline),
    words: (Call, bool, u32, u32, u32),
) -> Option<Watched> {
    let mut watch = crate::output::capture::at::watched(pipeline);
    let call = words.0;
    let bound = bind_call(host, pc, (state, heaps), made, words);
    if let Some(watched) = watch.as_mut() {
        watched.take_constants();
    }
    let named = watched_copies(pc, watch.as_ref(), call == Call::Dispatch);
    if bound {
        super::barrier_every::before(host, pc, call, made);
        super::gathers::at(host, pc, call, made);
        super::exposure::before(host, pc, call, made);
    }
    bound.then_some((watch, named))
}

/// The copies the call just bound on `pc` named, when it is watched,
/// `RAVANA_CAPTURE_AT`: those it wanted, the depth copies of the twins
/// among them, and for a draw, not a `dispatch`, the targets it renders
/// to; none otherwise.
fn watched_copies(pc: &HostList, watch: Option<&Watch>, dispatch: bool) -> Vec<Arc<PcTexture>> {
    let named = crate::output::capture::at::end();
    if watch.is_none() {
        return Vec::new();
    }
    let mut copies: Vec<Arc<PcTexture>> = Vec::with_capacity(named.len());
    let depths = named.iter().filter_map(|copy| copy.depth_of());
    let targets = if dispatch {
        Vec::new()
    } else {
        pc.targets.copies()
    };
    for copy in named.iter().cloned().chain(depths).chain(targets) {
        if !copies.iter().any(|known| Arc::ptr_eq(known, &copy)) {
            copies.push(copy);
        }
    }
    copies
}

/// Copies back on `pc`, of `host`'s device, the copies a watched call
/// named as they stand `when` it runs, when it is watched.
fn snap(host: &Host, pc: &HostList, (watch, copies): &Watched, when: &str) {
    if let Some(watch) = watch {
        crate::output::capture::at::snap(host.device(), pc, copies, (watch, when));
    }
}

/// Adds the call `what` tells, of `pipeline`, that `pc` records to the
/// order of calls of a frame kept with its textures, with its stages'
/// short hashes.
fn note_call(pc: &HostList, pipeline: &Pipeline, what: impl FnOnce() -> String) {
    crate::output::capture::targets::op(pc.number(), || {
        let stages: Vec<String> = pipeline
            .stages()
            .iter()
            .map(|shader| format!("{} {}", shader.stage, shader.short))
            .collect();
        format!("{} [{}]", what(), stages.join(", "))
    });
}

/// Whether a program of `made` can store to buffer memory, which what
/// later indirect executions read may lie in.
fn stores(made: &HostPipeline) -> bool {
    made.stages.iter().any(|stage| stage.translation.stores.any)
}

/// The call an indirect execution of records of `kind` makes: a
/// dispatch, a mesh dispatch, else a draw.
const fn call_of(kind: u32) -> Call {
    match kind {
        DISPATCH => Call::Dispatch,
        MESH => Call::Mesh,
        _ => Call::Draw,
    }
}

/// Numbers on `pc` the indirect execution of `made` for the title's
/// `pipeline`, of records of `kind`, `stride` bytes apart, `most` at
/// most, with its note kept for a lost device: the number.
fn noted(
    pc: &HostList,
    pipeline: &Pipeline,
    made: &Arc<HostPipeline>,
    (kind, stride, most): (u32, u32, u32),
) -> u64 {
    trail::note(
        pc,
        Note {
            what: What::Indirect { kind, stride, most },
            pipeline: Some(Arc::clone(made)),
            record: Some(Arc::clone(pipeline.record())),
        },
    )
}

/// Reads back for a kept frame the first record of the indirect
/// execution of records of `kind`, `stride` bytes apart, numbered
/// `number`, that `pc` just recorded from title address `arguments`,
/// at card address `source`, through `reading`, its record's own words
/// `skipped` bytes in, past a folded dispatch's word.
fn read_back(
    host: &Host,
    pc: &HostList,
    (number, kind, stride): (u64, u32, u32),
    (arguments, source): (u64, u64),
    (reading, skipped): (&Reading, u64),
) {
    crate::output::capture::indirect::note(
        host,
        pc,
        (number, kind, stride),
        (arguments, source),
        (&reading.arguments, reading.offset + skipped),
    );
}

/// Where an indirect execution reads its records and its count, and how
/// many it may run.
struct Reading {
    /// The buffer of its records.
    arguments: ID3D12Resource,
    /// The byte of the first record.
    offset: u64,
    /// The most records it runs.
    most: u32,
    /// The buffer of its count and the count's byte; none for an execution
    /// that runs the most.
    count: Option<(ID3D12Resource, u64)>,
}

/// Where the execution of `records` reads them, clamped alone into the
/// list's scratch on `recording`, with the count the clamp wrote after
/// them; none, recording nothing more, when they cannot be.
fn clamped(
    host: &Host,
    pc: &mut HostList,
    recording: &ID3D12GraphicsCommandList,
    records: &Records,
) -> Option<Reading> {
    pc.indirect.clamp(host, recording, records)?;
    let scratch = pc.indirect.scratch().cloned()?;
    Some(Reading {
        arguments: scratch.clone(),
        offset: 0,
        most: records.most,
        count: Some((scratch, super::clamp::count_place(records))),
    })
}

/// Stamps the card's clock on `pc` of `host` for the program `program`
/// names, with card times on; one load of the switch with them off.
fn stamp(
    host: &Host,
    pc: &mut HostList,
    program: impl FnOnce() -> crate::output::card_times::Program,
) {
    if crate::output::card_times::on() {
        pc.time_work(host, program());
    }
}

/// Where the indirect execution numbered `number` of `most` records of
/// `kind`, `stride` bytes apart, at title `arguments`, at card address
/// `source` in its copy, with the card address `counted` of its count when
/// it has one and the place of a folded dispatch's word where its program
/// takes one, reads its records on `recording`: from the record as made
/// where it runs one record with no count and `RAVANA_CLAMP_MADE` lets
/// it for its kind, or the record is a mesh record the tessellation pass
/// made whole, as [`super::mesh_records::whole`] says and as [`as_made`]
/// says; else clamped by the list's pass of many when it
/// runs one record with no count, else alone, the card's clock stamped as
/// a pass opens or before a clamp alone, not for a record joining an open
/// pass, which records nothing. Reading as made records at most a barrier,
/// which leaves the bind state standing; the clamps are Ravana's own work,
/// counted on `pc` so the next bind forgets what the list was given. None,
/// recording nothing more, when neither can clamp them.
fn clamped_reading(
    host: &Host,
    pc: &mut HostList,
    recording: &ID3D12GraphicsCommandList,
    (kind, stride, most, number): (u32, u32, u32, u64),
    (arguments, source, counted, place): (u64, u64, Option<u64>, Option<(u32, u32)>),
) -> Option<Reading> {
    if most == 1
        && counted.is_none()
        && place.is_none()
        && runs_as_made(kind, arguments)
        && let Some(reading) = as_made(host, pc, recording, (arguments, source, kind, stride))
    {
        return Some(reading);
    }
    let job = if place.is_some() { fold::FOLDED } else { kind };
    pc.touch();
    let batched = (most == 1 && counted.is_none() && super::batch::TOGETHER.on())
        .then(|| batched(host, pc, recording, (arguments, source, job, stride)))
        .flatten();
    let records = Records {
        kind,
        stride,
        most,
        source,
        offset: 0,
        count: counted.map(|gpu| (gpu, 0)),
        ahead: false,
        trail: trail::trail(host).map(|gpu| (gpu, trail::mark_of(number))),
        fold: place.is_some(),
    };
    if batched.is_some() {
        return batched;
    }
    stamp(host, pc, || {
        crate::output::card_times::Program::Own(super::clamp::STAMPED)
    });
    clamped(host, pc, recording, &records)
}

/// What `read` reads of the buffer shaders bind of the copy holding the
/// record of an indirect execution at title `arguments`, `stride` bytes
/// long: with `RAVANA_FINDS_ONCE` the copy [`found`] found the record in,
/// asked the same way of the list's kept answers, so the record is read
/// from the copy its card address was taken in; else the copy the memory
/// table gives for its first byte, asked again.
fn record_buffer<T>(
    host: &Host,
    pc: &mut HostList,
    (arguments, stride): (u64, u32),
    read: impl FnOnce(&crate::memory::factory::Buffer) -> T,
) -> Option<T> {
    if finds_once() {
        return pc.with_copy(host, (arguments, u64::from(stride)), |copy| {
            read(copy.shader_buffer())
        });
    }
    table::find(host, arguments, 1).map(|copy| read(copy.shader_buffer()))
}

/// Where the execution of the one record of `kind`, `stride` bytes, at
/// title `arguments`, at card address `source` in its copy, reads it as the
/// title made it, as `RAVANA_CLAMP_MADE` lets it: in the copy itself
/// ([`record_buffer`]), the list ordered after
/// what may have written the record (`ListIndirect::made`), a barrier
/// recorded for it counted as right behind one of the title's or alone
/// among work; none, the record then clamped as before, where the copy's
/// buffer cannot be had, the record lies off four bytes, which an
/// execution cannot read, or the host takes no enhanced barriers.
fn as_made(
    host: &Host,
    pc: &mut HostList,
    recording: &ID3D12GraphicsCommandList,
    (arguments, source, kind, stride): (u64, u64, u32, u32),
) -> Option<Reading> {
    let buffer = record_buffer(host, pc, (arguments, stride), Clone::clone)?;
    let offset = source
        .checked_sub(buffer.gpu)
        .filter(|offset| offset.is_multiple_of(4))?
        + buffer.at;
    made_ordered(host, pc, recording, kind)?;
    Some(Reading {
        arguments: buffer.resource,
        offset,
        most: 1,
        count: None,
    })
}

/// Orders on `recording` of `pc` the execution of a record of `kind` read
/// as made after what may have written it, as
/// [`super::clamp::ListIndirect::made`] does, a barrier recorded for it
/// counted as right behind one of the title's where no work of the title's
/// was recorded since its last, else alone among work: whether one was
/// recorded; none where the host takes no enhanced barriers.
fn made_ordered(
    host: &Host,
    pc: &mut HostList,
    recording: &ID3D12GraphicsCommandList,
    kind: u32,
) -> Option<bool> {
    let writes = super::clamp::epoch(pc);
    let behind = !pc.worked_since_barrier();
    pc.indirect.made(host, recording, (kind, writes, behind))
}

/// The list an indirect execution of the title's is recorded into on `pc`:
/// as a call of the title's gives it where the execution `keeps` the bind
/// state, else among Ravana's own recordings, which forget it.
fn recording_list(pc: &HostList, keeps: bool) -> ID3D12GraphicsCommandList {
    if keeps {
        pc.call_list().clone()
    } else {
        pc.list().clone()
    }
}

/// Records on `pc` the indirect execution by `signature` of what
/// `reading` says: as a call of the title's where `keeps`, the signature
/// setting no root arguments, so the bind state the list was given stands;
/// else among the recordings that forget it. The list is told work of the
/// title's was recorded.
fn execute(pc: &HostList, signature: &ID3D12CommandSignature, reading: &Reading, keeps: bool) {
    let (count_in, count_at) = reading
        .count
        .as_ref()
        .map_or((None, 0), |(buffer, at)| (Some(buffer), *at));
    let list = if keeps { pc.call_list() } else { pc.list() };
    unsafe {
        list.ExecuteIndirect(
            signature,
            reading.most,
            &reading.arguments,
            reading.offset,
            count_in,
            count_at,
        );
    }
    pc.recorded_work();
}

/// Where the execution of the one record of `kind`, `stride` bytes, at
/// title `arguments`, at card address `source` in its copy
/// ([`record_buffer`]), reads it clamped by the list's pass of many
/// executions, recorded on `recording` when one opens, with
/// the count the pass writes in its place where `RAVANA_CLAMP_EMPTY` reads
/// it; none when the copy's buffer cannot be had or no pass takes it.
fn batched(
    host: &Host,
    pc: &mut HostList,
    recording: &ID3D12GraphicsCommandList,
    (arguments, source, kind, stride): (u64, u64, u32, u32),
) -> Option<Reading> {
    let base = record_buffer(host, pc, (arguments, stride), |buffer| buffer.gpu)?;
    let offset = source.checked_sub(base)?;
    let writes = super::clamp::epoch(pc);
    let (indirect, scratch, mut stamp) = pc.clamp_parts(host);
    let (places, at) = indirect.batched(
        host,
        recording,
        scratch,
        (base, offset, kind, writes),
        &mut stamp,
    )?;
    let count = super::batch::EMPTY
        .on()
        .then(|| (places.clone(), at + u64::from(super::batch::COUNT_BYTE)));
    Some(Reading {
        arguments: places,
        offset: at,
        most: 1,
        count,
    })
}

/// Records on `pc` a draw of the rectangles of `vertices` from
/// `first_vertex`, `instances` times from `first_instance`, by a pipeline
/// `made` without the stage completing them, spec 06 3.7.1: for each
/// vertex slot its inputs read per vertex, the rectangles' vertices are
/// expanded into the list's scratch when it is submitted, six vertices to
/// a rectangle, and bound there; false, said once, when a slot has no
/// address or stride or its buffer is too short, and false when there is
/// no scratch.
fn expand_rectangles(
    pc: &mut HostList,
    state: &DrawState,
    made: &HostPipeline,
    (vertices, instances, first_vertex, first_instance): (u32, u32, u32, u32),
) -> bool {
    let rectangles = vertices / 3;
    let Some(host) = crate::host::made() else {
        return false;
    };
    let mut slots: Vec<(u32, Vec<Element>)> = Vec::new();
    for input in made.inputs.iter().filter(|input| !input.per_instance) {
        let element = Element {
            offset: usize::try_from(input.offset).unwrap_or(usize::MAX),
            format: input.format,
        };
        match slots.iter_mut().find(|(slot, _)| *slot == input.slot) {
            Some((_, elements)) => elements.push(element),
            None => slots.push((input.slot, vec![element])),
        }
    }
    for (slot, elements) in slots {
        let Some(view) = usize::try_from(slot)
            .ok()
            .and_then(|slot| state.vertex_buffers.get(slot))
        else {
            return refuse_rectangles();
        };
        let address = u64::from(view[1]) << 32 | u64::from(view[0]);
        let stride = u64::from(view[3]);
        let read = u64::from(first_vertex) + u64::from(rectangles) * 3;
        if address == 0 || stride == 0 || read.saturating_mul(stride) > u64::from(view[2]) {
            return refuse_rectangles();
        }
        let bytes = u64::from(rectangles) * 6 * stride;
        let Some(piece) = pc.scratch.take(host, bytes) else {
            return false;
        };
        let (Ok(stride_bytes), Ok(count)) = (usize::try_from(stride), usize::try_from(rectangles))
        else {
            return false;
        };
        pc.defer_expand(Expansion {
            from: address + u64::from(first_vertex) * stride,
            into: piece.cpu,
            stride: stride_bytes,
            rectangles: count,
            elements,
        });
        let expanded = D3D12_VERTEX_BUFFER_VIEW {
            BufferLocation: piece.gpu,
            SizeInBytes: u32::try_from(bytes).unwrap_or(u32::MAX),
            StrideInBytes: view[3],
        };
        unsafe { pc.list().IASetVertexBuffers(slot, Some(&[expanded])) };
    }
    unsafe {
        pc.list()
            .DrawInstanced(rectangles * 6, instances, 0, first_instance);
    }
    true
}

/// Says once that rectangles are not drawn; false.
fn refuse_rectangles() -> bool {
    if !RECTANGLES_SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", "rectangles whose vertex buffers do not hold them, or drawn indexed without the stage completing them, are dropped");
    }
    false
}

/// `DrawInstanced(vertices, instances, first vertex, first instance)`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn draw_instanced(
    this: *mut c_void,
    vertices: u32,
    instances: u32,
    first_vertex: u32,
    first_instance: u32,
) {
    let drawn = move |this| unsafe {
        draw_instanced_now(this, (vertices, instances, first_vertex, first_instance));
    };
    unsafe { crate::list::thin::write(this, drawn) };
}

/// [`draw_instanced`] applied on the list at `this`.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn draw_instanced_now(
    this: *mut c_void,
    (vertices, instances, first_vertex, first_instance): (u32, u32, u32, u32),
) {
    unsafe { crate::list::state::draw(this) };
    let record = move |pc: &mut HostList,
                       state: &DrawState,
                       topology: Option<u32>,
                       made: &Arc<HostPipeline>| {
        crate::output::capture::targets::op(pc.number(), || {
            format!("  vertices {vertices} x {instances} from {first_vertex}, {first_instance}")
        });
        if topology == Some(RECTANGLE_LIST) && !made.rectangles {
            let drawn = (vertices, instances, first_vertex, first_instance);
            return expand_rectangles(pc, state, made, drawn);
        }
        crate::upscale::hudless::before_draw(pc, made.composite, (vertices, instances));
        unsafe {
            pc.call_list()
                .DrawInstanced(vertices, instances, first_vertex, first_instance);
        }
        true
    };
    unsafe { run(this, Call::Draw, (false, 0, |_| 0), record) };
}

/// `DrawIndexedInstanced(indices, instances, first index, base vertex,
/// first instance)`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn draw_indexed(
    this: *mut c_void,
    indices: u32,
    instances: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
) {
    let drawn = move |this| unsafe {
        draw_indexed_now(
            this,
            (indices, instances, first_index),
            (base_vertex, first_instance),
        );
    };
    unsafe { crate::list::thin::write(this, drawn) };
}

/// [`draw_indexed`] applied on the list at `this`.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn draw_indexed_now(
    this: *mut c_void,
    (indices, instances, first_index): (u32, u32, u32),
    (base_vertex, first_instance): (i32, u32),
) {
    unsafe { crate::list::state::draw(this) };
    let record = move |pc: &mut HostList,
                       _: &DrawState,
                       topology: Option<u32>,
                       made: &Arc<HostPipeline>| {
        crate::output::capture::targets::op(pc.number(), || {
            format!(
                "  indices {indices} x {instances} from {first_index}, {base_vertex}, {first_instance}"
            )
        });
        if topology == Some(RECTANGLE_LIST) && !made.rectangles {
            return refuse_rectangles();
        }
        unsafe {
            pc.call_list().DrawIndexedInstanced(
                indices,
                instances,
                first_index,
                base_vertex,
                first_instance,
            );
        }
        true
    };
    unsafe { run(this, Call::Draw, (true, 0, |_| 0), record) };
}

/// `Dispatch(x, y, z)`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn dispatch(this: *mut c_void, x: u32, y: u32, z: u32) {
    unsafe { dispatch_x(this, x, y, z, 0) };
}

/// `DispatchX(x, y, z, flags)`: counted in threads when `flags` carries
/// the console's bit for it and `RAVANA_THREAD_DIMENSIONS` is not `0`,
/// folded past 65,535 groups along X where its program takes the word,
/// else as wide along X as the card runs, numbered and noted for the
/// report of a lost device.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn dispatch_x(this: *mut c_void, x: u32, y: u32, z: u32, flags: u32) {
    let dispatched = move |this| unsafe { dispatch_x_now(this, [x, y, z], flags) };
    unsafe { crate::list::thin::write(this, dispatched) };
}

/// [`dispatch_x`] applied on the list at `this`.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn dispatch_x_now(this: *mut c_void, [x, y, z]: [u32; 3], flags: u32) {
    unsafe { crate::list::state::dispatch(this) };
    let threads = counts_threads(flags, !THREAD_DIMENSIONS.on());
    let shape = move |made: &HostPipeline| {
        let asked = if threads {
            let group = made
                .stages
                .first()
                .map_or([1; 3], |stage| stage.translation.group);
            groups([x, y, z], group)
        } else {
            [x, y, z]
        };
        let widest = crate::host::made().map_or(fold::ROW, super::clamp::run_widest);
        let (run, word) = fold::direct(asked, fold::word_place(made).is_some(), widest);
        (asked, run, word)
    };
    let record = move |pc: &mut HostList,
                       _: &DrawState,
                       _: Option<u32>,
                       made: &Arc<HostPipeline>| {
        let (asked, [x, y, z], word) = shape(made);
        let cut = word == 0 && [x, y, z] != asked;
        if cut && !CUT_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", ?asked, "a dispatch of more than 65,535 groups along an axis, which the card refuses, is cut there");
        }
        trail::note(
            pc,
            Note {
                what: What::Dispatch { groups: [x, y, z] },
                pipeline: Some(Arc::clone(made)),
                record: None,
            },
        );
        crate::output::capture::targets::op(pc.number(), || format!("  groups {x}x{y}x{z}"));
        unsafe { pc.call_list().Dispatch(x, y, z) };
        true
    };
    let threads = if threads { x } else { 0 };
    let word = move |made: &HostPipeline| shape(made).2;
    unsafe {
        run(this, Call::Dispatch, (false, threads, word), record);
    }
}

/// Runs a mesh dispatch of `x` groups on the list at `this`, cut at
/// 65,535.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn mesh(this: *mut c_void, x: u32) {
    let record = move |pc: &mut HostList, _: &DrawState, _: Option<u32>, _: &Arc<HostPipeline>| {
        let Some(newest) = pc.newest() else {
            return false;
        };
        unsafe { newest.DispatchMesh(mesh_groups(x).0, 1, 1) };
        true
    };
    unsafe { run(this, Call::Mesh, (false, 0, |_| 0), record) };
}

/// `DispatchMesh(x, y, z)`: one-dimensional, as the title's mesh programs
/// are.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn dispatch_mesh(this: *mut c_void, x: u32, _y: u32, _z: u32) {
    let dispatched = move |this| {
        unsafe { crate::list::state::draw(this) };
        unsafe { mesh(this, x) };
    };
    unsafe { crate::list::thin::write(this, dispatched) };
}

/// `DispatchMeshX(x, flags, indirect arguments, payload)`: an indirect one
/// is dropped, said once.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn dispatch_mesh_x(
    this: *mut c_void,
    x: u32,
    _flags: u32,
    indirect: u64,
    _payload: u64,
) {
    let dispatched = move |this| {
        unsafe { crate::list::state::draw(this) };
        if indirect != 0 {
            if !INDIRECT_MESH_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", "indirect mesh dispatches are dropped");
            }
            dropped(Why::IndirectMesh);
            return;
        }
        unsafe { mesh(this, x) };
    };
    unsafe { crate::list::thin::write(this, dispatched) };
}

/// The title address of the buffer `resource` at byte `offset`, none for
/// no resource.
///
/// # Safety
///
/// `resource` is null or a live title resource.
unsafe fn title_address(resource: *mut c_void, offset: u64) -> Option<u64> {
    if resource.is_null() {
        return None;
    }
    let object = unsafe { Object::<crate::resource::objects::Resource>::state(resource) };
    object.address().checked_add(offset)
}

/// Runs the indirect execution of up to `most` records of argument
/// `kind` at `stride` from title `arguments`, bounded by the count at
/// title `count` when given and by the records the copy of the arguments
/// holds, on the list at `this`: clamped into the list's scratch, bound as
/// a draw, mesh dispatch or dispatch, and executed from the scratch with
/// the count the clamp wrote there, so the execution reads no title
/// memory and no record the clamp did not write. It is numbered and noted
/// first, and its clamp writes what it let run in the trail, for the
/// report of a lost device. One of the ray-tracing structure builder's is
/// dropped while the builder does not run, and rests it when it cannot be
/// bound; draws under a quad sample mask run as [`masked`] says.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn run_indirect(
    this: *mut c_void,
    (kind, stride, most): (u32, u32, u32),
    arguments: u64,
    count: Option<u64>,
) {
    let Some(host) = crate::host::made() else {
        return;
    };
    let mut timed = Timed::begin(INDIRECT_KIND);
    let call = call_of(kind);
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    let ListState {
        host: pc,
        state,
        heaps,
        recorded,
        ..
    } = &mut *fields;
    let Some(pc) = pc.as_mut() else {
        return;
    };
    if state.pipeline == 0 {
        dropped(Why::NoPipeline);
        return;
    }
    let pipeline = unsafe {
        Object::<Pipeline>::state(std::ptr::with_exposed_provenance::<c_void>(state.pipeline))
    };
    let Some((made, builds)) = asked(pipeline) else {
        return;
    };
    let Some((made, quad)) = masked(call, state, pipeline, made) else {
        return;
    };
    timed.part(Part::Asked);
    twins_back(host, pc, (state, recorded));
    timed.part(Part::Twins);
    let Some((source, most, counted, made_signature, place)) =
        found(host, pc, &made, (kind, stride, most), (arguments, count))
    else {
        return;
    };
    if !binder::fits(&made, call) {
        dropped(Why::Misfit);
        return;
    }
    timed.part(Part::Found);
    if most == 1 && counted.is_none() && place.is_none() && runs_take(pipeline, kind, arguments) {
        let call = ((&*state, *heaps), (&made, pipeline, builds, quad));
        let record = (kind, stride, arguments, source);
        return run_together(host, pc, call.0, call.1, record, (made_signature, timed));
    }
    let keeps = super::sent::indirect_keeps();
    let recording = recording_list(pc, keeps);
    let number = noted(pc, pipeline, &made, (kind, stride, most));
    if kind != DISPATCH && most == 1 && count.is_none() {
        pc.targets.waited();
    }
    let Some(reading) = clamped_reading(
        host,
        pc,
        &recording,
        (kind, stride, most, number),
        (arguments, source, counted, place),
    ) else {
        dropped(Why::Unclamped);
        return;
    };
    timed.part(Part::Clamped);
    pc.note_work();
    let Some(watched) = bind_watched(
        host,
        pc,
        (state, *heaps),
        (&made, pipeline),
        (call, kind == INDEXED, 0, 0, quad),
    ) else {
        if builds {
            builder::rest(
                crate::frames_begun(),
                "an indirect execution of it found nothing to bind",
            );
        }
        dropped(Why::Unbound);
        return;
    };
    timed.part(Part::Bound);
    note_call(pc, pipeline, || format!("indirect {call:?} most {most}"));
    snap(host, pc, &watched, "before");
    stamp(host, pc, || {
        crate::output::card_times::Program::Title(Arc::clone(&made))
    });
    execute(pc, made_signature, &reading, keeps && place.is_none());
    timed.part(Part::Recorded);
    snap(host, pc, &watched, "after");
    read_back(
        host,
        pc,
        (number, kind, stride),
        (arguments, source),
        (&reading, if place.is_some() { 4 } else { 0 }),
    );
    after_indirect(host, pc, (state, *heaps), &made, kind);
    timed.done();
}

/// Whether the indirect execution of one record of `kind` at title
/// `arguments`, with no count and not folded, by the title's `pipeline`,
/// may run together with others, `RAVANA_CLAMP_RUNS`: its record is
/// clamped by the list's pass of many, not run as made, no capture
/// watches its pipeline, `RAVANA_BARRIER_EVERY` puts no barrier before it,
/// and it is no light gather an AMD card may put barriers around
/// ([`super::gathers::may_stand`]).
fn runs_take(pipeline: &Pipeline, kind: u32, arguments: u64) -> bool {
    super::runs::on()
        && super::batch::TOGETHER.on()
        && !runs_as_made(kind, arguments)
        && crate::output::capture::at::watched(pipeline).is_none()
        && !super::barrier_every::stands_before(
            call_of(kind),
            pipeline
                .record()
                .stages()
                .iter()
                .map(|shader| shader.short.as_str()),
        )
        && !super::gathers::may_stand(
            pipeline
                .record()
                .stages()
                .iter()
                .map(|shader| shader.short.as_str()),
        )
}

/// Whether the execution of one record of `kind` at title `arguments`, with
/// no count and not folded, runs from the record as made: as
/// `RAVANA_CLAMP_MADE` says of its kind, a mesh record as [`mesh_as_made`]
/// says of the switches and of whether the tessellation pass stored it.
fn runs_as_made(kind: u32, arguments: u64) -> bool {
    if kind != MESH {
        return super::clamp::made_for(kind);
    }
    mesh_as_made(
        (super::clamp::made_for(MESH), super::clamp::made_for(DRAW)),
        (
            super::mesh_records::on(),
            super::mesh_records::whole(arguments),
        ),
    )
}

/// Whether a mesh record runs as made, mesh records and draws running as
/// made as `mesh` and `draws` say, the tessellation pass making its records
/// whole as `patched` says and this record one it stored as `tessellated`
/// says: only where the pass makes its records whole, as its records' Y and
/// Z are 0 otherwise; then every record where mesh records run as made, and
/// the pass's own where draws do.
const fn mesh_as_made((mesh, draws): (bool, bool), (patched, tessellated): (bool, bool)) -> bool {
    patched && (mesh || (draws && tessellated))
}

/// An indirect execution of one record on its way into a run: its
/// pipelines, its record and what its bind set.
struct Together<'a> {
    /// The host pipeline.
    made: &'a Arc<HostPipeline>,
    /// The title's pipeline.
    pipeline: &'a Pipeline,
    /// The kind of its record, as D3D12 numbers the argument.
    kind: u32,
    /// The title's stride of its records.
    stride: u32,
    /// The record's title address.
    arguments: u64,
    /// The record's card address in its copy.
    source: u64,
    /// Its number, as the trail and a kept frame's calls name it.
    number: u64,
    /// The record as the pass asks for it: its copy's card address, its
    /// byte there, its kind and the title's copies and clears counted.
    asked: (u64, u64, u32, u64),
    /// What its bind set, kept rather than recorded.
    kept: super::runs::Captured,
}

/// Runs on `pc`, of `host`'s device, the indirect execution of the one
/// record of `kind`, `stride` bytes long, at title `arguments`, at card
/// address `source` in its copy, by `made` for the title's `pipeline`,
/// from the list's draw `state` and title `heaps`, as part of a run,
/// `RAVANA_CLAMP_RUNS`: bound first with what it sets kept, then joined to
/// the list's open run where the runs' rules let it, recording nothing;
/// else recorded as [`run_first`] says, `alone` the signature of one
/// record. Its parts are timed on `timed`, done once it ran.
fn run_together(
    host: &Host,
    pc: &mut HostList,
    (state, heaps): (&DrawState, [usize; 2]),
    (made, pipeline, builds, quad): (&Arc<HostPipeline>, &Pipeline, bool, u32),
    (kind, stride, arguments, source): (u32, u32, u64, u64),
    (alone, mut timed): (&ID3D12CommandSignature, Timed),
) {
    let call = call_of(kind);
    let number = noted(pc, pipeline, made, (kind, stride, 1));
    if kind != DISPATCH {
        pc.targets.waited();
    }
    let base = record_buffer(host, pc, (arguments, stride), |buffer| buffer.gpu);
    let Some((base, offset)) = base.and_then(|base| Some((base, source.checked_sub(base)?))) else {
        dropped(Why::Unclamped);
        return;
    };
    let writes = super::clamp::epoch(pc);
    pc.note_work();
    let mut kept = super::runs::Captured::default();
    let words = (call, kind == INDEXED, 0, 0, quad);
    if !bind_call_into(host, pc, (state, heaps), made, words, Some(&mut kept)) {
        if builds {
            builder::rest(
                crate::frames_begun(),
                "an indirect execution of it found nothing to bind",
            );
        }
        dropped(Why::Unbound);
        return;
    }
    timed.part(Part::Bound);
    let run = super::runs::signature(host.device(), made, kind);
    let laid = run.and_then(|run| Some((run, kept.prefix(&run.layout)?)));
    let together = Together {
        made,
        pipeline,
        kind,
        stride,
        arguments,
        source,
        number,
        asked: (base, offset, kind, writes),
        kept,
    };
    if let Some((run, prefix)) = &laid {
        let record = RunRecord {
            prefix,
            stride: run.layout.stride,
        };
        let key = Arc::as_ptr(made).addr();
        let counts = (pc.title_calls(), pc.recorded());
        let asked = together.asked;
        match pc
            .indirect
            .join_run(asked, record, (key, &together.kept), counts)
        {
            Ok(()) => {
                super::runs::count(Way::Joined);
                timed.part(Part::Clamped);
                after_indirect(host, pc, (state, heaps), made, kind);
                timed.done();
                return;
            }
            Err(apart) => super::runs::count(Way::Apart(apart)),
        }
    }
    run_first(
        host,
        pc,
        (state, heaps),
        together,
        laid.as_ref(),
        (alone, timed),
    );
}

/// Records on `pc`, of `host`'s device, from the list's draw `state` and
/// title `heaps`, the execution `together` that joined no run: what its
/// bind set, then its execution, at once, as the first record of a new run
/// where its pipeline's records carry their root arguments as `laid` says,
/// its record and the run's count read from the pass, which later
/// executions may join; else by `alone`, the signature of one record, from
/// its place as any record the pass clamps is. Its parts are timed on
/// `timed`, done once it ran.
fn run_first(
    host: &Host,
    pc: &mut HostList,
    (state, heaps): (&DrawState, [usize; 2]),
    together: Together<'_>,
    laid: Option<&(&super::runs::RunSignature, Vec<u32>)>,
    (alone, mut timed): (&ID3D12CommandSignature, Timed),
) {
    let Together {
        made,
        pipeline,
        kind,
        stride,
        arguments,
        source,
        number,
        asked,
        kept,
    } = together;
    let recording = pc.list().clone();
    let head = laid.and_then(|(run, prefix)| {
        let record = RunRecord {
            prefix,
            stride: run.layout.stride,
        };
        let trim = super::batch::EMPTY.on();
        let (indirect, scratch, mut stamp) = pc.clamp_parts(host);
        indirect
            .run_head(host, &recording, scratch, asked, (record, trim), &mut stamp)
            .map(|(places, at, fits)| {
                let header = u64::from(super::runs::RUN_HEADER_BYTES);
                let reading = Reading {
                    arguments: places.clone(),
                    offset: at,
                    most: fits,
                    count: Some((places, at - header)),
                };
                (*run, reading)
            })
    });
    super::runs::count(if head.is_some() {
        Way::Head
    } else {
        Way::Alone
    });
    let (run, reading) = match head {
        Some((run, reading)) => (Some(run), Some(reading)),
        None => (
            None,
            batched(host, pc, &recording, (arguments, source, kind, stride)),
        ),
    };
    let Some(reading) = reading else {
        dropped(Why::Unclamped);
        return;
    };
    timed.part(Part::Clamped);
    pc.binds.forget();
    kept.replay(&mut CardRecorder {
        list: pc.state_list().clone(),
        sent: None,
    });
    note_call(pc, pipeline, || {
        format!("indirect {:?} most 1", call_of(kind))
    });
    stamp(host, pc, || {
        crate::output::card_times::Program::Title(Arc::clone(made))
    });
    let (signature, skipped) = run.map_or((alone, 0), |run| {
        (&run.signature, u64::from(run.layout.prefix) * 4)
    });
    execute(pc, signature, &reading, false);
    timed.part(Part::Recorded);
    if run.is_some() {
        let (calls, recorded) = (pc.title_calls(), pc.recorded());
        pc.indirect.run_opened(OpenRun {
            pipeline: Arc::as_ptr(made).addr(),
            kind,
            bound: kept,
            pass: 0,
            calls,
            recorded,
        });
    }
    read_back(
        host,
        pc,
        (number, kind, stride),
        (arguments, source),
        (&reading, skipped),
    );
    after_indirect(host, pc, (state, heaps), made, kind);
    timed.done();
}

/// Where an indirect execution's records are found: the card address of
/// the copy holding them, how many it runs, the card address of its count
/// when it has one, its command signature and where its program takes a
/// folded dispatch's word.
type Found<'a> = (
    u64,
    u32,
    Option<u64>,
    &'a ID3D12CommandSignature,
    Option<(u32, u32)>,
);

/// Finds on `pc`, of `host`, the records of an indirect execution by
/// `made` of `most` records of `kind`, `stride` bytes apart, at title
/// address `arguments`, with its count at `count` when it has one: none,
/// dropped and counted as uncopied, when no copy holds the records or the
/// count or no signature runs them, and none uncounted when no record is
/// held.
fn found<'a>(
    host: &Host,
    pc: &mut HostList,
    made: &'a HostPipeline,
    (kind, stride, most): (u32, u32, u32),
    (arguments, count): (u64, Option<u64>),
) -> Option<Found<'a>> {
    let bytes = u64::from(stride) * u64::from(most.max(1));
    let found = pc.find(host, arguments, bytes);
    let counted = count.map(|count| pc.find(host, count, 4).map(|(gpu, _)| gpu));
    let (signature, place) = execution_signature(host, made, (kind, stride));
    let (Some((source, rest)), Some(signature), false) = (found, signature, counted == Some(None))
    else {
        dropped(Why::Uncopied);
        return None;
    };
    let most = most.min(u32::try_from(rest / u64::from(stride.max(1))).unwrap_or(u32::MAX));
    (most > 0).then_some((source, most, counted.flatten(), signature, place))
}

/// The command signature an indirect execution of records of `kind`,
/// `stride` bytes apart, by `made` runs with, and where its program takes
/// the word of a folded dispatch: the folded dispatches' signature for a
/// dispatch whose program takes the word, unless such dispatches run
/// unfolded, as [`super::clamp::unfolded`] says, else the signature of one
/// argument.
fn execution_signature<'a>(
    host: &Host,
    made: &'a HostPipeline,
    (kind, stride): (u32, u32),
) -> (Option<&'a ID3D12CommandSignature>, Option<(u32, u32)>) {
    let place = if kind == DISPATCH && !super::clamp::unfolded(host) {
        fold::word_place(made)
    } else {
        None
    };
    let made = match place {
        Some(place) => fold::signature(host.device(), made, place),
        None => signature(host.device(), kind, stride),
    };
    (made, place)
}

/// After an indirect execution of records of `kind` by `made` on `pc`: a
/// light gather's full barrier on an AMD card ([`super::gathers`]), the
/// open pass of clamps closed as what ran may write what later executions
/// read, the pipeline kept until the list has run, the execution counted,
/// and after a dispatch the fill light's pass, from the list's draw
/// `state` and title `heaps`.
fn after_indirect(
    host: &Host,
    pc: &mut HostList,
    (state, heaps): (&DrawState, [usize; 2]),
    made: &Arc<HostPipeline>,
    kind: u32,
) {
    super::gathers::at(host, pc, call_of(kind), made);
    if kind == DISPATCH {
        pc.indirect.dispatched();
    } else if stores(made) {
        pc.indirect.close_batch(Closed::Store);
    }
    pc.indirect.keep(made);
    count_ran(true);
    crate::phase::ran(kind == DISPATCH);
    if kind == DISPATCH {
        fill_light::after_dispatch(host, pc, (state, heaps), made, true);
    }
}

/// `ExecuteIndirect(signature, most, arguments, offset, count, count
/// offset)`, spec 06 3.9: a signature of one argument, a draw, indexed
/// draw, dispatch (the console's dispatch in one pass among them) or mesh
/// dispatch, runs through the clamp; others are dropped, said once.
///
/// # Safety
///
/// `this` is a live list; `signature` is null or a live command
/// signature; `arguments` and `count` are null or live title resources.
pub unsafe extern "system" fn execute_indirect(
    this: *mut c_void,
    command: *mut c_void,
    most: u32,
    arguments: *mut c_void,
    offset: u64,
    count: *mut c_void,
    count_offset: u64,
) {
    let (command, arguments, count) = (
        command.expose_provenance(),
        arguments.expose_provenance(),
        count.expose_provenance(),
    );
    let executed = move |this| {
        let place = std::ptr::with_exposed_provenance_mut::<c_void>;
        let objects = (place(command), place(arguments), place(count));
        unsafe { execute_indirect_now(this, objects, most, (offset, count_offset)) };
    };
    unsafe { crate::list::thin::write(this, executed) };
}

/// [`execute_indirect`] applied on the list at `this`, of the command
/// signature, arguments and count `objects`.
///
/// # Safety
///
/// As [`execute_indirect`].
unsafe fn execute_indirect_now(
    this: *mut c_void,
    (command, arguments, count): (*mut c_void, *mut c_void, *mut c_void),
    most: u32,
    (offset, count_offset): (u64, u64),
) {
    unsafe { crate::list::state::draw(this) };
    let Some((stride, kinds)) = (unsafe { crate::descriptor::signature::layout(command) }) else {
        return;
    };
    let kind = match kinds {
        [argument] => match argument[0] {
            kind @ (DRAW | INDEXED | DISPATCH | MESH) => Some(kind),
            ONE_PASS_DISPATCH => Some(DISPATCH),
            _ => None,
        },
        _ => None,
    };
    let at = unsafe { title_address(arguments, offset) };
    let (Some(kind), Some(at)) = (kind, at) else {
        if !SIGNATURE_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", stride, arguments = kinds.len(), "an indirect execution of a signature Ravana does not run is dropped");
        }
        dropped(Why::Unsigned);
        return;
    };
    let counted = unsafe { title_address(count, count_offset) };
    unsafe { run_indirect(this, (kind, stride, most), at, counted) };
}

#[cfg(test)]
mod tests {
    use std::sync::PoisonError;
    use std::sync::atomic::Ordering;

    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_DESCRIPTOR_HEAP_DESC,
        D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE,
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
        D3D12_SHADER_BYTECODE, ID3D12DescriptorHeap, ID3D12GraphicsCommandList,
        ID3D12PipelineState, ID3D12RootSignature,
    };
    use windows::core::Interface;

    use super::{
        DISPATCH, FINDS_ONCE_TESTED, HostList, Reading, execute, made_ordered, mesh_as_made,
        record_buffer, recording_list, signature, skewed,
    };
    use crate::host::Host;
    use crate::list::barrier::barrier_groups;
    use crate::list::barrier::scopes::{self, TitleBuffer, TitleGroup};
    use crate::list::object::{List, make_list};
    use crate::memory::factory::{Kind, make};
    use crate::object::{Object, S_OK, release};

    /// A compute program that does nothing, with its root signature.
    const NOTHING: &str = r#"
[RootSignature("")]
[numthreads(1, 1, 1)]
void main() {}
"#;

    /// Writes a dispatch record of two groups at the start of its buffer.
    const WRITER: &str = r#"
RWByteAddressBuffer records : register(u0);
[RootSignature("UAV(u0)")]
[numthreads(1, 1, 1)]
void main() { records.Store3(0, uint3(2, 1, 1)); }
"#;

    /// Counts its groups at the start of its buffer.
    const COUNTER: &str = r#"
RWByteAddressBuffer counted : register(u0);
[RootSignature("UAV(u0)")]
[numthreads(1, 1, 1)]
void main() { uint before; counted.InterlockedAdd(0, 1, before); }
"#;

    /// The compute program of HLSL `source` on `host`, with its root
    /// signature.
    fn program(host: &Host, source: &str) -> (ID3D12RootSignature, ID3D12PipelineState) {
        let device = host.device();
        let code = ravana_d3d::compile_hlsl(source, "main", "cs_5_1").unwrap();
        let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &code) }.unwrap();
        let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: unsafe { std::mem::transmute_copy(&root) },
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let pipeline: ID3D12PipelineState =
            unsafe { device.CreateComputePipelineState(&raw const description) }.unwrap();
        (root, pipeline)
    }

    /// A barrier entry of the title's for a buffer of `sync` and `access`
    /// before and after.
    const fn title_buffer(sync: [u32; 2], access: [u32; 2]) -> TitleBuffer {
        TitleBuffer {
            sync,
            access,
            resource: 0,
            offset: 0,
            size: u64::MAX,
        }
    }

    /// A shader-visible descriptor heap of one slot of `kind` on `host`.
    fn heap(host: &Host, kind: D3D12_DESCRIPTOR_HEAP_TYPE) -> ID3D12DescriptorHeap {
        let description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: kind,
            NumDescriptors: 1,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        unsafe { host.device().CreateDescriptorHeap(&raw const description) }.unwrap()
    }

    /// Binds the compute `root` and `pipeline` under `heaps` on `pc`, as a
    /// dispatch's bind does with binds-once on: whether each of the heaps,
    /// the root signature and the pipeline was sent.
    fn bind(
        pc: &mut HostList,
        heaps: &[ID3D12DescriptorHeap; 2],
        (root, pipeline): (&ID3D12RootSignature, &ID3D12PipelineState),
    ) -> [bool; 3] {
        let mut sent = std::mem::take(&mut pc.binds);
        sent.meet(pc.touched());
        let sends = [
            sent.heaps([&heaps[0], &heaps[1]]),
            sent.root(true, root),
            sent.pipeline(pipeline),
        ];
        let list = pc.state_list();
        if sends[0] {
            unsafe { list.SetDescriptorHeaps(&[Some(heaps[0].clone()), Some(heaps[1].clone())]) };
        }
        if sends[1] {
            unsafe { list.SetComputeRootSignature(root) };
        }
        if sends[2] {
            unsafe { list.SetPipelineState(pipeline) };
        }
        pc.binds = sent;
        sends
    }

    /// On the card: an indirect execution recorded as a call of the
    /// title's, its signature holding only the dispatch, leaves the list's
    /// count of other recordings where it was, and the next bind finds the
    /// heaps, root signature and pipeline the list holds; one recorded
    /// among Ravana's own recordings moves the count, as a clamp counted
    /// with `touch` does, and the next bind sends all three again.
    #[test]
    fn executions_as_calls_keep_the_bind_state() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(host) = crate::host::host() else {
            return;
        };
        let device = host.device();
        let (root, pipeline) = program(host, NOTHING);
        let heaps = [
            heap(host, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV),
            heap(host, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER),
        ];
        let records = make(host, Kind::Upload, 256).unwrap();
        let to = std::ptr::with_exposed_provenance_mut::<u32>(records.cpu);
        unsafe { to.copy_from_nonoverlapping([0_u32; 3].as_ptr(), 3) };
        let reading = Reading {
            arguments: records.resource.clone(),
            offset: 0,
            most: 1,
            count: None,
        };
        let dispatches = signature(device, DISPATCH, 12).unwrap();
        let state = (&root, &pipeline);
        let mut pc = HostList::fresh(host).unwrap();
        let first = bind(&mut pc, &heaps, state);
        let before = pc.touched();
        execute(&pc, dispatches, &reading, true);
        let kept = (pc.touched() == before, bind(&mut pc, &heaps, state));
        execute(&pc, dispatches, &reading, false);
        let forgotten = bind(&mut pc, &heaps, state);
        pc.touch();
        let touched = bind(&mut pc, &heaps, state);
        assert!(pc.close().is_ok());
        assert_eq!(first, [true; 3]);
        assert_eq!(kept, (true, [false; 3]));
        assert_eq!(forgotten, [true; 3]);
        assert_eq!(touched, [true; 3]);
    }

    /// On the card, where it takes enhanced barriers, with the debug layer
    /// when asked: on a title list, after a dispatch that wrote a record,
    /// the title's call of a global barrier from compute's unordered writes
    /// to the argument fetch is held, and it stands for the record run as
    /// made, so the execution takes no barrier of Ravana's, recorded as a
    /// call of the title's or among Ravana's own recordings; the list the
    /// execution is recorded into puts the held barrier on the list first.
    /// After another dispatch, the title's barrier for shaders' reads alone
    /// does not stand, and Ravana's own is recorded. The three executions
    /// run the two groups the record asks, each.
    #[test]
    fn held_title_barriers_order_records_run_as_made() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        ravana_sys::probe::install();
        let Some(host) = crate::host::host() else {
            return;
        };
        if !crate::list::barrier::takes_enhanced(host.device()) {
            return;
        }
        scopes::TESTED.store(scopes::SCOPES, Ordering::Relaxed);
        let (writer_root, writer) = program(host, WRITER);
        let (counter_root, counter) = program(host, COUNTER);
        let dispatches = signature(host.device(), DISPATCH, 12).unwrap();
        let records = make(host, Kind::Unordered, 256).unwrap();
        let tally = make(host, Kind::Shared, 256).unwrap();
        let groups_ran = std::ptr::with_exposed_provenance_mut::<u32>(tally.cpu);
        unsafe { groups_ran.write_volatile(0) };
        let reading = Reading {
            arguments: records.resource.clone(),
            offset: 0,
            most: 1,
            count: None,
        };
        let fetch = [title_buffer([0x80, 0x800], [0x10, 0x200])];
        let reads = [title_buffer([0x80, 0x80], [0x10, 0x80])];
        let mut list = std::ptr::null_mut();
        let id = ID3D12GraphicsCommandList::IID;
        assert_eq!(
            unsafe { make_list(0, true, &raw const id, &raw mut list) },
            S_OK
        );
        let state = unsafe { Object::<List>::state(list) };
        let mut seen = Vec::new();
        for (entries, keeps) in [(&fetch, true), (&fetch, false), (&reads, true)] {
            {
                let mut fields = state.lock();
                let pc = fields.host.as_mut().unwrap();
                let recording = pc.list();
                unsafe { recording.SetComputeRootSignature(&writer_root) };
                unsafe { recording.SetPipelineState(&writer) };
                unsafe { recording.SetComputeRootUnorderedAccessView(0, records.gpu) };
                unsafe { recording.Dispatch(1, 1, 1) };
                pc.recorded_work();
                pc.indirect.dispatched();
            }
            let groups = [TitleGroup {
                kind: 2,
                count: 1,
                records: entries.as_ptr().expose_provenance(),
            }];
            unsafe { barrier_groups(list, 1, groups.as_ptr()) };
            unsafe { crate::list::thin::settle(list) };
            let mut fields = state.lock();
            let pc = fields.host.as_mut().unwrap();
            let held = pc.holds_barriers();
            let recording = recording_list(pc, keeps);
            let put = !pc.holds_barriers();
            let ordered = made_ordered(host, pc, &recording, DISPATCH);
            let set = pc.state_list();
            unsafe { set.SetComputeRootSignature(&counter_root) };
            unsafe { set.SetPipelineState(&counter) };
            unsafe { set.SetComputeRootUnorderedAccessView(0, tally.gpu) };
            execute(pc, dispatches, &reading, keeps);
            seen.push((held, put, ordered));
        }
        scopes::TESTED.store(0, Ordering::Relaxed);
        let mut recorded = state.lock().host.take().unwrap();
        assert!(recorded.close().is_ok());
        host.run_now(&[recorded.command_list()]).unwrap();
        let ran = unsafe { groups_ran.read_volatile() };
        drop(recorded);
        assert_eq!(unsafe { release::<List>(list) }, 0);
        assert_eq!(
            seen,
            [
                (true, true, Some(false)),
                (true, true, Some(false)),
                (true, true, Some(true)),
            ]
        );
        assert_eq!(ran, 6);
        assert_eq!(crate::removal::layer_messages(host.device()), None);
    }

    /// A mesh record runs as made only where the tessellation pass makes
    /// its records whole: then every one where mesh records run as made,
    /// and the pass's own where only draws do; nowhere without the pass's
    /// records made whole.
    #[test]
    fn mesh_records_run_as_made_by_the_rule() {
        let cases = [
            ((true, true), (true, false), true),
            ((true, false), (true, false), true),
            ((false, true), (true, true), true),
            ((false, true), (true, false), false),
            ((true, true), (false, true), false),
            ((true, true), (false, false), false),
            ((false, false), (true, true), false),
        ];
        for (made, records, expected) in cases {
            assert_eq!(
                mesh_as_made(made, records),
                expected,
                "{made:?} {records:?}"
            );
        }
    }

    /// A raw view over copy bytes on 16 bytes starts there; an unordered
    /// one off 16 bytes starts at the 16-byte line before, longer by the
    /// skew, and a shader one off 16 bytes has none.
    #[test]
    fn raw_views_start_on_16_bytes() {
        assert_eq!(skewed(0x40, 0x100, false), Some((0x40, 0x100)));
        assert_eq!(skewed(0x44, 0x100, true), Some((0x40, 0x104)));
        assert_eq!(skewed(0x4F, 8, true), Some((0x40, 0x17)));
        assert_eq!(skewed(0x44, 0x100, false), None);
    }

    /// An indirect execution's record, found by the list as its records'
    /// place is found, is read from that copy's buffer through the list's
    /// kept answers with no find asked of the memory table again
    /// (`RAVANA_FINDS_ONCE`); without it the table is asked again, giving
    /// the same buffer.
    #[test]
    fn records_are_read_from_the_copy_they_were_found_in() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(host) = crate::host::host() else {
            return;
        };
        let length = 64_usize << 10;
        let title = vec![0_u8; length];
        let start = title.as_ptr().expose_provenance() as u64;
        let object = 0x5150_00A1_usize;
        crate::memory::table::register(start, length as u64, object);
        let record = start + 0x200;
        let mut asked = Vec::new();
        let mut bases = Vec::new();
        for once in [true, false] {
            crate::list::found::TESTED.set(true);
            FINDS_ONCE_TESTED.set(Some(once));
            let mut list = HostList::fresh(host).unwrap();
            let found = list.find(host, record, 20).map(|(gpu, _)| gpu);
            let before = crate::memory::table::finds_tested();
            let base = record_buffer(host, &mut list, (record, 20), |buffer| buffer.gpu);
            asked.push(crate::memory::table::finds_tested() - before);
            bases.push((found, base));
            list.recycle();
        }
        FINDS_ONCE_TESTED.set(None);
        crate::list::found::TESTED.set(false);
        crate::memory::table::unregister(start, object);
        drop(title);
        assert_eq!(asked, [0, 1]);
        assert_eq!(bases[0], bases[1]);
        let (Some(found), Some(base)) = bases[0] else {
            panic!("no copy held the record: {bases:?}");
        };
        assert_eq!(found - base, 0x200);
    }
}
