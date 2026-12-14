//! The indirect argument clamp, spec 06 3.10.2. The game's own compute
//! passes write most indirect arguments, and a pass dropped or translated
//! wrongly leaves whatever memory held: a draw of four billion vertices
//! runs until the driver resets the card. So the active records are
//! copied and bounded on the card, into a scratch buffer of the PC list,
//! just before an execution reads them, the title's arguments and counts
//! untouched. Each list has a budget of 2^27 vertex instances or threads,
//! zeroed in the list before its first clamp, past which records run
//! empty, the charge landing however many groups race for it. The count
//! the execution reads is the clamp's own, the records' number bounded by
//! the most there may be, kept in the scratch after the last record there
//! may be, so an execution reads nothing of the title's memory and no
//! record past the count, which is left as it was. The scratch stays
//! readable as arguments between clamps, so draws reading records clamped
//! together follow one another with nothing between, and goes back to
//! common once, at the list's close, when the budget's words go to memory
//! the processor reads at the next submission. A clamp given a trail
//! writes there what it let run, which the processor can read after the
//! card is lost, `draw::trail`. Executions of one record with no count,
//! nearly all of the title's, are clamped together instead by a pass of
//! the list's, `draw::batch`, from the first of them until anything may
//! have written what they read: after a dispatch, a wait of the title's, a
//! barrier or a pipeline sync, or an indirect draw, as what a dispatch
//! writes is not there for later commands before such a wait
//! (`RAVANA_CLAMP_PAST_DISPATCHES=0` closes it at the dispatch); a draw
//! whose program stores; a copy or clear of the title's; or a pass that
//! cannot take the next record, as the spec's pass does. The state the
//! title sets leaves the pass open. Each reads its record in the pass's
//! places, which go back to common at the list's close as the scratch
//! does. Every pass moves those places from argument reads to unordered
//! access and back, which holds it behind every execution of the passes
//! before, and waits for every unordered access first; with
//! `RAVANA_CLAMP_QUIET=1`, where the host takes enhanced barriers, a pass
//! writes places of its own instead, which no execution before it read,
//! left in the common state, waits for what may have written records only
//! when a dispatch or a storing draw came since the list last waited for
//! every unordered access, as the title's waits and its barriers on
//! buffers make it, and is followed by one enhanced barrier from compute's
//! writes to the argument fetches. Unless `RAVANA_CLAMP_MADE=0` such
//! executions run from the record where it lies instead, unclamped, where
//! the host takes enhanced barriers: mesh dispatches too where the
//! tessellation pass's records are made whole, every kind but mesh
//! dispatches with `1`, and only the dispatches with `dispatches`. One
//! barrier orders them after what may have written their records until
//! what closes a pass comes. How each execution was clamped is counted for a line a second,
//! `draw::clamped`.

use std::collections::HashSet;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use ravana_core::switches::{Flag, Rule, Text};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_BARRIER_FLAG_NONE,
    D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_BARRIER_TYPE_UAV,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_RESOURCE_UAV_BARRIER,
    D3D12_SHADER_BYTECODE, D3D12_WRITEBUFFERIMMEDIATE_PARAMETER, ID3D12Device,
    ID3D12GraphicsCommandList, ID3D12GraphicsCommandList2, ID3D12PipelineState, ID3D12Resource,
    ID3D12RootSignature,
};
use windows::core::Interface;

use super::clamped::{self, Closed, How};
use super::runs::{Apart, OpenRun};
use super::scratch::Scratch;
use super::{batch, fold, indirect};
use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};
use crate::pipeline::host_build::HostPipeline;

/// The clamp's program.
const SOURCE: &str = include_str!("clamp.hlsl");

/// The name the card's clock stamps the clamps' passes and clamps alone
/// under, with `RAVANA_CARD_TIMES=1`; an execution joining an open pass
/// records nothing and takes no stamp.
pub const STAMPED: &str = "indirect clamp";

/// Dispatches on an AMD or NVIDIA card as wide as asked, up to 2^20
/// groups, unless `0`.
static WIDE: Text = Text::new("RAVANA_INDIRECT_WIDE");

/// Which executions of one record with no count run from the record as
/// made, unclamped, where the host takes enhanced barriers:
/// `RAVANA_CLAMP_MADE`, every kind unless set or with `all`, every kind but
/// mesh dispatches with `1`, `dispatches` for dispatches alone, none with
/// `0` or any other text. A console mesh record names only its X, and the
/// card would run a record whose Y or Z is 0 as no groups. The tessellation
/// pass is the one writer of mesh records that stores Y and Z as 0, and
/// unless `RAVANA_MESH_RECORDS=0` it stores them as X by one by one,
/// [`super::mesh_records`]; every other writer stores X by one by one
/// itself. So mesh dispatches run as made only where the pass's records are
/// made whole, and are clamped elsewhere, the clamp writing them as X by
/// one by one.
static MADE: Text = Text::new("RAVANA_CLAMP_MADE");

/// Whether an execution of one record of `kind` with no count runs from
/// the record as made, as `RAVANA_CLAMP_MADE` says.
pub fn made_for(kind: u32) -> bool {
    made_by(MADE.get(), kind)
}

/// The count of `pc` that tells whether what may write records came since
/// a pass of clamps opened, or since records executed as made were last
/// ordered: the title's copies and clears.
pub fn epoch(pc: &crate::list::host::HostList) -> u64 {
    pc.title_writes()
}

