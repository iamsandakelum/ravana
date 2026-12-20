//! The PC's lists the title's lists record into: a direct allocator with
//! a graphics list on it, made open, what it asks of title memory at
//! submission before it runs (refreshes of the copies of title memory its
//! commands read, title copies done by the processor and the processor's
//! part of those the card does at their place, fills of its scratch and
//! rectangles expanded into it, and uploads of the title textures it
//! reads), and what the list must do once it has run,
//! its bottom-of-pipe writes. A title list takes a fresh one at every
//! submission, left open and empty for the title's next reset, which then
//! has nothing to undo; lists that have run are reset and kept for the
//! next, at most 512, as making them cost tens of milliseconds a frame;
//! while the PC is short of memory, those no submission took in ten
//! seconds go, the least recently used, 32 kept, as each one's allocator
//! keeps the memory of the largest list it ever recorded, and all past
//! those 32 at once when Windows refuses the game a commit.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, ID3D12CommandAllocator, ID3D12CommandList,
    ID3D12GraphicsCommandList, ID3D12GraphicsCommandList6, ID3D12GraphicsCommandList7,
    ID3D12Resource,
};
use windows::core::Interface;

use super::barrier::counts::{self, Counted};
use super::barrier::laid;
use super::barrier::laid::here::{Here, How, Spot};
use super::barrier::laid::own::Own;
use super::barrier::layouts::{UNDEFINED, WHOLE};
use super::barrier::scopes::{Scope, TitleTexture};

use crate::descriptor::pc::{Held, PcHeap, Rests};
use crate::error::{GraphicsError, check};
use crate::host::Host;
use crate::memory;
use crate::queue::values::{self, Written};
use crate::resource::copies::{
    DEPTH_BEHIND, PcTexture, TWIN_BEHIND, Upload, plane_copies, transition,
};

/// The most lists the pool keeps.
const MOST_KEPT: usize = 512;

/// The depth-write state.
const DEPTH_WRITE: u32 = 0x10;

/// The depth-read state.
const DEPTH_READ: u32 = 0x20;

/// The unordered-access state.
const UNORDERED_ACCESS: u32 = 0x8;

/// The state of a copy pixel programs read.
const PIXEL_SHADER_RESOURCE: u32 = 0x80;

/// The copy-dest state.
const COPY_DEST: u32 = 0x400;

/// The copy-source state.
const COPY_SOURCE: u32 = 0x800;

/// The resolve-dest state.
const RESOLVE_DEST: u32 = 0x1000;

/// The states that write a depth copy's depth side, spec 03 3.6: a depth
/// target, written or only tested, as every one bound counts as written,
/// and a copy's or a resolve's destination.
const DEPTH_WRITES: u32 = DEPTH_WRITE | DEPTH_READ | COPY_DEST | RESOLVE_DEST;

/// The states that write a twin: unordered access and a copy's
/// destination.
const TWIN_WRITES: u32 = UNORDERED_ACCESS | COPY_DEST;

/// The barrier accesses that write a laid copy: render target, unordered
/// access, depth write, and a copy's or a resolve's destination; any
/// access, 0, writes too.
const LAID_WRITES: u32 = 0x8 | 0x10 | 0x20 | 0x400 | 0x1000;

/// The epochs given out: renewed whenever something a draw's bring-up
/// depends on changes.
static EPOCHS: AtomicU64 = AtomicU64::new(1);

/// A hasher for small keys looked up at every call: the addresses and
/// serials a list looks its copies up by, asked for each texture of each
/// call, and the slots of a view heap's pick backlog. One multiplication
/// and a shift spread them, where the standard hasher's rounds would cost
/// more than the look they serve.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Spread(u64);

impl std::hash::Hasher for Spread {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 29)
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(u64::from(byte));
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0 ^ value).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }

    fn write_usize(&mut self, value: usize) {
        self.write_u64(u64::try_from(value).unwrap_or(u64::MAX));
    }
}

/// Places in a list's own records by key, through [`Spread`].
type Places<K> = HashMap<K, usize, std::hash::BuildHasherDefault<Spread>>;

/// Lists made so far, which number them in the device's removal records.
static LISTS_MADE: AtomicU64 = AtomicU64::new(0);

/// Lists that have run and were reset, for the next title list, the most
/// recently used last.
static IDLE: Mutex<Vec<HostList>> = Mutex::new(Vec::new());

/// Lists reset while their submission waited to be sent, each set aside
/// whole with the value of the submit fence it was sent under: its
/// recording, its allocator and everything it holds for the card kept
/// untouched until the card has run that value, then recycled.
static ASIDE: Mutex<Vec<(u64, HostList)>> = Mutex::new(Vec::new());

/// The fewest lists the pool held since the window of its trim began: as
/// many as no list was taken from the whole window.
static IDLE_LOW: AtomicU64 = AtomicU64::new(u64::MAX);

/// When the window of the pool's trim began, in the room's milliseconds; 0
/// before the first.
static TRIM_BEGAN: AtomicU64 = AtomicU64::new(0);

/// The lists the pool keeps whatever its trim finds, and the window over
/// which lists no submission took are found, in milliseconds: 32 and ten
/// seconds, or 16 and five with 16 GiB of memory or less.
fn trim_rule() -> (usize, u64) {
    ravana_sys::memory::tiered().list_trim
}

/// Lists let go by the pool's trim since the start.
static TRIMMED: AtomicU64 = AtomicU64::new(0);

/// Whether the pool's trim lets go of the lists no submission took in its
/// window whether or not the PC is short of memory: `RAVANA_LIST_TRIM`, on
/// unless 0.
static LIST_TRIM: Flag = Flag::new("RAVANA_LIST_TRIM", Rule::OnUnlessZero);

/// The lists the pool holds now, and those its trim let go since the
/// start.
pub fn pooled() -> (usize, u64) {
    (
        IDLE.lock().unwrap_or_else(PoisonError::into_inner).len(),
        TRIMMED.load(Ordering::Relaxed),
    )
}

/// The lists made since the start, those the pool kept among them.
pub fn lists_made() -> u64 {
    LISTS_MADE.load(Ordering::Relaxed)
}

/// The lists of the pool to let go at the end of a window in which it held
/// `low` lists at its fewest and holds `now`: those no submission took the
/// whole window, the oldest, as many as it never went below, keeping
/// `floor`.
pub const fn surplus(low: usize, now: usize, floor: usize) -> usize {
    let spare = if low < now { low } else { now };
    spare.saturating_sub(floor)
}

/// Whether the pool's trim lets lists go: while the PC is `short` of
/// memory, or `always`, as `RAVANA_LIST_TRIM` says.
pub const fn trims(short: bool, always: bool) -> bool {
    short || always
}

/// Once every ten seconds at `now`, five with 16 GiB of memory or less,
/// whether or not the PC is `short` of memory, or with
/// `RAVANA_LIST_TRIM=0` only while it is: lets go of the pool's lists no
/// submission took in that time, the least recently used, keeping 32, or
/// 16 with 16 GiB of memory or less, as each list's allocator keeps the
/// memory of the largest list it ever recorded until it goes, and the pool
/// held 176 to 333 lists through a city drive with none let go; dropped on
/// the releasing thread. The lists in the pool have run and were reset, so
/// nothing the card runs names them. The lists let go.
pub fn trim_pool(short: bool, now: u64) -> usize {
    let (floor, window) = trim_rule();
    let began = TRIM_BEGAN.load(Ordering::Relaxed);
    if began == 0 {
        TRIM_BEGAN.store(now.max(1), Ordering::Relaxed);
        return 0;
    }
    if now < began.saturating_add(window) {
        return 0;
    }
    TRIM_BEGAN.store(now.max(1), Ordering::Relaxed);
    let low = IDLE_LOW.swap(u64::MAX, Ordering::Relaxed);
    let mut idle = IDLE.lock().unwrap_or_else(PoisonError::into_inner);
    let held = idle.len();
    let low = usize::try_from(low).unwrap_or(usize::MAX).min(held);
    IDLE_LOW.store(u64::try_from(held).unwrap_or(u64::MAX), Ordering::Relaxed);
    if !trims(short, LIST_TRIM.on()) {
        return 0;
    }
    let gone: Vec<HostList> = idle.drain(..surplus(low, held, floor)).collect();
    drop(idle);
    let count = gone.len();
    if count > 0 {
        TRIMMED.fetch_add(u64::try_from(count).unwrap_or(u64::MAX), Ordering::Relaxed);
        crate::resource::release::elsewhere(gone);
    }
    count
}

/// Lets go of the pool's lists past the trim's floor, the least recently
/// used first, dropped on the releasing thread, as Windows refused the game
/// a commit: they have run and were reset, so nothing the card runs names
/// them. The lists let go.
pub(crate) fn give_pool() -> usize {
    let (floor, _) = trim_rule();
    let gone: Vec<HostList> = {
        let mut idle = IDLE.lock().unwrap_or_else(PoisonError::into_inner);
        let past = idle.len().saturating_sub(floor);
        idle.drain(..past).collect()
    };
    let count = gone.len();
    if count > 0 {
        crate::resource::release::elsewhere(gone);
    }
    count
}

/// Whether lists that have run are kept for the next: `RAVANA_LIST_POOL`,
/// on unless 0.
static LIST_POOL: Flag = Flag::new("RAVANA_LIST_POOL", Rule::OnUnlessZero);

/// Whether a submission leaves a title list's fresh PC list open for its
/// next reset: `RAVANA_FRESH_OPEN`, on unless 0.
static FRESH_OPEN: Flag = Flag::new("RAVANA_FRESH_OPEN", Rule::OnUnlessZero);

/// A write done once the list has run: its address, bytes and value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deferred {
    /// Where it writes.
    pub address: usize,
    /// How many bytes: 4 or 8.
    pub bytes: usize,
    /// What it writes.
    pub written: Written,
}

/// What a PC list asks of title memory at submission, before it runs, in
/// the order its commands asked, spec 03 3.6 and 3.13.
#[derive(Debug, Clone)]
pub enum Step {
    /// A copy of title memory brought up to date over `[from, to)`.
    Refresh {
        /// The copy.
        copy: Arc<memory::copy::Copy>,
        /// The first title address.
        from: u64,
        /// The title address past the last.
        to: u64,
    },
    /// `length` bytes of title memory copied from `from` to `to` by the
    /// processor, where the console's card would copy them.
    Copy {
        /// Where to.
        to: u64,
        /// Where from.
        from: u64,
        /// How many bytes.
        length: u64,
    },
    /// Rectangles of title vertices expanded by the processor into the
    /// list's scratch, spec 06 3.7.1.
    Expand(crate::draw::primitive::Expansion),
    /// `length` bytes of title memory at `from` filled by the processor
    /// into the list's scratch at processor address `into`, spec 03's
    /// scratch fills.
    Fill {
        /// The title address.
        from: u64,
        /// Where in the scratch.
        into: usize,
        /// How many bytes.
        length: u64,
    },
    /// A title copy the card does at its place in the list, and the
    /// processor's part of it, spec 04 3.4.
    Placed(super::placed::Placed),
}

/// What reads each of a list's fills' pieces, spec 03's steps on the
/// card: a fill read only through table slots may be done on the card and
/// its slots pointed at what the card made, anything else reading it
/// keeps it with the processor.
#[derive(Debug, Default)]
struct FillUses {
    /// Each piece's processor address by its card address.
    into: HashMap<u64, usize>,
    /// The table slots that read each piece, by its processor address:
    /// each slot's processor handle and its constant view's bytes.
    slots: HashMap<usize, Vec<(usize, u32)>>,
    /// The bytes of each piece the title's views of its table slots read,
    /// the most of any, by processor address: the piece is longer, as the
    /// PC's views are made on 256 bytes.
    read: HashMap<usize, u64>,
    /// The pieces something else reads, root views among them, by
    /// processor address.
    plain: HashSet<usize>,
    /// The pieces filled on the card at this submission, by processor
    /// address, which the processor leaves.
    card: HashSet<usize>,
    /// The title copies done on the card at this submission, by their
    /// place among the steps, which the processor leaves.
    copies: HashSet<usize>,
    /// What it knows of its fills against its own writes.
    own: super::fills_after::Own,
}

/// The scratch slots a list takes of a heap at a time, which its tables
/// are carved from.
pub const SLOT_BLOCK: u32 = 64;

/// Scratch slots a list took of a PC heap in a row: the heap, the first
/// slot, how many it took, how many of them its commands read so far, and
/// whether they went to the card with its submission.
#[derive(Debug)]
struct Taken {
    /// The heap.
    heap: Arc<PcHeap>,
    /// The first slot.
    first: u32,
    /// How many it took.
    count: u32,
    /// How many of them its commands read so far, from the first.
    used: u32,
    /// Whether its list's submission was sent with them.
    sent: bool,
}

impl Taken {
    /// Gives back the slots past those its commands read, which nothing
    /// will read now, keeping the rest.
    fn trim(&mut self) {
        if self.used < self.count {
            let rest = self.count - self.used;
            self.heap.give_back_runs(
                &[(self.first + self.used, rest)],
                if self.sent { rest } else { 0 },
            );
            self.count = self.used;
        }
    }
}

/// One heap's part of [`SlotReturns`]: the heap, its runs, each its first
/// slot and count, and how many of their slots went to the card.
#[derive(Debug)]
struct HeapReturns {
    /// The heap.
    heap: Arc<PcHeap>,
    /// The runs.
    runs: Vec<(u32, u32)>,
    /// The slots of them sent to the card.
    flew: u32,
}

/// Scratch slots lists hand back together once the card has run them, by
/// heap, given back in one step under one lock of each heap's ring rather
/// than run by run.
#[derive(Debug, Default)]
pub struct SlotReturns {
    /// Each heap's runs.
    heaps: Vec<HeapReturns>,
}

impl SlotReturns {
    /// Adds the slots of `taken`.
    fn add(&mut self, taken: Taken) {
        let flew = if taken.sent { taken.count } else { 0 };
        let run = (taken.first, taken.count);
        match self
            .heaps
            .iter_mut()
            .find(|returns| Arc::ptr_eq(&returns.heap, &taken.heap))
        {
            Some(returns) => {
                returns.runs.push(run);
                returns.flew += flew;
            }
            None => self.heaps.push(HeapReturns {
                heap: taken.heap,
                runs: vec![run],
                flew,
            }),
        }
    }

    /// The runs held, of every heap.
    pub fn runs(&self) -> usize {
        self.heaps.iter().map(|returns| returns.runs.len()).sum()
    }

    /// Gives every run back to its heap, one step a heap.
    pub fn give_back(self) {
        for returns in self.heaps {
            returns.heap.give_back_runs(&returns.runs, returns.flew);
        }
    }
}

