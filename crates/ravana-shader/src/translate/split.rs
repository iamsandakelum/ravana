//! Whether a wave of 64 can run as two PC waves of 32, one for each half,
//! with the console's results.
//!
//! Each PC wave runs the program for its half alone. Its lane masks keep
//! the console's layout: its own word exact, the other zero in `EXEC` and
//! in the masks its lanes make. That gives the console's results when
//! nothing ties the halves together: no lane reads the other half, no mask
//! is taken as a number, and no lane meets the data share another half's
//! lane used since a barrier, except in a group of one wave, whose barriers
//! the console's compiler drops: a barrier between the halves goes there.
//! Where a half with no lanes active may go another way than the console,
//! at a branch on `EXEC` being zero or on a mask of a condition both halves
//! hold alike, what it skips or runs apart keeps its lanes off, meets no
//! barrier, and changes nothing it reads after.
//!
//! In a group of one wave the halves also trade: words of masks a count
//! reads, lanes' values, turns at one place of the data share, and whether
//! a mask a branch tests is zero over the wave, so that both take a branch
//! no half could skip alone as the console does.

use std::collections::HashSet;

use super::cfg::{BasicBlock, Exit, join, region};
use super::places::{self, Group, Place};
use super::uniform;
use super::zeros::{self, Zeros};
use crate::isa::{Encoding, Instruction, Op, Operand, TIED, Ty, bits, byte, half};

/// Scalar register fields, a bit each, the condition code in the place of
/// `NULL`, which holds nothing.
type Set = u128;

/// Vector registers, a bit each.
type Vectors = [u128; 2];

/// The register field of `VCC`'s low word.
const VCC_LO: u8 = 106;

/// The register field of `M0`.
const M0: u8 = 124;

/// The bit of the condition code: `NULL`'s field.
const SCC: u8 = 125;

/// The register field of `EXEC`'s low word.
const EXEC_LO: u8 = 126;

/// Both words of `EXEC`.
const EXEC: Set = 3 << EXEC_LO;

/// The source field value of the inline integer 0.
const ZERO: u16 = 128;

/// The source field value of the inline integer -1.
const MINUS_ONE: u16 = 193;

/// Whether `instruction` acts for each active lane: a vector instruction.
fn vector(instruction: &Instruction) -> bool {
    !matches!(
        instruction.encoding,
        Encoding::Sop1
            | Encoding::Sop2
            | Encoding::Sopk
            | Encoding::Sopc
            | Encoding::Sopp
            | Encoding::Smem
    )
}

/// The bit of field `field`; none for `NULL` and fields past the registers.
const fn bit(field: u16) -> Set {
    if field < 128 && field != SCC as u16 {
        1 << field
    } else {
        0
    }
}

/// Whether `set` holds field `field`.
const fn has(set: Set, field: u16) -> bool {
    field < 128 && set >> field & 1 != 0
}

/// `count` register fields from `first`.
fn span(first: u16, count: u8) -> Set {
    (0..u16::from(count)).fold(0, |set, offset| set | bit(first + offset))
}

/// The registers source field `field` reads, `count` from it: registers,
/// those the zero tests of `VCC` and `EXEC` read, or the condition code.
fn source(field: u16, count: u8) -> Set {
    match field {
        251 => span(u16::from(VCC_LO), 2),
        252 => EXEC,
        253 => 1 << SCC,
        _ => span(field, count),
    }
}

/// The registers `op`'s first encoded definition spans.
fn defined(op: &Op) -> u8 {
    op.defs
        .iter()
        .find(|ty| ty.encoded())
        .map_or(0, |ty| ty.dwords(true))
}

/// The condition code, when `op` writes it.
fn condition(op: &Op) -> Set {
    if op.defs.contains(&Ty::Scc) {
        1 << SCC
    } else {
        0
    }
}

/// The condition code, when `op` reads it.
fn tested(op: &Op) -> Set {
    if op.uses.contains(&Ty::Scc) {
        1 << SCC
    } else {
        0
    }
}

/// How an instruction uses the scalar registers.
#[derive(Debug, Clone, Copy, Default)]
struct Use {
    /// The registers it reads as numbers.
    numbers: Set,
    /// The registers it reads otherwise: masks a bit per lane, words of a
    /// word-wise operation, the condition code a branch tests.
    others: Set,
    /// The low words of the pairs it reads as lane masks.
    pairs: Set,
    /// The registers it surely writes.
    writes: Set,
    /// The registers it may write.
    clobbers: Set,
    /// The pair, from its low word, it writes a lane mask of its own to.
    made: Option<u8>,
    /// Whether that mask holds a condition both halves hold alike: set in
    /// every active lane where it holds, zero where it does not.
    uniform: bool,
    /// Whether, writing `EXEC`, it only clears lanes.
    narrows: bool,
    /// What it does besides reading and writing registers.
    duty: Duty,
    /// The vector registers a plain comparison making a lane mask reads.
    compare: Option<Vectors>,
    /// Its word-wise form, when it has one.
    logic: Option<Logic>,
}

/// What an instruction does besides reading and writing registers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Duty {
    /// Nothing more.
    #[default]
    Plain,
    /// It saves `EXEC` in the pair it makes.
    Saves,
    /// It counts or searches a lane mask, or a word of one, that the
    /// halves trade where they meet.
    Counts,
}

/// What a word-wise operation does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// `and`.
    And,
    /// `or`.
    Or,
    /// `xor`.
    Xor,
    /// The first and not the second.
    AndNot,
    /// A choice by the condition code.
    Choose,
    /// A move.
    Copy,
    /// The others: complements and conditional moves.
    Other,
}

/// A word-wise operation: each word of the result from that word of the
/// sources.
#[derive(Debug, Clone, Copy)]
struct Logic {
    /// The destination field.
    destination: u8,
    /// The source fields.
    sources: [u16; 2],
    /// The words: 1 or 2.
    words: u8,
    /// What it does.
    gate: Gate,
}

impl Logic {
    /// Whether the other half's word of its result is zero where `cleared`
    /// says its sources' are.
    fn clean(self, cleared: impl Fn(u16) -> bool) -> bool {
        let [a, b] = self.sources;
        self.words == 2
            && match self.gate {
                Gate::And => cleared(a) || cleared(b),
                Gate::AndNot | Gate::Copy => cleared(a),
                Gate::Or | Gate::Xor | Gate::Choose => cleared(a) && cleared(b),
                Gate::Other => false,
            }
    }

    /// Whether the word it writes to `field` is the one there before, the
    /// other source's word being in `zeros`.
    fn keeps_word(self, field: u16, zeros: Zeros) -> bool {
        let base = u16::from(self.destination);
        let Some(word) = field
            .checked_sub(base)
            .filter(|&word| word < u16::from(self.words))
        else {
            return false;
        };
        let zero = |source: u16| {
            source == ZERO || source == SCC.into() || (source < 128 && has(zeros, source + word))
        };
        let [a, b] = self.sources;
        match self.gate {
            Gate::Or | Gate::Xor => (a == base && zero(b)) || (b == base && zero(a)),
            Gate::AndNot => a == base && zero(b),
            _ => false,
        }
    }

    /// Whether its result holds a condition both halves hold alike, where
    /// each source does as `held` says: `EXEC` without such a mask holds
    /// the opposite condition.
    fn uniform(self, held: impl Fn(u16) -> bool) -> bool {
        let gated = match self.gate {
            Gate::And | Gate::Or | Gate::Choose | Gate::Copy => true,
            Gate::AndNot => self.sources[0] == u16::from(EXEC_LO),
            _ => false,
        };
        self.words == 2 && gated && self.sources.into_iter().all(held)
    }

    /// Whether, writing `EXEC`, it only clears lanes.
    fn narrows(self) -> bool {
        let exec = u16::from(EXEC_LO);
        self.destination == EXEC_LO
            && self.words == 2
            && match self.gate {
                Gate::And => self.sources.contains(&exec),
                Gate::AndNot => self.sources[0] == exec,
                _ => false,
            }
    }
}

/// How `instruction` uses the scalar registers, or why the halves cannot
/// run apart where it ties them together: a lane write to a register of
/// `spilled` keeps the value whole, a lane mask's word too.
fn usage(instruction: &Instruction, trading: bool, spilled: Vectors) -> Result<Use, &'static str> {
    let mut found = match used(instruction) {
        Err("lane reads by scalar registers") if trading => {
            long(instruction, instruction.op().ok_or("unknown opcodes")?)
        }
        other => other?,
    };
    if trading && counts_lanes(instruction.name()) {
        found.others |= found.numbers;
        found.numbers = 0;
        found.duty = Duty::Counts;
    }
    if let Some((true, register, _)) = lane_access(instruction)
        && covers(spilled, vgprs(register, 1))
    {
        let value = source(half(instruction.words[1], 0, 9), 1);
        found.numbers &= !value;
        found.others |= value;
    }
    if vector(instruction) {
        found.others |= EXEC;
    }
    Ok(found)
}

/// Whether the instruction `name` counts or searches the lanes of a mask:
/// what the halves can trade their words of to come to the console's
/// answer.
fn counts_lanes(name: &str) -> bool {
    matches!(
        name,
        "s_ff1_i32_b64"
            | "s_ff0_i32_b64"
            | "s_flbit_i32_b64"
            | "s_bcnt1_i32_b64"
            | "s_bcnt0_i32_b64"
            | "v_mbcnt_lo_u32_b32"
            | "v_mbcnt_hi_u32_b32"
    )
}

/// How `instruction` uses the scalar registers it names, or why the halves
/// cannot run apart where it ties them together.
fn used(instruction: &Instruction) -> Result<Use, &'static str> {
    let op = instruction.op().ok_or("unknown opcodes")?;
    crossing(instruction, op.name)?;
    let [word, second, ..] = instruction.words;
    let numbers = |numbers: Set| Use {
        numbers,
        ..Use::default()
    };
    Ok(match instruction.encoding {
        Encoding::Sop2 => sop2(op, word),
        Encoding::Sop1 => sop1(op, word),
        Encoding::Sopc => {
            let mut sizes = op.uses.iter().filter(|ty| ty.encoded());
            let numbers = [half(word, 0, 8), half(word, 8, 8)]
                .into_iter()
                .fold(0, |set, field| {
                    set | sizes.next().map_or(0, |ty| source(field, ty.dwords(true)))
                });
            Use {
                numbers,
                writes: 1 << SCC,
                clobbers: 1 << SCC,
                ..Use::default()
            }
        }
        Encoding::Sopk => sopk(op, word)?,
        Encoding::Sopp => Use {
            others: match op.name {
                "s_cbranch_scc0" | "s_cbranch_scc1" => 1 << SCC,
                "s_cbranch_execz" | "s_cbranch_execnz" => EXEC,
                "s_cbranch_vccz" | "s_cbranch_vccnz" => span(VCC_LO.into(), 2),
                _ => 0,
            },
            ..Use::default()
        },
        Encoding::Smem => smem(op.name, word, second)?,
        Encoding::Vop1 | Encoding::Vop2 | Encoding::Vopc => short(instruction, op),
        Encoding::Vop3 | Encoding::Vop3p => long(instruction, op),
        Encoding::Mubuf | Encoding::Mtbuf => {
            numbers(span(u16::from(byte(second, 16, 5)) * 4, 4) | source(half(second, 24, 8), 1))
        }
        Encoding::Mimg => {
            let filtered = ["image_sample", "image_gather", "image_get_lod"]
                .iter()
                .any(|prefix| op.name.starts_with(prefix));
            let sampler = if filtered {
                span(u16::from(byte(second, 21, 5)) * 4, 4)
            } else {
                0
            };
            let resource = if bits(word, 15, 1) == 0 { 8 } else { 4 };
            numbers(span(u16::from(byte(second, 16, 5)) * 4, resource) | sampler)
        }
        Encoding::Global | Encoding::Scratch => {
            let address = byte(second, 16, 7);
            let count = if instruction.encoding == Encoding::Global {
                2
            } else {
                1
            };
            numbers(if address >= 125 {
                0
            } else {
                span(address.into(), count)
            })
        }
        Encoding::Vintrp => numbers(bit(M0.into())),
        Encoding::Flat | Encoding::Ds | Encoding::Exp => Use::default(),
    })
}

/// Refuses an instruction that ties the halves of a wave together.
fn crossing(instruction: &Instruction, name: &str) -> Result<(), &'static str> {
    let refusal = match name {
        "ds_bpermute_b32" | "ds_permute_b32" => "lane permutes over a wave",
        "ds_append" | "ds_consume" | "ds_ordered_count" => "wave counters",
        "s_sendmsg" | "s_sendmsghalt" | "s_ttracedata" => "messages",
        "s_trap" | "s_call_b64" | "s_rfe_b64" | "s_swappc_b64" => "calls and traps",
        "buffer_gl0_inv" | "buffer_gl1_inv" | "s_dcache_inv" | "s_gl1_inv" | "s_dcache_wb" => {
            "cache invalidations"
        }
        "v_readlane_b32" if half(instruction.words[1], 9, 9) < 128 => {
            "lane reads by scalar registers"
        }
        _ if name.starts_with("s_movrel") => "relative scalar registers",
        _ if name.starts_with("ds_gws") => "wave barriers in memory",
        _ if name.starts_with("s_cbranch_cdbg") => "debug branches",
        _ if name.ends_with("exec_b32") => "32-bit saves of EXEC",
        _ if instruction.encoding == Encoding::Ds && bits(instruction.words[0], 17, 1) != 0 => {
            "the global data share"
        }
        _ => return Ok(()),
    };
    Err(refusal)
}

/// A SOP2 instruction's use: word-wise for logic and choices, by number
/// for the rest.
fn sop2(op: &Op, word: u32) -> Use {
    let destination = byte(word, 16, 7);
    let mut sizes = op.uses.iter().filter(|ty| ty.encoded());
    let (a, b) = (half(word, 0, 8), half(word, 8, 8));
    let reads = [a, b].into_iter().fold(0, |set, field| {
        set | sizes.next().map_or(0, |ty| source(field, ty.dwords(true)))
    });
    let words = defined(op);
    let writes = span(destination.into(), words) | condition(op);
    let stem = op.name.trim_end_matches("_b32").trim_end_matches("_b64");
    let gate = match stem {
        "s_and" => Gate::And,
        "s_or" => Gate::Or,
        "s_xor" => Gate::Xor,
        "s_andn2" => Gate::AndNot,
        "s_cselect" => Gate::Choose,
        "s_orn2" | "s_nand" | "s_nor" | "s_xnor" => Gate::Other,
        _ => {
            return Use {
                numbers: reads | tested(op),
                writes,
                clobbers: writes,
                ..Use::default()
            };
        }
    };
    let pairs = if words == 2 {
        [a, b].into_iter().fold(0, |set, field| set | bit(field))
    } else {
        0
    };
    let logic = Logic {
        destination,
        sources: [a, b],
        words,
        gate,
    };
    Use {
        others: reads | tested(op),
        pairs,
        writes,
        clobbers: writes,
        narrows: logic.narrows(),
        logic: Some(logic),
        ..Use::default()
    }
}

/// A SOP1 instruction's use: word-wise for moves, complements and saves
/// of `EXEC`, by number for the rest.
fn sop1(op: &Op, word: u32) -> Use {
    let name = op.name;
    let destination = byte(word, 16, 7);
    let a = half(word, 0, 8);
    let reads = op
        .uses
        .iter()
        .find(|ty| ty.encoded())
        .map_or(0, |ty| source(a, ty.dwords(true)));
    let words = defined(op);
    let target = span(destination.into(), words);
    if name.ends_with("exec_b64") {
        let writes = target | EXEC | condition(op);
        let narrows = matches!(
            name,
            "s_and_saveexec_b64" | "s_andn1_saveexec_b64" | "s_andn1_wrexec_b64"
        );
        return Use {
            others: reads | EXEC,
            pairs: bit(a) | bit(EXEC_LO.into()),
            writes,
            clobbers: writes,
            made: (destination != SCC).then_some(destination),
            uniform: narrows,
            narrows,
            duty: Duty::Saves,
            ..Use::default()
        };
    }
    let gate = match name.trim_end_matches("_b32").trim_end_matches("_b64") {
        "s_mov" => Gate::Copy,
        "s_not" | "s_wqm" | "s_cmov" => Gate::Other,
        _ => {
            let old = if name.starts_with("s_bitset") {
                target
            } else {
                0
            };
            let writes = target | condition(op);
            return Use {
                numbers: reads | old | tested(op),
                writes,
                clobbers: writes,
                ..Use::default()
            };
        }
    };
    let (writes, sources, old) = if name.starts_with("s_cmov") {
        (condition(op), [a, destination.into()], target)
    } else {
        (target | condition(op), [a, ZERO], 0)
    };
    let logic = Logic {
        destination,
        sources,
        words,
        gate,
    };
    Use {
        others: reads | old | tested(op),
        pairs: if words == 2 { bit(a) } else { 0 },
        writes,
        clobbers: writes | target,
        narrows: logic.narrows(),
        logic: Some(logic),
        ..Use::default()
    }
}

