//! The host top levels a lifted program's queries trace, bound at each
//! dispatch: the one built at the title address the program's structure
//! view names, kept alive with the bottom levels it names by the list that
//! binds it, or, where none was built there, an empty top level of
//! Ravana's own, built once on a list of its own and waited for before any
//! bind can name it, so every ray misses there. A top level built again in
//! its range before the card runs the dispatch is what it traces there,
//! its bottom levels kept by the list building it and by the one building
//! the next over it. A program reading its hits' corners also binds each
//! top level's instance array, kept alive with the copies it names, or the
//! pool's array of no instances, and the pool.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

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
use super::{Kept, book, on};
use crate::host::Host;
use crate::list::host::HostList;

/// The empty top level, once built: its range; none where it could not be.
static EMPTY: OnceLock<Option<Arc<Range>>> = OnceLock::new();

/// Binds of a host top level, then of the empty one, since the start.
static BINDS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The card address of the top level a lifted program's structure view
/// names, for a dispatch recorded on `list` of `host`: the host top level
/// `list` finds built at title address `address`, which it keeps alive
/// with what it names, else the empty top level; none where host
/// structures are not on or the empty top level cannot be had.
pub fn bound(host: &Host, list: &mut HostList, address: Option<u64>) -> Option<u64> {
    if !on() {
        return None;
    }
    bound_on(host, list, address)
}

/// [`bound`] once host structures are known to be on.
pub(super) fn bound_on(host: &Host, list: &mut HostList, address: Option<u64>) -> Option<u64> {
    let built = address
        .and_then(|address| book::get(list, address))
        .filter(|structure| structure.top);
    if let Some(structure) = built {
        let gpu = structure.range.gpu();
        list.keep_alive(structure.range as Kept);
        if let Some(held) = structure.held {
            list.keep_alive(held as Kept);
        }
        BINDS[0].fetch_add(1, Ordering::Relaxed);
        return Some(gpu);
    }
    let empty = EMPTY.get_or_init(|| made_empty(host)).as_ref()?;
    BINDS[1].fetch_add(1, Ordering::Relaxed);
    Some(empty.gpu())
}

/// The card address of the instance array of the top level a lifted
/// program's structure view names, for a dispatch recorded on `list`: the
/// array of the host top level `list` finds built at title address
/// `address`, which it keeps alive with the copies it names, else the
/// pool's array of no instances; none without the pool.
pub fn array(list: &mut HostList, address: Option<u64>) -> Option<u64> {
    let pool = super::positions::address()?;
    let held = address
        .and_then(|address| book::get(list, address))
        .filter(|structure| structure.top)
        .and_then(|structure| Some((structure.copy?, structure.held)));
    let Some((copy, table)) = held else {
        return Some(pool);
    };
    let gpu = super::positions::gpu(&copy)?;
    list.keep_alive(copy as Kept);
    if let Some(table) = table {
        list.keep_alive(table as Kept);
    }
    Some(gpu)
}

/// The card address of the pool of the host's copies of the triangles,
/// which lifted programs read their hits' corners from; none before it is
/// made.
pub fn pool() -> Option<u64> {
    super::positions::address()
}

/// Binds of a host top level and of the empty one since the start.
pub fn binds() -> [u64; 2] {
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