/// A PC list.
#[derive(Debug)]
pub struct HostList {
    /// Its number, which its name for the removal records holds.
    number: u64,
    /// Its allocator.
    allocator: ID3D12CommandAllocator,
    /// The list.
    list: ID3D12GraphicsCommandList,
    /// What its recording is counted by, and the title's barriers held
    /// back to be merged.
    uses: Uses,
    /// The list's newest interface, when the driver has it.
    newest: Option<ID3D12GraphicsCommandList6>,
    /// The writes done once it has run, in order.
    deferred: Vec<Deferred>,
    /// Whether anything that does work was recorded since it was opened.
    worked: bool,
    /// The upscaling whose inputs frame generation noted from this list
    /// since it was opened, by its number.
    upscale: Option<u64>,
    /// The copy of the frame without the game's interface frame generation
    /// took in this list since it was opened, by its number.
    hudless: Option<u64>,
    /// The epoch: renewed when something a draw's bring-up depends on
    /// changes.
    epoch: u64,
    /// Calls of the title that may record into it.
    title_calls: u64,
    /// Calls of the title that may write buffer memory as it runs, which
    /// what its indirect executions read their records from may lie in:
    /// copies and clears.
    title_writes: u64,
    /// When left open for the title's next reset: (title calls + 1, epoch
    /// + 1); zeros when not.
    left_open: (u64, u64),
    /// Its stamps of the card's clock by program, `RAVANA_CARD_TIMES`.
    card_times: Option<crate::output::card_times::Stamps>,
    /// Whether it is open, recording.
    open: bool,
    /// Buffers its commands read, kept until its next reset.
    held: Vec<memory::factory::Buffer>,
    /// The title textures' copies its own commands fill on the card, noted
    /// on the card once it has run.
    filled: Vec<Arc<PcTexture>>,
    /// The placed copies it filled from their writers by alias copies
    /// (`crate::resource::alias`).
    alias_fills: Vec<AliasFill>,
    /// The title textures' copies it moves, each with the state it takes
    /// the copy in and the one it leaves it in.
    states: Vec<Noted>,
    /// The place of each copy among `states`, by the copy's address.
    state_places: Places<usize>,
    /// Scratch descriptor slots its commands read, taken in blocks it
    /// carves its tables from, given back once it has run.
    slots: Vec<Taken>,
    /// What the views made in its scratch slots keep alive, kept until it
    /// is reset, after its slots have gone back.
    shown: Vec<Held>,
    /// What its indirect executions' clamps keep: budget and scratch
    /// (spec 06 2.6).
    pub indirect: crate::draw::clamp::ListIndirect,
    /// The upload memory its commands read and the processor fills, held
    /// until it is reset (spec 03's scratch memory).
    pub scratch: crate::draw::scratch::Scratch,
    /// The tables its draws made afresh in scratch slots, until it is
    /// reset (spec 06 3.6.2).
    pub tables: crate::draw::tables::FreshTables,
    /// Its place in the order of lists of the staged regions it asked for
    /// views, ended once the card has run it or it is reset.
    pub live: crate::descriptor::staged::Live,
    /// Its place in the order of lists that read the address map, from its
    /// first bind of the map, ended once the card has run it or it is
    /// reset.
    pub address: memory::address::Live,
    /// Its place in the order of lists that read image handles, from its
    /// first bind of a program reading textures through their records,
    /// ended once the card has run it or it is reset.
    pub handles: crate::descriptor::handles::Reading,
    /// The tables it read through lists and the words of its calls' lists,
    /// until it is reset.
    pub listed: crate::draw::lists::Listed,
    /// The staged slots it readied, until it is reset,
    /// `RAVANA_STAGED_SEEN`.
    pub seen: crate::draw::seen::Seen,
    /// The copies of title memory its binds found by address, kept until
    /// it is reset or the table's answers move, `RAVANA_FIND_MEMO`.
    found: crate::list::found::Found,
    /// The changes its binds' table reads make to the pick backlog of the
    /// view heap they read, applied together when many are held and when
    /// it closes.
    backlog: Option<crate::draw::heap_pass::HeldBatch>,
    /// The records whose views its binds made readable, while nothing
    /// they rest on moved, `RAVANA_READY_ONCE`.
    readied: crate::draw::tables::Readied,
    /// Moved whenever it moves a copy to another state or wants one
    /// written, as a view made readable before may need its copy wanted
    /// again.
    moves: u64,
    /// What its asks for title memory read since the readying under way
    /// began, for the view readied to stand on, `RAVANA_READY_STANDS`.
    asked: Asked,
    /// The texture's copy the readying under way read, for the view readied
    /// to stand on while it is still the texture's, `RAVANA_READY_STANDS`.
    copy_read: Option<Arc<PcTexture>>,
    /// What it asks of title memory at submission, in order.
    steps: Vec<Step>,
    /// Where the refresh of each copy asked since the last title copy lies
    /// among the steps, by the copy's serial.
    refreshing: HashMap<u64, usize>,
    /// The ranges of copies its commands' shaders write, each declared
    /// once since the last title copy, for its own submission alone.
    declared: Vec<memory::back::Declared>,
    /// The ranges declared since the last title copy, by copy serial and
    /// offsets.
    declaring: HashSet<(u64, u64, u64)>,
    /// The short hash, as a number, of the program whose call is being
    /// bound, which the fills taken for it are counted under.
    reading: u64,
    /// The spans of read-back objects its commands' shaders write, copied
    /// behind its submission, `memory::readbacks`.
    read_back: Vec<memory::readbacks::Span>,
    /// The buffer objects it read while a write lock on them was open, once
    /// each, whose bytes go up ahead of its submission.
    open_uses: Vec<Arc<memory::uploaded::Object>>,
    /// The write locks opened on buffer objects as it last looked for the
    /// open ones its heaps show.
    opened_seen: u64,
    /// The heap buffer passes begun at its binds that run as jobs, each
    /// with the place among its steps where the ranges it finds are asked.
    coming: Vec<(usize, crate::draw::heap_pass::Coming)>,
    /// The write log's stamp of the game's submit of the submission it goes
    /// in; 0 for none since its last reset.
    put: u64,
    /// The write log's stamp an answer asked ahead must have begun after to
    /// stand for it: its submit, or a later wait of its queue's that went
    /// before its submission left the line.
    after: u64,
    /// The value of the submit fence its last submission was given; 0 when
    /// it has gone in none since its last reset.
    sent_under: u64,
    /// The title textures it reads whose uploads are decided at
    /// submission, one for each copy.
    uploads: Vec<Upload>,
    /// The place of each upload among `uploads`, by its copy's serial.
    upload_places: Places<u64>,
    /// The PC descriptor heaps its commands bind, kept while it may run.
    kept: Vec<Arc<PcHeap>>,
    /// What else its commands read or write, kept while it may run: the
    /// ranges of ray-tracing structures it builds, copies or reads.
    alive: Vec<Arc<dyn std::any::Any + Send + Sync>>,
    /// Pooled buffers its commands read, each with the call that takes it
    /// back at the list's next reset.
    pooled: Vec<(memory::factory::Buffer, fn(memory::factory::Buffer))>,
    /// What reads each of its fills' pieces, for fills done on the card.
    fills: FillUses,
    /// What it does with each depth copy with twins it uses.
    twins: Vec<TwinUse>,
    /// The scratch slots of one-view tables its root views were bound
    /// through, by the view each shows, with the resource the view names,
    /// kept while the list may run.
    one_views: HashMap<OneView, (u32, Option<ID3D12Resource>)>,
    /// The targets it bound last, which its draws take back to the states
    /// they render in.
    pub targets: crate::draw::targets::TargetStates,
    /// The layouts the title's barriers leave laid copies in, in the order
    /// they were recorded, for its submission, `RAVANA_TITLE_BARRIERS=2`.
    laid: Vec<Lay>,
    /// A pass drew a depth plane from its twin at a barrier of the title's:
    /// the list holds the pass's state until a draw or dispatch sets the
    /// title's again.
    pass_left: bool,
    /// What it was given last of the title's fixed-function state.
    pub fixed: crate::list::record::Fixed,
    /// What it was given last of the bind state.
    pub binds: crate::draw::sent::Sent,
    /// The textures it moved by legacy barriers since it was opened, handed
    /// to the title barriers' line as it closes.
    moved: Moved,
    /// The laid copies Ravana's own work in the list took to layouts of its
    /// own, each with the barrier taking it back and the work's use.
    handed: Vec<(Arc<PcTexture>, TitleTexture, Own)>,
    /// The laid copies, by address, some of whose subresources the list
    /// holds in layouts Ravana's own work in it chose, taking the lists
    /// before it to leave them there.
    chose: Vec<usize>,
    /// What its work did to the book of ray-tracing structures, seen by
    /// other lists once it is sent.
    structures: crate::structures::book::Pending,
    /// The card's nanoseconds its ray-tracing structure work is estimated
    /// to take, and whether one item of it is estimated past what goes to
    /// the card only alone (`structures::budget`).
    structure_work: (u64, bool),
    /// The constants its binds read in place in the fed heap, and their
    /// bytes at its submission, with `RAVANA_RACED_CONSTANTS=1`.
    pub raced: crate::list::raced::Held,
    /// What it notes for the textures the game reads on the processor,
    /// `RAVANA_READBACKS_WHOLE`.
    textures_read: TexturesRead,
}

/// What a list notes for the textures the game reads on the processor that
/// are copied back behind its submission, `RAVANA_READBACKS_WHOLE`.
#[derive(Debug, Default)]
struct TexturesRead {
    /// For a part of a game submission cut at its waits, the textures read
    /// back its parts hold for the last, and whether its run is the last;
    /// none for a submission taken whole.
    held: Option<(Arc<crate::resource::read_backs::Held>, bool)>,
    /// The copies laid out by the title's barriers and read back that calls
    /// of the title's in it write, each once.
    title_wrote: Vec<Arc<PcTexture>>,
}

/// A placed copy a list filled from its writer by alias copies
/// (`crate::resource::alias`).
#[derive(Debug)]
struct AliasFill {
    /// The placed copy's serial.
    placed: u64,
    /// The writer's copy it was filled from.
    writer: Arc<PcTexture>,
    /// Whether the list gave the card the writer to write since.
    written: bool,
}

/// A layout a list's barrier leaves subresources of a laid copy in, as
/// the PC has it, with the one it found them in, and whose barrier it is.
#[derive(Debug)]
pub struct Lay {
    /// The copy.
    pub copy: Arc<PcTexture>,
    /// The subresources, a barrier's range.
    pub range: [u32; 6],
    /// The layout before and after.
    pub layout: [u32; 2],
    /// Whether the title writes the copy in the layout after.
    pub written: bool,
    /// The title's barrier, told or not, Ravana's own work's, or the
    /// layout the list takes the subresources in at its start.
    pub how: How,
}

/// What a list does with a depth copy that has twins, spec 03 3.6 and
/// spec 07 3.6. Lists are recorded on many threads and run in the order
/// they are submitted, so no list knows which side the lists before it
/// leave behind: it notes the sides it takes as it finds them, and its
/// lead-in brings such a side up to date at submission when it is behind
/// then. From its first use of a side on, the list knows.
#[derive(Debug)]
struct TwinUse {
    /// The depth copy.
    depth: Arc<PcTexture>,
    /// The sides, the depth side and the twins, the list takes as it
    /// finds them.
    needs: [bool; 2],
    /// Whether each side lacks what the other was written last, where the
    /// list has got to; none while the list has not used it.
    behind: [Option<bool>; 2],
    /// The call being bound writes a twin.
    writing: bool,
    /// A 24-bit depth plane's twin holds what the plane lacks although
    /// the list gave the stencil back since: the pass waits for its close.
    late: bool,
}

/// The view a one-view table shows: the PC heap, the title address bound,
/// whether it is unordered, and the resource, first element and elements
/// of the raw view made over the address's copy, none for a null view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OneView {
    /// The PC heap holding the slot.
    pub heap: usize,
    /// The title address bound, 0 for none.
    pub address: u64,
    /// Whether the view is unordered.
    pub writes: bool,
    /// The resource the view names, 0 for none.
    pub resource: usize,
    /// The view's first element.
    pub first: u64,
    /// The view's elements.
    pub elements: u32,
}

/// What a readying of a record's view begins at, read before it reads
/// anything, for [`HostList::rested`] to tell what the view rests on.
#[derive(Debug, Clone, Copy)]
pub struct Readying {
    /// The memory table's answers.
    answers: u64,
    /// The slots rebuilt by events.
    views: u64,
    /// The write locks opened on buffer objects the processor writes.
    opened: u64,
}

impl Readying {
    /// The memory table's answers it began at.
    pub const fn answers(self) -> u64 {
        self.answers
    }
}

/// What a list's asks for title memory read since a readying began, as
/// [`refresh_in`] and [`fed_use`] note them.
#[derive(Debug, Default)]
struct Asked {
    /// Whether any copy of title memory was asked.
    any: bool,
    /// The buffer objects the processor writes whose copies were.
    objects: ObjectRead,
}

/// The buffer objects the processor writes whose copies a list's asks for
/// title memory read since a readying began, as [`fed_use`] notes them.
#[derive(Debug, Default)]
enum ObjectRead {
    /// None.
    #[default]
    None,
    /// One, with its opens, closes and uploads counted before its lock was
    /// first looked at.
    One(Arc<memory::uploaded::Object>, u64),
    /// More than one.
    Many,
}

impl ObjectRead {
    /// Notes `object` read, its opens, closes and uploads counted at
    /// `events` before its lock was looked at.
    fn note(&mut self, object: Arc<memory::uploaded::Object>, events: u64) {
        *self = match std::mem::take(self) {
            Self::None => Self::One(object, events),
            Self::One(known, at) if Arc::ptr_eq(&known, &object) => {
                Self::One(known, at.min(events))
            }
            Self::One(..) | Self::Many => Self::Many,
        };
    }

    /// What a view readied from `opened`, the write locks opened on all
    /// such objects when its readying began, rests on for what it read:
    /// the one object's events, or all objects' opened locks for more.
    fn rested(self, opened: u64) -> Option<crate::draw::tables::Opened> {
        match self {
            Self::None => None,
            Self::One(object, events) => Some(crate::draw::tables::Opened::Object(object, events)),
            Self::Many => Some(crate::draw::tables::Opened::Anywhere(opened)),
        }
    }
}

/// A copy a PC list moves.
#[derive(Debug)]
pub struct Noted {
    /// The copy, kept alive while the list may name it.
    pub copy: Arc<PcTexture>,
    /// The state the list takes it in at its start.
    pub start: u32,
    /// The state the list leaves it in.
    pub end: u32,
    /// Whether the list writes it: it took it in a state shaders, targets,
    /// copies or resolves write.
    pub written: bool,
    /// Whether a call of the title's barriers took it first in the list,
    /// so the state the list takes it in is where a transition of the
    /// title's own ends, which only the list's lead-in makes.
    pub by_title: bool,
}

/// Since the meter last spoke: resets that waited for the card to run the
/// list's submission, resets of a list whose submission waited to be
/// sent, and lists taken for a submission while still recorded.
static EARLY_RESETS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Where [`EARLY_RESETS`] counts a reset that waited for the card.
const WAITED: usize = 0;

/// Where [`EARLY_RESETS`] counts a reset ahead of its submission's sending.
const UNSENT: usize = 1;

/// Where [`EARLY_RESETS`] counts a list taken for a submission while still
/// recorded.
const UNFINISHED: usize = 2;

/// The early resets of each kind of [`EARLY_RESETS`] since the start.
static EARLY_EVER: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Whether the line of early resets was given to the meter.
static EARLY_SPEAKING: AtomicBool = AtomicBool::new(false);

/// How many of each kind of [`EARLY_RESETS`] are told one by one before
/// only those at powers of two are.
const EARLY_TOLD_ALWAYS: u64 = 16;

/// Counts an early reset of kind `at` of [`EARLY_RESETS`], the line given
/// to the meter the first time: the count of that kind since the start.
fn early_reset(at: usize) -> u64 {
    if !EARLY_SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak_early);
    }
    EARLY_RESETS[at].fetch_add(1, Ordering::Relaxed);
    EARLY_EVER[at].fetch_add(1, Ordering::Relaxed) + 1
}

/// Whether the `count`th of a kind of [`EARLY_RESETS`] is told on its own.
const fn told(count: u64) -> bool {
    count <= EARLY_TOLD_ALWAYS || count.is_power_of_two()
}

/// Tells the early resets of the last second, when there were any.
fn speak_early(_frames: u64, _long: bool) {
    let [waited, unsent, unfinished] = EARLY_RESETS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if waited + unsent + unfinished > 0 {
        tracing::warn!(target: "d3d12", waited, unsent, unfinished, "lists reset before the card ran them, or taken while still recorded, in the last second");
    }
}

/// The parts of a list a refresh changes: the buffer objects its commands
/// read with a write lock open and those the readying under way read, the
/// step of each copy it brings up to date, and its steps.
type Refreshing<'a> = (OpenUses<'a>, &'a mut HashMap<u64, usize>, &'a mut Vec<Step>);

/// The buffer objects a list's commands read with a write lock open, and
/// what the readying under way asked.
type OpenUses<'a> = (&'a mut Vec<Arc<memory::uploaded::Object>>, &'a mut Asked);

/// [`HostList::refresh`] over the parts of a list it changes: `length`
/// bytes of `copy` from `address` asked to be brought up to date at
/// submission, a reference of the copy taken only by a new step, the ask
/// noted for the readying under way.
fn refresh_in(
    ((open_uses, asked), refreshing, steps): Refreshing<'_>,
    copy: &Arc<memory::copy::Copy>,
    (address, length): (u64, u64),
) {
    asked.any = true;
    if fed_use((open_uses, asked), copy) {
        return;
    }
    let end = address.saturating_add(length);
    if let Some(&index) = refreshing.get(&copy.serial())
        && let Some(Step::Refresh { from, to, .. }) = steps.get_mut(index)
    {
        *from = (*from).min(address);
        *to = (*to).max(end);
        return;
    }
    refreshing.insert(copy.serial(), steps.len());
    steps.push(refresh_step(copy, (address, length)));
}

/// Whether `copy` is the title's graphics heap fed on the card, which no
/// refresh brings up: then the buffer object behind it, if any, is noted
/// as read, its events counted before its lock is looked at, and when a
/// write lock on it is open, noted among `open_uses`, once.
fn fed_use((open_uses, asked): OpenUses<'_>, copy: &memory::copy::Copy) -> bool {
    if !copy.is_fed() {
        return false;
    }
    let Some(object) = copy.object() else {
        return true;
    };
    let events = object.events();
    if object.lock_open() && !open_uses.iter().any(|known| Arc::ptr_eq(known, &object)) {
        memory::uploaded::used_open();
        open_uses.push(Arc::clone(&object));
    }
    asked.objects.note(object, events);
    true
}

/// A new step bringing `length` bytes of `copy` from `address` up to date,
/// the read noted as a refresh's.
fn refresh_step(copy: &Arc<memory::copy::Copy>, (address, length): (u64, u64)) -> Step {
    memory::owned::note_read(memory::taken::Reader::Refresh, address, length);
    Step::Refresh {
        copy: Arc::clone(copy),
        from: address,
        to: address.saturating_add(length),
    }
}