/// A SOPK instruction's use of its register.
fn sopk(op: &Op, word: u32) -> Result<Use, &'static str> {
    let register = byte(word, 16, 7);
    let one = span(register.into(), 1);
    let name = op.name;
    let (numbers, writes) = match name {
        "s_movk_i32" | "s_getreg_b32" => (0, one),
        "s_addk_i32" | "s_mulk_i32" => (one, one | condition(op)),
        "s_setreg_b32" | "s_waitcnt_vscnt" | "s_waitcnt_vmcnt" | "s_waitcnt_expcnt"
        | "s_waitcnt_lgkmcnt" => (one, 0),
        "s_setreg_imm32_b32" | "s_version" => (0, 0),
        "s_cmovk_i32" => {
            return Ok(Use {
                others: one | 1 << SCC,
                clobbers: one,
                logic: Some(Logic {
                    destination: register,
                    sources: [ZERO, register.into()],
                    words: 1,
                    gate: Gate::Other,
                }),
                ..Use::default()
            });
        }
        _ if name.starts_with("s_cmpk_") => (one, 1 << SCC),
        _ => return Err("scalar forms with a constant"),
    };
    Ok(Use {
        numbers,
        writes,
        clobbers: writes,
        ..Use::default()
    })
}

/// A scalar memory instruction's use: its address registers by number,
/// and the registers it loads.
fn smem(name: &str, word: u32, second: u32) -> Result<Use, &'static str> {
    let data = byte(word, 6, 7).into();
    if name.starts_with("s_memtime") || name.starts_with("s_memrealtime") {
        let writes = span(data, 2);
        return Ok(Use {
            writes,
            clobbers: writes,
            ..Use::default()
        });
    }
    let base = if name.starts_with("s_buffer_load") {
        4
    } else if name.starts_with("s_load") {
        2
    } else {
        return Err("scalar memory forms");
    };
    let count = [("x16", 16), ("x8", 8), ("x4", 4), ("x2", 2)]
        .iter()
        .find(|(part, _)| name.contains(part))
        .map_or(1, |&(_, count)| count);
    let writes = span(data, count);
    Ok(Use {
        numbers: span(u16::from(byte(word, 0, 6)) * 2, base) | source(half(second, 25, 7), 1),
        writes,
        clobbers: writes,
        ..Use::default()
    })
}

/// A short vector instruction's use: scalar sources by number, `VCC` as a
/// mask, and the mask a comparison or carry writes.
fn short(instruction: &Instruction, op: &Op) -> Use {
    let [word, second, ..] = instruction.words;
    let field = half(word, 0, 9);
    let first = op.uses.iter().find(|ty| ty.encoded());
    let size = first.map_or(1, |ty| ty.dwords(true));
    let sdwa = field == 249;
    let mut numbers = match field {
        _ if first.is_none() => 0,
        249 if bits(second, 23, 1) != 0 => span(byte(second, 0, 8).into(), 1),
        233 | 234 | 249 | 250 => 0,
        _ => source(field, size),
    };
    if sdwa && instruction.encoding != Encoding::Vop1 && bits(second, 31, 1) != 0 {
        numbers |= span(byte(word, 9, 8).into(), 1);
    }
    if op.name.starts_with("v_movrel") {
        numbers |= bit(M0.into());
    }
    let (others, pairs) = if op.uses.contains(&Ty::Mask) {
        (span(VCC_LO.into(), 2), bit(VCC_LO.into()))
    } else {
        (0, 0)
    };
    let made = match op.defs {
        [Ty::Mask, ..] if sdwa && bits(second, 15, 1) != 0 => Some(byte(second, 8, 7)),
        [Ty::Mask, ..] | [_, Ty::Mask, ..] => Some(VCC_LO),
        _ => None,
    }
    .filter(|&pair| pair != SCC);
    let exec = op.defs.first() == Some(&Ty::Exec);
    let scalar = if op.name == "v_readfirstlane_b32" {
        span(byte(word, 17, 8).into(), 1)
    } else {
        0
    };
    let writes = made.map_or(0, |pair| span(pair.into(), 2)) | if exec { EXEC } else { 0 } | scalar;
    let plain = !matches!(field, 233 | 234 | 249 | 250);
    let compare =
        (instruction.encoding == Encoding::Vopc && plain && op.defs == [Ty::Mask]).then(|| {
            let mut reads = registers(field, size);
            reads = union(reads, vgprs(byte(word, 9, 8), size));
            reads
        });
    Use {
        numbers,
        others,
        pairs,
        writes,
        clobbers: writes,
        made,
        narrows: exec,
        compare,
        ..Use::default()
    }
}

/// A long vector instruction's use: scalar sources by number, or as masks
/// where they are, and the scalars or masks it writes. A comparison of
/// scalars and constants alone makes a mask of a condition both halves
/// hold alike.
fn long(instruction: &Instruction, op: &Op) -> Use {
    let [word, second, ..] = instruction.words;
    let count = op
        .uses
        .iter()
        .filter(|ty| ty.encoded())
        .count()
        .saturating_sub(usize::from(TIED.contains(&op.name)));
    let mut found = Use::default();
    let mut reads: Vectors = [0; 2];
    for (index, ty) in (0_u32..).zip(op.uses.iter().filter(|ty| ty.encoded()).take(count)) {
        let field = half(second, 9 * index, 9);
        reads = union(reads, registers(field, ty.dwords(true)));
        if *ty == Ty::Mask {
            found.others |= source(field, 2);
            found.pairs |= bit(field);
        } else {
            found.numbers |= source(field, ty.dwords(true));
        }
    }
    if op.name.starts_with("v_movrel") {
        found.numbers |= bit(M0.into());
    }
    let destination = byte(word, 0, 8);
    found.made = match op.defs {
        [Ty::Mask, ..] => Some(destination),
        [_, Ty::Mask, ..] => Some(byte(word, 8, 7)),
        _ => None,
    }
    .filter(|&pair| pair != SCC);
    found.compare = (op.defs == [Ty::Mask]).then_some(reads);
    found.writes = found.made.map_or(0, |pair| span(pair.into(), 2));
    if op.defs.first() == Some(&Ty::Exec) {
        found.writes |= EXEC;
        found.narrows = true;
    }
    if matches!(op.name, "v_readlane_b32" | "v_readfirstlane_b32") {
        found.writes |= span(destination.into(), 1);
    }
    found.clobbers = found.writes;
    found
}

/// `count` vector registers from `first`.
fn vgprs(first: u8, count: u8) -> Vectors {
    let mut set: Vectors = [0; 2];
    for register in u16::from(first)..(u16::from(first) + u16::from(count)).min(256) {
        set[usize::from(register / 128)] |= 1 << (register % 128);
    }
    set
}

/// The vector registers source field `field` names, `count` from it.
fn registers(field: u16, count: u8) -> Vectors {
    u8::try_from(field.saturating_sub(256))
        .ok()
        .filter(|_| field >= 256)
        .map_or([0; 2], |first| vgprs(first, count))
}

/// The vector registers in `a` or `b`.
const fn union(a: Vectors, b: Vectors) -> Vectors {
    [a[0] | b[0], a[1] | b[1]]
}

/// The vector registers in `a` but not `b`.
const fn minus(a: Vectors, b: Vectors) -> Vectors {
    [a[0] & !b[0], a[1] & !b[1]]
}

/// Whether `set` holds every register of `needed`.
const fn covers(set: Vectors, needed: Vectors) -> bool {
    needed[0] & !set[0] == 0 && needed[1] & !set[1] == 0
}

/// The registers a load of `name` fills: whole dwords, or a dword a byte
/// or 16-bit value fills extended; `None` for others.
fn loaded(name: &str) -> Option<u8> {
    if name.contains("d16") || name.contains("lds") {
        return None;
    }
    Some(match name.rsplit('_').next()? {
        "dword" | "ubyte" | "sbyte" | "ushort" | "sshort" | "x" | "b32" | "u8" | "i8" | "u16"
        | "i16" => 1,
        "dwordx2" | "xy" | "b64" => 2,
        "dwordx3" | "xyz" | "b96" => 3,
        "dwordx4" | "xyzw" | "b128" => 4,
        _ => return None,
    })
}

/// The vector registers an instruction reads and writes, where what it
/// writes is the same in every active lane whenever what it reads is:
/// arithmetic on values and on lane masks of conditions both halves hold
/// alike, and loads from such addresses; `None` for the rest.
fn alike_operands(instruction: &Instruction, op: &Op, tags: Tags) -> Option<(Vectors, Vectors)> {
    let [word, second, ..] = instruction.words;
    let name = op.name;
    let bound = [
        "v_mbcnt",
        "v_permlane",
        "v_movrel",
        "v_interp",
        "v_readlane",
        "v_readfirstlane",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
        || name == "v_writelane_b32";
    let width = |ty: Option<&Ty>| ty.filter(|ty| ty.encoded()).map_or(0, |ty| ty.dwords(true));
    match instruction.encoding {
        Encoding::Vop1 | Encoding::Vop2 if !bound => {
            let field = half(word, 0, 9);
            if matches!(field, 233 | 234 | 249 | 250)
                || (op.uses.contains(&Ty::Mask) && !tags.held(VCC_LO.into()))
            {
                return None;
            }
            let mut uses = op.uses.iter().filter(|ty| ty.encoded());
            let mut reads = registers(field, width(uses.next()));
            let destination = byte(word, 17, 8);
            if instruction.encoding == Encoding::Vop2 {
                reads = union(reads, vgprs(byte(word, 9, 8), width(uses.next()).max(1)));
            }
            let size = width(op.defs.first());
            if TIED.contains(&name) {
                reads = union(reads, vgprs(destination, size));
            }
            Some((reads, vgprs(destination, size)))
        }
        Encoding::Vop3 | Encoding::Vop3p if !bound => {
            let count = op
                .uses
                .iter()
                .filter(|ty| ty.encoded())
                .count()
                .saturating_sub(usize::from(TIED.contains(&name)));
            let mut reads: Vectors = [0; 2];
            for (index, ty) in (0_u32..).zip(op.uses.iter().filter(|ty| ty.encoded()).take(count)) {
                let field = half(second, 9 * index, 9);
                if *ty == Ty::Mask {
                    if !tags.held(field) {
                        return None;
                    }
                } else {
                    reads = union(reads, registers(field, ty.dwords(true)));
                }
            }
            let destination = byte(word, 0, 8);
            let size = match op.defs.first() {
                Some(Ty::Mask | Ty::Exec) | None => 0,
                ty => width(ty),
            };
            if TIED.contains(&name) {
                reads = union(reads, vgprs(destination, size));
            }
            Some((reads, vgprs(destination, size)))
        }
        Encoding::Ds if name.starts_with("ds_read") && !name.contains("addtid") => {
            let size = if name.starts_with("ds_read2") {
                2 * loaded(name)?
            } else {
                loaded(name)?
            };
            Some((
                vgprs(byte(second, 0, 8), 1),
                vgprs(byte(second, 24, 8), size),
            ))
        }
        Encoding::Mubuf | Encoding::Mtbuf
            if name.contains("load") && bits(word, 16, 1) == 0 && bits(second, 23, 1) == 0 =>
        {
            let addresses = byte(word, 12, 1) + byte(word, 13, 1);
            Some((
                vgprs(byte(second, 0, 8), addresses),
                vgprs(byte(second, 8, 8), loaded(name)?),
            ))
        }
        Encoding::Global if name.starts_with("global_load") => {
            let addresses = if byte(second, 16, 7) >= 125 { 2 } else { 1 };
            Some((
                vgprs(byte(second, 0, 8), addresses),
                vgprs(byte(second, 24, 8), loaded(name)?),
            ))
        }
        _ => None,
    }
}

/// The vector registers only `v_writelane_b32` writes and only
/// `v_readlane_b32` reads: scalars kept in lanes, which the translation
/// holds as scalars and takes back only where written on every path.
fn spills(instructions: &[Instruction]) -> Vectors {
    let mut lanes: Vectors = [0; 2];
    let mut others: Vectors = [0; 2];
    for instruction in instructions {
        let own = lane_access(instruction).map_or([0; 2], |(_, register, _)| vgprs(register, 1));
        lanes = union(lanes, own);
        others = union(others, minus(instruction.vector_registers(), own));
    }
    minus(lanes, others)
}

/// What the scalar registers may hold at a point, as the halves see them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Tags {
    /// The registers that may hold a lane mask's low word.
    low: Set,
    /// The registers that may hold a lane mask's high word.
    high: Set,
    /// The low words of the pairs holding a mask of a condition both halves
    /// hold alike: set in every active lane where it holds, zero where not.
    uniform: Set,
    /// The low words of the pairs whose other half's word a PC wave running
    /// one half holds zero: `EXEC`, the masks its lanes make, and what
    /// combines them keeping that word zero.
    clean: Set,
    /// What the condition code may hold.
    test: Test,
    /// The lanes holding scalars that may hold a lane mask's word.
    parked: Parked,
}

/// The lanes of vector registers holding scalars that may hold a lane
/// mask's word: for up to two registers, the register, its lanes that may
/// hold a low word and those that may hold a high one; and whether any
/// other lane may hold one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Parked {
    /// The registers and their lanes.
    lanes: [(u8, u64, u64); 2],
    /// Whether any other lane may hold one.
    more: bool,
}

impl Parked {
    /// No lane holding one.
    const NONE: Self = Self {
        lanes: [(0, 0, 0); 2],
        more: false,
    };

    /// What either `self` or `other` may hold.
    fn join(self, other: Self) -> Self {
        let joined = Self {
            more: self.more || other.more,
            ..self
        };
        other
            .lanes
            .into_iter()
            .fold(joined, |joined, (register, low, high)| {
                joined.add(register, low, high)
            })
    }

    /// `self` with lanes `low` of `register` also holding a low word and
    /// lanes `high` a high one.
    fn add(mut self, register: u8, low: u64, high: u64) -> Self {
        if low | high == 0 {
            return self;
        }
        let held = |&(_, a, b): &(u8, u64, u64)| a | b != 0;
        let at = self
            .lanes
            .iter()
            .position(|entry| entry.0 == register && held(entry))
            .or_else(|| self.lanes.iter().position(|entry| !held(entry)));
        match at {
            Some(at) => {
                let (_, a, b) = self.lanes[at];
                self.lanes[at] = (register, a | low, b | high);
            }
            None => self.more = true,
        }
        self
    }

    /// `self` after a lane write to `lanes` of `register` of a value that
    /// may be a low word, as `low` says, and a high one, as `high` does: a
    /// lane known holds that alone, more lanes may hold it besides.
    fn put(mut self, register: u8, lanes: u64, low: bool, high: bool) -> Self {
        if lanes.is_power_of_two() {
            for entry in &mut self.lanes {
                if entry.0 == register {
                    entry.1 &= !lanes;
                    entry.2 &= !lanes;
                }
            }
        }
        let word = |set: bool| if set { lanes } else { 0 };
        self.add(register, word(low), word(high))
    }

    /// Whether `lanes` of `register` may hold a low word, and whether a
    /// high one.
    fn get(self, register: u8, lanes: u64) -> (bool, bool) {
        self.lanes
            .into_iter()
            .filter(|&(at, ..)| at == register)
            .fold((self.more, self.more), |(low, high), (_, a, b)| {
                (low || a & lanes != 0, high || b & lanes != 0)
            })
    }
}

