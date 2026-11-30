//! Where the lanes of a wave put values in the data share. An address is
//! known as the thread's coordinates in its group, each times a constant,
//! plus what every lane holds alike, where the program's arithmetic shows
//! it; lanes whose places such a sum keeps apart never meet, in whatever
//! order they come. A value is known in the lanes active where it was
//! written, which stay known while the execution mask only loses lanes and
//! again once it is restored from the mask saved before.

use super::cfg::BasicBlock;
use super::zeros;
use crate::isa::{Encoding, Instruction, Operand, Ty, bits, byte, half};

/// The register field of `EXEC`'s low word.
const EXEC_LO: u16 = 126;

/// The most a sum may reach and still be known not to wrap around.
const REACH: i64 = 1 << 30;

/// A group's shape: its threads along x, y and z, and how many of those
/// coordinates the program's first vector registers start with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Group {
    /// The threads along each axis.
    pub(super) threads: [u32; 3],
    /// How many coordinates the first vector registers hold.
    pub(super) coordinates: u8,
    /// The scalar registers every wave of the group starts with alike, a
    /// bit each: its user data, its place and `EXEC`.
    pub(super) alike: u128,
}

/// A value each lane computes: its coordinates times `scale`, plus a value
/// every lane holds alike times a factor, plus `offset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Linear {
    /// What each coordinate, x, y and z, is multiplied by.
    scale: [i64; 3],
    /// The value every lane holds alike, by the instruction that read it
    /// and its source field, and its factor.
    origin: Option<(u32, u16, i64)>,
    /// The constant.
    offset: i64,
}

impl Linear {
    /// The constant `value`.
    const fn constant(value: i64) -> Self {
        Self {
            scale: [0; 3],
            origin: None,
            offset: value,
        }
    }

    /// `self` plus `other` times `sign`.
    fn plus(self, other: Self, sign: i64) -> Option<Self> {
        let origin = match (self.origin, other.origin) {
            (None, None) => None,
            (Some(origin), None) => Some(origin),
            (None, Some((at, field, factor))) => Some((at, field, factor * sign)),
            (Some((at, field, factor)), Some((other_at, other_field, other_factor)))
                if (at, field) == (other_at, other_field) =>
            {
                Some((at, field, factor + other_factor * sign))
            }
            _ => return None,
        };
        let scale = [0, 1, 2].map(|axis| self.scale[axis] + other.scale[axis] * sign);
        Some(Self {
            scale,
            origin,
            offset: self.offset + other.offset * sign,
        })
        .filter(|sum| sum.small())
    }

    /// `self` times `factor`.
    fn times(self, factor: i64) -> Option<Self> {
        Some(Self {
            scale: self.scale.map(|scale| scale * factor),
            origin: self
                .origin
                .map(|(at, field, origin)| (at, field, origin * factor)),
            offset: self.offset * factor,
        })
        .filter(|product| product.small())
    }

    /// `self` times `other`, where one is a constant.
    fn product(self, other: Self) -> Option<Self> {
        if other.is_constant() {
            self.times(other.offset)
        } else if self.is_constant() {
            other.times(self.offset)
        } else {
            None
        }
    }

    /// Whether it is a constant.
    fn is_constant(self) -> bool {
        self.scale == [0; 3] && self.origin.is_none()
    }

    /// Whether its parts are small enough to be known not to wrap around.
    fn small(self) -> bool {
        self.scale.iter().all(|scale| scale.abs() < REACH)
            && self.offset.abs() < REACH
            && self
                .origin
                .is_none_or(|(_, _, factor)| factor.abs() < REACH)
    }
}

/// The bytes the lanes of a data share instruction reach: each lane from
/// its coordinates times `scale`, plus a value every lane holds alike, plus
/// `low`, up to the same plus `high`; and, for one reaching two places, the
/// same within `second` too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    /// What each coordinate is multiplied by.
    scale: [i64; 3],
    /// The value every lane holds alike, as [`Linear`] has it.
    origin: Option<(u32, u16, i64)>,
    /// The first byte reached past the rest.
    low: i64,
    /// The byte after the last.
    high: i64,
    /// The other place's first byte and the byte after its last, where an
    /// instruction reaches two.
    second: Option<(i64, i64)>,
}

