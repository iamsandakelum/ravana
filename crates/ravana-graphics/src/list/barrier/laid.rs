//! The title's barriers passed whole, `RAVANA_TITLE_BARRIERS=2` where the
//! card takes enhanced barriers and the device makes resources in a layout:
//! as with the scopes alone, each buffer entry is a global barrier of its
//! own syncs and accesses, and a texture entry naming the copy of a texture
//! the title writes, as a target, a depth target or through unordered
//! views, becomes a texture barrier on that copy between the layouts the
//! title states, as [`super::layouts::side`] has the PC take them. The list
//! keeps the layout each such entry leaves for its submission, where it
//! becomes the copy's. Any other texture entry gives its syncs and accesses
//! as a global barrier: a copy of a texture the title fills stays in the
//! common layout, which holds every use it has, and Ravana's own textures
//! and textures with no copy move as they did. A depth texture's unordered
//! access is its twin's: the entry's syncs and accesses order the twin as a
//! global barrier too, the twin is given the depth copy's texels behind an
//! entry taking the texture into unordered access and the depth copy the
//! twin's ahead of one taking it out. The title's legacy transitions of a
//! laid copy become the texture barrier between the layouts of their two
//! states, every stage and access on both sides; of any other texture, one
//! full barrier. Ravana's own work inside a list takes a laid copy from
//! the layout the list's barriers left it in to one of its own and back;
//! where they name it nowhere yet, from the layout the title's barriers
//! recorded so far leave it in, which the list's lead-in makes true at
//! submission ([`lead`]), and a barrier of the title's after it in the list
//! is told where the copy is ([`here`]). A line a second counts what the
//! calls came to, the lead-ins' moves and the barriers told, by the use of
//! Ravana's own each was for ([`own`]), and the first entries whose layout
//! before was not the copy's, with the use that left it there, the first
//! stages and accesses outside the title's mappings, and the layouts of
//! laid copies that legacy states stand for only nearly are told as they
//! come.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS, D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0, D3D12_BARRIER_SYNC,
    D3D12_BARRIER_TYPE_GLOBAL, D3D12_BARRIER_TYPE_TEXTURE, D3D12_GLOBAL_BARRIER,
    D3D12_TEXTURE_BARRIER, ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7,
};
use windows::core::Interface;

use self::here::How;
use self::own::Own;
use super::layouts::{self, DIRECT_UNORDERED_ACCESS, UNDEFINED, UNORDERED_ACCESS};
use super::scopes::{self, Read, Scope, TitleTexture};
use super::{BEGIN_ONLY, TRANSITION, TitleBarrier};
use crate::list::host::HostList;
use crate::resource::copies::{self, Ask, PcTexture};
use crate::resource::shared::keepers::{Touch, touching};

pub mod here;
pub mod lead;
pub mod own;
pub(crate) mod zeros;

const _: () = assert!(size_of::<TitleTexture>() == size_of::<D3D12_TEXTURE_BARRIER>());

/// A texture barrier's discard flag, `D3D12_TEXTURE_BARRIER_FLAG_DISCARD`:
/// from no layout, the subresources' compression set up afresh.
const DISCARD: u32 = 0x1;

/// Whether a layout is unordered access on the PC's direct lists.
const fn unordered(layout: u32) -> bool {
    matches!(
        layouts::general(layout),
        UNORDERED_ACCESS | DIRECT_UNORDERED_ACCESS
    )
}

/// Whether an entry from `from` to `to` takes a depth texture into
/// unordered access, `Some(true)`, or out of it, `Some(false)`, with
/// texels kept: none for an entry within or outside unordered access, or
/// one from or to no layout.
pub const fn twin_crossing(from: u32, to: u32) -> Option<bool> {
    if from == UNDEFINED || to == UNDEFINED || unordered(from) == unordered(to) {
        None
    } else {
        Some(unordered(to))
    }
}

