//! The title's barrier groups read for their scopes, with
//! `RAVANA_TITLE_BARRIERS=1` where the device takes enhanced barriers: a
//! call's groups, PC `D3D12_BARRIER_GROUP`s of buffer and texture
//! barriers, become global barriers on the PC list, each entry's own sync
//! and access, so the card waits for what the title waits for and nothing
//! more, where every call was a wait for every unordered access. A texture
//! entry gives its sync and access too, which orders writes the layout
//! does not change for, two dispatches writing one texture among them;
//! its layout stays with the list, which moves each copy to what its uses
//! ask. An entry whose sync before is none, the acquire that follows a
//! release, is dropped; one whose sync after is none, a release, waits for
//! the work of its own stages before all work after it
//! (`RAVANA_TITLE_RELEASES`), as the global barrier it becomes cannot tie
//! it to its acquire on the same texture; a value outside the title's own mappings of its states, a
//! group of a kind not known or of more than 1,024 records, and a call of
//! more than 256 groups become one full barrier. An entry ordering the
//! argument fetch also orders the clamp's read of the record, a compute
//! shader's, and an access pair no single layout allows, which no global
//! barrier may have, keeps its syncs with any access. A line a second
//! counts the calls and the entries kept, dropped, made full and given any
//! access. `RAVANA_TITLE_BARRIERS=2` asks for the layouts of the title's
//! textures too, [`super::layouts`].

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Number, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS, D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0, D3D12_BARRIER_SYNC,
    D3D12_BARRIER_TYPE_GLOBAL, D3D12_GLOBAL_BARRIER, ID3D12GraphicsCommandList7,
};

/// How far the title's barriers are passed: `RAVANA_TITLE_BARRIERS`, 0 for
/// neither, 1 for their scopes, 2, the default, for their textures'
/// layouts too.
static TITLE_BARRIERS: Number = Number::new("RAVANA_TITLE_BARRIERS");

/// The level that passes the title's barriers with their own scopes.
pub const SCOPES: u8 = 1;

/// Whether an entry of the title's whose sync after is none, a release,
/// waits for its stages' work before all work after it, rather than being
/// dropped: `RAVANA_TITLE_RELEASES`, on unless 0.
static RELEASES: Flag = Flag::new("RAVANA_TITLE_RELEASES", Rule::OnUnlessZero);

/// The level that passes their textures' layouts too, [`super::layouts`].
pub const LAYOUTS: u8 = 2;

/// The level a test holding the card passes the title's barriers at
/// whatever the switch says, on every thread, the list threads among them;
/// 0 to leave it to the switch, [`UNASKED`] under test.
#[cfg(test)]
pub(crate) static TESTED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// A sync naming every stage, alone.
pub const SYNC_ALL: u32 = 0x1;

/// A sync naming no stage.
const SYNC_NONE: u32 = 0;

/// The compute shaders' sync.
const SYNC_COMPUTE_SHADING: u32 = 0x80;

/// The argument fetch's sync.
const SYNC_EXECUTE_INDIRECT: u32 = 0x800;

/// Any access, and the only one with a sync before or after of all alone.
pub const ACCESS_COMMON: u32 = 0;

/// Shaders' reads.
const ACCESS_SHADER_RESOURCE: u32 = 0x80;

/// The argument fetch's reads.
const ACCESS_INDIRECT_ARGUMENT: u32 = 0x200;

/// No access, which goes alone.
const ACCESS_NO_ACCESS: u32 = 0x8000_0000;

/// Depth writes.
const ACCESS_DEPTH_STENCIL_WRITE: u32 = 0x20;

/// The depth layouts' accesses: writes and reads.
const DEPTH_ACCESSES: u32 = 0x20 | 0x40;

/// The syncs the title's mapping of its states gives: all, index input,
/// vertex, pixel, depth, targets, compute, copy, resolve, argument fetch
/// and all shading.
const SYNCS_KNOWN: u32 =
    0x1 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x200 | 0x400 | 0x800 | 0x1000;

/// The accesses the title's mapping of its states gives; no access only
/// alone.
const ACCESSES_KNOWN: u32 = 0x1
    | 0x2
    | 0x4
    | 0x8
    | 0x10
    | 0x20
    | 0x40
    | 0x80
    | 0x200
    | 0x400
    | 0x800
    | 0x1000
    | 0x2000
    | 0x1_0000;