/// Whether an indirect dispatch whose program takes the folded dispatch's
/// word runs by the dispatch's own signature on a card that runs wide
/// dispatches, its word 0 as the bind leaves it: one of one record with no
/// count then runs from the record as made, as other dispatches do, and
/// others are clamped unfolded. Such a card folds nothing it runs, so the
/// clamps' pass took every such dispatch for nothing, some 260 a frame and
/// 3.3 ms of the card's in the prison: `RAVANA_UNFOLDED_INDIRECT`, on
/// unless 0. D3D12 documents 65,535 groups along an axis and nothing
/// checks an indirect record against it, so this stands only on a card
/// [`widest`] finds running wider; any other keeps the fold.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests run indirect dispatches unfolded only where a test has it"
    )
)]
static UNFOLDED: Flag = Flag::new("RAVANA_UNFOLDED_INDIRECT", Rule::OnUnlessZero);

/// Whether a list keeps each bound pipeline only once, with no reference
/// count change for a pipeline it already holds: `RAVANA_KEEP_ONCE`, on
/// unless 0.
static KEEP_ONCE: Flag = Flag::new("RAVANA_KEEP_ONCE", Rule::OnUnlessZero);

/// Items a list keeps alive until it has run, each held once. With `once`,
/// a lookup by address finds an item already held, checking the last one
/// first, so a repeat costs no reference count change and no list scan.
/// Without it, every call clones the reference and scans the whole list,
/// as before.
#[derive(Debug)]
pub struct Kept<T> {
    /// The items held, each once.
    items: Vec<Arc<T>>,
    /// The addresses of the items held, used with `once`.
    places: HashSet<usize>,
    /// The address of the item kept last; 0 for none.
    last: usize,
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            places: HashSet::new(),
            last: 0,
        }
    }
}

impl<T> Kept<T> {
    /// Keeps `item` until [`Kept::clear`]. See [`Kept`] for what `once`
    /// changes.
    pub fn keep(&mut self, item: &Arc<T>, once: bool) {
        if !once {
            let item = Arc::clone(item);
            if !self.items.iter().any(|kept| Arc::ptr_eq(kept, &item)) {
                self.items.push(item);
            }
            return;
        }
        let place = Arc::as_ptr(item).addr();
        if place == self.last {
            return;
        }
        self.last = place;
        if self.places.insert(place) {
            self.items.push(Arc::clone(item));
        }
    }

    /// Releases every item held.
    pub fn clear(&mut self) {
        self.items.clear();
        self.places.clear();
        self.last = 0;
    }

    /// The items held, in the order they were first kept.
    pub fn items(&self) -> &[Arc<T>] {
        &self.items
    }
}

/// Whether the tests run indirect dispatches unfolded whatever the switch
/// says.
#[cfg(test)]
pub(crate) static UNFOLDED_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether indirect dispatches of programs that take the folded dispatch's
/// word run unfolded on `host`: as `RAVANA_UNFOLDED_INDIRECT` says, on
/// unless 0, or in tests as a test has it, on a card whose widest dispatch passes 65,535 groups.
pub fn unfolded(host: &Host) -> bool {
    #[cfg(test)]
    let on = UNFOLDED_TESTED.load(Ordering::Relaxed);
    #[cfg(not(test))]
    let on = UNFOLDED.on();
    on && run_widest(host) > fold::ROW
}

/// Whether the text `switch` of `RAVANA_CLAMP_MADE`, `None` when unset,
/// runs an execution of `kind` from the record as made: in the prison's
/// sunlit rooms the checks took 724-766 ms of the card's second a frame,
/// and with only mesh dispatches left in them, 0.42 to 0.65 ms a frame in
/// 20 to 47 passes.
fn made_by(switch: Option<&str>, kind: u32) -> bool {
    match switch {
        None | Some("all") => true,
        Some("1") => kind != indirect::MESH,
        Some("dispatches") => kind == indirect::DISPATCH,
        _ => false,
    }
}

/// Whether passes of clamps write places of their own and are ordered by
/// enhanced barriers alone, where the host takes them:
/// `RAVANA_CLAMP_QUIET`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests take the quiet passes only as each test says"
    )
)]
static QUIET: Flag = Flag::new("RAVANA_CLAMP_QUIET", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What the tests take [`quiet_on`] to say on their thread.
    pub(crate) static QUIET_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether passes of clamps write places of their own, ordered by enhanced
/// barriers alone: `RAVANA_CLAMP_QUIET`, on unless 0; in tests only as the
/// test on the thread says, so each test runs the passes it means.
pub fn quiet_on() -> bool {
    #[cfg(test)]
    {
        QUIET_TESTED.get()
    }
    #[cfg(not(test))]
    {
        QUIET.on()
    }
}

/// The passes a buffer of quiet places holds, each its own
/// [`batch::DESTINATION_BYTES`].
const QUIET_PASSES: u64 = 64;

/// The passes a buffer of quiet places holds where runs are on, each its
/// own [`batch::RUN_DESTINATION_BYTES`], a buffer as large as without.
const QUIET_RUN_PASSES: u64 = 16;

/// The passes a buffer of quiet places holds: fewer, larger ones where runs
/// are on.
fn quiet_passes() -> u64 {
    if super::runs::on() {
        QUIET_RUN_PASSES
    } else {
        QUIET_PASSES
    }
}

/// What a pass is asked to take for an execution: its record alone, with
/// its count after it, or as the first record of a run, written as the
/// run's record says, its count counting only up to the last record asking
/// for any work when the flag is set.
#[derive(Debug, Clone, Copy)]
enum Ask<'a> {
    /// The record alone.
    Alone,
    /// The first record of a run.
    Head(batch::RunRecord<'a>, bool),
}

impl Ask<'_> {
    /// The destination byte `table` gives the record of `kind` at byte
    /// `offset` of the copy at card address `copy` as asked, and how many
    /// records of its run fit, 1 for a record alone; none when it cannot.
    fn place(
        self,
        table: &mut batch::JobList,
        (copy, offset, kind): (u64, u64, u32),
    ) -> Option<(u32, u32)> {
        match self {
            Self::Alone => table.slot_of(copy, offset, kind).map(|place| (place, 1)),
            Self::Head(record, trim) => table.run_head((copy, offset, kind), record, trim),
        }
    }
}