/// The texture barrier the title's entry `entry` comes to on the laid copy
/// `copy`, each side as the PC takes it on the copy's flags, its stages and
/// accesses as [`known_or_any`] has them; one taking a copy in the alias
/// pool's heaps into use from no layout given the discard flag, so its
/// compression starts afresh rather than from what another copy left in
/// its memory, behind all work before it, as that memory's last use may be
/// another copy's, which barriers naming other resources do not order it
/// after.
pub fn on_copy(entry: &TitleTexture, copy: &PcTexture) -> TitleTexture {
    let entry = &known_or_any(entry);
    let flags = copy.flags();
    let [before, after] =
        [0, 1].map(|at| layouts::side(entry.layout[at], entry.access[at], entry.sync[at], flags));
    let taken = taken_into_use(entry, copy);
    TitleTexture {
        sync: [if taken { scopes::SYNC_ALL } else { before.2 }, after.2],
        access: [if taken { ACCESS_NO_ACCESS } else { before.1 }, after.1],
        layout: [before.0, after.0],
        resource: copy.texture().as_raw().addr(),
        range: entry.range,
        flags: if taken {
            entry.flags | DISCARD
        } else {
            entry.flags
        },
        pad: 0,
    }
}

/// Whether `entry` takes `copy`, a copy in the alias pool's heaps, into
/// use: from no layout to a layout.
fn taken_into_use(entry: &TitleTexture, copy: &PcTexture) -> bool {
    copy.shared() && entry.layout[0] == UNDEFINED && entry.layout[1] != UNDEFINED
}

/// `barrier`, a barrier of the title's, for its subresources `range`, told
/// that they are in `layout` before it, where Ravana's own work in the list
/// left them: from all work before it, or from none out of no layout, its
/// side after as the title gave it, with no discard.
pub fn told(barrier: &TitleTexture, range: [u32; 6], layout: u32) -> TitleTexture {
    let (sync, access) = if layout == UNDEFINED {
        (SYNC_NONE, ACCESS_NO_ACCESS)
    } else {
        (scopes::SYNC_ALL, scopes::ACCESS_COMMON)
    };
    TitleTexture {
        sync: [sync, barrier.sync[1]],
        access: [access, barrier.access[1]],
        layout: [layout, barrier.layout[1]],
        range,
        flags: barrier.flags & !DISCARD,
        ..*barrier
    }
}

/// The barrier taking the subresources `range` of `copy`, a copy in the
/// alias pool's heaps found in `layout`, from no layout to that one with
/// the discard flag behind all work before it, for a discard of the
/// title's.
pub fn discarded(copy: &PcTexture, range: [u32; 6], layout: u32) -> TitleTexture {
    TitleTexture {
        sync: [scopes::SYNC_ALL, scopes::SYNC_ALL],
        access: [ACCESS_NO_ACCESS, scopes::ACCESS_COMMON],
        layout: [UNDEFINED, layout],
        resource: copy.texture().as_raw().addr(),
        range,
        flags: DISCARD,
        pad: 0,
    }
}

/// `entry` with stages and accesses the PC takes: the title's where its
/// mappings give them all, else every stage and any access on both sides,
/// counted, no stage and no access on a side of no layout.
pub fn known_or_any(entry: &TitleTexture) -> TitleTexture {
    let scope = Scope {
        sync: entry.sync,
        access: entry.access,
    };
    if scope.known() {
        return *entry;
    }
    tally(Counted::Unknown, 1);
    note(&UNKNOWNS, || {
        [
            entry.sync[0],
            entry.sync[1],
            entry.access[0],
            entry.access[1],
            entry.layout[0],
            entry.layout[1],
        ]
    });
    let side = |layout: u32| {
        if layout == UNDEFINED {
            (SYNC_NONE, ACCESS_NO_ACCESS)
        } else {
            (scopes::SYNC_ALL, scopes::ACCESS_COMMON)
        }
    };
    let [before, after] = entry.layout.map(side);
    TitleTexture {
        sync: [before.0, after.0],
        access: [before.1, after.1],
        ..*entry
    }
}