/// The accesses a texture may have in each layout no other holds: common,
/// generic read, render target, depth write and resolve destination; a
/// global barrier's access pair must fit one, as it changes no layout.
const LAYOUT_ACCESSES: [u32; 5] = [
    0x80 | 0x400 | 0x800 | 0x10,
    0x80 | 0x800 | 0x40 | 0x2000 | 0x1_0000,
    0x8,
    0x20 | 0x40,
    0x1000,
];

/// The most groups a call of the title's holds.
const MOST_GROUPS: u32 = 256;

/// The most records a group of the title's holds.
const MOST_RECORDS: u32 = 1024;

/// A group of texture barriers.
const TEXTURES: u32 = 1;

/// A group of buffer barriers.
const BUFFERS: u32 = 2;

/// A barrier group as the title passes it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TitleGroup {
    /// Texture 1, buffer 2.
    pub kind: u32,
    /// Its records.
    pub count: u32,
    /// Where they are.
    pub records: usize,
}

/// A buffer barrier as the title passes it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TitleBuffer {
    /// Sync before and after.
    pub sync: [u32; 2],
    /// Access before and after.
    pub access: [u32; 2],
    /// The buffer.
    pub resource: usize,
    /// The first byte.
    pub offset: u64,
    /// The bytes.
    pub size: u64,
}

/// A texture barrier as the title passes it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TitleTexture {
    /// Sync before and after.
    pub sync: [u32; 2],
    /// Access before and after.
    pub access: [u32; 2],
    /// Layout before and after.
    pub layout: [u32; 2],
    /// The texture.
    pub resource: usize,
    /// First level, levels, first slice, slices, first plane, planes.
    pub range: [u32; 6],
    /// 1 to discard.
    pub flags: u32,
    /// Padding.
    pub pad: u32,
}

const _: () = assert!(size_of::<TitleGroup>() == 16);
const _: () = assert!(size_of::<TitleBuffer>() == 40);
const _: () = assert!(size_of::<TitleTexture>() == 64);

/// A global barrier's scope: sync and access before and after.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Scope {
    /// Sync before and after.
    pub sync: [u32; 2],
    /// Access before and after.
    pub access: [u32; 2],
}

/// Everything before, everything after.
pub const FULL: Scope = Scope {
    sync: [SYNC_ALL, SYNC_ALL],
    access: [ACCESS_COMMON, ACCESS_COMMON],
};

impl Scope {
    /// Whether its values are ones the title's mappings give.
    pub fn known(&self) -> bool {
        let access = |access: u32| access == ACCESS_NO_ACCESS || access & !ACCESSES_KNOWN == 0;
        self.sync.iter().all(|&sync| sync & !SYNCS_KNOWN == 0)
            && self.access.iter().all(|&each| access(each))
    }

    /// Whether a global barrier may have its access pair, as the runtime
    /// takes them: any access before only with any after, depth writes
    /// before only with depth accesses after, no access never, else a pair
    /// one layout allows.
    pub fn global_takes(&self) -> bool {
        let [before, after] = self.access;
        if before == ACCESS_COMMON || after == ACCESS_COMMON {
            return after == ACCESS_COMMON
                && before != ACCESS_NO_ACCESS
                && before & ACCESS_DEPTH_STENCIL_WRITE == 0;
        }
        if before == ACCESS_NO_ACCESS || after == ACCESS_NO_ACCESS {
            return false;
        }
        if before & ACCESS_DEPTH_STENCIL_WRITE != 0 && (before | after) & !DEPTH_ACCESSES != 0 {
            return false;
        }
        let textured =
            (before | after) & LAYOUT_ACCESSES.iter().fold(0, |all, layout| all | layout);
        LAYOUT_ACCESSES.iter().any(|layout| textured & !layout == 0)
    }

    /// It ordering the clamp's read of an indirect record too where it
    /// orders the argument fetch: compute after with the fetch, shaders'
    /// reads after with the arguments.
    #[must_use]
    pub const fn for_the_clamp(self) -> Self {
        let mut scope = self;
        if scope.sync[1] & SYNC_EXECUTE_INDIRECT != 0 {
            scope.sync[1] |= SYNC_COMPUTE_SHADING;
        }
        if scope.access[1] & ACCESS_INDIRECT_ARGUMENT != 0 {
            scope.access[1] |= ACCESS_SHADER_RESOURCE;
        }
        scope
    }
}

