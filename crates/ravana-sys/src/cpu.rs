//! Processor name, instruction set extensions, core layout, where and how
//! eagerly threads run, and the processor time the process and the PC
//! spent.

use std::arch::x86_64::__cpuid;

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::SystemInformation::{
    CpuSetInformation, GROUP_AFFINITY, GetLogicalProcessorInformationEx,
    GetSystemCpuSetInformation, RelationCache, SYSTEM_CPU_SET_INFORMATION,
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetCurrentThreadId, GetProcessTimes, GetSystemTimes,
    GetThreadGroupAffinity, GetThreadId, GetThreadPriority, GetThreadPriorityBoost,
    GetThreadSelectedCpuSets, GetThreadTimes, OpenThread, SetThreadGroupAffinity,
    SetThreadIdealProcessorEx, SetThreadInformation, SetThreadPriority, SetThreadPriorityBoost,
    SetThreadSelectedCpuSets, THREAD_POWER_THROTTLING_CURRENT_VERSION,
    THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE, THREAD_PRIORITY,
    THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_IDLE,
    THREAD_PRIORITY_NORMAL, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SET_LIMITED_INFORMATION,
    ThreadPowerThrottling,
};
use windows::core::BOOL;

use crate::{SysError, SysResult};

/// An instruction-set extension that matters for running console code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extension {
    /// Advanced Vector Extensions 2.
    Avx2,
    /// Fused multiply-add (FMA3).
    Fma,
    /// Bit manipulation instructions 2.
    Bmi2,
    /// Half-precision conversions.
    F16c,
    /// Byte-swapping moves.
    Movbe,
    /// AMD's cache-line zeroing instruction.
    Clzero,
    /// AMD's user-mode monitor and wait (MONITORX, MWAITX).
    MonitorX,
    /// AMD's read processor register instruction.
    Rdpru,
    /// AMD's `SSE4a` extension (`EXTRQ`, `INSERTQ`).
    Sse4a,
}

impl Extension {
    /// Extensions the console's Zen 2 code uses freely; a host must have them.
    pub const REQUIRED: [Self; 5] = [Self::Avx2, Self::Fma, Self::Bmi2, Self::F16c, Self::Movbe];

    /// AMD-only extensions the console has; on a host without them Ravana
    /// patches the instructions where they fault.
    pub const AMD_ONLY: [Self; 4] = [Self::Clzero, Self::MonitorX, Self::Rdpru, Self::Sse4a];

    /// The extension's name as the processor manuals spell it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Avx2 => "AVX2",
            Self::Fma => "FMA3",
            Self::Bmi2 => "BMI2",
            Self::F16c => "F16C",
            Self::Movbe => "MOVBE",
            Self::Clzero => "CLZERO",
            Self::MonitorX => "MONITORX/MWAITX",
            Self::Rdpru => "RDPRU",
            Self::Sse4a => "SSE4a",
        }
    }

    /// Whether this processor supports the extension.
    pub fn is_supported(self) -> bool {
        match self {
            Self::Avx2 => std::arch::is_x86_feature_detected!("avx2"),
            Self::Fma => std::arch::is_x86_feature_detected!("fma"),
            Self::Bmi2 => std::arch::is_x86_feature_detected!("bmi2"),
            Self::F16c => std::arch::is_x86_feature_detected!("f16c"),
            Self::Movbe => std::arch::is_x86_feature_detected!("movbe"),
            Self::Sse4a => std::arch::is_x86_feature_detected!("sse4a"),
            Self::Clzero => extended_leaf(0x8000_0008).is_some_and(|(_, ebx, _)| ebx & 1 != 0),
            Self::Rdpru => {
                extended_leaf(0x8000_0008).is_some_and(|(_, ebx, _)| ebx & (1 << 4) != 0)
            }
            Self::MonitorX => {
                extended_leaf(0x8000_0001).is_some_and(|(_, _, ecx)| ecx & (1 << 29) != 0)
            }
        }
    }
}

/// The processor's brand string, such as "Intel(R) Core(TM) i9-14900HX".
pub fn brand() -> Option<String> {
    let bytes: Vec<u8> = (0x8000_0002_u32..=0x8000_0004)
        .map(extended_leaf_full)
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .flat_map(|registers| registers.into_iter().flat_map(u32::to_le_bytes))
        .collect();
    let text = String::from_utf8_lossy(&bytes);
    let trimmed =
        text.trim_matches(|character: char| character == '\0' || character.is_whitespace());
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// The registers `(eax, ebx, ecx)` of extended CPUID `leaf`, if the
/// processor implements that leaf.
fn extended_leaf(leaf: u32) -> Option<(u32, u32, u32)> {
    extended_leaf_full(leaf).map(|[eax, ebx, ecx, _]| (eax, ebx, ecx))
}

/// The registers `[eax, ebx, ecx, edx]` of extended CPUID `leaf`, if the
/// processor implements that leaf.
fn extended_leaf_full(leaf: u32) -> Option<[u32; 4]> {
    let highest = __cpuid(0x8000_0000).eax;
    (leaf <= highest).then(|| {
        let result = __cpuid(leaf);
        [result.eax, result.ebx, result.ecx, result.edx]
    })
}

/// How the logical processors divide into core kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreLayout {
    /// All logical processors.
    pub logical: usize,
    /// Logical processors on the fastest cores (all of them on a uniform processor).
    pub performance: usize,
    /// Logical processors on slower, efficiency-oriented cores.
    pub efficiency: usize,
}

impl CoreLayout {
    /// Whether the processor mixes core kinds, as Intel's hybrid parts do.
    pub fn is_hybrid(&self) -> bool {
        self.efficiency > 0
    }
}

/// The core layout, read from the system's CPU set information: the
/// processors of the highest efficiency class are the performance cores.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets.
pub fn core_layout() -> SysResult<CoreLayout> {
    let classes: Vec<u32> = cpu_sets()?.into_iter().map(|(_, class)| class).collect();
    let fastest = classes.iter().copied().max().unwrap_or_default();
    let performance = classes.iter().filter(|&&class| class == fastest).count();
    Ok(CoreLayout {
        logical: classes.len(),
        performance,
        efficiency: classes.len() - performance,
    })
}

/// The CPU set ids of the logical processors on efficiency cores, slower
/// than the fastest class; empty on a processor of one core kind.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets.
pub fn efficiency_sets() -> SysResult<Vec<u32>> {
    let sets = cpu_sets()?;
    let fastest = sets
        .iter()
        .map(|&(_, class)| class)
        .max()
        .unwrap_or_default();
    Ok(sets
        .into_iter()
        .filter(|&(_, class)| class < fastest)
        .map(|(id, _)| id)
        .collect())
}

/// The logical processors one of several dies of equal caches must have
/// for the fast work to keep to it alone: the fourteen the console gives
/// the game.
const ONE_DIE_LEAST: usize = 14;

