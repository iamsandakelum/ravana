//! The host top levels a lifted program's queries trace, bound at each
//! dispatch: the range of the one built at the title address the
//! program's structure view names, kept alive by the list that binds it,
//! or, where none was built there, an empty top level of Ravana's own,
//! built once on a list of its own and waited for before any bind can name
//! it, so every ray misses there. The card traces what it finds built in
//! that range last as it runs the dispatch, which may be a top level built
//! again there after the bind, and the range holds the bottom levels that
//! one names, or the list building over it does until the card has run
//! the lists before it. A program reading its hits' corners also binds
//! each top level's instance array, which holds the copies the array the
//! card finds written there names, or the pool's array of no instances,
//! and the pool. Binds made from the book while a top level put at their
//! address waits on a list not sent yet are counted, and of those the
//! binds of another range than that one lies in. Binds of the empty top
//! level are counted by why the view's address held no top level, the
//! first of each why said with its address. On an AMD card, unless
//! `RAVANA_AMD_UNBUILT_TOPS=0`, a view naming a place in the title's
//! structure memory where no top level is built yet drops its dispatch
//! instead, until one is: AMD's driver can hang tracing the empty top level
//! in its place, which loses the card.

use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0, D3D12_ELEMENTS_LAYOUT_ARRAY,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL, ID3D12GraphicsCommandList4,
};
use windows::core::Interface;

use super::slabs::{self, Range};
use super::{Kept, book, nameless, on};
use crate::host::Host;
use crate::list::host::HostList;

/// The empty top level, once built: its range; none where it could not be.
static EMPTY: OnceLock<Option<Arc<Range>>> = OnceLock::new();

/// Whether an AMD card drops a lifted program's dispatch over a top level
/// not built yet in the title's structure memory, rather than binding the
/// empty top level: `RAVANA_AMD_UNBUILT_TOPS`, on unless 0.
static AMD_UNBUILT: Flag = Flag::new("RAVANA_AMD_UNBUILT_TOPS", Rule::OnUnlessZero);

/// Dispatches dropped since the start over a top level not built yet.
static UNBUILT_DROPS: AtomicU64 = AtomicU64::new(0);

/// Binds of a host top level, of the empty one, of either made from the
/// book while a top level put at their address waits on a list not sent
/// yet, and of those the binds of another range than one such lies in,
/// since the start.
static BINDS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Where [`BINDS`] counts binds of a host top level.
const BUILT: usize = 0;

/// Where it counts binds of the empty top level.
const EMPTY_BINDS: usize = 1;

/// Where it counts binds made from the book while a top level put at their
/// address waits on a list not sent yet.
const BEHIND: usize = 2;

/// Where it counts those of another range than one such lies in.
const STALE: usize = 3;

/// Binds of the empty top level since the start by why: no address, the
/// list's own work took out what stood there, a top level put there waits
/// on a list not sent yet, then the reasons of `nameless` in their order.
pub(super) static EMPTY_WHYS: [AtomicU64; 13] = [const { AtomicU64::new(0) }; 13];

/// The last address bound empty for each why of [`EMPTY_WHYS`].
static EMPTY_LAST: [AtomicU64; 13] = [const { AtomicU64::new(0) }; 13];

/// Where [`EMPTY_WHYS`] counts binds with no address.
pub(super) const UNNAMED: usize = 0;

/// Where it counts those whose structure the list's own work took out.
const ENDED_ON_LIST: usize = 1;

/// Where it counts those whose top level waits on a list not sent yet.
const WAITING: usize = 2;

/// Where the reasons of `nameless` start.
pub(super) const NAMELESS: usize = 3;

/// The card address of the top level a lifted program's structure view
/// names, for a dispatch recorded on `list` of `host`: the host top level
/// `list` finds built at title address `address`, which it keeps alive
/// with what it names, else the empty top level; none where host
/// structures are not on or the empty top level cannot be had, and on an
/// AMD card where the top level is not built yet ([`drops_unbuilt`]).
pub fn bound(host: &Host, list: &mut HostList, address: Option<u64>) -> Option<u64> {
    if !on() {
        return None;
    }
    bound_on(host, list, address)
}

/// [`bound`] once host structures are known to be on, a dispatch over a
/// top level not built yet dropped on an AMD card unless
/// `RAVANA_AMD_UNBUILT_TOPS=0`.
pub(super) fn bound_on(host: &Host, list: &mut HostList, address: Option<u64>) -> Option<u64> {
    bound_as(host, list, address, host.amd() && AMD_UNBUILT.on())
}

