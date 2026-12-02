//! The front's behaviour cases, on machine code encoded by opcode name.

use std::collections::BTreeSet;

use super::forms::{without_early_outs, without_skips};
use super::ir::{Block, Exit, Op, Program, Value};
use super::user_table::{has_table, replace_loads};
use super::{FrontError, build};
use crate::isa::effects::Register;
use crate::isa::{self, Encoding};
use crate::native::{self, Dispatch, RootKind, RootParameter, Stage, StageIo};

/// The source field of an inline integer from 0 to 64.
const fn int(value: u32) -> u32 {
    128 + value
}

/// The 9-bit source field of a VGPR.
const fn vgpr(register: u32) -> u32 {
    256 + register
}

/// The source field that says a 32-bit literal follows.
const LITERAL: u32 = 255;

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
fn sop2(name: &str, sdst: u32, ssrc0: u32, ssrc1: u32) -> u32 {
    0x8000_0000 | (opcode(Encoding::Sop2, name) << 23) | (sdst << 16) | (ssrc1 << 8) | ssrc0
}

/// `name sdst, imm16`.
fn sopk(name: &str, sdst: u32, imm: u16) -> u32 {
    0xB000_0000 | (opcode(Encoding::Sopk, name) << 23) | (sdst << 16) | u32::from(imm)
}

/// `name sdst, ssrc0`.
fn sop1(name: &str, sdst: u32, ssrc0: u32) -> u32 {
    0xBE80_0000 | (sdst << 16) | (opcode(Encoding::Sop1, name) << 8) | ssrc0
}

/// `name ssrc0, ssrc1`.
fn sopc(name: &str, ssrc0: u32, ssrc1: u32) -> u32 {
    0xBF00_0000 | (opcode(Encoding::Sopc, name) << 16) | (ssrc1 << 8) | ssrc0
}

/// `name imm16`: a branch's counts dwords from the next instruction.
fn sopp(name: &str, imm: i16) -> u32 {
    0xBF80_0000 | (opcode(Encoding::Sopp, name) << 16) | u32::from(imm.cast_unsigned())
}

/// `name vdst, src0`.
fn vop1(name: &str, vdst: u32, src0: u32) -> u32 {
    0x7E00_0000 | (vdst << 17) | (opcode(Encoding::Vop1, name) << 9) | src0
}

/// `name vdst, src0, src1` in the long encoding.
fn vop3(name: &str, vdst: u32, src0: u32, src1: u32) -> [u32; 2] {
    [
        0xD400_0000 | (opcode(Encoding::Vop3, name) << 16) | vdst,
        src0 | (src1 << 9),
    ]
}

/// `name src0, vsrc1`: a compare writing VCC, or EXEC for `v_cmpx`.
fn vopc(name: &str, src0: u32, vsrc1: u32) -> u32 {
    0x7C00_0000 | (opcode(Encoding::Vopc, name) << 17) | (vsrc1 << 9) | src0
}

/// `name sdata, s[sbase:sbase + 1], offset`, with no register offset.
fn smem(name: &str, sdata: u32, sbase: u32, offset: u32) -> [u32; 2] {
    [
        0xF400_0000 | (opcode(Encoding::Smem, name) << 18) | (sdata << 6) | (sbase / 2),
        offset | (125 << 25),
    ]
}

/// The bytes of `words`.
fn code(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// The program form of `words`.
fn built(words: &[u32], wave64: bool, vgprs: u16) -> Program {
    build(&code(words), wave64, vgprs).unwrap()
}

/// The value the program enters with in `register`.
fn input(program: &Program, register: Register) -> Option<Value> {
    program
        .inputs
        .iter()
        .find(|(known, _)| *known == register)
        .map(|(_, value)| *value)
}

/// The value `op` reads from `register`.
fn read(op: &Op, register: Register) -> Option<Value> {
    op.reads
        .iter()
        .find(|(known, _)| *known == register)
        .map(|(_, value)| *value)
}

/// The value `op` writes to `register`.
fn written(op: &Op, register: Register) -> Option<Value> {
    op.writes
        .iter()
        .find(|(known, _)| *known == register)
        .map(|(_, value)| *value)
}

/// The registers `op` reads.
fn reads_of(op: &Op) -> BTreeSet<Register> {
    op.reads.iter().map(|(register, _)| *register).collect()
}

/// The names of a block's instructions.
fn names(block: &Block) -> Vec<&'static str> {
    block.ops.iter().map(|op| op.machine.name()).collect()
}