impl Place {
    /// Whether no lane of a group shaped `group` reaches a byte another lane
    /// does: the coordinates, sorted by their scales, as digits of mixed
    /// radices, each step clearing all the steps below, and a second place
    /// beyond the furthest any lane's first comes from another's.
    pub(super) fn apart(self, group: Group) -> bool {
        let (hull, mut spread) = (self.hull(), 0);
        if self.digits(group, hull.high - hull.low) {
            return true;
        }
        let Some((low, high)) = self.second else {
            return false;
        };
        for axis in 0..3 {
            spread += self.scale[axis].abs() * i64::from(group.threads[axis].max(1) - 1);
        }
        let (first, second) = if low >= self.high {
            ((self.low, self.high), (low, high))
        } else {
            ((low, high), (self.low, self.high))
        };
        let size = (first.1 - first.0).max(second.1 - second.0);
        second.0 - first.1 >= spread && self.digits(group, size)
    }

    /// Whether the coordinates, sorted by their scales, as digits of mixed
    /// radices, keep places `span` bytes long apart.
    fn digits(self, group: Group, span: i64) -> bool {
        let mut axes: Vec<(i64, i64)> = (0..3)
            .filter(|&axis| group.threads[axis] > 1)
            .map(|axis| (self.scale[axis].abs(), i64::from(group.threads[axis])))
            .collect();
        axes.sort_unstable();
        let mut reach = span;
        for (scale, threads) in axes {
            if scale < reach {
                return false;
            }
            reach += scale * (threads - 1);
        }
        reach < REACH
    }

    /// The one place spanning both of `self`'s.
    fn hull(self) -> Self {
        let (low, high) = self.second.map_or((self.low, self.high), |(low, high)| {
            (self.low.min(low), self.high.max(high))
        });
        Self {
            low,
            high,
            second: None,
            ..self
        }
    }

    /// The bytes `self` and `other` reach together, where both are the same
    /// sum of coordinates and constants, so that lanes' places from either
    /// stay apart when these do.
    pub(super) fn with(self, other: Self) -> Option<Self> {
        let (one, two) = (self.hull(), other.hull());
        (one.scale == two.scale && one.origin.is_none() && two.origin.is_none()).then(|| Self {
            low: one.low.min(two.low),
            high: one.high.max(two.high),
            ..one
        })
    }
}

/// What the analysis knows at a point.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Known {
    /// Each vector register's value, and how deep the execution mask was
    /// nested where it was written.
    vectors: Vec<Option<(Linear, u8)>>,
    /// How deep the execution mask is nested: 0 for the lanes the group
    /// started with, one more for each mask taken from it; `None` where not
    /// known.
    depth: Option<u8>,
    /// How deep the execution mask each scalar pair saved was, by its low
    /// word.
    saved: Vec<Option<u8>>,
}

impl Known {
    /// Where a program starts: its coordinates in the first vector registers.
    fn start(group: Group) -> Self {
        let mut vectors = vec![None; 256];
        for axis in 0..usize::from(group.coordinates.min(3)) {
            let mut scale = [0; 3];
            scale[axis] = 1;
            vectors[axis] = Some((
                Linear {
                    scale,
                    origin: None,
                    offset: 0,
                },
                0,
            ));
        }
        Self {
            vectors,
            depth: Some(0),
            saved: vec![None; 128],
        }
    }

    /// What both `self` and `other` know.
    fn meet(&self, other: &Self) -> Self {
        let same = |a: &[Option<(Linear, u8)>], b: &[Option<(Linear, u8)>]| {
            a.iter()
                .zip(b)
                .map(|(a, b)| if a == b { *a } else { None })
                .collect()
        };
        Self {
            vectors: same(&self.vectors, &other.vectors),
            depth: if self.depth == other.depth {
                self.depth
            } else {
                None
            },
            saved: self
                .saved
                .iter()
                .zip(&other.saved)
                .map(|(a, b)| if a == b { *a } else { None })
                .collect(),
        }
    }

