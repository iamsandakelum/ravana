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
//! full barrier. A line a second counts what the calls came to.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS, D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0, D3D12_BARRIER_SYNC,
    D3D12_BARRIER_TYPE_GLOBAL, D3D12_BARRIER_TYPE_TEXTURE, D3D12_GLOBAL_BARRIER,
    D3D12_TEXTURE_BARRIER, ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7,
};
use windows::core::Interface;

use super::layouts::{self, DIRECT_UNORDERED_ACCESS, UNDEFINED, UNORDERED_ACCESS};
use super::scopes::{self, Read, Scope, TitleTexture};
use super::{BEGIN_ONLY, TRANSITION, TitleBarrier};
use crate::list::host::HostList;
use crate::resource::copies::{self, Ask, PcTexture};

const _: () = assert!(size_of::<TitleTexture>() == size_of::<D3D12_TEXTURE_BARRIER>());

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
/// accesses as [`known_or_any`] has them.
pub fn on_copy(entry: &TitleTexture, copy: &PcTexture) -> TitleTexture {
    let entry = &known_or_any(entry);
    let flags = copy.flags();
    let [before, after] =
        [0, 1].map(|at| layouts::side(entry.layout[at], entry.access[at], entry.sync[at], flags));
    TitleTexture {
        sync: [before.2, after.2],
        access: [before.1, after.1],
        layout: [before.0, after.0],
        resource: copy.texture().as_raw().addr(),
        range: entry.range,
        flags: entry.flags,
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
///
/// # Safety
///
/// Every resource `entries` names is 0 or a live resource.
pub unsafe fn record(host: &mut HostList, kept: &[Scope], entries: &[TitleTexture]) {
    let mut read = Read {
        kept: kept.to_vec(),
        ..Read::default()
    };
    let mut barriers: Vec<TitleTexture> = Vec::with_capacity(entries.len());
    let mut twins: Vec<(Arc<PcTexture>, bool)> = Vec::new();
    for entry in entries {
        let found = unsafe { copies::copy_of(entry.resource, Ask::Make) };
        let Some((copy, _)) = found.filter(|(copy, _)| copy.laid().is_some()) else {
            tally(Counted::Globals, 1);
            read.take(Scope {
                sync: entry.sync,
                access: entry.access,
            });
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
        host.lay(
            copy,
            barrier.range,
            barrier.layout,
            layouts::written(entry.layout[1]),
        );
        barriers.push(barrier);
    }
    tally(
        Counted::Laid,
        u64::try_from(barriers.len()).unwrap_or(u64::MAX),
    );
    for (depth, _) in twins.iter().filter(|(_, into)| !into) {
        tally(Counted::TwinsOut, 1);
        host.twins_at_entry(depth, false);
    }
    if let Ok(newer) = host.list().cast::<ID3D12GraphicsCommandList7>() {
        record_on(&newer, &read.kept, &barriers);
    }
    for (depth, _) in twins.iter().filter(|(_, into)| *into) {
        tally(Counted::TwinsIn, 1);
        host.twins_at_entry(depth, true);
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
    let ranges = kept
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .ranges();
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

/// What [`COUNTS`] counts, in order.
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
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 9;

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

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
        "the title's texture barriers per frame on the layouts it states (RAVANA_TITLE_BARRIERS=2)"
    );
}

#[cfg(test)]
mod tests;