impl HostList {
    /// A new list on `host`'s device, open.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the device refuses the allocator or the
    /// list.
    pub fn make(host: &Host) -> Result<Self, GraphicsError> {
        let device = host.device();
        let allocator: ID3D12CommandAllocator = check("CreateCommandAllocator", unsafe {
            device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
        })?;
        let list: ID3D12GraphicsCommandList = check("CreateCommandList", unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
        })?;
        let newest = list.cast().ok();
        let number = LISTS_MADE.fetch_add(1, Ordering::Relaxed);
        crate::removal::name(&list, || format!("{}{number}", crate::removal::LIST_NAME));
        Ok(Self {
            number,
            allocator,
            list,
            uses: Uses::default(),
            newest,
            deferred: Vec::new(),
            worked: false,
            upscale: None,
            hudless: None,
            epoch: EPOCHS.fetch_add(1, Ordering::Relaxed),
            title_calls: 0,
            title_writes: 0,
            left_open: (0, 0),
            card_times: None,
            open: true,
            held: Vec::new(),
            filled: Vec::new(),
            alias_fills: Vec::new(),
            states: Vec::new(),
            state_places: Places::default(),
            slots: Vec::new(),
            shown: Vec::new(),
            indirect: crate::draw::clamp::ListIndirect::default(),
            scratch: crate::draw::scratch::Scratch::default(),
            tables: crate::draw::tables::FreshTables::default(),
            live: crate::descriptor::staged::Live::default(),
            address: memory::address::Live::default(),
            handles: crate::descriptor::handles::Reading::default(),
            listed: crate::draw::lists::Listed::default(),
            seen: crate::draw::seen::Seen::default(),
            found: crate::list::found::Found::default(),
            backlog: None,
            readied: crate::draw::tables::Readied::default(),
            moves: 0,
            asked: Asked::default(),
            copy_read: None,
            steps: Vec::new(),
            refreshing: HashMap::new(),
            declared: Vec::new(),
            declaring: HashSet::new(),
            reading: 0,
            read_back: Vec::new(),
            open_uses: Vec::new(),
            opened_seen: 0,
            coming: Vec::new(),
            put: 0,
            after: 0,
            sent_under: 0,
            uploads: Vec::new(),
            upload_places: Places::default(),
            kept: Vec::new(),
            alive: Vec::new(),
            pooled: Vec::new(),
            fills: FillUses::default(),
            twins: Vec::new(),
            one_views: HashMap::new(),
            targets: crate::draw::targets::TargetStates::default(),
            laid: Vec::new(),
            pass_left: false,
            fixed: crate::list::record::Fixed::default(),
            binds: crate::draw::sent::Sent::default(),
            moved: Moved::default(),
            handed: Vec::new(),
            chose: Vec::new(),
            structures: crate::structures::book::Pending::default(),
            structure_work: (0, false),
            raced: crate::list::raced::Held::default(),
            textures_read: TexturesRead::default(),
        })
    }

    /// A list from the pool, else a new one.
    ///
    /// # Errors
    ///
    /// As [`HostList::make`].
    pub fn fresh(host: &Host) -> Result<Self, GraphicsError> {
        recycle_set_aside(host);
        let kept = {
            let mut idle = IDLE.lock().unwrap_or_else(PoisonError::into_inner);
            let kept = idle.pop();
            IDLE_LOW.fetch_min(
                u64::try_from(idle.len()).unwrap_or(u64::MAX),
                Ordering::Relaxed,
            );
            kept
        };
        kept.map_or_else(|| Self::make(host), Ok)
    }

    /// Counts a call of the title that may record into the list.
    pub fn title_call(&mut self) {
        self.title_calls += 1;
    }

    /// The calls of the title that may record into the list counted since
    /// it was made.
    pub const fn title_calls(&self) -> u64 {
        self.title_calls
    }

    /// Counts a call of the title that may write buffer memory as the list
    /// runs: a copy or a clear.
    pub fn title_write(&mut self) {
        self.title_writes += 1;
    }

    /// The calls of the title that may write buffer memory as the list
    /// runs counted since it was made.
    pub const fn title_writes(&self) -> u64 {
        self.title_writes
    }

    /// Defers a write until the list has run: something that does work. A
    /// buffer object it lands in leaves its class now, as its copy would
    /// never see it.
    pub fn defer(&mut self, write: Deferred) {
        self.worked = true;
        memory::uploaded::destination(
            u64::try_from(write.address).unwrap_or(0),
            u64::try_from(write.bytes).unwrap_or(0),
        );
        self.deferred.push(write);
    }

    /// The writes deferred until the list has run, in order.
    pub fn deferred(&self) -> &[Deferred] {
        &self.deferred
    }

    /// Keeps `heap`, which its commands bind, while the list may run, spec
    /// 05 3.26.2; once for each heap.
    pub fn keep_heap(&mut self, heap: &Arc<PcHeap>) {
        if !self.kept.iter().any(|known| Arc::ptr_eq(known, heap)) {
            self.kept.push(Arc::clone(heap));
        }
    }

    /// Keeps the PC heap `heap` as [`HostList::keep_heap`] does, the
    /// count `keep` gives taken only where the list keeps it not yet.
    pub fn keep_card(&mut self, heap: &PcHeap, keep: impl FnOnce() -> Option<Arc<PcHeap>>) {
        if self
            .kept
            .iter()
            .any(|known| std::ptr::eq(Arc::as_ptr(known), heap))
        {
            return;
        }
        if let Some(kept) = keep() {
            self.kept.push(kept);
        }
    }

    /// Moves `copy` to `wanted` in this list, the bits its flags forbid
    /// dropped as spec 03 3.6 drops them: its first use notes the state
    /// the list takes it in, which the lead-in list brings it to at
    /// submission, and records nothing; a later one records the move from
    /// the state the list left it in, when that differs. A copy wanted to
    /// be written in a frame kept with its textures is noted for that. A
    /// copy the title's barriers keep, `RAVANA_TITLE_BARRIERS=2`, is not
    /// moved: the layout the title states holds its use. A copy wanted in a
    /// state that writes it is given the card to write, moved or not
    /// ([`HostList::alias_filled`]).
    pub fn want(&mut self, copy: &Arc<PcTexture>, wanted: u32) {
        crate::output::capture::targets::note(copy, wanted, self.number);
        crate::output::capture::at::seen(copy);
        if wanted & crate::resource::read_backs::WRITE_STATES != 0 {
            self.wrote(copy);
            if copy.by_title() {
                self.title_writes_read_back(copy);
            }
        }
        if copy.by_title() {
            return;
        }
        let wanted = copy.legal(wanted);
        self.keep_in_step(copy, wanted);
        self.want_plain(copy, wanted);
    }

    /// Keeps a depth copy and its twins in step as this list uses a side
    /// of them, spec 03 3.6 and spec 07 3.6: the side used, the depth side
    /// or a twin, is first given what the other side was written with
    /// since, recorded now, when this list wrote it, as
    /// [`HostList::bring`] says, and left to the list's lead-in when the
    /// list takes it as it finds it. Writing the depth side, as a target,
    /// even one only tested, or a copy's or resolve's destination, leaves
    /// the twins behind; writing a twin, through unordered views or as a
    /// copy's destination, leaves the depth side behind once the call is
    /// bound, [`HostList::twins_written`]. A 24-bit depth plane's twin,
    /// which no copy moves, is drawn into the plane before the list's next
    /// draw or dispatch, [`HostList::give_twins_back`], or at its close.
    /// The twins of a depth copy the title's barriers lay out, one in the
    /// alias pool's heaps at level 1, follow those barriers instead.
    fn keep_in_step(&mut self, copy: &Arc<PcTexture>, wanted: u32) {
        if crate::list::barrier::with_layouts() {
            return;
        }
        let (depth, side, write) = if copy.twin().is_some() {
            (Arc::clone(copy), 0, wanted & DEPTH_WRITES != 0)
        } else if let Some(depth) = copy.depth_of() {
            (depth, 1, wanted & TWIN_WRITES != 0)
        } else {
            return;
        };
        if depth.laid().is_some() {
            return;
        }
        if write {
            self.moves = self.moves.wrapping_add(1);
        }
        let Some(used) = self.twin_use(&depth) else {
            return;
        };
        let found = used.behind[side];
        if found.is_none() {
            used.needs[side] = true;
        }
        let behind = found.unwrap_or(false);
        used.behind[side] = Some(false);
        match (write, side) {
            (true, 0) => used.behind[1] = Some(true),
            (true, _) => used.writing = true,
            _ => {}
        }
        if behind
            && self.bring(&depth, side == 1)
            && let Some(used) = self.twin_use(&depth)
        {
            used.late = true;
        }
    }

    /// This list's note of the depth copy `depth`, made at its first use.
    fn twin_use(&mut self, depth: &Arc<PcTexture>) -> Option<&mut TwinUse> {
        if !self
            .twins
            .iter()
            .any(|used| Arc::ptr_eq(&used.depth, depth))
        {
            self.twins.push(TwinUse {
                depth: Arc::clone(depth),
                needs: [false; 2],
                behind: [None; 2],
                writing: false,
                late: false,
            });
        }
        self.twins
            .iter_mut()
            .find(|used| Arc::ptr_eq(&used.depth, depth))
    }

    /// The call just bound writes the twins it named for writing, spec 03
    /// 3.6: they now hold what their depth copies lack. Noted once the
    /// whole call is bound, so that a call reading the depth side and
    /// writing a twin copies nothing between its own views.
    pub fn twins_written(&mut self) {
        for used in self.twins.iter_mut().filter(|used| used.writing) {
            used.writing = false;
            used.behind[0] = Some(true);
            self.moves = self.moves.wrapping_add(1);
        }
    }

    /// What the view of record `key` depends on, if this list readied it
    /// since its inputs last changed (`RAVANA_READY_ONCE=1`). `stores` says
    /// whether a storing stage reads it. The inputs are the list's texture
    /// state changes and title memory writes, and either the memory table's
    /// answers and slots rebuilt by events, or with `RAVANA_READY_STANDS`
    /// what the view itself rests on ([`crate::draw::tables::Rested`]).
    /// With `RAVANA_READY_BY_KIND=1`, texture state changes do not count for
    /// views that depend on no texture. Otherwise notes the view as readied
    /// and returns `None`. Always `None` for record 0 or with the switch
    /// off.
    pub fn readied(&mut self, key: u64, stores: bool) -> Option<Rests> {
        if key == 0 {
            return None;
        }
        let stamp = self.records_stamp()?;
        let ways = (
            crate::draw::tables::ready_by_kind(),
            crate::draw::tables::ready_stands(),
            memory::table::by_region(),
        );
        self.readied.again(stamp, (key, stores), ways)
    }

    /// Notes what the readied view of record `key`, read by a storing stage
    /// or not as `stores` says, rests on, as [`HostList::rested`] told it.
    /// Without `RAVANA_READY_STANDS` only its kind is kept.
    pub fn rests(&mut self, key: u64, stores: bool, rested: crate::draw::tables::Rested) {
        if key == 0 {
            return;
        }
        let rested = if crate::draw::tables::ready_stands() {
            rested
        } else if rested.kind() == Rests::Textures {
            crate::draw::tables::Rested::Pending
        } else {
            crate::draw::tables::Rested::Memory {
                at: 0,
                span: (0, 0),
                opened: None,
            }
        };
        self.readied.rests((key, stores), rested);
    }

    /// What a readying about to begin rests on before it reads anything:
    /// the memory table's answers, slots rebuilt by events and the write
    /// locks opened on buffer objects the processor writes; the copy a
    /// readying before read, and what it asked, let go.
    pub fn readying(&mut self) -> Readying {
        self.copy_read = None;
        self.asked = Asked::default();
        Readying {
            answers: memory::table::answers(),
            views: crate::descriptor::pc::views_moves(),
            opened: memory::uploaded::opened(),
        }
    }

    /// What the readying begun at `readying` of `view`, the record's view
    /// as decoded, rests on, `rests` by kind: a view of memory its memory
    /// at the answers read before, with the write locks on the buffer
    /// objects the processor writes whose copies it read; a resource or
    /// unordered view of a texture the texture's copy it read; any other
    /// view the answers and the slots rebuilt by events then, as does a
    /// view of memory whose readying asked no copy of it, as no copy was
    /// had, so it is readied again as often as before.
    pub fn rested(
        &mut self,
        readying: Readying,
        rests: Rests,
        view: Option<&crate::descriptor::view::TitleView>,
    ) -> crate::draw::tables::Rested {
        use crate::descriptor::view::TitleView;
        use crate::draw::tables::Rested;
        let copy = self.copy_read.take();
        let asked = std::mem::take(&mut self.asked);
        let events = Rested::Events {
            answers: readying.answers,
            views: readying.views,
        };
        match rests {
            Rests::Memory | Rests::Objects => {
                let span = crate::descriptor::pc::memory_span(view);
                if span != (0, 0) && !asked.any {
                    return events;
                }
                Rested::Memory {
                    at: readying.answers,
                    span,
                    opened: asked.objects.rested(readying.opened),
                }
            }
            Rests::Textures => match (copy, view) {
                (Some(copy), Some(TitleView::Resource { .. } | TitleView::Unordered { .. })) => {
                    Rested::Copy(copy)
                }
                _ => events,
            },
        }
    }

    /// Notes `copy` as the texture's copy the readying under way read, for
    /// the view readied to stand on.
    pub fn read_copy(&mut self, copy: Arc<PcTexture>) {
        self.copy_read = Some(copy);
    }

    /// The stamp of what the views this list's binds made readable rest
    /// on as a set, with `RAVANA_READY_ONCE=1`: the list's copies' states
    /// and writes of title memory, and without `RAVANA_READY_STANDS` the
    /// table's answers and slots made again by events; none with the
    /// switch off.
    fn records_stamp(&self) -> Option<[u64; 4]> {
        crate::draw::tables::ready_once().then(|| {
            if crate::draw::tables::ready_stands() {
                [self.moves, self.scratch.written(), 0, 0]
            } else {
                [
                    self.moves,
                    self.scratch.written(),
                    memory::table::answers(),
                    crate::descriptor::pc::views_moves(),
                ]
            }
        })
    }

    /// The stamp of what the views a table made readable rest on, with
    /// `RAVANA_READY_ONCE=1`: the list's copies' states and writes of title
    /// memory, the table's answers, slots made again by events and, with
    /// `RAVANA_READY_STANDS`, the write locks opened on buffer objects;
    /// none with the switch off. With `RAVANA_READY_STANDS` and `before`,
    /// the stamp read before the table's views were readied, the moves of
    /// what lies outside the list are taken from it, so none that came
    /// while they were readied is missed.
    pub fn ready_stamp(&self, before: Option<[u64; 5]>) -> Option<[u64; 5]> {
        crate::draw::tables::ready_once().then(|| {
            let stands = crate::draw::tables::ready_stands();
            let outside = before.filter(|_| stands).map_or_else(
                || {
                    [
                        memory::table::answers(),
                        crate::descriptor::pc::views_moves(),
                        if stands {
                            memory::uploaded::opened()
                        } else {
                            0
                        },
                    ]
                },
                |before| [before[2], before[3], before[4]],
            );
            [
                self.moves,
                self.scratch.written(),
                outside[0],
                outside[1],
                outside[2],
            ]
        })
    }

    /// At this list's submission, in submission order, spec 03 3.6: the
    /// sides its lead-in brings up to date, as the depth copy and whether
    /// the twins are brought up rather than the depth side, each a side
    /// the list takes as it finds it that the lists submitted before left
    /// behind; each depth copy's sides are then known to be as this list
    /// leaves them.
    pub fn twins_at_submission(&self) -> Vec<(Arc<PcTexture>, bool)> {
        let mut brought = Vec::new();
        for used in &self.twins {
            let known = used.depth.behind();
            let mut behind = [known & DEPTH_BEHIND != 0, known & TWIN_BEHIND != 0];
            for (side, needed) in used.needs.into_iter().enumerate() {
                if needed && behind[side] {
                    brought.push((Arc::clone(&used.depth), side == 1));
                    behind = [false; 2];
                }
            }
            let mut left = 0;
            if used.behind[0].unwrap_or(behind[0]) {
                left |= DEPTH_BEHIND;
            }
            if used.behind[1].unwrap_or(behind[1]) {
                left |= TWIN_BEHIND;
            }
            used.depth.set_behind(left);
        }
        brought
    }

    /// Records on this lead-in list, at a list's submission, the copy of
    /// one side of the depth copy `depth` into the other as
    /// `HostList::bring` does, the twins given the depth side's texels
    /// when `into_twins`: each texture moved from the state the lists
    /// submitted before leave it in to its copy state, which it is then
    /// known to be in. Each texture moved, with the state it was known in
    /// before, to put back should the lead-in never go to the queue.
    pub fn bring_twins(
        &mut self,
        depth: &Arc<PcTexture>,
        into_twins: bool,
    ) -> Vec<(Arc<PcTexture>, u32)> {
        let (from, to) = sides(depth, into_twins);
        let wanted = from
            .into_iter()
            .map(|texture| (texture, COPY_SOURCE))
            .chain(to.into_iter().map(|texture| (texture, COPY_DEST)));
        let mut moved = Vec::new();
        for (texture, state) in wanted {
            let known = texture.swap_state(state);
            if known != state {
                transition(
                    counted(&self.list, &self.uses),
                    texture.texture(),
                    known,
                    state,
                );
            }
            moved.push((texture, known));
        }
        record_copies(counted(&self.list, &self.uses), depth, into_twins);
        self.worked = true;
        moved
    }

    /// Records now the copy of one side of the depth copy `depth` into the
    /// other, the twins given the depth side's texels when `into_twins`,
    /// else the depth side the twins': a colour twin copied whole; a
    /// stencil plane and its twin through the copy's buffer, and a 32-bit
    /// float depth plane and its twin a level and slice at a time, each
    /// moved to its copy state first. Whether a 24-bit depth plane, which
    /// no copy reaches, is left for the pass to draw from its twin.
    fn bring(&mut self, depth: &Arc<PcTexture>, into_twins: bool) -> bool {
        let (from, to) = sides(depth, into_twins);
        for texture in &from {
            self.want_plain(texture, COPY_SOURCE);
        }
        for texture in &to {
            self.want_plain(texture, COPY_DEST);
        }
        record_copies(counted(&self.list, &self.uses), depth, into_twins)
    }

    /// Records the pass that draws the depth plane of `depth` from its
    /// twin, the copy in the depth-write state and the twin readable by
    /// pixel programs, then back to unordered access, counted as at the
    /// list's close when `at_close`; whether it was recorded.
    fn draw_plane(&mut self, depth: &Arc<PcTexture>, at_close: bool) -> bool {
        let (Some(plane), Some(host)) = (depth.plane().cloned(), crate::host::made()) else {
            return false;
        };
        self.want_plain(depth, DEPTH_WRITE);
        self.want_plain(&plane, PIXEL_SHADER_RESOURCE);
        let drawn = super::twins::draw_plane(
            host.device(),
            counted(&self.list, &self.uses),
            depth.texture(),
            plane.texture(),
        );
        self.want_plain(&plane, UNORDERED_ACCESS);
        if drawn {
            super::twins::count(if at_close {
                super::twins::Counted::DrawnAtClose
            } else {
                super::twins::Counted::DrawnBeforeCall
            });
        }
        drawn
    }

    /// Whether a depth copy waits for this list to give its twins back:
    /// its twins written by the list since, or its 24-bit plane's pass
    /// still to come; or a pass at a barrier of the title's left the list
    /// its own state.
    pub fn twins_pending(&self) -> bool {
        self.pass_left
            || self
                .twins
                .iter()
                .any(|used| used.behind[0] == Some(true) || used.late)
    }

    /// Before a draw or dispatch, spec 03 3.6 as the console sees it, where
    /// what shaders write through the unordered views of a depth texture is
    /// in its planes for the next call: each depth copy whose twins this
    /// list wrote is given what they hold, and a 24-bit plane still to be
    /// drawn is drawn now, where the spec waits for the list's close and the
    /// list's later draws test the plane as the frame before left it.
    /// Whether a pass was recorded: it sets the list's heaps, root
    /// signature, pipeline, depth target, viewport, scissor and topology,
    /// which the caller sets again for the title.
    pub fn give_twins_back(&mut self) -> bool {
        let left = std::mem::take(&mut self.pass_left);
        self.given_back(false).1 || left
    }

    /// With the title's barriers passed with their layouts: the copy of one
    /// side of the depth copy `depth` into the other at a barrier of the
    /// title's taking the texture into unordered access, the twins given the
    /// depth side's texels when `into_twins`, or out of it, the depth side
    /// the twins'. The depth copy is in the common layout there, which holds
    /// both copies; each twin is moved to its copy state and back to
    /// unordered access, where the title's shaders find it. A 24-bit depth
    /// plane, which no copy reaches, is drawn from its twin, the depth copy
    /// taken to the depth-write layout for the pass and back, which leaves
    /// the list the pass's state for the next draw or dispatch to replace.
    pub fn twins_at_entry(&mut self, depth: &Arc<PcTexture>, into_twins: bool) {
        let (from, to) = sides(depth, into_twins);
        for texture in from.iter().filter(|texture| !texture.by_title()) {
            self.want_plain(texture, COPY_SOURCE);
        }
        for texture in to.iter().filter(|texture| !texture.by_title()) {
            self.want_plain(texture, COPY_DEST);
        }
        let pass = record_copies(counted(&self.list, &self.uses), depth, into_twins);
        for texture in from.iter().chain(&to).filter(|texture| !texture.by_title()) {
            self.want_plain(texture, UNORDERED_ACCESS);
        }
        self.worked = true;
        let Some(plane) = depth.plane().cloned().filter(|_| pass) else {
            return;
        };
        let Some(host) = crate::host::made() else {
            return;
        };
        let [write, back] = laid::depth_written(depth);
        laid::record_textures(counted(&self.list, &self.uses), &[write]);
        self.want_plain(&plane, PIXEL_SHADER_RESOURCE);
        let drawn = super::twins::draw_plane(
            host.device(),
            counted(&self.list, &self.uses),
            depth.texture(),
            plane.texture(),
        );
        self.want_plain(&plane, UNORDERED_ACCESS);
        laid::record_textures(counted(&self.list, &self.uses), &[back]);
        if drawn {
            super::twins::count(super::twins::Counted::DrawnBeforeCall);
            self.pass_left = true;
        }
    }

    /// Notes that a barrier of the title's just recorded, told as `how`
    /// says, leaves the subresources `range` of the laid copy `copy` in
    /// `layout[1]`, from `layout[0]`, for the list's submission, and as the
    /// layout the title's barriers recorded so far leave them in; the copy
    /// is marked written by the card where the title writes it in that
    /// layout, and given the card to write ([`HostList::alias_filled`]).
    pub fn lay(
        &mut self,
        copy: Arc<PcTexture>,
        range: [u32; 6],
        layout: [u32; 2],
        written: bool,
        how: How,
    ) {
        if written {
            copy.mark_written();
            self.wrote(&copy);
        }
        if let Some(kept) = copy.laid() {
            kept.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .heard(range, layout[1]);
        }
        self.worked = true;
        self.laid.push(Lay {
            copy,
            range,
            layout,
            written,
            how,
        });
    }

    /// The layouts the list's barriers leave laid copies in, in the order
    /// they were recorded.
    pub fn laid(&self) -> &[Lay] {
        &self.laid
    }

    /// Whether Ravana's own work in the list chose the layout of some laid
    /// copy's subresources its barriers had not named.
    pub fn chose_any(&self) -> bool {
        !self.chose.is_empty()
    }

    /// Forgets the layouts its barriers left laid copies in, the copies its
    /// own work holds and those whose layouts it chose, as it is reset.
    fn forget_laid(&mut self) {
        self.laid.clear();
        self.handed.clear();
        self.chose.clear();
    }

    /// What the list knows of each subresource of the laid copy `copy`
    /// where it has got to, from its barriers naming it in order; none for
    /// a copy the title's barriers do not lay out.
    fn here(&self, copy: &Arc<PcTexture>) -> Option<Here> {
        let shape = copy
            .laid()?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .shape();
        let mut here = Here::new(shape);
        for lay in self.laid.iter().filter(|lay| Arc::ptr_eq(&lay.copy, copy)) {
            here.step(lay.range, lay.layout[1], lay.how);
        }
        Some(here)
    }

    /// What the list knows of each subresource of the laid copy `copy`
    /// where it has got to, those its barriers name nowhere first taken in
    /// the layouts the title's barriers recorded so far leave them in, as
    /// where the lists before it leave them: the list's start for them,
    /// chosen by Ravana's own work `own`, which its lead-in makes true at
    /// submission. None for a copy the title's barriers do not lay out.
    fn taken_here(&mut self, copy: &Arc<PcTexture>, own: Own) -> Option<Here> {
        let mut here = self.here(copy)?;
        let unnamed = {
            let kept = copy.laid()?.lock().unwrap_or_else(PoisonError::into_inner);
            here.unnamed(|index| kept.heard_at(index))
        };
        if unnamed.is_empty() {
            return Some(here);
        }
        for (range, layout) in unnamed {
            here.step(range, layout, How::Start(own));
            self.laid.push(Lay {
                copy: Arc::clone(copy),
                range,
                layout: [layout, layout],
                written: false,
                how: How::Start(own),
            });
        }
        self.chosen(copy);
        Some(here)
    }

    /// Notes that Ravana's own work in the list chose the layout of some of
    /// the laid copy `copy`'s subresources.
    fn chosen(&mut self, copy: &Arc<PcTexture>) {
        let address = Arc::as_ptr(copy).addr();
        if !self.chose.contains(&address) {
            self.chose.push(address);
        }
    }

    /// With the title's barriers passed with their layouts: takes the laid
    /// copy `copy`, where the list has got to, to a layout holding Ravana's
    /// own `access` for the work of its own `own` in the list, as
    /// [`crate::list::barrier::laid::around`] has it, until
    /// [`HostList::hand_back`], each subresource from the layout the list's
    /// barriers left it in, or else, where they name it nowhere, from the
    /// list's start for it, `HostList::taken_here`. Nothing for a copy the
    /// title's barriers do not lay out, one the list holds already, or a
    /// layout that holds the access. A write access, or any, gives the card
    /// the copy to write ([`HostList::alias_filled`]).
    pub fn use_laid(&mut self, copy: &Arc<PcTexture>, access: u32, own: Own) {
        if access == 0 || access & LAID_WRITES != 0 {
            self.wrote(copy);
        }
        if copy.laid().is_none()
            || self
                .handed
                .iter()
                .any(|(held, _, _)| Arc::ptr_eq(held, copy))
        {
            return;
        }
        let Some(here) = self.taken_here(copy, own) else {
            return;
        };
        let now = here.spots(WHOLE);
        if copy.shared()
            && now
                .iter()
                .any(|&(_, spot)| spot.layout() == Some(UNDEFINED))
        {
            crate::resource::shared::used_given_up();
        }
        let brackets: Vec<[TitleTexture; 2]> = now
            .iter()
            .filter_map(|&(range, spot)| laid::around(copy, range, spot.layout()?, access))
            .collect();
        if brackets.is_empty() {
            return;
        }
        let there: Vec<TitleTexture> = brackets.iter().map(|[there, _]| *there).collect();
        laid::record_textures(counted(&self.list, &self.uses), &there);
        laid::tally(
            laid::Counted::Brackets,
            u64::try_from(there.len()).unwrap_or(u64::MAX),
        );
        self.worked = true;
        for [there, back] in brackets {
            self.laid.push(Lay {
                copy: Arc::clone(copy),
                range: there.range,
                layout: there.layout,
                written: false,
                how: How::Own(own),
            });
            self.handed.push((Arc::clone(copy), back, own));
        }
    }

    /// Takes every laid copy [`HostList::use_laid`] moved back to its
    /// layout, in one call.
    pub fn hand_back(&mut self) {
        let handed = std::mem::take(&mut self.handed);
        if handed.is_empty() {
            return;
        }
        let barriers: Vec<_> = handed.iter().map(|(_, back, _)| *back).collect();
        laid::record_textures(counted(&self.list, &self.uses), &barriers);
        for (copy, back, own) in handed {
            self.laid.push(Lay {
                copy,
                range: back.range,
                layout: back.layout,
                written: false,
                how: How::Own(own),
            });
        }
    }

    /// Whether `copy`, a copy in the alias pool's heaps, is given up where
    /// the list has got to: the last barrier of the list naming it left it
    /// in no layout, or with none, the lists submitted so far leave any of
    /// its subresources in none.
    pub fn given_up(&self, copy: &Arc<PcTexture>) -> bool {
        if !copy.shared() {
            return false;
        }
        if let Some(lay) = self
            .laid
            .iter()
            .rev()
            .find(|lay| Arc::ptr_eq(&lay.copy, copy))
        {
            return lay.layout[1] == UNDEFINED;
        }
        copy.laid().is_some_and(|kept| {
            kept.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .ranges()
                .iter()
                .any(|&(_, layout)| layout == UNDEFINED)
        })
    }

    /// Discards the subresources `ranges` of `copy`, a copy in the alias
    /// pool's heaps, for a discard of the title's: each taken from no
    /// layout to the one it has where the list has got to, with the discard
    /// flag, so its compression starts afresh rather than from what another
    /// copy left; nothing for one in no layout, which the title's barrier
    /// taking it into use discards. Subresources the list's barriers name
    /// nowhere are taken to the layouts the title's barriers recorded so
    /// far leave them in, as the discard's own choice.
    pub fn discard(&mut self, copy: &Arc<PcTexture>, ranges: &[[u32; 6]]) {
        let Some(mut here) = self.here(copy) else {
            return;
        };
        let unnamed = match copy.laid() {
            Some(kept) => {
                let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                here.unnamed(|index| kept.heard_at(index))
            }
            None => return,
        };
        for &(range, layout) in &unnamed {
            here.step(range, layout, How::Own(Own::Discard));
        }
        let barriers: Vec<_> = ranges
            .iter()
            .flat_map(|&range| here.spots(range))
            .filter_map(|(range, spot)| Some((range, spot.layout()?)))
            .filter(|&(_, layout)| layout != UNDEFINED)
            .map(|(range, layout)| laid::discarded(copy, range, layout))
            .collect();
        if barriers.is_empty() {
            return;
        }
        laid::record_textures(counted(&self.list, &self.uses), &barriers);
        crate::resource::shared::title_discard();
        self.worked = true;
        if !unnamed.is_empty() {
            self.chosen(copy);
        }
        for barrier in barriers {
            self.laid.push(Lay {
                copy: Arc::clone(copy),
                range: barrier.range,
                layout: barrier.layout,
                written: false,
                how: How::Own(Own::Discard),
            });
        }
    }

    /// The barrier `barrier` of the title's on the laid copy `copy` as the
    /// list records it, in pieces each with how it is told: whole and as
    /// the title stated it, but where Ravana's own work in the list left
    /// subresources it names in a layout of the work's choosing other than
    /// the layout before it states, those apart from the rest and told that
    /// layout, as [`crate::list::barrier::laid::told`] has it.
    pub fn truth(&self, copy: &Arc<PcTexture>, barrier: &TitleTexture) -> Vec<(TitleTexture, How)> {
        let stated = barrier.layout[0];
        let whole = vec![(*barrier, How::Title)];
        if stated == UNDEFINED || !self.chose.contains(&Arc::as_ptr(copy).addr()) {
            return whole;
        }
        let Some(here) = self.here(copy) else {
            return whole;
        };
        let spots = here.spots(barrier.range);
        let elsewhere = |spot: Spot| matches!(spot, Spot::Chosen(layout, _) if layout != stated);
        if !spots.iter().any(|&(_, spot)| elsewhere(spot)) {
            return whole;
        }
        spots
            .into_iter()
            .map(|(range, spot)| match spot {
                Spot::Chosen(layout, by) if layout != stated => {
                    (laid::told(barrier, range, layout), How::Told { stated, by })
                }
                _ => (TitleTexture { range, ..*barrier }, How::Title),
            })
            .collect()
    }

    /// The list goes to the queue in the title's order behind its lead-in,
    /// which recorded `moves` of laid copies, as
    /// [`crate::list::barrier::laid::lead::submitted`] has it.
    pub fn lay_submitted(&self, moves: &[laid::lead::Move]) {
        laid::lead::submitted(&self.laid, moves);
    }

    /// Gives back each depth copy whose twins this list wrote or whose
    /// 24-bit plane waits for its pass, as [`HostList::give_twins_back`]
    /// says, counted as at the list's close when `at_close`: the copies
    /// given back, and whether a pass was recorded.
    fn given_back(&mut self, at_close: bool) -> (Vec<Arc<PcTexture>>, bool) {
        let mut written = Vec::new();
        for used in &mut self.twins {
            let back = used.behind[0] == Some(true);
            if back || used.late {
                written.push((Arc::clone(&used.depth), back, used.late));
                used.behind[0] = Some(false);
                used.late = false;
            }
        }
        let mut passed = false;
        let mut given = Vec::with_capacity(written.len());
        for (depth, back, late) in written {
            let pass = if back {
                self.bring(&depth, false)
            } else {
                late
            };
            if pass {
                passed |= self.draw_plane(&depth, at_close);
            }
            given.push(depth);
        }
        (given, passed)
    }

    /// Before the list closes, spec 03 3.6: each depth copy whose twins it
    /// wrote last is given what they hold, as before a call, and is left
    /// readable by shaders.
    fn planes_given_back(&mut self) {
        let (given, _) = self.given_back(true);
        for depth in given {
            self.want_plain(&depth, depth.legal(0x40 | 0x80));
        }
    }

    /// Moves `copy` to `wanted` as [`HostList::want`] says, its twin left
    /// as it is.
    fn want_plain(&mut self, copy: &Arc<PcTexture>, wanted: u32) {
        let writes = wanted & crate::resource::read_backs::WRITE_STATES != 0;
        let key = Arc::as_ptr(copy).addr();
        if let Some(noted) = self
            .state_places
            .get(&key)
            .and_then(|&place| self.states.get_mut(place))
        {
            if noted.end != wanted {
                let joins = self.uses.joins_last_move();
                let list = counted(&self.list, &self.uses);
                let late = self.uses.worked_since_barrier();
                transition(list, copy.texture(), noted.end, wanted);
                self.uses.moved();
                self.moved.count(late, joins);
                noted.end = wanted;
                self.moves = self.moves.wrapping_add(1);
            }
            noted.written |= writes;
            return;
        }
        self.worked = true;
        self.state_places.insert(key, self.states.len());
        self.states.push(Noted {
            copy: Arc::clone(copy),
            start: wanted,
            end: wanted,
            written: writes,
            by_title: self.moved.for_title,
        });
    }

    /// The copies this list moves.
    pub fn noted(&self) -> &[Noted] {
        &self.states
    }

    /// Notes that a call of the title's in it writes `copy`, one the
    /// title's barriers keep, where the game reads it on the processor and
    /// `RAVANA_READBACKS_WHOLE` is on: its read-back is copied behind the
    /// list's submission as for a copy the list moves into a state that
    /// writes it.
    fn title_writes_read_back(&mut self, copy: &Arc<PcTexture>) {
        let wrote = &mut self.textures_read.title_wrote;
        if !copy.is_read_back()
            || !crate::resource::read_backs::whole()
            || wrote.iter().any(|known| Arc::ptr_eq(known, copy))
        {
            return;
        }
        wrote.push(Arc::clone(copy));
    }

    /// The copies laid out by the title's barriers and read back on the
    /// processor that calls of the title's in it write.
    pub fn title_wrote(&self) -> &[Arc<PcTexture>] {
        &self.textures_read.title_wrote
    }

    /// Notes it as a part of a game submission cut at its waits whose
    /// textures read back are held in `held` for its last part, `last`
    /// telling whether its run is that part.
    pub fn hold_read_backs(&mut self, held: Arc<crate::resource::read_backs::Held>, last: bool) {
        self.textures_read.held = Some((held, last));
    }

    /// The textures read back held for the last part of the game
    /// submission cut at its waits that it is a part of, and whether its
    /// run is that part; none for a submission taken whole.
    pub fn read_backs_held(&self) -> Option<(&Arc<crate::resource::read_backs::Held>, bool)> {
        self.textures_read
            .held
            .as_ref()
            .map(|(held, last)| (held, *last))
    }

    /// Whether its lead-in makes a transition of the title's own: a call of
    /// the title's barriers took a copy first in it, so the state the list
    /// takes the copy in, which the lead-in brings the copy to, is where the
    /// title's transition ends.
    pub fn leads_title_moves(&self) -> bool {
        self.states.iter().any(|noted| noted.by_title)
    }

    /// The state this list leaves `copy` in so far; none when it does not
    /// move it.
    pub fn state_of(&self, copy: &Arc<PcTexture>) -> Option<u32> {
        self.state_places
            .get(&Arc::as_ptr(copy).addr())
            .and_then(|&place| self.states.get(place))
            .map(|noted| noted.end)
    }

    /// Takes `count` scratch slots of `heap` in a row for this list's
    /// commands, spec 05 3.25.3: held until the list is next reset or let
    /// go, when its commands have run; the first slot, none when the heap
    /// has no such run free.
    pub fn take_slots(&mut self, heap: &Arc<PcHeap>, count: u32) -> Option<u32> {
        self.take_from(heap, count, || Some(Arc::clone(heap)))
    }

    /// Takes `count` scratch slots of `heap` in a row for this list's
    /// commands as [`HostList::take_slots`] does, carved from the block of
    /// [`SLOT_BLOCK`] the list took of the heap last while it has room,
    /// so the threads recording lists rarely meet on the heap's ring: a
    /// new block of the heap the list keeps, or else `keep` gives, when it
    /// has none, or exactly `count` where no block is free, the last
    /// block's slots its commands did not read given back first, as no
    /// later take carves from it. None when the heap has no such run free.
    pub fn take_from(
        &mut self,
        heap: &PcHeap,
        count: u32,
        keep: impl FnOnce() -> Option<Arc<PcHeap>>,
    ) -> Option<u32> {
        self.worked = true;
        if let Some(taken) = self.slots.last_mut()
            && std::ptr::eq(Arc::as_ptr(&taken.heap), heap)
            && taken.count - taken.used >= count
        {
            let first = taken.first + taken.used;
            taken.used += count;
            return Some(first);
        }
        let kept = self
            .kept
            .iter()
            .find(|kept| std::ptr::eq(Arc::as_ptr(kept), heap))
            .cloned();
        let heap = kept.or_else(keep)?;
        if let Some(last) = self.slots.last_mut() {
            last.trim();
        }
        let block = count.max(SLOT_BLOCK);
        let (first, size) = match heap.take_quietly(block) {
            Some(first) => (first, block),
            None => (heap.take(count)?, count),
        };
        self.slots.push(Taken {
            heap,
            first,
            count: size,
            used: count,
            sent: false,
        });
        Some(first)
    }

    /// The scratch slots it holds, of every heap.
    pub fn slots_held(&self) -> u32 {
        self.slots.iter().map(|taken| taken.count).sum()
    }

    /// Keeps `shown`, what a view made in one of its scratch slots keeps
    /// alive, until it is reset: its slots go back once the card has run
    /// it, with nothing to let go of slot by slot.
    pub fn keep_shown(&mut self, shown: Option<Held>) {
        if let Some(shown) = shown {
            self.shown.push(shown);
        }
    }

    /// How many things the views made in its scratch slots keep alive
    /// that it keeps.
    pub fn shown_kept(&self) -> usize {
        self.shown.len()
    }

    /// The scratch slot of a one-view table this list made showing `view`,
    /// to bind again, as the spec keeps one slot per address a list binds.
    pub fn one_view(&self, view: &OneView) -> Option<u32> {
        self.one_views.get(view).map(|&(slot, _)| slot)
    }

    /// Notes scratch slot `slot` as showing `view` over `resource` for this
    /// list's later binds, the resource kept while the list may run.
    pub fn keep_one_view(&mut self, view: OneView, slot: u32, resource: Option<ID3D12Resource>) {
        self.one_views.insert(view, (slot, resource));
    }

    /// Asks for `[address, address + length)` of the copy of title memory
    /// `copy` to be brought up to date at submission, before the list
    /// runs, spec 03 3.13: what one copy is asked for between two title
    /// copies joins into one range, from the lowest address asked to the
    /// highest end. Nothing for the title's graphics heap fed on the card,
    /// which the title's statements feed, nor for a copy only the card's
    /// bytes fill; a range first asked over the alias pool is counted, as
    /// title memory there is not what the card wrote. One over a buffer
    /// taken as the card's is not: the refresh leaves the take's bytes alone
    /// and the submission copies them in from the take's copy.
    pub fn refresh(&mut self, copy: &Arc<memory::copy::Copy>, address: u64, length: u64) {
        refresh_in(
            (
                (&mut self.open_uses, &mut self.asked),
                &mut self.refreshing,
                &mut self.steps,
            ),
            copy,
            (address, length),
        );
    }

    /// Declares `[address, address + length)` of `copy` written by its
    /// commands' shaders, spec 01 3.11 step 3: once each between two title
    /// copies, and taken by its own submission alone; nothing for a range
    /// outside the copy, nor for the title's graphics heap fed on the card,
    /// where what shaders write stays; in a read-back object, kept for the
    /// copy behind its submission. Whatever the copy, the range is noted
    /// with it for its fills and those of the lists after it.
    pub fn declare_written(&mut self, copy: &Arc<memory::copy::Copy>, address: u64, length: u64) {
        let end = address.saturating_add(length);
        self.fills.own.wrote(copy, address, end);
        self.fills.own.pieces.written(address, end);
        if copy.is_fed() {
            if let Some(span) = memory::readbacks::declared(copy, address, length) {
                self.read_back.push(span);
                return;
            }
            if let Some(object) = copy.object() {
                object.leave(memory::uploaded::Leave::ShaderWrites);
            }
            return;
        }
        let Some(declared) = memory::back::declared(copy, address, length) else {
            return;
        };
        if self
            .declaring
            .insert((copy.serial(), declared.1, declared.2))
        {
            self.declared.push(declared);
        }
    }

    /// The ranges its commands' shaders write.
    pub fn declared(&self) -> &[memory::back::Declared] {
        &self.declared
    }

    /// Notes the program whose container hashes to `hash` as the one whose
    /// call is being bound, which the fills taken for it are counted under
    /// by its short hash.
    pub fn bind_for(&mut self, hash: &[u8; 32]) {
        self.reading = super::fills_after::short_number(hash);
    }

    /// Its fills, each as its title address, the bytes what reads it
    /// reads and its piece's processor address, and what it knows of them
    /// against its own writes.
    pub fn fills_after(&self) -> (Vec<(u64, u64, usize)>, &super::fills_after::Own) {
        let fills = self
            .steps
            .iter()
            .filter_map(|step| match step {
                Step::Fill { from, into, length } => {
                    Some((*from, self.fill_read(*into, *length), *into))
                }
                _ => None,
            })
            .collect();
        (fills, &self.fills.own)
    }

    /// The spans of read-back objects its commands' shaders write.
    pub fn read_back(&self) -> &[memory::readbacks::Span] {
        &self.read_back
    }

    /// The buffer objects it read while a write lock on them was open.
    pub fn open_uses(&self) -> &[Arc<memory::uploaded::Object>] {
        &self.open_uses
    }

    /// Notes the buffer object behind the fed copy `copy` among the objects
    /// its commands read under an open write lock, when such a lock is open
    /// now, once: as [`HostList::refresh`] of any range of it notes it,
    /// asking nothing to be brought up.
    pub fn note_fed(&mut self, copy: &memory::copy::Copy) {
        fed_use((&mut self.open_uses, &mut self.asked), copy);
    }

    /// Notes that its commands read the buffer object `object` while a
    /// write lock on it is open, once: its bytes as they are at the
    /// submission go up ahead of it.
    pub fn note_open_use(&mut self, object: Arc<memory::uploaded::Object>) {
        if !self
            .open_uses
            .iter()
            .any(|known| Arc::ptr_eq(known, &object))
        {
            memory::uploaded::used_open();
            self.open_uses.push(object);
        }
    }

    /// Notes a heap buffer pass begun at this place among its calls that
    /// runs as a job: the ranges it finds are asked at this place among its
    /// steps once its submission is prepared, [`HostList::take_pass_finds`].
    pub fn pass_coming(&mut self, coming: crate::draw::heap_pass::Coming) {
        self.coming.push((self.steps.len(), coming));
    }

    /// Whether a heap buffer pass begun at its binds still runs as a job.
    pub fn has_coming(&self) -> bool {
        !self.coming.is_empty()
    }

    /// Asks what the heap buffer passes begun at its binds as jobs found,
    /// each waited for only while its job runs, as its submission is
    /// prepared and before anything reads its steps: the ranges asked at
    /// the place among its steps where the pass began, as
    /// [`HostList::refresh`] asks them, those of the fed heap noting their
    /// open objects instead, as do the fed copies of buffer objects found
    /// beside them, and the open buffer objects behind them noted.
    /// Refreshes asked after this join no step asked before. Nothing when no
    /// pass was begun.
    pub fn take_pass_finds(&mut self) {
        if self.coming.is_empty() {
            return;
        }
        let mut added = 0;
        for (at, coming) in std::mem::take(&mut self.coming) {
            let asked = coming.wait();
            let mut found = Vec::with_capacity(asked.spans.len());
            for (copy, from, to) in &asked.spans {
                if to > from && !fed_use((&mut self.open_uses, &mut self.asked), copy) {
                    found.push(refresh_step(copy, (*from, to - from)));
                }
            }
            for copy in &asked.fed {
                fed_use((&mut self.open_uses, &mut self.asked), copy);
            }
            for object in asked.objects {
                if object.in_class() && object.lock_open() {
                    self.note_open_use(object);
                }
            }
            let place = (at + added).min(self.steps.len());
            added += found.len();
            self.steps.splice(place..place, found);
        }
        self.refreshing.clear();
    }

    /// Calls `each` with every span found by the heap buffer passes begun at
    /// its binds as jobs that have ended, without waiting and leaving them
    /// for [`HostList::take_pass_finds`]: the spans of the copies it would
    /// make refresh steps of, the fed heap's left out.
    pub fn ended_pass_finds(&self, mut each: impl FnMut(&Arc<memory::copy::Copy>, u64, u64)) {
        for (_, coming) in &self.coming {
            coming.peek(|asked| {
                for (copy, from, to) in &asked.spans {
                    if to > from && !copy.is_fed() {
                        each(copy, *from, *to);
                    }
                }
            });
        }
    }

    /// Notes `put`, the write log's stamp of the game's submit of the
    /// submission it goes in, which an answer asked ahead must have begun
    /// after to stand for it.
    pub fn given_at(&mut self, put: u64) {
        self.put = put;
        self.after = put;
    }

    /// Notes `went`, the write log's stamp of the last wait of its queue's
    /// that went before its submission left the line: an answer asked ahead
    /// stands for it only when begun after that too. Nothing for a list its
    /// submit gave no stamp.
    pub fn waits_went(&mut self, went: u64) {
        if self.put != 0 {
            self.after = self.after.max(went);
        }
    }

    /// The write log's stamps of the game's submit of its submission and of
    /// the moment an answer asked ahead must have begun after; both 0 for
    /// none.
    pub fn ask_stamps(&self) -> (u64, u64) {
        (self.put, self.after)
    }

    /// Whether a write lock opened on a buffer object since it last asked,
    /// noted as seen: the open objects its heaps show are to be noted
    /// again.
    pub fn opened_moved(&mut self) -> bool {
        let now = memory::uploaded::opened();
        if now == self.opened_seen {
            return false;
        }
        self.opened_seen = now;
        true
    }

    /// Notes again, among the buffer objects its commands read with a write
    /// lock open, those of the objects the views of its readied staged
    /// slots read whose lock is open now, when a write lock opened on such
    /// an object since it last looked, as readying those views again would
    /// note them, `RAVANA_STAGED_SEEN`. One load of a counter when none
    /// opened.
    pub fn seen_opened(&mut self) {
        let Some(objects) = self.seen.opened_since(memory::uploaded::opened()) else {
            return;
        };
        for object in objects {
            if object.in_class()
                && object.lock_open()
                && !self
                    .open_uses
                    .iter()
                    .any(|known| Arc::ptr_eq(known, object))
            {
                memory::uploaded::used_open();
                self.open_uses.push(Arc::clone(object));
            }
        }
    }

    /// What its asks of title memory hold of `copy` now: its steps, the
    /// range the step bringing `copy` up to date reaches since the last
    /// title copy, and the ranges its shaders write, for a check that a
    /// readying asked nothing new.
    pub fn asks_of(&self, copy: &memory::copy::Copy) -> (usize, Option<(u64, u64)>, usize) {
        let range =
            self.refreshing
                .get(&copy.serial())
                .and_then(|&index| match self.steps.get(index) {
                    Some(Step::Refresh { from, to, .. }) => Some((*from, *to)),
                    _ => None,
                });
        (self.steps.len(), range, self.declared.len())
    }

    /// Notes the value of the submit fence the submission it goes in was
    /// given, and counts the scratch slots it holds as held on the card,
    /// which takers short of slots may wait for.
    pub fn sent_under(&mut self, value: u64) {
        self.sent_under = self.sent_under.max(value);
        for taken in self.slots.iter_mut().filter(|taken| !taken.sent) {
            taken.sent = true;
            taken.heap.fly(taken.count);
        }
    }

    /// Whether the card has run the list's last submission, or it sent none
    /// since its last reset: nothing the card still runs names what its
    /// recordings used then.
    fn ran_on_card(&self) -> bool {
        self.sent_under == 0
            || crate::host::made().is_some_and(|host| host.finished() >= self.sent_under)
    }

    /// When its last submission's value is published to be sent and not on
    /// the queue yet, so the card has not run it and its reset could wait
    /// for nothing: swaps a fresh list in for it, open as a reset leaves a
    /// list, and sets this one aside whole, its recording, its allocator
    /// and everything it holds for the card untouched, until the card has
    /// run that value, when a later fresh list's making recycles it; the
    /// reset counted and told, the first sixteen times and then at powers
    /// of two, naming `caller`. Whether it was set aside: not when no fresh
    /// list can be had, the reset then going on as before.
    fn set_aside(&mut self, caller: &std::panic::Location<'static>) -> bool {
        let value = self.sent_under;
        let Some(host) = crate::host::made().filter(|_| value != 0) else {
            return false;
        };
        let finished = host.finished();
        let signalled = crate::host::signalled();
        if finished >= value || value <= signalled {
            return false;
        }
        let Ok(fresh) = Self::fresh(host) else {
            return false;
        };
        let count = early_reset(UNSENT);
        if told(count) {
            tracing::warn!(target: "d3d12", count, list = self.number, value, signalled, finished, %caller, "a list is reset while its submission waits to be sent: its recording and all it holds for the card are set aside until the card has run it, and the list goes on in a fresh one");
        }
        let aside = std::mem::replace(self, fresh);
        ASIDE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((value, aside));
        true
    }

    /// Before its allocator is reset: when its last submission's value is
    /// on the queue and the card has not reached it, waits until it has,
    /// counted and warned of the first time; when that value is published
    /// but not on the queue yet, which this thread may be the one to send,
    /// nothing is waited for, and the reset is told as an error naming the
    /// list, its value, the values sent and finished and `caller`, and
    /// counted.
    fn wait_for_card(&self, caller: &std::panic::Location<'static>) {
        let value = self.sent_under;
        let Some(host) = crate::host::made().filter(|_| value != 0) else {
            return;
        };
        let finished = host.finished();
        if finished >= value {
            return;
        }
        let signalled = crate::host::signalled();
        if value > signalled {
            let count = early_reset(UNSENT);
            if told(count) {
                tracing::error!(target: "d3d12", count, list = self.number, value, signalled, finished, %caller, "a list is reset while its submission waits to be sent: nothing is waited for");
            }
            return;
        }
        if early_reset(WAITED) == 1 {
            tracing::warn!(target: "d3d12", list = self.number, value, finished, %caller, "a list is reset before the card has run its submission: the reset waits for the card");
        }
        if let Ok(event) = crate::residency::Event::new() {
            let _ = host.wait_for(value, &event);
        }
    }

    /// The card address of title `address` in the copy of title memory
    /// holding it, made now if there is none, with the bytes from
    /// `address` to the copy's end; `length` bytes from `address`, or all
    /// to the copy's end for a length of 0, are asked to be brought up to
    /// date at submission. None when no copy holds it or can be made.
    pub fn find(&mut self, host: &Host, address: u64, length: u64) -> Option<(u64, u64)> {
        let copy = self.found.answer(host, address, length)?;
        let gpu = copy.gpu_at(address)?;
        let (start, bytes) = copy.range();
        let rest = (start + bytes).checked_sub(address)?;
        let asked = if length == 0 { rest } else { length.min(rest) };
        refresh_in(
            (
                (&mut self.open_uses, &mut self.asked),
                &mut self.refreshing,
                &mut self.steps,
            ),
            &copy,
            (address, asked),
        );
        Some((gpu, rest))
    }

    /// The card address of title `address` in the copy of title memory
    /// holding it on `host`, with the bytes from there to the copy's end
    /// and those the card may read from there in its shader buffer's
    /// memory, a piece's to its shelf buffer's end, the copy the list keeps
    /// borrowed; nothing asked to be brought up to date. None when no copy
    /// holds it.
    pub fn held_at(&mut self, host: &Host, address: u64) -> Option<(u64, u64, u64)> {
        let copy = self.found.answer(host, address, 1)?;
        let gpu = copy.gpu_at(address)?;
        let (start, bytes) = copy.range();
        Some((
            gpu,
            (start + bytes).checked_sub(address)?,
            copy.shader_buffer().room_from(gpu)?,
        ))
    }

    /// The shader buffer of the copy of title memory holding `address` on
    /// `host`, as a root view over it reads it: the address of its
    /// interface, whether shaders may write it, and the byte of `address`
    /// in it with the bytes from there to the copy's end, all of which are
    /// asked to be brought up to date at submission; the copy the list
    /// keeps borrowed. None when no copy holds it.
    pub fn raw_at(&mut self, host: &Host, address: u64) -> Option<(usize, bool, u64, u64)> {
        let copy = self.found.answer(host, address, 0)?;
        let gpu = copy.gpu_at(address)?;
        let (start, bytes) = copy.range();
        let rest = (start + bytes).checked_sub(address)?;
        refresh_in(
            (
                (&mut self.open_uses, &mut self.asked),
                &mut self.refreshing,
                &mut self.steps,
            ),
            &copy,
            (address, rest),
        );
        let buffer = copy.shader_buffer();
        let offset = gpu.checked_sub(buffer.gpu)? + buffer.at;
        let flags = unsafe { buffer.resource.GetDesc() }.Flags;
        let writable = (flags
            & windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
            .0
            != 0;
        Some((buffer.resource.as_raw().addr(), writable, offset, rest))
    }

    /// The copy of title memory holding `length` bytes from `address` on
    /// `host`, as [`memory::table::find`] gives it, kept for this list's
    /// later binds with `RAVANA_FIND_MEMO=1` while the table's answers
    /// stand.
    pub fn copy_at(
        &mut self,
        host: &Host,
        address: u64,
        length: u64,
    ) -> Option<Arc<memory::copy::Copy>> {
        self.found.find(host, address, length)
    }

    /// What `read` reads of the copy of title memory holding `length` bytes
    /// from `address` on `host`, the copy found as [`HostList::copy_at`]
    /// finds it, borrowed where the list keeps it; nothing asked to be
    /// brought up to date. None when no copy holds them.
    pub fn with_copy<T>(
        &mut self,
        host: &Host,
        (address, length): (u64, u64),
        read: impl FnOnce(&memory::copy::Copy) -> T,
    ) -> Option<T> {
        self.found
            .answer(host, address, length)
            .map(|answer| read(&answer))
    }

    /// The batch of changes this list's binds make to the pick backlog of
    /// the title view heap `heap`, applying the held ones of another heap
    /// first; none for a heap of another kind.
    pub fn backlog_batch(
        &mut self,
        heap: &crate::descriptor::heap::DescriptorHeap,
    ) -> Option<&mut crate::draw::backlog::Batch<'static>> {
        if self.backlog.as_ref().is_none_or(|held| !held.is_for(heap)) {
            self.backlog = None;
            self.backlog = crate::draw::heap_pass::backlog_batch(heap);
        }
        self.backlog
            .as_mut()
            .map(crate::draw::heap_pass::HeldBatch::batch)
    }

    /// Applies the pick backlog changes its binds hold now.
    pub fn apply_backlog(&mut self) {
        if let Some(held) = self.backlog.as_mut() {
            held.batch().flush();
        }
    }

    /// Asks for rectangles of title vertices to be expanded at submission,
    /// after the steps asked before it.
    pub fn defer_expand(&mut self, expansion: crate::draw::primitive::Expansion) {
        self.worked = true;
        self.steps.push(Step::Expand(expansion));
    }

    /// The card address of a copy on 256 bytes, in the list's scratch, of
    /// `length` bytes of title memory at `from`, filled at submission
    /// after the steps asked before it, spec 03's scratch fills: the same
    /// bytes are filled once until the list next writes title memory. Where
    /// a write of the list's own meets them, or a buffer taken as the
    /// card's holds them, a copy the card makes at this place instead, as
    /// `fill_after_write` and `fill_over_take` say. None when no scratch can
    /// be had.
    pub fn fill(&mut self, host: &Host, from: u64, length: u64) -> Option<u64> {
        if let Some(gpu) = self.fill_after_write(host, from, length, length) {
            return Some(gpu);
        }
        if let Some(gpu) = self.fill_over_take(host, from, length, length) {
            return Some(gpu);
        }
        let gpu = self.fill_piece(host, from, length)?;
        if let Some(&into) = self.fills.into.get(&gpu) {
            self.fills.plain.insert(into);
            self.fills.own.filled((from, length), into, self.reading);
        }
        Some(gpu)
    }

    /// [`HostList::fill`] for the table slot at processor handle `slot`,
    /// whose constant view reads `size` bytes of it, of which the title's
    /// view reads `read`: noted, so that the fill may be done on the card
    /// and the slot pointed there. A copy the card makes at this place
    /// where a write of the list's own meets what the title's view reads,
    /// or a buffer taken as the card's holds it.
    pub fn fill_for_slot(
        &mut self,
        host: &Host,
        (from, length): (u64, u64),
        (slot, size, read): (usize, u32, u32),
    ) -> Option<u64> {
        let reads = u64::from(read).min(length);
        if let Some(gpu) = self.fill_after_write(host, from, length, reads) {
            return Some(gpu);
        }
        if let Some(gpu) = self.fill_over_take(host, from, length, reads) {
            return Some(gpu);
        }
        let gpu = self.fill_piece(host, from, length)?;
        if let Some(&into) = self.fills.into.get(&gpu) {
            self.fills.own.filled((from, length), into, self.reading);
            self.fills.slots.entry(into).or_default().push((slot, size));
            self.fills
                .read
                .entry(into)
                .and_modify(|most| *most = (*most).max(reads))
                .or_insert(reads);
        }
        Some(gpu)
    }

    /// The card address of a copy on 256 bytes of `length` bytes of title
    /// memory at `from`, of which what reads it reads `read`, made by the
    /// card at this place, with `RAVANA_FILLS_AFTER_WRITES`, where a write
    /// of the list's own recorded before meets those `read` bytes: out of
    /// the buffer shaders bind of the copy the write went through, as
    /// [`HostList::written_through`] finds it, those bytes asked to be
    /// brought up to date at submission, so the piece holds what the
    /// console's card reads there at this place; the piece made for the
    /// same bytes since the list last wrote them where there is one. None,
    /// the fill left to the submission as before, where no write of its
    /// own meets them, no one copy holds them or no card memory can be
    /// had.
    fn fill_after_write(&mut self, host: &Host, from: u64, length: u64, read: u64) -> Option<u64> {
        let end = from.checked_add(read)?;
        if read == 0 || !super::fills_after::on() || !self.fills.own.written.meets(from, end) {
            return None;
        }
        if let Some(gpu) = self.fills.own.pieces.taken(from, length) {
            return Some(gpu);
        }
        let copy = self.written_through(host, from, end)?;
        let (start, bytes) = copy.range();
        let copied = length.min(start.saturating_add(bytes).saturating_sub(from));
        self.refresh(&copy, from, copied);
        let list = counted(&self.list, &self.uses);
        let gpu = self.fills.own.pieces.copy(
            host,
            list,
            (copy.shader_buffer(), from - start),
            (from, length, copied),
        )?;
        self.worked = true;
        super::fills_after::taken_on_card();
        Some(gpu)
    }

    /// The card address of a copy on 256 bytes of `length` bytes of title
    /// memory at `from`, of which what reads it reads `read`, made by the
    /// card at this place, with `RAVANA_FILLS_OVER_TAKES`, where one buffer
    /// taken as the card's holds those `read` bytes: out of the take's copy
    /// on the card, which is the buffer, so the piece holds what the card
    /// wrote there before this place, in this list, an earlier one of its
    /// submission or an earlier submission, and what the processor's closes
    /// sent up, as the console's card reads it; title memory there holds
    /// none of the card's writes. The piece made for the same bytes since
    /// the list last wrote them where there is one. None, the fill left to
    /// the submission as before, where no one take holds them, its copy
    /// cannot be had or no card memory can be.
    fn fill_over_take(&mut self, host: &Host, from: u64, length: u64, read: u64) -> Option<u64> {
        if read == 0 || !super::fills_after::takes::on() {
            return None;
        }
        let copy = memory::taken::copy_for(host, from, read)?;
        if let Some(gpu) = self.fills.own.pieces.taken(from, length) {
            return Some(gpu);
        }
        let (start, bytes) = copy.range();
        let copied = length.min(start.saturating_add(bytes).saturating_sub(from));
        self.refresh(&copy, from, copied);
        let list = counted(&self.list, &self.uses);
        let gpu = self.fills.own.pieces.copy(
            host,
            list,
            (copy.shader_buffer(), from - start),
            (from, length, copied),
        )?;
        self.keep_alive(copy);
        self.worked = true;
        super::fills_after::takes::copied(self.reading);
        Some(gpu)
    }

    /// The copy of title memory a fill of `[from, to)` after a write of the
    /// list's own is copied out of on `host`, where it holds all those
    /// bytes: the one its shaders' writes declared over them went through,
    /// where they all went through one; where none did, as those into the
    /// fed heap or left on the card are not declared so, the one its binds
    /// find for them. None where declared writes over them went through
    /// another copy or through two.
    fn written_through(
        &mut self,
        host: &Host,
        from: u64,
        to: u64,
    ) -> Option<Arc<memory::copy::Copy>> {
        let holds = |copy: &memory::copy::Copy| {
            let (start, bytes) = copy.range();
            start <= from && to <= start.saturating_add(bytes)
        };
        let mut through = self.declared.iter().filter(|(copy, low, high)| {
            let start = copy.range().0;
            start + low < to && from < start + high
        });
        let Some((first, _, _)) = through.next() else {
            return self
                .found
                .find(host, from, to - from)
                .filter(|copy| holds(copy));
        };
        let one = through.all(|(copy, _, _)| Arc::ptr_eq(copy, first));
        (one && holds(first)).then(|| Arc::clone(first))
    }

    /// The bytes of the piece at processor address `into`, `length` long,
    /// that what reads it reads: with `RAVANA_FILL_TRUE_SIZE=1`, for a piece
    /// only table slots read, the most the title's views of them read, as a
    /// view's bytes past that are only there for the PC's 256; else all of
    /// it.
    pub fn fill_read(&self, into: usize, length: u64) -> u64 {
        if !super::card_steps::true_size() || self.fills.plain.contains(&into) {
            return length;
        }
        self.fills
            .read
            .get(&into)
            .map_or(length, |&read| read.min(length))
    }

    /// The card address of the piece `length` bytes of title memory at
    /// `from` are filled into: the one filled already, or a new one with
    /// its fill step.
    fn fill_piece(&mut self, host: &Host, from: u64, length: u64) -> Option<u64> {
        if let Some(gpu) = self.scratch.filled(from, length) {
            return Some(gpu);
        }
        let piece = self.scratch.take(host, length)?;
        self.worked = true;
        self.steps.push(Step::Fill {
            from,
            into: piece.cpu,
            length,
        });
        self.scratch.note_fill(from, length, piece.gpu);
        self.fills.into.insert(piece.gpu, piece.cpu);
        Some(piece.gpu)
    }

    /// The table slots that alone read the piece at processor address
    /// `into`, each as its processor handle with its constant view's
    /// bytes; none when something else reads it too, or no slot does.
    pub fn slots_of(&self, into: usize) -> Option<&[(usize, u32)]> {
        if self.fills.plain.contains(&into) {
            return None;
        }
        self.fills.slots.get(&into).map(Vec::as_slice)
    }

    /// Its fills whose pieces' title bytes `[from, from + length)` meet
    /// what `reach` says, those done on the card at this submission left
    /// out, as the plan of fills copied in front of it takes them,
    /// [`super::fills_after::behind`]: what reads a fill reads no more than
    /// its piece, so the bytes it reads are worked out only for these.
    pub fn behind_fills<'a>(
        &'a self,
        reach: impl Fn(u64, u64) -> bool + 'a,
    ) -> impl Iterator<Item = super::fills_after::behind::Fill> + 'a {
        self.steps.iter().filter_map(move |step| match step {
            Step::Fill { from, into, length }
                if reach(*from, from.saturating_add(*length))
                    && !self.fills.card.contains(into) =>
            {
                Some(super::fills_after::behind::Fill {
                    from: *from,
                    read: self.fill_read(*into, *length),
                    length: *length,
                    into: *into,
                })
            }
            _ => None,
        })
    }

    /// What it knows of its fills against its own writes.
    pub fn own_fills(&self) -> &super::fills_after::Own {
        &self.fills.own
    }

    /// The buffer the piece at processor address `into` of its scratch lies
    /// in, with the piece's offset there, where the card may write it.
    pub fn fill_holder(&self, into: usize) -> Option<(memory::factory::Buffer, u64)> {
        self.scratch.holder(into)
    }

    /// Notes that the fill into the piece at processor address `into` is
    /// copied on the card in front of it at this submission, behind what
    /// wrote its bytes: the steps on the card leave it.
    pub fn copy_behind(&mut self, into: usize) {
        self.fills.own.behind.insert(into);
    }

    /// Whether the fill into the piece at processor address `into` is
    /// copied on the card in front of it at this submission.
    pub fn copied_behind(&self, into: usize) -> bool {
        self.fills.own.behind.contains(&into)
    }

    /// Notes that the fill into the piece at processor address `into` is
    /// done on the card at this submission: the processor leaves it.
    pub fn fill_on_card(&mut self, into: usize) {
        self.fills.card.insert(into);
    }

    /// Whether the fill into the piece at processor address `into` is done
    /// on the card at this submission.
    pub fn filled_on_card(&self, into: usize) -> bool {
        self.fills.card.contains(&into)
    }

    /// Notes that the title copy at place `step` among its steps is done on
    /// the card at this submission: the processor leaves it.
    pub fn copy_on_card(&mut self, step: usize) {
        self.fills.copies.insert(step);
    }

    /// Whether the title copy at place `step` among its steps is done on
    /// the card at this submission.
    pub fn copied_on_card(&self, step: usize) -> bool {
        self.fills.copies.contains(&step)
    }

    /// Asks for `length` bytes of title memory to be copied from `from` to
    /// `to` at submission, before the list runs, spec 03 3.6: done by the
    /// processor where the console's card would copy them, after the
    /// refreshes asked before it and before those asked after, which take
    /// what it wrote. Nothing for no bytes.
    pub fn defer_copy(&mut self, to: u64, from: u64, length: u64) {
        if length == 0 {
            return;
        }
        self.refreshing.clear();
        self.declaring.clear();
        self.scratch.forget_fills();
        self.fills.own.pieces.forget();
        self.steps.push(Step::Copy { to, from, length });
    }

    /// Adds `placed`, a title copy recorded on the card at this place, to
    /// what the list asks of title memory at submission, spec 04 3.4 step
    /// 10: title memory counts as written here, so the refreshes,
    /// declarations and fills asked after it are asked again.
    pub fn place(&mut self, placed: super::placed::Placed) {
        self.worked = true;
        self.refreshing.clear();
        self.declaring.clear();
        self.scratch.forget_fills();
        self.steps.push(Step::Placed(placed));
    }

    /// Asks for `upload` to be decided at submission and, when due,
    /// recorded in the list's lead-in; one for each copy, its asks joined
    /// as [`Upload::join`] joins them.
    pub fn ask_upload(&mut self, upload: Upload) {
        let serial = upload.copy.serial();
        if let Some(known) = self
            .upload_places
            .get(&serial)
            .and_then(|&place| self.uploads.get_mut(place))
        {
            known.join(&upload);
            return;
        }
        self.upload_places.insert(serial, self.uploads.len());
        self.uploads.push(upload);
    }

    /// The uploads it asked for.
    pub fn uploads(&self) -> &[Upload] {
        &self.uploads
    }

    /// What it asks of title memory at submission, in order.
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// Does at submission, before the list runs, what it asked of title
    /// memory, in order, as [`super::pending::prepare`] does for a
    /// submission of this list alone. The bytes refreshed and the bytes
    /// copied.
    pub fn prepare(&self) -> (u64, u64) {
        super::pending::prepare(&[self])
    }

    /// Gives back every scratch slot the list took, in one step a heap.
    fn give_back_slots(&mut self) {
        let mut returns = SlotReturns::default();
        self.hand_back_slots(&mut returns);
        returns.give_back();
    }

    /// Hands every scratch slot the list took to `returns`, which gives
    /// them back with the slots of other lists in one step a heap, and ends
    /// its places in the orders of lists, as the card has run it: the
    /// staged views that ended while it was live and waited for it alone go
    /// back, and the address map's values and the image handles retired
    /// while it was live wait for it no more.
    pub fn hand_back_slots(&mut self, returns: &mut SlotReturns) {
        self.end_places();
        for taken in self.slots.drain(..) {
            returns.add(taken);
        }
    }

    /// Ends its places in the orders of lists: the staged regions', the
    /// address map's and the image handles'.
    fn end_places(&mut self) {
        self.live.end();
        self.address.end();
        self.handles.end();
    }

    /// Lets go, once the card has run it, of its scratch slots alone, spec
    /// 05 3.25.3, given back in one step a heap: the tables and one-view
    /// tables made in them are forgotten, and what their views keep alive
    /// let go of, at its reset, off the thread that gives slots back, as
    /// nothing is recorded into it before then.
    pub fn let_slots_go(&mut self) {
        self.give_back_slots();
    }

    /// Keeps the pooled upload buffer `buffer`, which a recorded command
    /// reads, until the list is next reset or let go, when it goes back to
    /// the pool.
    pub fn hold_pooled(&mut self, buffer: memory::factory::Buffer) {
        self.hold_until_reset(buffer, memory::factory::give_back);
    }

    /// Keeps `buffer`, which a recorded command reads, until the list is
    /// next reset or let go, when `back` takes it back to its pool.
    pub fn hold_until_reset(
        &mut self,
        buffer: memory::factory::Buffer,
        back: fn(memory::factory::Buffer),
    ) {
        self.worked = true;
        self.pooled.push((buffer, back));
    }

    /// Gives every pooled buffer back to its pool.
    fn give_back_pooled(&mut self) {
        for (buffer, back) in self.pooled.drain(..) {
            back(buffer);
        }
    }

    /// Keeps `buffer`, which a recorded command reads, until the list is
    /// next reset, when its commands have run.
    pub fn hold(&mut self, buffer: memory::factory::Buffer) {
        self.worked = true;
        self.held.push(buffer);
    }

    /// Keeps `kept`, which a recorded command reads or writes, until the
    /// list is next reset or let go, when its commands have run.
    pub fn keep_alive(&mut self, kept: Arc<dyn std::any::Any + Send + Sync>) {
        self.worked = true;
        self.alive.push(kept);
    }

    /// Whether anything that does work was recorded since it was opened.
    pub fn worked(&self) -> bool {
        self.worked
    }

    /// Notes that a command doing work was recorded, a draw or a
    /// dispatch, so a wait recorded after it cuts the list there.
    pub fn note_work(&mut self) {
        self.worked = true;
    }

    /// Notes that a call of the title's doing work, a draw, dispatch or
    /// indirect execution, was just recorded into it: a texture moved at a
    /// use of Ravana's before the title's next barrier is recorded moves
    /// late, among work.
    pub fn recorded_work(&self) {
        self.uses
            .worked_since_barrier
            .store(true, Ordering::Relaxed);
    }

    /// Notes that a barrier of the title's was just recorded into it: a
    /// texture moved before the title's next work moves right behind it.
    pub fn recorded_title_barrier(&self) {
        self.uses
            .worked_since_barrier
            .store(false, Ordering::Relaxed);
    }

    /// Whether a call of the title's doing work was recorded into it since
    /// a barrier of the title's last was.
    pub fn worked_since_barrier(&self) -> bool {
        self.uses.worked_since_barrier()
    }

    /// Notes whether the textures it moves from now on are moved for a
    /// call of the title's barriers, `moving`, or at Ravana's uses.
    pub fn title_moves(&mut self, moving: bool) {
        self.moved.for_title = moving;
    }

    /// The textures it moved by legacy barriers since it was opened, in
    /// the order of [`crate::list::barrier::scopes::MOVE_KINDS`].
    #[cfg(test)]
    pub(crate) const fn moved(&self) -> [u64; crate::list::barrier::scopes::MOVE_KINDS] {
        self.moved.counts()
    }

    /// Notes that frame generation took upscaling `number`'s inputs from
    /// this list, for the present after its submission; the newest kept.
    pub fn mark_upscale(&mut self, number: u64) {
        self.upscale = Some(number);
    }

    /// The upscaling frame generation noted from this list, if any.
    pub fn upscale(&self) -> Option<u64> {
        self.upscale
    }

    /// Notes that frame generation copied the frame without the game's
    /// interface in this list, copy `number`, for the present after its
    /// submission.
    pub fn mark_hudless(&mut self, number: u64) {
        self.hudless = Some(number);
    }

    /// The copy of the frame without the interface taken in this list, if
    /// any.
    pub fn hudless(&self) -> Option<u64> {
        self.hudless
    }

    /// Leaves the list open and empty for the title's next reset, or with
    /// `RAVANA_FRESH_OPEN=0` closes it at once for that reset to undo.
    ///
    /// # Errors
    ///
    /// As [`HostList::close`].
    pub fn leave_open(&mut self) -> Result<(), GraphicsError> {
        if FRESH_OPEN.on() {
            self.left_open = (self.title_calls + 1, self.epoch + 1);
            return Ok(());
        }
        self.close()
    }

    /// Whether it is left open for the title's next reset.
    pub fn is_left_open(&self) -> bool {
        self.left_open != (0, 0)
    }

    /// Closes it as it is taken for a submission as `what`, when it is
    /// open: left open for the title's next reset with nothing recorded
    /// since, or else still recorded, the title's close not come, whose
    /// call the queue would drop, told as an error naming the list and
    /// `what` it is, and counted.
    ///
    /// # Errors
    ///
    /// As [`HostList::close`].
    pub fn close_for_submission(&mut self, what: &str) -> Result<(), GraphicsError> {
        if !self.open {
            return Ok(());
        }
        if !self.is_left_open() {
            let count = early_reset(UNFINISHED);
            if told(count) {
                tracing::error!(target: "d3d12", count, list = self.number, what, calls = self.title_calls, "a list is taken for a submission while it is still recorded: it is closed first");
            }
        }
        self.close()
    }

    /// Its clamps and scratch apart, with what stamps the card's clock for a
    /// clamp on `host` as its pass records, with `RAVANA_CARD_TIMES=1`, so an
    /// execution joining an open pass, which records nothing, takes no stamp;
    /// the stamp does nothing without.
    pub fn clamp_parts<'a>(
        &'a mut self,
        host: &'a Host,
    ) -> (
        &'a mut crate::draw::clamp::ListIndirect,
        &'a mut crate::draw::scratch::Scratch,
        impl FnMut() + 'a,
    ) {
        let (list, uses, stamps) = (&self.list, &self.uses, &mut self.card_times);
        let stamp = move || {
            if crate::output::card_times::on() {
                crate::output::card_times::work(
                    host,
                    counted(list, uses),
                    stamps,
                    crate::output::card_times::Program::Own(crate::draw::clamp::STAMPED),
                );
            }
        };
        (&mut self.indirect, &mut self.scratch, stamp)
    }

    /// Before a piece of work of `program` recorded into it on `host`: the
    /// card's clock stamped when the program changes, with
    /// `RAVANA_CARD_TIMES=1`; nothing, the list untouched, without.
    pub fn time_work(&mut self, host: &Host, program: crate::output::card_times::Program) {
        if !crate::output::card_times::on() {
            return;
        }
        crate::output::card_times::work(
            host,
            counted(&self.list, &self.uses),
            &mut self.card_times,
            program,
        );
    }

    /// Before a clear or copy of the title's recorded into it: the card's
    /// clock stamped for `name`, [`crate::output::card_times::TITLE_CLEARS`]
    /// or [`crate::output::card_times::TITLE_COPIES`], with
    /// `RAVANA_CARD_TIMES=1`, so the title's barriers before it end there;
    /// nothing, the list untouched, without.
    pub fn time_title(&mut self, name: &'static str) {
        if crate::output::card_times::on()
            && let Some(host) = crate::host::made()
        {
            self.time_work(host, crate::output::card_times::Program::Own(name));
        }
    }

    /// Before a barrier of the title's recorded into it on `host`: the
    /// card's clock stamped, with `RAVANA_CARD_TIMES=1`, as the barriers
    /// before the list's first work or those between work; nothing, the
    /// list untouched, without.
    pub fn time_barrier(&mut self, host: &Host) {
        if !crate::output::card_times::on() {
            return;
        }
        crate::output::card_times::barrier(
            host,
            counted(&self.list, &self.uses),
            &mut self.card_times,
        );
    }

    /// Closes the list, the scratch slots of its last block its commands
    /// did not read given back, as nothing records into it again before
    /// its reset.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when a command recorded into it was invalid.
    pub fn close(&mut self) -> Result<(), GraphicsError> {
        self.hand_back();
        self.backlog = None;
        self.planes_given_back();
        self.left_open = (0, 0);
        self.indirect.close(set_on(&self.list, &self.uses));
        crate::output::card_times::close(set_on(&self.list, &self.uses), &mut self.card_times);
        if let Some(last) = self.slots.last_mut() {
            last.trim();
        }
        self.fixed.tally();
        self.binds.tally();
        crate::list::barrier::scopes::moved(std::mem::take(&mut self.moved).counts());
        self.open = false;
        check("Close", unsafe { self.list.Close() })
    }

    /// Resets the list once its last submission has finished, or, while
    /// that submission waits to be sent, sets it aside whole and goes on in
    /// a fresh one, as `set_aside` says: nothing is
    /// done in the driver when it was left open and nothing was recorded
    /// since, no buffer held among it, its stamps of the card's clock kept,
    /// as the start recorded at its last reset names their query heap and
    /// runs with the list; a list still open, left so or reset again by the
    /// title without a close between, is closed first. The buffers it held
    /// go, its clamps' given back for the next list that clamps once the
    /// card has run it (`crate::draw::clamp::spare`), and the stamps of the
    /// run it reset are counted and their heap
    /// kept for the lists to come.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the driver refuses.
    #[track_caller]
    pub fn reset(&mut self) -> Result<(), GraphicsError> {
        let caller = std::panic::Location::caller();
        if self.set_aside(caller) {
            return Ok(());
        }
        self.wait_for_card(caller);
        if self.ran_on_card() {
            self.indirect.give_back();
        }
        self.sent_under = 0;
        self.put = 0;
        self.after = 0;
        self.textures_read = TexturesRead::default();
        let marks = std::mem::take(&mut self.left_open);
        let untouched = marks != (0, 0)
            && marks == (self.title_calls + 1, self.epoch + 1)
            && self.held.is_empty()
            && self.states.is_empty()
            && self.slots.is_empty()
            && self.steps.is_empty()
            && self.coming.is_empty()
            && self.declared.is_empty()
            && self.read_back.is_empty()
            && self.uploads.is_empty()
            && self.kept.is_empty()
            && self.alive.is_empty()
            && self.pooled.is_empty();
        self.epoch = EPOCHS.fetch_add(1, Ordering::Relaxed);
        if crate::removal::marked() {
            crate::draw::trail::forget(self.number);
        }
        self.deferred.clear();
        self.raced.clear();
        self.held.clear();
        self.filled.clear();
        self.alias_fills.clear();
        self.scratch.reset();
        self.tables.reset();
        self.end_places();
        self.listed.reset();
        self.seen.clear();
        self.found.clear();
        self.readied.clear();
        self.moves = self.moves.wrapping_add(1);
        self.copy_read = None;
        self.asked = Asked::default();
        self.states.clear();
        self.state_places.clear();
        self.steps.clear();
        self.refreshing.clear();
        self.declared.clear();
        self.declaring.clear();
        self.read_back.clear();
        self.open_uses.clear();
        self.opened_seen = 0;
        self.coming.clear();
        self.uploads.clear();
        self.upload_places.clear();
        self.kept.clear();
        self.alive.clear();
        self.fills = FillUses::default();
        self.twins.clear();
        self.one_views.clear();
        self.targets = crate::draw::targets::TargetStates::default();
        self.forget_laid();
        self.pass_left = false;
        self.fixed = crate::list::record::Fixed::default();
        self.binds = crate::draw::sent::Sent::default();
        self.structures = crate::structures::book::Pending::default();
        self.structure_work = (0, false);
        self.give_back_pooled();
        self.give_back_slots();
        self.shown.clear();
        self.worked = false;
        self.uses.clear();
        self.upscale = None;
        self.hudless = None;
        if untouched {
            self.left_open = (0, 0);
            return Ok(());
        }
        if let Some(stamps) = self.card_times.take() {
            crate::output::card_times::landed(stamps);
        }
        if self.open {
            self.close()?;
        }
        check("Reset", unsafe { self.allocator.Reset() })?;
        check("Reset", unsafe { self.list.Reset(&self.allocator, None) })?;
        self.open = true;
        if crate::output::card_times::on()
            && let Some(host) = crate::host::made()
        {
            crate::output::card_times::begun(
                host,
                counted(&self.list, &self.uses),
                &mut self.card_times,
            );
        }
        Ok(())
    }

    /// The list, to record into, the use counted as work.
    pub fn list(&self) -> &ID3D12GraphicsCommandList {
        counted(&self.list, &self.uses)
    }

    /// The list, to record barriers into and nothing else: the use counted
    /// as [`HostList::list`] counts one, but a texture moved after them
    /// still joins the move before them, as the card takes moves with only
    /// barriers between them at one point, `ravana-bench draws` cases H3
    /// and H3g.
    pub fn barrier_list(&self) -> &ID3D12GraphicsCommandList {
        barriers_on(&self.list, &self.uses)
    }

    /// The list, to set state on and nothing else: descriptor heaps, root
    /// signature, pipeline, root arguments, buffer views, topology,
    /// viewports, scissors, blend factor, stencil reference and targets.
    /// The use is counted, not as work: a list given nothing else does
    /// nothing on the card. Held title barriers stay held with
    /// `RAVANA_BARRIERS_PAST_STATE` on, as these calls read and write no
    /// memory: the title's root views and tables are volatile, so their
    /// data is read when the work runs. With it off they are recorded
    /// here. Held barriers that meet a state call are counted once.
    pub fn state_list(&self) -> &ID3D12GraphicsCommandList {
        if !self.uses.holding.load(Ordering::Relaxed) {
            return set_on(&self.list, &self.uses);
        }
        if !self.uses.passed_state.load(Ordering::Relaxed) {
            self.uses.passed_state.store(true, Ordering::Relaxed);
            counts::count(Counted::AfterState, 1);
        }
        if !PAST_STATE.on() {
            return set_on(&self.list, &self.uses);
        }
        let recorded = &self.uses.recorded;
        recorded.store(recorded.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
        &self.list
    }

    /// The list, to record a call of the title's into right after its
    /// bind: the use counted as work, and not among the other recordings
    /// that forget the bind state it was given.
    pub fn call_list(&self) -> &ID3D12GraphicsCommandList {
        self.uses.work.store(true, Ordering::Relaxed);
        self.uses.worked();
        set_on(&self.list, &self.uses)
    }

    /// How many times anything but a call of the title's, its bind and
    /// state took the list to record into: a bind forgets what the list
    /// was given when the count moved, [`crate::draw::sent`].
    pub fn touched(&self) -> u64 {
        self.uses.touched.load(Ordering::Relaxed)
    }

    /// Counts a recording of Ravana's own that may set state, made through
    /// the list as [`HostList::call_list`] gave it, as [`HostList::list`]
    /// counts one: the next bind forgets what the list was given.
    pub fn touch(&self) {
        counted(&self.list, &self.uses);
    }

    /// Takes the scopes `kept` of a call of the title's global barriers:
    /// with `RAVANA_MERGE_BARRIERS` on, held back until anything else is
    /// recorded into the list, state calls aside with
    /// `RAVANA_BARRIERS_PAST_STATE` on, a call coming while scopes are held
    /// merged into them, [`crate::list::barrier::scopes::merged`], so calls
    /// back to back go to the card as one; recorded at once with it off.
    /// Whether the call was merged.
    pub fn title_barrier(&mut self, kept: &[Scope]) -> bool {
        if kept.is_empty() {
            return false;
        }
        self.uses.work.store(true, Ordering::Relaxed);
        if !MERGE_BARRIERS.on() {
            let list = barriers_on(&self.list, &self.uses);
            if let Ok(newer) = list.cast::<ID3D12GraphicsCommandList7>() {
                crate::list::barrier::scopes::record(&newer, kept);
            }
            self.recorded_title_barrier();
            return false;
        }
        let holding = self.uses.holding.load(Ordering::Relaxed);
        let held = self
            .uses
            .held
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if holding {
            *held = crate::list::barrier::scopes::merged(held, kept);
            crate::list::barrier::scopes::merged_call();
            if self.uses.passed_state.load(Ordering::Relaxed) {
                counts::count(Counted::PastState, 1);
            }
            return true;
        }
        held.clear();
        held.extend_from_slice(kept);
        self.uses.holding.store(true, Ordering::Relaxed);
        self.uses.passed_state.store(false, Ordering::Relaxed);
        false
    }

    /// Whether scopes of the title's barriers are held back, so a call of
    /// global barriers coming now is merged into them.
    pub fn holds_barriers(&self) -> bool {
        self.uses.holding.load(Ordering::Relaxed)
    }

    /// Whether anything but state was recorded into it since it was opened.
    pub fn card_work(&self) -> bool {
        self.uses.work.load(Ordering::Relaxed)
    }

    /// The list, to set a marker on and nothing else: not counted as a
    /// recording, as a marker changes nothing the card runs, so executions
    /// marked one after another may still run together.
    pub const fn marker_list(&self) -> &ID3D12GraphicsCommandList {
        &self.list
    }

    /// How many times anything took the list to record into so far: the
    /// same count twice means nothing was recorded between.
    pub fn recorded(&self) -> u64 {
        self.uses.recorded.load(Ordering::Relaxed)
    }

    /// Notes the game's queue at `queue` as the one it is sent on, for its
    /// stamps of the card's clock.
    pub fn sent_on(&mut self, queue: usize) {
        crate::output::card_times::queued(&mut self.card_times, queue);
    }

    /// The game's queue it was noted as sent on, 0 for none.
    pub fn sent_queue(&self) -> usize {
        crate::output::card_times::queue_of(self.card_times.as_ref())
    }

    /// Notes the host queue `which` as the one its run goes to, for its
    /// stamps of the card's clock.
    pub fn placed_on(&mut self, which: crate::host::HostQueue) {
        crate::output::card_times::placed(&mut self.card_times, which);
    }

    /// The host queue its run was noted as going to, the main one for none.
    pub fn placed_queue(&self) -> crate::host::HostQueue {
        crate::output::card_times::host_of(self.card_times.as_ref())
    }

    /// Its number, which its name for the removal records holds.
    pub const fn number(&self) -> u64 {
        self.number
    }

    /// Its recording's number among every list's: the epoch it was given
    /// when made or last reset, which no other recording shares.
    pub const fn recording(&self) -> u64 {
        self.epoch
    }

    /// What its work did to the book of ray-tracing structures and has not
    /// been sent yet.
    pub(crate) const fn structures(&self) -> &crate::structures::book::Pending {
        &self.structures
    }

    /// What its work did to the book of ray-tracing structures, to add to
    /// or to send.
    pub(crate) const fn structures_mut(&mut self) -> &mut crate::structures::book::Pending {
        &mut self.structures
    }

    /// The card's nanoseconds its ray-tracing structure work is estimated
    /// to take, and whether one item of it is estimated past what goes to
    /// the card only alone.
    pub const fn structure_work(&self) -> (u64, bool) {
        self.structure_work
    }

    /// Counts `nanos` more of estimated structure work in it, `alone` when
    /// that work holds an item that goes to the card only alone.
    pub(crate) const fn add_structure_work(&mut self, nanos: u64, alone: bool) {
        self.structure_work = (
            self.structure_work.0.saturating_add(nanos),
            self.structure_work.1 || alone,
        );
    }

    /// Gives it `nanos` of estimated structure work, `alone` or not, as if
    /// recorded, for the tests.
    #[cfg(test)]
    pub(crate) const fn set_structure_work(&mut self, nanos: u64, alone: bool) {
        self.structure_work = (nanos, alone);
    }

    /// The list's newest interface, when the driver has it, the use
    /// counted as the list's, as work.
    pub fn newest(&self) -> Option<&ID3D12GraphicsCommandList6> {
        counted(&self.list, &self.uses);
        self.newest.as_ref()
    }

    /// The list's newest interface, when the driver has it, to set state on
    /// and nothing else, as [`HostList::state_list`].
    pub fn state_newest(&self) -> Option<&ID3D12GraphicsCommandList6> {
        set_on(&self.list, &self.uses);
        self.newest.as_ref()
    }

    /// Takes the indirect budget's words its last run left, as it is
    /// submitted again.
    pub fn submitting(&self) -> [u32; crate::draw::clamp::BUDGET_LENGTH] {
        self.indirect.submitting()
    }

    /// The list as the queue takes it.
    pub fn command_list(&self) -> Option<ID3D12CommandList> {
        self.list.cast().ok()
    }

    /// Does the writes deferred until it had run, in order, and notes the
    /// copies its own commands filled on the card as on the card.
    pub fn finish(&self) {
        for write in &self.deferred {
            unsafe { values::write(write.address, write.bytes, write.written) };
        }
        if !self.filled.is_empty() {
            let finished = crate::host::made().map_or(1, Host::finished);
            for copy in &self.filled {
                copy.note_uploaded(finished);
            }
        }
    }

    /// Whether it filled the placed copy of serial `placed` from `writer`
    /// and gave the card nothing to write `writer` since, so what it filled
    /// there still holds.
    pub fn alias_filled(&self, placed: u64, writer: &Arc<PcTexture>) -> bool {
        self.alias_fills
            .iter()
            .any(|fill| fill.placed == placed && !fill.written && Arc::ptr_eq(&fill.writer, writer))
    }

    /// Notes that it filled the placed copy of serial `placed` from
    /// `writer`, as a move: the views it made readable before are made
    /// readable again, so a write of `writer` after the fill is seen.
    pub fn note_alias_fill(&mut self, placed: u64, writer: &Arc<PcTexture>) {
        let fill = AliasFill {
            placed,
            writer: Arc::clone(writer),
            written: false,
        };
        match self
            .alias_fills
            .iter_mut()
            .find(|known| known.placed == placed)
        {
            Some(known) => *known = fill,
            None => self.alias_fills.push(fill),
        }
        self.moves = self.moves.wrapping_add(1);
    }

    /// Notes that it gives the card `copy` to write: the alias fills it
    /// made from `copy` no longer hold, and their placed copies are filled
    /// again at their next read, the views made readable before made
    /// readable again for it.
    fn wrote(&mut self, copy: &PcTexture) {
        let mut stale = false;
        for fill in &mut self.alias_fills {
            if !fill.written && std::ptr::eq(Arc::as_ptr(&fill.writer), copy) {
                fill.written = true;
                stale = true;
            }
        }
        if stale {
            self.moves = self.moves.wrapping_add(1);
        }
    }

    /// Notes a draw bound on it: the writers of the alias fills it made
    /// that the draw renders to, as render targets or the depth target
    /// written, are written by it.
    pub fn drawn(&mut self) {
        let mut stale = false;
        for fill in &mut self.alias_fills {
            if !fill.written && self.targets.renders_to(&fill.writer) {
                fill.written = true;
                stale = true;
            }
        }
        if stale {
            self.moves = self.moves.wrapping_add(1);
        }
    }

    /// Notes `copy`, a title texture's copy, filled on the card by its own
    /// commands: once it has run every list after it finds the copy's
    /// picture there, and the slots waiting for it are made.
    pub fn fills(&mut self, copy: &Arc<PcTexture>) {
        if !self.filled.iter().any(|known| Arc::ptr_eq(known, copy)) {
            self.filled.push(Arc::clone(copy));
        }
    }

    /// Gives the list back to the pool once it has run, reset; dropped
    /// when the pool is full or off (`RAVANA_LIST_POOL=0`) or the reset
    /// fails.
    #[track_caller]
    pub fn recycle(mut self) {
        if !LIST_POOL.on() || self.reset().is_err() {
            return;
        }
        let mut idle = IDLE.lock().unwrap_or_else(PoisonError::into_inner);
        if idle.len() < MOST_KEPT {
            idle.push(self);
        }
    }
}