    /// The execution mask nested `depth` deep from now on, or not known:
    /// values written deeper are known in lanes no longer active alone.
    fn nest(&mut self, depth: Option<u8>) {
        let kept = depth.unwrap_or(0);
        for value in &mut self.vectors {
            if value.is_some_and(|(_, written)| written > kept) {
                *value = None;
            }
        }
        self.depth = depth;
    }

    /// The value source field `field` holds, for `instruction`.
    fn operand(&self, instruction: &Instruction, field: u16) -> Option<Linear> {
        match Operand::source(field, instruction.literal()) {
            Operand::Int(value) => Some(Linear::constant(value.into())),
            Operand::Literal(value) => Some(Linear::constant(value.cast_signed().into())),
            Operand::Vgpr(register) => self.vectors[usize::from(register)].map(|(value, _)| value),
            _ if field < 106 => Some(Linear {
                scale: [0; 3],
                origin: Some((instruction.offset, field, 1)),
                offset: 0,
            }),
            _ => None,
        }
    }
}

/// The value the vector instruction `name` computes from `sources`.
fn compute(name: &str, sources: &[Option<Linear>]) -> Option<Linear> {
    let source = |index: usize| sources.get(index).copied().flatten();
    let shift = |index: usize| {
        source(index)
            .filter(|amount| amount.is_constant() && (0..31).contains(&amount.offset))
            .map(|amount| 1_i64 << amount.offset)
    };
    match name {
        "v_mov_b32" => source(0),
        "v_add_nc_u32" | "v_add_u32" | "v_add_co_u32" | "v_add_nc_i32" => {
            source(0)?.plus(source(1)?, 1)
        }
        "v_sub_nc_u32" | "v_sub_co_u32" | "v_sub_nc_i32" => source(0)?.plus(source(1)?, -1),
        "v_subrev_nc_u32" | "v_subrev_co_u32" => source(1)?.plus(source(0)?, -1),
        "v_lshlrev_b32" => source(1)?.times(shift(0)?),
        "v_mul_u32_u24" | "v_mul_i32_i24" | "v_mul_lo_u32" | "v_mul_lo_i32" => {
            source(0)?.product(source(1)?)
        }
        "v_mad_u32_u24" | "v_mad_i32_i24" => source(0)?.product(source(1)?)?.plus(source(2)?, 1),
        "v_lshl_add_u32" => source(0)?.times(shift(1)?)?.plus(source(2)?, 1),
        "v_add_lshl_u32" => source(0)?.plus(source(1)?, 1)?.times(shift(2)?),
        "v_add3_u32" => source(0)?.plus(source(1)?, 1)?.plus(source(2)?, 1),
        _ => None,
    }
}

/// The destination and value of a plain vector instruction, `None` for
/// lane moves, partial writes and modifiers.
fn vector(instruction: &Instruction, known: &Known) -> Option<(u8, Option<Linear>)> {
    let op = instruction.op()?;
    let [word, second, ..] = instruction.words;
    let count = op.uses.iter().filter(|ty| ty.encoded()).count();
    let (destination, fields): (u8, Vec<u16>) = match instruction.encoding {
        Encoding::Vop1 | Encoding::Vop2 => {
            let field = half(word, 0, 9);
            if matches!(field, 233 | 234 | 249 | 250) {
                return Some((byte(word, 17, 8), None));
            }
            let mut fields = vec![field];
            if instruction.encoding == Encoding::Vop2 {
                fields.push(256 + half(word, 9, 8));
            }
            (byte(word, 17, 8), fields)
        }
        Encoding::Vop3 if !matches!(op.defs.first(), Some(Ty::Mask | Ty::Exec)) => {
            let plain = bits(word, 11, 5) == 0 && bits(second, 27, 5) == 0;
            let fields = (0..count.min(3))
                .map(|index| half(second, 9 * u32::try_from(index).unwrap_or(0), 9))
                .collect();
            if !plain {
                return Some((byte(word, 0, 8), None));
            }
            (byte(word, 0, 8), fields)
        }
        _ => return None,
    };
    let sources: Vec<Option<Linear>> = fields
        .iter()
        .map(|&field| known.operand(instruction, field))
        .collect();
    Some((destination, compute(op.name, &sources)))
}

