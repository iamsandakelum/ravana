//! Machine code encoded by opcode name, for the tests.

use crate::front::build;
use crate::front::ir::Program;
use crate::isa::Encoding;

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