/// Recycles, on `host`, the lists set aside whose submission the card has
/// run, each reset then as any list that has run is.
fn recycle_set_aside(host: &Host) {
    let ready: Vec<HostList> = {
        let mut aside = ASIDE.lock().unwrap_or_else(PoisonError::into_inner);
        if aside.is_empty() {
            return;
        }
        let finished = host.finished();
        let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut *aside)
            .into_iter()
            .partition(|&(value, _)| value <= finished);
        *aside = waiting;
        ready.into_iter().map(|(_, list)| list).collect()
    };
    for list in ready {
        list.recycle();
    }
}

/// The lists set aside whose submission the card has not run yet.
#[cfg(test)]
pub(crate) fn set_aside_count() -> usize {
    ASIDE.lock().unwrap_or_else(PoisonError::into_inner).len()
}

/// The textures a copy between the sides of the depth copy `depth` reads
/// and writes, the twins written when `into_twins`: the depth copy, and
/// its colour twin or its stencil plane's twin with its depth plane's twin
/// where a copy moves that plane.
fn sides(depth: &Arc<PcTexture>, into_twins: bool) -> (Vec<Arc<PcTexture>>, Vec<Arc<PcTexture>>) {
    let mut twins: Vec<Arc<PcTexture>> = depth.twin().cloned().into_iter().collect();
    if plane_copies(depth) {
        twins.extend(depth.plane().cloned());
    }
    let own = vec![Arc::clone(depth)];
    if into_twins {
        (own, twins)
    } else {
        (twins, own)
    }
}

