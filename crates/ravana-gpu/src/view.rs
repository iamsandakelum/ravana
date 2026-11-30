//! Buffer descriptors (V#s): the words Ravana writes for constant buffer
//! views and buffer shader-resource and unordered-access views, as AMD's own
//! driver fills them. A V# names the buffer by its address in title memory,
//! which translated programs reach through the page directory, so no PC
//! object is made for a buffer view.

/// The last word of a raw or constant buffer V#: all four channels, 32-bit
/// unsigned elements, level 1, and raw range checks.
const RAW: u32 = 0x3101_4FAC;

/// The last word of a structured buffer V#: as [`RAW`] with index-only
/// range checks.
const STRUCTURED: u32 = 0x1101_4FAC;

/// The resource level and index-only range checks every typed V# has.
const TYPED: u32 = 1 << 24 | 1 << 28;

/// Channel selections: x, y, z and w from memory.
const XYZW: u32 = 0xFAC;
/// X from memory, then 0, 0 and 1.
const X001: u32 = 0x204;
/// X and y from memory, then 0 and 1.
const XY01: u32 = 0x22C;
/// X, y and z from memory, then 1.
const XYZ1: u32 = 0x3AC;
/// Z, y, x and w: the blue-first formats.
const ZYXW: u32 = 0xF2E;
/// Z, y and x, then 1.
const ZYX1: u32 = 0x32E;
/// 0, 0, 0 and x: alpha-only formats.
const ZERO_X: u32 = 0x800;

/// The console's buffer format id, channel selection and element bytes of
/// each DXGI format a typed buffer view can have.
const FORMATS: &[(u32, u32, u32, u32)] = &[
    (2, 77, XYZW, 16),
    (3, 75, XYZW, 16),
    (4, 76, XYZW, 16),
    (6, 74, XYZ1, 12),
    (7, 72, XYZ1, 12),
    (8, 73, XYZ1, 12),
    (10, 71, XYZW, 8),
    (11, 65, XYZW, 8),
    (12, 69, XYZW, 8),
    (13, 66, XYZW, 8),
    (14, 70, XYZW, 8),
    (16, 64, XY01, 8),
    (17, 62, XY01, 8),
    (18, 63, XY01, 8),
    (24, 50, XYZW, 4),
    (25, 54, XYZW, 4),
    (26, 36, XYZ1, 4),
    (28, 56, XYZW, 4),
    (30, 60, XYZW, 4),
    (31, 57, XYZW, 4),
    (32, 61, XYZW, 4),
    (34, 29, XY01, 4),
    (35, 23, XY01, 4),
    (36, 27, XY01, 4),
    (37, 24, XY01, 4),
    (38, 28, XY01, 4),
    (41, 22, X001, 4),
    (42, 20, X001, 4),
    (43, 21, X001, 4),
    (49, 14, XY01, 2),
    (50, 18, XY01, 2),
    (51, 15, XY01, 2),
    (52, 19, XY01, 2),
    (54, 13, X001, 2),
    (56, 7, X001, 2),
    (57, 11, X001, 2),
    (58, 8, X001, 2),
    (59, 12, X001, 2),
    (61, 1, X001, 1),
    (62, 5, X001, 1),
    (63, 2, X001, 1),
    (64, 6, X001, 1),
    (65, 1, ZERO_X, 1),
    (87, 56, ZYXW, 4),
    (88, 56, ZYX1, 4),
];

/// The identity component mapping of a shader-resource view.
pub(crate) const IDENTITY: u32 = 0x1688;

/// The console format id, channel selection and element bytes of DXGI
/// format `format` in a typed buffer view, if it can be one.
fn typed_format(format: u32) -> Option<(u32, u32, u32)> {
    FORMATS
        .iter()
        .find(|&&(dxgi, ..)| dxgi == format)
        .map(|&(_, id, selection, bytes)| (id, selection, bytes))
}

/// `selection` seen through a view's component `mapping`: each channel
/// takes the format's channel the mapping names, or a forced 0 or 1.
fn mapped(selection: u32, mapping: u32) -> u32 {
    (0..4).fold(0, |composed, channel| {
        let source = (mapping >> (3 * channel)) & 7;
        let chosen = match source {
            0..=3 => (selection >> (3 * source)) & 7,
            5 => 1,
            _ => 0,
        };
        composed | chosen << (3 * channel)
    })
}

/// The first two words of a V# at `base` with element `stride`.
fn address_words(base: u64, stride: u32) -> [u32; 2] {
    [
        u32::try_from(base & 0xFFFF_FFFF).unwrap_or(0),
        u32::try_from((base >> 32) & 0xFFFF).unwrap_or(0) | stride << 16,
    ]
}

/// The V# of a raw view of `bytes` bytes at `base`.
pub(crate) fn raw(base: u64, bytes: u32) -> [u32; 4] {
    let [low, high] = address_words(base, 0);
    [low, high, bytes, RAW]
}

/// The V# of a structured view of `count` elements of `stride` bytes at
/// `base`.
pub(crate) fn structured(base: u64, stride: u32, count: u32) -> [u32; 4] {
    let [low, high] = address_words(base, stride);
    [low, high, count, STRUCTURED]
}