/// The CPU set ids of processor group 0's fastest cores, those of the
/// highest efficiency class; where every core there is of one kind, those
/// sharing the largest last-level cache when the caches differ in size,
/// as on a processor with a die of extra cache, unless
/// `RAVANA_LARGE_CACHE_CORES=0`, and where two caches or more are of one
/// size, the first die's when it has fourteen logical processors or more,
/// so the fast work shares one cache, unless `RAVANA_ONE_CACHE_DIE=0`;
/// empty otherwise, where a preference would change nothing.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets.
pub fn fast_sets() -> SysResult<Vec<u32>> {
    let sets: Vec<(u32, u32)> = cpu_sets_of_groups()?
        .into_iter()
        .filter(|&(_, _, group)| group == 0)
        .map(|(id, class, _)| (id, class))
        .collect();
    let fastest = sets
        .iter()
        .map(|&(_, class)| class)
        .max()
        .unwrap_or_default();
    if sets.iter().all(|&(_, class)| class == fastest) {
        if std::env::var("RAVANA_LARGE_CACHE_CORES").as_deref() == Ok("0") {
            return Ok(Vec::new());
        }
        let groups = cache_groups().unwrap_or_default();
        let larger = largest(&groups);
        if larger.is_empty() && std::env::var("RAVANA_ONE_CACHE_DIE").as_deref() != Ok("0") {
            return Ok(one_die(&groups));
        }
        return Ok(larger);
    }
    Ok(sets
        .into_iter()
        .filter(|&(_, class)| class == fastest)
        .map(|(id, _)| id)
        .collect())
}

/// The CPU set ids of processor group 0 outside [`fast_sets`]: the
/// efficiency cores of a processor that mixes core kinds, or the cores
/// away from the largest last-level cache where only the caches differ;
/// empty where `fast_sets` is, as a preference would change nothing.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets.
pub fn other_sets() -> SysResult<Vec<u32>> {
    let fast = fast_sets()?;
    if fast.is_empty() {
        return Ok(Vec::new());
    }
    Ok(cpu_sets_of_groups()?
        .into_iter()
        .filter(|&(id, _, group)| group == 0 && !fast.contains(&id))
        .map(|(id, _, _)| id)
        .collect())
}

/// The CPU set ids of the group whose last-level cache is the largest,
/// among `groups`, each a cache's bytes and the CPU set ids sharing it;
/// empty where every cache has the same bytes, or there is one or none.
pub fn largest(groups: &[(u32, Vec<u32>)]) -> Vec<u32> {
    let Some(most) = groups.iter().map(|&(bytes, _)| bytes).max() else {
        return Vec::new();
    };
    if groups.iter().all(|&(bytes, _)| bytes == most) {
        return Vec::new();
    }
    groups
        .iter()
        .find(|&&(bytes, _)| bytes == most)
        .map_or_else(Vec::new, |(_, ids)| ids.clone())
}

/// The CPU set ids of the first die, the one holding the lowest id, among
/// `groups`, each a cache's bytes and the CPU set ids sharing it, where
/// there are two or more caches all of one size and that die has
/// [`ONE_DIE_LEAST`] logical processors or more; empty otherwise.
fn one_die(groups: &[(u32, Vec<u32>)]) -> Vec<u32> {
    let Some(&(bytes, _)) = groups.first() else {
        return Vec::new();
    };
    if groups.len() < 2 || groups.iter().any(|&(other, _)| other != bytes) {
        return Vec::new();
    }
    groups
        .iter()
        .filter(|(_, ids)| !ids.is_empty())
        .min_by_key(|(_, ids)| ids.iter().min().copied().unwrap_or(u32::MAX))
        .filter(|(_, ids)| ids.len() >= ONE_DIE_LEAST)
        .map_or_else(Vec::new, |(_, ids)| ids.clone())
}

/// Processor group 0's last-level caches, for the plan's log line: each
/// one's bytes and the CPU set ids of the logical processors sharing it.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets or the caches.
pub fn cache_dies() -> SysResult<Vec<(u32, Vec<u32>)>> {
    cache_groups()
}

/// Processor group 0's last-level caches: each one's bytes and the CPU set
/// ids of the logical processors sharing it.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets or the caches.
fn cache_groups() -> SysResult<Vec<(u32, Vec<u32>)>> {
    let caches = last_level_caches()?;
    let mut groups: Vec<(u32, Vec<u32>)> = caches
        .iter()
        .map(|&(bytes, _)| (bytes, Vec::new()))
        .collect();
    for record in cpu_set_records()? {
        if group_of(&record) != 0 {
            continue;
        }
        let bit = 1_u64 << (logical_of(&record) & 63);
        if let Some(at) = caches.iter().position(|&(_, mask)| mask & bit != 0) {
            groups[at].1.push(id_of(&record));
        }
    }
    Ok(groups)
}

/// Processor group 0's caches of the last level: each one's bytes and the
/// mask of the logical processors sharing it.
///
/// # Errors
///
/// Returns an error when Windows cannot report the caches.
fn last_level_caches() -> SysResult<Vec<(u32, u64)>> {
    let mut needed = 0_u32;
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationCache, None, &raw mut needed) };
    let words = usize::try_from(needed).unwrap_or(0).div_ceil(8);
    let mut buffer = vec![0_u64; words];
    let pointer = buffer
        .as_mut_ptr()
        .cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
    unsafe { GetLogicalProcessorInformationEx(RelationCache, Some(pointer), &raw mut needed) }
        .map_err(|source| SysError::new("GetLogicalProcessorInformationEx", source))?;
    let bytes: Vec<u8> = buffer.iter().flat_map(|word| word.to_le_bytes()).collect();
    let mut found: Vec<(u8, u32, u64)> = Vec::new();
    let mut offset = 0_usize;
    while let Some(entry) = bytes.get(offset..) {
        let Some(size) = entry
            .get(4..8)
            .and_then(|raw| raw.try_into().ok())
            .map(u32::from_le_bytes)
            .and_then(|size| usize::try_from(size).ok())
            .filter(|&size| size > 0)
        else {
            break;
        };
        if let Some(cache) = read_cache(entry) {
            found.push(cache);
        }
        offset += size;
    }
    let deepest = found
        .iter()
        .map(|&(level, _, _)| level)
        .max()
        .unwrap_or_default();
    Ok(found
        .into_iter()
        .filter(|&(level, _, _)| level == deepest)
        .map(|(_, bytes, mask)| (bytes, mask))
        .collect())
}

/// One cache record of group 0 from the start of `bytes`: its level, its
/// bytes and the mask of the logical processors sharing it; none for a
/// record too short or of another group.
fn read_cache(bytes: &[u8]) -> Option<(u8, u32, u64)> {
    let size = size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
    if bytes.len() < size {
        return None;
    }
    let mut record = SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX::default();
    let destination = (&raw mut record).cast::<u8>();
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), destination, size) };
    if record.Relationship != RelationCache {
        return None;
    }
    let cache = unsafe { record.Anonymous.Cache };
    let affinity = unsafe { cache.Anonymous.GroupMask };
    (affinity.Group == 0).then(|| {
        (
            cache.Level,
            cache.CacheSize,
            u64::try_from(affinity.Mask).unwrap_or(0),
        )
    })
}

/// Sets the calling thread's priority to `level`, from -2 (lowest) to 2
/// (highest), 0 being normal; levels outside are taken as the nearest
/// end.
///
/// # Errors
///
/// Returns an error when Windows refuses it.
pub fn set_current_thread_level(level: i32) -> SysResult<()> {
    let thread = unsafe { GetCurrentThread() };
    unsafe { SetThreadPriority(thread, THREAD_PRIORITY(level.clamp(-2, 2))) }
        .map_err(|source| SysError::new("SetThreadPriority", source))
}