/// Records on `list` the copies [`HostList::bring`] names between the
/// sides of the depth copy `depth`, the textures in their copy states;
/// whether a 24-bit depth plane given back is left for the pass.
fn record_copies(
    list: &ID3D12GraphicsCommandList,
    depth: &Arc<PcTexture>,
    into_twins: bool,
) -> bool {
    let Some(twin) = depth.twin() else {
        return false;
    };
    let Some(through) = depth.through() else {
        let (from, to) = if into_twins {
            (depth.texture(), twin.texture())
        } else {
            (twin.texture(), depth.texture())
        };
        unsafe { list.CopyResource(to, from) };
        return false;
    };
    let Some(host) = crate::host::made() else {
        return false;
    };
    let stencil = (depth.texture(), twin.texture(), &through.resource);
    super::twins::copy_stencil(host.device(), list, stencil, into_twins);
    match depth.plane() {
        Some(plane) if plane_copies(depth) => {
            super::twins::copy_plane(list, (depth.texture(), plane.texture()), into_twins);
            false
        }
        Some(_) => !into_twins,
        None => false,
    }
}

/// Whether the title's back-to-back calls of global barriers go to the
/// card as one: `RAVANA_MERGE_BARRIERS`, on unless 0.
static MERGE_BARRIERS: Flag = Flag::new("RAVANA_MERGE_BARRIERS", Rule::OnUnlessZero);

