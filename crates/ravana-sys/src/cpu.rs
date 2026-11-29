//! Processor name, instruction set extensions and core layout.

use std::arch::x86_64::__cpuid;

use windows::Win32::System::SystemInformation::{
    CpuSetInformation, GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION,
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
    let classes = efficiency_classes()?;
    let fastest = classes.iter().copied().max().unwrap_or_default();
    let performance = classes.iter().filter(|&&class| class == fastest).count();
    Ok(CoreLayout {
        logical: classes.len(),
        performance,
        efficiency: classes.len() - performance,
    })
}

/// The efficiency class of every logical processor.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets.
fn efficiency_classes() -> SysResult<Vec<u32>> {
    let buffer = cpu_set_buffer()?;
    let bytes: Vec<u8> = buffer.iter().flat_map(|word| word.to_le_bytes()).collect();
    let mut classes = Vec::new();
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
            classes.push(u32::from(efficiency_class_of(&record)));
        }
        offset += size;
    }
    Ok(classes)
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

#[cfg(test)]
mod tests {
    use super::{Extension, brand, core_layout};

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
    }
}