/// Keeps the calling thread on the CPU sets `sets`; any processor when
/// `sets` is empty.
///
/// # Errors
///
/// Returns an error when Windows refuses the sets.
pub fn keep_current_thread_on(sets: &[u32]) -> SysResult<()> {
    keep_thread_on(unsafe { GetCurrentThread() }, sets)
}

/// Keeps `thread`, a handle with the right to set its limited information,
/// on the CPU sets `sets`; on the process's default sets when `sets` is
/// empty.
///
/// # Errors
///
/// Returns an error when Windows refuses the sets.
pub fn keep_thread_on(thread: HANDLE, sets: &[u32]) -> SysResult<()> {
    if crate::layer::placement_skipped() {
        return Err(SysError::left_to_linux("SetThreadSelectedCpuSets"));
    }
    unsafe { SetThreadSelectedCpuSets(thread, sets) }
        .ok()
        .map_err(|source| SysError::new("SetThreadSelectedCpuSets", source))
}

/// Holds the calling thread to the logical processors `mask` of group
/// `group`, a limit Windows keeps even while they are parked, where it
/// lets a thread's CPU sets go: the mask it had before.
///
/// # Errors
///
/// Returns an error when Windows refuses the mask.
pub fn hold_current_thread_to(group: u16, mask: u64) -> SysResult<u64> {
    if crate::layer::placement_skipped() {
        return Err(SysError::left_to_linux("SetThreadGroupAffinity"));
    }
    let thread = unsafe { GetCurrentThread() };
    let asked = GROUP_AFFINITY {
        Mask: usize::try_from(mask).unwrap_or(usize::MAX),
        Group: group,
        Reserved: [0; 3],
    };
    let mut before = GROUP_AFFINITY::default();
    unsafe { SetThreadGroupAffinity(thread, &raw const asked, Some(&raw mut before)) }
        .ok()
        .map_err(|source| SysError::new("SetThreadGroupAffinity", source))?;
    Ok(before.Mask as u64)
}

/// The CPU sets the calling thread keeps to; empty when it keeps to the
/// process's default sets.
///
/// # Errors
///
/// Returns an error when Windows does not say.
pub fn current_thread_sets() -> SysResult<Vec<u32>> {
    if crate::layer::placement_skipped() {
        return Ok(Vec::new());
    }
    let thread = unsafe { GetCurrentThread() };
    let mut needed = 0_u32;
    let none = unsafe { GetThreadSelectedCpuSets(thread, None, &raw mut needed) };
    if none.as_bool() || needed == 0 {
        return Ok(Vec::new());
    }
    let mut sets = vec![0_u32; usize::try_from(needed).unwrap_or(0)];
    unsafe { GetThreadSelectedCpuSets(thread, Some(&mut sets), &raw mut needed) }
        .ok()
        .map_err(|source| SysError::new("GetThreadSelectedCpuSets", source))?;
    sets.truncate(usize::try_from(needed).unwrap_or(0));
    Ok(sets)
}

/// The calling thread's group and logical processor in it, where it runs
/// now: the placement tests ask it where a thread landed, and the list
/// threads' line counts their time by the kind of core.
#[must_use]
pub fn current_processor() -> (u16, u8) {
    let number = unsafe { windows::Win32::System::Threading::GetCurrentProcessorNumberEx() };
    (number.Group, number.Number)
}

/// The id of the thread `thread` names; 0 when the handle lacks the right
/// to ask.
pub fn thread_id(thread: HANDLE) -> u32 {
    unsafe { GetThreadId(thread) }
}

/// The calling thread's id.
pub fn current_thread_id() -> u32 {
    unsafe { GetCurrentThreadId() }
}

/// Lets Windows raise `thread`'s priority for a while as it wakes from a
/// wait (`boosts`), or never.
///
/// # Errors
///
/// Returns an error when Windows refuses it.
pub fn set_thread_boosts(thread: HANDLE, boosts: bool) -> SysResult<()> {
    unsafe { SetThreadPriorityBoost(thread, !boosts) }
        .map_err(|source| SysError::new("SetThreadPriorityBoost", source))
}

/// [`set_thread_boosts`] for the thread of id `id` in any process this one
/// may set.
///
/// # Errors
///
/// Returns an error when Windows does not open the thread or refuses it.
pub fn set_boosts_of(id: u32, boosts: bool) -> SysResult<()> {
    let thread = unsafe { OpenThread(THREAD_SET_LIMITED_INFORMATION, false, id) }
        .map_err(|source| SysError::new("OpenThread", source))?;
    let set = set_thread_boosts(thread, boosts);
    let _ = unsafe { CloseHandle(thread) };
    set
}

/// Whether Windows may raise `thread`'s priority as it wakes; none when it
/// does not say.
pub fn thread_boosts(thread: HANDLE) -> Option<bool> {
    let mut disabled = BOOL::default();
    unsafe { GetThreadPriorityBoost(thread, &raw mut disabled) }.ok()?;
    Some(!disabled.as_bool())
}

/// A logical processor's CPU set, as placement reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuSet {
    /// The set's id, as the CPU set calls take it.
    pub id: u32,
    /// Its processor group.
    pub group: u16,
    /// Its core in the group, the same for every logical processor of one
    /// core.
    pub core: u8,
    /// Its logical processor in the group.
    pub logical: u8,
    /// Its last-level cache in the group.
    pub cache: u8,
    /// Its efficiency class: the higher, the faster.
    pub class: u8,
    /// Windows' flags for it, [`ALLOCATED`] and `REALTIME` (8) among them.
    pub flags: u8,
}

/// A flag of [`CpuSet`]: the set is allocated to some processes alone.
pub const ALLOCATED: u8 = 2;

/// A flag of [`CpuSet`]: the set is kept for real-time work.
pub(crate) const REALTIME: u8 = 8;

/// The fewest cores a core is kept out of for one thread.
const KEPT_OUT_OF: usize = 6;

/// The fewest cores in all a processor of one core kind needs before a
/// core is kept for one thread.
const KEPT_ON_UNIFORM: usize = 8;

/// Every logical processor's CPU set, in Windows' order.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets.
pub fn cpu_set_list() -> SysResult<Vec<CpuSet>> {
    Ok(cpu_set_records()?.iter().map(cpu_set_of).collect())
}

/// The [`CpuSet`] of a record of type `CpuSetInformation`.
fn cpu_set_of(record: &SYSTEM_CPU_SET_INFORMATION) -> CpuSet {
    let set = unsafe { record.Anonymous.CpuSet };
    CpuSet {
        id: set.Id,
        group: set.Group,
        core: set.CoreIndex,
        logical: set.LogicalProcessorIndex,
        cache: set.LastLevelCacheIndex,
        class: set.EfficiencyClass,
        flags: unsafe { set.Anonymous1.AllFlags },
    }
}

