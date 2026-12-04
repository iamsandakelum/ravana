//! Rectangle lists expanded on the CPU, spec 06 3.7.1, for pipelines that
//! could not get the geometry stage that completes rectangles on the card.
//! Each rectangle of three vertices becomes two triangles: the vertices
//! v0, v1, v2, v0, v2, then a fourth that starts as v0 and takes, for each
//! component of a known format inside the vertex, v0 + v2 - v1, worked out
//! in floating point and written back in the element's format. The game's
//! full-screen rectangles come as top left, bottom left, bottom right, so
//! the fourth corner is the top right; the shortcut is exact for vertex
//! programs linear in their inputs, as blits and 2D quads are.

/// Rectangles of title vertices to expand at submission into upload
/// memory: where they are, where they go and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expansion {
    /// The title address of the first rectangle's first vertex.
    pub from: u64,
    /// The processor address of the upload memory the six vertices of
    /// each rectangle go to.
    pub into: usize,
    /// The bytes of a vertex.
    pub stride: usize,
    /// How many rectangles.
    pub rectangles: usize,
    /// The elements whose fourth corner is worked out.
    pub elements: Vec<Element>,
}

impl Expansion {
    /// Reads the rectangles' vertices from title memory, never faulting,
    /// and writes their expansion into the upload memory.
    pub fn run(&self) {
        let (Some(read), Some(written)) = (
            self.rectangles
                .checked_mul(3)
                .and_then(|vertices| vertices.checked_mul(self.stride)),
            self.rectangles
                .checked_mul(6)
                .and_then(|vertices| vertices.checked_mul(self.stride)),
        ) else {
            return;
        };
        let (Ok(source), true) = (usize::try_from(self.from), self.into != 0) else {
            return;
        };
        let mut vertices = vec![0; read];
        crate::memory::copy::read_title(source, &mut vertices);
        let out = std::ptr::with_exposed_provenance_mut::<u8>(self.into);
        let out = unsafe { std::slice::from_raw_parts_mut(out, written) };
        expand(&vertices, self.stride, &self.elements, out);
    }
}

/// A vertex element: where it starts in the vertex, and its DXGI format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Element {
    /// Its byte offset in the vertex.
    pub offset: usize,
    /// Its DXGI format.
    pub format: u32,
}

/// How a component of a known format is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Component {
    /// A 32-bit float.
    Float,
    /// A 16-bit float.
    Half,
    /// A 16-bit unsigned normalized value.
    Unorm16,
    /// A 16-bit signed normalized value.
    Snorm16,
    /// An 8-bit unsigned normalized value.
    Unorm8,
    /// An 8-bit signed normalized value.
    Snorm8,
}

impl Component {
    /// Its bytes.
    const fn bytes(self) -> usize {
        match self {
            Self::Float => 4,
            Self::Half | Self::Unorm16 | Self::Snorm16 => 2,
            Self::Unorm8 | Self::Snorm8 => 1,
        }
    }

    /// The value its bytes `bytes` hold.
    fn read(self, bytes: &[u8]) -> f32 {
        let word = |at: usize| bytes.get(at).copied().unwrap_or(0);
        let pair = u16::from_le_bytes([word(0), word(1)]);
        match self {
            Self::Float => f32::from_le_bytes([word(0), word(1), word(2), word(3)]),
            Self::Half => half_value(pair),
            Self::Unorm16 => f32::from(pair) / 65_535.0,
            Self::Snorm16 => (f32::from(pair.cast_signed()) / 32_767.0).max(-1.0),
            Self::Unorm8 => f32::from(word(0)) / 255.0,
            Self::Snorm8 => (f32::from(word(0).cast_signed()) / 127.0).max(-1.0),
        }
    }

    /// Writes `value` into `out` as this component holds it: normalized
    /// values clamped to their range, scaled and rounded to nearest.
    fn write(self, value: f32, out: &mut [u8]) {
        let bytes: Vec<u8> = match self {
            Self::Float => value.to_le_bytes().to_vec(),
            Self::Half => half_bits(value).to_le_bytes().to_vec(),
            Self::Unorm16 => scaled(value.clamp(0.0, 1.0) * 65_535.0).to_le_bytes()[..2].to_vec(),
            Self::Snorm16 => scaled(value.clamp(-1.0, 1.0) * 32_767.0).to_le_bytes()[..2].to_vec(),
            Self::Unorm8 => scaled(value.clamp(0.0, 1.0) * 255.0).to_le_bytes()[..1].to_vec(),
            Self::Snorm8 => scaled(value.clamp(-1.0, 1.0) * 127.0).to_le_bytes()[..1].to_vec(),
        };
        for (slot, byte) in out.iter_mut().zip(bytes) {
            *slot = byte;
        }
    }
}