/// AMD's PCI vendor id.
const AMD: u32 = 0x1002;

/// NVIDIA's PCI vendor id.
const NVIDIA: u32 = 0x10DE;

/// The widest dispatch along X on a card whose dispatch counts are 32
/// bits, as the console's are.
pub(super) const WIDEST_WIDE: u32 = 1 << 20;

/// The widest dispatch along X on other cards.
pub(super) const WIDEST: u32 = 65_535;

/// The records a group of the clamp takes.
const GROUP: u32 = 64;

/// The flag of a clamp whose count bounds its records.
const COUNTED: u32 = 1;

/// The flag of a clamp ahead of the records' use.
const AHEAD: u32 = 2;

/// The flag of a clamp that writes what it let run in a trail.
const TRAIL: u32 = 4;

/// The flag of a clamp that folds dispatches past the widest the card
/// runs, each record written with its word first.
const FOLD: u32 = 8;

/// The least scratch.
const LEAST_SCRATCH: u64 = 64 << 10;

/// The bytes of a budget buffer.
const BUDGET_BYTES: u64 = 256;

/// The budget's words: spent, the largest mesh groups asked, the mesh
/// groups asked, the records refused, the largest cost, and the records
/// passes of many wrote empty.
pub const BUDGET_LENGTH: usize = 6;

/// [`BUDGET_LENGTH`] as a count of the buffer's words.
const BUDGET_WORDS: u64 = BUDGET_LENGTH as u64;

/// Whether a clamp that could not be made was said.
static UNMADE_SAID: AtomicBool = AtomicBool::new(false);

/// The clamp's program for a card whose dispatches reach `widest` groups
/// along X.
pub(super) fn source(widest: u32) -> String {
    format!("#define WIDEST {widest}u\n{SOURCE}")
}

/// The clamp's pipeline and root signature.
#[derive(Debug)]
pub struct Clamp {
    /// The root signature the program declares.
    root: ID3D12RootSignature,
    /// The pipeline.
    pipeline: ID3D12PipelineState,
}

impl Clamp {
    /// The clamp made on `device` for a card whose dispatches reach
    /// `widest` groups along X.
    ///
    /// # Errors
    ///
    /// Returns the compiler's or the device's refusal.
    pub fn new(device: &ID3D12Device, widest: u32) -> Result<Self, String> {
        let code = crate::helpers::code(&source(widest), "main", "cs_5_1")
            .map_err(|error| error.to_string())?;
        let root: ID3D12RootSignature =
            unsafe { device.CreateRootSignature(0, &code) }.map_err(|error| error.message())?;
        let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let made = unsafe { device.CreateComputePipelineState(&raw const description) };
        drop(ManuallyDrop::into_inner(description.pRootSignature));
        let pipeline = made.map_err(|error| error.message())?;
        Ok(Self { root, pipeline })
    }
}

/// The widest dispatch along X the card behind `host` runs: 2^20 groups
/// on an AMD or NVIDIA card unless `RAVANA_INDIRECT_WIDE=0`, else 65,535.
/// The title's tile lists are dispatches of one group a tile along X, past
/// 65,535 for a class of the picture's 8x4 tiles; the console and both
/// cards run the count asked, as D3D12 does not look at indirect counts,
/// where a list cut to 65,535 leaves its last tiles undone.
pub fn widest(host: &Host) -> u32 {
    let vendor = host
        .adapter()
        .and_then(|adapter| unsafe { adapter.GetDesc1() }.ok())
        .map_or(0, |description| description.VendorId);
    if matches!(vendor, AMD | NVIDIA) && WIDE.get() != Some("0") {
        WIDEST_WIDE
    } else {
        WIDEST
    }
}

/// The widest dispatch along X the run's card runs, as [`widest`] says,
/// found once.
pub fn run_widest(host: &Host) -> u32 {
    static WIDEST_RUN: OnceLock<u32> = OnceLock::new();
    *WIDEST_RUN.get_or_init(|| widest(host))
}

/// The run's clamp, made the first time on `host`'s device; none, said
/// once, when it cannot be.
pub fn shared(host: &Host) -> Option<&'static Clamp> {
    static CLAMP: OnceLock<Option<Clamp>> = OnceLock::new();
    CLAMP
        .get_or_init(|| {
            Clamp::new(host.device(), widest(host))
                .inspect_err(|error| {
                    if !UNMADE_SAID.swap(true, Ordering::Relaxed) {
                        tracing::warn!(target: "d3d12", %error, "the indirect argument clamp cannot be made: indirect executions are dropped");
                    }
                })
                .ok()
        })
        .as_ref()
}

/// The records of one clamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Records {
    /// Their kind, as D3D12 numbers the argument.
    pub kind: u32,
    /// The bytes from one record to the next.
    pub stride: u32,
    /// The most records.
    pub most: u32,
    /// The card address of the buffer holding them.
    pub source: u64,
    /// Their byte offset in it.
    pub offset: u64,
    /// The card address of the buffer holding their count and its byte
    /// offset there, when a count bounds them.
    pub count: Option<(u64, u64)>,
    /// Whether they are clamped ahead of their use, for a window.
    pub ahead: bool,
    /// The card address of the trail the clamp writes what it let run in
    /// and the mark it writes it under, when it has one.
    pub trail: Option<(u64, u32)>,
    /// Whether its dispatches are folded past the widest the card runs,
    /// each record written as the word of the groups asked for along X,
    /// then the groups, for the command signature of folded dispatches.
    pub fold: bool,
}