/// The V# of a typed view of `count` elements of DXGI format `format`
/// starting at element `first` of the buffer at `address`, its channels
/// through `mapping`; `None` for formats no typed buffer has.
pub(crate) fn typed(
    address: u64,
    first: u64,
    format: u32,
    count: u32,
    mapping: u32,
) -> Option<[u32; 4]> {
    let (id, selection, bytes) = typed_format(format)?;
    let base = address.wrapping_add(first.wrapping_mul(u64::from(bytes)));
    let [low, high] = address_words(base, bytes);
    Some([
        low,
        high,
        count,
        mapped(selection, mapping) | id << 12 | TYPED,
    ])
}

/// A typed buffer view's DXGI format and element bytes.
pub(crate) type Element = (u32, u32);

/// Where buffer V# `words` points: its first byte in title memory, its
/// bytes, and for a typed view its format and element bytes; `None` for
/// an empty V#.
pub(crate) fn extent(words: [u32; 4]) -> Option<(u64, u64, Option<Element>)> {
    let base = u64::from(words[0]) | u64::from(words[1] & 0xFFFF) << 32;
    let stride = (words[1] >> 16) & 0x3FFF;
    let count = u64::from(words[2]);
    if base == 0 || count == 0 {
        return None;
    }
    match words[3] {
        RAW => Some((base, count, None)),
        STRUCTURED => Some((base, count * u64::from(stride.max(1)), None)),
        last => {
            let id = (last >> 12) & 0x7F;
            let &(format, _, _, bytes) = FORMATS.iter().find(|&&(_, known, ..)| known == id)?;
            Some((base, count * u64::from(bytes), Some((format, bytes))))
        }
    }
}

/// Bytes of a constant buffer's register: the element a program indexing
/// one by register (`idxen`) steps by.
const CONSTANT_REGISTER: u32 = 16;

/// The V# of a constant buffer view of `bytes` bytes at `location`: raw
/// range checks, with a stride of one register, since the console's
/// programs index constant arrays by register.
pub(crate) fn constant(location: u64, bytes: u32) -> [u32; 4] {
    if location == 0 {
        return [0; 4];
    }
    let [low, high] = address_words(location, CONSTANT_REGISTER);
    [low, high, bytes, RAW]
}

/// The V# of a buffer view of `count` elements from element `first` of the
/// buffer at `address`: raw when `raw`, structured with a `stride`, and
/// typed by `format` otherwise; zero for a format no typed buffer has.
pub(crate) fn buffer(
    address: u64,
    [first_low, first_high, count, stride]: [u32; 4],
    raw_view: bool,
    format: u32,
    mapping: u32,
) -> [u32; 4] {
    let first = u64::from(first_low) | u64::from(first_high) << 32;
    if raw_view {
        let base = address.wrapping_add(first.wrapping_mul(4));
        return raw(base, count.saturating_mul(4));
    }
    if stride > 0 {
        let base = address.wrapping_add(first.wrapping_mul(u64::from(stride)));
        return structured(base, stride, count);
    }
    typed(address, first, format, count, mapping).unwrap_or([0; 4])
}

#[cfg(test)]
mod tests {
    use super::{IDENTITY, buffer, constant, extent, typed};

    /// A V#'s extent reads back what it was made of.
    #[test]
    fn reads_extents() {
        assert_eq!(
            extent(buffer(0x2000, [4, 0, 16, 0], true, 0, IDENTITY)),
            Some((0x2010, 64, None))
        );
        assert_eq!(
            extent(buffer(0x2000, [1, 0, 3, 48], false, 0, IDENTITY)),
            Some((0x2030, 144, None))
        );
        assert_eq!(
            extent(typed(0x1_2345_6700, 0, 42, 64, IDENTITY).unwrap()),
            Some((0x1_2345_6700, 256, Some((42, 4))))
        );
        assert_eq!(extent([0; 4]), None);
    }

    /// The words match AMD's driver for each kind of view.
    #[test]
    fn writes_amd_words() {
        let r32 = typed(0x1_2345_6700, 0, 42, 64, IDENTITY).unwrap();
        assert_eq!(r32, [0x2345_6700, 0x0004_0001, 64, 0x1101_4204]);
        let wide = typed(0x1000, 2, 2, 8, IDENTITY).unwrap();
        assert_eq!(wide, [0x1020, 0x0010_0000, 8, 0x1104_DFAC]);
        assert_eq!(typed(0, 0, 10, 1, IDENTITY).unwrap()[3], 0x1104_7FAC);
        assert_eq!(typed(0, 0, 87, 1, IDENTITY).unwrap()[3], 0x1103_8F2E);
        assert_eq!(
            buffer(0x2000, [4, 0, 16, 0], true, 0, IDENTITY),
            [0x2010, 0, 64, 0x3101_4FAC]
        );
        assert_eq!(
            buffer(0x2000, [1, 0, 3, 48], false, 0, IDENTITY),
            [0x2030, 0x0030_0000, 3, 0x1101_4FAC]
        );
        assert_eq!(
            constant(0x7_0000_0100, 256),
            [0x100, 0x0010_0007, 256, 0x3101_4FAC]
        );
        assert_eq!(constant(0, 256), [0; 4]);
        assert!(typed(0, 0, 29, 1, IDENTITY).is_none());
    }

    /// A view's component mapping reorders the format's channels and
    /// forces zeros and ones.
    #[test]
    fn maps_components() {
        let swapped = 1 | 4 << 6 | 5 << 9 | 1 << 12;
        let words = typed(0, 0, 2, 1, swapped).unwrap();
        assert_eq!(words[3] & 0xFFF, 5 | 4 << 3 | 1 << 9);
    }
}
