//! Samplers. Every distinct sampler the game describes becomes a pair in
//! the PC's sampler heap: the plain sampler at an even index and its
//! comparison form right after it. The console sampler descriptor (S#)
//! Ravana writes carries the even index in bits 29..12 of its last word,
//! where translated programs read it, and the hardware fields elsewhere.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPARISON_FUNC, D3D12_COMPARISON_FUNC_LESS_EQUAL, D3D12_COMPARISON_FUNC_NEVER,
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, D3D12_FILTER,
    D3D12_SAMPLER_DESC, D3D12_TEXTURE_ADDRESS_MODE, D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
    ID3D12DescriptorHeap,
};

use crate::host::host;

/// Entries of the PC sampler heap: the most a shader-visible one holds.
const ENTRIES: u32 = 2048;

/// Pairs the heap holds.
const PAIRS: u32 = ENTRIES / 2;

/// The bit of a PC filter that makes it anisotropic.
const ANISOTROPIC: u32 = 0x40;

/// The PC filter reduction that compares.
const COMPARISON: u32 = 1;

/// The PC filter reduction that takes the minimum.
const MINIMUM: u32 = 2;

/// The PC filter reduction that takes the maximum.
const MAXIMUM: u32 = 3;

/// The highest level of detail an S# holds, in its 4.8 fixed-point fields.
const MAX_FIXED_LOD: f32 = 4095.0 / 256.0;

/// The PC's lowest level-of-detail bias.
const MIN_BIAS: f32 = -16.0;

/// The PC's highest level-of-detail bias.
const MAX_BIAS: f32 = 15.99;

/// The console address mode of each PC one, from wrap to mirror once.
const ADDRESS_CODES: [u32; 5] = [0, 1, 2, 6, 3];

/// The PC address mode of each console clamp code: half-border modes take
/// the nearest the PC has.
const ADDRESS_MODES: [i32; 8] = [1, 2, 3, 5, 3, 5, 4, 5];

/// A sampler as the pair table keys it: every field of the PC
/// description, floats by their bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Key([u32; 13]);

impl Key {
    /// The key of `desc`.
    fn of(desc: &D3D12_SAMPLER_DESC) -> Self {
        let float = |value: f32| (value + 0.0).to_bits();
        Self([
            desc.Filter.0.cast_unsigned(),
            desc.AddressU.0.cast_unsigned(),
            desc.AddressV.0.cast_unsigned(),
            desc.AddressW.0.cast_unsigned(),
            float(desc.MipLODBias),
            desc.MaxAnisotropy,
            desc.ComparisonFunc.0.cast_unsigned(),
            float(desc.BorderColor[0]),
            float(desc.BorderColor[1]),
            float(desc.BorderColor[2]),
            float(desc.BorderColor[3]),
            float(desc.MinLOD),
            float(desc.MaxLOD),
        ])
    }
}

/// The PC sampler heap and the pairs made in it.
#[derive(Debug)]
pub(crate) struct Samplers {
    /// The shader-visible heap.
    heap: ID3D12DescriptorHeap,
    /// Its first entry.
    start: D3D12_CPU_DESCRIPTOR_HANDLE,
    /// Bytes between entries.
    increment: u32,
    /// Each sampler's pair, by its key.
    pairs: Mutex<HashMap<Key, u32>>,
    /// Whether the card filters anisotropically with point mips.
    anisotropic_point_mips: bool,
}