/// `value`, a whole number in range once rounded, as an integer's bits.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the value is clamped to the component's range before"
)]
fn scaled(value: f32) -> i32 {
    value.round() as i32
}

/// The components of DXGI format `format` when it is one the expansion
/// knows, and how many.
const fn components(format: u32) -> Option<(Component, usize)> {
    Some(match format {
        2 => (Component::Float, 4),
        6 => (Component::Float, 3),
        16 => (Component::Float, 2),
        41 => (Component::Float, 1),
        10 => (Component::Half, 4),
        34 => (Component::Half, 2),
        54 => (Component::Half, 1),
        11 => (Component::Unorm16, 4),
        35 => (Component::Unorm16, 2),
        56 => (Component::Unorm16, 1),
        28 | 29 | 87 | 91 => (Component::Unorm8, 4),
        49 => (Component::Unorm8, 2),
        61 => (Component::Unorm8, 1),
        13 => (Component::Snorm16, 4),
        37 => (Component::Snorm16, 2),
        58 => (Component::Snorm16, 1),
        31 => (Component::Snorm8, 4),
        51 => (Component::Snorm8, 2),
        63 => (Component::Snorm8, 1),
        _ => return None,
    })
}

/// The 16-bit float of `value`, rounded to nearest even: subnormal halves
/// where `value` is that small, infinity with its sign past the largest
/// half, a carry out of the mantissa raising the exponent.
pub fn half_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = u16::try_from((bits >> 16) & 0x8000).unwrap_or(0);
    let exponent = i32::try_from((bits >> 23) & 0xFF).unwrap_or(0);
    let mantissa = bits & 0x7F_FFFF;
    if exponent == 0xFF {
        return sign | 0x7C00 | if mantissa == 0 { 0 } else { 0x200 };
    }
    let unbiased = exponent - 127;
    if unbiased > 15 {
        return sign | 0x7C00;
    }
    if unbiased >= -14 {
        let mut half = (u32::try_from(unbiased + 15).unwrap_or(0) << 10) | (mantissa >> 13);
        let rest = mantissa & 0x1FFF;
        if rest > 0x1000 || (rest == 0x1000 && half & 1 == 1) {
            half += 1;
        }
        return sign | u16::try_from(half).unwrap_or(0x7C00);
    }
    if unbiased < -25 {
        return sign;
    }
    let full = mantissa | 0x80_0000;
    let shift = u32::try_from(-(unbiased + 1)).unwrap_or(31);
    let mut half = full >> shift;
    let rest = full & ((1 << shift) - 1);
    let middle = 1 << (shift - 1);
    if rest > middle || (rest == middle && half & 1 == 1) {
        half += 1;
    }
    sign | u16::try_from(half).unwrap_or(0)
}

/// The value of the 16-bit float `bits`.
pub fn half_value(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from((bits >> 10) & 0x1F);
    let mantissa = f32::from(bits & 0x3FF);
    match exponent {
        0 => sign * mantissa * 2.0_f32.powi(-24),
        0x1F if mantissa == 0.0 => sign * f32::INFINITY,
        0x1F => f32::NAN,
        _ => sign * (1.0 + mantissa / 1024.0) * 2.0_f32.powi(exponent - 15),
    }
}

