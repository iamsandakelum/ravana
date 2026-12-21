//! Barriers and pipeline syncs. The title's barriers come in the PC's
//! 32-byte layout. A barrier naming a buffer, or an unordered-access
//! barrier naming nothing, comes to a wait for every unordered access, as
//! the title's buffer barriers order its compute passes; an aliasing
//! barrier between nothing and nothing stays one. A transition of a
//! texture moves its PC copy, when it has one, to the state the
//! transition ends in as the copy can take it, and an unordered-access
//! barrier naming a texture with a copy waits for every unordered access.
//! Pipeline syncs and enhanced barrier groups wait for every unordered
//! access; the groups are not read. With `RAVANA_TITLE_BARRIERS=1`, where
//! the device takes enhanced barriers, the groups are read and passed with
//! their own scopes instead, [`scopes`], a pipeline sync's cache action
//! records nothing, as the PC's barriers make memory seen, and its wait
//! for earlier work one global barrier from all work to all work. Records
//! run as made, where the device takes enhanced barriers, are ordered
//! after earlier work by one global barrier to the argument fetch, unless
//! a barrier of the title's own that orders the fetch after shaders' writes
//! stands for it, none of Ravana's recorded, as it does unless
//! `RAVANA_CLAMP_TITLE_ORDERS` is `0`.

pub(crate) mod counts;
pub mod laid;
pub mod layouts;
pub mod scopes;

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS, D3D12_BARRIER_ACCESS_COMMON, D3D12_BARRIER_ACCESS_COPY_DEST,
    D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT, D3D12_BARRIER_ACCESS_SHADER_RESOURCE,
    D3D12_BARRIER_ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0,
    D3D12_BARRIER_SYNC, D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_SYNC_COMPUTE_SHADING,
    D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_EXECUTE_INDIRECT, D3D12_BARRIER_TYPE_GLOBAL,
    D3D12_FEATURE_D3D12_OPTIONS12, D3D12_FEATURE_DATA_D3D12_OPTIONS12, D3D12_GLOBAL_BARRIER,
    D3D12_RESOURCE_ALIASING_BARRIER, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
    D3D12_RESOURCE_BARRIER_TYPE_UAV, D3D12_RESOURCE_UAV_BARRIER, ID3D12Device, ID3D12Device10,
    ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7,
};
use windows::core::Interface;

use self::counts::Counted;
use super::host::HostList;
use super::object::List;
use crate::object::Object;
use crate::resource::copies::{self, Ask};
use crate::resource::objects::Resource;

/// A transition.
pub const TRANSITION: u32 = 0;

/// An aliasing barrier.
pub const ALIASING: u32 = 1;

/// An unordered-access barrier.
pub const UNORDERED: u32 = 2;

/// The flag of a transition's first half alone.
pub const BEGIN_ONLY: u32 = 1;

/// A barrier as the title lays it out, the PC's 32 bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TitleBarrier {
    /// Transition 0, aliasing 1, unordered access 2.
    pub kind: u32,
    /// 1 for a transition's first half alone, 2 for its second.
    pub flags: u32,
    /// The resource; for aliasing, the one before.
    pub resource: usize,
    /// For aliasing, the resource after; for a transition, its subresource
    /// and the state before.
    pub after: usize,
    /// For a transition, the state after.
    pub rest: u64,
}

/// What a resource a barrier names is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    /// No resource.
    Nothing,
    /// A buffer.
    Buffer,
    /// A texture.
    Texture,
}

/// What a call's barriers come to on the PC.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Plan {
    /// A wait for every unordered access.
    pub every_access: bool,
    /// An aliasing barrier between any resources.
    pub any_aliasing: bool,
    /// Whether a barrier named a texture, whose copy the list moves
    /// itself.
    pub texture: bool,
}

