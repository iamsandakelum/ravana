//! Machine code encoded by opcode name, lookups in its program form and a
//! seeded generator, for the tests.

use crate::front::build;
use crate::front::ir::{Program, Site, Value};
use crate::isa::Encoding;
use crate::isa::effects::Register;

/// The source field of an inline integer from 0 to 64.
pub(crate) const fn int(value: u32) -> u32 {
    128 + value
}

/// The 9-bit source field of a VGPR.
pub(crate) const fn vgpr(register: u32) -> u32 {
    256 + register
}

/// The source field that says a 32-bit literal follows.
pub(crate) const LITERAL: u32 = 255;

/// The opcode of `name` in `encoding`'s table.
fn opcode(encoding: Encoding, name: &str) -> u32 {
    let index = encoding
        .table()
        .iter()
        .position(|op| op.as_ref().is_some_and(|op| op.name == name))
        .unwrap();
    u32::try_from(index).unwrap()
}

/// `name sdst, ssrc0, ssrc1`.
pub(crate) fn sop2(name: &str, sdst: u32, ssrc0: u32, ssrc1: u32) -> u32 {
    0x8000_0000 | (opcode(Encoding::Sop2, name) << 23) | (sdst << 16) | (ssrc1 << 8) | ssrc0
}

/// `name sdst, imm16`.
pub(crate) fn sopk(name: &str, sdst: u32, imm: u16) -> u32 {
    0xB000_0000 | (opcode(Encoding::Sopk, name) << 23) | (sdst << 16) | u32::from(imm)
}

/// `name sdst, ssrc0`.
pub(crate) fn sop1(name: &str, sdst: u32, ssrc0: u32) -> u32 {
    0xBE80_0000 | (sdst << 16) | (opcode(Encoding::Sop1, name) << 8) | ssrc0
}

/// `name ssrc0, ssrc1`.
pub(crate) fn sopc(name: &str, ssrc0: u32, ssrc1: u32) -> u32 {
    0xBF00_0000 | (opcode(Encoding::Sopc, name) << 16) | (ssrc1 << 8) | ssrc0
}

/// `name imm16`: a branch's counts dwords from the next instruction.
pub(crate) fn sopp(name: &str, imm: i16) -> u32 {
    0xBF80_0000 | (opcode(Encoding::Sopp, name) << 16) | u32::from(imm.cast_unsigned())
}

/// `name vdst, src0`.
pub(crate) fn vop1(name: &str, vdst: u32, src0: u32) -> u32 {
    0x7E00_0000 | (vdst << 17) | (opcode(Encoding::Vop1, name) << 9) | src0
}

/// `name vdst, src0, vsrc1`; a carry or select reads VCC, and a carry
/// writes it.
pub(crate) fn vop2(name: &str, vdst: u32, src0: u32, vsrc1: u32) -> u32 {
    (opcode(Encoding::Vop2, name) << 25) | (vdst << 17) | (vsrc1 << 9) | src0
}

/// `name vdst, src0, src1` in the long encoding; a compare's `vdst` is the
/// scalar destination.
pub(crate) fn vop3(name: &str, vdst: u32, src0: u32, src1: u32) -> [u32; 2] {
    [
        0xD400_0000 | (opcode(Encoding::Vop3, name) << 16) | vdst,
        src0 | (src1 << 9),
    ]
}

/// `name vdst, src0, src1, src2` in the long encoding.
pub(crate) fn vop3_three(name: &str, vdst: u32, src0: u32, src1: u32, src2: u32) -> [u32; 2] {
    let [head, tail] = vop3(name, vdst, src0, src1);
    [head, tail | (src2 << 18)]
}

/// `name vdst, sdst, src0, src1, src2` in the long encoding, the carry out
/// written to `sdst`.
pub(crate) fn vop3_carry(
    name: &str,
    vdst: u32,
    sdst: u32,
    [src0, src1, src2]: [u32; 3],
) -> [u32; 2] {
    let [head, tail] = vop3_three(name, vdst, src0, src1, src2);
    [head | (sdst << 8), tail]
}