/// What is known after `instruction`, `known` before it.
fn after(instruction: &Instruction, mut known: Known) -> Known {
    let name = instruction.name();
    let word = instruction.words[0];
    let (destination, source) = (byte(word, 16, 7), half(word, 0, 8));
    let pair = |field: u16| usize::from(field.min(127));
    match instruction.encoding {
        Encoding::Sop1 if name.ends_with("exec_b64") => {
            known.saved[pair(destination.into())] = known.depth;
            let narrows = matches!(
                name,
                "s_and_saveexec_b64" | "s_andn1_saveexec_b64" | "s_andn1_wrexec_b64"
            );
            let depth = known.depth.and_then(|depth| depth.checked_add(1));
            known.nest(if narrows { depth } else { None });
            return known;
        }
        Encoding::Sop1 if name == "s_mov_b64" && u16::from(destination) == EXEC_LO => {
            let depth = known.saved[pair(source)];
            known.nest(depth);
            return known;
        }
        Encoding::Sop1 if name == "s_mov_b64" && source == EXEC_LO => {
            known.saved[pair(destination.into())] = known.depth;
            return known;
        }
        Encoding::Sop2 if u16::from(destination) == EXEC_LO && name.ends_with("_b64") => {
            let (a, b) = (half(word, 0, 8), half(word, 8, 8));
            let other = if a == EXEC_LO { b } else { a };
            let depth = match name {
                "s_and_b64" if a == EXEC_LO || b == EXEC_LO => {
                    known.depth.and_then(|depth| depth.checked_add(1))
                }
                "s_andn2_b64" if a == EXEC_LO => known.depth.and_then(|depth| depth.checked_add(1)),
                "s_andn2_b64" if b == EXEC_LO => {
                    let base = known.saved[pair(a)];
                    known.nest(base);
                    base.and_then(|depth| depth.checked_add(1))
                }
                "s_or_b64" if a == EXEC_LO || b == EXEC_LO => known.saved[pair(other)]
                    .filter(|&saved| known.depth.is_some_and(|depth| saved <= depth)),
                _ => None,
            };
            known.nest(depth);
            return known;
        }
        _ => {}
    }
    if let Some((first, count)) = scalar_writes(instruction) {
        let start = usize::from(first).saturating_sub(1);
        let end = (usize::from(first) + usize::from(count)).min(128);
        for saved in known.saved.get_mut(start..end).unwrap_or_default() {
            *saved = None;
        }
    }
    let op = instruction.op();
    if op.is_some_and(|op| op.defs.first() == Some(&Ty::Exec)) {
        let depth = known.depth.and_then(|depth| depth.checked_add(1));
        known.nest(depth);
        return known;
    }
    if let Some((register, value)) = vector(instruction, &known) {
        let size = op
            .and_then(|op| op.defs.first())
            .map_or(1, |ty| ty.dwords(true));
        for offset in 0..size {
            if let Some(slot) = known
                .vectors
                .get_mut(usize::from(register) + usize::from(offset))
            {
                *slot = None;
            }
        }
        if let (Some(value), Some(depth), 1) = (value, known.depth, size) {
            known.vectors[usize::from(register)] = Some((value, depth));
        }
        return known;
    }
    let (first, count) = if instruction.encoding == Encoding::Ds {
        returned(instruction)
    } else {
        zeros::vector_writes(instruction)
    };
    let end = (usize::from(first) + usize::from(count)).min(256);
    for value in known
        .vectors
        .get_mut(usize::from(first)..end)
        .unwrap_or_default()
    {
        *value = None;
    }
    known
}