/// The core one thread is to have to itself, both its logical processors,
/// as the ids of their CPU sets, from the processor's `sets` and its fast
/// sets `fast` ([`fast_sets`]). It is taken among group 0's cores of the
/// fast sets, or where there are none among those sharing core 0's
/// last-level cache, when there are six or more of them, each with two
/// logical processors, and the processor mixes core kinds or has eight
/// cores or more in all: the one of the highest index, never core 0,
/// passing over cores whose sets are allocated to some processes alone or
/// kept for real-time work. None otherwise: a core of one logical
/// processor has no second one to keep free.
pub fn kept_core(sets: &[CpuSet], fast: &[u32]) -> Option<Vec<u32>> {
    let group: Vec<&CpuSet> = sets.iter().filter(|set| set.group == 0).collect();
    let first = *group.iter().find(|set| set.logical == 0)?;
    let hybrid = group.iter().any(|set| set.class != first.class);
    let cores = |chosen: &dyn Fn(&CpuSet) -> bool| {
        let mut cores: Vec<u8> = group
            .iter()
            .filter(|set| chosen(set))
            .map(|set| set.core)
            .collect();
        cores.sort_unstable();
        cores.dedup();
        cores
    };
    let all = cores(&|_| true);
    let candidates = if fast.is_empty() {
        cores(&|set| set.cache == first.cache)
    } else {
        cores(&|set| fast.contains(&set.id))
    };
    let paired = |core: &u8| group.iter().filter(|set| set.core == *core).count() >= 2;
    if candidates.len() < KEPT_OUT_OF
        || !(hybrid || all.len() >= KEPT_ON_UNIFORM)
        || !candidates.iter().all(paired)
    {
        return None;
    }
    let free = |core: u8| {
        group
            .iter()
            .filter(|set| set.core == core)
            .all(|set| set.flags & (ALLOCATED | REALTIME) == 0)
    };
    let core = candidates
        .iter()
        .rev()
        .copied()
        .find(|&core| core != first.core && free(core))?;
    Some(
        group
            .iter()
            .filter(|set| set.core == core)
            .map(|set| set.id)
            .collect(),
    )
}

/// Has Windows run the calling thread for efficiency when `eco` (its
/// lowest clocks, efficiency cores first where it has them), or as it
/// chooses otherwise.
///
/// # Errors
///
/// Returns an error when Windows refuses it.
pub fn set_current_thread_eco(eco: bool) -> SysResult<()> {
    if crate::layer::placement_skipped() {
        return Err(SysError::left_to_linux("SetThreadInformation"));
    }
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if eco {
            THREAD_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
    };
    let size = u32::try_from(size_of::<THREAD_POWER_THROTTLING_STATE>()).unwrap_or(0);
    let thread = unsafe { GetCurrentThread() };
    unsafe {
        SetThreadInformation(
            thread,
            ThreadPowerThrottling,
            (&raw const state).cast(),
            size,
        )
    }
    .map_err(|source| SysError::new("SetThreadInformation", source))
}

/// Has Windows prefer logical processor `number` of group `group` for the
/// calling thread, running it there when that processor is free and
/// anywhere it may otherwise.
///
/// # Errors
///
/// Returns an error when Windows refuses it.
pub fn set_current_thread_ideal(group: u16, number: u8) -> SysResult<()> {
    if crate::layer::placement_skipped() {
        return Err(SysError::left_to_linux("SetThreadIdealProcessorEx"));
    }
    let ideal = windows::Win32::System::Kernel::PROCESSOR_NUMBER {
        Group: group,
        Number: number,
        Reserved: 0,
    };
    let thread = unsafe { GetCurrentThread() };
    unsafe { SetThreadIdealProcessorEx(thread, &raw const ideal, None) }
        .map_err(|source| SysError::new("SetThreadIdealProcessorEx", source))
}

/// Processor time so far, in units of 100 nanoseconds: this process's,
/// and the PC's processors' busy and in all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Times {
    /// This process's time, kernel and user, on all its threads.
    pub process: u64,
    /// The PC's processors' busy time: kernel and user less idle.
    pub busy: u64,
    /// The PC's processors' time in all: kernel and user.
    pub total: u64,
}

/// `time` as one count.
fn count(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// The processor time so far; none when Windows does not give it.
pub fn times() -> Option<Times> {
    let mut spent = [FILETIME::default(); 4];
    let [creation, exit, kernel, user] = &mut spent;
    let process = unsafe { GetCurrentProcess() };
    unsafe { GetProcessTimes(process, creation, exit, kernel, user) }.ok()?;
    let mut system = [FILETIME::default(); 3];
    let [idle, system_kernel, system_user] = &mut system;
    let (idle, system_kernel, system_user) = (
        std::ptr::from_mut(idle),
        std::ptr::from_mut(system_kernel),
        std::ptr::from_mut(system_user),
    );
    unsafe { GetSystemTimes(Some(idle), Some(system_kernel), Some(system_user)) }.ok()?;
    let total = count(system[1]).saturating_add(count(system[2]));
    Some(Times {
        process: count(spent[2]).saturating_add(count(spent[3])),
        busy: total.saturating_sub(count(system[0])),
        total,
    })
}

/// A thread's processor time, read from any thread.
#[derive(Debug)]
pub struct ThreadClock(HANDLE);

unsafe impl Send for ThreadClock {}

unsafe impl Sync for ThreadClock {}

impl ThreadClock {
    /// The calling thread's clock.
    ///
    /// # Errors
    ///
    /// Returns an error when Windows does not open the thread.
    pub fn current() -> SysResult<Self> {
        let id = current_thread_id();
        unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, id) }
            .map(Self)
            .map_err(|source| SysError::new("OpenThread", source))
    }

    /// The processor time the thread has had so far, kernel and user, in
    /// units of 100 nanoseconds; none when Windows does not say.
    pub fn spent(&self) -> Option<u64> {
        let mut spent = [FILETIME::default(); 4];
        let [creation, exit, kernel, user] = &mut spent;
        unsafe { GetThreadTimes(self.0, creation, exit, kernel, user) }.ok()?;
        Some(count(spent[2]).saturating_add(count(spent[3])))
    }
}

impl Drop for ThreadClock {
    /// Closes the thread's handle.
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// How eagerly the scheduler runs a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    /// Only on processors nothing else wants.
    Idle,
    /// Behind ordinary threads.
    BelowNormal,
    /// As ordinary threads.
    Normal,
    /// Ahead of ordinary threads.
    AboveNormal,
}

/// Sets the calling thread's priority.
///
/// # Errors
///
/// Returns an error when Windows refuses it.
pub fn set_current_thread_priority(priority: Priority) -> SysResult<()> {
    let level = match priority {
        Priority::Idle => THREAD_PRIORITY_IDLE,
        Priority::BelowNormal => THREAD_PRIORITY_BELOW_NORMAL,
        Priority::Normal => THREAD_PRIORITY_NORMAL,
        Priority::AboveNormal => THREAD_PRIORITY_ABOVE_NORMAL,
    };
    let thread = unsafe { GetCurrentThread() };
    unsafe { SetThreadPriority(thread, level) }
        .map_err(|source| SysError::new("SetThreadPriority", source))
}

/// A thread as Windows runs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadPlacement {
    /// Its id.
    pub id: u32,
    /// Its priority level, as `SetThreadPriority` takes it.
    pub priority: i32,
    /// The processors of its group it may run on; zero when Windows does
    /// not say.
    pub processors: u64,
}

