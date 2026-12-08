//! `xboxbvhbuilder.dll`, the console's builder of ray-tracing structures,
//! served in its place, spec 15 3.3.2. A prebuild tells a size for the
//! structure's shape and the sizes a build is asked for go into the game's
//! memory at once. With host structures on (graphics' `structures`), each
//! build, batched build, rehydrate on a list and copy is read at its call
//! and recorded on the game's list as a host structure in its place;
//! otherwise nothing is built or recorded. A rehydrate on the processor
//! and the checks do nothing.

pub mod answers;
pub mod jobs;
pub mod layout;

#[cfg(test)]
mod tests;

use std::ffi::c_void;

use layout::{Batched, Build, Inputs, Postbuild, Prebuild};
use ravana_graphics::structures;

/// The game's builder object, in bytes.
const OBJECT: usize = 24;

/// Success.
const S_OK: i32 = 0;

/// The builder's twelve exports, by their exported names, every one
/// answered so that one the game looks up later is never missing.
pub fn exports() -> Vec<(&'static str, usize)> {
    vec![
        (
            "??0XboxBvhBuilder@@QEAA@PEAUID3D12Device11@@_N@Z",
            construct as *const () as usize,
        ),
        ("??1XboxBvhBuilder@@QEAA@XZ", destruct as *const () as usize),
        (
            "?Set64BitMortonCodes@XboxBvhBuilder@@QEAAX_N@Z",
            morton_codes as *const () as usize,
        ),
        (
            "?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@QEAAXPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS@@PEBUD3D12XBOX_XDXR_STREAM_DESC@@PEAUD3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO@@@Z",
            prebuild as *const () as usize,
        ),
        (
            "?BuildRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@IPEBUD3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC@@@Z",
            build as *const () as usize,
        ),
        (
            "?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList6@@IPEBUD3D12XBOX_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_BATCHED_DESC2@@@Z",
            build_batched as *const () as usize,
        ),
        (
            "?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@_K1W4D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE@@@Z",
            copy as *const () as usize,
        ),
        (
            "?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAJPEAUID3D12GraphicsCommandList8@@IPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@PEB_K@Z",
            rehydrate_from as *const () as usize,
        ),
        (
            "?RehydrateRaytracingAccelerationStructureBatchedX@XboxBvhBuilder@@QEAAJPEAUID3D12GraphicsCommandList8@@IPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
            rehydrate as *const () as usize,
        ),
        (
            "?RehydrateRaytracingAccelerationStructureX@XboxBvhBuilder@@QEAAJPEAUID3D12Device11@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
            rehydrate_now as *const () as usize,
        ),
        (
            "?ValidateRehydrateAccelerationStructureBuildDesc@XboxBvhBuilder@@QEAAJPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
            check_build as *const () as usize,
        ),
        (
            "?CpuValidateResultX@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
            check_result as *const () as usize,
        ),
    ]
}

/// `count` items at `items`; none when there are none.
///
/// # Safety
///
/// `items` points at `count` items, or is null.
unsafe fn items<'a, T>(items: *const T, count: u32) -> &'a [T] {
    let Ok(count) = usize::try_from(count) else {
        return &[];
    };
    if items.is_null() || count == 0 {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(items, count) }
}

/// The builder's constructor: the game's object zeroed and given back.
///
/// # Safety
///
/// `this` points at the game's 24-byte object, or is null.
unsafe extern "system" fn construct(
    this: *mut u8,
    _device: *mut c_void,
    _rehydrate: u8,
) -> *mut u8 {
    if !this.is_null() {
        unsafe { this.write_bytes(0, OBJECT) };
    }
    this
}

/// The builder's destructor: the game's object zeroed.
///
/// # Safety
///
/// As [`construct`].
unsafe extern "system" fn destruct(this: *mut u8) {
    if !this.is_null() {
        unsafe { this.write_bytes(0, OBJECT) };
    }
}

/// A builder option, of no use where nothing is built.
extern "system" fn morton_codes(_this: *mut u8, _on: u8) {}