/// What a call's groups came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Read {
    /// The scopes kept, each once, in the title's order.
    pub kept: Vec<Scope>,
    /// Entries dropped as ordering nothing.
    pub dropped: u64,
    /// Releases kept as waits for their stages before all later work.
    pub released: u64,
    /// Entries or groups made full.
    pub full: u64,
    /// Entries given any access.
    pub any_access: u64,
    /// Texture entries read.
    pub textures: u64,
    /// Entries that order unordered-access writes and change no layout.
    pub uav: u64,
    /// Texture entries that change the layout.
    pub transitions: u64,
    /// The title's own full barriers among the entries.
    pub full_entries: u64,
}

impl Read {
    /// Counts the kind of one title entry of `scope`, a texture entry with
    /// `layouts` before and after.
    fn kind_of(&mut self, scope: Scope, layouts: Option<[u32; 2]>) {
        if scope == FULL {
            self.full_entries += 1;
        } else if layouts.is_some_and(|[before, after]| before != after) {
            self.transitions += 1;
        } else if scope.access[0] != ACCESS_NO_ACCESS
            && scope.access[0] & ACCESS_UNORDERED_ACCESS != 0
        {
            self.uav += 1;
        }
    }
}

impl Read {
    /// Keeps `scope` once.
    fn keep(&mut self, scope: Scope) {
        if !self.kept.contains(&scope) {
            self.kept.push(scope);
        }
    }

    /// Takes one entry of `scope`: made full, dropped, or kept for the
    /// clamp and with any access where no global barrier may have its
    /// pair, a release kept as `RAVANA_TITLE_RELEASES` says.
    pub fn take(&mut self, scope: Scope) {
        self.take_with(scope, RELEASES.on());
    }

    /// Takes one entry of `scope` as [`Read::take`] does, a release, its
    /// sync after none, kept as a wait for its stages before all later work
    /// with any access after where `keep_releases`, else dropped; an
    /// entry whose sync before is none is dropped.
    pub fn take_with(&mut self, scope: Scope, keep_releases: bool) {
        if !scope.known() {
            self.full += 1;
            self.keep(FULL);
            return;
        }
        if scope.sync[0] == SYNC_NONE || (scope.sync[1] == SYNC_NONE && !keep_releases) {
            self.dropped += 1;
            return;
        }
        let mut scope = scope.for_the_clamp();
        if scope.sync[1] == SYNC_NONE {
            scope.sync[1] = SYNC_ALL;
            scope.access[1] = ACCESS_COMMON;
            self.released += 1;
        }
        if !scope.global_takes() {
            scope.access = [ACCESS_COMMON, ACCESS_COMMON];
            self.any_access += 1;
        }
        self.keep(scope);
    }
}

/// What the call `(count, groups)` of the title's comes to.
///
/// # Safety
///
/// `groups` is null or `count` groups of the title's, each holding its
/// records.
pub unsafe fn read(count: u32, groups: *const TitleGroup) -> Read {
    unsafe { read_into(count, groups, None) }
}

/// What the call `(count, groups)` of the title's comes to with its texture
/// entries passed whole, `RAVANA_TITLE_BARRIERS=2`: the scopes of its
/// buffer entries, and full barriers, as [`read`] has them, and its texture
/// entries as the title gave them, in its order.
///
/// # Safety
///
/// As [`read`].
pub unsafe fn read_whole(count: u32, groups: *const TitleGroup) -> (Read, Vec<TitleTexture>) {
    let mut entries = Vec::new();
    let read = unsafe { read_into(count, groups, Some(&mut entries)) };
    (read, entries)
}

/// Whether a texture entry of the call `(count, groups)` of the title's
/// names a resource `named` picks; none for a call [`read`] takes as one
/// full barrier.
///
/// # Safety
///
/// As [`read`].
pub unsafe fn names(count: u32, groups: *const TitleGroup, named: impl Fn(usize) -> bool) -> bool {
    if groups.is_null() || count > MOST_GROUPS {
        return false;
    }
    let length = usize::try_from(count).unwrap_or(0);
    let groups = unsafe { std::slice::from_raw_parts(groups, length) };
    groups
        .iter()
        .filter(|group| {
            group.kind == TEXTURES
                && group.records != 0
                && group.count != 0
                && group.count <= MOST_RECORDS
        })
        .any(|group| {
            let records = usize::try_from(group.count).unwrap_or(0);
            let at = std::ptr::with_exposed_provenance::<TitleTexture>(group.records);
            unsafe { std::slice::from_raw_parts(at, records) }
                .iter()
                .any(|record| named(record.resource))
        })
}