/// Whether held title barriers stay held across state calls, so a call of
/// global barriers after them still merges: `RAVANA_BARRIERS_PAST_STATE`,
/// on unless 0.
static PAST_STATE: Flag = Flag::new("RAVANA_BARRIERS_PAST_STATE", Rule::OnUnlessZero);

/// What a list's recording is counted by: one writer at a time holds the
/// list, so its counts are loaded and stored with no locked instruction.
#[derive(Debug, Default)]
struct Uses {
    /// How many times anything took the list to record into, so a run of
    /// indirect executions recorded at its first sees whether anything was
    /// recorded since, `crate::draw::runs`.
    recorded: AtomicU64,
    /// Whether anything but state was recorded into it since it was opened:
    /// one that recorded nothing else does nothing on the card and stays
    /// out of its submission's queue call, `RAVANA_STATE_LISTS_OUT`.
    work: AtomicBool,
    /// How many times anything took it to record work into but a call of
    /// the title's.
    touched: AtomicU64,
    /// The scopes of the title's global barriers held back until anything
    /// else is recorded, `RAVANA_MERGE_BARRIERS`.
    held: Mutex<Vec<Scope>>,
    /// Whether any scopes are held.
    holding: AtomicBool,
    /// Whether a state call came while the scopes held now were held.
    passed_state: AtomicBool,
    /// Whether a call of the title's doing work was recorded into it since
    /// a barrier of the title's last was.
    worked_since_barrier: AtomicBool,
    /// How many times the list was taken to record work into: Ravana's own
    /// recordings and the title's calls, not state calls, the bind's among
    /// them, nor barriers taken through [`HostList::barrier_list`] or the
    /// title's held barriers put on the list.
    work_taken: AtomicU64,
    /// One more than [`Uses::work_taken`] right after the list's last move
    /// of a texture by a legacy barrier, 0 before any: a move finding it so
    /// follows that one with nothing but state calls and barriers recorded
    /// between, so the card takes both moves at one point, as
    /// `ravana-bench draws` cases H3s and H3g find it does.
    moved_at: AtomicU64,
}