/// Scalar register `code`.
const fn s(code: u16) -> Register {
    Register::scalar(code)
}

/// Spec case 22: `s_ttracedata_imm` decodes as SOPP 0x28 and the program
/// form drops it.
#[test]
fn drops_trace_data() {
    let words = [sopp("s_ttracedata_imm", 0x1234), sopp("s_endpgm", 0)];
    let first = isa::instruction(&code(&words), 0).unwrap();
    assert_eq!((first.encoding, first.opcode), (Encoding::Sopp, 0x28));
    let program = built(&words, false, 8);
    assert_eq!(names(&program.blocks[0]), ["s_endpgm"]);
}

/// Spec case 24: a branch around a scalar move joins with one phi for the
/// moved register; vector moves read the old value of their destination
/// and EXEC, both halves in a wave of 64.
#[test]
fn joins_with_a_phi() {
    for wave64 in [false, true] {
        let program = built(
            &[
                sopc("s_cmp_eq_u32", 0, 1),
                sopp("s_cbranch_scc1", 1),
                sop1("s_mov_b32", 2, int(0)),
                vop1("v_mov_b32", 0, 2),
                vop1("v_mov_b32", 1, 0),
                sopp("s_endpgm", 0),
            ],
            wave64,
            8,
        );
        assert_eq!(program.blocks.len(), 3);
        let (head, arm, join) = (&program.blocks[0], &program.blocks[1], &program.blocks[2]);
        assert_eq!(
            head.exit,
            Exit::Branch {
                taken: 2,
                not_taken: 1
            }
        );
        assert_eq!(arm.exit, Exit::Jump(2));
        assert_eq!(join.predecessors, [0, 1]);
        assert_eq!(
            read(&head.ops[1], Register::SCC),
            written(&head.ops[0], Register::SCC)
        );
        assert_eq!(join.phis.len(), 1);
        let phi = &join.phis[0];
        assert_eq!(phi.register, s(2));
        assert_eq!(
            phi.arguments.iter().copied().map(Some).collect::<Vec<_>>(),
            [input(&program, s(2)), written(&arm.ops[0], s(2))]
        );
        assert_eq!(read(&join.ops[0], s(2)), Some(phi.value));
        let second = &join.ops[1];
        let mut expected = BTreeSet::from([s(0), s(126), Register::vector(1)]);
        if wave64 {
            expected.insert(s(127));
        }
        assert_eq!(reads_of(second), expected);
        for register in expected {
            assert_eq!(read(second, register), input(&program, register));
        }
    }
}

/// Spec case 25: `s_bitset1_b32` and `s_addk_i32` read their destination's
/// entry value; `s_mov_b32` does not read its destination.
#[test]
fn reads_tied_destinations() {
    let program = built(
        &[
            sop1("s_bitset1_b32", 13, int(3)),
            sopk("s_addk_i32", 14, 1),
            sop1("s_mov_b32", 15, int(0)),
            sopp("s_endpgm", 0),
        ],
        false,
        8,
    );
    let ops = &program.blocks[0].ops;
    assert_eq!(read(&ops[0], s(13)), input(&program, s(13)));
    assert!(read(&ops[0], s(13)).is_some());
    assert_eq!(read(&ops[1], s(14)), input(&program, s(14)));
    assert!(read(&ops[1], s(14)).is_some());
    assert_eq!(read(&ops[2], s(15)), None);
}

/// Spec case 26: a counted loop has no entry inputs and one phi for its
/// counter at the loop block, from the entry move and the add.
#[test]
fn counts_in_a_loop() {
    let program = built(
        &[
            sop1("s_mov_b32", 0, int(0)),
            sop2("s_add_u32", 0, 0, int(1)),
            sopc("s_cmp_lg_u32", 0, int(4)),
            sopp("s_cbranch_scc1", -3),
            sopp("s_endpgm", 0),
        ],
        false,
        8,
    );
    assert_eq!(program.inputs, []);
    let (entry, body) = (&program.blocks[0], &program.blocks[1]);
    assert_eq!(body.predecessors, [0, 1]);
    assert_eq!(body.phis.len(), 1);
    let phi = &body.phis[0];
    let add = &body.ops[0];
    assert_eq!(phi.register, s(0));
    assert_eq!(
        phi.arguments.iter().copied().map(Some).collect::<Vec<_>>(),
        [written(&entry.ops[0], s(0)), written(add, s(0))]
    );
    assert_eq!(read(add, s(0)), Some(phi.value));
    assert_eq!(read(&body.ops[1], s(0)), written(add, s(0)));
}