/// Records on `host` a call of the title's: the scopes `kept`, read from
/// its buffer entries at the call, and its texture entries `entries`,
/// copied there, as one `Barrier` call of global and texture barriers, the
/// twins of depth copies brought up ahead of and behind it, and the
/// layouts the texture barriers leave kept by the list for its submission.
/// An entry on subresources Ravana's own work in the list left in a layout
/// of its choosing other than the one the entry states before is told that
/// layout ([`HostList::truth`]).
/// A copy in the alias pool's heaps taken into use leaves every copy whose
/// place overlaps its own, and that the call does not name, in no layout
/// from there in the list, as the title gave them up; one taken from no
/// layout, with no discard of the title's, into a layout only reads use is
/// counted. A copy an entry makes is made with the entry's use as the
/// title's first use of its texture, as the pool's keeper rules ask
/// (`crate::resource::shared::keepers`).
/// The title barrier counts get the call recorded, and the texture entries
/// given as global barriers that were dropped or made full; the list is
/// told a barrier of the title's was recorded.
///
/// # Safety
///
/// Every resource `entries` names is 0 or a live resource.
pub unsafe fn record(host: &mut HostList, kept: &[Scope], entries: &[TitleTexture]) {
    use super::counts::{Counted as Frame, count};
    let mut read = Read {
        kept: kept.to_vec(),
        ..Read::default()
    };
    let mut barriers: Vec<TitleTexture> = Vec::with_capacity(entries.len());
    let mut zeroed: Vec<zeros::Zeroing> = Vec::new();
    let mut twins: Vec<(Arc<PcTexture>, bool)> = Vec::new();
    let (mut dropped, mut made_full) = (0, 0);
    let (mut named, mut taken): (Vec<usize>, Vec<Arc<PcTexture>>) = (Vec::new(), Vec::new());
    let every = super::with_layouts();
    for entry in entries {
        let ask = if every || crate::resource::shared::names_texture(entry.resource) {
            Ask::Make
        } else {
            Ask::Peek
        };
        let touch = Touch::of_entry(entry.layout, entry.flags);
        let found = touching(touch, || unsafe { copies::copy_of(entry.resource, ask) });
        let Some((copy, _)) = found.filter(|(copy, _)| copy.laid().is_some()) else {
            tally(Counted::Globals, 1);
            let (were_dropped, were_full) = (read.dropped, read.full);
            read.take(Scope {
                sync: entry.sync,
                access: entry.access,
            });
            dropped += read.dropped - were_dropped;
            made_full += read.full - were_full;
            continue;
        };
        if copy.twin().is_some() {
            read.take(Scope {
                sync: entry.sync,
                access: entry.access,
            });
            if let Some(into) = twin_crossing(entry.layout[0], entry.layout[1]) {
                twins.push((Arc::clone(&copy), into));
            }
        }
        let barrier = on_copy(entry, &copy);
        named.push(Arc::as_ptr(&copy).addr());
        let mut written = layouts::written(entry.layout[1]);
        if taken_into_use(entry, &copy) {
            let mut recorded = barrier;
            crate::resource::shared::taken_into_use(entry.flags & DISCARD != 0);
            if touch == Touch::Read {
                crate::resource::shared::taken_to_read();
            }
            if let Some(zeroing) = zeros::plan(entry, entries, &copy, &barrier) {
                recorded = zeroing.entry(&barrier);
                written = true;
                zeroed.push(zeroing);
            }
            taken.push(Arc::clone(&copy));
            host.lay(copy, barrier.range, barrier.layout, written, How::Title);
            barriers.push(recorded);
            continue;
        }
        for (piece, how) in host.truth(&copy, &barrier) {
            host.lay(Arc::clone(&copy), piece.range, piece.layout, written, how);
            barriers.push(piece);
        }
    }
    give_up(host, &taken, &named);
    tally(
        Counted::Laid,
        u64::try_from(barriers.len()).unwrap_or(u64::MAX),
    );
    for (depth, _) in twins.iter().filter(|(_, into)| !into) {
        tally(Counted::TwinsOut, 1);
        host.twins_at_entry(depth, false);
    }
    if let Ok(newer) = host.barrier_list().cast::<ID3D12GraphicsCommandList7>() {
        record_on(&newer, &read.kept, &barriers);
        if !read.kept.is_empty() || !barriers.is_empty() {
            host.recorded_title_barrier();
            count(Frame::Recorded, 1);
        }
    }
    if !zeroed.is_empty() {
        zeros::record(host.list(), &zeroed);
    }
    count(Frame::Dropped, dropped);
    count(Frame::Full, made_full);
    for (depth, _) in twins.iter().filter(|(_, into)| *into) {
        tally(Counted::TwinsIn, 1);
        host.twins_at_entry(depth, true);
    }
}