/// What the condition code may hold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Test {
    /// A number both halves hold alike.
    #[default]
    Number,
    /// Whether `EXEC` is not zero.
    Exec,
    /// Whether a mask of a condition both halves hold alike is not zero.
    Uniform,
    /// Whether the mask in the pair from this field, which a PC wave
    /// running one half holds its own word of alone, is not zero.
    Masked(u8),
    /// Whether the mask in the pair from this field is not zero, a PC wave
    /// running one half holding its own word as the console does but maybe
    /// not the other.
    Pair(u8),
    /// Something else of lane masks.
    Masks,
}

impl Tags {
    /// Where a program starts: `EXEC` a mask, nothing else.
    const START: Self = Self {
        low: 1 << EXEC_LO,
        high: 1 << (EXEC_LO + 1),
        uniform: 0,
        clean: 1 << EXEC_LO,
        test: Test::Number,
        parked: Parked::NONE,
    };

    /// What either `self` or `other` may hold.
    fn join(self, other: Self) -> Self {
        Self {
            low: self.low | other.low,
            high: self.high | other.high,
            uniform: self.uniform & other.uniform,
            clean: self.clean & other.clean,
            test: if self.test == other.test {
                self.test
            } else {
                Test::Masks
            },
            parked: self.parked.join(other.parked),
        }
    }

    /// The tags with field `field` holding a low word as `low` says and a
    /// high one as `high` does.
    fn with(mut self, field: u16, low: bool, high: bool) -> Self {
        let one = bit(field);
        self.low = if low { self.low | one } else { self.low & !one };
        self.high = if high {
            self.high | one
        } else {
            self.high & !one
        };
        self
    }

    /// Whether source field `field` holds a mask of a condition both halves
    /// hold alike: `EXEC`, zero, all ones, or a pair so tagged.
    fn held(self, field: u16) -> bool {
        matches!(field, ZERO | MINUS_ONE) || field == u16::from(EXEC_LO) || has(self.uniform, field)
    }

    /// Whether source field `field` holds a pair whose other half's word a
    /// PC wave running one half holds zero.
    fn cleared(self, field: u16) -> bool {
        field == ZERO
            || field == u16::from(SCC)
            || field == u16::from(EXEC_LO)
            || has(self.clean, field)
    }
}

/// The vector register a lane write or a lane read names, whether it
/// writes it, and its lanes: the one a constant selects, else all.
fn lane_access(instruction: &Instruction) -> Option<(bool, u8, u64)> {
    let [word, second, ..] = instruction.words;
    let (writes, field) = match instruction.name() {
        "v_writelane_b32" => (true, u16::from(byte(word, 0, 8)) + 256),
        "v_readlane_b32" => (false, half(second, 0, 9)),
        _ => return None,
    };
    let register = u8::try_from(field.checked_sub(256)?).ok()?;
    let lanes = match Operand::source(half(second, 9, 9), instruction.literal()) {
        Operand::Int(lane) => 1 << (i32::from(lane) & 63),
        Operand::Literal(lane) => 1 << (lane & 63),
        _ => u64::MAX,
    };
    Some((writes, register, lanes))
}

/// The lanes holding scalars that may hold a lane mask's word after
/// `instruction`, `tags` before it.
fn park(instruction: &Instruction, tags: Tags) -> Parked {
    match lane_access(instruction) {
        Some((true, register, lanes)) => {
            let value = half(instruction.words[1], 0, 9);
            let (low, high) = (has(tags.low, value), has(tags.high, value));
            tags.parked.put(register, lanes, low, high)
        }
        _ => tags.parked,
    }
}

/// The destination of `instruction` where it reads a lane of a vector
/// register, and whether the lane may hold a lane mask's low word and
/// whether a high one, as `parked` says.
fn unparked(instruction: &Instruction, parked: Parked) -> Option<(u16, bool, bool)> {
    let (false, register, lanes) = lane_access(instruction)? else {
        return None;
    };
    let (low, high) = parked.get(register, lanes);
    Some((byte(instruction.words[0], 0, 8).into(), low, high))
}

/// The tags after `instruction`, used as `found` says, `tags` before it; or
/// why it ties the halves together.
fn tag(
    instruction: &Instruction,
    found: &Use,
    tags: Tags,
    alike: Vectors,
) -> Result<Tags, &'static str> {
    if found.numbers & (tags.low | tags.high) != 0 {
        return Err("lane masks taken as numbers");
    }
    let tests = (found.numbers | found.others) & 1 << SCC != 0;
    if tests && tags.test != Test::Number && instruction.encoding != Encoding::Sopp {
        return Err("choices by lane masks");
    }
    if found.pairs & (tags.high | tags.low >> 1) != 0 {
        return Err("lane mask words moved across halves");
    }
    let paired = found.clobbers | found.clobbers >> 1;
    let mut next = Tags {
        low: tags.low & !found.writes,
        high: tags.high & !found.writes,
        uniform: tags.uniform & !paired,
        clean: tags.clean & !paired,
        test: tags.test,
        parked: park(instruction, tags),
    };
    if let Some((field, low, high)) = unparked(instruction, tags.parked) {
        next = next.with(field, low, high);
    }
    if let Test::Masked(field) | Test::Pair(field) = next.test
        && has(paired, field.into())
    {
        next.test = Test::Masks;
    }
    let sets = found.writes & 1 << SCC != 0;
    if let Some(logic) = found.logic {
        let mut tagged = false;
        for word in 0..u16::from(logic.words) {
            let registers = logic.sources.iter().filter(|&&field| field < 128);
            let low = registers.clone().any(|&field| has(tags.low, field + word));
            let high = registers.clone().any(|&field| has(tags.high, field + word));
            tagged |= low || high;
            next = next.with(u16::from(logic.destination) + word, low, high);
        }
        if has(next.high, EXEC_LO.into()) || has(next.low, u16::from(EXEC_LO) + 1) {
            return Err("lane mask words moved across halves");
        }
        let uniform = logic.uniform(|field| tags.held(field));
        if uniform {
            next.uniform |= bit(logic.destination.into());
        }
        let clean = logic.clean(|field| tags.cleared(field));
        if clean {
            next.clean |= bit(logic.destination.into());
        }
        if sets {
            next.test = if logic.destination == EXEC_LO && logic.words == 2 {
                Test::Exec
            } else if !tagged {
                Test::Number
            } else if uniform {
                Test::Uniform
            } else if clean {
                Test::Masked(logic.destination)
            } else if logic.words == 2 {
                Test::Pair(logic.destination)
            } else {
                Test::Masks
            };
        }
    } else if sets {
        next.test = if found.made.is_some() && found.writes & EXEC != 0 {
            Test::Exec
        } else {
            Test::Number
        };
    }
    if let Some(pair) = found.made {
        let pair = u16::from(pair);
        next.clean |= bit(pair);
        next = next.with(pair, true, false).with(pair + 1, false, true);
        if found.uniform || found.compare.is_some_and(|reads| covers(alike, reads)) {
            next.uniform |= bit(pair);
        }
    }
    if found.writes & EXEC != 0 {
        if !found.narrows {
            next.uniform = 0;
            if !sets && matches!(next.test, Test::Exec | Test::Uniform) {
                next.test = Test::Masks;
            }
        }
        next.clean |= bit(EXEC_LO.into());
        next = next
            .with(EXEC_LO.into(), true, false)
            .with(u16::from(EXEC_LO) + 1, false, true);
    }
    Ok(next)
}

/// What a wave may hold at a point, as the halves see it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct State {
    /// What the scalar registers may hold.
    tags: Tags,
    /// `EXEC`'s low word and the low words of pairs whose word of a half's
    /// lanes is surely not zero, where the half runs on a PC wave alone.
    nonzero: Set,
    /// The vector registers every active lane holds alike.
    alike: Vectors,
}

impl State {
    /// Where a program starts: every lane active.
    const START: Self = Self {
        tags: Tags::START,
        nonzero: 1 << EXEC_LO,
        alike: [0; 2],
    };

    /// What either `self` or `other` may hold.
    fn join(self, other: Self) -> Self {
        Self {
            tags: self.tags.join(other.tags),
            nonzero: self.nonzero & other.nonzero,
            alike: [
                self.alike[0] & other.alike[0],
                self.alike[1] & other.alike[1],
            ],
        }
    }
}

/// The pairs whose half's word is surely not zero after `instruction`,
/// used as `found` says, `nonzero` before it: copies and saves of such
/// masks, and unions with them.
fn nonzero_after(instruction: &Instruction, found: &Use, nonzero: Set) -> Set {
    let held = |field: u16| field == MINUS_ONE || has(nonzero, field);
    let exec = has(nonzero, EXEC_LO.into());
    let mut next = nonzero & !(found.clobbers | found.clobbers >> 1);
    if let Some(logic) = found.logic
        && logic.words == 2
    {
        let [a, b] = logic.sources;
        let kept = match logic.gate {
            Gate::Copy => held(a),
            Gate::Or => held(a) || held(b),
            _ => false,
        };
        if kept {
            next |= bit(logic.destination.into());
        }
    } else if let (Duty::Saves, Some(pair)) = (found.duty, found.made) {
        if exec {
            next |= bit(pair.into());
        }
        let source = half(instruction.words[0], 0, 8);
        if instruction.name() == "s_or_saveexec_b64" && (exec || held(source)) {
            next |= bit(EXEC_LO.into());
        }
    }
    next
}

/// What a wave may hold after `instruction`, used as `found` says, `state`
/// before it; or why it ties the halves together.
fn step(instruction: &Instruction, found: &Use, state: State) -> Result<State, &'static str> {
    let tags = tag(instruction, found, state.tags, state.alike)?;
    let mut alike = state.alike;
    if let Some((reads, writes)) = instruction
        .op()
        .and_then(|op| alike_operands(instruction, op, state.tags))
    {
        alike = minus(alike, writes);
        if covers(state.alike, reads) {
            alike = union(alike, writes);
        }
    } else {
        let (first, count) = zeros::vector_writes(instruction);
        alike = minus(alike, vgprs(first, count));
    }
    if found.writes & EXEC != 0 && !found.narrows {
        alike = [0; 2];
    }
    Ok(State {
        tags,
        nonzero: nonzero_after(instruction, found, state.nonzero),
        alike,
    })
}

/// The vector registers whose values a data share instruction puts where
/// lanes of both halves may put theirs, in an order the console keeps by
/// lane and the halves would not: what plain writes, exchanges and the
/// rest write, but for sums, differences, extremes and bit logic of
/// integers, which come out alike in any order.
fn placed(instruction: &Instruction) -> Vectors {
    let name = instruction.name();
    if instruction.encoding != Encoding::Ds
        || name.starts_with("ds_read")
        || matches!(
            name,
            "ds_swizzle_b32" | "ds_nop" | "ds_bpermute_b32" | "ds_permute_b32"
        )
    {
        return [0; 2];
    }
    let stem = name
        .trim_start_matches("ds_")
        .trim_end_matches("_rtn")
        .split('_')
        .next()
        .unwrap_or_default();
    let typed = name.rsplit('_').next().unwrap_or_default();
    let ordered = matches!(
        stem,
        "add" | "sub" | "rsub" | "min" | "max" | "and" | "or" | "xor"
    ) && !typed.starts_with('f');
    if ordered {
        return [0; 2];
    }
    let second = instruction.words[1];
    let size = match typed {
        "b64" | "u64" | "i64" | "f64" => 2,
        "b96" => 3,
        "b128" => 4,
        _ => 1,
    };
    union(
        vgprs(byte(second, 8, 8), size),
        if name.starts_with("ds_write2")
            || name.starts_with("ds_cmpst")
            || name.starts_with("ds_mskor")
        {
            vgprs(byte(second, 16, 8), size)
        } else {
            [0; 2]
        },
    )
}

/// Whether the halves take turns at a data share instruction putting
/// values where lanes of both may put theirs, `state` holding before it:
/// unless every active lane puts the same, or the lanes' places, `place`,
/// are apart in a group shaped `group`; or why they cannot run apart, in a
/// group of more than one wave, where they cannot take turns.
fn same_place(
    instruction: &Instruction,
    state: State,
    place: Option<Place>,
    group: Group,
    trading: bool,
) -> Result<bool, &'static str> {
    if covers(state.alike, placed(instruction)) || place.is_some_and(|place| place.apart(group)) {
        Ok(false)
    } else if trading {
        Ok(true)
    } else {
        Err("data share writes lanes of both halves may make to the same place")
    }
}

/// What the halves trade at an instruction that ties them together, where
/// a group is one wave: a PC wave takes the other half's word of a mask,
/// the word of a mask the half that owns it holds, the first active lane's
/// value, or a lane's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Trade {
    /// The other half's word of the lane mask a count or search reads.
    Mask,
    /// The word of a lane mask the upper half owns where set, else the
    /// lower, as a count of lanes below reads it.
    Word(bool),
    /// The value of the wave's first active lane.
    First,
    /// The value of the lane a scalar names.
    Lane,
    /// Turns at the data share: the lower half's lanes put their values
    /// first, then the upper's, as the console's higher lanes land last.
    Order,
    /// Whether the pair from this field, which a branch tests, is zero over
    /// the whole wave, each half's word traded, so that the halves take
    /// the branch as the console does.
    Branch(u8),
    /// Whether the pair from this field, which a branch tests, is zero over
    /// every wave of the group, each half of each wave giving whether its
    /// word is, so that every wave takes the branch alike: one with no lanes
    /// running a region it sees nothing of, so as to meet the others there.
    Group(u8),
}

/// What the halves trade at `instruction`, used as `found` says, `state`
/// holding before it, where they may; or why they cannot run apart: a
/// read of the first active lane needs nothing where a half running alone
/// surely has a lane active and every active lane holds the value alike,
/// nor a lane read of a lane surely `written`, which takes the value
/// written, as a lane holding a mask's word must.
fn traded(
    instruction: &Instruction,
    found: &Use,
    state: State,
    trading: bool,
    written: bool,
) -> Result<Option<Trade>, &'static str> {
    let name = instruction.name();
    let tags = state.tags;
    let masked = |field: u16| (has(tags.low, field), has(tags.high, field));
    if found.duty == Duty::Counts {
        if instruction.encoding == Encoding::Sop1 {
            let field = half(instruction.words[0], 0, 8);
            let (low, high) = (masked(field), masked(field + 1));
            return Ok((low.0 || low.1 || high.0 || high.1).then_some(Trade::Mask));
        }
        return match masked(half(instruction.words[1], 0, 9)) {
            (false, false) => Ok(None),
            (low, false) => Ok(Some(Trade::Word(!low))),
            (false, true) => Ok(Some(Trade::Word(true))),
            (true, true) => Err("lane mask words moved across halves"),
        };
    }
    match name {
        "v_readfirstlane_b32" => {
            let field = if instruction.encoding == Encoding::Vop1 {
                half(instruction.words[0], 0, 9)
            } else {
                half(instruction.words[1], 0, 9)
            };
            let alike =
                !matches!(field, 233 | 234 | 249 | 250) && covers(state.alike, registers(field, 1));
            if alike && has(state.nonzero, EXEC_LO.into()) {
                Ok(None)
            } else if trading {
                Ok(Some(Trade::First))
            } else {
                Err("reads of a wave's first lane where its lanes may differ")
            }
        }
        "v_readlane_b32" => {
            let parked =
                unparked(instruction, tags.parked).is_some_and(|(_, low, high)| low || high);
            match (written, parked) {
                (true, _) => Ok(None),
                (false, true) => Err("lane masks kept in lanes not surely written"),
                (false, false) => Ok(trading.then_some(Trade::Lane)),
            }
        }
        _ => Ok(None),
    }
}

/// What the plan holds so far: the lane reads of lanes surely written, by
/// instruction, and the pair each branch the halves take as the console
/// does tests, by block.
#[derive(Debug, Clone, Copy)]
struct Decided<'d> {
    /// The lane reads of lanes surely written, in order.
    written: &'d [usize],
    /// The pair each tied branch tests, by its block.
    tied: &'d [Option<u8>],
}