impl Samplers {
    /// The heap with pair 0 made: point sampling, clamped, comparing less
    /// or equal, which a zeroed S# names.
    fn new() -> Option<Self> {
        let host = host()?;
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
            NumDescriptors: ENTRIES,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap =
            unsafe { host.device().CreateDescriptorHeap(&raw const desc) }
                .inspect_err(|error| tracing::error!(target: "d3d12", %error, "no sampler heap"))
                .ok()?;
        let samplers = Self {
            start: unsafe { heap.GetCPUDescriptorHandleForHeapStart() },
            increment: unsafe {
                host.device()
                    .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER)
            },
            heap,
            pairs: Mutex::new(HashMap::new()),
            anisotropic_point_mips: host.capabilities().aniso_point_mip,
        };
        let fallback = D3D12_SAMPLER_DESC {
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D12_COMPARISON_FUNC_LESS_EQUAL,
            MaxLOD: MAX_FIXED_LOD,
            ..D3D12_SAMPLER_DESC::default()
        };
        samplers.write(0, &fallback);
        Some(samplers)
    }

    /// The shader-visible heap, for lists to bind.
    #[expect(dead_code, reason = "lists bind it once they record")]
    pub(crate) const fn heap(&self) -> &ID3D12DescriptorHeap {
        &self.heap
    }

    /// The pair of `desc`, made when new; pair 0 once the heap is full.
    fn pair(&self, desc: &D3D12_SAMPLER_DESC) -> u32 {
        let key = Key::of(desc);
        let mut pairs = self.pairs.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&pair) = pairs.get(&key) {
            return pair;
        }
        let Some(pair) = u32::try_from(pairs.len() + 1)
            .ok()
            .filter(|&pair| pair < PAIRS)
        else {
            if pairs.len() + 1 == usize::try_from(PAIRS).unwrap_or(usize::MAX) {
                tracing::warn!(target: "d3d12", pairs = PAIRS, "the sampler heap is full; further samplers sample as the first");
            }
            return 0;
        };
        pairs.insert(key, pair);
        drop(pairs);
        self.write(pair, desc);
        pair
    }

    /// Makes pair `pair` of `desc`: the plain sampler, then its comparison
    /// form.
    fn write(&self, pair: u32, desc: &D3D12_SAMPLER_DESC) {
        let Some(host) = host() else {
            return;
        };
        let plain = plain(desc);
        let compared = compared(desc);
        for (offset, desc) in [plain, compared].iter().enumerate() {
            let index = usize::try_from(pair * 2).unwrap_or(0) + offset;
            let handle = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: self.start.ptr + index * usize::try_from(self.increment).unwrap_or(0),
            };
            unsafe { host.device().CreateSampler(desc, handle) };
        }
    }
}

/// The PC sampler heap, made the first time.
pub(crate) fn samplers() -> Option<&'static Samplers> {
    static SAMPLERS: OnceLock<Option<Samplers>> = OnceLock::new();
    SAMPLERS.get_or_init(Samplers::new).as_ref()
}

/// The reduction of PC filter `filter`.
const fn reduction(filter: u32) -> u32 {
    (filter >> 7) & 3
}

/// `desc` without its comparison: a comparing filter samples plainly.
fn plain(desc: &D3D12_SAMPLER_DESC) -> D3D12_SAMPLER_DESC {
    let filter = desc.Filter.0.cast_unsigned();
    let filter = if reduction(filter) == COMPARISON {
        filter & !(3 << 7)
    } else {
        filter
    };
    D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER(filter.cast_signed()),
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        ..*desc
    }
}

/// `desc` comparing with its function, as image instructions that compare
/// use it.
fn compared(desc: &D3D12_SAMPLER_DESC) -> D3D12_SAMPLER_DESC {
    let filter = desc.Filter.0.cast_unsigned() & !(3 << 7) | COMPARISON << 7;
    let function = if (1..=8).contains(&desc.ComparisonFunc.0) {
        desc.ComparisonFunc
    } else {
        D3D12_COMPARISON_FUNC_NEVER
    };
    D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER(filter.cast_signed()),
        ComparisonFunc: function,
        ..*desc
    }
}

/// A level of detail made finite, `fallback` for NaN.
fn finite_lod(value: f32, fallback: f32) -> f32 {
    if value.is_nan() {
        fallback
    } else {
        value.clamp(-f32::MAX, f32::MAX)
    }
}