/// Leaves on `host` each copy whose place in the alias pool's heaps
/// overlaps that of one of `taken`, copies the call took into use, in no
/// layout from there in the list, but those the call names, `named`: the
/// title gave them up as it took the other into use.
fn give_up(host: &mut HostList, taken: &[Arc<PcTexture>], named: &[usize]) {
    for copy in taken {
        for other in crate::resource::shared::overlapping(copy) {
            if !named.contains(&Arc::as_ptr(&other).addr()) {
                host.lay(
                    other,
                    layouts::WHOLE,
                    [UNDEFINED, UNDEFINED],
                    false,
                    How::Title,
                );
            }
        }
    }
}

/// The title's legacy transitions among `barriers` on `host`, a call of
/// the title's: each second half or whole transition of a laid copy's
/// texture becomes the texture barrier between the layouts of its two
/// states, every stage and access on both sides, recorded as an entry of
/// the title's is; one of any other texture, one full barrier.
///
/// # Safety
///
/// Every resource `barriers` name is 0 or a live resource.
pub unsafe fn transitions(host: &mut HostList, barriers: &[TitleBarrier]) {
    let mut entries = Vec::new();
    let mut full = false;
    for barrier in barriers {
        if barrier.kind != TRANSITION || barrier.flags & BEGIN_ONLY != 0 {
            continue;
        }
        if unsafe { super::named(barrier.resource) } != super::Named::Texture {
            continue;
        }
        let laid = unsafe { copies::copy_of(barrier.resource, Ask::Make) }
            .is_some_and(|(copy, _)| copy.laid().is_some());
        if !laid {
            full = true;
            continue;
        }
        let packed = u64::try_from(barrier.after).unwrap_or(0);
        let subresource = u32::try_from(packed & u64::from(u32::MAX)).unwrap_or(u32::MAX);
        let before = u32::try_from(packed >> 32).unwrap_or(0);
        let after = u32::try_from(barrier.rest & u64::from(u32::MAX)).unwrap_or(0);
        entries.push(TitleTexture {
            sync: [scopes::SYNC_ALL, scopes::SYNC_ALL],
            access: [scopes::ACCESS_COMMON, scopes::ACCESS_COMMON],
            layout: [layouts::of_state(before), layouts::of_state(after)],
            resource: barrier.resource,
            range: [subresource, 0, 0, 0, 0, 0],
            flags: 0,
            pad: 0,
        });
    }
    tally(
        Counted::Transitions,
        u64::try_from(entries.len()).unwrap_or(u64::MAX),
    );
    let kept: &[Scope] = if full {
        tally(Counted::FullTransitions, 1);
        &[scopes::FULL]
    } else {
        &[]
    };
    if !entries.is_empty() || full {
        unsafe { record(host, kept, &entries) };
    }
}

/// Any access, in the common layout, where Ravana's own work that moves
/// textures by legacy states finds a laid copy.
pub const ACCESS_ANY: u32 = 0;

/// Copies' writes, an access of Ravana's own on a laid copy.
pub const ACCESS_COPY_DEST: u32 = 0x400;

/// Copies' reads, an access of Ravana's own on a laid copy.
pub const ACCESS_COPY_SOURCE: u32 = 0x800;

/// Shaders' reads, an access of Ravana's own on a laid copy.
pub const ACCESS_SHADER_RESOURCE: u32 = 0x80;

/// Shaders' writes through unordered views, an access of Ravana's own on
/// a laid copy.
pub const ACCESS_UNORDERED: u32 = 0x10;

/// The copies' sync.
const SYNC_COPY: u32 = 0x200;

/// Every shader's sync.
const SYNC_ALL_SHADING: u32 = 0x1000;

/// No sync.
const SYNC_NONE: u32 = 0;

/// No access.
const ACCESS_NO_ACCESS: u32 = 0x8000_0000;

/// Whether a laid copy in `layout` takes Ravana's own `access` without a
/// change of layout.
pub const fn holds(layout: u32, access: u32) -> bool {
    match access {
        ACCESS_ANY => layout == layouts::COMMON,
        ACCESS_UNORDERED => matches!(layout, 3 | 18 | 20),
        access => layouts::holds(layout, access),
    }
}