/// [`bound_on`] where `drops` says whether a dispatch over a top level not
/// built yet in the title's structure memory is dropped: the range `list`
/// keeps, which holds the bottom levels the top level the card finds built
/// there last names, the bind counted as [`behind`] says; none for such a
/// dispatch, counted, the first said.
pub(super) fn bound_as(
    host: &Host,
    list: &mut HostList,
    address: Option<u64>,
    drops: bool,
) -> Option<u64> {
    let built = address
        .and_then(|address| book::get(list, address))
        .filter(|structure| structure.top);
    let gpu = if let Some(structure) = built {
        let gpu = structure.range.gpu();
        list.keep_alive(structure.range as Kept);
        BINDS[BUILT].fetch_add(1, Ordering::Relaxed);
        gpu
    } else {
        if drops_unbuilt(drops, address, in_blocks) {
            unbuilt_dropped(address);
            return None;
        }
        let empty = EMPTY.get_or_init(|| made_empty(host)).as_ref()?;
        BINDS[EMPTY_BINDS].fetch_add(1, Ordering::Relaxed);
        empty_bind(list, address);
        empty.gpu()
    };
    if let Some(address) = address {
        behind(list, address, gpu);
    }
    Some(gpu)
}

/// Whether a dispatch whose structure view names `address`, where no top
/// level is built, is dropped rather than bound to the empty top level:
/// where `drops`, an AMD card's rule, holds and `address`, not 0, lies in
/// the title's structure memory as `inside` says, a place the title made
/// room for and has not built a top level in yet. A view naming no address
/// or one outside that memory binds the empty top level.
pub(super) fn drops_unbuilt(
    drops: bool,
    address: Option<u64>,
    inside: impl FnOnce(u64) -> bool,
) -> bool {
    drops && address.is_some_and(|at| at != 0 && inside(at))
}

/// Whether `at` lies in a block of structure memory the title was given.
fn in_blocks(at: u64) -> bool {
    super::BLOCKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .range(..=at)
        .next_back()
        .is_some_and(|(&start, &size)| at < start.saturating_add(size))
}

/// Counts a dispatch dropped over the top level not built yet at
/// `address`, the first said with its address.
fn unbuilt_dropped(address: Option<u64>) {
    if UNBUILT_DROPS.fetch_add(1, Ordering::Relaxed) == 0 {
        let at = address.unwrap_or(0);
        tracing::info!(target: "d3d12", address = format_args!("{at:#x}"), "on an AMD card a lifted program's dispatch over a top level the title has not built yet is dropped until it is built, not traced against the empty top level (RAVANA_AMD_UNBUILT_TOPS)");
    }
}

/// Dispatches dropped since the start over a top level not built yet.
pub(super) fn unbuilt_drops() -> u64 {
    UNBUILT_DROPS.load(Ordering::Relaxed)
}

/// Counts a bind of the empty top level for the view's title address
/// `address` on `list` by why none was there ([`EMPTY_WHYS`]), the first
/// of each why said with its address.
fn empty_bind(list: &HostList, address: Option<u64>) {
    let place = match address {
        None => UNNAMED,
        Some(at) if book::ended_on(list, at) => ENDED_ON_LIST,
        Some(at) if book::waiting(at) => WAITING,
        Some(at) => {
            let book = super::BOOK.lock().unwrap_or_else(PoisonError::into_inner);
            let blocks = super::BLOCKS.lock().unwrap_or_else(PoisonError::into_inner);
            NAMELESS + nameless::place(nameless::why(&book, &blocks, at))
        }
    };
    let at = address.unwrap_or(0);
    EMPTY_LAST[place].store(at, Ordering::Relaxed);
    if EMPTY_WHYS[place].fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::info!(target: "d3d12", why = EMPTY_NAMES[place], address = format_args!("{at:#x}"), "a lifted program's structure view first bound the empty top level for this why");
    }
}

/// The names of [`EMPTY_WHYS`]' places.
const EMPTY_NAMES: [&str; 13] = [
    "unnamed",
    "ended_on_list",
    "waiting",
    "zero",
    "top",
    "bottom",
    "inside",
    "ended",
    "evicted",
    "refused",
    "unbuilt",
    "unput",
    "other",
];