/// What the call `(count, groups)` of the title's comes to, its texture
/// entries kept whole in `whole` when given, else taken as scopes.
///
/// # Safety
///
/// As [`read`].
unsafe fn read_into(
    count: u32,
    groups: *const TitleGroup,
    mut whole: Option<&mut Vec<TitleTexture>>,
) -> Read {
    let mut read = Read::default();
    if groups.is_null() || count > MOST_GROUPS {
        read.full += 1;
        read.keep(FULL);
        return read;
    }
    let length = usize::try_from(count).unwrap_or(0);
    let groups = unsafe { std::slice::from_raw_parts(groups, length) };
    for group in groups {
        let records = usize::try_from(group.count).unwrap_or(0);
        if group.records == 0 || group.count == 0 || group.count > MOST_RECORDS {
            read.full += 1;
            read.keep(FULL);
            continue;
        }
        match group.kind {
            BUFFERS => {
                let at = std::ptr::with_exposed_provenance::<TitleBuffer>(group.records);
                for record in unsafe { std::slice::from_raw_parts(at, records) } {
                    let scope = Scope {
                        sync: record.sync,
                        access: record.access,
                    };
                    read.kind_of(scope, None);
                    read.take(scope);
                }
            }
            TEXTURES => {
                let at = std::ptr::with_exposed_provenance::<TitleTexture>(group.records);
                for record in unsafe { std::slice::from_raw_parts(at, records) } {
                    read.textures += 1;
                    let scope = Scope {
                        sync: record.sync,
                        access: record.access,
                    };
                    read.kind_of(scope, Some(record.layout));
                    match whole.as_deref_mut() {
                        Some(entries) => entries.push(*record),
                        None => read.take(Scope {
                            sync: record.sync,
                            access: record.access,
                        }),
                    }
                }
            }
            _ => {
                read.full += 1;
                read.keep(FULL);
            }
        }
    }
    read
}

/// The level where `RAVANA_TITLE_BARRIERS` asks none: layouts; under test
/// neither, as the tests that set no level, [`TESTED`], record none of the
/// title's barriers and check Ravana's own moves at each use.
const UNASKED: i64 = if cfg!(test) { 0 } else { 2 };

/// How far the title's barriers are passed, [`SCOPES`], [`LAYOUTS`] or 0
/// for neither: as `RAVANA_TITLE_BARRIERS` asks, [`UNASKED`] where it asks
/// none, or a test on this thread.
pub fn level() -> u8 {
    #[cfg(test)]
    match TESTED.load(Ordering::Relaxed) {
        0 => {}
        tested => return tested,
    }
    match TITLE_BARRIERS.or(UNASKED) {
        1 => SCOPES,
        2 => LAYOUTS,
        _ => 0,
    }
}

/// Whether the title's barrier groups are passed with their own scopes, at
/// either level.
pub fn wanted() -> bool {
    level() >= SCOPES
}

/// Unordered access, shaders' writes.
const ACCESS_UNORDERED_ACCESS: u32 = 0x10;

/// Whether one of `kept`, passed as a global barrier, orders what shaders
/// wrote before the argument fetches of indirect executions after it: work
/// of some stage before, with any access or unordered access, and after
/// every stage or the argument fetch, with any access or the argument
/// read.
pub fn orders_arguments(kept: &[Scope]) -> bool {
    kept.iter().any(|scope| {
        let [sync_before, sync_after] = scope.sync;
        let [access_before, access_after] = scope.access;
        sync_before != SYNC_NONE
            && (access_before == ACCESS_COMMON || access_before & ACCESS_UNORDERED_ACCESS != 0)
            && sync_after & (SYNC_ALL | SYNC_EXECUTE_INDIRECT) != 0
            && (access_after == ACCESS_COMMON || access_after & ACCESS_INDIRECT_ARGUMENT != 0)
    })
}

/// The draw's sync, every stage a draw runs.
const SYNC_DRAW: u32 = 0x2;

/// The syncs a draw runs: index input, vertex and pixel shading, depth
/// and targets.
const DRAW_STAGES: u32 = 0x4 | 0x8 | 0x10 | 0x20 | 0x40;

/// The sync of all shading.
const SYNC_ALL_SHADING: u32 = 0x1000;

/// The shading syncs: vertex, pixel, compute and ray tracing.
const SHADING_STAGES: u32 = 0x8 | 0x10 | 0x80 | 0x100;

/// The sync of all shading but pixels'.
const SYNC_NON_PIXEL_SHADING: u32 = 0x2000;

/// The shading syncs but pixels': vertex, compute and ray tracing.
const NON_PIXEL_STAGES: u32 = 0x8 | 0x80 | 0x100;