/// The scalar registers `instruction` may write, the first and a count
/// enough for its widest form.
fn scalar_writes(instruction: &Instruction) -> Option<(u8, u8)> {
    let [word, second, ..] = instruction.words;
    let op = instruction.op()?;
    let name = op.name;
    let mask = |position: usize| op.defs.get(position) == Some(&Ty::Mask);
    match instruction.encoding {
        Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopk => Some((byte(word, 16, 7), 2)),
        Encoding::Smem => Some((byte(word, 6, 7), 16)),
        Encoding::Vopc if bits(word, 0, 9) == 249 && bits(second, 15, 1) != 0 => {
            Some((byte(second, 8, 7), 2))
        }
        Encoding::Vopc => Some((106, 2)),
        Encoding::Vop1 if name == "v_readfirstlane_b32" => Some((byte(word, 17, 8), 1)),
        Encoding::Vop2 if mask(1) => Some((106, 2)),
        Encoding::Vop3 if mask(0) || name == "v_readlane_b32" || name == "v_readfirstlane_b32" => {
            Some((byte(word, 0, 8), 2))
        }
        Encoding::Vop3 if mask(1) => Some((byte(word, 8, 7), 2)),
        _ => None,
    }
}

/// The vector registers a data share instruction returns values to, the
/// first and a count.
fn returned(instruction: &Instruction) -> (u8, u8) {
    let name = instruction.name();
    let first = byte(instruction.words[1], 24, 8);
    let wide = ["b64", "u64", "i64", "f64"]
        .iter()
        .any(|suffix| name.ends_with(suffix));
    let count = if name.starts_with("ds_read2") {
        if wide { 4 } else { 2 }
    } else if name.starts_with("ds_read") || name.contains("_rtn") {
        if name.ends_with("b128") {
            4
        } else if name.ends_with("b96") {
            3
        } else if wide {
            2
        } else {
            1
        }
    } else {
        u8::from(matches!(
            name,
            "ds_swizzle_b32"
                | "ds_permute_b32"
                | "ds_bpermute_b32"
                | "ds_append"
                | "ds_consume"
                | "ds_ordered_count"
        ))
    };
    (first, count)
}

/// The bytes past its address each lane of the data share instruction
/// `instruction` reaches: from the first, up to after the last, and the
/// same for a second place, for one reaching two.
fn window(instruction: &Instruction) -> ((i64, i64), Option<(i64, i64)>) {
    let name = instruction.name();
    let word = instruction.words[0];
    let typed = name.rsplit('_').next().unwrap_or_default();
    let size: i64 = match typed {
        "b8" | "u8" | "i8" => 1,
        "b16" | "u16" | "i16" => 2,
        "b64" | "u64" | "i64" | "f64" => 8,
        "b96" => 3 * 4,
        "b128" => 4 * 4,
        _ => 4,
    };
    let size = if name.contains("_d16") || name.contains("d16_hi") {
        2
    } else {
        size
    };
    if name.starts_with("ds_write2") || name.starts_with("ds_read2") {
        let stride = if name.contains("st64") {
            64 * size
        } else {
            size
        };
        let (first, second) = (
            i64::from(bits(word, 0, 8)) * stride,
            i64::from(bits(word, 8, 8)) * stride,
        );
        return ((first, first + size), Some((second, second + size)));
    }
    let offset = i64::from(bits(word, 0, 16));
    ((offset, offset + size), None)
}