/// Tells, once any bind found no top level, the binds of the empty top
/// level since the start by why, with the last address of each, and the
/// dispatches an AMD card dropped over a top level not built yet.
pub(super) fn speak_empty() {
    let counts = EMPTY_WHYS
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed));
    let dropped = unbuilt_drops();
    if counts.iter().all(|&count| count == 0) && dropped == 0 {
        return;
    }
    let last = EMPTY_LAST
        .each_ref()
        .map(|last| last.load(Ordering::Relaxed));
    let mut told = String::new();
    for ((name, count), at) in EMPTY_NAMES.iter().zip(counts).zip(last) {
        if count > 0 {
            let _ = write!(told, " {name}={count} last_{name}={at:#x}");
        }
    }
    tracing::info!(target: "d3d12", whys = format_args!("{}", told.trim_start()), dropped_unbuilt = dropped, "binds of the empty top level since the start by why: no address, taken out by the list's own work, a top level there waiting on a list not sent, else as instances naming none are sorted; and the dispatches an AMD card dropped over a top level not built yet (RAVANA_AMD_UNBUILT_TOPS)");
}

/// Counts a bind of the top level at card address `gpu` for title address
/// `at` on `list`, made from the book rather than from the list's own
/// changes, while a top level put at `at` waits on a list not sent yet,
/// and again where one such lies elsewhere: the card may run that list
/// first, and then the dispatch traces the top level before it there.
fn behind(list: &HostList, at: u64, gpu: u64) {
    if book::own(list, at) {
        return;
    }
    let (waiting, elsewhere) = book::unsent(at, gpu);
    if waiting {
        BINDS[BEHIND].fetch_add(1, Ordering::Relaxed);
    }
    if elsewhere {
        BINDS[STALE].fetch_add(1, Ordering::Relaxed);
    }
}

/// The card address of the instance array of the top level a lifted
/// program's structure view names, for a dispatch recorded on `list`: the
/// array of the host top level `list` finds built at title address
/// `address`, which it keeps alive, holding the copies the array the card
/// finds written there last names, else the pool's array of no instances;
/// none without the pool.
pub fn array(list: &mut HostList, address: Option<u64>) -> Option<u64> {
    let pool = super::positions::address()?;
    let copy = address
        .and_then(|address| book::get(list, address))
        .filter(|structure| structure.top)
        .and_then(|structure| structure.copy);
    let Some(copy) = copy else {
        return Some(pool);
    };
    let gpu = super::positions::gpu(&copy)?;
    list.keep_alive(copy as Kept);
    Some(gpu)
}

/// The card address of the pool of the host's copies of the triangles,
/// which lifted programs read their hits' corners from; none before it is
/// made.
pub fn pool() -> Option<u64> {
    super::positions::address()
}

/// Binds since the start of a host top level, of the empty one, of either
/// made from the book while a top level put at their address waited on a
/// list not sent yet, and of those the binds of another range than one
/// such lay in.
pub fn binds() -> [u64; 4] {
    BINDS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// A top level of no instances built on `host` on a list of its own and
/// waited for; none where the card answers no DXR 1.1 or refuses it, said.
fn made_empty(host: &Host) -> Option<Arc<Range>> {
    let made = build_empty(host);
    if made.is_none() {
        tracing::warn!(target: "d3d12", "the empty ray-tracing top level could not be built: dispatches of lifted programs whose structure has no host top level are dropped");
    }
    made
}

/// [`made_empty`]'s build.
fn build_empty(host: &Host) -> Option<Arc<Range>> {
    let device = crate::rays::dxr_1_1()?;
    let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(0),
        NumDescs: 0,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: 0 },
    };
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    unsafe {
        device.GetRaytracingAccelerationStructurePrebuildInfo(&raw const inputs, &raw mut info);
    };
    let size = info
        .ResultDataMaxSizeInBytes
        .max(1)
        .div_ceil(slabs::ALIGNMENT)
        * slabs::ALIGNMENT;
    let range = slabs::take(host, size)?;
    let scratch = slabs::scratch(host, info.ScratchDataSizeInBytes.max(slabs::ALIGNMENT))?;
    let mut list = HostList::fresh(host).ok()?;
    let built = list
        .list()
        .cast::<ID3D12GraphicsCommandList4>()
        .ok()
        .map(|list4| {
            let description = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: range.gpu(),
                Inputs: inputs,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.gpu,
            };
            unsafe { list4.BuildRaytracingAccelerationStructure(&raw const description, None) };
            let wait = [crate::list::barrier::every_access()];
            unsafe { list4.ResourceBarrier(&wait) };
        });
    let ran =
        built.is_some() && list.close().is_ok() && host.run_now(&[list.command_list()]).is_ok();
    list.recycle();
    slabs::scratch_back(scratch);
    ran.then_some(range)
}