/// The most scopes one call of merged calls holds before it is made one
/// full barrier.
const MOST_MERGED: usize = 32;

/// The stages `sync` names, each sync naming several stages opened into
/// them; every stage for the sync of all.
const fn stages(sync: u32) -> u32 {
    if sync & SYNC_ALL != 0 {
        return u32::MAX;
    }
    let mut opened = sync;
    if sync & SYNC_DRAW != 0 {
        opened |= DRAW_STAGES;
    }
    if sync & SYNC_ALL_SHADING != 0 {
        opened |= SHADING_STAGES;
    }
    if sync & SYNC_NON_PIXEL_SHADING != 0 {
        opened |= NON_PIXEL_STAGES;
    }
    opened & !(SYNC_DRAW | SYNC_ALL_SHADING | SYNC_NON_PIXEL_SHADING)
}

/// The scopes one call of global barriers takes for a call of scopes
/// `earlier` followed by one of `later` with nothing recorded between
/// them: both calls' scopes, each once, and for each earlier scope whose
/// work after meets a later one's work before, the scope from the
/// earlier one's work and access before to the later one's after, the
/// order the second call waiting for the first gave, with any access
/// where a global barrier may not take the pair; one full barrier where
/// either call holds one, or past `MOST_MERGED` scopes.
pub fn merged(earlier: &[Scope], later: &[Scope]) -> Vec<Scope> {
    if earlier.contains(&FULL) || later.contains(&FULL) {
        return vec![FULL];
    }
    let mut all: Vec<Scope> = Vec::with_capacity(earlier.len() + later.len());
    let keep = |scope: Scope, all: &mut Vec<Scope>| {
        if !all.contains(&scope) {
            all.push(scope);
        }
    };
    for &scope in earlier.iter().chain(later) {
        keep(scope, &mut all);
    }
    for first in earlier {
        for second in later {
            if stages(first.sync[1]) & stages(second.sync[0]) == 0 {
                continue;
            }
            let mut chained = Scope {
                sync: [first.sync[0], second.sync[1]],
                access: [first.access[0], second.access[1]],
            };
            if !chained.global_takes() {
                chained.access = [ACCESS_COMMON, ACCESS_COMMON];
            }
            keep(chained, &mut all);
        }
    }
    if all.len() > MOST_MERGED {
        return vec![FULL];
    }
    all
}

/// Records `scopes` on `list` as one call of one group of global
/// barriers; nothing for none.
pub fn record(list: &ID3D12GraphicsCommandList7, scopes: &[Scope]) {
    if scopes.is_empty() {
        return;
    }
    super::counts::count(super::counts::Counted::Recorded, 1);
    let barriers: Vec<D3D12_GLOBAL_BARRIER> = scopes
        .iter()
        .map(|scope| D3D12_GLOBAL_BARRIER {
            SyncBefore: D3D12_BARRIER_SYNC(scope.sync[0].cast_signed()),
            SyncAfter: D3D12_BARRIER_SYNC(scope.sync[1].cast_signed()),
            AccessBefore: D3D12_BARRIER_ACCESS(scope.access[0].cast_signed()),
            AccessAfter: D3D12_BARRIER_ACCESS(scope.access[1].cast_signed()),
        })
        .collect();
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: u32::try_from(barriers.len()).unwrap_or(0),
        Anonymous: D3D12_BARRIER_GROUP_0 {
            pGlobalBarriers: barriers.as_ptr(),
        },
    };
    unsafe { list.Barrier(&[group]) };
}

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Calls of the title's.
    Calls = 0,
    /// Global barriers recorded.
    Kept = 1,
    /// Entries dropped.
    Dropped = 2,
    /// Entries or groups made full.
    Full = 3,
    /// Entries given any access.
    AnyAccess = 4,
    /// Texture entries read.
    Textures = 5,
    /// Waits for earlier work recorded.
    Waits = 6,
    /// Cache actions passed over.
    Cache = 7,
    /// Calls merged into the scopes held before them.
    Merged = 8,
    /// Textures the lists moved by legacy barriers.
    Moves = 9,
    /// Those moved for a call of the title's barriers.
    TitleMoves = 10,
    /// Those moved at a use of Ravana's after work of the title's recorded
    /// since its last barrier.
    LateMoves = 11,
    /// Those moved at the point of the move before them, nothing but state
    /// calls and barriers recorded between.
    JoinedMoves = 12,
    /// Releases kept as waits for their stages before all later work.
    Released = 13,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 14;