/// What `barriers` come to, `named` telling what each resource is.
pub fn plan(barriers: &[TitleBarrier], named: impl Fn(usize) -> Named) -> Plan {
    let mut plan = Plan::default();
    for barrier in barriers {
        match barrier.kind {
            TRANSITION => match named(barrier.resource) {
                Named::Buffer => plan.every_access = true,
                Named::Texture if barrier.flags & BEGIN_ONLY == 0 => plan.texture = true,
                Named::Texture | Named::Nothing => {}
            },
            ALIASING => match (named(barrier.resource), named(barrier.after)) {
                (Named::Nothing, Named::Nothing) => plan.any_aliasing = true,
                (Named::Texture, _) | (_, Named::Texture) => plan.texture = true,
                _ => {}
            },
            UNORDERED => match named(barrier.resource) {
                Named::Nothing | Named::Buffer => plan.every_access = true,
                Named::Texture => plan.texture = true,
            },
            _ => {}
        }
    }
    plan
}

/// What the title resource at `resource` is.
///
/// # Safety
///
/// `resource` is 0 or a live resource.
unsafe fn named(resource: usize) -> Named {
    if resource == 0 {
        return Named::Nothing;
    }
    let resource =
        unsafe { Object::<Resource>::state(std::ptr::with_exposed_provenance(resource)) };
    if resource.is_buffer() {
        Named::Buffer
    } else {
        Named::Texture
    }
}

/// A wait for every unordered access, ray-tracing structures' builds and
/// copies among them.
pub fn every_access() -> D3D12_RESOURCE_BARRIER {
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

/// An aliasing barrier between any resources.
fn any_aliasing() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Aliasing: ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                pResourceBefore: ManuallyDrop::new(None),
                pResourceAfter: ManuallyDrop::new(None),
            }),
        },
    }
}

/// Whether the host's device takes enhanced barriers, asked once.
static ENHANCED: OnceLock<bool> = OnceLock::new();

/// Whether `device` takes enhanced barriers; not when it does not say.
pub(crate) fn takes_enhanced(device: &ID3D12Device) -> bool {
    let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
    let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS12>()).unwrap_or(0);
    let pointer = (&raw mut data).cast::<c_void>();
    unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS12, pointer, size) }
        .is_ok_and(|()| data.EnhancedBarriersSupported.as_bool())
}

/// Records on `list` a wait for everything recorded before it, its writes
/// seen by everything after, spec 04 3.4's full barrier: a global barrier
/// from all work to all work where `device` takes enhanced barriers, asked
/// once a process, else an aliasing barrier between any resources and a
/// wait for every unordered access.
pub fn everything(device: &ID3D12Device, list: &ID3D12GraphicsCommandList) {
    let enhanced = *ENHANCED.get_or_init(|| takes_enhanced(device));
    if enhanced && let Ok(newer) = list.cast::<ID3D12GraphicsCommandList7>() {
        let all = [D3D12_GLOBAL_BARRIER {
            SyncBefore: D3D12_BARRIER_SYNC_ALL,
            SyncAfter: D3D12_BARRIER_SYNC_ALL,
            AccessBefore: D3D12_BARRIER_ACCESS_COMMON,
            AccessAfter: D3D12_BARRIER_ACCESS_COMMON,
        }];
        let group = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_GLOBAL,
            NumBarriers: 1,
            Anonymous: D3D12_BARRIER_GROUP_0 {
                pGlobalBarriers: all.as_ptr(),
            },
        };
        unsafe { newer.Barrier(&[group]) };
        return;
    }
    unsafe { list.ResourceBarrier(&[any_aliasing(), every_access()]) };
}

/// Records on `list` that what shaders wrote before it is read as indirect
/// arguments after it, where `device` takes enhanced barriers: one global
/// barrier from the unordered accesses of all work to the argument fetches
/// of the indirect executions after it, buffers having no state there to
/// move, as a global barrier refuses any access before with a named one
/// after. Whether it was recorded; not without enhanced barriers, where
/// executions read their records clamped instead.
pub fn arguments_after_writes(device: &ID3D12Device, list: &ID3D12GraphicsCommandList) -> bool {
    global(
        device,
        list,
        (
            D3D12_BARRIER_SYNC_ALL,
            D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        ),
        (
            D3D12_BARRIER_SYNC_EXECUTE_INDIRECT,
            D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT,
        ),
    )
}