/// Spec case 27: `s_nop` then a far jump: the first block keeps the four
/// jump instructions and jumps to the block at the target, and the carry
/// add reads the add's SCC.
#[test]
fn far_jumps() {
    let program = built(
        &[
            sopp("s_nop", 0),
            sop1("s_getpc_b64", 8, 0),
            sop2("s_add_u32", 8, 8, LITERAL),
            20,
            sop2("s_addc_u32", 9, 9, int(0)),
            sop1("s_setpc_b64", 0, 8),
            0xFFFF_FFFF,
            sopp("s_endpgm", 0),
        ],
        false,
        8,
    );
    let block = &program.blocks[0];
    assert_eq!(
        names(block),
        ["s_getpc_b64", "s_add_u32", "s_addc_u32", "s_setpc_b64"]
    );
    assert_eq!(block.exit, Exit::Jump(1));
    assert_eq!(program.blocks[1].offset, 28);
    assert_eq!(
        read(&block.ops[2], Register::SCC),
        written(&block.ops[1], Register::SCC)
    );
}

/// Spec case 28: `s_movrels_b32` is refused by name at its offset.
#[test]
fn refuses_scalar_relative_moves() {
    let result = build(
        &code(&[sop1("s_movrels_b32", 0, 1), sopp("s_endpgm", 0)]),
        false,
        8,
    );
    assert_eq!(
        result,
        Err(FrontError::Refusal {
            offset: 0,
            what: "s_movrels_b32"
        })
    );
}

/// Spec case 29: an M0-relative write covers the VGPRs from its
/// destination to the last, an M0-relative read those from its source;
/// past the program's VGPRs the code is invalid.
#[test]
fn moves_relative_to_m0() {
    let words = [
        vop1("v_movreld_b32", 2, vgpr(1)),
        vop1("v_movrels_b32", 0, vgpr(4)),
        sopp("s_endpgm", 0),
    ];
    let program = built(&words, false, 6);
    let ops = &program.blocks[0].ops;
    let vgprs = |range: std::ops::Range<u16>| range.map(Register::vector).collect::<BTreeSet<_>>();
    let writes: BTreeSet<Register> = ops[0]
        .writes
        .iter()
        .map(|(register, _)| *register)
        .collect();
    assert_eq!(writes, vgprs(2..6));
    let reads = reads_of(&ops[0]);
    assert!(reads.is_superset(&vgprs(1..6)) && reads.contains(&s(124)));
    let writes: BTreeSet<Register> = ops[1]
        .writes
        .iter()
        .map(|(register, _)| *register)
        .collect();
    assert_eq!(writes, vgprs(0..1));
    let reads = reads_of(&ops[1]);
    assert!(reads.is_superset(&vgprs(4..6)) && reads.contains(&Register::vector(0)));
    assert_eq!(
        read(&ops[1], Register::vector(4)),
        written(&ops[0], Register::vector(4))
    );
    assert!(matches!(
        build(&code(&words), false, 4),
        Err(FrontError::Isa { .. })
    ));
}

/// Code that does not decode is invalid where it goes wrong, with one
/// reason for each kind.
#[test]
fn reports_where_code_goes_wrong() {
    let end = sopp("s_endpgm", 0);
    let invalid = |bytes: &[u8], offset: u32, reason: &'static str| {
        assert_eq!(
            build(bytes, false, 0),
            Err(FrontError::Isa { offset, reason })
        );
    };
    let into_literal = [
        sopp("s_cbranch_scc0", 1),
        sop1("s_mov_b32", 0, LITERAL),
        sopp("s_nop", 0),
        end,
    ];
    invalid(&[0; 6], 4, "the code is not whole dwords");
    invalid(
        &code(&[sopp("s_nop", 0), 0xFFFF_FFFF, end]),
        4,
        "no RDNA2 encoding",
    );
    invalid(
        &code(&[sopp("s_nop", 0), sop1("s_mov_b32", 0, LITERAL)]),
        4,
        "the code ends inside an instruction",
    );
    invalid(
        &code(&[sopp("s_nop", 0), sopp("s_branch", 5), end]),
        4,
        "a branch leaves the code",
    );
    invalid(
        &code(&into_literal),
        8,
        "a branch lands inside an instruction",
    );
}