/// `name vdst, src0, src1, src2` in the packed encoding: a source's low
/// half is its high one where its bit of `opsel` is set, its high half
/// the high one where its bit of `opsel_hi` is, and `neg_hi` negates the
/// high halves.
pub(crate) fn vop3p(
    name: &str,
    vdst: u32,
    [src0, src1, src2]: [u32; 3],
    [opsel, opsel_hi, neg_hi]: [u32; 3],
) -> [u32; 2] {
    [
        0xCC00_0000
            | (opcode(Encoding::Vop3p, name) << 16)
            | ((opsel_hi >> 2) << 14)
            | (opsel << 11)
            | (neg_hi << 8)
            | vdst,
        src0 | (src1 << 9) | (src2 << 18) | ((opsel_hi & 3) << 27),
    ]
}

/// The source field that says the sub-dword addressing dword follows.
pub(crate) const SDWA: u32 = 0xF9;

/// The source field that says a DPP dword follows.
pub(crate) const DPP: u32 = 0xFA;

/// The sub-dword addressing dword of VGPR source `src0`: the destination's
/// selection and fill, the selections of sources 0 and 1, and their sign
/// extensions, one bit each.
pub(crate) fn sdwa(
    src0: u32,
    [dst_sel, dst_unused]: [u32; 2],
    [src0_sel, src1_sel]: [u32; 2],
    sext: u32,
) -> u32 {
    src0 | (dst_sel << 8)
        | (dst_unused << 11)
        | (src0_sel << 16)
        | ((sext & 1) << 19)
        | (src1_sel << 24)
        | ((sext >> 1) << 27)
}

/// The long encoding's source field of attribute `attr`'s `channel`, its
/// high 16 bits when `high`.
pub(crate) fn attribute(attr: u32, channel: u32, high: bool) -> u32 {
    attr | (channel << 6) | (u32::from(high) << 8)
}

/// `name vdst, vsrc, attr<attr>.<channel>`: `vsrc` is the weight's VGPR,
/// or for `v_interp_mov_f32` the vertex, 0 P10, 1 P20 and 2 P0.
pub(crate) fn vintrp(name: &str, vdst: u32, vsrc: u32, attr: u32, channel: u32) -> u32 {
    0xC800_0000
        | (vdst << 18)
        | (opcode(Encoding::Vintrp, name) << 16)
        | (attr << 10)
        | (channel << 8)
        | vsrc
}

/// `exp target, sources enable:enable`, with `done` and `compr` as given;
/// a compressed export's four halves come from `sources[0]` and
/// `sources[1]`.
pub(crate) fn exp(target: u32, enable: u32, sources: [u8; 4], done: bool, compr: bool) -> [u32; 2] {
    [
        0xF800_0000 | enable | (target << 4) | (u32::from(compr) << 10) | (u32::from(done) << 11),
        u32::from_le_bytes(sources),
    ]
}

/// `name src0, vsrc1`: a compare writing VCC, or EXEC for `v_cmpx`.
pub(crate) fn vopc(name: &str, src0: u32, vsrc1: u32) -> u32 {
    0x7C00_0000 | (opcode(Encoding::Vopc, name) << 17) | (vsrc1 << 9) | src0
}

/// `name sdata, s[sbase:sbase + 1], offset`, with no register offset.
pub(crate) fn smem(name: &str, sdata: u32, sbase: u32, offset: u32) -> [u32; 2] {
    [
        0xF400_0000 | (opcode(Encoding::Smem, name) << 18) | (sdata << 6) | (sbase / 2),
        offset | (125 << 25),
    ]
}

/// `name sdata, s[sbase:sbase + 1], soffset offset:offset`.
pub(crate) fn smem_offset(
    name: &str,
    sdata: u32,
    sbase: u32,
    offset: u32,
    soffset: u32,
) -> [u32; 2] {
    let [head, _] = smem(name, sdata, sbase, offset);
    [head, offset | (soffset << 25)]
}

/// `name vdata, vaddr, s[srsrc:srsrc + 3], soffset offen offset:offset`.
pub(crate) fn mubuf(
    name: &str,
    vdata: u32,
    vaddr: u32,
    srsrc: u32,
    soffset: u32,
    offset: u32,
) -> [u32; 2] {
    let op = opcode(Encoding::Mubuf, name);
    [
        0xE000_0000 | ((op >> 7) << 25) | ((op & 0x7F) << 18) | (1 << 12) | offset,
        vaddr | (vdata << 8) | ((srsrc / 4) << 16) | (soffset << 24),
    ]
}