/// The block a branch at the end of block `at`, tied on the pair from the
/// field `tied` gives, goes to where that pair is zero over the whole wave,
/// and the field; `None` for other blocks.
fn emptied(
    blocks: &[BasicBlock],
    instructions: &[Instruction],
    at: usize,
    tied: Option<u8>,
) -> Option<(usize, u8)> {
    let Exit::Branch { taken, fall } = blocks[at].exit else {
        return None;
    };
    let zero = matches!(
        instructions[blocks[at].end - 1].name(),
        "s_cbranch_execz" | "s_cbranch_vccz" | "s_cbranch_scc0"
    );
    tied.filter(|_| taken != fall)
        .map(|field| (if zero { taken } else { fall }, field))
}

/// What a wave may hold where each block starts, `None` where nothing
/// comes; or why the halves cannot run apart. A half takes the way of a
/// branch on `EXEC` not being zero only with lanes active, unless the
/// halves take it tied, as the console does.
fn entry_states(
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    uses: &[Use],
    reached: (&[Option<Place>], Group),
    decided: Decided<'_>,
    trades: &mut Vec<(usize, Trade)>,
) -> Result<Vec<Option<State>>, &'static str> {
    let (places, group) = reached;
    let trading = trading(group);
    let mut entries: Vec<Option<State>> = vec![None; blocks.len()];
    if let Some(first) = entries.first_mut() {
        *first = Some(State::START);
    }
    let mut pending = vec![0_usize];
    while let Some(at) = pending.pop() {
        let (Some(block), Some(Some(mut state))) = (blocks.get(at), entries.get(at).copied())
        else {
            continue;
        };
        for index in block.start..block.end {
            state = step(&instructions[index], &uses[index], state)?;
        }
        let guarded = match (block.exit, instructions[block.end - 1].name()) {
            (Exit::Branch { fall, .. }, "s_cbranch_execz") => Some(fall),
            (Exit::Branch { taken, .. }, "s_cbranch_execnz") => Some(taken),
            _ => None,
        }
        .filter(|_| decided.tied[at].is_none());
        let emptied = emptied(blocks, instructions, at, decided.tied[at]);
        for next in block.successors() {
            let mut arriving = state;
            if guarded == Some(next) {
                arriving.nonzero |= bit(EXEC_LO.into());
            }
            if let Some((zero, field)) = emptied
                && zero == next
            {
                arriving.tags.test = match arriving.tags.test {
                    Test::Exec if field == EXEC_LO => Test::Number,
                    Test::Masked(tested) | Test::Pair(tested) if tested == field => Test::Number,
                    test => test,
                };
            }
            let merged = entries[next].map_or(arriving, |known| known.join(arriving));
            if entries[next] != Some(merged) {
                entries[next] = Some(merged);
                pending.push(next);
            }
        }
    }
    for (block, entry) in blocks.iter().zip(&entries) {
        let Some(mut state) = *entry else {
            continue;
        };
        for index in block.start..block.end {
            let surely = decided.written.binary_search(&index).is_ok();
            if let Some(trade) = traded(&instructions[index], &uses[index], state, trading, surely)?
            {
                trades.push((index, trade));
            }
            if same_place(&instructions[index], state, places[index], group, trading)? {
                trades.push((index, Trade::Order));
            }
            state = step(&instructions[index], &uses[index], state)?;
        }
    }
    Ok(entries)
}

/// The lanes of the registers `held`, which hold scalars in lanes, that a
/// lane read may read on some path from where each block starts before a
/// lane write of a known lane writes them: a bit per lane, by register in
/// order.
fn lanes_live(instructions: &[Instruction], blocks: &[BasicBlock], held: &[u8]) -> Vec<Vec<u64>> {
    let mut live = vec![vec![0_u64; held.len()]; blocks.len()];
    let mut changed = !held.is_empty();
    while changed {
        changed = false;
        for (index, block) in blocks.iter().enumerate().rev() {
            let mut lanes = vec![0_u64; held.len()];
            for next in block.successors() {
                for (lane, &after) in lanes.iter_mut().zip(&live[next]) {
                    *lane |= after;
                }
            }
            for instruction in instructions[block.start..block.end].iter().rev() {
                let Some((writes, register, named)) = lane_access(instruction) else {
                    continue;
                };
                let Ok(at) = held.binary_search(&register) else {
                    continue;
                };
                match (writes, named.is_power_of_two()) {
                    (false, _) => lanes[at] |= named,
                    (true, true) => lanes[at] &= !named,
                    (true, false) => {}
                }
            }
            if lanes != live[index] {
                live[index] = lanes;
                changed = true;
            }
        }
    }
    live
}

/// The lane reads, by instruction index, of lanes of the registers `held`
/// that a lane write of a known lane surely wrote: on every way there, with
/// no lane write of a lane not known since.
fn written(instructions: &[Instruction], blocks: &[BasicBlock], held: &[u8]) -> Vec<usize> {
    if held.is_empty() || blocks.is_empty() {
        return Vec::new();
    }
    let write = |instruction: &Instruction, lanes: &mut [u64]| {
        if let Some((true, register, named)) = lane_access(instruction)
            && let Ok(at) = held.binary_search(&register)
        {
            lanes[at] = if named.is_power_of_two() {
                lanes[at] | named
            } else {
                0
            };
        }
    };
    let mut entries: Vec<Option<Vec<u64>>> = vec![None; blocks.len()];
    entries[0] = Some(vec![0; held.len()]);
    let mut pending = vec![0];
    while let Some(at) = pending.pop() {
        let Some(mut lanes) = entries[at].clone() else {
            continue;
        };
        for instruction in &instructions[blocks[at].start..blocks[at].end] {
            write(instruction, &mut lanes);
        }
        for next in blocks[at].successors() {
            let merged = entries[next].as_ref().map_or_else(
                || lanes.clone(),
                |known| known.iter().zip(&lanes).map(|(a, b)| a & b).collect(),
            );
            if entries[next].as_ref() != Some(&merged) {
                entries[next] = Some(merged);
                pending.push(next);
            }
        }
    }
    let mut reads = Vec::new();
    for (block, entry) in blocks.iter().zip(entries) {
        let Some(mut lanes) = entry else {
            continue;
        };
        for (index, instruction) in (block.start..).zip(&instructions[block.start..block.end]) {
            if let Some((false, register, read)) = lane_access(instruction)
                && read.is_power_of_two()
                && held
                    .binary_search(&register)
                    .is_ok_and(|at| lanes[at] & read != 0)
            {
                reads.push(index);
            }
            write(instruction, &mut lanes);
        }
    }
    reads
}

/// The registers live where each block starts: read on some path from
/// there before being written.
fn liveness(blocks: &[BasicBlock], uses: &[Use]) -> Vec<Set> {
    let mut live: Vec<Set> = vec![0; blocks.len()];
    let mut changed = true;
    while changed {
        changed = false;
        for (index, block) in blocks.iter().enumerate().rev() {
            let out = block
                .successors()
                .iter()
                .fold(0, |set, &next| set | live[next]);
            let set = uses[block.start..block.end]
                .iter()
                .rev()
                .fold(out, |set, found| {
                    (set & !found.writes) | found.numbers | found.others
                });
            if set != live[index] {
                live[index] = set;
                changed = true;
            }
        }
    }
    live
}

/// Whether `instruction` reads the data share, and whether it writes it.
fn sharing(instruction: &Instruction) -> (bool, bool) {
    let name = instruction.name();
    match instruction.encoding {
        Encoding::Ds => {
            if matches!(
                name,
                "ds_swizzle_b32" | "ds_nop" | "ds_bpermute_b32" | "ds_permute_b32"
            ) {
                (false, false)
            } else if name.starts_with("ds_read") {
                (true, false)
            } else {
                (name.contains("_rtn"), true)
            }
        }
        Encoding::Mubuf => (false, bits(instruction.words[0], 16, 1) != 0),
        Encoding::Global | Encoding::Scratch => (false, bits(instruction.words[0], 13, 1) != 0),
        _ => (false, false),
    }
}

/// What lanes did with the data share since the last barrier, on some path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Shared {
    /// Whether one read it.
    read: bool,
    /// Whether one wrote it.
    written: bool,
    /// The places lanes used it at.
    reached: Reached,
}

/// Where lanes used the data share.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Reached {
    /// Nowhere.
    #[default]
    Nowhere,
    /// Within the places of one sum of coordinates.
    At(Place),
    /// Anywhere.
    Anywhere,
}

impl Reached {
    /// Where lanes used it, `self` and then at `place`.
    fn and(self, place: Option<Place>) -> Self {
        match (self, place) {
            (Self::Nowhere, Some(place)) => Self::At(place),
            (Self::At(known), Some(place)) => known.with(place).map_or(Self::Anywhere, Self::At),
            _ => Self::Anywhere,
        }
    }

    /// Where lanes used it on either of two paths.
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Nowhere, known) | (known, Self::Nowhere) => known,
            (Self::At(a), Self::At(b)) => a.with(b).map_or(Self::Anywhere, Self::At),
            _ => Self::Anywhere,
        }
    }
}

/// The instructions that use the data share where a lane of the other
/// half may have used it since a barrier in a way that conflicts: a read
/// after a write, a write after either. A barrier between the halves goes
/// before each.
fn shared_memory(
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    reached: (&[Option<Place>], Group),
) -> Vec<usize> {
    let (places, group) = reached;
    let mut entries: Vec<Option<Shared>> = vec![None; blocks.len()];
    if let Some(first) = entries.first_mut() {
        *first = Some(Shared::default());
    }
    let mut barriers = vec![false; instructions.len()];
    let mut pending = vec![0_usize];
    while let Some(at) = pending.pop() {
        let (Some(block), Some(Some(mut state))) = (blocks.get(at), entries.get(at).copied())
        else {
            continue;
        };
        for index in block.start..block.end {
            if instructions[index].name() == "s_barrier" {
                state = Shared::default();
                continue;
            }
            let (reads, writes) = sharing(&instructions[index]);
            let place = if reads || writes { places[index] } else { None };
            let reaching = if reads || writes {
                state.reached.and(place)
            } else {
                state.reached
            };
            let apart = matches!(reaching, Reached::At(place) if place.apart(group));
            let conflict = (reads && state.written) || (writes && (state.read || state.written));
            if (conflict && !apart) || barriers[index] {
                barriers[index] = true;
                state = Shared::default();
            }
            state.read |= reads;
            state.written |= writes;
            if reads || writes {
                state.reached = state.reached.and(place);
            }
        }
        for next in block.successors() {
            let merged = entries[next].map_or(state, |known| Shared {
                read: known.read || state.read,
                written: known.written || state.written,
                reached: known.reached.join(state.reached),
            });
            if entries[next] != Some(merged) {
                entries[next] = Some(merged);
                pending.push(next);
            }
        }
    }
    (0..instructions.len())
        .filter(|&index| barriers[index])
        .collect()
}

/// How the halves take a conditional branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Branch {
    /// Alike.
    Alike,
    /// On `EXEC`, or another mask a half holds its own word of alone, being
    /// zero: a half whose word is zero goes to `zero`, where the console may
    /// run from `nonzero` until it comes there too.
    Skip {
        /// Where the mask is not zero.
        nonzero: usize,
        /// Where it is.
        zero: usize,
        /// The pair holding the mask, by its low word.
        mask: u8,
    },
    /// On a mask of a condition both halves hold alike: alike where a half
    /// has lanes active, else either way, until both ways meet.
    Either {
        /// The branch's target.
        taken: usize,
        /// The next block.
        fall: usize,
    },
}

/// How the halves take `branch`, `tags` holding where it is.
fn divergence(
    branch: &Instruction,
    tags: Tags,
    taken: usize,
    fall: usize,
) -> Result<Branch, &'static str> {
    let vcc = span(VCC_LO.into(), 2);
    let masked = (tags.low | tags.high) & vcc != 0;
    let uniform = has(tags.uniform, VCC_LO.into());
    Ok(match (branch.name(), tags.test) {
        ("s_cbranch_execz", _) | ("s_cbranch_scc0", Test::Exec) => Branch::Skip {
            nonzero: fall,
            zero: taken,
            mask: EXEC_LO,
        },
        ("s_cbranch_execnz", _) | ("s_cbranch_scc1", Test::Exec) => Branch::Skip {
            nonzero: taken,
            zero: fall,
            mask: EXEC_LO,
        },
        ("s_cbranch_scc0", Test::Masked(mask)) => Branch::Skip {
            nonzero: fall,
            zero: taken,
            mask,
        },
        ("s_cbranch_scc1", Test::Masked(mask)) => Branch::Skip {
            nonzero: taken,
            zero: fall,
            mask,
        },
        ("s_cbranch_scc0" | "s_cbranch_scc1", Test::Number) => Branch::Alike,
        ("s_cbranch_scc0" | "s_cbranch_scc1", Test::Uniform) => Branch::Either { taken, fall },
        ("s_cbranch_vccz" | "s_cbranch_vccnz", _) if uniform && !masked => Branch::Alike,
        ("s_cbranch_vccz" | "s_cbranch_vccnz", _) if uniform => Branch::Either { taken, fall },
        _ => return Err("branches on lane masks of conditions the halves may not share"),
    })
}

/// The registers whose value, as the half reads it, is the one at the
/// region's start after an instruction used as `found`: `kept` before it,
/// `before` and `after` known zero around it, `entry` at the start.
fn keep(found: &Use, before: Zeros, after: Zeros, entry: Zeros, kept: Set) -> Set {
    (0..128_u16)
        .filter(|&field| has(found.clobbers, field))
        .fold(kept & !found.clobbers, |now, field| {
            let same = field != u16::from(SCC)
                && has(kept, field)
                && found
                    .logic
                    .is_some_and(|logic| logic.keeps_word(field, before));
            let zero = field != u16::from(SCC) && has(after, field) && has(entry, field);
            if same || zero { now | 1 << field } else { now }
        })
}

/// The lanes holding scalars that hold the value a scalar register had
/// where a region starts: each as the vector register, its lane and the
/// scalar's field.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Saved([Option<(u8, u8, u8)>; 8]);

impl Saved {
    /// What both `self` and `other` hold.
    fn meet(self, other: Self) -> Self {
        Self(
            self.0
                .map(|entry| entry.filter(|&entry| other.0.contains(&Some(entry)))),
        )
    }

    /// What the lanes hold after `instruction`, and `kept` after it with a
    /// scalar a lane read takes back from a lane holding its value where
    /// the region started, `before` kept before it.
    fn after(mut self, instruction: &Instruction, before: Set, kept: Set) -> (Self, Set) {
        let Some((writes, register, lanes)) = lane_access(instruction) else {
            return (self, kept);
        };
        let lane = u8::try_from(lanes.trailing_zeros())
            .ok()
            .filter(|_| lanes.is_power_of_two());
        if !writes {
            let destination = byte(instruction.words[0], 0, 8);
            let back =
                lane.is_some_and(|lane| self.0.contains(&Some((register, lane, destination))));
            return (
                self,
                if back {
                    kept | bit(destination.into())
                } else {
                    kept
                },
            );
        }
        for entry in &mut self.0 {
            if entry.is_some_and(|(at, place, _)| {
                at == register && lane.is_none_or(|lane| lane == place)
            }) {
                *entry = None;
            }
        }
        let field = half(instruction.words[1], 0, 9);
        if let (Some(lane), Ok(field)) = (lane, u8::try_from(field))
            && has(before, field.into())
            && let Some(free) = self.0.iter_mut().find(|entry| entry.is_none())
        {
            *free = Some((register, lane, field));
        }
        (self, kept)
    }
}

/// A program as the checks of its branches see it.
struct Code<'c> {
    /// Its instructions.
    instructions: &'c [Instruction],
    /// Its blocks.
    blocks: &'c [BasicBlock],
    /// How each instruction uses the scalar registers.
    uses: Vec<Use>,
    /// The registers live where each block starts.
    live: Vec<Set>,
    /// The vector registers holding scalars in lanes.
    spills: Vectors,
    /// Those registers, in order.
    held: Vec<u8>,
    /// The lanes of each of them a lane read may read from where each block
    /// starts on.
    lanes: Vec<Vec<u64>>,
}