/// Records on `list` that what shaders wrote before it is read, and what
/// they wrote written again, by the compute work after it, where `device`
/// takes enhanced barriers: one global barrier from the unordered accesses
/// of all work to the shader reads and unordered accesses of compute, as
/// a pass of clamps reads the records the title's work wrote and charges
/// the budget passes before it charged. Whether it was recorded.
pub fn clamps_after_writes(device: &ID3D12Device, list: &ID3D12GraphicsCommandList) -> bool {
    global(
        device,
        list,
        (
            D3D12_BARRIER_SYNC_ALL,
            D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        ),
        (
            D3D12_BARRIER_SYNC_COMPUTE_SHADING,
            D3D12_BARRIER_ACCESS_UNORDERED_ACCESS | D3D12_BARRIER_ACCESS_SHADER_RESOURCE,
        ),
    )
}

/// Records on `list` that what compute wrote before it is read as
/// indirect arguments after it, where `device` takes enhanced barriers:
/// one global barrier from compute's unordered accesses to the argument
/// fetches, as executions read what a pass of clamps wrote, the places it
/// wrote being its own, which no fetch before it read. Whether it was
/// recorded.
pub fn arguments_after_clamps(device: &ID3D12Device, list: &ID3D12GraphicsCommandList) -> bool {
    global(
        device,
        list,
        (
            D3D12_BARRIER_SYNC_COMPUTE_SHADING,
            D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        ),
        (
            D3D12_BARRIER_SYNC_EXECUTE_INDIRECT,
            D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT,
        ),
    )
}

/// Records on `list`, a copy queue's, that the copies before it have
/// written their bytes before the copies after it write theirs: one global
/// barrier from copies' writes to copies' writes, where `device` takes
/// enhanced barriers. Whether it was recorded.
pub(crate) fn copies_after_copies(device: &ID3D12Device, list: &ID3D12GraphicsCommandList) -> bool {
    global(
        device,
        list,
        (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_ACCESS_COPY_DEST),
        (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_ACCESS_COPY_DEST),
    )
}

/// Records on `list` that what compute wrote before it is seen by the
/// compute after it: one global barrier from compute's unordered accesses
/// to compute's, where `device` takes enhanced barriers, else a wait for
/// every unordered access.
pub fn compute_after_compute(device: &ID3D12Device, list: &ID3D12GraphicsCommandList) {
    let recorded = global(
        device,
        list,
        (
            D3D12_BARRIER_SYNC_COMPUTE_SHADING,
            D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        ),
        (
            D3D12_BARRIER_SYNC_COMPUTE_SHADING,
            D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        ),
    );
    if !recorded {
        unsafe { list.ResourceBarrier(&[every_access()]) };
    }
}

/// Records on `list` one global barrier from the work and accesses
/// `before` names to those `after` names, where `device` takes enhanced
/// barriers. Whether it was recorded.
fn global(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    (sync_before, access_before): (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS),
    (sync_after, access_after): (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS),
) -> bool {
    let enhanced = *ENHANCED.get_or_init(|| takes_enhanced(device));
    let Some(newer) = enhanced
        .then(|| list.cast::<ID3D12GraphicsCommandList7>().ok())
        .flatten()
    else {
        return false;
    };
    let barrier = [D3D12_GLOBAL_BARRIER {
        SyncBefore: sync_before,
        SyncAfter: sync_after,
        AccessBefore: access_before,
        AccessAfter: access_after,
    }];
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 {
            pGlobalBarriers: barrier.as_ptr(),
        },
    };
    unsafe { newer.Barrier(&[group]) };
    true
}

/// Whether `device` takes enhanced barriers, asked once.
pub(crate) fn enhanced(device: &ID3D12Device) -> bool {
    *ENHANCED.get_or_init(|| takes_enhanced(device))
}

/// Records what `plan` comes to on `host` in one call, if anything; a
/// wait for every unordered access told to the list's indirect state, as
/// what wrote records before it is there for the passes of clamps after,
/// and the list told a barrier of the title's was recorded.
fn record(host: &mut HostList, plan: Plan) {
    if plan.every_access {
        host.indirect.all_waited();
    }
    let barriers = match (plan.any_aliasing, plan.every_access) {
        (true, true) => vec![any_aliasing(), every_access()],
        (true, false) => vec![any_aliasing()],
        (false, true) => vec![every_access()],
        (false, false) => return,
    };
    unsafe { host.barrier_list().ResourceBarrier(&barriers) };
    host.recorded_title_barrier();
    counts::count(Counted::Recorded, 1);
}