/// A prebuild: the size told for the inputs' shape, and the scratch told
/// for a build and for an update ([`answers::scratch_told`]).
///
/// # Safety
///
/// `inputs` points at the console's build inputs and `out` at room for
/// the answer, as the game passes them; either may be null.
unsafe extern "system" fn prebuild(
    _this: *mut u8,
    inputs: *const Inputs,
    _stream: *const c_void,
    out: *mut Prebuild,
) {
    let Some(inputs) = (unsafe { inputs.as_ref() }) else {
        return;
    };
    if out.is_null() {
        return;
    }
    let sizes = answers::told_sizes(&unsafe { answers::shape(inputs) });
    let (scratch, update) = answers::scratch_told(sizes);
    let told = Prebuild {
        result: sizes.result,
        scratch,
        update,
    };
    unsafe { out.write_unaligned(told) };
}

/// A build: the sizes it is asked for answered at once, and with host
/// structures on, the structure recorded on `list`.
///
/// # Safety
///
/// `build` points at a build description and `postbuild` at `count` size
/// descriptions, as the game passes them; either may be null.
unsafe extern "system" fn build(
    _this: *mut u8,
    list: *mut c_void,
    build: *const Build,
    count: u32,
    postbuild: *const Postbuild,
) {
    let Some(build) = (unsafe { build.as_ref() }) else {
        return;
    };
    let asked = unsafe { items(postbuild, count) };
    unsafe { answers::answer(&build.inputs, asked) };
    if structures::on() {
        let job = unsafe { jobs::job(build, false) };
        structures::build(list.expose_provenance(), vec![job], false);
    }
}

/// A batch of builds, each as [`build`], the structures recorded on `list`
/// together.
///
/// # Safety
///
/// `elements` points at `count` batched builds, as the game passes them,
/// or is null.
unsafe extern "system" fn build_batched(
    _this: *mut u8,
    list: *mut c_void,
    count: u32,
    elements: *const Batched,
) {
    let elements = unsafe { items(elements, count) };
    for element in elements {
        let Ok(at) = usize::try_from(element.postbuild) else {
            continue;
        };
        let asked = unsafe {
            items(
                std::ptr::with_exposed_provenance::<Postbuild>(at),
                element.postbuild_count,
            )
        };
        unsafe { answers::answer(&element.build.inputs, asked) };
    }
    if structures::on() {
        let read = elements
            .iter()
            .filter(|element| element.build.destination != 0)
            .map(|element| unsafe { jobs::job(&element.build, false) })
            .collect();
        structures::build(list.expose_provenance(), read, false);
    }
}

/// A copy of a structure: with host structures on, the source's recorded
/// on `list` at `to` in the copy's `mode`, a compaction where it asks one
/// and the card wrote the source's compacted size, else a clone.
extern "system" fn copy(_this: *mut u8, list: *mut c_void, to: u64, from: u64, mode: u32) {
    if structures::on() {
        structures::copy(list.expose_provenance(), to, from, mode);
    }
}

/// With host structures on, the `count` rehydrates at `builds` recorded on
/// `list` as full builds of their descriptions.
///
/// # Safety
///
/// `builds` points at `count` build descriptions, as the game passes them,
/// or is null.
unsafe fn rehydrated(list: *mut c_void, count: u32, builds: *const Build) {
    if !structures::on() {
        return;
    }
    let read = unsafe { items(builds, count) }
        .iter()
        .filter(|build| build.destination != 0)
        .map(|build| unsafe { jobs::job(build, true) })
        .collect();
    structures::build(list.expose_provenance(), read, true);
}

/// Batched rehydrates from packed sources, which the host does not read:
/// as [`rehydrated`].
///
/// # Safety
///
/// As [`rehydrated`].
unsafe extern "system" fn rehydrate_from(
    _this: *mut u8,
    list: *mut c_void,
    count: u32,
    builds: *const Build,
    _sources: *const u64,
) -> i32 {
    unsafe { rehydrated(list, count, builds) };
    S_OK
}

/// Batched rehydrates: as [`rehydrated`].
///
/// # Safety
///
/// As [`rehydrated`].
unsafe extern "system" fn rehydrate(
    _this: *mut u8,
    list: *mut c_void,
    count: u32,
    builds: *const Build,
) -> i32 {
    unsafe { rehydrated(list, count, builds) };
    S_OK
}

/// A rehydrate on the processor: nothing to build.
extern "system" fn rehydrate_now(
    _this: *mut u8,
    _device: *mut c_void,
    _build: *const Build,
) -> i32 {
    S_OK
}

/// The check of a rehydrate's description: it passes.
extern "system" fn check_build(_this: *mut u8, _build: *const Build) -> i32 {
    S_OK
}

/// The check of a built structure: nothing to check.
extern "system" fn check_result(_this: *mut u8, _list: *mut c_void, _build: *const Build) {}