impl Records {
    /// Whether the clamp folds them: dispatches asked to be.
    const fn folds(&self) -> bool {
        self.fold && self.kind == indirect::DISPATCH
    }

    /// The bytes from one record the clamp writes to the next: a folded
    /// dispatch's 16, else the records' own stride.
    pub const fn written_stride(&self) -> u32 {
        if self.folds() {
            fold::RECORD_BYTES
        } else {
            self.stride
        }
    }
}

/// A base address and an offset from it the clamp reads at: as given when
/// `offset + bytes` fits 32 bits, else the base moved to the offset.
fn based(base: u64, offset: u64, bytes: u64) -> (u64, u32) {
    match u32::try_from(offset.saturating_add(bytes)) {
        Ok(_) => (base, u32::try_from(offset).unwrap_or(0)),
        Err(_) => (base.saturating_add(offset), 0),
    }
}

/// The byte in the scratch where the clamp of `records` writes the count
/// the execution reads: after the last record there may be.
pub fn count_place(records: &Records) -> u64 {
    u64::from(records.written_stride()) * u64::from(records.most)
}

/// Records on `list` the clamp of `records` by `clamp` into the scratch at
/// card address `scratch`, which holds the records and their count after
/// them, charging the budget at card address `budget` and telling the
/// records' trail, when they have one, what it let run; false, recording
/// nothing, when an address is not on a whole dword or the records' layout
/// is refused.
pub fn record(
    list: &ID3D12GraphicsCommandList,
    clamp: &Clamp,
    records: &Records,
    scratch: u64,
    budget: u64,
) -> bool {
    let Some(bytes) = indirect::layout(
        records.kind,
        records.stride,
        records.most,
        records.offset,
        records.count.map(|(_, offset)| offset),
    ) else {
        return false;
    };
    let words = |address: u64| address.is_multiple_of(4);
    let counted = records.count.is_none_or(|(address, _)| words(address));
    if !(words(records.source) && words(scratch) && words(budget) && counted) {
        return false;
    }
    let (source, offset) = based(records.source, records.offset, u64::from(bytes));
    let (count, count_offset) = records
        .count
        .map_or((source, 0), |(address, offset)| based(address, offset, 4));
    let flags = (if records.count.is_some() { COUNTED } else { 0 })
        | (if records.ahead { AHEAD } else { 0 })
        | (if records.trail.is_some() { TRAIL } else { 0 })
        | (if records.folds() { FOLD } else { 0 });
    let (trail, mark) = records.trail.unwrap_or((scratch, 0));
    let constants = [
        records.kind,
        records.stride,
        records.most,
        offset,
        flags,
        count_offset,
        mark,
    ];
    unsafe {
        list.SetComputeRootSignature(&clamp.root);
    }
    unsafe { list.SetPipelineState(&clamp.pipeline) };
    unsafe { list.SetComputeRoot32BitConstants(0, 7, constants.as_ptr().cast(), 0) };
    unsafe { list.SetComputeRootShaderResourceView(1, source) };
    unsafe { list.SetComputeRootShaderResourceView(2, count) };
    unsafe { list.SetComputeRootUnorderedAccessView(3, scratch) };
    unsafe { list.SetComputeRootUnorderedAccessView(4, budget) };
    unsafe { list.SetComputeRootUnorderedAccessView(5, trail) };
    if records.most > 0 {
        unsafe { list.Dispatch(records.most.div_ceil(GROUP), 1, 1) };
    }
    true
}

/// A barrier moving `resource` from `before` to `after`.
pub fn moved(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// A barrier waiting for every unordered access before it.
pub fn all_written() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                pResource: ManuallyDrop::new(None),
            }),
        },
    }
}

/// Where a list's passes of clamps write their records.
#[derive(Debug)]
struct Places {
    /// The buffer.
    buffer: Buffer,
    /// Whether it is readable as arguments now; else common.
    readable: bool,
}

/// A PC list's indirect state, spec 06 2.6: the budget its clamps charge
/// on the card and where its words come back to the processor, the scratch
/// they write, kept across resets, and whether the scratch is readable as
/// arguments in this recording.
#[derive(Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent states of the list's recording, each one setting"
)]
pub struct ListIndirect {
    /// The budget on the card.
    card: Option<Buffer>,
    /// Where the budget's words come back.
    mapped: Option<Buffer>,
    /// Whether the budget on the card was zeroed in this recording.
    zeroed: bool,
    /// The scratch.
    scratch: Option<Buffer>,
    /// Scratches a larger one replaced, kept until the list has run.
    replaced: Vec<Buffer>,
    /// Whether the scratch is readable as arguments now; else common.
    readable: bool,
    /// The host pipelines the list's draws bound, kept until it has run.
    pipelines: Kept<HostPipeline>,
    /// The pass of clamps open in this recording, with the title's copies
    /// and clears the list had counted when it opened.
    batch: Option<(batch::JobList, u64)>,
    /// What closed the last pass of this recording.
    ended_by: Closed,
    /// Whether a dispatch was recorded since the open pass opened.
    dispatched: bool,
    /// Where passes write their clamped records, made at the first.
    places: Option<Places>,
    /// The card addresses of the argument copies executions read lately,
    /// newest first, which a new pass reads.
    recent: Vec<u64>,
    /// Whether the list closed since it last kept a pipeline.
    closed: bool,
    /// The title's copies and clears the list had counted when the
    /// records executed as made were last ordered after what may have
    /// written them, by one barrier; none since anything that may write
    /// records came after it.
    made: Option<u64>,
    /// Whether the barrier standing for records executed as made is the
    /// title's own, [`ListIndirect::title_ordered`], rather than Ravana's.
    made_by_title: bool,
    /// With `RAVANA_CLAMP_QUIET`, the buffers quiet passes write their
    /// places to, [`QUIET_PASSES`] passes' each, kept across recordings,
    /// and the pass of this recording the next one is.
    quiet: (Vec<Buffer>, u64),
    /// The buffer and byte the open quiet pass writes its places at.
    region: Option<(ID3D12Resource, u64)>,
    /// Whether the list waited for every unordered access since work that
    /// may write records through unordered views was last recorded in it:
    /// what such work wrote is there for a pass of clamps then.
    waited_all: bool,
    /// The run of executions open in this recording, `super::runs`.
    run: Option<OpenRun>,
    /// The passes of many opened so far, numbering them.
    passes: u64,
    /// Whether its buffers go back to those lists gave back once it has
    /// run (`spare`): made or taken for the run's host while lists give
    /// them back.
    shared: bool,
    /// The words its budget left in its last run, read as its buffers went
    /// back, for its next submission.
    left: [AtomicU32; BUDGET_LENGTH],
}