/// One diamond: a compare of two constants, a branch to the second arm,
/// two arms setting s3 (s1 in the first when `writes_s1`), and a join
/// jumping `onward` dwords past its next instruction.
fn diamond(onward: i16, writes_s1: bool) -> [u32; 6] {
    [
        sopc("s_cmp_eq_u32", int(0), int(0)),
        sopp("s_cbranch_scc1", 2),
        sop1("s_mov_b32", if writes_s1 { 1 } else { 3 }, int(5)),
        sopp("s_branch", 1),
        sop1("s_mov_b32", 3, int(2)),
        sopp("s_branch", onward),
    ]
}

/// The dwords from one diamond's start to the next.
const DIAMOND: i16 = 6;

/// `s1 = 0; s2 = 0`, then a jump `onward` dwords past its next
/// instruction.
fn prologue(onward: i16) -> [u32; 3] {
    [
        sop1("s_mov_b32", 1, int(0)),
        sop1("s_mov_b32", 2, int(0)),
        sopp("s_branch", onward),
    ]
}

/// `s4 = s1 + s2` and the end.
fn epilogue() -> [u32; 2] {
    [sop2("s_add_u32", 4, 1, 2), sopp("s_endpgm", 0)]
}

/// `count` diamonds after the prologue and before the epilogue, laid out
/// in order or in reverse order; the diamond `writing` (if any) sets s1 in
/// its first arm.
fn diamonds(count: i16, reverse: bool, writing: Option<i16>) -> Vec<u32> {
    let mut words = Vec::new();
    if reverse {
        words.extend(prologue(DIAMOND * (count - 1)));
        for index in (0..count).rev() {
            let onward = if index + 1 == count {
                DIAMOND * (count - 1)
            } else {
                -2 * DIAMOND
            };
            words.extend(diamond(onward, writing == Some(index)));
        }
    } else {
        words.extend(prologue(0));
        for index in 0..count {
            words.extend(diamond(0, writing == Some(index)));
        }
    }
    words.extend(epilogue());
    words
}

/// The phis of the whole program.
fn phis(program: &Program) -> usize {
    program.blocks.iter().map(|block| block.phis.len()).sum()
}

/// The program's last block.
fn last(program: &Program) -> &Block {
    program.blocks.last().unwrap()
}

/// Spec case 30: 4,096 chained diamonds, laid out in order or in reverse,
/// leave no inputs and no phis, take as many blocks either way, and the
/// final add reads the first writes of s1 and s2.
#[test]
fn chains_diamonds() {
    let forward = built(&diamonds(4096, false, None), false, 8);
    let reverse = built(&diamonds(4096, true, None), false, 8);
    assert_eq!(forward.blocks.len(), reverse.blocks.len());
    for program in [&forward, &reverse] {
        assert_eq!(program.inputs, []);
        assert_eq!(phis(program), 0);
        let first = &program.blocks[0].ops;
        let add = program
            .blocks
            .iter()
            .flat_map(|block| &block.ops)
            .find(|op| op.machine.name() == "s_add_u32")
            .unwrap();
        assert_eq!(read(add, s(1)), written(&first[0], s(1)));
        assert_eq!(read(add, s(2)), written(&first[1], s(2)));
    }
}