impl Uses {
    /// Starts again with no work and nothing held, as the list is reset.
    fn clear(&mut self) {
        self.work.store(false, Ordering::Relaxed);
        self.held
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.holding.store(false, Ordering::Relaxed);
        self.passed_state.store(false, Ordering::Relaxed);
        self.worked_since_barrier.store(false, Ordering::Relaxed);
        self.moved_at.store(0, Ordering::Relaxed);
    }

    /// Whether a call of the title's doing work was recorded since a
    /// barrier of the title's last was.
    fn worked_since_barrier(&self) -> bool {
        self.worked_since_barrier.load(Ordering::Relaxed)
    }

    /// Whether a move recorded now would follow the last one with nothing
    /// but state calls and barriers recorded between, at the same point on
    /// the card.
    fn joins_last_move(&self) -> bool {
        self.moved_at.load(Ordering::Relaxed)
            == self.work_taken.load(Ordering::Relaxed).wrapping_add(1)
    }

    /// Notes that a move was just recorded.
    fn moved(&self) {
        self.moved_at.store(
            self.work_taken.load(Ordering::Relaxed).wrapping_add(1),
            Ordering::Relaxed,
        );
    }

    /// Counts a use of the list to record work into: anything but state
    /// and barriers.
    fn worked(&self) {
        self.work_taken.store(
            self.work_taken.load(Ordering::Relaxed).wrapping_add(1),
            Ordering::Relaxed,
        );
    }
}