/// Where a half with no lanes active may run apart from the console: from
/// `start` until `join`.
#[derive(Debug, Clone, Copy)]
struct Region {
    /// Where it starts.
    start: usize,
    /// Where it ends, a block outside it every way out of it comes to.
    join: usize,
    /// The field of the half's word of `EXEC`.
    own: u8,
    /// The field of the half's word of the mask the branch tested, zero
    /// where the region starts.
    tested: u8,
    /// The registers known zero where it starts.
    known: Zeros,
    /// The registers the half reads after it, as it reads them.
    needed: Set,
}

impl Code<'_> {
    /// Whether `instruction`, run in a region a half may skip, may change
    /// what the half sees though its lanes are inactive: a barrier, or a
    /// lane write of a register others read. Modes are not among them: the
    /// translation knows each place's mode from the program alone.
    fn blocking(&self, instruction: &Instruction) -> bool {
        match instruction.name() {
            "s_barrier" => true,
            "v_writelane_b32" => {
                let register = byte(instruction.words[0], 0, 8);
                self.spills[usize::from(register / 128)] >> (register % 128) & 1 == 0
            }
            _ => false,
        }
    }

    /// Whether `instruction` writes a lane holding a scalar that a lane read
    /// may read from block `join` on.
    fn overwrites(&self, instruction: &Instruction, join: usize) -> bool {
        lane_access(instruction).is_some_and(|(writes, register, lanes)| {
            writes
                && self
                    .held
                    .binary_search(&register)
                    .is_ok_and(|at| self.lanes[join][at] & lanes != 0)
        })
    }

    /// Whether block `at` ends the program doing nothing a half could be
    /// seen to do: no lane's work and no barrier.
    fn ends(&self, at: usize) -> bool {
        let block = &self.blocks[at];
        block.exit == Exit::End
            && self.instructions[block.start..block.end]
                .iter()
                .all(|instruction| !vector(instruction) && instruction.name() != "s_barrier")
    }

    /// Refuses a region unless the console, running it with the half's
    /// lanes inactive, changes nothing the half sees; a region may end the
    /// program where the half, skipping it, ends it too.
    fn region(&self, area: Region) -> Result<(), &'static str> {
        if area.start == area.join {
            return Ok(());
        }
        let inside = region(self.blocks, area.start, area.join);
        for (number, block) in self.blocks.iter().enumerate() {
            if !inside[number] {
                continue;
            }
            if block.exit == Exit::End && !self.ends(area.join) {
                return Err("programs ending where a half may skip");
            }
            if block
                .successors()
                .iter()
                .any(|&next| !inside[next] && next != area.join)
            {
                return Err("regions a half may skip left elsewhere");
            }
            let blocking = self.instructions[block.start..block.end]
                .iter()
                .any(|instruction| self.blocking(instruction));
            if blocking {
                return Err("barriers and lane writes where a half may skip");
            }
            let overwrites = self.instructions[block.start..block.end]
                .iter()
                .any(|instruction| self.overwrites(instruction, area.join));
            if overwrites {
                return Err("scalars kept in lanes where a half may skip, read after");
            }
        }
        let entry = area.known | 1 << area.tested;
        let mut states: Vec<Option<(zeros::State, Set, Saved)>> = vec![None; self.blocks.len()];
        states[area.start] = Some((zeros::State::scalars(entry), Set::MAX, Saved::default()));
        let mut pending = vec![area.start];
        while let Some(at) = pending.pop() {
            let Some((mut known, mut kept, mut saved)) = states[at].clone() else {
                continue;
            };
            let block = &self.blocks[at];
            for index in block.start..block.end {
                let instruction = &self.instructions[index];
                if vector(instruction) && !has(known.scalars, area.own.into()) {
                    return Err("regions a half may skip that turn its lanes on");
                }
                let after = zeros::after(instruction, known.clone(), true);
                let held = keep(&self.uses[index], known.scalars, after.scalars, entry, kept);
                (saved, kept) = saved.after(instruction, kept, held);
                known = after;
            }
            for next in block.successors() {
                if next == area.join {
                    if area.needed & !kept != 0 {
                        return Err("regions a half may skip that change what it reads after");
                    }
                    continue;
                }
                let merged = states[next].as_ref().map_or_else(
                    || (known.clone(), kept, saved),
                    |(zeros, same, lanes)| (zeros.meet(&known), same & kept, lanes.meet(saved)),
                );
                if states[next].as_ref() != Some(&merged) {
                    states[next] = Some(merged);
                    pending.push(next);
                }
            }
        }
        Ok(())
    }

    /// The blocks of the regions from `starts` until `join`, where each half,
    /// with no lanes active there, sees in them only what it would see
    /// skipping them, `known` zero where they start and `after` the tags at
    /// `join`; or why not.
    fn regions(
        &self,
        starts: &[usize],
        join: usize,
        known: Zeros,
        after: Tags,
        mask: u8,
    ) -> Result<Vec<usize>, &'static str> {
        for own in [EXEC_LO, EXEC_LO + 1] {
            let other = if own == EXEC_LO {
                after.high & !after.low
            } else {
                after.low & !after.high
            };
            for &start in starts {
                self.region(Region {
                    start,
                    join,
                    own,
                    tested: mask + (own - EXEC_LO),
                    known,
                    needed: self.live[join] & !other,
                })?;
            }
        }
        let inside = starts
            .iter()
            .fold(vec![false; self.blocks.len()], |mut all, &start| {
                for (block, within) in region(self.blocks, start, join).into_iter().enumerate() {
                    all[block] |= within;
                }
                all
            });
        Ok((0..inside.len()).filter(|&block| inside[block]).collect())
    }

    /// The branches the halves may not take alike, with `states` where each
    /// block starts: each with the blocks a half may run apart from the
    /// console in, or why not, and the pair the halves trade to take it
    /// tied where they can, as `trading` says; or why the halves cannot run
    /// apart.
    fn ways(&self, states: &[Option<State>], trading: bool) -> Result<Vec<Way>, &'static str> {
        let zeros = zeros::known_zeros(self.instructions, self.blocks, 0, true).entries;
        let mut ways = Vec::new();
        for (number, block) in self.blocks.iter().enumerate() {
            let (Exit::Branch { taken, fall }, Some(mut state)) = (block.exit, states[number])
            else {
                continue;
            };
            let mut known = zeros[number];
            for at in block.start..block.end {
                state = step(&self.instructions[at], &self.uses[at], state)?;
                known = zeros::scalars_after(&self.instructions[at], known, true);
            }
            let branch = &self.instructions[block.end - 1];
            let tags_at = |at: usize| states[at].map_or_default(|state| state.tags);
            let apart = match divergence(branch, state.tags, taken, fall) {
                Ok(Branch::Alike) => continue,
                Ok(Branch::Skip {
                    nonzero,
                    zero,
                    mask,
                }) => self.regions(&[nonzero], zero, known, tags_at(zero), mask),
                Ok(Branch::Either { taken, fall }) => join(self.blocks, taken, fall)
                    .ok_or("branches whose ways never meet")
                    .and_then(|meeting| {
                        self.regions(&[taken, fall], meeting, known, tags_at(meeting), EXEC_LO)
                    }),
                Err(why) => Err(why),
            };
            ways.push(Way {
                block: number,
                apart,
                field: deciding(branch, state.tags).filter(|_| trading),
            });
        }
        Ok(ways)
    }
}

/// A branch the halves may not take alike.
#[derive(Debug, Clone)]
struct Way {
    /// Its block.
    block: usize,
    /// The blocks a half may run apart from the console in, or why not.
    apart: Result<Vec<usize>, &'static str>,
    /// The low word of the pair the halves trade to take it tied, where
    /// they can.
    field: Option<u8>,
}

/// The low word of the pair whose words decide `branch`, `tags` holding
/// before it, by whether it is zero over the whole wave; `None` where no
/// pair the halves hold their own words of does.
fn deciding(branch: &Instruction, tags: Tags) -> Option<u8> {
    match (branch.name(), tags.test) {
        ("s_cbranch_execz" | "s_cbranch_execnz", _)
        | ("s_cbranch_scc0" | "s_cbranch_scc1", Test::Exec) => Some(EXEC_LO),
        ("s_cbranch_vccz" | "s_cbranch_vccnz", _) => Some(VCC_LO),
        ("s_cbranch_scc0" | "s_cbranch_scc1", Test::Masked(field) | Test::Pair(field)) => {
            Some(field)
        }
        _ => None,
    }
}

/// Refuses a group of several waves unless every wave comes alike to each
/// place where the halves of a wave meet, `trades` and `barriers`: there a
/// barrier for the halves of one wave holds every wave of the group. The
/// branches `grouped` every wave takes alike.
fn meeting(
    code: &Code<'_>,
    (group, grouped): (Group, &[bool]),
    trades: &[(usize, Trade)],
    barriers: &[usize],
) -> Result<(), &'static str> {
    let reads: Vec<Set> = code
        .uses
        .iter()
        .map(|found| found.numbers | found.others)
        .collect();
    let writes: Vec<Set> = code.uses.iter().map(|found| found.clobbers).collect();
    let converged = uniform::converged(
        code.instructions,
        code.blocks,
        (&reads, &writes),
        (group.alike, grouped),
    );
    let blocks = code.blocks;
    let block_of = |index: usize| blocks.partition_point(|block| block.start <= index) - 1;
    if barriers.iter().any(|&index| !converged[block_of(index)]) {
        return Err("data share uses by lanes of a wave with no barrier between");
    }
    for &(index, trade) in trades {
        if !converged[block_of(index)] {
            return Err(match trade {
                Trade::Mask | Trade::Word(_) => "lane masks taken as numbers",
                Trade::First => "reads of a wave's first lane where its lanes may differ",
                Trade::Lane => "lane reads by scalar registers",
                Trade::Order => "data share writes lanes of both halves may make to the same place",
                Trade::Branch(_) | Trade::Group(_) => {
                    "branches on lane masks of conditions the halves may not share"
                }
            });
        }
    }
    Ok(())
}

/// Where the halves of a wave meet: what they trade and the barriers
/// between them, by instruction, and the pair each branch they take tied
/// tests, by block.
struct Ties {
    /// What they trade.
    trades: Vec<(usize, Trade)>,
    /// The barriers between them.
    barriers: Vec<usize>,
    /// The pair each tied branch tests.
    tied: Vec<Option<u8>>,
    /// Whether each tied branch goes the whole group's way.
    grouped: Vec<bool>,
}

/// Where the halves of a wave meet, `reached` the data share places in a
/// group of the shape it gives, `trading` where the halves can trade, with
/// the lane reads of lanes surely `written`: tied, each branch whose region
/// a half could not run apart in or that holds a trade, a barrier or a
/// branch tied, until none more is; or why the halves cannot run apart. In
/// a group of several waves, a branch tied for what its region holds goes
/// the whole group's way, its region being one a wave with no lanes sees
/// nothing of.
fn ties(
    code: &Code<'_>,
    reached: (&[Option<Place>], Group),
    trading: bool,
    written: &[usize],
) -> Result<Ties, &'static str> {
    let (instructions, blocks) = (code.instructions, code.blocks);
    let mut tied: Vec<Option<u8>> = vec![None; blocks.len()];
    let mut grouped = vec![false; blocks.len()];
    let many = reached.1.threads.iter().product::<u32>() > 64;
    let decided = Decided {
        written,
        tied: &tied,
    };
    entry_states(
        instructions,
        blocks,
        &code.uses,
        reached,
        decided,
        &mut Vec::new(),
    )?;
    let barriers = shared_memory(instructions, blocks, reached);
    let block_of = |index: usize| blocks.partition_point(|block| block.start <= index) - 1;
    let mut barred = vec![false; blocks.len()];
    for &index in &barriers {
        barred[block_of(index)] = true;
    }
    loop {
        let mut trades = Vec::new();
        let decided = Decided {
            written,
            tied: &tied,
        };
        let states = entry_states(
            instructions,
            blocks,
            &code.uses,
            reached,
            decided,
            &mut trades,
        )?;
        let ways = code.ways(&states, trading)?;
        let mut points = vec![false; blocks.len()];
        for &(index, _) in &trades {
            points[block_of(index)] = true;
        }
        for (block, field) in tied.iter().enumerate() {
            points[block] |= field.is_some();
        }
        let open = ways.iter().filter(|way| tied[way.block].is_none());
        let failing = open
            .clone()
            .filter_map(|way| way.apart.as_ref().err().map(|&why| (way, why, false)));
        let crowded = open.filter_map(|way| {
            let inside = way.apart.as_ref().ok()?;
            if inside.iter().any(|&block| barred[block]) {
                Some((way, "data share uses where a half may skip", many))
            } else if inside.iter().any(|&block| points[block]) {
                Some((way, "trades between halves where a half may skip", many))
            } else {
                None
            }
        });
        let mut stuck = None;
        let mut more = false;
        for (way, why, group) in failing.chain(crowded).collect::<Vec<_>>() {
            match way.field {
                Some(field) => {
                    tied[way.block] = Some(field);
                    grouped[way.block] = group;
                    more = true;
                }
                None => {
                    stuck.get_or_insert(why);
                }
            }
        }
        if !more {
            return match stuck {
                Some(why) => Err(why),
                None => Ok(Ties {
                    trades,
                    barriers,
                    tied,
                    grouped,
                }),
            };
        }
    }
}

/// What running a wave of 64 as two PC waves of 32 takes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Plan {
    /// The offsets of the instructions a barrier between the halves goes
    /// before, in order.
    pub(super) barriers: Vec<u32>,
    /// The offsets of the instructions the halves trade at, in order, and
    /// what they trade.
    pub(super) trades: Vec<(u32, Trade)>,
    /// The offsets of the lane reads of lanes a lane write surely wrote, in
    /// order, which take the value written.
    pub(super) written: Vec<u32>,
    /// Whether the upper half starts no lane and none is turned on: the
    /// lower half's PC wave holds every register as the console does and
    /// runs alone.
    pub(super) alone: bool,
}

/// Whether the halves of a group shaped `group` can trade: a PC wave runs
/// each half of its waves, the upper starting a lane.
fn trading(group: Group) -> bool {
    group.threads.iter().product::<u32>() > 32
}

/// Whether a wave of 64 whose upper half starts no lane, running
/// `instructions` in `blocks`, never turns one of its lanes on, and reads
/// none of them but those a lane write surely `written`: its lower half's
/// PC wave then holds every register as the console does.
fn alone(instructions: &[Instruction], blocks: &[BasicBlock], written: &[usize]) -> bool {
    let high = bit(u16::from(EXEC_LO) + 1);
    let entries = zeros::known_zeros(instructions, blocks, high, true).entries;
    blocks.iter().zip(entries).all(|(block, mut known)| {
        (block.start..block.end).all(|index| {
            let instruction = &instructions[index];
            let kept = known & high != 0;
            let read = match lane_access(instruction) {
                Some((false, _, lanes)) => {
                    (lanes.is_power_of_two() && lanes.trailing_zeros() < 32)
                        || written.binary_search(&index).is_ok()
                }
                _ => true,
            };
            known = zeros::scalars_after(instruction, known, true);
            kept && read
        })
    })
}

/// Whether block `at` of `blocks` lies on a loop: a way out of it comes
/// back to it.
fn looping(blocks: &[BasicBlock], at: usize) -> bool {
    blocks[at]
        .successors()
        .into_iter()
        .any(|next| region(blocks, next, usize::MAX)[at])
}