/// Spec case 32: in a chain of diamonds with one real join of s1, only
/// that phi stays, from the arm's write and the first write, while s2
/// keeps its first write; around a loop, only the header's phi for s1
/// stays.
#[test]
fn keeps_real_joins() {
    let program = built(&diamonds(16, false, Some(7)), false, 8);
    assert_eq!(phis(&program), 1);
    let join = program
        .blocks
        .iter()
        .find(|block| !block.phis.is_empty())
        .unwrap();
    let phi = &join.phis[0];
    assert_eq!(phi.register, s(1));
    let arm = &program.blocks[join.predecessors[0]];
    let first = &program.blocks[0].ops;
    assert_eq!(
        phi.arguments.iter().copied().map(Some).collect::<Vec<_>>(),
        [written(&arm.ops[0], s(1)), written(&first[0], s(1))]
    );
    let add = &last(&program).ops[0];
    assert_eq!(read(add, s(1)), Some(phi.value));
    assert_eq!(read(add, s(2)), written(&first[1], s(2)));

    let mut words = Vec::from(prologue(0));
    for _ in 0..16 {
        words.extend(diamond(0, false));
    }
    let latch = 3 + 16 * DIAMOND;
    words.extend([
        sop2("s_add_u32", 1, 1, int(1)),
        sopc("s_cmp_lg_u32", 1, int(8)),
        sopp("s_cbranch_scc1", -latch),
    ]);
    words.extend(epilogue());
    let program = built(&words, false, 8);
    assert_eq!(phis(&program), 1);
    let header = &program.blocks[1];
    assert_eq!(header.phis.len(), 1);
    assert_eq!(header.phis[0].register, s(1));
    let latch_block = &program.blocks[header.predecessors[1]];
    assert_eq!(
        header.phis[0]
            .arguments
            .iter()
            .copied()
            .map(Some)
            .collect::<Vec<_>>(),
        [
            written(&program.blocks[0].ops[0], s(1)),
            written(&latch_block.ops[0], s(1))
        ]
    );
}

/// A deterministic generator of random numbers: xorshift with a
/// multiplied output.
struct Random(u64);

impl Random {
    /// The next number.
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number below `bound`.
    fn below(&mut self, bound: u32) -> u32 {
        u32::try_from(self.next() >> 32).unwrap() % bound
    }

    /// One of `names`.
    fn pick<'a>(&mut self, names: &[&'a str]) -> &'a str {
        let index = self.below(u32::try_from(names.len()).unwrap());
        names[usize::try_from(index).unwrap()]
    }

    /// A scalar source: a register, an inline constant or VCC.
    fn scalar(&mut self) -> u32 {
        match self.below(4) {
            0 => int(self.below(65)),
            1 => 106,
            _ => self.below(108),
        }
    }

    /// A vector source: a VGPR, a scalar register or an inline constant.
    fn vector(&mut self) -> u32 {
        match self.below(3) {
            0 => vgpr(self.below(24)),
            1 => self.below(106),
            _ => int(self.below(65)),
        }
    }
}

/// A random program of up to 48 instructions: scalar and vector work,
/// compares, lane saves and restores, relative moves, branches anywhere
/// within it, and ends.
fn random_program(random: &mut Random) -> Vec<u32> {
    let count = 1 + random.below(48);
    let span = i16::try_from(count).unwrap();
    let mut words = Vec::new();
    for _ in 0..count {
        match random.below(12) {
            0 | 1 => {
                let name = random.pick(&["s_add_u32", "s_and_b64", "s_cselect_b32", "s_lshl_b32"]);
                words.push(sop2(
                    name,
                    random.below(106),
                    random.scalar(),
                    random.scalar(),
                ));
            }
            2 => {
                let name =
                    random.pick(&["s_mov_b32", "s_mov_b64", "s_and_saveexec_b64", "s_not_b32"]);
                words.push(sop1(name, random.below(106), random.scalar()));
            }
            3 => {
                let name = random.pick(&["s_cmp_eq_u32", "s_cmp_lg_u32", "s_bitcmp1_b32"]);
                words.push(sopc(name, random.scalar(), random.scalar()));
            }
            4 | 5 => {
                let name = random.pick(&[
                    "s_branch",
                    "s_cbranch_scc0",
                    "s_cbranch_scc1",
                    "s_cbranch_vccz",
                    "s_cbranch_execz",
                ]);
                let offset = i16::try_from(random.below(2 * count + 1)).unwrap() - span;
                words.push(sopp(name, offset));
            }
            6 => {
                let name =
                    random.pick(&["v_mov_b32", "v_movrels_b32", "v_movreld_b32", "v_not_b32"]);
                words.push(vop1(name, random.below(24), random.vector()));
            }
            7 | 8 => {
                let lane = int(random.below(64));
                words.extend(if random.below(2) == 0 {
                    vop3("v_writelane_b32", random.below(24), random.below(106), lane)
                } else {
                    vop3(
                        "v_readlane_b32",
                        random.below(106),
                        vgpr(random.below(24)),
                        lane,
                    )
                });
            }
            9 => words.extend(vop3(
                "v_add_nc_u32",
                random.below(24),
                random.vector(),
                random.vector(),
            )),
            10 => words.push(sopp("s_nop", 0)),
            _ => words.push(sopp("s_endpgm", 0)),
        }
    }
    words.push(sopp("s_endpgm", 0));
    words
}