impl ListIndirect {
    /// Clamps `records` on `list`, of `host`'s device, into the list's
    /// scratch: the card address the execution reads them at; none,
    /// recording nothing more, when the clamp cannot be made, its memory is
    /// refused or the records are.
    pub fn clamp(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        records: &Records,
    ) -> Option<u64> {
        let clamp = shared(host)?;
        let place = self.clamp_with(host, list, clamp, records)?;
        clamped::count(How::Alone);
        Some(place)
    }

    /// As [`ListIndirect::clamp`], with `clamp`.
    pub(crate) fn clamp_with(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        clamp: &Clamp,
        records: &Records,
    ) -> Option<u64> {
        indirect::layout(
            records.kind,
            records.stride,
            records.most,
            records.offset,
            records.count.map(|(_, offset)| offset),
        )?;
        let budget = self.budget(host, list)?;
        let scratch = self.scratch_for(host, list, count_place(records) + 4)?;
        let recorded = record(list, clamp, records, scratch, budget);
        unsafe {
            list.ResourceBarrier(&[
                all_written(),
                moved(
                    &self.scratch.as_ref()?.resource,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
                ),
            ]);
        }
        self.readable = true;
        recorded.then_some(scratch)
    }

    /// The card address of the budget, made at first use, or taken with
    /// its read-back buffer from those lists gave back (`spare`), and
    /// zeroed in the list before this recording's first clamp; scratches
    /// replaced in a recording that has run are let go then.
    fn budget(&mut self, host: &Host, list: &ID3D12GraphicsCommandList) -> Option<u64> {
        if self.card.is_none() {
            self.shared = spare::takes(host);
            let (card, mapped) = match self.shared.then(spare::take_budget).flatten() {
                Some(kept) => kept,
                None => (
                    factory::make(host, Kind::Unordered, BUDGET_BYTES)?,
                    factory::make(host, Kind::ReadBack, BUDGET_BYTES)?,
                ),
            };
            self.card = Some(card);
            self.mapped = Some(mapped);
        }
        let card = self.card.as_ref()?;
        if !self.zeroed {
            self.replaced.clear();
            let writer: ID3D12GraphicsCommandList2 = list.cast().ok()?;
            let zeros: Vec<D3D12_WRITEBUFFERIMMEDIATE_PARAMETER> = (0..BUDGET_WORDS)
                .map(|word| D3D12_WRITEBUFFERIMMEDIATE_PARAMETER {
                    Dest: card.gpu + word * 4,
                    Value: 0,
                })
                .collect();
            unsafe {
                list.ResourceBarrier(&[moved(
                    &card.resource,
                    D3D12_RESOURCE_STATE_COMMON,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                )]);
            }
            let count = u32::try_from(zeros.len()).unwrap_or(0);
            unsafe { writer.WriteBufferImmediate(count, zeros.as_ptr(), None) };
            unsafe {
                list.ResourceBarrier(&[moved(
                    &card.resource,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                )]);
            }
            self.zeroed = true;
        }
        Some(card.gpu)
    }

    /// The card address of a scratch of at least `bytes`, moved to
    /// unordered access after every unordered access before it: the one
    /// kept when it is large enough, else a new one of twice its size or
    /// what is asked, in whole 64 KiB, taken from those lists gave back
    /// (`spare`) where one is that large, the old one back to common and
    /// kept until the list has run.
    fn scratch_for(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        bytes: u64,
    ) -> Option<u64> {
        let kept = self.scratch.as_ref().map_or(0, |scratch| scratch.size);
        if kept < bytes.max(1) {
            let size = (kept * 2)
                .max(bytes)
                .max(LEAST_SCRATCH)
                .next_multiple_of(LEAST_SCRATCH);
            let made = match self.shared.then(|| spare::take(size)).flatten() {
                Some(kept) => kept,
                None => factory::make(host, Kind::Unordered, size)?,
            };
            if let Some(old) = self.scratch.replace(made) {
                if self.readable {
                    unsafe {
                        list.ResourceBarrier(&[moved(
                            &old.resource,
                            D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
                            D3D12_RESOURCE_STATE_COMMON,
                        )]);
                    }
                }
                self.replaced.push(old);
            }
            self.readable = false;
        }
        let scratch = self.scratch.as_ref()?;
        let before = if self.readable {
            D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT
        } else {
            D3D12_RESOURCE_STATE_COMMON
        };
        unsafe {
            list.ResourceBarrier(&[
                all_written(),
                moved(
                    &scratch.resource,
                    before,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                ),
            ]);
        }
        Some(scratch.gpu)
    }