/// `name vdata, vaddr, s[srsrc:..], s[ssamp:ssamp + 3] dmask:0xf` over one
/// dimension; an eight-dword resource.
pub(crate) fn mimg(name: &str, vdata: u32, vaddr: u32, srsrc: u32, ssamp: u32) -> [u32; 2] {
    let op = opcode(Encoding::Mimg, name);
    [
        0xF000_0000 | ((op & 0x7F) << 18) | (0xF << 8) | (op >> 7),
        vaddr | (vdata << 8) | ((srsrc / 4) << 16) | ((ssamp / 4) << 21),
    ]
}

/// `name vdata, vaddr, s[srsrc:srsrc + 3], soffset format:format offen
/// offset:offset`.
pub(crate) fn mtbuf(
    name: &str,
    [vdata, vaddr, srsrc, soffset]: [u32; 4],
    format: u32,
    offset: u32,
) -> [u32; 2] {
    let op = opcode(Encoding::Mtbuf, name);
    [
        0xE800_0000 | (format << 19) | ((op & 7) << 16) | (1 << 12) | offset,
        vaddr | (vdata << 8) | ((srsrc / 4) << 16) | ((op >> 3) << 21) | (soffset << 24),
    ]
}

/// `name vdst, vaddr, s[saddr:saddr + 1] offset:offset`; `saddr` 125 for
/// none, the address then a VGPR pair.
pub(crate) fn global(name: &str, vdst: u32, vaddr: u32, saddr: u32, offset: u32) -> [u32; 2] {
    [
        0xDC00_0000 | (opcode(Encoding::Global, name) << 18) | (2 << 14) | (offset & 0xFFF),
        vaddr | (saddr << 16) | (vdst << 24),
    ]
}

/// `name vdst, vaddr offset:offset` reading the local data share.
pub(crate) fn ds(name: &str, vdst: u32, vaddr: u32, offset: u32) -> [u32; 2] {
    [
        0xD800_0000 | (opcode(Encoding::Ds, name) << 18) | offset,
        vaddr | (vdst << 24),
    ]
}

/// The bytes of `words`.
pub(crate) fn code(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// The program form of `words`.
pub(crate) fn built(words: &[u32], wave64: bool, vgprs: u16) -> Program {
    build(&code(words), wave64, vgprs).unwrap()
}

/// The site of the `nth` instruction named `name`, in block order.
pub(crate) fn find(program: &Program, name: &str, nth: usize) -> Site {
    program
        .blocks
        .iter()
        .enumerate()
        .flat_map(|(block, body)| {
            body.ops
                .iter()
                .enumerate()
                .map(move |(op, instruction)| (Site { block, op }, instruction.machine.name()))
        })
        .filter(|&(_, found)| found == name)
        .nth(nth)
        .map(|(site, _)| site)
        .unwrap()
}

/// The entry value of `register`.
pub(crate) fn input(program: &Program, register: Register) -> Value {
    program
        .inputs
        .iter()
        .find(|(known, _)| *known == register)
        .map(|&(_, value)| value)
        .unwrap()
}

/// The value the instruction at `site` writes to `register`.
pub(crate) fn written(program: &Program, site: Site, register: Register) -> Value {
    program
        .op(site)
        .writes
        .iter()
        .find(|(known, _)| *known == register)
        .map(|&(_, value)| value)
        .unwrap()
}

/// A seeded generator of random numbers: xorshift with a multiplied
/// output.
pub(crate) struct Random(pub(crate) u64);

impl Random {
    /// The next number.
    pub(crate) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number below `bound`.
    pub(crate) fn below<T: TryFrom<u64> + TryInto<u64>>(&mut self, bound: T) -> T {
        let bound: u64 = bound.try_into().ok().unwrap();
        T::try_from((self.next() >> 32) % bound).ok().unwrap()
    }

    /// One of `items`.
    pub(crate) fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }

    /// A number from `low` up to `high`, `high` itself left out.
    pub(crate) fn between(&mut self, low: f32, high: f32) -> f32 {
        let fraction = u32::try_from(self.next() >> 41).unwrap();
        low + (high - low) * (f32::from_bits(0x3F80_0000 | fraction) - 1.0)
    }
}