/// `desc` made valid for the PC: finite levels of detail in order, the
/// bias in range, anisotropy from 1 to 16 where it filters so, known
/// address modes, and anisotropic point mips only where the card has them.
fn sanitized(desc: &D3D12_SAMPLER_DESC, anisotropic_point_mips: bool) -> D3D12_SAMPLER_DESC {
    let mut filter = desc.Filter.0.cast_unsigned();
    let anisotropic = filter & ANISOTROPIC != 0;
    if anisotropic && filter & 1 == 0 && !anisotropic_point_mips {
        filter |= 1;
    }
    let address = |mode: D3D12_TEXTURE_ADDRESS_MODE| {
        if (1..=5).contains(&mode.0) {
            mode
        } else {
            D3D12_TEXTURE_ADDRESS_MODE_CLAMP
        }
    };
    let min_lod = finite_lod(desc.MinLOD, 0.0);
    D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER(filter.cast_signed()),
        AddressU: address(desc.AddressU),
        AddressV: address(desc.AddressV),
        AddressW: address(desc.AddressW),
        MipLODBias: if desc.MipLODBias.is_nan() {
            0.0
        } else {
            desc.MipLODBias.clamp(MIN_BIAS, MAX_BIAS)
        },
        MaxAnisotropy: if anisotropic {
            desc.MaxAnisotropy.clamp(1, 16)
        } else {
            1
        },
        MinLOD: min_lod,
        MaxLOD: finite_lod(desc.MaxLOD, min_lod).max(min_lod),
        ..*desc
    }
}

/// The PC sampler of the PC's description in 13 words: filter, three
/// address modes, bias, anisotropy, comparison, border colour, then the
/// levels of detail.
fn from_pc(words: &[u32; 13]) -> D3D12_SAMPLER_DESC {
    let float = |index: usize| f32::from_bits(words[index]);
    D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER(words[0].cast_signed()),
        AddressU: D3D12_TEXTURE_ADDRESS_MODE(words[1].cast_signed()),
        AddressV: D3D12_TEXTURE_ADDRESS_MODE(words[2].cast_signed()),
        AddressW: D3D12_TEXTURE_ADDRESS_MODE(words[3].cast_signed()),
        MipLODBias: float(4),
        MaxAnisotropy: words[5],
        ComparisonFunc: D3D12_COMPARISON_FUNC(words[6].cast_signed()),
        BorderColor: [float(7), float(8), float(9), float(10)],
        MinLOD: float(11),
        MaxLOD: float(12),
    }
}

/// The PC filter of console filter fields: magnification and
/// minification (point 0, bilinear 1, anisotropic point 2, anisotropic
/// bilinear 3), mips (none 0, point 1, linear 2) and the reduction mode
/// (plain 0, minimum 1, maximum 2).
fn console_filter([magnify, minify, mips, mode]: [u32; 4], compares: bool) -> u32 {
    let linear = |filter: u32| u32::from(filter & 1 == 1);
    let filter = if magnify >= 2 || minify >= 2 {
        0x54 | u32::from(mips == 2)
    } else {
        linear(minify) << 4 | linear(magnify) << 2 | u32::from(mips == 2)
    };
    let reduction = match mode {
        1 => MINIMUM,
        2 => MAXIMUM,
        _ => u32::from(compares),
    };
    reduction << 7 | filter
}