/// The calling thread as Windows runs it.
#[must_use]
pub fn current_thread() -> ThreadPlacement {
    let thread = unsafe { GetCurrentThread() };
    let mut affinity = GROUP_AFFINITY::default();
    let known = unsafe { GetThreadGroupAffinity(thread, &raw mut affinity) }.as_bool();
    ThreadPlacement {
        id: unsafe { GetCurrentThreadId() },
        priority: unsafe { GetThreadPriority(thread) },
        processors: if known { affinity.Mask as u64 } else { 0 },
    }
}

/// The id and efficiency class of every logical processor's CPU set.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets.
fn cpu_sets() -> SysResult<Vec<(u32, u32)>> {
    Ok(cpu_sets_of_groups()?
        .into_iter()
        .map(|(id, class, _)| (id, class))
        .collect())
}

/// The id, efficiency class and processor group of every logical
/// processor's CPU set.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets.
fn cpu_sets_of_groups() -> SysResult<Vec<(u32, u32, u16)>> {
    Ok(cpu_set_records()?
        .iter()
        .map(|record| {
            (
                id_of(record),
                u32::from(efficiency_class_of(record)),
                group_of(record),
            )
        })
        .collect())
}

/// The processor's physical cores: the cores the logical processors' CPU
/// sets name, each counted once however many logical processors it runs.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets.
pub fn cores() -> SysResult<usize> {
    let mut cores: Vec<(u16, u8)> = cpu_set_records()?
        .iter()
        .map(|record| (group_of(record), core_of(record)))
        .collect();
    cores.sort_unstable();
    cores.dedup();
    Ok(cores.len())
}

/// The processor's base clock in megahertz, as Windows reads it from the
/// first processor at start; none when it does not say.
pub fn base_megahertz() -> Option<u32> {
    crate::registry::read_dword(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "~MHz")
        .filter(|&megahertz| megahertz > 0)
}

/// Every logical processor's CPU set record.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets.
fn cpu_set_records() -> SysResult<Vec<SYSTEM_CPU_SET_INFORMATION>> {
    let buffer = cpu_set_buffer()?;
    let bytes: Vec<u8> = buffer.iter().flat_map(|word| word.to_le_bytes()).collect();
    let mut records = Vec::new();
    let mut offset = 0_usize;
    while let Some(entry) = bytes.get(offset..) {
        let Some(size) = entry
            .get(..4)
            .and_then(|raw| raw.try_into().ok())
            .map(u32::from_le_bytes)
        else {
            break;
        };
        let Ok(size) = usize::try_from(size) else {
            break;
        };
        if size == 0 {
            break;
        }
        if let Some(record) = read_cpu_set(entry)
            && record.Type == CpuSetInformation
        {
            records.push(record);
        }
        offset += size;
    }
    Ok(records)
}

/// The raw CPU set information, in a buffer of 64-bit words so that every
/// record is suitably aligned.
///
/// # Errors
///
/// Returns an error when Windows refuses the request.
fn cpu_set_buffer() -> SysResult<Vec<u64>> {
    if crate::layer::placement_skipped() {
        return Err(SysError::left_to_linux("GetSystemCpuSetInformation"));
    }
    let mut needed = 0_u32;
    let _ = unsafe { GetSystemCpuSetInformation(None, 0, &raw mut needed, None, None) };
    let words = usize::try_from(needed).unwrap_or(0).div_ceil(8);
    let mut buffer = vec![0_u64; words];
    let length = u32::try_from(words * 8).unwrap_or(u32::MAX);
    let pointer = buffer.as_mut_ptr().cast::<SYSTEM_CPU_SET_INFORMATION>();
    unsafe { GetSystemCpuSetInformation(Some(pointer), length, &raw mut needed, None, None) }
        .ok()
        .map_err(|source| SysError::new("GetSystemCpuSetInformation", source))?;
    Ok(buffer)
}

/// One CPU set record from the start of `bytes`, if enough bytes remain.
fn read_cpu_set(bytes: &[u8]) -> Option<SYSTEM_CPU_SET_INFORMATION> {
    let size = size_of::<SYSTEM_CPU_SET_INFORMATION>();
    (bytes.len() >= size).then(|| {
        let mut record = SYSTEM_CPU_SET_INFORMATION::default();
        let destination = (&raw mut record).cast::<u8>();
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), destination, size) };
        record
    })
}

/// The efficiency class of a CPU set record of type `CpuSetInformation`.
fn efficiency_class_of(record: &SYSTEM_CPU_SET_INFORMATION) -> u8 {
    unsafe { record.Anonymous.CpuSet.EfficiencyClass }
}

/// The processor group of a CPU set record of type `CpuSetInformation`.
fn group_of(record: &SYSTEM_CPU_SET_INFORMATION) -> u16 {
    unsafe { record.Anonymous.CpuSet.Group }
}

/// The id of a CPU set record of type `CpuSetInformation`.
fn id_of(record: &SYSTEM_CPU_SET_INFORMATION) -> u32 {
    unsafe { record.Anonymous.CpuSet.Id }
}

/// The core within its group of a CPU set record of type
/// `CpuSetInformation`.
fn core_of(record: &SYSTEM_CPU_SET_INFORMATION) -> u8 {
    unsafe { record.Anonymous.CpuSet.CoreIndex }
}

/// The logical processor within its group of a CPU set record of type
/// `CpuSetInformation`.
fn logical_of(record: &SYSTEM_CPU_SET_INFORMATION) -> u8 {
    unsafe { record.Anonymous.CpuSet.LogicalProcessorIndex }
}