/// Expands the rectangles of `source`, vertices of `stride` bytes three
/// to a rectangle, into `out`, six vertices to a rectangle, the fourth
/// corner's `elements` worked out; whether it did. A zero stride, one
/// whose three or six times overflow, or an `out` too small for the
/// rectangles leaves `out` as it was.
pub fn expand(source: &[u8], stride: usize, elements: &[Element], out: &mut [u8]) -> bool {
    let (Some(three), Some(six)) = (stride.checked_mul(3), stride.checked_mul(6)) else {
        return false;
    };
    if stride == 0 {
        return false;
    }
    let rectangles = source.len() / three;
    if rectangles
        .checked_mul(six)
        .is_none_or(|bytes| bytes > out.len())
    {
        return false;
    }
    for (rectangle, place) in source.chunks_exact(three).zip(out.chunks_exact_mut(six)) {
        let (first, rest) = rectangle.split_at(stride);
        let (second, third) = rest.split_at(stride);
        for (vertex, at) in [first, second, third, first, third, first]
            .into_iter()
            .zip((0..6).map(|index| index * stride))
        {
            place[at..at + stride].copy_from_slice(vertex);
        }
        let fourth = &mut place[5 * stride..];
        for element in elements {
            let Some((component, count)) = components(element.format) else {
                continue;
            };
            let size = component.bytes();
            for index in 0..count {
                let at = element.offset.saturating_add(index * size);
                if at.saturating_add(size) > stride {
                    break;
                }
                let span = at..at + size;
                let value = component.read(&first[span.clone()])
                    + component.read(&third[span.clone()])
                    - component.read(&second[span.clone()]);
                component.write(value, &mut fourth[span]);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{Element, Expansion, expand, half_bits, half_value};

    /// Little-endian bytes of the floats `values`.
    fn floats(values: &[f32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    /// The vertices of `out`, each `stride` bytes.
    fn vertices(out: &[u8], stride: usize) -> Vec<&[u8]> {
        out.chunks(stride).collect()
    }

    /// Spec 06 case 49: float2 positions and RGBA8 colours as top left,
    /// bottom left, bottom right get the fourth corner at the top right
    /// with red 0 + 150 - 100 = 50, after the five copied vertices.
    #[test]
    fn completes_a_rectangle() {
        let mut source = Vec::new();
        for (x, y, red) in [(0.0, 0.0, 0_u8), (0.0, 1.0, 100), (1.0, 1.0, 150)] {
            source.extend(floats(&[x, y]));
            source.extend([red, 10, 20, 255]);
        }
        let elements = [
            Element {
                offset: 0,
                format: 16,
            },
            Element {
                offset: 8,
                format: 28,
            },
        ];
        let mut out = vec![0; 6 * 12];
        assert!(expand(&source, 12, &elements, &mut out));
        let made = vertices(&out, 12);
        assert_eq!(
            [made[0], made[1], made[2], made[3], made[4]],
            [
                &source[..12],
                &source[12..24],
                &source[24..],
                &source[..12],
                &source[24..]
            ]
        );
        assert_eq!(made[5][..8], floats(&[1.0, 0.0])[..]);
        assert_eq!(made[5][8..], [50, 10, 20, 255]);
    }

    /// Spec 06 cases 50 and 53: halves round to nearest even both ways,
    /// overflow to infinity and carry into the exponent; subnormals read
    /// and write both ways.
    #[test]
    fn converts_halves() {
        assert_eq!(half_bits(1.5), 0x3E00);
        assert!((half_value(0x3E00) - 1.5).abs() < f32::EPSILON);
        assert!((half_value(0xC000) + 2.0).abs() < f32::EPSILON);
        assert_eq!(half_bits(2.0 - 2.0_f32.powi(-12)), 0x4000);
        assert_eq!(half_bits(0.5 - 2.0_f32.powi(-13)), 0x3800);
        assert_eq!(half_bits(65_520.0), 0x7C00);
        assert_eq!(half_bits(-65_520.0), 0xFC00);
        assert_eq!(half_bits(2.0_f32.powi(-24)), 0x0001);
        assert_eq!(half_bits(-(2.0_f32.powi(-24))), 0x8001);
        assert_eq!(half_bits(2.0_f32.powi(-23)), 0x0002);
        assert_eq!(half_bits(1023.0 * 2.0_f32.powi(-24)), 0x03FF);
        assert_eq!(half_bits(2.0_f32.powi(-25)), 0);
        assert_eq!(half_bits(3.0 * 2.0_f32.powi(-25)), 0x0002);
        assert_eq!(half_bits(2.0_f32.powi(-26)), 0);
        for bits in [0x0001_u16, 0x03FF, 0x0400, 0x3C00, 0x7BFF, 0x8001] {
            assert_eq!(half_bits(half_value(bits)), bits);
        }
        let half = |value: f32| half_bits(value).to_le_bytes();
        let source: Vec<u8> = [1.0, 2.0_f32.powi(-12), 1.0]
            .iter()
            .flat_map(|&value| half(value))
            .collect();
        let mut out = vec![0; 12];
        assert!(expand(
            &source,
            2,
            &[Element {
                offset: 0,
                format: 54
            }],
            &mut out
        ));
        assert_eq!(out[10..], 0x4000_u16.to_le_bytes());
    }

    /// Spec 06 case 51: an element reaching past the stride gets the fourth
    /// corner in its components inside the vertex only.
    #[test]
    fn keeps_components_past_the_stride() {
        let mut source = Vec::new();
        for (a, b) in [(1.0_f32, 2.0_f32), (3.0, 5.0), (4.0, 11.0)] {
            source.extend(floats(&[a, b]));
        }
        let elements = [
            Element {
                offset: 4,
                format: 2,
            },
            Element {
                offset: 8,
                format: 28,
            },
        ];
        let mut out = vec![0; 48];
        assert!(expand(&source, 8, &elements, &mut out));
        assert_eq!(out[40..], floats(&[1.0, 8.0])[..]);
    }

    /// Spec 06 cases 52 and 55: normalized components are worked out in
    /// their range and clamped; an unknown format keeps the first vertex.
    #[test]
    fn clamps_normalized_components() {
        let fourth = |format: u32, size: usize, vertices: [&[u8]; 3]| {
            let source: Vec<u8> = vertices.concat();
            let mut out = vec![0; 6 * size];
            assert!(expand(
                &source,
                size,
                &[Element { offset: 0, format }],
                &mut out
            ));
            out[5 * size..].to_vec()
        };
        assert_eq!(fourth(49, 2, [&[3, 250], &[8, 200], &[20, 253]]), [15, 255]);
        let unorm16 = |values: [u16; 3]| values.map(u16::to_le_bytes);
        let [a, b, c] = unorm16([1000, 500, 10_000]);
        assert_eq!(fourth(56, 2, [&a, &b, &c]), 10_500_u16.to_le_bytes());
        assert_eq!(fourth(61, 1, [&[7], &[0], &[100]]), [107]);
        assert_eq!(fourth(63, 1, [&[0x81], &[0x7F], &[0x81]]), [0x81]);
        let [a, b, c] = [-32_767_i16, 32_767, -32_767].map(i16::to_le_bytes);
        assert_eq!(fourth(58, 2, [&a, &b, &c]), (-32_767_i16).to_le_bytes());
        let pairs = |values: [[u16; 2]; 3]| {
            values.map(|pair| [pair[0].to_le_bytes(), pair[1].to_le_bytes()].concat())
        };
        let [a, b, c] = pairs([[10_000, 30_000], [0, 0], [10_000, 30_000]]);
        assert_eq!(
            fourth(35, 4, [&a, &b, &c]),
            [20_000_u16.to_le_bytes(), 60_000_u16.to_le_bytes()].concat()
        );
        assert_eq!(
            fourth(
                28,
                4,
                [&[0, 200, 50, 255], &[100, 0, 0, 0], &[50, 100, 50, 255]]
            ),
            [0, 255, 100, 255]
        );
        assert_eq!(
            fourth(99, 4, [&[1, 2, 3, 4], &[5, 6, 7, 8], &[9, 10, 11, 12]]),
            [1, 2, 3, 4]
        );
    }

    /// An expansion asked for at submission reads the rectangles where
    /// they lie and writes what the expansion of the same bytes gives.
    #[test]
    fn expands_at_submission() {
        let mut source = Vec::new();
        for (x, y) in [
            (0.0, 0.0),
            (0.0, 1.0),
            (1.0, 1.0),
            (5.0, 5.0),
            (5.0, 6.0),
            (6.0, 6.0),
        ] {
            source.extend(floats(&[x, y]));
        }
        let elements = vec![Element {
            offset: 0,
            format: 16,
        }];
        let mut out = vec![0_u8; 2 * 6 * 8];
        let expansion = Expansion {
            from: source.as_ptr().addr() as u64,
            into: out.as_mut_ptr().addr(),
            stride: 8,
            rectangles: 2,
            elements: elements.clone(),
        };
        expansion.run();
        let mut expected = vec![0_u8; 2 * 6 * 8];
        assert!(expand(&source, 8, &elements, &mut expected));
        assert_eq!(out, expected);
    }

    /// Spec 06 case 54: a zero or overflowing stride leaves the
    /// destination untouched.
    #[test]
    fn refuses_strides() {
        let mut out = vec![9; 12];
        assert!(!expand(&[1; 12], 0, &[], &mut out));
        assert!(!expand(&[1; 12], usize::MAX / 4, &[], &mut out));
        assert_eq!(out, [9; 12]);
    }

    /// Spec 06 case 56: rectangles expand one after another, float3
    /// positions and half2 coordinates each getting their fourth corner.
    #[test]
    fn expands_several_rectangles() {
        let vertex = |position: [f32; 3], coordinates: [f32; 2]| {
            let mut bytes = floats(&position);
            bytes.extend(
                coordinates
                    .iter()
                    .flat_map(|&value| half_bits(value).to_le_bytes()),
            );
            bytes
        };
        let mut source = Vec::new();
        for shift in [0.0, 10.0] {
            source.extend(vertex([shift, 0.0, 0.5], [0.0, 0.0]));
            source.extend(vertex([shift, 1.0, 0.5], [0.0, 1.0]));
            source.extend(vertex([shift + 1.0, 1.0, 0.5], [1.0, 1.0]));
        }
        let elements = [
            Element {
                offset: 0,
                format: 6,
            },
            Element {
                offset: 12,
                format: 34,
            },
        ];
        let mut out = vec![0; 2 * 6 * 16];
        assert!(expand(&source, 16, &elements, &mut out));
        for (rectangle, shift) in [0.0, 10.0].into_iter().enumerate() {
            let fourth = &out[rectangle * 96 + 80..rectangle * 96 + 96];
            assert_eq!(fourth, vertex([shift + 1.0, 0.0, 0.5], [1.0, 0.0]));
        }
    }
}
