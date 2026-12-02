//! The console's ray-tracing node test, `image_bvh_intersect_ray` and
//! `image_bvh64_intersect_ray`, stated on the CPU for the tests. It is the
//! statement the instruction's lowering is held to: the same float
//! operations in the same order, nothing fused or reordered, compared
//! dword for dword. Walking a structure, instance transforms, culling and
//! dividing the hit distance are the program's own code.
//!
//! Not known for the console: how it rounds, which of two boxes entered at
//! the same distance comes first (here a compare swaps only on a strictly
//! smaller distance), what a ray exactly along an edge gets (here a hit in
//! both triangles), and the answer for instance and procedural nodes (here
//! the triangle miss; the game's programs never read it). The game's
//! descriptors all ask for barycentrics, dword 3 bit 24; the answer
//! without them is not modelled.

mod tests;

/// The pointer of no child, and a box answer's miss.
pub(crate) const NONE: u32 = u32::MAX;

/// A triangle's miss: an infinite distance over 1, no weights.
pub(crate) const MISS: [u32; 4] = [0x7F80_0000, 0x3F80_0000, 0, 0];

/// The node vertex numbers of triangles 0 to 3, a nibble each, the
/// triangle's first vertex lowest.
const VERTEX_MAPS: [u16; 4] = [0x210, 0x231, 0x432, 0x042];

/// The smallest 16-bit subnormal, 2^-24.
const SMALLEST_HALF: f32 = f32::from_bits(0x3380_0000);

/// What a node pointer names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Triangle 0 to 3 of a triangle node.
    Triangle(u8),
    /// A box node with 16-bit bounds, 64 bytes.
    Box16,
    /// A box node with 32-bit bounds, 128 bytes.
    Box32,
    /// An instance node, not read.
    Instance,
    /// A procedural node, not read.
    Procedural,
}

impl Kind {
    /// The kind the low three bits of `pointer` name.
    pub(crate) const fn of(pointer: u64) -> Self {
        match pointer & 7 {
            0 => Self::Triangle(0),
            1 => Self::Triangle(1),
            2 => Self::Triangle(2),
            3 => Self::Triangle(3),
            4 => Self::Box16,
            5 => Self::Box32,
            6 => Self::Instance,
            _ => Self::Procedural,
        }
    }
}

/// A node a pointer names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Node {
    /// Its address in bytes.
    pub(crate) address: u64,
    /// Its kind.
    pub(crate) kind: Kind,
}

/// What a node test takes from its descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Descriptor {
    /// The address node pointers count from, in bytes.
    pub(crate) base: u64,
    /// Whether box answers come nearest first.
    pub(crate) sort: bool,
}

impl Descriptor {
    /// The descriptor in `words`: a 40-bit base in 256-byte units in dword
    /// 0 and the low byte of dword 1, and sorting in bit 31 of dword 1.
    pub(crate) fn of(words: [u32; 4]) -> Self {
        Self {
            base: (u64::from(words[0]) | (u64::from(words[1] & 0xFF) << 32)) << 8,
            sort: words[1] & (1 << 31) != 0,
        }
    }

    /// The node `pointer` names: 64-byte units past the base, the kind in
    /// the low three bits. The 32-bit form's pointer is widened.
    pub(crate) const fn node(self, pointer: u64) -> Node {
        Node {
            address: self.base.wrapping_add((pointer >> 3).wrapping_mul(64)),
            kind: Kind::of(pointer),
        }
    }
}

/// A ray as the instruction takes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Ray {
    /// How far it reaches.
    pub(crate) extent: f32,
    /// Where it starts.
    pub(crate) origin: [f32; 3],
    /// Where it goes.
    pub(crate) direction: [f32; 3],
    /// The inverse of the direction, as the program works it out.
    pub(crate) inverse: [f32; 3],
}

/// The answer of the node test of `node`, the first 32 dwords of a node of
/// `kind`, for `ray`; a box node's children come nearest first when
/// `sort`.
pub(crate) fn answer(kind: Kind, node: &[u32; 32], ray: &Ray, sort: bool) -> [u32; 4] {
    match kind {
        Kind::Triangle(index) => triangle(node, index, ray),
        Kind::Box16 => boxes(node, false, ray, sort),
        Kind::Box32 => boxes(node, true, ray, sort),
        Kind::Instance | Kind::Procedural => MISS,
    }
}