/// The PC sampler of the console's description in 27 words: flags, the
/// filters and reduction mode, three address modes, the levels of detail
/// and bias, anisotropy, comparison and border colour.
fn from_console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    let float = |index: usize| f32::from_bits(words[index]);
    let compares = (2..=7).contains(&words[16]);
    let mips = words[3];
    let min_lod = float(9);
    D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER(
            console_filter([words[1], words[2], mips, words[5]], compares).cast_signed(),
        ),
        AddressU: D3D12_TEXTURE_ADDRESS_MODE(words[6].cast_signed()),
        AddressV: D3D12_TEXTURE_ADDRESS_MODE(words[7].cast_signed()),
        AddressW: D3D12_TEXTURE_ADDRESS_MODE(words[8].cast_signed()),
        MipLODBias: float(11),
        MaxAnisotropy: words[13],
        ComparisonFunc: D3D12_COMPARISON_FUNC(words[16].cast_signed()),
        BorderColor: [float(17), float(18), float(19), float(20)],
        MinLOD: min_lod,
        MaxLOD: if mips == 0 { min_lod } else { float(10) },
    }
}

/// The PC sampler an S#'s words describe, for samplers programs build
/// from constants.
pub(crate) fn from_words(words: [u32; 4]) -> D3D12_SAMPLER_DESC {
    let field = |word: u32, low: u32, width: u32| (word >> low) & ((1 << width) - 1);
    let [first, second, third, fourth] = words;
    let mips = field(third, 26, 2);
    let filter = console_filter(
        [
            field(third, 20, 2),
            field(third, 22, 2),
            mips,
            field(first, 29, 2),
        ],
        false,
    );
    let address =
        |low: u32| D3D12_TEXTURE_ADDRESS_MODE(ADDRESS_MODES[field(first, low, 3) as usize]);
    let bias =
        f32::from(i16::try_from(field(third, 0, 14) << 2).map_or(0, |value: i16| value >> 2))
            / 256.0;
    let lod = |low: u32| f32::from(u16::try_from(field(second, low, 12)).unwrap_or(0)) / 256.0;
    let min_lod = lod(0);
    let border = match field(fourth, 30, 2) {
        1 => [0.0, 0.0, 0.0, 1.0],
        2 => [1.0; 4],
        _ => [0.0; 4],
    };
    D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER(filter.cast_signed()),
        AddressU: address(0),
        AddressV: address(3),
        AddressW: address(6),
        MipLODBias: bias,
        MaxAnisotropy: 1 << field(first, 9, 3).min(4),
        ComparisonFunc: D3D12_COMPARISON_FUNC((field(first, 12, 3) + 1).cast_signed()),
        BorderColor: border,
        MinLOD: min_lod,
        MaxLOD: if mips == 0 { min_lod } else { lod(12) },
    }
}

/// A level of detail in the S#'s unsigned 4.8 fixed point.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the field's range first"
)]
fn fixed_lod(value: f32) -> u32 {
    (value.clamp(0.0, MAX_FIXED_LOD) * 256.0).round() as u32
}

/// A level-of-detail bias in the S#'s signed 5.8 fixed point, as 14 bits.
#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped to the field's range first"
)]
fn fixed_bias(value: f32) -> u32 {
    ((value.clamp(MIN_BIAS, MAX_BIAS) * 256.0).round() as i32).cast_unsigned() & 0x3FFF
}

/// The S# words of `desc` at pair `pair`.
fn words_of(desc: &D3D12_SAMPLER_DESC, pair: u32) -> [u32; 4] {
    let filter = desc.Filter.0.cast_unsigned();
    let address = |mode: D3D12_TEXTURE_ADDRESS_MODE| {
        usize::try_from(mode.0 - 1)
            .ok()
            .and_then(|index| ADDRESS_CODES.get(index))
            .copied()
            .unwrap_or(2)
    };
    let ratio = desc.MaxAnisotropy.clamp(1, 16).ilog2();
    let compare = desc.ComparisonFunc.0.clamp(1, 8).cast_unsigned() - 1;
    let mode = match reduction(filter) {
        MINIMUM => 1,
        MAXIMUM => 2,
        _ => 0,
    };
    let (magnify, minify) = if filter & ANISOTROPIC != 0 {
        (3, 3)
    } else {
        ((filter >> 2) & 1, (filter >> 4) & 1)
    };
    let mips = 1 + (filter & 1);
    let border = match desc.BorderColor.map(|value| (value + 0.0).to_bits()) {
        [0, 0, 0, 0] => 0,
        [0, 0, 0, alpha] if alpha == 1.0_f32.to_bits() => 1,
        colour if colour == [1.0_f32.to_bits(); 4] => 2,
        _ => 3,
    };
    [
        address(desc.AddressU)
            | address(desc.AddressV) << 3
            | address(desc.AddressW) << 6
            | ratio << 9
            | compare << 12
            | mode << 29,
        fixed_lod(desc.MinLOD) | fixed_lod(desc.MaxLOD) << 12,
        fixed_bias(desc.MipLODBias) | magnify << 20 | minify << 22 | mips << 26 | 1 << 28,
        (pair * 2) << 12 | border << 30,
    ]
}