/// The two barriers taking the subresources `range` of the laid copy
/// `copy` from `layout` to a layout holding Ravana's own `access` and
/// back; none where `layout` holds it. From no layout they go with no
/// sync and no access, and back to none.
pub fn around(
    copy: &PcTexture,
    range: [u32; 6],
    layout: u32,
    access: u32,
) -> Option<[TitleTexture; 2]> {
    if holds(layout, access) {
        return None;
    }
    let (to, used) = match access {
        ACCESS_ANY => (layouts::COMMON, scopes::SYNC_ALL),
        ACCESS_COPY_DEST => (layouts::COPY_DEST, SYNC_COPY),
        ACCESS_SHADER_RESOURCE => (layouts::SHADER_RESOURCE, SYNC_ALL_SHADING),
        ACCESS_UNORDERED => (UNORDERED_ACCESS, SYNC_ALL_SHADING),
        _ => (layouts::COPY_SOURCE, SYNC_COPY),
    };
    let (sync, held) = if layout == UNDEFINED {
        (SYNC_NONE, ACCESS_NO_ACCESS)
    } else {
        (scopes::SYNC_ALL, scopes::ACCESS_COMMON)
    };
    let resource = copy.texture().as_raw().addr();
    Some([
        TitleTexture {
            sync: [sync, used],
            access: [held, access],
            layout: [layout, to],
            resource,
            range,
            flags: 0,
            pad: 0,
        },
        TitleTexture {
            sync: [used, sync],
            access: [access, held],
            layout: [to, layout],
            resource,
            range,
            flags: 0,
            pad: 0,
        },
    ])
}

/// The barriers taking each subresource of the laid copy `copy`, as the
/// lists submitted so far leave it, to a layout holding Ravana's own
/// `access` at a submission, ahead of or behind its lists, and those
/// taking it back; none for a subresource whose layout holds it, and none
/// for a copy the title's barriers do not lay out.
pub fn bracket(copy: &PcTexture, access: u32) -> (Vec<TitleTexture>, Vec<TitleTexture>) {
    let Some(kept) = copy.laid() else {
        return (Vec::new(), Vec::new());
    };
    let ranges = kept.lock().unwrap_or_else(PoisonError::into_inner).ranges();
    let (there, back): (Vec<TitleTexture>, Vec<TitleTexture>) = ranges
        .into_iter()
        .filter_map(|(range, layout)| around(copy, range, layout, access))
        .map(|[there, back]| (there, back))
        .unzip();
    tally(
        Counted::Brackets,
        u64::try_from(there.len()).unwrap_or(u64::MAX),
    );
    (there, back)
}

/// The depth stage's sync.
const SYNC_DEPTH_STENCIL: u32 = 0x20;

/// Depth writes.
const ACCESS_DEPTH_STENCIL_WRITE: u32 = 0x20;

/// The barriers taking the whole of the laid depth copy `depth` from the
/// common layout, where its twins are copied, to the depth-write layout
/// for the pass that draws a 24-bit plane from its twin, and back.
pub fn depth_written(depth: &PcTexture) -> [TitleTexture; 2] {
    let resource = depth.texture().as_raw().addr();
    let (common, write) = (layouts::COMMON, layouts::DEPTH_STENCIL_WRITE);
    [
        TitleTexture {
            sync: [scopes::SYNC_ALL, SYNC_DEPTH_STENCIL],
            access: [scopes::ACCESS_COMMON, ACCESS_DEPTH_STENCIL_WRITE],
            layout: [common, write],
            resource,
            range: layouts::WHOLE,
            flags: 0,
            pad: 0,
        },
        TitleTexture {
            sync: [SYNC_DEPTH_STENCIL, scopes::SYNC_ALL],
            access: [ACCESS_DEPTH_STENCIL_WRITE, scopes::ACCESS_COMMON],
            layout: [write, common],
            resource,
            range: layouts::WHOLE,
            flags: 0,
            pad: 0,
        },
    ]
}

/// Records on `list`, a lead-in of Ravana's, one global barrier from the
/// copies' writes to every later use, so the list it leads reads what its
/// uploads into common copies wrote, no layout of theirs moving.
pub fn copies_seen(list: &ID3D12GraphicsCommandList) {
    if let Ok(newer) = list.cast::<ID3D12GraphicsCommandList7>() {
        let seen = Scope {
            sync: [SYNC_COPY, scopes::SYNC_ALL],
            access: [ACCESS_COPY_DEST, scopes::ACCESS_COMMON],
        };
        record_on(&newer, &[seen], &[]);
    }
}