/// Counts a title barrier call of `given`, by the kind of each barrier.
fn count_call(given: &[TitleBarrier]) {
    counts::count(Counted::Calls, 1);
    for barrier in given {
        let kind = match barrier.kind {
            TRANSITION => Counted::Transitions,
            ALIASING => Counted::Aliasing,
            UNORDERED => Counted::Uav,
            _ => continue,
        };
        counts::count(kind, 1);
    }
}

/// A wait for every unordered access on the PC list of the list at
/// `this`, as a title call; nothing without a PC list; written down with
/// `RAVANA_THIN`.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn wait_for_every_access(this: *mut c_void) {
    let waited = |this| unsafe { wait_now(this) };
    unsafe { super::thin::write(this, waited) };
}

/// [`wait_for_every_access`] applied on the list at `this`.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn wait_now(this: *mut c_void) {
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    if let Some(host) = fields.host.as_mut() {
        host.title_call();
        host.indirect.waited();
        host.targets.waited();
        time_barrier(host);
        record(
            host,
            Plan {
                every_access: true,
                ..Plan::default()
            },
        );
    }
}

/// `ResourceBarrier(count, barriers)`: 0, the console's actions; with a
/// PC list, the barriers as [`plan`] has them, in one call, copied at the
/// call and written down with `RAVANA_THIN`.
///
/// # Safety
///
/// `this` is a live list; `barriers` is null or `count` barriers, each
/// naming 0 or live resources.
pub unsafe extern "system" fn resource_barrier(
    this: *mut c_void,
    count: u32,
    barriers: *const TitleBarrier,
) -> u32 {
    if barriers.is_null() {
        return 0;
    }
    let length = usize::try_from(count).unwrap_or(0);
    let given = unsafe { std::slice::from_raw_parts(barriers, length) };
    count_call(given);
    count_shared_aliasing(given);
    let laid = with_layouts();
    let placed = move |this, given: &[TitleBarrier]| unsafe { barriers_now(this, given, laid) };
    unsafe { super::thin::write_copied(this, given, placed) };
    0
}

/// Counts a call of the title's among whose barriers `given` a legacy
/// aliasing barrier names a texture of the alias pool whose copy may be
/// shared (`crate::resource::shared`): Ravana passes no part of it.
fn count_shared_aliasing(given: &[TitleBarrier]) {
    let names = crate::resource::shared::names_texture;
    if given.iter().any(|barrier| {
        barrier.kind == ALIASING && (names(barrier.resource) || names(barrier.after))
    }) {
        crate::resource::shared::aliased();
    }
}

/// [`resource_barrier`] applied on the list at `this` with the barriers it
/// was given, copied at the call: with the title's barriers passed with
/// their layouts when `laid`, its transitions of textures as
/// [`laid::transitions`] has them.
///
/// # Safety
///
/// `this` is a live list; every resource `given` names is 0 or live.
unsafe fn barriers_now(this: *mut c_void, given: &[TitleBarrier], laid: bool) {
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    let Some(host) = fields.host.as_mut() else {
        return;
    };
    host.title_call();
    host.indirect.waited();
    host.targets.waited();
    time_barrier(host);
    let before = host.recorded();
    let mut plan = plan(given, |resource| unsafe { named(resource) });
    if plan.texture && laid {
        unsafe { laid::transitions(host, given) };
        plan.every_access |= given.iter().any(|barrier| {
            barrier.kind == UNORDERED && unsafe { named(barrier.resource) } == Named::Texture
        });
    } else if plan.texture {
        unsafe { shared_transitions(host, given) };
        host.title_moves(true);
        let access = unsafe { move_copies(host, given) };
        host.title_moves(false);
        plan.every_access |= access;
    }
    if host.recorded() != before {
        host.recorded_title_barrier();
    }
    record(host, plan);
}