    /// The card resource and byte an execution of the record of `kind` at
    /// byte `offset` of the argument copy at card address `copy` reads:
    /// clamped by the open pass while the title's copies and clears the
    /// list counted are still `writes` and it takes the record, else by a
    /// pass recorded on `list` now, of `host`'s device, its table in
    /// `scratch`, `before` called right before it records anything. None,
    /// recording nothing, when no pass can be made or take the record.
    pub fn batched(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        scratch: &mut Scratch,
        asked: (u64, u64, u32, u64),
        before: &mut dyn FnMut(),
    ) -> Option<(ID3D12Resource, u64)> {
        self.run = None;
        self.take(host, list, scratch, asked, (Ask::Alone, before))
            .map(|(resource, place, _)| (resource, place))
    }

    /// Where the execution of the record of `kind` at byte `offset` of the
    /// argument copy at card address `copy` reads it as the first record of
    /// a run, written as `record` says, its count counting only up to the
    /// last record asking for any work when `trim`: the card resource and
    /// byte of the record, its run's count lying
    /// [`super::runs::RUN_HEADER_BYTES`] before it, and how many records of the
    /// run fit; clamped by the open pass while the title's copies and
    /// clears the list counted are still `writes` and it takes the record,
    /// else by a pass recorded on `list` now, of `host`'s device, its table
    /// in `scratch`, `before` called right before it records anything.
    /// None, recording nothing, when no pass can be made or take the
    /// record. The run joins no record until it is told open.
    pub fn run_head(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        scratch: &mut Scratch,
        asked: (u64, u64, u32, u64),
        (record, trim): (batch::RunRecord<'_>, bool),
        before: &mut dyn FnMut(),
    ) -> Option<(ID3D12Resource, u64, u32)> {
        self.run = None;
        self.take(
            host,
            list,
            scratch,
            asked,
            (Ask::Head(record, trim), before),
        )
    }

    /// As [`ListIndirect::batched`], the record taken as `ask` says, `before`
    /// called right before a pass is recorded, not for a record joining the
    /// open pass, which records nothing: the card resource, the byte of the
    /// record and how many records of its run fit, 1 for a record alone.
    fn take(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        scratch: &mut Scratch,
        (copy, offset, kind, writes): (u64, u64, u32, u64),
        (ask, before): (Ask<'_>, &mut dyn FnMut()),
    ) -> Option<(ID3D12Resource, u64, u32)> {
        if kind != indirect::DISPATCH && kind != fold::FOLDED {
            self.waited();
        }
        self.recent.retain(|&kept| kept != copy);
        self.recent.insert(0, copy);
        self.recent.truncate(batch::COPIES);
        if let Some((table, opened)) = self.batch.as_mut()
            && *opened == writes
            && let Some((place, fits)) = ask.place(table, (copy, offset, kind))
        {
            clamped::count(How::Joined);
            if let Some((resource, base)) = &self.region {
                return Some((resource.clone(), base + u64::from(place), fits));
            }
            let places = self.places.as_ref()?;
            return Some((places.buffer.resource.clone(), u64::from(place), fits));
        }
        let how = match &self.batch {
            None => How::Opened(self.ended_by),
            Some((_, opened)) if *opened != writes => How::Opened(Closed::Write),
            Some(_) => How::Untaken,
        };
        self.batch = None;
        self.region = None;
        let clamp = batch::shared(host)?;
        before();
        let budget = self.budget(host, list)?;
        let sizes = (batch::job_list_bytes(), batch::destination_bytes());
        let piece = scratch.take(host, sizes.0)?;
        let mut copies = [copy; batch::COPIES];
        for (kept, recent) in copies.iter_mut().zip(&self.recent) {
            *kept = *recent;
        }
        self.passes += 1;
        if quiet_on() && crate::list::barrier::enhanced(host.device()) {
            let (resource, base) = self.quiet_place(host)?;
            if !self.waited_all {
                crate::list::barrier::clamps_after_writes(host.device(), list);
                self.waited_all = true;
            }
            let place_gpu = unsafe { resource.GetGPUVirtualAddress() } + base;
            batch::record_quiet(host, list, clamp, place_gpu, (copies, piece.gpu, budget));
            let mut table = unsafe { batch::JobList::sized(piece.cpu, copies, sizes) };
            let (place, fits) = ask.place(&mut table, (copy, offset, kind))?;
            self.batch = Some((table, writes));
            self.region = Some((resource.clone(), base));
            self.dispatched = false;
            clamped::count(how);
            return Some((resource, base + u64::from(place), fits));
        }
        if self.places.is_none() {
            let buffer = match self.shared.then(|| spare::take(sizes.1)).flatten() {
                Some(kept) => kept,
                None => factory::make(host, Kind::Unordered, sizes.1)?,
            };
            self.places = Some(Places {
                buffer,
                readable: false,
            });
        }
        let places = self.places.as_mut()?;
        let before = if places.readable {
            D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT
        } else {
            D3D12_RESOURCE_STATE_COMMON
        };
        batch::record(
            list,
            clamp,
            (&places.buffer.resource, before),
            (copies, piece.gpu, budget),
        );
        places.readable = true;
        let resource = places.buffer.resource.clone();
        let mut table = unsafe { batch::JobList::sized(piece.cpu, copies, sizes) };
        let (place, fits) = ask.place(&mut table, (copy, offset, kind))?;
        self.batch = Some((table, writes));
        self.dispatched = false;
        clamped::count(how);
        Some((resource, u64::from(place), fits))
    }

    /// Tells the list that a run began with the execution just recorded,
    /// as `run` says: later executions may join it.
    pub fn run_opened(&mut self, run: OpenRun) {
        self.run = Some(OpenRun {
            pass: self.passes,
            ..run
        });
    }

    /// Joins the execution of the record of `kind` at byte `offset` of the
    /// argument copy at card address `copy`, the title's copies and clears
    /// counted being `writes`, to the list's open run, written as `record`
    /// says, by the pipeline at `pipeline` with what it bound as `bound`,
    /// the list's title calls being `calls` and its recordings `recorded`,
    /// as the runs' rules let it (`super::runs`): nothing is recorded, its
    /// record joins the pass holding the run.
    ///
    /// # Errors
    ///
    /// Why it did not join, the run then closed: no run open, a title call
    /// or a recording since the run's last execution, another pipeline or
    /// kind, other bindings, or a pass that closed or cannot take it.
    pub fn join_run(
        &mut self,
        (copy, offset, kind, writes): (u64, u64, u32, u64),
        record: batch::RunRecord<'_>,
        (pipeline, bound): (usize, &super::runs::Captured),
        (calls, recorded): (u64, u64),
    ) -> Result<(), Apart> {
        let verdict = self.run_verdict((pipeline, kind, bound), (calls, recorded));
        let joined = verdict.and_then(|()| {
            if kind != indirect::DISPATCH {
                self.waited();
            }
            let passes = self.passes;
            let held = self.run.as_ref().map(|run| run.pass) == Some(passes);
            let (table, opened) = self.batch.as_mut().ok_or(Apart::Pass)?;
            if !held || *opened != writes {
                return Err(Apart::Pass);
            }
            table
                .run_member((copy, offset, kind), record)
                .map(|_| ())
                .ok_or(Apart::Pass)
        });
        match joined {
            Ok(()) => {
                if let Some(run) = self.run.as_mut() {
                    run.calls = calls;
                    run.recorded = recorded;
                }
                self.recent.retain(|&kept| kept != copy);
                self.recent.insert(0, copy);
                self.recent.truncate(batch::COPIES);
                clamped::count(How::Joined);
                Ok(())
            }
            Err(apart) => {
                self.end_run();
                Err(apart)
            }
        }
    }

    /// Whether an execution by the pipeline at `pipeline` of `kind`, having
    /// bound `bound`, may join the open run as far as the list's counts
    /// say, the list's title calls being `calls` and its recordings
    /// `recorded`; why not otherwise.
    fn run_verdict(
        &self,
        (pipeline, kind, bound): (usize, u32, &super::runs::Captured),
        (calls, recorded): (u64, u64),
    ) -> Result<(), Apart> {
        let run = self.run.as_ref().ok_or(Apart::Unopened)?;
        if calls != run.calls + 1 {
            return Err(Apart::Called);
        }
        if recorded != run.recorded {
            return Err(Apart::Recorded);
        }
        if pipeline != run.pipeline || kind != run.kind {
            return Err(Apart::Other);
        }
        if !bound.alike(&run.bound) {
            return Err(Apart::Bound);
        }
        Ok(())
    }

    /// Closes the open run: no execution joins it from now on.
    pub fn end_run(&mut self) {
        self.run = None;
        if let Some((table, _)) = self.batch.as_mut() {
            table.end_run();
        }
    }

    /// The buffer and byte of the places of a new quiet pass on `host`: the
    /// next pass's region of the buffers kept, a new buffer of
    /// [`quiet_passes`] regions made when they are all taken, or taken from
    /// those lists gave back (`spare`); none when no buffer can be made.
    fn quiet_place(&mut self, host: &Host) -> Option<(ID3D12Resource, u64)> {
        let (regions, region) = (quiet_passes(), batch::destination_bytes());
        let shared = self.shared;
        let (buffers, next) = &mut self.quiet;
        let index = usize::try_from(*next / regions).ok()?;
        if index == buffers.len() {
            let made = match shared.then(|| spare::take(region * regions)).flatten() {
                Some(kept) => kept,
                None => factory::make(host, Kind::Unordered, region * regions)?,
            };
            buffers.push(made);
        }
        let base = (*next % regions) * region;
        *next += 1;
        Some((buffers.get(index)?.resource.clone(), base))
    }

    /// The list waited for every unordered access, as the title's barriers
    /// on buffers and its waits make it: what wrote records before is there
    /// for the passes of clamps after it.
    pub fn all_waited(&mut self) {
        self.waited_all = true;
    }

    /// Closes the open pass, as what follows, which `why` names, may write
    /// what it read; a draw that may store may have written records through
    /// unordered views.
    pub fn close_batch(&mut self, why: Closed) {
        self.run = None;
        self.dispatched = false;
        self.made = None;
        self.made_by_title = false;
        if why == Closed::Store {
            self.waited_all = false;
        }
        if self.batch.take().is_some() {
            self.ended_by = why;
        }
        self.region = None;
    }

    /// A dispatch was recorded: the open pass stays open until the title
    /// waits, as what the dispatch writes is not there for later commands
    /// before then, or closes now with `RAVANA_CLAMP_PAST_DISPATCHES=0`.
    pub fn dispatched(&mut self) {
        self.waited_all = false;
        if batch::PAST_DISPATCHES.on() {
            self.dispatched = self.batch.is_some() || self.made.is_some();
        } else {
            self.close_batch(Closed::Dispatch);
        }
    }

    /// The title waited, by a barrier, a pipeline sync or an indirect draw:
    /// the open pass closes when a dispatch was recorded since it opened.
    pub fn waited(&mut self) {
        if self.dispatched {
            self.close_batch(Closed::Wait);
        }
    }

    /// The title's own barrier, just recorded on the list, orders what
    /// shaders wrote before the argument fetches after it: it stands for
    /// the barrier records executed as made would take, as one of Ravana's
    /// does, until what may write records comes, the list's count of the
    /// title's copies and clears being `epoch`, [`epoch`].
    pub fn title_ordered(&mut self, epoch: u64) {
        self.made = Some(epoch);
        self.made_by_title = true;
    }

    /// Orders on `list`, of `host`'s device, the execution of a record of
    /// `kind` read as made after what may have written it, the title's
    /// copies and clears counted being `writes`: an indirect draw counts as
    /// a wait of the title's, and one global barrier then stands for every
    /// such execution until what may write records comes, as a pass of
    /// clamps stays open; a barrier of the title's that orders the argument
    /// fetch stands so too. A barrier recorded is counted as right behind
    /// one of the title's where `behind` says no work of the title's was
    /// recorded since its last. Whether a barrier was recorded for it; none
    /// where the host takes no enhanced barriers, the record then clamped.
    pub fn made(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        (kind, writes, behind): (u32, u64, bool),
    ) -> Option<bool> {
        if kind != indirect::DISPATCH && kind != fold::FOLDED {
            self.waited();
        }
        if self.made == Some(writes) {
            clamped::count(if self.made_by_title {
                How::TitleOrdered
            } else {
                How::Made
            });
            return Some(false);
        }
        if !crate::list::barrier::arguments_after_writes(host.device(), list) {
            return None;
        }
        self.made = Some(writes);
        self.made_by_title = false;
        clamped::count(How::Ordered { behind });
        Some(true)
    }

    /// The scratch the last clamp wrote, readable as arguments.
    pub fn scratch(&self) -> Option<&ID3D12Resource> {
        self.scratch.as_ref().map(|scratch| &scratch.resource)
    }

    /// Keeps `pipeline`, which a draw recorded on the list binds, until
    /// the list has run: those of a recording go when the list records
    /// again, as it does only once reset after its run. With
    /// `RAVANA_KEEP_ONCE=1`, a pipeline the list already holds costs no
    /// reference count change.
    pub fn keep(&mut self, pipeline: &Arc<HostPipeline>) {
        if self.closed {
            self.pipelines.clear();
            self.closed = false;
        }
        self.pipelines.keep(pipeline, KEEP_ONCE.on());
    }

    /// At the list's close: the scratch back to common, and the budget's
    /// words copied to where the processor reads them, the budget back to
    /// common; nothing when this recording clamped nothing.
    pub fn close(&mut self, list: &ID3D12GraphicsCommandList) {
        if let (true, Some(scratch)) = (self.readable, &self.scratch) {
            unsafe {
                list.ResourceBarrier(&[moved(
                    &scratch.resource,
                    D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
                    D3D12_RESOURCE_STATE_COMMON,
                )]);
            }
        }
        self.readable = false;
        if let Some(places) = self.places.as_mut().filter(|places| places.readable) {
            unsafe {
                list.ResourceBarrier(&[moved(
                    &places.buffer.resource,
                    D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
                    D3D12_RESOURCE_STATE_COMMON,
                )]);
            }
            places.readable = false;
        }
        self.batch = None;
        self.run = None;
        self.made = None;
        self.made_by_title = false;
        self.dispatched = false;
        self.ended_by = Closed::Nothing;
        self.quiet.1 = 0;
        self.region = None;
        self.waited_all = false;
        if let (true, Some(card), Some(mapped)) = (self.zeroed, &self.card, &self.mapped) {
            unsafe {
                list.ResourceBarrier(&[moved(
                    &card.resource,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
            }
            unsafe {
                list.CopyBufferRegion(&mapped.resource, 0, &card.resource, 0, BUDGET_WORDS * 4);
            }
            unsafe {
                list.ResourceBarrier(&[moved(
                    &card.resource,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                    D3D12_RESOURCE_STATE_COMMON,
                )]);
            }
        }
        self.zeroed = false;
        self.closed = true;
    }

    /// At the list's submission: the budget's words its last run left,
    /// read and zeroed, for the frame line a run late, those read as its
    /// buffers went back among them; zeros when it never clamped.
    pub fn submitting(&self) -> [u32; BUDGET_LENGTH] {
        let mut words: [u32; BUDGET_LENGTH] =
            std::array::from_fn(|index| self.left[index].swap(0, Ordering::Relaxed));
        let Some(mapped) = self.mapped.as_ref().filter(|mapped| mapped.cpu != 0) else {
            return words;
        };
        for (word, read) in words.iter_mut().zip(take_words(mapped)) {
            *word = word.wrapping_add(read);
        }
        words
    }

    /// Once the card has run the list, or it never went to the card: the
    /// words its budget left read for its next submission, and every
    /// buffer its clamps keep, its budget with the read-back buffer, its
    /// scratch and the scratches it replaced, its places and its quiet
    /// passes' buffers, given back to those the next list that clamps takes
    /// from (`spare`), each in the common state as the card left it;
    /// nothing where they are not the run's host's or lists do not give
    /// them back, as before.
    pub fn give_back(&mut self) {
        if !self.shared || !spare::on() {
            return;
        }
        if let Some(mapped) = self.mapped.as_ref().filter(|mapped| mapped.cpu != 0) {
            for (left, read) in self.left.iter().zip(take_words(mapped)) {
                left.fetch_add(read, Ordering::Relaxed);
            }
        }
        let budget = self.card.take().zip(self.mapped.take());
        let mut buffers: Vec<Buffer> = std::mem::take(&mut self.replaced);
        buffers.extend(self.scratch.take());
        buffers.extend(self.places.take().map(|places| places.buffer));
        buffers.append(&mut self.quiet.0);
        self.quiet.1 = 0;
        self.readable = false;
        self.zeroed = false;
        self.shared = false;
        spare::give(budget, buffers);
    }
}

/// The budget's words in `mapped`, read and zeroed where the processor
/// reaches them.
fn take_words(mapped: &Buffer) -> [u32; BUDGET_LENGTH] {
    let at = std::ptr::with_exposed_provenance_mut::<u32>(mapped.cpu);
    std::array::from_fn(|index| {
        let place = at.wrapping_add(index);
        let word = unsafe { place.read_volatile() };
        unsafe { place.write_volatile(0) };
        word
    })
}

pub mod spare;

#[cfg(test)]
mod tests;