/// The places each data share instruction's lanes reach, where known, by
/// instruction.
pub(super) fn places(
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    group: Group,
) -> Vec<Option<Place>> {
    let mut entries: Vec<Option<Known>> = vec![None; blocks.len()];
    if let Some(first) = entries.first_mut() {
        *first = Some(Known::start(group));
    }
    let mut pending = vec![0_usize];
    while let Some(at) = pending.pop() {
        let (Some(block), Some(Some(mut known))) = (blocks.get(at), entries.get(at).cloned())
        else {
            continue;
        };
        for instruction in &instructions[block.start..block.end] {
            known = after(instruction, known);
        }
        for next in block.successors() {
            let merged = entries[next]
                .as_ref()
                .map_or_else(|| known.clone(), |entry| entry.meet(&known));
            if entries[next].as_ref() != Some(&merged) {
                entries[next] = Some(merged);
                pending.push(next);
            }
        }
    }
    let mut found = vec![None; instructions.len()];
    for (block, entry) in blocks.iter().zip(entries) {
        let Some(mut known) = entry else {
            continue;
        };
        for index in block.start..block.end {
            let instruction = &instructions[index];
            if instruction.encoding == Encoding::Ds {
                let address = usize::from(byte(instruction.words[1], 0, 8));
                let ((low, high), second) = window(instruction);
                found[index] = known.vectors[address].map(|(form, _)| Place {
                    scale: form.scale,
                    origin: form.origin,
                    low: form.offset + low,
                    high: form.offset + high,
                    second: second.map(|(low, high)| (form.offset + low, form.offset + high)),
                });
            }
            known = after(instruction, known);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{Group, places};
    use crate::isa;
    use crate::translate::cfg;
    use crate::translate::run::{LITERAL, ds, inline, sop1, sopp, v, vop1, vop2, vop3, vopc};

    /// The register field of `VCC`'s low word.
    const VCC: u32 = 106;

    /// Whether each data share instruction of `words`, in a group shaped
    /// `threads` with coordinates for its axes of more than one, keeps its
    /// lanes' places apart; `None` where not known.
    fn apart(words: &[u32], threads: [u32; 3]) -> Vec<Option<bool>> {
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let instructions = isa::decode(&code).unwrap();
        let group = Group {
            alike: 0,
            threads,
            coordinates: 3,
        };
        places(&instructions, &cfg::blocks(&instructions), group)
            .into_iter()
            .zip(&instructions)
            .filter(|(_, instruction)| instruction.encoding == isa::Encoding::Ds)
            .map(|(place, _)| place.map(|place| place.apart(group)))
            .collect()
    }

    /// Addresses of rows and columns of the coordinates keep lanes apart
    /// where each step clears the one below, also once a mask taken from the
    /// group's is restored; one coordinate alone in a group of rows does not.
    #[test]
    fn keeps_coordinates_apart() {
        let mut words = vec![
            vop3("v_lshl_add_u32", 3, [v(1), inline(4), v(0)], 0)[0],
            vop3("v_lshl_add_u32", 3, [v(1), inline(4), v(0)], 0)[1],
            vop2("v_lshlrev_b32", 3, inline(2), 3),
            vop2("v_lshlrev_b32", 8, inline(1), 3),
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
            vop2("v_add_nc_u32", 5, LITERAL, 3),
            64,
            sop1("s_mov_b64", 126, 4),
            vop2("v_lshlrev_b32", 6, inline(2), 0),
        ];
        words.extend(ds("ds_write_b32", 3, [0, 0], 0, 0));
        words.extend(ds("ds_write2_b32", 8, [0, 1], 0, 0x0100));
        words.extend(ds("ds_write_b64", 3, [0, 0], 0, 0));
        words.extend(ds("ds_write_b32", 6, [0, 0], 0, 0));
        words.extend(ds("ds_write_b32", 5, [0, 0], 0, 0));
        words.push(vop1("v_mov_b32", 7, inline(0)));
        words.extend(ds("ds_write_b32", 7, [0, 0], 0, 0));
        words.push(sopp("s_endpgm", 0));
        assert_eq!(
            apart(&words, [16, 4, 1]),
            [
                Some(true),
                Some(true),
                Some(false),
                Some(false),
                None,
                Some(false)
            ]
        );
    }
}