/// The title's legacy transitions among `barriers` of textures of the
/// alias pool whose copies its barriers lay out at either level
/// (`crate::resource::shared`), recorded as [`laid::transitions`] records
/// them; the rest are left to [`move_copies`], which moves no laid copy.
///
/// # Safety
///
/// Every resource `barriers` name is 0 or a live resource.
unsafe fn shared_transitions(host: &mut HostList, barriers: &[TitleBarrier]) {
    if !crate::resource::shared::on() {
        return;
    }
    let laid_out: Vec<TitleBarrier> = barriers
        .iter()
        .filter(|barrier| {
            barrier.kind == TRANSITION
                && crate::resource::shared::names_texture(barrier.resource)
                && unsafe { copies::copy_of(barrier.resource, Ask::Make) }
                    .is_some_and(|(copy, _)| copy.laid().is_some())
        })
        .copied()
        .collect();
    if !laid_out.is_empty() {
        unsafe { laid::transitions(host, &laid_out) };
    }
}

/// Moves on `host` the copies of the textures `barriers` transition to
/// the states the transitions end in, as each copy can take them, spec 06
/// 3.13: nothing for a texture without a copy or for a transition's first
/// half alone, and nothing recorded at a copy's first use in the list.
/// Whether an unordered-access barrier named a texture with a copy.
///
/// # Safety
///
/// Every resource `barriers` name is 0 or a live resource.
unsafe fn move_copies(host: &mut HostList, barriers: &[TitleBarrier]) -> bool {
    let mut access = false;
    for barrier in barriers {
        let Some((copy, _)) = (unsafe { copies::copy_of(barrier.resource, Ask::Peek) }) else {
            continue;
        };
        match barrier.kind {
            TRANSITION if barrier.flags & BEGIN_ONLY == 0 => {
                let after = u32::try_from(barrier.rest & u64::from(u32::MAX)).unwrap_or(0);
                host.want(&copy, unsafe {
                    copies::legal_state(barrier.resource, after)
                });
            }
            UNORDERED => access = true,
            _ => {}
        }
    }
    access
}

/// Whether the title's barriers are passed with their own scopes: asked
/// for, [`scopes::wanted`], on a device that takes enhanced barriers, and
/// with their layouts asked for too, on one that makes resources in a
/// layout, as the scopes alone let the sun's shadows flicker. The first ask
/// with a host tells the level in use, [`tell_level`].
fn with_scopes() -> bool {
    let Some(host) = crate::host::host() else {
        return false;
    };
    if !LEVEL_TOLD.load(Ordering::Relaxed) {
        tell_level(host);
    }
    scopes::wanted()
        && *ENHANCED.get_or_init(|| takes_enhanced(host.device()))
        && (!layouts::wanted() || lays(host))
}

/// Whether `host`'s device makes resources in a layout,
/// `ID3D12Device10`, asked once.
fn lays(host: &crate::host::Host) -> bool {
    *LAID.get_or_init(|| host.device().cast::<ID3D12Device10>().is_ok())
}

/// Whether the host's device makes resources in a layout, asked once.
static LAID: OnceLock<bool> = OnceLock::new();

/// Whether the level of the title's barriers in use was told.
static LEVEL_TOLD: AtomicBool = AtomicBool::new(false);

/// Tells once the level of the title's barriers asked for,
/// `RAVANA_TITLE_BARRIERS`, and the one in use on `host`'s device: scopes
/// need enhanced barriers, layouts a device that makes resources in a
/// layout too, else neither is used.
fn tell_level(host: &crate::host::Host) {
    if LEVEL_TOLD.swap(true, Ordering::Relaxed) {
        return;
    }
    let asked = scopes::level();
    let enhanced = *ENHANCED.get_or_init(|| takes_enhanced(host.device()));
    let laid = lays(host);
    let used = match asked {
        scopes::LAYOUTS if enhanced && laid => scopes::LAYOUTS,
        scopes::SCOPES if enhanced => scopes::SCOPES,
        _ => 0,
    };
    tracing::info!(target: "host", asked, used, enhanced, laid, "the title's barriers: the level asked for and the one in use (RAVANA_TITLE_BARRIERS), the device taking enhanced barriers and making resources in a layout");
}