/// The children of the box node `node` the ray enters, nearest first when
/// `sort`, misses as [`NONE`]. Bounds are 32-bit floats from dword 4 when
/// `wide`, else 16-bit ones from dword 4, low half first; each box is
/// min x, y, z then max x, y, z.
fn boxes(node: &[u32; 32], wide: bool, ray: &Ray, sort: bool) -> [u32; 4] {
    let inverse = ray.inverse.map(finite);
    let bound = |at: usize| {
        if wide {
            f32::from_bits(node[4 + at])
        } else {
            let packed = node[4 + at / 2] >> (16 * (at % 2));
            widen(u16::try_from(packed & 0xFFFF).unwrap_or(0))
        }
    };
    let mut entered: [(u32, f32); 4] = std::array::from_fn(|slot| {
        let spans: [(f32, f32); 3] = std::array::from_fn(|axis| {
            let low = (bound(6 * slot + axis) - ray.origin[axis]) * inverse[axis];
            let high = (bound(6 * slot + 3 + axis) - ray.origin[axis]) * inverse[axis];
            (low.min(high), low.max(high))
        });
        let enter = spans[0].0.max(spans[1].0).max(spans[2].0);
        let leave = spans[0].1.min(spans[1].1).min(spans[2].1);
        let child = node[slot];
        let on = child != NONE && !bound(6 * slot).is_nan();
        if on && leave >= enter.max(0.0) && enter < ray.extent {
            (child, enter)
        } else {
            (NONE, f32::INFINITY)
        }
    });
    if sort {
        for (first, second) in [(0, 1), (2, 3), (0, 2), (1, 3), (1, 2)] {
            if entered[second].1 < entered[first].1 {
                entered.swap(first, second);
            }
        }
    }
    entered.map(|(child, _)| child)
}

/// The answer for triangle `index` of the triangle node `node`, by the
/// watertight test: the distance, the denominator and the numerators of
/// the I and J weights, or [`MISS`].
fn triangle(node: &[u32; 32], index: u8, ray: &Ray) -> [u32; 4] {
    let size = ray.direction.map(f32::abs);
    let kz = if size[0] >= size[1] {
        if size[0] >= size[2] { 0 } else { 2 }
    } else if size[1] >= size[2] {
        1
    } else {
        2
    };
    let (kx, ky) = if ray.direction[kz] < 0.0 {
        ((kz + 2) % 3, (kz + 1) % 3)
    } else {
        ((kz + 1) % 3, (kz + 2) % 3)
    };
    let sz = ray.inverse[kz];
    let sx = ray.direction[kx] * sz;
    let sy = ray.direction[ky] * sz;
    let [a, b, c] = vertices(node, index).map(|vertex| {
        let relative: [f32; 3] = std::array::from_fn(|axis| vertex[axis] - ray.origin[axis]);
        [
            relative[kx] - sx * relative[kz],
            relative[ky] - sy * relative[kz],
            sz * relative[kz],
        ]
    });
    let edges = [edge(c, b), edge(a, c), edge(b, a)];
    let mixed = edges.iter().any(|&value| value < 0.0) && edges.iter().any(|&value| value > 0.0);
    let det = edges[0] + (edges[1] + edges[2]);
    let distance = (edges[0] * a[2] + edges[1] * b[2]) + edges[2] * c[2];
    let ahead = (det > 0.0 && distance >= 0.0) || (det < 0.0 && distance <= 0.0);
    if !mixed && ahead {
        [distance, det, edges[1], edges[2]].map(f32::to_bits)
    } else {
        MISS
    }
}

/// The edge function of the sheared vertices `from` and `to`, twice the
/// signed area they make with the ray: from x × to y − from y × to x.
fn edge(from: [f32; 3], to: [f32; 3]) -> f32 {
    from[0] * to[1] - from[1] * to[0]
}

/// `value` held to the finite floats, a NaN taken as the negative bound,
/// as a NaN-ignoring max with -largest then min with largest do.
fn finite(value: f32) -> f32 {
    if value.is_nan() {
        -f32::MAX
    } else {
        value.clamp(-f32::MAX, f32::MAX)
    }
}

/// Triangle `index`'s vertices in test order: the one no weight is for,
/// then I's, then J's. Its id byte in dword 15 gives I's vertex in bits 1
/// and 0 and J's in bits 3 and 2.
fn vertices(node: &[u32; 32], index: u8) -> [[f32; 3]; 3] {
    let index = index & 3;
    let id = node[15] >> (8 * u32::from(index));
    let i = id & 3;
    let j = (id >> 2) & 3;
    let other = 3_u32.wrapping_sub(i).wrapping_sub(j) & 3;
    let map = VERTEX_MAPS[usize::from(index)];
    [other, i, j].map(|corner| {
        let vertex = usize::from((map >> (4 * corner)) & 0xF);
        std::array::from_fn(|axis| f32::from_bits(node[3 * vertex + axis]))
    })
}

/// The value of the 16-bit float `bits`, exactly: subnormals, infinities
/// and NaNs included.
fn widen(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exponent = u32::from((bits >> 10) & 0x1F);
    let fraction = u32::from(bits & 0x3FF);
    let magnitude = match exponent {
        0 => (f32::from(bits & 0x3FF) * SMALLEST_HALF).to_bits(),
        0x1F => 0x7F80_0000 | (fraction << 13),
        _ => ((exponent + 112) << 23) | (fraction << 13),
    };
    f32::from_bits(sign | magnitude)
}