/// The program form never panics on random programs: it builds each or
/// says why not.
#[test]
fn takes_random_programs() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut built = 0;
    for _ in 0..10_000 {
        let words = random_program(&mut random);
        let wave64 = random.below(2) == 1;
        let vgprs = u16::try_from(1 + random.below(32)).unwrap();
        if let Ok(program) = build(&code(&words), wave64, vgprs) {
            built += 1;
            without_early_outs(&program);
            without_skips(&program, false);
            without_skips(&program, true);
        }
    }
    assert!(built > 4_000, "{built} built");
}

/// Spec case 33's `if (v0 < s0) { s6 = 5; v1 = s6; region_end }` in a wave
/// of 64, s20 holding a copy of s6 made before it, `after` following the
/// join's EXEC restore.
fn skip(region_end: &[u32], after: &[u32]) -> Program {
    let region: Vec<u32> = [sop1("s_mov_b32", 6, int(5)), vop1("v_mov_b32", 1, 6)]
        .into_iter()
        .chain(region_end.iter().copied())
        .collect();
    let mut words = vec![
        sop1("s_mov_b32", 20, 6),
        vopc("v_cmp_gt_u32", 0, 0),
        sop1("s_and_saveexec_b64", 2, 106),
        sopp("s_cbranch_execz", i16::try_from(region.len()).unwrap()),
    ];
    words.extend(region);
    words.push(sop2("s_or_b64", 126, 126, 2));
    words.extend(after);
    words.push(sopp("s_endpgm", 0));
    built(&words, true, 4)
}

/// Whether the skip of [`skip`]'s program goes in the shallow and the deep
/// form; a skip that goes leaves its block jumping to the region.
fn skips_removed(program: &Program) -> [bool; 2] {
    [false, true].map(|deep| {
        let (form, stalled) = without_skips(program, deep);
        assert_eq!(stalled, []);
        form.is_some_and(|form| {
            assert_eq!(form.blocks[0].exit, Exit::Jump(1));
            assert_eq!(names(&form.blocks[0]).last(), Some(&"s_and_saveexec_b64"));
            true
        })
    })
}

/// Spec case 33: a region changing s6 read after the join keeps its skip
/// in both forms; copying s6 back from s20 at its end lets the deep form
/// drop it; nothing reading s6 drops it in both; s[6:7] moved into EXEC
/// and overwritten at once lets the deep form drop it.
#[test]
fn removes_skips() {
    let read_after = [vop1("v_mov_b32", 2, 6)];
    assert_eq!(skips_removed(&skip(&[], &read_after)), [false, false]);
    let copied_back = [sop1("s_mov_b32", 6, 20)];
    assert_eq!(
        skips_removed(&skip(&copied_back, &read_after)),
        [false, true]
    );
    assert_eq!(skips_removed(&skip(&[], &[])), [true, true]);
    let overwritten = [sop1("s_mov_b64", 126, 6), sop1("s_mov_b64", 126, 2)];
    assert_eq!(skips_removed(&skip(&[], &overwritten)), [false, true]);
}

/// A branch to a lone `s_endpgm` when no lane is left goes, the block
/// jumping on and the end block no longer reached dropped; a program with
/// no such branch has no form without early-outs.
#[test]
fn removes_early_outs() {
    let program = built(
        &[
            sop1("s_and_saveexec_b64", 2, 106),
            sopp("s_cbranch_execz", 2),
            vop1("v_mov_b32", 1, int(1)),
            sopp("s_endpgm", 0),
            sopp("s_endpgm", 0),
        ],
        true,
        4,
    );
    assert_eq!(program.blocks.len(), 3);
    let form = without_early_outs(&program).unwrap();
    assert_eq!(form.blocks.len(), 2);
    assert_eq!(form.blocks[0].exit, Exit::Jump(1));
    assert_eq!(names(&form.blocks[0]), ["s_and_saveexec_b64"]);
    assert_eq!(names(&form.blocks[1]), ["v_mov_b32", "s_endpgm"]);
    assert!(without_skips(&program, false).0.is_some());
    assert!(without_early_outs(&skip(&[], &[])).is_none());
}