/// Every logical processor by its group and number in the group, with
/// whether it sits on one of the fastest cores; all of them do on a
/// processor of one core kind.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets.
pub fn fast_processors() -> SysResult<Vec<((u16, u8), bool)>> {
    let records = cpu_set_records()?;
    let fastest = records
        .iter()
        .map(efficiency_class_of)
        .max()
        .unwrap_or_default();
    Ok(records
        .iter()
        .map(|record| {
            (
                (group_of(record), logical_of(record)),
                efficiency_class_of(record) == fastest,
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{
        ALLOCATED, CpuSet, Extension, Priority, REALTIME, base_megahertz, brand, core_layout,
        cores, cpu_set_list, current_processor, current_thread, current_thread_id,
        current_thread_sets, efficiency_sets, fast_processors, fast_sets, hold_current_thread_to,
        keep_current_thread_on, kept_core, other_sets, set_current_thread_eco,
        set_current_thread_ideal, set_current_thread_level, set_current_thread_priority,
        set_thread_boosts, thread_boosts, thread_id, times,
    };

    /// The CPU sets of `cores` cores of class `class` in group `group`,
    /// `threads` logical processors each, numbered from `first` under the
    /// last-level cache `cache`; each core's index is its first logical
    /// processor's and each set's id 256 more than its processor's, as
    /// Windows numbers them.
    fn sets_of(group: u16, first: u8, cores: u8, threads: u8, class: u8, cache: u8) -> Vec<CpuSet> {
        (0..cores)
            .flat_map(|core| {
                (0..threads).map(move |thread| {
                    let logical = first + core * threads + thread;
                    CpuSet {
                        id: 256 + u32::from(group) * 256 + u32::from(logical),
                        group,
                        core: first + core * threads,
                        logical,
                        cache,
                        class,
                        flags: 0,
                    }
                })
            })
            .collect()
    }

    /// The ids of `sets` of class `class`.
    fn ids_of_class(sets: &[CpuSet], class: u8) -> Vec<u32> {
        sets.iter()
            .filter(|set| set.class == class)
            .map(|set| set.id)
            .collect()
    }

    /// The ids of `sets` under the cache `cache`.
    fn ids_under(sets: &[CpuSet], cache: u8) -> Vec<u32> {
        sets.iter()
            .filter(|set| set.cache == cache)
            .map(|set| set.id)
            .collect()
    }

    /// An i9-14900HX: eight performance cores of two logical processors
    /// (0 to 15) and sixteen efficiency cores (16 to 31) under one cache.
    fn raptor_lake_hx() -> Vec<CpuSet> {
        let mut sets = sets_of(0, 0, 8, 2, 1, 0);
        sets.extend(sets_of(0, 16, 16, 1, 0, 0));
        sets
    }

    /// A hybrid processor keeps its last performance core, both its
    /// logical processors, for one thread; one with fewer than six fast
    /// cores, or with one logical processor a core, keeps none.
    #[test]
    fn hybrid_processors_keep_their_last_fast_core() {
        let hx = raptor_lake_hx();
        assert_eq!(kept_core(&hx, &ids_of_class(&hx, 1)), Some(vec![270, 271]));
        let mut six = sets_of(0, 0, 6, 2, 1, 0);
        six.extend(sets_of(0, 12, 4, 1, 0, 0));
        assert_eq!(
            kept_core(&six, &ids_of_class(&six, 1)),
            Some(vec![266, 267])
        );
        let mut four = sets_of(0, 0, 4, 2, 1, 0);
        four.extend(sets_of(0, 8, 4, 1, 0, 0));
        assert_eq!(kept_core(&four, &ids_of_class(&four, 1)), None);
        let mut single = sets_of(0, 0, 8, 1, 1, 0);
        single.extend(sets_of(0, 8, 16, 1, 0, 0));
        assert_eq!(kept_core(&single, &ids_of_class(&single, 1)), None);
    }

    /// A processor of one core kind keeps a core only with eight cores or
    /// more of two logical processors: six alike keep none, nor eight of one
    /// each; eight under one cache keep the last; two dies keep the last core
    /// of the larger cache's die, or of core 0's where the caches are alike.
    #[test]
    fn uniform_processors_keep_a_core_from_eight() {
        let six = sets_of(0, 0, 6, 2, 0, 0);
        assert_eq!(kept_core(&six, &[]), None);
        let eight = sets_of(0, 0, 8, 2, 0, 0);
        assert_eq!(kept_core(&eight, &[]), Some(vec![270, 271]));
        assert_eq!(kept_core(&sets_of(0, 0, 8, 1, 0, 0), &[]), None);
        let mut stacked = sets_of(0, 0, 8, 2, 0, 0);
        stacked.extend(sets_of(0, 16, 8, 2, 0, 16));
        let larger = ids_under(&stacked, 0);
        assert_eq!(kept_core(&stacked, &larger), Some(vec![270, 271]));
        assert_eq!(kept_core(&stacked, &[]), Some(vec![270, 271]));
    }

    /// Cores allocated to some processes alone or kept for real-time work
    /// are passed over, core 0 is never kept, and other groups' sets count
    /// for nothing.
    #[test]
    fn kept_cores_pass_over_taken_ones() {
        let fast_of = |sets: &[CpuSet]| ids_of_class(sets, 1);
        let mut allocated = raptor_lake_hx();
        allocated[14].flags = ALLOCATED;
        assert_eq!(
            kept_core(&allocated, &fast_of(&allocated)),
            Some(vec![268, 269])
        );
        let mut realtime = raptor_lake_hx();
        for set in realtime
            .iter_mut()
            .filter(|set| (12..16).contains(&set.logical))
        {
            set.flags = REALTIME;
        }
        assert_eq!(
            kept_core(&realtime, &fast_of(&realtime)),
            Some(vec![266, 267])
        );
        let mut only_core_zero = raptor_lake_hx();
        for set in only_core_zero
            .iter_mut()
            .filter(|set| (2..16).contains(&set.logical))
        {
            set.flags = ALLOCATED;
        }
        assert_eq!(kept_core(&only_core_zero, &fast_of(&only_core_zero)), None);
        let mut grouped = raptor_lake_hx();
        grouped.extend(sets_of(1, 0, 8, 2, 1, 0));
        let fast: Vec<u32> = grouped
            .iter()
            .filter(|set| set.group == 0 && set.class == 1)
            .map(|set| set.id)
            .collect();
        assert_eq!(kept_core(&grouped, &fast), Some(vec![270, 271]));
        assert_eq!(kept_core(&[], &[]), None);
    }

    /// This PC's sets are read whole, each id once, and whatever core it
    /// keeps is two processors at most, all of group 0.
    #[test]
    fn reads_this_pcs_sets() {
        if crate::layer::placement_skipped() {
            return;
        }
        let sets = cpu_set_list().unwrap();
        assert_eq!(sets.len(), core_layout().unwrap().logical);
        let mut ids: Vec<u32> = sets.iter().map(|set| set.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), sets.len());
        if let Some(kept) = kept_core(&sets, &fast_sets().unwrap()) {
            assert!(!kept.is_empty() && kept.len() <= 2, "{kept:?}");
            assert!(
                kept.iter()
                    .all(|id| sets.iter().any(|set| set.id == *id && set.group == 0))
            );
        }
    }

    /// A thread kept to one processor's set reads that set back, reads
    /// none once let go, and its wake boosts can be turned off and on; its
    /// id is known by its handle, and where it runs is a processor of the
    /// PC's.
    #[test]
    fn keeps_a_thread_and_its_boosts() {
        if crate::layer::placement_skipped() {
            return;
        }
        std::thread::spawn(|| {
            let sets = cpu_set_list().unwrap();
            let last = *sets.iter().rfind(|set| set.group == 0).unwrap();
            keep_current_thread_on(&[last.id]).unwrap();
            assert_eq!(current_thread_sets().unwrap(), [last.id]);
            let (group, logical) = current_processor();
            assert!(
                sets.iter()
                    .any(|set| set.group == group && set.logical == logical)
            );
            keep_current_thread_on(&[]).unwrap();
            assert_eq!(current_thread_sets().unwrap(), [] as [u32; 0]);
            let whole = current_thread().processors;
            assert_eq!(hold_current_thread_to(0, whole).unwrap(), whole);
            let thread = unsafe { windows::Win32::System::Threading::GetCurrentThread() };
            assert_eq!(thread_id(thread), current_thread_id());
            set_thread_boosts(thread, false).unwrap();
            assert_eq!(thread_boosts(thread), Some(false));
            set_thread_boosts(thread, true).unwrap();
            assert_eq!(thread_boosts(thread), Some(true));
        })
        .join()
        .unwrap();
    }

    /// `threads` new threads, each keeping to the sets `keep` and held to
    /// group 0's processors `hold` unless they are empty, that meet at `go`
    /// and then spin for 300 ms: each gives the logical processors of group
    /// 0 it ran on.
    fn ran_on(
        threads: usize,
        (keep, hold): (&'static [u32], u64),
        go: &'static std::sync::Barrier,
    ) -> Vec<std::thread::JoinHandle<Vec<u8>>> {
        (0..threads)
            .map(|_| {
                std::thread::spawn(move || {
                    if !keep.is_empty() {
                        keep_current_thread_on(keep).unwrap();
                    }
                    if hold != 0 {
                        hold_current_thread_to(0, hold).unwrap();
                    }
                    go.wait();
                    let began = std::time::Instant::now();
                    let mut seen = Vec::new();
                    while began.elapsed() < std::time::Duration::from_millis(300) {
                        let (group, logical) = current_processor();
                        if group == 0 {
                            seen.push(logical);
                        }
                        for _ in 0..256 {
                            std::hint::spin_loop();
                        }
                    }
                    seen
                })
            })
            .collect()
    }

    /// The child of [`threads_keep_to_the_process_default`], run only with
    /// `RAVANA_TEST_DEFAULT_SETS=1`, as the default is the whole process's:
    /// with group 0's last core left out of the default, threads keeping to
    /// no sets of their own, one started before the default was set among
    /// them, never run there, and a thread keeping to that core's sets and
    /// held to its processors runs there, parked or not; the default is
    /// cleared at the end.
    #[test]
    fn default_sets_child() {
        if std::env::var("RAVANA_TEST_DEFAULT_SETS").as_deref() != Ok("1")
            || crate::layer::placement_skipped()
        {
            return;
        }
        let sets = cpu_set_list().unwrap();
        let group: Vec<CpuSet> = sets.into_iter().filter(|set| set.group == 0).collect();
        let first = group.iter().find(|set| set.logical == 0).unwrap().core;
        let last = group.iter().map(|set| set.core).max().unwrap();
        if last == first {
            return;
        }
        let kept: &'static [u32] = Box::leak(
            group
                .iter()
                .filter(|set| set.core == last)
                .map(|set| set.id)
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        let kept_logical: Vec<u8> = group
            .iter()
            .filter(|set| set.core == last)
            .map(|set| set.logical)
            .collect();
        let hold = kept_logical
            .iter()
            .fold(0_u64, |mask, logical| mask | (1 << logical));
        let mut rest: Vec<u32> = group
            .iter()
            .map(|set| set.id)
            .filter(|id| !kept.contains(id))
            .collect();
        rest.sort_unstable();
        let go: &'static std::sync::Barrier = Box::leak(Box::new(std::sync::Barrier::new(6)));
        let before = ran_on(1, (&[], 0), go);
        crate::process::set_default_sets(&rest).unwrap();
        let mut asked = crate::process::default_sets().unwrap();
        asked.sort_unstable();
        assert_eq!(asked, rest);
        let after = ran_on(3, (&[], 0), go);
        let holder = ran_on(1, (kept, hold), go);
        go.wait();
        for thread in before.into_iter().chain(after) {
            let seen = thread.join().unwrap();
            assert_ne!(seen, [] as [u8; 0]);
            assert!(
                seen.iter().all(|logical| !kept_logical.contains(logical)),
                "{seen:?}"
            );
        }
        let ran = holder.into_iter().next().unwrap().join().unwrap();
        let there = ran
            .iter()
            .filter(|logical| kept_logical.contains(logical))
            .count();
        assert!(there * 10 >= ran.len() * 9, "{there} of {}", ran.len());
        crate::process::set_default_sets(&[]).unwrap();
        assert_eq!(crate::process::default_sets().unwrap(), [] as [u32; 0]);
    }

    /// The process's default CPU sets hold every thread of it that keeps to
    /// none of its own, those started before among them, and leave a thread
    /// keeping to its own alone; run in a child of its own, ended after
    /// 30 s if it hangs.
    #[test]
    fn threads_keep_to_the_process_default() {
        let program = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(program)
            .args([
                "cpu::tests::default_sets_child",
                "--exact",
                "--test-threads=1",
            ])
            .env("RAVANA_TEST_DEFAULT_SETS", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let began = std::time::Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if began.elapsed() > std::time::Duration::from_secs(30) {
                let _ = child.kill();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert!(status.is_some_and(|status| status.success()), "{status:?}");
    }

    /// The sets outside the fastest are group 0's others where the fastest
    /// are told apart, none of them fast, and none where they are not; on
    /// a processor that mixes core kinds they are its efficiency cores.
    #[test]
    fn the_other_sets_are_the_rest() {
        if crate::layer::placement_skipped() {
            return;
        }
        let fast = fast_sets().unwrap();
        let other = other_sets().unwrap();
        assert!(other.iter().all(|set| !fast.contains(set)));
        let none: [u32; 0] = [];
        if fast.is_empty() {
            assert_eq!(other, none);
        }
        if core_layout().unwrap().is_hybrid() {
            let efficiency = efficiency_sets().unwrap();
            assert_ne!(other, none);
            assert!(other.iter().all(|set| efficiency.contains(set)));
        }
    }

    /// Under the compatibility layer no placement call is made: the CPU
    /// sets are not listed, a thread keeps to none, takes no ideal
    /// processor, no power state and no mask, and the process keeps no
    /// default sets and no throttling, each said as not supported; on its
    /// own thread, which takes the process to run under the layer.
    #[test]
    fn placement_is_left_to_linux_under_the_layer() {
        std::thread::spawn(|| {
            crate::layer::pretend(Some(true));
            if !crate::layer::placement_skipped() {
                return;
            }
            let left = |error: crate::SysError, call: &str| {
                assert_eq!(error.call, call);
                assert_eq!(
                    error.source.code(),
                    windows::Win32::Foundation::ERROR_CALL_NOT_IMPLEMENTED.to_hresult()
                );
            };
            left(cpu_set_list().unwrap_err(), "GetSystemCpuSetInformation");
            left(core_layout().unwrap_err(), "GetSystemCpuSetInformation");
            left(fast_sets().unwrap_err(), "GetSystemCpuSetInformation");
            left(fast_processors().unwrap_err(), "GetSystemCpuSetInformation");
            left(
                keep_current_thread_on(&[]).unwrap_err(),
                "SetThreadSelectedCpuSets",
            );
            left(
                hold_current_thread_to(0, 1).unwrap_err(),
                "SetThreadGroupAffinity",
            );
            left(
                set_current_thread_eco(false).unwrap_err(),
                "SetThreadInformation",
            );
            left(
                set_current_thread_ideal(0, 0).unwrap_err(),
                "SetThreadIdealProcessorEx",
            );
            assert_eq!(current_thread_sets().unwrap(), [] as [u32; 0]);
            left(
                crate::process::set_default_sets(&[]).unwrap_err(),
                "SetProcessDefaultCpuSets",
            );
            assert_eq!(crate::process::default_sets().unwrap(), [] as [u32; 0]);
            left(
                crate::process::keep_timers(true).unwrap_err(),
                "SetProcessInformation",
            );
            left(
                crate::process::run_quietly().unwrap_err(),
                "SetProcessInformation",
            );
            crate::layer::pretend(None);
        })
        .join()
        .unwrap();
    }

    /// The cores sharing the largest last-level cache are told apart only
    /// where the caches differ in size: a die of extra cache beside a plain
    /// one picks the first's, two alike dies and one cache pick none.
    #[test]
    fn the_largest_cache_wins_only_where_caches_differ() {
        use super::largest;
        let stacked = [(96 << 20, vec![0, 1, 2, 3]), (32 << 20, vec![4, 5, 6, 7])];
        assert_eq!(largest(&stacked), [0, 1, 2, 3]);
        let alike = [(32 << 20, vec![0, 1]), (32 << 20, vec![2, 3])];
        let none: [u32; 0] = [];
        assert_eq!(largest(&alike), none);
        assert_eq!(largest(&[(36 << 20, vec![0, 1, 2])]), none);
        assert_eq!(largest(&[]), none);
    }

    /// Where two caches or more are of one size, the die holding the lowest
    /// id is taken when it has fourteen logical processors or more, as on a
    /// processor of two eight-core dies; never where it has fewer, where
    /// the sizes differ or where there is one cache.
    #[test]
    fn one_die_of_alike_caches_takes_the_fast_work() {
        use super::{ONE_DIE_LEAST, one_die};
        let none: [u32; 0] = [];
        let second: Vec<u32> = (16..32).collect();
        let first: Vec<u32> = (0..16).collect();
        let two = [(32 << 20, second.clone()), (32 << 20, first.clone())];
        assert_eq!(one_die(&two), first);
        let twelve = [
            (32 << 20, (0..12).collect()),
            (32 << 20, (12..24).collect()),
        ];
        assert_eq!(one_die(&twelve), none, "a die of twelve is too few");
        let stacked = [(96 << 20, first.clone()), (32 << 20, second)];
        assert_eq!(
            one_die(&stacked),
            none,
            "unlike caches are the largest's to pick"
        );
        assert_eq!(one_die(&[(32 << 20, first)]), none);
        assert_eq!(one_die(&[]), none);
        assert_eq!(ONE_DIE_LEAST, 14);
    }

    /// Every logical processor is named once by its group and number, and
    /// as many sit on the fastest cores as the layout counts.
    #[test]
    fn each_processor_knows_its_core_kind() {
        if crate::layer::placement_skipped() {
            return;
        }
        let layout = core_layout().unwrap();
        let processors = fast_processors().unwrap();
        assert_eq!(processors.len(), layout.logical);
        let fast = processors.iter().filter(|&&(_, fast)| fast).count();
        assert_eq!(fast, layout.performance);
        let mut named: Vec<(u16, u8)> = processors.iter().map(|&(at, _)| at).collect();
        named.sort_unstable();
        named.dedup();
        assert_eq!(named.len(), layout.logical);
    }

    /// The processor times read, the PC's busy time within its total, and
    /// this process's time and the PC's total not going back after some
    /// work of this process's. The busy time may: Windows counts a
    /// processor's idle time apart from its kernel time, so the idle time
    /// taken from the total can run ahead between two reads.
    #[test]
    fn reads_processor_times() {
        let before = times().unwrap();
        assert!(before.busy <= before.total);
        let started = std::time::Instant::now();
        let mut spin = 0_u64;
        while started.elapsed() < std::time::Duration::from_millis(50) {
            spin = std::hint::black_box(spin.wrapping_add(1));
        }
        let after = times().unwrap();
        assert!(after.process > before.process);
        assert!(after.total >= before.total);
        assert!(after.busy <= after.total);
    }

    /// A thread's clock, read from another thread, grows by about the time
    /// it spun and not by the time it slept.
    #[test]
    fn a_thread_clock_counts_its_running_time() {
        let (clock, spun) = std::thread::spawn(|| {
            let clock = super::ThreadClock::current().unwrap();
            let began = clock.spent().unwrap();
            let started = std::time::Instant::now();
            let mut spin = 0_u64;
            while started.elapsed() < std::time::Duration::from_millis(100) {
                spin = std::hint::black_box(spin.wrapping_add(1));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            (clock, began)
        })
        .join()
        .unwrap();
        let ran = clock.spent().unwrap().saturating_sub(spun);
        assert!((500_000..=1_600_000).contains(&ran), "{ran}");
    }

    /// Every machine that builds Ravana has a brand string and the required
    /// extensions (the workspace targets x86-64-v3).
    #[test]
    fn this_machine_meets_the_baseline() {
        assert!(brand().is_some());
        assert!(
            Extension::REQUIRED
                .iter()
                .all(|extension| extension.is_supported())
        );
    }

    /// The layout counts add up and include at least one performance core.
    #[test]
    fn layout_is_consistent() {
        if crate::layer::placement_skipped() {
            return;
        }
        let layout = core_layout().unwrap();
        assert!(layout.logical > 0);
        assert!(layout.performance > 0);
        assert_eq!(layout.performance + layout.efficiency, layout.logical);
        assert_eq!(efficiency_sets().unwrap().len(), layout.efficiency);
        let cores = cores().unwrap();
        assert!(cores > 0 && cores <= layout.logical, "{cores}");
        assert!(cores >= layout.logical / 2, "{cores}");
        if let Some(megahertz) = base_megahertz() {
            assert!((400..=10_000).contains(&megahertz), "{megahertz}");
        }
    }

    /// A thread can be kept on the efficiency cores at a lower priority and
    /// run for efficiency, and let go again.
    #[test]
    fn places_threads() {
        if crate::layer::placement_skipped() {
            return;
        }
        std::thread::spawn(|| {
            keep_current_thread_on(&efficiency_sets().unwrap()).unwrap();
            set_current_thread_priority(Priority::BelowNormal).unwrap();
            set_current_thread_eco(true).unwrap();
            set_current_thread_eco(false).unwrap();
            set_current_thread_priority(Priority::Normal).unwrap();
            keep_current_thread_on(&[]).unwrap();
        })
        .join()
        .unwrap();
    }

    /// Group 0's fast sets are the performance cores of a hybrid processor
    /// and none on a uniform one; levels are clamped to -2..2.
    #[test]
    fn finds_fast_cores_and_sets_levels() {
        if !crate::layer::placement_skipped() {
            let layout = core_layout().unwrap();
            let fast = fast_sets().unwrap();
            if layout.is_hybrid() {
                assert!(!fast.is_empty() && fast.len() < layout.logical);
            }
        }
        std::thread::spawn(|| {
            set_current_thread_level(7).unwrap();
            assert_eq!(current_thread().priority, 2);
            set_current_thread_level(-1).unwrap();
            assert_eq!(current_thread().priority, -1);
            set_current_thread_level(-9).unwrap();
            assert_eq!(current_thread().priority, -2);
        })
        .join()
        .unwrap();
    }

    /// A thread is told as Windows runs it: its id, the priority it was
    /// given, idle's too, and processors to run on.
    #[test]
    fn tells_where_a_thread_runs() {
        std::thread::spawn(|| {
            set_current_thread_priority(Priority::AboveNormal).unwrap();
            let thread = current_thread();
            assert_ne!(thread.id, 0);
            assert_eq!(thread.priority, 1);
            assert_ne!(thread.processors, 0);
            set_current_thread_priority(Priority::Idle).unwrap();
            assert_eq!(current_thread().priority, -15);
        })
        .join()
        .unwrap();
    }
}