/// Makes `desc` a pair and writes its S# at `destination`.
fn create(desc: &D3D12_SAMPLER_DESC, destination: u64) {
    let Some(samplers) = samplers() else {
        return;
    };
    let desc = sanitized(desc, samplers.anisotropic_point_mips);
    let pair = samplers.pair(&desc);
    if destination != 0 {
        let words = words_of(&desc, pair);
        unsafe { std::ptr::write_unaligned(destination as *mut [u32; 4], words) };
    }
}

/// The sampler-heap index of the sampler an S#'s `words` describe, in its
/// comparison form when `compare`, for the context of a program that
/// builds the S# from constants.
#[expect(
    dead_code,
    reason = "the contexts of programs that build samplers take it"
)]
pub(crate) fn static_index(words: [u32; 4], compare: bool) -> u32 {
    let Some(samplers) = samplers() else {
        return u32::from(compare);
    };
    let desc = sanitized(&from_words(words), samplers.anisotropic_point_mips);
    samplers.pair(&desc) * 2 + u32::from(compare)
}

/// `CreateSampler(desc, destination)`, with the PC's description.
///
/// # Safety
///
/// `desc` is null or 13 words; `destination` is 0 or room for an S#.
pub(crate) unsafe extern "system" fn create_sampler(
    _device: *mut c_void,
    desc: *const [u32; 13],
    destination: u64,
) {
    if !desc.is_null() {
        create(&from_pc(&unsafe { desc.read_unaligned() }), destination);
    }
}

