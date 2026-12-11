//! Processor name, instruction set extensions, core layout, where and how
//! eagerly threads run, and the processor time the process and the PC
//! spent.

use std::arch::x86_64::__cpuid;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{
    CpuSetInformation, GROUP_AFFINITY, GetLogicalProcessorInformationEx,
    GetSystemCpuSetInformation, RelationCache, SYSTEM_CPU_SET_INFORMATION,
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetCurrentThreadId, GetProcessTimes, GetSystemTimes,
    GetThreadGroupAffinity, GetThreadPriority, SetThreadInformation, SetThreadPriority,
    SetThreadSelectedCpuSets, THREAD_POWER_THROTTLING_CURRENT_VERSION,
    THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE, THREAD_PRIORITY,
    THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_IDLE,
    THREAD_PRIORITY_NORMAL, ThreadPowerThrottling,
};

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

/// The CPU set ids of processor group 0's fastest cores, those of the
/// highest efficiency class; where every core there is of one kind, those
/// sharing the largest last-level cache when the caches differ in size,
/// as on a processor with a die of extra cache, unless
/// `RAVANA_LARGE_CACHE_CORES=0`; empty otherwise, where a preference would
/// change nothing.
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
        return Ok(largest(&cache_groups().unwrap_or_default()));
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
    let thread = unsafe { GetCurrentThread() };
    let sets = (!sets.is_empty()).then_some(sets);
    unsafe { SetThreadSelectedCpuSets(thread, sets.unwrap_or_default()) }
        .ok()
        .map_err(|source| SysError::new("SetThreadSelectedCpuSets", source))
}

/// Has Windows run the calling thread for efficiency when `eco` (its
/// lowest clocks, efficiency cores first where it has them), or as it
/// chooses otherwise.
///
/// # Errors
///
/// Returns an error when Windows refuses it.
pub fn set_current_thread_eco(eco: bool) -> SysResult<()> {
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
        Extension, Priority, base_megahertz, brand, core_layout, cores, current_thread,
        efficiency_sets, fast_processors, fast_sets, keep_current_thread_on, other_sets,
        set_current_thread_eco, set_current_thread_level, set_current_thread_priority, times,
    };

    /// The sets outside the fastest are group 0's others where the fastest
    /// are told apart, none of them fast, and none where they are not; on
    /// a processor that mixes core kinds they are its efficiency cores.
    #[test]
    fn the_other_sets_are_the_rest() {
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

    /// Every logical processor is named once by its group and number, and
    /// as many sit on the fastest cores as the layout counts.
    #[test]
    fn each_processor_knows_its_core_kind() {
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
    /// none going back after some work of this process's.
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
        assert!(after.total >= before.total && after.busy >= before.busy);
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
        let layout = core_layout().unwrap();
        let fast = fast_sets().unwrap();
        if layout.is_hybrid() {
            assert!(!fast.is_empty() && fast.len() < layout.logical);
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