/// Records the texture barriers `barriers` on `list`, one of Ravana's own,
/// as one `Barrier` call; nothing for none.
pub fn record_textures(list: &ID3D12GraphicsCommandList, barriers: &[TitleTexture]) {
    if barriers.is_empty() {
        return;
    }
    if let Ok(newer) = list.cast::<ID3D12GraphicsCommandList7>() {
        record_on(&newer, &[], barriers);
    }
}

/// Records `globals` and `textures` on `list` as one `Barrier` call of a
/// group of each kind there is; nothing for neither.
pub fn record_on(list: &ID3D12GraphicsCommandList7, globals: &[Scope], textures: &[TitleTexture]) {
    let barriers: Vec<D3D12_GLOBAL_BARRIER> = globals
        .iter()
        .map(|scope| D3D12_GLOBAL_BARRIER {
            SyncBefore: D3D12_BARRIER_SYNC(scope.sync[0].cast_signed()),
            SyncAfter: D3D12_BARRIER_SYNC(scope.sync[1].cast_signed()),
            AccessBefore: D3D12_BARRIER_ACCESS(scope.access[0].cast_signed()),
            AccessAfter: D3D12_BARRIER_ACCESS(scope.access[1].cast_signed()),
        })
        .collect();
    let mut groups = Vec::with_capacity(2);
    if !barriers.is_empty() {
        groups.push(D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_GLOBAL,
            NumBarriers: u32::try_from(barriers.len()).unwrap_or(0),
            Anonymous: D3D12_BARRIER_GROUP_0 {
                pGlobalBarriers: barriers.as_ptr(),
            },
        });
    }
    if !textures.is_empty() {
        groups.push(D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_TEXTURE,
            NumBarriers: u32::try_from(textures.len()).unwrap_or(0),
            Anonymous: D3D12_BARRIER_GROUP_0 {
                pTextureBarriers: textures.as_ptr().cast(),
            },
        });
    }
    if !groups.is_empty() {
        unsafe { list.Barrier(&groups) };
    }
}