/// How a wave of 64 running `instructions`, in `blocks`, can run as two PC
/// waves of 32, one for each half, in a group shaped `group`; or why it
/// cannot. A wave whose halves would meet inside a loop stays whole: there
/// each round would wait at a barrier the folded wave never needs.
pub(super) fn plan(
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    group: Group,
) -> Result<Plan, &'static str> {
    let threads: u32 = group.threads.iter().product();
    let trading = trading(group);
    let spilled = spills(instructions);
    let held: Vec<u8> = (0..=u8::MAX)
        .filter(|&register| covers(spilled, vgprs(register, 1)))
        .collect();
    let written = written(instructions, blocks, &held);
    let offsets = |indices: &[usize]| -> Vec<u32> {
        indices
            .iter()
            .map(|&index| instructions[index].offset)
            .collect()
    };
    if threads <= 32 && alone(instructions, blocks, &written) {
        return Ok(Plan {
            written: offsets(&written),
            alone: true,
            ..Plan::default()
        });
    }
    let uses = instructions
        .iter()
        .map(|instruction| usage(instruction, trading, spilled))
        .collect::<Result<Vec<_>, _>>()?;
    let places = places::places(instructions, blocks, group);
    let code = Code {
        instructions,
        blocks,
        live: liveness(blocks, &uses),
        uses,
        spills: spilled,
        lanes: lanes_live(instructions, blocks, &held),
        held,
    };
    let reached = (places.as_slice(), group);
    let Ties {
        mut trades,
        barriers,
        tied,
        grouped,
    } = ties(&code, reached, trading, &written)?;
    for (block, field) in tied.iter().enumerate() {
        if let Some(field) = *field {
            let trade = if grouped[block] {
                Trade::Group(field)
            } else {
                Trade::Branch(field)
            };
            trades.push((blocks[block].end - 1, trade));
        }
    }
    trades.sort_unstable_by_key(|&(index, _)| index);
    let block_of = |index: usize| blocks.partition_point(|block| block.start <= index) - 1;
    if trades
        .iter()
        .map(|&(index, _)| index)
        .chain(barriers.iter().copied())
        .any(|index| looping(blocks, block_of(index)))
    {
        return Err("meetings of a wave's halves inside loops");
    }
    if threads > 64 {
        meeting(&code, (group, &grouped), &trades, &barriers)?;
    }
    Ok(Plan {
        barriers: offsets(&barriers),
        trades: trades
            .into_iter()
            .map(|(index, trade)| (instructions[index].offset, trade))
            .collect(),
        written: offsets(&written),
        alone: false,
    })
}

/// Where the instructions of `section`, a primitive-ordered section and
/// all after it, whose lanes each keep only their own bit of the lane masks
/// they make, would not read as the console's waves do: a lane mask made
/// lane by lane taken as a number, a loop lanes leave one by one, or a
/// register written in a block lanes skip one by one and read where the
/// block joins its branch again, which a lane that skipped the block would
/// still hold from before. A lane mask written there is taken only where a
/// skipping lane's own bit comes out as the console's: cleared with
/// `s_andn2` of a mask zero for every skipping lane, or zero for every
/// skipping lane both before the block and after it.
pub(super) fn ordered_lanes(
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    section: &HashSet<u32>,
) -> Result<(), &'static str> {
    let uses = instructions
        .iter()
        .map(ordered_usage)
        .collect::<Result<Vec<Use>, _>>()?;
    let live = liveness(blocks, &uses);
    let mut entry: Vec<Set> = vec![0; blocks.len()];
    let mut changed = true;
    while changed {
        changed = false;
        for (index, block) in blocks.iter().enumerate() {
            let mut lanes = entry[index];
            for at in block.start..block.end {
                lanes = lanes_after(&instructions[at], &uses[at], lanes, section)?.0;
            }
            for next in block.successors() {
                let joined = entry[next] | lanes;
                if joined != entry[next] {
                    entry[next] = joined;
                    changed = true;
                }
            }
        }
    }
    for (index, block) in blocks.iter().enumerate() {
        let Exit::Branch { taken, .. } = block.exit else {
            continue;
        };
        let mut lanes = entry[index];
        for at in block.start..block.end {
            lanes = lanes_after(&instructions[at], &uses[at], lanes, section)?.0;
        }
        if uses[block.end - 1].others & lanes == 0 {
            continue;
        }
        if taken <= index {
            return Err("loops lanes leave one by one in a primitive-ordered section");
        }
        let joins = blocks[index + 1..taken]
            .iter()
            .any(|skipped| skipped.successors().iter().any(|&next| next >= taken));
        if !joins {
            continue;
        }
        let start = match instructions[block.end - 1].name() {
            "s_cbranch_execz" => EXEC,
            "s_cbranch_vccz" => 3 << VCC_LO,
            _ => 0,
        };
        let (mut zero, mut numbers, mut masks) = (start, 0, 0);
        for skipped in index + 1..taken {
            let mut lanes = entry[skipped];
            for at in blocks[skipped].start..blocks[skipped].end {
                let found = &uses[at];
                let (after, written) = lanes_after(&instructions[at], found, lanes, section)?;
                let (kept, zeroed) = skipped_bits(&instructions[at], found, zero);
                numbers |= written;
                masks |= found.writes & !written & !kept;
                zero = (zero & !found.writes) | zeroed;
                lanes = after;
            }
        }
        if numbers & live[taken] != 0 {
            return Err(
                "numbers written in a block lanes skip one by one, read after it, in a primitive-ordered section",
            );
        }
        if masks & live[taken] & !(zero & start) != 0 {
            return Err(
                "lane masks written in a block lanes skip one by one, read after it, in a primitive-ordered section",
            );
        }
    }
    Ok(())
}

/// For a lane that skips the block holding `instruction`, which `found`
/// describes, given the registers of `zero` whose bit is zero for every
/// such lane: the registers it writes keeping that lane's own bit as it
/// was, and those it writes zero for that lane.
fn skipped_bits(instruction: &Instruction, found: &Use, zero: Set) -> (Set, Set) {
    let zeroed_field =
        |field: u16, words: u8| field == ZERO || (field < 128 && span(field, words) & !zero == 0);
    let quiet = zero & EXEC == EXEC;
    if vector(instruction) {
        let masks = found.made.map_or(0, |pair| span(pair.into(), 2))
            | if found.narrows { EXEC } else { 0 };
        return (0, if quiet { masks } else { 0 });
    }
    if found.duty == Duty::Saves {
        let source = half(instruction.words[0], 0, 8);
        let saved = span(byte(instruction.words[0], 16, 7).into(), 2) & !(1 << SCC);
        let narrowed = instruction.name() == "s_and_saveexec_b64";
        let exec = if (narrowed && (quiet || zeroed_field(source, 2)))
            || (quiet && zeroed_field(source, 2))
        {
            EXEC
        } else {
            0
        };
        return (0, exec | if quiet { saved } else { 0 });
    }
    let Some(logic) = found.logic else {
        return (0, 0);
    };
    let [a, b] = logic.sources;
    let target = span(logic.destination.into(), logic.words);
    let (z_a, z_b) = (zeroed_field(a, logic.words), zeroed_field(b, logic.words));
    let zeroed = match logic.gate {
        Gate::And => z_a || z_b,
        Gate::AndNot | Gate::Copy => z_a,
        Gate::Or | Gate::Xor | Gate::Choose => z_a && z_b,
        Gate::Other => false,
    };
    let kept = logic.gate == Gate::AndNot && a == u16::from(logic.destination) && z_b;
    (
        if kept { target } else { 0 },
        if zeroed { target } else { 0 },
    )
}

/// How `instruction` uses the scalar registers, for the lanes check of a
/// primitive-ordered section: as the split analysis says, and for the
/// messages, cache invalidations, permutes and lane reads it turns away
/// there, what they read.
fn ordered_usage(instruction: &Instruction) -> Result<Use, &'static str> {
    match usage(instruction, false, [0; 2]) {
        Err("messages") => Ok(Use {
            numbers: bit(M0.into()),
            ..Use::default()
        }),
        Err("cache invalidations" | "lane permutes over a wave") => Ok(Use::default()),
        Err("lane reads by scalar registers") => usage(instruction, true, [0; 2]),
        other => other,
    }
}

/// The registers holding lane masks made lane by lane after `instruction`,
/// which `found` describes, given those of `lanes` before it, and the
/// registers it writes numbers to; or why the section cannot be kept lane
/// by lane.
fn lanes_after(
    instruction: &Instruction,
    found: &Use,
    lanes: Set,
    section: &HashSet<u32>,
) -> Result<(Set, Set), &'static str> {
    if found.numbers & lanes != 0 {
        return Err("lane masks taken as numbers in a primitive-ordered section");
    }
    let inside = section.contains(&instruction.offset);
    let read = found.others | found.pairs | found.pairs << 1;
    let made = if vector(instruction) {
        inside
    } else {
        read & lanes != 0 || (inside && found.made.is_some())
    };
    Ok(if made {
        (lanes | found.writes, 0)
    } else {
        (lanes & !found.writes, found.writes)
    })
}

#[cfg(test)]
mod tests {
    use ravana_d3d::Gpu;

    use super::{Group, Plan, Trade, plan};
    use crate::isa;
    use crate::signature::Signatures;
    use crate::translate::cfg;
    use crate::translate::run::{
        BASE, LITERAL, compute, dispatch, ds, global, inline, sop1, sop2, sopc, sopp, v, vop1,
        vop2, vop3, vopc,
    };
    use crate::translate::{translate, translate_folded};

    /// The register field of `VCC`'s low word.
    const VCC: u32 = 106;

    /// The register field of `EXEC`'s low word.
    const EXEC: u32 = 126;

    /// Code whose branches go to labels placed later or earlier.
    #[derive(Debug, Default)]
    struct Code {
        /// The words so far.
        words: Vec<u32>,
        /// Each branch's word and the label it goes to.
        branches: Vec<(usize, usize)>,
        /// Each label and its word.
        labels: Vec<(usize, usize)>,
    }

    impl Code {
        /// Adds `words`.
        fn put(&mut self, words: &[u32]) {
            self.words.extend_from_slice(words);
        }

        /// Adds the branch `name` to label `label`.
        fn branch(&mut self, name: &str, label: usize) {
            self.branches.push((self.words.len(), label));
            self.words.push(sopp(name, 0));
        }

        /// Places label `label` here.
        fn label(&mut self, label: usize) {
            self.labels.push((label, self.words.len()));
        }

        /// The words, branches resolved, ended.
        fn done(mut self) -> Vec<u32> {
            self.words.push(sopp("s_endpgm", 0));
            for &(at, label) in &self.branches {
                let target = self
                    .labels
                    .iter()
                    .find(|&&(name, _)| name == label)
                    .map(|&(_, word)| word)
                    .unwrap();
                let distance = i16::try_from(target).unwrap() - i16::try_from(at).unwrap() - 1;
                self.words[at] |= u32::from(distance.cast_unsigned());
            }
            self.words
        }
    }

    /// Code setting `s6` to 7.
    fn seven() -> [u32; 1] {
        [sop1("s_mov_b32", 6, inline(7))]
    }