/// The textures a list moved by legacy barriers since it was opened.
#[derive(Debug, Default)]
struct Moved {
    /// Whether the textures moved now are moved for a call of the title's
    /// barriers, the title's own transitions, rather than at a use of
    /// Ravana's.
    for_title: bool,
    /// Every move.
    all: u64,
    /// Those for a call of the title's barriers, its own transitions.
    title: u64,
    /// Those at a use of Ravana's after work of the title's recorded since
    /// the title's last barrier was.
    late: u64,
    /// Those following the move before them with nothing but state calls
    /// and barriers recorded between, which the card takes at that move's
    /// point.
    joins: u64,
}

impl Moved {
    /// Counts a move: for the title's own transitions as [`Moved::for_title`]
    /// says; else at a use of Ravana's, late among work when `late`; and
    /// at the point of the move before it when `joins`.
    fn count(&mut self, late: bool, joins: bool) {
        self.all += 1;
        self.title += u64::from(self.for_title);
        self.late += u64::from(late && !self.for_title);
        self.joins += u64::from(joins);
    }

    /// The counts in the order of
    /// [`crate::list::barrier::scopes::MOVE_KINDS`].
    const fn counts(&self) -> [u64; crate::list::barrier::scopes::MOVE_KINDS] {
        [self.all, self.title, self.late, self.joins]
    }
}

/// `list`, its use counted in `uses` and noted there as work, among the
/// recordings that may set state of their own.
fn counted<'a>(list: &'a ID3D12GraphicsCommandList, uses: &Uses) -> &'a ID3D12GraphicsCommandList {
    uses.worked();
    barriers_on(list, uses)
}

/// `list`, its use counted in `uses` as [`counted`] counts one, for
/// barriers alone: not as work between two moves of textures.
fn barriers_on<'a>(
    list: &'a ID3D12GraphicsCommandList,
    uses: &Uses,
) -> &'a ID3D12GraphicsCommandList {
    uses.work.store(true, Ordering::Relaxed);
    uses.touched
        .store(uses.touched.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
    set_on(list, uses)
}

/// `list`, its use counted in `uses`, the scopes held there recorded first
/// as one call of global barriers.
fn set_on<'a>(list: &'a ID3D12GraphicsCommandList, uses: &Uses) -> &'a ID3D12GraphicsCommandList {
    if uses.holding.load(Ordering::Relaxed) {
        let held = std::mem::take(&mut *uses.held.lock().unwrap_or_else(PoisonError::into_inner));
        uses.holding.store(false, Ordering::Relaxed);
        uses.passed_state.store(false, Ordering::Relaxed);
        uses.worked_since_barrier.store(false, Ordering::Relaxed);
        if let Ok(newer) = list.cast::<ID3D12GraphicsCommandList7>() {
            crate::list::barrier::scopes::record(&newer, &held);
        }
        uses.recorded
            .store(uses.recorded.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
    }
    uses.recorded
        .store(uses.recorded.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
    list
}

impl Drop for HostList {
    /// Gives back the scratch slots and pooled upload buffers it still
    /// holds, and its stamps of the card's clock to their pool rather than
    /// releasing their query heap, which a list recorded with them may
    /// still name.
    fn drop(&mut self) {
        self.give_back_slots();
        self.give_back_pooled();
        if let Some(stamps) = self.card_times.take() {
            crate::output::card_times::give_back(stamps);
        }
    }
}

#[cfg(test)]
mod tests;