/// Whether the title's barriers are passed with their textures' layouts
/// too: asked for, [`layouts::wanted`], on a device that takes enhanced
/// barriers and makes resources in a layout, `ID3D12Device10`.
pub fn with_layouts() -> bool {
    layouts::wanted() && may_lay()
}

/// Whether copies may be laid out, moved by the title's barriers with their
/// layouts, at either level: the title's barriers passed with their scopes,
/// `with_scopes`, on a device that makes resources in a layout,
/// `ID3D12Device10`.
pub fn may_lay() -> bool {
    with_scopes() && crate::host::host().is_some_and(lays)
}

/// `SyncTopOfPipeX(flags, control, address, size)`, a cache action: 0;
/// with a PC list, a wait for every unordered access, or nothing with the
/// title's scopes, as the PC's barriers make memory seen.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn sync_cache(
    this: *mut c_void,
    flags: u32,
    control: u32,
    _address: u64,
    _size: u64,
) -> u32 {
    counts::count(Counted::Calls, 1);
    if with_scopes() {
        scopes::synced(false);
        counts::count(Counted::Dropped, 1);
        unsafe { told_cache(this, flags, control) };
        return 0;
    }
    counts::count(Counted::Uav, 1);
    unsafe { wait_for_every_access(this) };
    0
}

/// Adds to the calls list of a frame kept with its textures a cache action
/// of the title's on the list at `this`, its `flags` and `control`, which
/// records nothing with the title's scopes.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn told_cache(this: *mut c_void, flags: u32, control: u32) {
    if !crate::output::capture::targets::listing_now() {
        return;
    }
    let list = unsafe { Object::<List>::state(this) };
    let fields = list.lock();
    if let Some(host) = fields.host.as_ref() {
        crate::output::capture::targets::op(host.number(), || {
            format!("cache action {flags:#x} {control:#x}, nothing recorded")
        });
    }
}

/// `SyncBottomOfPipeX(flags, control, address, size)`, a wait for earlier
/// work: 0; with a PC list, a wait for every unordered access, or with the
/// title's scopes one global barrier from all work to all work.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn sync_wait(
    this: *mut c_void,
    _flags: u32,
    _control: u32,
    _address: u64,
    _size: u64,
) -> u32 {
    counts::count(Counted::Calls, 1);
    if !with_scopes() {
        counts::count(Counted::Uav, 1);
        unsafe { wait_for_every_access(this) };
        return 0;
    }
    counts::count(Counted::Full, 1);
    let waited = |this| unsafe { scopes_now(this, &[scopes::FULL]) };
    unsafe { super::thin::write(this, waited) };
    scopes::synced(true);
    0
}

/// `Barrier(group count, groups)`, the enhanced barriers: with groups and
/// a PC list, a wait for every unordered access, as every PC use of a
/// texture moves its copy to the state it needs; with the title's scopes,
/// the groups read at the call and passed as global barriers of their own
/// syncs and accesses, [`scopes`].
///
/// # Safety
///
/// `this` is a live list; `groups` is null or `count` groups of the
/// title's, each holding its records.
pub unsafe extern "system" fn barrier_groups(
    this: *mut c_void,
    count: u32,
    groups: *const scopes::TitleGroup,
) {
    if count == 0 {
        return;
    }
    if !with_scopes() {
        counts::count(Counted::Calls, 1);
        counts::count(Counted::Uav, 1);
        unsafe { wait_for_every_access(this) };
        return;
    }
    if with_layouts() || unsafe { names_shared(count, groups) } {
        let (read, entries) = unsafe { scopes::read_whole(count, groups) };
        scopes::counted(&read);
        let kept = read.kept;
        let passed = move |this| unsafe { laid_now(this, &kept, &entries) };
        unsafe { super::thin::write(this, passed) };
        return;
    }
    let read = unsafe { scopes::read(count, groups) };
    scopes::counted(&read);
    let passed = |this, kept: &[scopes::Scope]| unsafe { scopes_now(this, kept) };
    unsafe { super::thin::write_copied(this, &read.kept, passed) };
}