/// A skipped loop that goes round for ever with no lane left keeps its
/// skip in both forms, reported at the region's offset.
#[test]
fn keeps_skips_of_loops_that_stall() {
    let program = built(
        &[
            sop1("s_and_saveexec_b64", 2, 106),
            sopp("s_cbranch_execz", 2),
            vop1("v_not_b32", 1, vgpr(1)),
            sopp("s_cbranch_execz", -2),
            sop2("s_or_b64", 126, 126, 2),
            sopp("s_endpgm", 0),
        ],
        true,
        4,
    );
    for deep in [false, true] {
        assert_eq!(without_skips(&program, deep), (None, vec![8]));
    }
}

/// A compute program with RSRC2 `rsrc2` and root parameters of `layout`:
/// each its kind, first user-data dword and dwords.
fn compute(rsrc2: u32, layout: &[(RootKind, u8, u32)]) -> native::Program {
    native::Program {
        stage: Stage::Cs,
        wave64: false,
        vgprs: 4,
        sgprs: 0,
        lds_bytes: 0,
        layout: layout
            .iter()
            .zip(0..)
            .map(|(&(kind, user_data, dwords), slot)| RootParameter {
                kind,
                table_offset: 0,
                dwords,
                base_register: 0,
                user_data,
                slot,
            })
            .collect(),
        bindings: Vec::new(),
        io: StageIo::Compute(Dispatch {
            rsrc2,
            threads: [64, 1, 1],
        }),
        code: Vec::new(),
    }
}

/// Spec case 59's table loads: the address formed from s0 and the low byte
/// of s1, then a dword at 0x10 into s5 and two at 0 into s[0:1], `after`
/// following them.
fn table_loads(after: &[u32]) -> Program {
    let mut words = vec![
        sop2("s_and_b32", 3, 1, LITERAL),
        0xFF,
        sop1("s_mov_b32", 2, 0),
    ];
    words.extend(smem("s_load_dword", 5, 2, 0x10));
    words.extend(smem("s_load_dwordx2", 0, 2, 0));
    words.extend(after);
    words.push(sopp("s_endpgm", 0));
    built(&words, false, 4)
}

/// The names of every instruction of `program`.
fn all_names(program: &Program) -> Vec<&'static str> {
    program.blocks.iter().flat_map(names).collect()
}

/// Spec cases 59 to 61: loads of declared parameters become entry inputs
/// and the address goes with them; parameters in registers change
/// nothing; an undeclared dword read later keeps its load and the address.
#[test]
fn replaces_user_table_loads() {
    let declared = [
        (RootKind::Descriptor, 16, 2),
        (RootKind::Descriptor, 18, 2),
        (RootKind::Constants, 20, 16),
    ];
    let program = compute(0x88, &declared);
    assert!(has_table(&program));
    let mut form = table_loads(&[]);
    assert_eq!(replace_loads(&mut form, &program), 2);
    assert_eq!(all_names(&form), ["s_endpgm"]);
    let inputs: Vec<Register> = form.inputs.iter().map(|(register, _)| *register).collect();
    assert_eq!(inputs, [s(16), s(17), s(20)]);

    let in_registers = compute(0xC, &[(RootKind::Descriptor, 0, 2)]);
    assert!(!has_table(&in_registers));
    let mut form = table_loads(&[]);
    let before = form.clone();
    assert_eq!(replace_loads(&mut form, &in_registers), 0);
    assert_eq!(form, before);

    let one = compute(0x88, &[(RootKind::Descriptor, 16, 2)]);
    let mut form = table_loads(&[vop1("v_mov_b32", 0, 5)]);
    assert_eq!(replace_loads(&mut form, &one), 1);
    assert_eq!(
        all_names(&form),
        [
            "s_and_b32",
            "s_mov_b32",
            "s_load_dword",
            "v_mov_b32",
            "s_endpgm"
        ]
    );
    assert!(input(&form, s(0)).is_some() && input(&form, s(16)).is_some());
}