/// How many kinds of a list's moves of textures by legacy barriers
/// [`moved`] takes, in order: every move; those for a call of the title's
/// barriers, its own transitions; those at a use of Ravana's after work of
/// the title's, a draw, dispatch or indirect execution, recorded since the
/// title's last barrier was, which wait for that work; and those right
/// after the move before them, nothing but state calls and barriers
/// recorded between, which the card takes at that move's point: the card's
/// cost goes by the points, about 0.8 us each among small draws and 2 to 3
/// among busy ones, `ravana-bench draws`, so the points are the moves less
/// these.
pub const MOVE_KINDS: usize = 4;

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// This thread's counts not yet added to [`COUNTS`].
    static HELD: crate::output::tally::Held<COUNTED> =
        const { crate::output::tally::Held::new() };
}

/// Counts `amount` of `what`, through this thread's held counts, which
/// reach [`COUNTS`] in batches so the list threads do not meet on its
/// line of memory at every call.
fn tally(what: Counted, amount: u64) {
    if amount == 0 {
        return;
    }
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    crate::output::tally::add_many(&HELD, &COUNTS, what as usize, amount);
}

/// Counts what a call came to, in this module's line and in the title
/// barrier counts of the barriers' per-frame line.
pub fn counted(read: &Read) {
    use super::counts::{Counted as Kind, count};
    count(Kind::Calls, 1);
    count(Kind::Uav, read.uav);
    count(Kind::Transitions, read.transitions);
    count(Kind::Full, read.full + read.full_entries);
    count(Kind::Dropped, read.dropped);
    tally(Counted::Calls, 1);
    tally(
        Counted::Kept,
        u64::try_from(read.kept.len()).unwrap_or(u64::MAX),
    );
    tally(Counted::Dropped, read.dropped);
    tally(Counted::Released, read.released);
    tally(Counted::Full, read.full);
    tally(Counted::AnyAccess, read.any_access);
    tally(Counted::Textures, read.textures);
}

/// Counts a call of global barriers merged into the scopes held before
/// it, `RAVANA_MERGE_BARRIERS`.
pub fn merged_call() {
    tally(Counted::Merged, 1);
    super::counts::count(super::counts::Counted::Merged, 1);
}

/// Counts the moves of textures by legacy barriers a list made, `moves`
/// in the order of [`MOVE_KINDS`], as it closes.
pub fn moved(moves: [u64; MOVE_KINDS]) {
    let kinds = [
        Counted::Moves,
        Counted::TitleMoves,
        Counted::LateMoves,
        Counted::JoinedMoves,
    ];
    for (kind, amount) in kinds.into_iter().zip(moves) {
        tally(kind, amount);
    }
}

/// Counts a wait for earlier work recorded, or a cache action passed over
/// when not `wait`.
pub fn synced(wait: bool) {
    tally(if wait { Counted::Waits } else { Counted::Cache }, 1);
}

/// Tells, a frame over the second's `frames`, what the title's barrier
/// calls and syncs came to, and the textures the lists moved by legacy
/// barriers, when there were any; the moves go to the extended panel every
/// second.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let frames = frames.max(1) as f64;
    let rate = |what: Counted| counts[what as usize] as f64 / frames;
    crate::output::overlay::moves_second([
        rate(Counted::Moves),
        rate(Counted::TitleMoves),
        rate(Counted::LateMoves),
        rate(Counted::JoinedMoves),
    ]);
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let per = |what: Counted| format!("{:.1}", rate(what));
    tracing::info!(
        target: "host",
        calls = %per(Counted::Calls),
        kept = %per(Counted::Kept),
        dropped = %per(Counted::Dropped),
        released = %per(Counted::Released),
        full = %per(Counted::Full),
        any_access = %per(Counted::AnyAccess),
        textures = %per(Counted::Textures),
        waits = %per(Counted::Waits),
        cache = %per(Counted::Cache),
        merged = %per(Counted::Merged),
        moves = %per(Counted::Moves),
        title_moves = %per(Counted::TitleMoves),
        late_moves = %per(Counted::LateMoves),
        joined_moves = %per(Counted::JoinedMoves),
        "the title's barriers per frame, passed with their own scopes (RAVANA_TITLE_BARRIERS), the calls merged into those held before them (RAVANA_MERGE_BARRIERS), and the textures moved by legacy barriers: for the title's transitions, late at Ravana's uses after the title's work, and at the point of the move before them, nothing but state calls and barriers between"
    );
}

#[cfg(test)]
mod tests;