/// `CreateSamplerX(desc, destination)`, with the console's description.
///
/// # Safety
///
/// `desc` is null or 27 words; `destination` is 0 or room for an S#.
pub(crate) unsafe extern "system" fn create_sampler_x(
    _device: *mut c_void,
    desc: *const [u32; 27],
    destination: u64,
) {
    if !desc.is_null() {
        create(
            &from_console(&unsafe { desc.read_unaligned() }),
            destination,
        );
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMPARISON_FUNC_LESS_EQUAL, D3D12_TEXTURE_ADDRESS_MODE_BORDER,
        D3D12_TEXTURE_ADDRESS_MODE_CLAMP, D3D12_TEXTURE_ADDRESS_MODE_WRAP,
    };

    use super::{compared, from_console, from_words, plain, sanitized, words_of};

    /// The static S#s the game's programs build decode to the PC filters
    /// and modes they stand for.
    #[test]
    fn decodes_static_samplers() {
        let cases: [([u32; 4], i32, i32); 6] = [
            ([0x092, 0x00C0_0000, 0x1450_0000, 0], 0x14, 3),
            ([0x092, 0x00C0_0000, 0x1850_0000, 0], 0x15, 3),
            ([0x000, 0x00C0_0000, 0x1850_0000, 0], 0x15, 1),
            ([0x092, 0x00C0_0000, 0x1400_0000, 0], 0x00, 3),
            ([0x1B6, 0x00C0_0000, 0x1400_0000, 0], 0x00, 4),
            ([0x400, 0x00C0_0000, 0x18F0_0000, 0], 0x55, 1),
        ];
        for (words, filter, address) in cases {
            let desc = from_words(words);
            assert_eq!(desc.Filter.0, filter, "{words:x?}");
            assert_eq!(desc.AddressU.0, address, "{words:x?}");
            assert!((desc.MaxLOD - 12.0).abs() < f32::EPSILON, "{words:x?}");
        }
        let shadow = from_words([0x30B6, 0x00C0_0000, 0x1850_0000, 0x8000_0000]);
        assert_eq!(shadow.ComparisonFunc, D3D12_COMPARISON_FUNC_LESS_EQUAL);
        assert_eq!(shadow.AddressW, D3D12_TEXTURE_ADDRESS_MODE_CLAMP);
        assert_eq!(shadow.AddressU, D3D12_TEXTURE_ADDRESS_MODE_BORDER);
        assert_eq!(shadow.BorderColor, [1.0; 4]);
        assert_eq!(compared(&shadow).Filter.0, 0x95);
        assert_eq!(
            from_words([0x400, 0x00C0_0000, 0x18F0_0000, 0]).MaxAnisotropy,
            4
        );
    }

    /// The S# Ravana writes carries the pair's even index where programs
    /// read it, and decodes back to the sampler it stands for.
    #[test]
    fn writes_what_programs_read() {
        let desc = from_words([0x092, 0x00C0_0000, 0x1850_0000, 0]);
        let words = words_of(&desc, 37);
        assert_eq!((words[3] >> 12) & 0x3_FFFF, 74);
        assert_eq!(words[..3], [0x092, 0x00C0_0000, 0x1850_0000]);
        let back = from_words(words);
        assert_eq!(back.Filter, desc.Filter);
        assert_eq!(back.AddressV, desc.AddressV);
        assert!((back.MaxLOD - desc.MaxLOD).abs() < f32::EPSILON);
    }

    /// The console's description: comparing tests make comparison
    /// samplers, never and always do not, and no mips hold the level.
    #[test]
    fn decodes_console_descriptions() {
        let mut words = [0_u32; 27];
        words[1] = 1;
        words[3] = 2;
        words[6..9].copy_from_slice(&[3, 3, 1]);
        words[10] = 1000.0_f32.to_bits();
        let desc = from_console(&words);
        assert_eq!(desc.Filter.0, 0x05);
        assert_eq!(desc.AddressW, D3D12_TEXTURE_ADDRESS_MODE_WRAP);
        words[16] = 4;
        assert_eq!(from_console(&words).Filter.0, 0x85);
        assert_eq!(plain(&from_console(&words)).Filter.0, 0x05);
        words[16] = 1;
        assert_eq!(from_console(&words).Filter.0, 0x05);
        words[3] = 0;
        words[9] = 3.0_f32.to_bits();
        let held = from_console(&words);
        assert!((held.MaxLOD - 3.0).abs() < f32::EPSILON);
        let anisotropic = {
            let mut words = [0_u32; 27];
            (words[1], words[2], words[3], words[13]) = (3, 3, 1, 32);
            from_console(&words)
        };
        assert_eq!(sanitized(&anisotropic, true).Filter.0, 0x54);
        assert_eq!(sanitized(&anisotropic, false).Filter.0, 0x55);
        assert_eq!(sanitized(&anisotropic, true).MaxAnisotropy, 16);
    }

    /// Pairs are made on the PC device: one per distinct sampler, the
    /// zeroed S#'s pair first.
    #[test]
    fn makes_pairs() {
        let Some(samplers) = super::samplers() else {
            return;
        };
        let desc = sanitized(&from_words([0x092, 0x00C0_0000, 0x1450_0000, 0]), true);
        let first = samplers.pair(&desc);
        assert!(first > 0);
        assert_eq!(samplers.pair(&desc), first);
        let other = sanitized(&from_words([0x000, 0x00C0_0000, 0x1450_0000, 0]), true);
        assert_ne!(samplers.pair(&other), first);
    }
}