/// What `COUNTS` counts, in order.
#[derive(Debug, Clone, Copy)]
pub enum Counted {
    /// Texture barriers recorded on laid copies.
    Laid = 0,
    /// Texture entries given as global barriers.
    Globals = 1,
    /// Twins given their depth copies' texels.
    TwinsIn = 2,
    /// Depth copies given their twins' texels.
    TwinsOut = 3,
    /// Legacy transitions of laid copies.
    Transitions = 4,
    /// Calls whose legacy transitions of other textures made one full
    /// barrier.
    FullTransitions = 5,
    /// Entries whose layout before was not the one the copy was in at
    /// submission, the copy's subresources being in one layout.
    Disagreed = 6,
    /// Layout changes Ravana recorded around its own work on laid copies.
    Brackets = 7,
    /// Texture entries with stages or accesses outside the title's
    /// mappings, given every stage and any access.
    Unknown = 8,
    /// Legacy states given for laid copies, as frame generation's tags
    /// take them, whose layout no legacy state stands for exactly: a direct
    /// queue's, or subresources in different layouts.
    NearStates = 9,
    /// Copies in the alias pool's heaps the title took into use for its
    /// shaders, cleared to zero as render targets.
    ZerosCleared = 10,
    /// Those given a copy of zeros.
    ZerosCopied = 11,
    /// Those left as they were, their zeros not to be written.
    ZerosLeft = 12,
    /// Moves lead-ins recorded taking laid copies to where their lists'
    /// own work took them in.
    LedIn = 13,
    /// Moves lead-ins recorded taking laid copies back to where the title
    /// last stated them, from where an earlier list's own work left them.
    Returned = 14,
    /// Barriers of the title's told the layout before that Ravana's own
    /// work left their copies in, where they stated another.
    Told = 15,
    /// Moves lead-ins recorded taking laid copies to where their lists'
    /// first barriers naming them, the title's, state them, elsewhere than
    /// the title last stated them.
    Stated = 16,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 17;

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// How many of each kind of first note are kept to be told.
const FIRST_NOTES: usize = 8;

/// Notes kept to be told as they come, each once, and how many were told.
type Firsts<T> = Mutex<(Vec<T>, usize)>;

/// A note of a laid copy's subresources: the copy's PC format, width,
/// height and PC flags, the range, two layouts, and the use of Ravana's
/// own that left them where they were, none for the title's own.
type CopyNote = (u32, u64, u32, u32, [u32; 6], [u32; 2], Option<Own>);

/// The first entries whose layout before was not the copy's: the layout
/// stated and the one the copy was in.
static DISAGREEMENTS: Firsts<CopyNote> = Mutex::new((Vec::new(), 0));

/// The first moves lead-ins recorded to where a barrier of the title's
/// states a copy, elsewhere than the title last stated it: the layout it
/// was in and the one stated.
static STATED: Firsts<CopyNote> = Mutex::new((Vec::new(), 0));

/// The first stages, accesses and layouts outside the title's mappings,
/// each side's: syncs, accesses and layouts.
static UNKNOWNS: Firsts<[u32; 6]> = Mutex::new((Vec::new(), 0));

/// The layouts of laid copies a legacy state was given for only nearly,
/// one bit each, bit 31 for subresources in different layouts.
static NEAR_SEEN: AtomicU64 = AtomicU64::new(0);

/// Those of [`NEAR_SEEN`] told.
static NEAR_TOLD: AtomicU64 = AtomicU64::new(0);

/// Keeps the note `make` gives in `firsts`, once, while there is room.
fn note<T: PartialEq>(firsts: &Firsts<T>, make: impl FnOnce() -> T) {
    let mut kept = firsts.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.0.len() >= FIRST_NOTES {
        return;
    }
    let fresh = make();
    if !kept.0.contains(&fresh) {
        kept.0.push(fresh);
    }
}

/// The notes of `firsts` not told yet, told from now on, each as `say`
/// puts it.
fn untold<T>(firsts: &Firsts<T>, say: impl Fn(&T) -> String) -> Vec<String> {
    let mut kept = firsts.lock().unwrap_or_else(PoisonError::into_inner);
    let (notes, told) = &mut *kept;
    let fresh = notes.iter().skip(*told).map(say).collect();
    *told = notes.len();
    fresh
}

/// Counts an entry of a list submitted whose layout before, `stated`, was
/// not `was`, the one the subresources `range` of the laid copy `copy`
/// were in, as the use of Ravana's own `by` left them, none for the
/// title's own barriers; the first kept to be told.
pub fn disagreed(copy: &PcTexture, range: [u32; 6], [stated, was]: [u32; 2], by: Option<Own>) {
    tally(Counted::Disagreed, 1);
    own::count(by, own::Fix::Disagreed, 1);
    note(&DISAGREEMENTS, || copy_note(copy, range, [stated, was], by));
}

/// Counts a lead-in's move of the subresources `range` of the laid copy
/// `copy` from `layout[0]` to `layout[1]`, where a barrier of the title's
/// states them, elsewhere than the title last stated them, as the use of
/// Ravana's own `by` left them, none where none did; the first kept to be
/// told.
pub fn led_to_stated(copy: &PcTexture, range: [u32; 6], layout: [u32; 2], by: Option<Own>) {
    tally(Counted::Stated, 1);
    own::count(None, own::Fix::Stated, 1);
    note(&STATED, || copy_note(copy, range, layout, by));
}

/// The note of `copy`'s subresources `range` with `layouts`, left where
/// they were by `by`.
fn copy_note(copy: &PcTexture, range: [u32; 6], layouts: [u32; 2], by: Option<Own>) -> CopyNote {
    let description = unsafe { copy.texture().GetDesc() };
    (
        copy.format(),
        description.Width,
        description.Height,
        copy.flags(),
        range,
        layouts,
        by,
    )
}

/// Counts a legacy state given for a laid copy in `layout`, `None` for
/// subresources in different layouts, when no legacy state stands for it
/// exactly: a direct queue's layout, or subresources apart; the layouts
/// met are told as they come.
pub fn near_state(layout: Option<u32>) {
    let bit = match layout {
        Some(layout @ 18..=23) => 1_u64 << layout,
        Some(_) => return,
        None => 1 << 31,
    };
    tally(Counted::NearStates, 1);
    NEAR_SEEN.fetch_or(bit, Ordering::Relaxed);
}

/// Tells the first notes not told yet: disagreements as warnings, moves to
/// stated layouts, stages and accesses outside the mappings and the
/// layouts legacy states stand for only nearly as they come.
fn tell_notes() {
    let disagreements = untold(
        &DISAGREEMENTS,
        |&(format, width, height, flags, range, [stated, was], by)| {
            format!(
                "format {format} {width}x{height} flags {flags:#x} range {range:?}: stated {stated}, was {was}, left by {}",
                own::name_of(by)
            )
        },
    );
    if !disagreements.is_empty() {
        tracing::warn!(target: "host", entries = %disagreements.join("; "), "entries of the title's barriers stated a layout before that a laid copy was not in (RAVANA_TITLE_BARRIERS=2)");
    }
    let stated = untold(
        &STATED,
        |&(format, width, height, flags, range, [was, stated], by)| {
            format!(
                "format {format} {width}x{height} flags {flags:#x} range {range:?}: was {was}, stated {stated}, left by {}",
                own::name_of(by)
            )
        },
    );
    if !stated.is_empty() {
        tracing::info!(target: "host", moves = %stated.join("; "), "laid copies the lead-ins moved to where a barrier of the title's states them, elsewhere than the title last stated them (RAVANA_TITLE_BARRIERS=2)");
    }
    let unknowns = untold(&UNKNOWNS, |side| {
        format!(
            "sync {:#x} to {:#x}, access {:#x} to {:#x}, layout {} to {}",
            side[0], side[1], side[2], side[3], side[4], side[5]
        )
    });
    if !unknowns.is_empty() {
        tracing::info!(target: "host", entries = %unknowns.join("; "), "texture entries of the title's barriers outside its mappings, given every stage and any access (RAVANA_TITLE_BARRIERS=2)");
    }
    let seen = NEAR_SEEN.load(Ordering::Relaxed);
    let fresh = seen & !NEAR_TOLD.fetch_or(seen, Ordering::Relaxed);
    if fresh != 0 {
        let layouts: Vec<String> = (18..=23)
            .filter(|&layout| fresh & (1 << layout) != 0)
            .map(|layout: u32| layout.to_string())
            .chain((fresh & (1 << 31) != 0).then(|| "subresources apart".to_owned()))
            .collect();
        tracing::info!(target: "host", layouts = %layouts.join(", "), "laid copies given to frame generation in layouts no legacy state stands for exactly (RAVANA_TITLE_BARRIERS=2)");
    }
}

/// Counts `amount` of `what`.
pub fn tally(what: Counted, amount: u64) {
    if amount == 0 {
        return;
    }
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[what as usize].fetch_add(amount, Ordering::Relaxed);
}

/// Tells, a frame over the second's `frames`, what the title's barriers
/// came to on laid copies, when anything was counted.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let frames = frames.max(1) as f64;
    let per = |what: Counted| format!("{:.1}", counts[what as usize] as f64 / frames);
    tracing::info!(
        target: "host",
        laid = %per(Counted::Laid),
        globals = %per(Counted::Globals),
        twins_in = %per(Counted::TwinsIn),
        twins_out = %per(Counted::TwinsOut),
        transitions = %per(Counted::Transitions),
        full_transitions = %per(Counted::FullTransitions),
        disagreed = counts[Counted::Disagreed as usize],
        brackets = %per(Counted::Brackets),
        unknown = counts[Counted::Unknown as usize],
        near_states = counts[Counted::NearStates as usize],
        zeros_cleared = %per(Counted::ZerosCleared),
        zeros_copied = %per(Counted::ZerosCopied),
        zeros_left = %per(Counted::ZerosLeft),
        led_in = counts[Counted::LedIn as usize],
        returned = counts[Counted::Returned as usize],
        told = counts[Counted::Told as usize],
        stated = counts[Counted::Stated as usize],
        by_use = %own::words(&own::taken()),
        "the title's texture barriers per frame on the layouts it states (RAVANA_TITLE_BARRIERS=2), and the pool's textures it took into use for its shaders given zeros, cleared or copied into, and left (RAVANA_POOL_ZEROS); in the second, laid copies the lead-ins took to where their lists' own work took them, back to where the title last stated them, and to where a barrier of the title's states them elsewhere than it last stated them, the title's barriers told where Ravana's own work left their copies, and these with the entries that disagreed by the use that left each copy where it was"
    );
    tell_notes();
}

#[cfg(test)]
mod tests;