/// Whether a texture entry of the call `(count, groups)` of the title's
/// names a texture of the alias pool whose copy the title's barriers move
/// at either level (`crate::resource::shared`), so the call is passed with
/// its layouts as at level 2.
///
/// # Safety
///
/// As [`scopes::read`].
unsafe fn names_shared(count: u32, groups: *const scopes::TitleGroup) -> bool {
    crate::resource::shared::on()
        && unsafe { scopes::names(count, groups, crate::resource::shared::names_texture) }
}

/// A call of the title's, the scopes `kept` of its buffer entries and its
/// texture entries `entries`, recorded on the PC list of the list at
/// `this` as [`laid::record`] has it, the title's wait noted by the clamp
/// and the targets as any of its barriers is.
///
/// # Safety
///
/// `this` is a live list; every resource `entries` names is 0 or live.
unsafe fn laid_now(this: *mut c_void, kept: &[scopes::Scope], entries: &[scopes::TitleTexture]) {
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    let Some(host) = fields.host.as_mut() else {
        return;
    };
    host.title_call();
    host.indirect.waited();
    host.targets.waited();
    time_barrier(host);
    told(host, "barrier with layouts", kept);
    unsafe { laid::record(host, kept, entries) };
    title_orders(host, kept);
}

/// Adds to the calls list of a frame kept with its textures the scopes
/// `kept` a barrier call of the title's gave `host`, `what` naming the
/// call: each scope's syncs and accesses before and after, in hexadecimal.
fn told(host: &HostList, what: &str, kept: &[scopes::Scope]) {
    crate::output::capture::targets::op(host.number(), || {
        let scopes: Vec<String> = kept
            .iter()
            .map(|scope| {
                format!(
                    "sync {:#x}>{:#x} access {:#x}>{:#x}",
                    scope.sync[0], scope.sync[1], scope.access[0], scope.access[1]
                )
            })
            .collect();
        format!("{what}: {}", scopes.join("; "))
    });
}

/// Stamps the card's clock ahead of a barrier of the title's about to be
/// recorded on `host`, with `RAVANA_CARD_TIMES=1`: the title's barriers
/// before a list's first work stand as a stretch of their own
/// (`crate::output::card_times::FIRST_BARRIERS`), and those after it as
/// another up to the work after them
/// (`crate::output::card_times::BETWEEN_BARRIERS`).
fn time_barrier(host: &mut HostList) {
    if crate::output::card_times::on()
        && let Some(made) = crate::host::made()
    {
        host.time_barrier(made);
    }
}

/// Whether a barrier of the title's that orders what shaders wrote before
/// the argument fetch stands for the barrier records executed as made
/// take, with none of Ravana's recorded for them: `RAVANA_CLAMP_TITLE_ORDERS`,
/// on unless 0.
static TITLE_ORDERS: Flag = Flag::new("RAVANA_CLAMP_TITLE_ORDERS", Rule::OnUnlessZero);

/// Tells the clamp of `host`, unless `RAVANA_CLAMP_TITLE_ORDERS` is `0`,
/// that the title's barrier of scopes `kept`, just recorded, orders what
/// shaders wrote before the argument fetch, where one of its scopes does,
/// [`scopes::orders_arguments`].
fn title_orders(host: &mut HostList, kept: &[scopes::Scope]) {
    if TITLE_ORDERS.on() && scopes::orders_arguments(kept) {
        let epoch = crate::draw::clamp::epoch(host);
        host.indirect.title_ordered(epoch);
    }
}

/// The scopes `kept` of the title's barriers given to the PC list of the
/// list at `this` as one call of global barriers, held there with
/// `RAVANA_MERGE_BARRIERS` until anything else is recorded and merged with
/// a call held before it, [`HostList::title_barrier`]; the title's wait
/// noted by the clamp and the targets as any of its barriers is.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn scopes_now(this: *mut c_void, kept: &[scopes::Scope]) {
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    let Some(host) = fields.host.as_mut() else {
        return;
    };
    host.title_call();
    host.indirect.waited();
    host.targets.waited();
    if !host.holds_barriers() {
        time_barrier(host);
    }
    told(host, "barrier", kept);
    host.title_barrier(kept);
    title_orders(host, kept);
}