    /// How `words` can run as two PC waves of 32 per wave of 64, its group
    /// that one wave when `alone`.
    fn planned(words: &[u32], alone: bool) -> Result<Plan, &'static str> {
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let instructions = isa::decode(&code).unwrap();
        let group = Group {
            threads: [if alone { 64 } else { 128 }, 1, 1],
            coordinates: 1,
            alike: 3 << 126,
        };
        plan(&instructions, &cfg::blocks(&instructions), group)
    }

    /// Why `words` cannot run as two PC waves of 32 per wave of 64 in a
    /// group of several waves.
    fn refused(words: &[u32]) -> Option<&'static str> {
        planned(words, false).err()
    }

    /// Code setting `v3` to each thread's byte offset.
    fn offset() -> u32 {
        vop2("v_lshlrev_b32", 3, inline(2), v(0))
    }

    /// Code storing `v1` at each thread's byte offset.
    fn result() -> [u32; 2] {
        global("global_store_dword", 3, 1, 0, 0, 0, false)
    }

    /// Runs `words` in one group of `threads` in waves of 64, with
    /// `shared` bytes of data share, each half of a wave on a PC wave of its
    /// own and folded, and checks what each thread stores against `want`.
    fn check(words: &[u32], threads: u32, shared: u32, want: &dyn Fn(u32) -> u32) {
        let program = compute(words, true, threads, shared);
        let signatures = Signatures::default();
        let split = translate(&program, &signatures).unwrap();
        assert_eq!(split.threads, [threads, 1, 1], "split");
        let folded = translate_folded(&program, &signatures).unwrap();
        assert_eq!(folded.threads, [threads.div_ceil(64) * 32, 1, 1], "folded");
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let memory = vec![0; threads as usize];
        for (translation, form) in [(&split, "split"), (&folded, "folded")] {
            let found = dispatch(&mut gpu, translation, 1, &[BASE, 0, 5], &memory, &[], &[]);
            for (thread, &value) in (0..threads).zip(&found) {
                assert_eq!(value, want(thread), "{form}, thread {thread}");
            }
        }
    }

    /// A branch around work for threads below 20, which leaves the upper
    /// half of the first wave with no lanes and the second wave whole
    /// skipping, with a scalar written there and `after` it, `inside` first
    /// in it; then an if and else on odd threads.
    fn branches(inside: &[u32], after: &[u32]) -> Vec<u32> {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(0)),
            sop1("s_mov_b32", 6, inline(0)),
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
        ]);
        code.branch("s_cbranch_execz", 1);
        code.put(inside);
        code.put(&[
            vop2("v_add_nc_u32", 1, inline(5), 1),
            sop2("s_add_u32", 6, 6, inline(1)),
            vop2("v_add_nc_u32", 1, 6, 1),
        ]);
        code.label(1);
        code.put(&[sop2("s_or_b64", EXEC, EXEC, 4)]);
        code.put(after);
        code.put(&[
            vop2("v_add_nc_u32", 1, 6, 1),
            vop2("v_and_b32", 2, inline(1), 0),
            vopc("v_cmp_eq_u32", inline(1), 2),
            sop1("s_and_saveexec_b64", 4, VCC),
            sop2("s_xor_b64", 4, EXEC, 4),
        ]);
        code.branch("s_cbranch_execz", 2);
        code.put(&[vop2("v_add_nc_u32", 1, LITERAL, 1), 100]);
        code.label(2);
        code.put(&[
            sop1("s_or_saveexec_b64", 4, 4),
            sop2("s_xor_b64", EXEC, EXEC, 4),
        ]);
        code.branch("s_cbranch_execz", 3);
        code.put(&[vop2("v_add_nc_u32", 1, LITERAL, 1), 1000]);
        code.label(3);
        code.put(&[sop2("s_or_b64", EXEC, EXEC, 4)]);
        code.put(&result());
        code.done()
    }

    /// A loop each thread of a lower half runs three times and of an upper
    /// half once, adding its index each time, with a scalar count in it
    /// that nothing reads after.
    fn looping() -> Vec<u32> {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(0)),
            vop1("v_mov_b32", 2, inline(0)),
            vop2("v_lshrrev_b32", 5, inline(5), 0),
            vop2("v_and_b32", 5, inline(1), 5),
            vop2("v_lshlrev_b32", 5, inline(1), 5),
            vop2("v_sub_nc_u32", 5, inline(3), 5),
            sop1("s_mov_b64", 10, inline(0)),
            sop1("s_mov_b32", 8, inline(0)),
        ]);
        code.label(1);
        code.put(&[
            vop2("v_add_nc_u32", 2, inline(1), 2),
            vop2("v_add_nc_u32", 1, v(0), 1),
            sop2("s_add_u32", 8, 8, inline(1)),
            vopc("v_cmp_le_u32", v(5), 2),
            sop2("s_or_b64", 10, VCC, 10),
            sop2("s_andn2_b64", EXEC, EXEC, 10),
        ]);
        code.branch("s_cbranch_execnz", 1);
        code.put(&[sop2("s_or_b64", EXEC, EXEC, 10)]);
        code.put(&result());
        code.done()
    }

    /// A loop whose lanes leave it one by one, kept in a mask of the lanes
    /// remaining started from `remaining`, each half running three rounds
    /// in its lower lanes and one in its upper.
    fn remaining(start: u32) -> Vec<u32> {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(0)),
            vop1("v_mov_b32", 2, inline(0)),
            vop2("v_lshrrev_b32", 5, inline(5), 0),
            vop2("v_and_b32", 5, inline(1), 5),
            vop2("v_lshlrev_b32", 5, inline(1), 5),
            vop2("v_sub_nc_u32", 5, inline(3), 5),
            sop1("s_mov_b64", 12, EXEC),
            sop1("s_mov_b64", 10, start),
        ]);
        code.label(1);
        code.put(&[
            sop2("s_and_b64", EXEC, 12, 10),
            vop2("v_add_nc_u32", 2, inline(1), 2),
            vop2("v_add_nc_u32", 1, v(0), 1),
            vopc("v_cmpx_le_u32", v(5), 2),
            sop2("s_andn2_b64", 10, 10, EXEC),
        ]);
        code.branch("s_cbranch_scc1", 1);
        code.put(&[sop1("s_mov_b64", EXEC, 12)]);
        code.put(&result());
        code.done()
    }

    /// Code setting `v5` to each lane's place in its wave of 64.
    fn lane_numbers() -> Vec<u32> {
        let mut words = vop3("v_mbcnt_lo_u32_b32", 5, [inline(-1), inline(0), 0], 0).to_vec();
        words.extend(vop3("v_mbcnt_hi_u32_b32", 5, [inline(-1), v(5), 0], 0));
        words
    }

    /// The wave's first active lane, found by a count over `EXEC`, works
    /// for the others, which take its result as the console's do, though
    /// it is in the other half.
    #[test]
    fn trades_the_first_lane() {
        let mut code = Code::default();
        code.put(&[offset(), vop1("v_mov_b32", 1, inline(0))]);
        code.put(&lane_numbers());
        code.put(&[
            vopc("v_cmp_le_u32", inline(40), 0),
            sop1("s_and_saveexec_b64", 20, VCC),
            sop1("s_ff1_i32_b64", 7, EXEC),
            sop1("s_mov_b64", 18, EXEC),
            vopc("v_cmpx_eq_u32", 7, 5),
        ]);
        code.branch("s_cbranch_execz", 1);
        code.put(&[vop1("v_mov_b32", 6, 7)]);
        code.label(1);
        code.put(&[
            sop1("s_mov_b64", EXEC, 18),
            vop1("v_readfirstlane_b32", 9, v(6)),
            vop1("v_mov_b32", 1, 9),
            sop2("s_or_b64", EXEC, EXEC, 20),
        ]);
        code.put(&result());
        check(&code.done(), 64, 0, &|thread| {
            if thread >= 40 { 40 } else { 0 }
        });
    }

    /// Lanes count those active below them over the whole wave, and the
    /// first gives all the wave's count.
    #[test]
    fn trades_counts_of_lanes() {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(0)),
            vopc("v_cmp_gt_u32", inline(50), 0),
            sop1("s_and_saveexec_b64", 20, VCC),
            sop1("s_mov_b64", 12, EXEC),
            sop1("s_bcnt1_i32_b64", 8, 12),
        ]);
        code.put(&vop3("v_mbcnt_lo_u32_b32", 7, [12, inline(0), 0], 0));
        code.put(&vop3("v_mbcnt_hi_u32_b32", 7, [13, v(7), 0], 0));
        code.put(&[
            vopc("v_cmp_eq_u32", inline(0), 7),
            sop1("s_and_saveexec_b64", 22, VCC),
        ]);
        code.branch("s_cbranch_execz", 1);
        code.put(&[vop1("v_mov_b32", 8, 8)]);
        code.label(1);
        code.put(&[
            sop1("s_mov_b64", EXEC, 22),
            vop1("v_readfirstlane_b32", 9, v(8)),
            vop2("v_add_nc_u32", 1, 9, 7),
            sop2("s_or_b64", EXEC, EXEC, 20),
        ]);
        code.put(&result());
        let words = code.done();
        for threads in [64, 128] {
            check(&words, threads, 0, &|thread| {
                if thread < 50 { 50 + thread } else { 0 }
            });
        }
    }

    /// A lane a scalar names gives its value to every lane, from either
    /// half.
    #[test]
    fn trades_a_lane() {
        let mut code = Code::default();
        code.put(&[offset(), sop1("s_mov_b32", 10, inline(37))]);
        code.put(&vop3("v_readlane_b32", 11, [v(0), 10, 0], 0));
        code.put(&[vop1("v_mov_b32", 1, 11)]);
        code.put(&result());
        check(&code.done(), 64, 0, &|_| 37);
    }

    /// A half with no lanes left ends the program where the console goes on
    /// for the other half's.
    #[test]
    fn ends_where_a_half_has_no_lanes() {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(7)),
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
        ]);
        code.branch("s_cbranch_execz", 1);
        code.branch("s_branch", 2);
        code.label(1);
        code.put(&[sopp("s_endpgm", 0)]);
        code.label(2);
        code.put(&result());
        check(&code.done(), 128, 0, &|thread| {
            if thread < 20 { 7 } else { 0 }
        });
    }

    /// A loop runs on in a half while the other half's lanes are done, as
    /// the lanes remaining say.
    #[test]
    fn loops_while_lanes_remain() {
        assert_eq!(
            refused(&remaining(inline(-1))),
            Some("meetings of a wave's halves inside loops")
        );
        check(&remaining(EXEC), 128, 0, &|thread| {
            let rounds = if (thread >> 5) & 1 == 1 { 1 } else { 3 };
            rounds * thread
        });
    }

    /// Branches that leave one half of a wave with no lanes skip as the
    /// console runs them, each half on a PC wave of its own.
    #[test]
    fn skips_where_a_half_has_no_lanes() {
        check(&branches(&[], &seven()), 128, 0, &|thread| {
            let first = if thread < 20 { 6 } else { 0 };
            let odd = if thread % 2 == 1 { 100 } else { 1000 };
            first + 7 + odd
        });
    }

    /// Branches a half could not skip apart from the console, in a group of
    /// one wave: both halves take them as the console does, trading whether
    /// either has lanes, there reading what it changes, meeting at its
    /// barrier and turning lanes on as it does.
    #[test]
    fn ties_branches_a_half_cannot_skip() {
        let odd = |thread: u32| if thread % 2 == 1 { 100 } else { 1000 };
        let first = |thread: u32| if thread < 20 { 6 } else { 0 };
        check(&branches(&[], &[]), 64, 0, &|thread| {
            first(thread) + 1 + odd(thread)
        });
        check(
            &branches(&[sopp("s_barrier", 0)], &seven()),
            64,
            0,
            &|thread| first(thread) + 7 + odd(thread),
        );
        check(
            &branches(&[sop1("s_mov_b64", EXEC, inline(-1))], &seven()),
            64,
            0,
            &|thread| 6 + 7 + odd(thread),
        );
    }

    /// Code making a loop's test in an if a half may skip: the halves could
    /// only go round tied.
    fn tested_in_ifs() -> Vec<u32> {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(0)),
            sop1("s_mov_b32", 8, inline(0)),
        ]);
        code.label(1);
        code.put(&[
            sop2("s_add_u32", 8, 8, inline(1)),
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 2, VCC),
        ]);
        code.branch("s_cbranch_execz", 2);
        code.put(&[
            vop2("v_add_nc_u32", 1, inline(1), 1),
            sopc("s_cmp_ge_u32", 8, inline(3)),
        ]);
        code.label(2);
        code.put(&[sop1("s_mov_b64", EXEC, 2)]);
        code.branch("s_cbranch_scc0", 1);
        code.put(&result());
        code.done()
    }

    /// Halves that would meet inside a loop, tied there, keep the wave
    /// whole: a loop of lanes leaving one by one kept in a mask a half cannot
    /// test alone, and a loop whose test an if a half may skip makes.
    #[test]
    fn keeps_waves_whole_where_halves_meet_in_loops() {
        let why = Err("meetings of a wave's halves inside loops");
        for words in [remaining(inline(-1)), tested_in_ifs()] {
            for alone in [true, false] {
                assert_eq!(planned(&words, alone), why);
            }
        }
    }

    /// A lower half alone, its upper half starting no lane and turning none
    /// on, takes lane masks as numbers as the console does.
    #[test]
    fn runs_a_lower_half_alone() {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(0)),
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
            sop1("s_bcnt1_i32_b64", 2, EXEC),
            vop1("v_mov_b32", 1, 2),
            sop2("s_or_b64", EXEC, EXEC, 4),
        ]);
        code.put(&result());
        let words = code.done();
        for threads in [25, 32, 128] {
            check(&words, threads, 0, &|thread| {
                if thread < 20 { 20 } else { 0 }
            });
        }
    }

    /// A group of one wave partly filled runs split, its halves' words of
    /// `EXEC` holding the lanes the group starts.
    #[test]
    fn runs_waves_partly_filled() {
        let want = |thread: u32| {
            let first = if thread < 20 { 6 } else { 0 };
            let odd = if thread % 2 == 1 { 100 } else { 1000 };
            first + 7 + odd
        };
        for threads in [1, 25, 48] {
            check(&branches(&[], &seven()), threads, 0, &want);
        }
    }

    /// A group of two waves meets in the data share inside an if only its
    /// first wave enters: every wave takes the if as the group does, the
    /// second running it with no lanes, so that both come to the barrier
    /// between the halves of the first.
    #[test]
    fn groups_ifs_holding_meetings() {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(0)),
            vop1("v_mov_b32", 7, inline(7)),
        ]);
        code.put(&ds("ds_write_b32", 3, [7, 0], 0, 0));
        code.put(&[
            sopp("s_waitcnt", 0),
            sopp("s_barrier", 0),
            vopc("v_cmp_gt_u32", inline(40), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
        ]);
        code.branch("s_cbranch_execz", 1);
        code.put(&[vop2("v_add_nc_u32", 6, LITERAL, 0), 100]);
        code.put(&ds("ds_write_b32", 3, [6, 0], 0, 0));
        code.put(&[vop2("v_xor_b32", 5, LITERAL, 3), 128]);
        code.put(&ds("ds_read_b32", 5, [0, 0], 1, 0));
        code.put(&[sopp("s_waitcnt", 0)]);
        code.label(1);
        code.put(&[sop2("s_or_b64", EXEC, EXEC, 4)]);
        code.put(&result());
        let words = code.done();
        let grouped = planned(&words, false).map(|plan| {
            plan.trades
                .iter()
                .any(|&(_, trade)| matches!(trade, Trade::Group(_)))
        });
        assert_eq!(grouped, Ok(true));
        check(&words, 128, 512, &|thread| {
            let partner = thread ^ 32;
            if thread >= 40 {
                0
            } else if partner < 40 {
                partner + 100
            } else {
                7
            }
        });
    }

    /// A loop runs on in a half while the other half's lanes are done.
    #[test]
    fn loops_as_long_as_each_half_needs() {
        check(&looping(), 128, 0, &|thread| {
            let rounds = if (thread >> 5) & 1 == 1 { 1 } else { 3 };
            rounds * thread
        });
    }

    /// Lane numbers count from the first lane of the wave of 64, and masks
    /// the lanes write choose for each.
    #[test]
    fn numbers_lanes_across_the_wave() {
        let mut code = Code::default();
        code.put(&[offset()]);
        code.put(&vop3(
            "v_mbcnt_lo_u32_b32",
            1,
            [inline(-1), inline(0), 0],
            0,
        ));
        code.put(&vop3("v_mbcnt_hi_u32_b32", 1, [inline(-1), v(1), 0], 0));
        code.put(&vop3("v_cmp_gt_u32", 12, [inline(48), v(1), 0], 0));
        code.put(&vop3("v_cndmask_b32", 4, [inline(1), inline(2), 12], 0));
        code.put(&[
            vop2("v_lshlrev_b32", 4, inline(8), 4),
            vop2("v_or_b32", 1, v(4), 1),
        ]);
        code.put(&result());
        check(&code.done(), 128, 0, &|thread| {
            let lane = thread % 64;
            lane | if lane < 48 { 2 << 8 } else { 1 << 8 }
        });
    }

    /// Lanes read what lanes of the other half wrote to the data share
    /// before a barrier.
    #[test]
    fn shares_across_halves_after_a_barrier() {
        let mut code = Code::default();
        code.put(&[offset()]);
        code.put(&ds("ds_write_b32", 3, [0, 0], 0, 0));
        code.put(&[
            sopp("s_waitcnt", 0),
            sopp("s_barrier", 0),
            vop2("v_xor_b32", 5, LITERAL, 3),
            128,
        ]);
        code.put(&ds("ds_read_b32", 5, [0, 0], 1, 0));
        code.put(&[sopp("s_waitcnt", 0)]);
        code.put(&result());
        check(&code.done(), 128, 512, &|thread| thread ^ 32);
    }

    /// Code where every lane puts a value at one place of the data share,
    /// 3 in the lower half of each wave and 7 in the upper, then reads it.
    fn one_place() -> Vec<u32> {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vopc("v_cmp_gt_u32", inline(32), 0),
            vop1("v_mov_b32", 5, inline(0)),
        ]);
        code.put(&vop3("v_cndmask_b32", 4, [inline(7), inline(3), VCC], 0));
        code.put(&ds("ds_write_b32", 5, [4, 0], 0, 0));
        code.put(&[sopp("s_waitcnt", 0)]);
        code.put(&ds("ds_read_b32", 5, [0, 0], 1, 0));
        code.put(&[sopp("s_waitcnt", 0)]);
        code.put(&result());
        code.done()
    }

    /// Lanes of both halves of a wave putting values at one place take
    /// turns, the upper's landing last as on the console.
    #[test]
    fn takes_turns_at_one_place() {
        for threads in [64, 128] {
            check(&one_place(), threads, 4, &|_| 7);
        }
    }

    /// Code running `inside` in the first wave of a group, the others
    /// skipping it: a branch on a scalar the waves hold otherwise; `inside`
    /// may go to label 2, at its end.
    fn first_wave(inside: impl FnOnce(&mut Code)) -> Vec<u32> {
        let mut code = Code::default();
        code.put(&[
            vop1("v_readfirstlane_b32", 9, v(0)),
            sopc("s_cmp_eq_u32", 9, inline(0)),
        ]);
        code.branch("s_cbranch_scc0", 1);
        inside(&mut code);
        code.label(2);
        code.label(1);
        code.done()
    }

    /// Where every wave of a group comes alike, the halves of each wave
    /// meet: they trade, and take tied the branches no half could skip
    /// alone. Where waves of a group may go apart, a meeting keeps the
    /// waves whole.
    #[test]
    fn keeps_waves_whole_where_halves_meet_apart_from_other_waves() {
        assert_eq!(refused(&branches(&[], &seven())), None);
        assert_eq!(refused(&looping()), None);
        let mut counted = looping();
        let end = counted.len() - 1;
        counted.insert(end, vop2("v_add_nc_u32", 1, 8, 1));
        let barrier = branches(&[sopp("s_barrier", 0)], &seven());
        let lit = branches(&[sop1("s_mov_b64", EXEC, inline(-1))], &seven());
        for words in [branches(&[], &[]), barrier, lit] {
            let tied = planned(&words, false).map(|plan| {
                plan.trades
                    .iter()
                    .any(|&(_, trade)| matches!(trade, Trade::Branch(_)))
            });
            assert_eq!(tied, Ok(true));
        }
        assert_eq!(
            refused(&counted),
            Some("meetings of a wave's halves inside loops")
        );
        let counting = [sop1("s_bcnt1_i32_b64", 2, EXEC)];
        let first = [vop1("v_readfirstlane_b32", 2, v(0))];
        let unguarded = [
            vop1("v_mov_b32", 5, 2),
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
            vop1("v_readfirstlane_b32", 9, v(5)),
        ];
        for (inside, why) in [
            (&counting[..], "lane masks taken as numbers"),
            (
                &first[..],
                "reads of a wave's first lane where its lanes may differ",
            ),
            (
                &unguarded[..],
                "reads of a wave's first lane where its lanes may differ",
            ),
        ] {
            let alone = [inside, &[sopp("s_endpgm", 0)][..]].concat();
            assert_eq!(refused(&alone), None);
            assert_eq!(refused(&first_wave(|code| code.put(inside))), Some(why));
        }
        let mut alike = Code::default();
        alike.put(&[vop1("v_mov_b32", 5, 2), vopc("v_cmp_eq_u32", inline(5), 5)]);
        alike.branch("s_cbranch_vccz", 1);
        alike.put(&[vop1("v_mov_b32", 1, inline(1))]);
        alike.label(1);
        assert_eq!(refused(&alike.done()), None);
        let lanes = |code: &mut Code| {
            code.put(&[vopc("v_cmp_gt_u32", inline(20), 0)]);
            code.branch("s_cbranch_vccz", 2);
            code.put(&[vop1("v_mov_b32", 1, inline(1))]);
        };
        let mut alone = Code::default();
        lanes(&mut alone);
        alone.label(2);
        assert_eq!(refused(&alone.done()), None);
        assert_eq!(
            refused(&first_wave(lanes)),
            Some("branches on lane masks of conditions the halves may not share")
        );
    }

    /// Lanes that meet in the data share with no barrier between meet
    /// behind a barrier where every wave of the group comes; a branch
    /// around such a meeting goes the whole wave's way in a group of one
    /// wave, and the whole group's in a group of more.
    #[test]
    fn keeps_waves_whole_where_the_data_share_meets() {
        let mut shared = Code::default();
        shared.put(&[offset(), vop1("v_mov_b32", 7, inline(7))]);
        shared.put(&ds("ds_write_b32", 3, [7, 0], 0, 0));
        shared.put(&[sopp("s_waitcnt", 0)]);
        shared.put(&ds("ds_read_b32", 5, [0, 0], 1, 0));
        let shared = shared.done();
        assert_eq!(
            planned(&shared, false).map(|plan| plan.barriers.len()),
            Ok(1)
        );
        assert_eq!(
            refused(&first_wave(|code| code.put(&shared[..shared.len() - 1]))),
            Some("data share uses by lanes of a wave with no barrier between")
        );
        let mut twice = Code::default();
        twice.put(&[offset()]);
        twice.put(&ds("ds_write_b32", 3, [0, 0], 0, 0));
        twice.put(&ds("ds_write_b32", 3, [0, 0], 0, 128));
        twice.put(&[sopp("s_waitcnt", 0), sopp("s_barrier", 0)]);
        twice.put(&ds("ds_read_b32", 3, [0, 0], 1, 0));
        let twice = twice.done();
        assert_eq!(
            planned(&twice, false).map(|plan| plan.barriers.len()),
            Ok(1)
        );
        let mut same = Code::default();
        same.put(&[
            offset(),
            vop1("v_mov_b32", 5, 2),
            vop1("v_mov_b32", 6, inline(0)),
        ]);
        same.put(&ds("ds_write_b32", 6, [5, 0], 0, 0));
        same.put(&ds("ds_write_b32", 6, [5, 0], 0, 4));
        same.put(&[sopp("s_waitcnt", 0), sopp("s_barrier", 0)]);
        same.put(&ds("ds_read_b32", 6, [0, 0], 1, 0));
        let same = same.done();
        for alone in [true, false] {
            assert_eq!(planned(&same, alone).map(|plan| plan.barriers.len()), Ok(1));
        }
        let mut inside = Code::default();
        inside.put(&[
            offset(),
            vop2("v_xor_b32", 5, LITERAL, 3),
            128,
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
        ]);
        inside.branch("s_cbranch_execz", 1);
        inside.put(&ds("ds_write_b32", 3, [0, 0], 0, 0));
        inside.put(&ds("ds_read_b32", 5, [0, 0], 1, 0));
        inside.label(1);
        inside.put(&[sop2("s_or_b64", EXEC, EXEC, 4)]);
        let inside = inside.done();
        assert_eq!(
            planned(&inside, true).map(|plan| plan.trades),
            Ok(vec![(20, Trade::Branch(126))])
        );
        assert_eq!(
            planned(&inside, false).map(|plan| plan.trades),
            Ok(vec![(20, Trade::Group(126))])
        );
    }

    /// Lanes of a group of one wave meet in the data share as the console
    /// runs them in step: a barrier between the halves goes before each use
    /// another half's lanes may have made conflict with.
    #[test]
    fn meets_in_the_data_share_of_one_wave() {
        let mut code = Code::default();
        code.put(&[offset()]);
        code.put(&ds("ds_write_b32", 3, [0, 0], 0, 0));
        code.put(&[vop2("v_xor_b32", 5, LITERAL, 3), 128]);
        code.put(&ds("ds_read_b32", 5, [0, 0], 1, 0));
        code.put(&[
            sopp("s_waitcnt", 0),
            vop2("v_add_nc_u32", 2, LITERAL, v(0)),
            1000,
        ]);
        code.put(&ds("ds_write_b32", 3, [2, 0], 0, 0));
        code.put(&ds("ds_read_b32", 5, [0, 0], 4, 0));
        code.put(&[
            sopp("s_waitcnt", 0),
            vop2("v_lshlrev_b32", 4, inline(16), 4),
            vop2("v_or_b32", 1, v(4), 1),
        ]);
        code.put(&result());
        let words = code.done();
        assert_eq!(planned(&words, true).map(|plan| plan.barriers.len()), Ok(3));
        check(&words, 64, 256, &|thread| {
            let other = thread ^ 32;
            other | (1000 + other) << 16
        });
        let mut together = Code::default();
        together.put(&[offset(), vop1("v_mov_b32", 6, inline(0))]);
        together.put(&ds("ds_write_b32", 6, [0, 0], 0, 0));
        together.put(&[sopp("s_endpgm", 0)]);
        assert_eq!(
            planned(&together.done(), true).map(|plan| plan.trades),
            Ok(vec![(8, Trade::Order)])
        );
        let mut own = Code::default();
        own.put(&[offset()]);
        own.put(&ds("ds_write_b32", 3, [0, 0], 0, 0));
        own.put(&ds("ds_read_b32", 3, [0, 0], 1, 0));
        own.put(&[sopp("s_endpgm", 0)]);
        assert_eq!(planned(&own.done(), false), Ok(Plan::default()));
    }

    /// A branch on a mask of a condition both halves hold alike goes the
    /// console's way where a half has lanes, and either way where not.
    #[test]
    fn branches_alike_on_conditions_both_halves_hold() {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(0)),
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
            sopc("s_cmp_eq_u32", 2, inline(5)),
            sop2("s_cselect_b64", 6, EXEC, inline(0)),
            sop2("s_and_b64", VCC, EXEC, 6),
        ]);
        code.branch("s_cbranch_vccz", 1);
        code.put(&[vop2("v_add_nc_u32", 1, inline(3), 1)]);
        code.branch("s_branch", 2);
        code.label(1);
        code.put(&[vop2("v_add_nc_u32", 1, inline(30), 1)]);
        code.label(2);
        code.put(&[sop2("s_or_b64", EXEC, EXEC, 4)]);
        code.put(&result());
        check(&code.done(), 128, 0, &|thread| {
            if thread < 20 { 3 } else { 0 }
        });
    }

    /// A read of the first active lane gives the value every active lane
    /// holds alike, at the start and where a branch on `EXEC` left lanes.
    #[test]
    fn reads_values_lanes_hold_alike() {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 5, 2),
            vop2("v_add_nc_u32", 5, inline(10), 5),
            vop1("v_readfirstlane_b32", 9, v(5)),
            vop1("v_mov_b32", 1, 9),
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
        ]);
        code.branch("s_cbranch_execz", 1);
        code.put(&[
            vop1("v_mov_b32", 6, 2),
            vop2("v_mul_u32_u24", 6, inline(3), 6),
            vop1("v_readfirstlane_b32", 10, v(6)),
            vop2("v_add_nc_u32", 1, 10, 1),
        ]);
        code.label(1);
        code.put(&[sop2("s_or_b64", EXEC, EXEC, 4)]);
        code.put(&result());
        check(&code.done(), 128, 0, &|thread| {
            if thread < 20 { 15 + 15 } else { 15 }
        });
    }

    /// Code keeping `EXEC`'s words, saved where threads below 20 run, in
    /// two lanes of `v20` while their scalars hold a number, then taking
    /// them back to end the if; `after` last.
    fn parked(after: &[u32]) -> Vec<u32> {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(0)),
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
        ]);
        code.put(&vop3("v_writelane_b32", 20, [4, inline(0), 0], 0));
        code.put(&vop3("v_writelane_b32", 20, [5, inline(1), 0], 0));
        code.put(&[
            sop1("s_mov_b64", 4, inline(0)),
            vop1("v_mov_b32", 1, inline(7)),
        ]);
        code.put(&vop3("v_readlane_b32", 4, [v(20), inline(0), 0], 0));
        code.put(&vop3("v_readlane_b32", 5, [v(20), inline(1), 0], 0));
        code.put(&[sop2("s_or_b64", EXEC, EXEC, 4)]);
        code.put(after);
        code.put(&result());
        code.done()
    }

    /// A lane mask kept in lanes of a register only lane writes and reads
    /// use comes back as each half held it; where others read the register
    /// the halves' words would show.
    #[test]
    fn keeps_masks_in_lanes() {
        assert_eq!(
            refused(&parked(&[vop1("v_mov_b32", 2, v(20))])),
            Some("lane masks taken as numbers")
        );
        for threads in [64, 128] {
            check(&parked(&[]), threads, 0, &|thread| {
                if thread < 20 { 7 } else { 0 }
            });
        }
    }

    /// Code keeping `EXEC`'s words, saved where threads below 20 run, in
    /// two lanes of `v20` before a loop of three rounds, each taking them
    /// back after their scalars hold a number.
    fn parked_loop() -> Vec<u32> {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(0)),
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
        ]);
        code.put(&vop3("v_writelane_b32", 20, [4, inline(0), 0], 0));
        code.put(&vop3("v_writelane_b32", 20, [5, inline(1), 0], 0));
        code.put(&[sop1("s_mov_b32", 8, inline(3))]);
        code.label(1);
        code.put(&[
            sop1("s_mov_b64", 4, inline(0)),
            vop2("v_add_nc_u32", 1, inline(7), 1),
        ]);
        code.put(&vop3("v_readlane_b32", 4, [v(20), inline(0), 0], 0));
        code.put(&vop3("v_readlane_b32", 5, [v(20), inline(1), 0], 0));
        code.put(&[
            sop2("s_sub_u32", 8, 8, inline(1)),
            sopc("s_cmp_lg_u32", 8, inline(0)),
        ]);
        code.branch("s_cbranch_scc1", 1);
        code.put(&[sop2("s_or_b64", EXEC, EXEC, 4)]);
        code.put(&result());
        code.done()
    }

    /// Code ending an if on threads below 20 by `EXEC` kept in two lanes
    /// of `v20` where the if starts and taken back at its end, its scalars
    /// holding a number between.
    fn parked_if() -> Vec<u32> {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(0)),
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
        ]);
        code.branch("s_cbranch_execz", 1);
        code.put(&vop3("v_writelane_b32", 20, [4, inline(0), 0], 0));
        code.put(&vop3("v_writelane_b32", 20, [5, inline(1), 0], 0));
        code.put(&[
            sop1("s_mov_b64", 4, inline(0)),
            vop1("v_mov_b32", 1, inline(7)),
        ]);
        code.put(&vop3("v_readlane_b32", 4, [v(20), inline(0), 0], 0));
        code.put(&vop3("v_readlane_b32", 5, [v(20), inline(1), 0], 0));
        code.label(1);
        code.put(&[sop2("s_or_b64", EXEC, EXEC, 4)]);
        code.put(&result());
        code.done()
    }

    /// A lane mask kept in lanes comes back in a loop, where the lanes were
    /// surely written, and at the end of an if a half may skip, where its
    /// scalars hold what they held where the if started.
    #[test]
    fn keeps_masks_in_lanes_through_loops_and_ifs() {
        for threads in [64, 128] {
            check(&parked_loop(), threads, 0, &|thread| {
                if thread < 20 { 21 } else { 0 }
            });
            check(&parked_if(), threads, 0, &|thread| {
                if thread < 20 { 7 } else { 0 }
            });
        }
    }

    /// A scalar kept in a lane where a half may skip, read after the if,
    /// would come back old in that half: the halves take the if tied.
    #[test]
    fn ties_ifs_where_kept_scalars_change() {
        let mut code = Code::default();
        code.put(&[offset(), sop1("s_mov_b32", 8, inline(5))]);
        code.put(&vop3("v_writelane_b32", 20, [8, inline(3), 0], 0));
        code.put(&[
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
        ]);
        code.branch("s_cbranch_execz", 1);
        code.put(&[sop1("s_mov_b32", 8, LITERAL), 77]);
        code.put(&vop3("v_writelane_b32", 20, [8, inline(3), 0], 0));
        code.label(1);
        code.put(&[sop2("s_or_b64", EXEC, EXEC, 4)]);
        code.put(&vop3("v_readlane_b32", 9, [v(20), inline(3), 0], 0));
        code.put(&[vop1("v_mov_b32", 1, 9)]);
        code.put(&result());
        assert_eq!(
            planned(&code.done(), false).map(|plan| plan.trades),
            Ok(vec![(24, Trade::Branch(126))])
        );
    }

    /// A scalar kept in a lane where a half may skip comes back where the
    /// half runs.
    #[test]
    fn keeps_scalars_in_lanes_where_a_half_skips() {
        let mut code = Code::default();
        code.put(&[
            offset(),
            vop1("v_mov_b32", 1, inline(0)),
            vopc("v_cmp_gt_u32", inline(20), 0),
            sop1("s_and_saveexec_b64", 4, VCC),
        ]);
        code.branch("s_cbranch_execz", 1);
        code.put(&[sop1("s_mov_b32", 8, LITERAL), 77]);
        code.put(&vop3("v_writelane_b32", 20, [8, inline(3), 0], 0));
        code.put(&[sop1("s_mov_b32", 8, inline(0))]);
        code.put(&vop3("v_readlane_b32", 9, [v(20), inline(3), 0], 0));
        code.put(&[vop2("v_add_nc_u32", 1, 9, 1)]);
        code.label(1);
        code.put(&[sop2("s_or_b64", EXEC, EXEC, 4)]);
        code.put(&result());
        check(&code.done(), 128, 0, &|thread| {
            if thread < 20 { 77 } else { 0 }
        });
    }

    /// An image instruction taking a 128-bit descriptor reads its four
    /// registers only: a lane mask in the four after them stays one, where
    /// a 256-bit descriptor would read it as a number.
    #[test]
    fn reads_only_the_registers_of_short_image_descriptors() {
        let words = |short: bool| {
            let mut code = Code::default();
            code.put(&[
                vopc("v_cmp_gt_u32", inline(20), 0),
                sop1("s_mov_b64", 12, VCC),
                0xF000_0F08 | u32::from(short) << 15,
                0x0002_0200,
                sop1("s_mov_b64", EXEC, 12),
            ]);
            code.done()
        };
        assert_eq!(planned(&words(true), true).err(), None);
        assert_eq!(
            planned(&words(false), true).err(),
            Some("lane masks taken as numbers")
        );
    }

    /// A half with no lanes in a region that parks the saved `EXEC` in the
    /// lanes of a register and takes it back keeps its lanes off: the
    /// region needs no tie, where a restore not known zero would.
    #[test]
    fn follows_zeros_parked_in_lanes_through_skipped_regions() {
        let words = |kept: bool| {
            let mut code = Code::default();
            code.put(&[
                vopc("v_cmp_gt_u32", inline(20), 0),
                sop1("s_and_saveexec_b64", 2, VCC),
            ]);
            code.branch("s_cbranch_execz", 1);
            code.put(&[sop1("s_mov_b64", 4, EXEC)]);
            code.put(&vop3("v_writelane_b32", 10, [4, inline(0), 0], 0));
            code.put(&vop3("v_writelane_b32", 10, [5, inline(1), 0], 0));
            code.put(&[sop1("s_mov_b64", 4, inline(-1))]);
            if kept {
                code.put(&vop3("v_readlane_b32", 4, [v(10), inline(0), 0], 0));
                code.put(&vop3("v_readlane_b32", 5, [v(10), inline(1), 0], 0));
            }
            code.put(&[sop1("s_mov_b64", EXEC, 4), vop1("v_mov_b32", 1, inline(1))]);
            code.label(1);
            code.put(&[sop1("s_mov_b64", EXEC, 2)]);
            code.done()
        };
        let tied = |kept: bool| {
            planned(&words(kept), true)
                .unwrap()
                .trades
                .iter()
                .any(|&(_, trade)| matches!(trade, Trade::Branch(_)))
        };
        assert!(!tied(true));
        assert!(tied(false));
    }
}
