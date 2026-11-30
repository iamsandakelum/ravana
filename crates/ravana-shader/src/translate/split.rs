//! Whether a wave of 64 can run as two PC waves of 32, one for each half,
//! with the console's results.
//!
//! Each PC wave runs the program for its half alone. Its lane masks keep
//! the console's layout: its own word exact, the other zero in `EXEC` and
//! in the masks its lanes make. That gives the console's results when
//! nothing ties the halves together: no lane reads the other half, no mask
//! is taken as a number, no lane reads the data share where another may
//! have written since a barrier (the console's compiler drops barriers
//! when a group is one wave), and where a half with no lanes active skips
//! work the console still runs, at a branch on `EXEC` being zero, that work
//! keeps the half's lanes off, meets no barrier, and changes nothing the
//! half reads after it.

use super::cfg::{BasicBlock, Exit};
use super::zeros::{self, Zeros};
use crate::isa::{Encoding, Instruction, Op, TIED, Ty, bits, byte, half};

/// Scalar register fields, a bit each, the condition code in the place of
/// `NULL`, which holds nothing.
type Set = u128;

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
    /// Its word-wise form, when it has one.
    logic: Option<Logic>,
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
    /// Which source a word of the result equals where the other's is zero.
    keeps: Keeps,
}

/// Which source a word-wise result equals where the other's word is zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keeps {
    /// Either: `or` and `xor`.
    Either,
    /// The first: `andn2`.
    First,
    /// Neither.
    Neither,
}

impl Logic {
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
        match self.keeps {
            Keeps::Either => (a == base && zero(b)) || (b == base && zero(a)),
            Keeps::First => a == base && zero(b),
            Keeps::Neither => false,
        }
    }
}

/// How `instruction` uses the scalar registers, or why the halves cannot
/// run apart where it ties them together.
fn usage(instruction: &Instruction) -> Result<Use, &'static str> {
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
        Encoding::Mimg => numbers(
            span(u16::from(byte(second, 16, 5)) * 4, 8)
                | span(u16::from(byte(second, 21, 5)) * 4, 4),
        ),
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
        "v_readfirstlane_b32" => "reads of a wave's first lane",
        "ds_bpermute_b32" | "ds_permute_b32" => "lane permutes over a wave",
        "ds_append" | "ds_consume" | "ds_ordered_count" => "wave counters",
        "s_sendmsg" | "s_sendmsghalt" | "s_ttracedata" => "messages",
        "s_trap" | "s_call_b64" | "s_rfe_b64" | "s_swappc_b64" => "calls and traps",
        "buffer_gl0_inv" | "buffer_gl1_inv" | "s_dcache_inv" | "s_gl1_inv" | "s_dcache_wb" => {
            "cache invalidations"
        }
        "s_cbranch_vccz" | "s_cbranch_vccnz" => "branches on VCC",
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
    let keeps = match stem {
        "s_or" | "s_xor" => Keeps::Either,
        "s_andn2" => Keeps::First,
        "s_and" | "s_orn2" | "s_nand" | "s_nor" | "s_xnor" | "s_cselect" => Keeps::Neither,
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
    Use {
        others: reads | tested(op),
        pairs,
        writes,
        clobbers: writes,
        logic: Some(Logic {
            destination,
            sources: [a, b],
            words,
            keeps,
        }),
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
        return Use {
            others: reads | EXEC,
            pairs: bit(a) | bit(EXEC_LO.into()),
            writes,
            clobbers: writes,
            made: (destination != SCC).then_some(destination),
            ..Use::default()
        };
    }
    let conditional = name.starts_with("s_cmov");
    let logic = matches!(
        name.trim_end_matches("_b32").trim_end_matches("_b64"),
        "s_mov" | "s_not" | "s_wqm" | "s_cmov"
    );
    if !logic {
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
    let (writes, sources, old) = if conditional {
        (condition(op), [a, destination.into()], target)
    } else {
        (target | condition(op), [a, ZERO], 0)
    };
    Use {
        others: reads | old | tested(op),
        pairs: if words == 2 { bit(a) } else { 0 },
        writes,
        clobbers: writes | target,
        logic: Some(Logic {
            destination,
            sources,
            words,
            keeps: Keeps::Neither,
        }),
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
                    keeps: Keeps::Neither,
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
    let size = op
        .uses
        .iter()
        .find(|ty| ty.encoded())
        .map_or(1, |ty| ty.dwords(true));
    let sdwa = field == 249;
    let mut numbers = match field {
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
    let writes = made.map_or(0, |pair| span(pair.into(), 2))
        | if op.defs.first() == Some(&Ty::Exec) {
            EXEC
        } else {
            0
        };
    Use {
        numbers,
        others,
        pairs,
        writes,
        clobbers: writes,
        made,
        ..Use::default()
    }
}

/// A long vector instruction's use: scalar sources by number, or as masks
/// where they are, and the scalars or masks it writes.
fn long(instruction: &Instruction, op: &Op) -> Use {
    let [word, second, ..] = instruction.words;
    let count = op
        .uses
        .iter()
        .filter(|ty| ty.encoded())
        .count()
        .saturating_sub(usize::from(TIED.contains(&op.name)));
    let mut found = Use::default();
    for (index, ty) in (0_u32..).zip(op.uses.iter().filter(|ty| ty.encoded()).take(count)) {
        let field = half(second, 9 * index, 9);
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
    found.writes = found.made.map_or(0, |pair| span(pair.into(), 2));
    if op.defs.first() == Some(&Ty::Exec) {
        found.writes |= EXEC;
    }
    if op.name == "v_readlane_b32" {
        found.writes |= span(destination.into(), 1);
    }
    found.clobbers = found.writes;
    found
}

/// What the scalar registers may hold at a point, as the halves see them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Tags {
    /// The registers that may hold a lane mask's low word.
    low: Set,
    /// The registers that may hold a lane mask's high word.
    high: Set,
    /// What the condition code may hold.
    test: Test,
}

/// What the condition code may hold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Test {
    /// A number both halves hold alike.
    #[default]
    Number,
    /// Whether `EXEC` is not zero.
    Exec,
    /// Something else of lane masks.
    Masks,
}

impl Tags {
    /// Where a program starts: `EXEC` a mask, nothing else.
    const START: Self = Self {
        low: 1 << EXEC_LO,
        high: 1 << (EXEC_LO + 1),
        test: Test::Number,
    };

    /// What either `self` or `other` may hold.
    fn join(self, other: Self) -> Self {
        Self {
            low: self.low | other.low,
            high: self.high | other.high,
            test: if self.test == other.test {
                self.test
            } else {
                Test::Masks
            },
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
}

/// The tags after `instruction`, used as `found` says, `tags` before it; or
/// why it ties the halves together.
fn tag(instruction: &Instruction, found: &Use, tags: Tags) -> Result<Tags, &'static str> {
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
    let mut next = Tags {
        low: tags.low & !found.writes,
        high: tags.high & !found.writes,
        test: tags.test,
    };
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
        if sets {
            next.test = if logic.destination == EXEC_LO && logic.words == 2 {
                Test::Exec
            } else if tagged {
                Test::Masks
            } else {
                Test::Number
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
        next = next.with(pair, true, false).with(pair + 1, false, true);
    }
    if found.writes & EXEC != 0 {
        if !sets && next.test == Test::Exec {
            next.test = Test::Masks;
        }
        next = next
            .with(EXEC_LO.into(), true, false)
            .with(u16::from(EXEC_LO) + 1, false, true);
    }
    Ok(next)
}

/// The tags where each block starts, `None` where nothing comes; or why
/// the halves cannot run apart.
fn entry_tags(
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    uses: &[Use],
) -> Result<Vec<Option<Tags>>, &'static str> {
    let mut entries: Vec<Option<Tags>> = vec![None; blocks.len()];
    if let Some(first) = entries.first_mut() {
        *first = Some(Tags::START);
    }
    let mut pending = vec![0_usize];
    while let Some(at) = pending.pop() {
        let (Some(block), Some(Some(mut tags))) = (blocks.get(at), entries.get(at).copied()) else {
            continue;
        };
        for index in block.start..block.end {
            tags = tag(&instructions[index], &uses[index], tags)?;
        }
        for next in block.successors() {
            let merged = entries[next].map_or(tags, |known| known.join(tags));
            if entries[next] != Some(merged) {
                entries[next] = Some(merged);
                pending.push(next);
            }
        }
    }
    Ok(entries)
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

/// Refuses data share reads that may follow a write by another lane with
/// no barrier between.
fn shared_memory(instructions: &[Instruction], blocks: &[BasicBlock]) -> Result<(), &'static str> {
    let mut written: Vec<Option<bool>> = vec![None; blocks.len()];
    if let Some(first) = written.first_mut() {
        *first = Some(false);
    }
    let mut pending = vec![0_usize];
    while let Some(at) = pending.pop() {
        let (Some(block), Some(Some(mut dirty))) = (blocks.get(at), written.get(at).copied())
        else {
            continue;
        };
        for instruction in &instructions[block.start..block.end] {
            let name = instruction.name();
            let shared = instruction.encoding == Encoding::Ds
                && !matches!(name, "ds_swizzle_b32" | "ds_nop");
            let reads = shared && (name.starts_with("ds_read") || name.contains("_rtn"));
            let loads = matches!(instruction.encoding, Encoding::Mubuf)
                && bits(instruction.words[0], 16, 1) != 0;
            if name == "s_barrier" {
                dirty = false;
            } else if reads && dirty {
                return Err("data share reads after writes with no barrier");
            } else if (shared && !name.starts_with("ds_read")) || loads {
                dirty = true;
            }
        }
        for next in block.successors() {
            let merged = written[next].map_or(dirty, |known| known || dirty);
            if written[next] != Some(merged) {
                written[next] = Some(merged);
                pending.push(next);
            }
        }
    }
    Ok(())
}

/// The blocks `branch` goes to where `EXEC` is not zero, then where it is,
/// the condition code holding `test`; `None` for a branch both halves take
/// alike.
fn divergence(
    branch: &Instruction,
    test: Test,
    taken: usize,
    fall: usize,
) -> Result<Option<(usize, usize)>, &'static str> {
    Ok(match (branch.name(), test) {
        ("s_cbranch_execz", _) | ("s_cbranch_scc0", Test::Exec) => Some((fall, taken)),
        ("s_cbranch_execnz", _) | ("s_cbranch_scc1", Test::Exec) => Some((taken, fall)),
        ("s_cbranch_scc0" | "s_cbranch_scc1", Test::Number) => None,
        _ => return Err("branches on lane masks other than EXEC"),
    })
}

/// A branch where a half with no lanes active may skip what the console
/// runs: from `nonzero` until `zero`, which the half goes to.
#[derive(Debug, Clone, Copy)]
struct Skip {
    /// The block the console goes to.
    nonzero: usize,
    /// The block the half goes to, and the console after the region.
    zero: usize,
    /// The field of the half's word of `EXEC`.
    own: u8,
    /// The registers known zero at the branch.
    known: Zeros,
    /// The registers the half reads after the region, as it reads them.
    needed: Set,
}

/// The blocks reached from `start` without going through `stop`.
fn region(blocks: &[BasicBlock], start: usize, stop: usize) -> Vec<bool> {
    let mut inside = vec![false; blocks.len()];
    let mut pending = vec![start];
    while let Some(at) = pending.pop() {
        if at == stop || inside[at] {
            continue;
        }
        inside[at] = true;
        pending.extend(blocks[at].successors());
    }
    inside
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

/// Refuses a region a half may skip unless the console, running it with
/// the half's lanes inactive, changes nothing the half sees.
fn skipped(
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    uses: &[Use],
    skip: Skip,
) -> Result<(), &'static str> {
    let inside = region(blocks, skip.nonzero, skip.zero);
    for (block, _) in blocks.iter().zip(&inside).filter(|&(_, &inside)| inside) {
        if block.exit == Exit::End {
            return Err("programs ending where a half may skip");
        }
        if block
            .successors()
            .iter()
            .any(|&next| !inside[next] && next != skip.zero)
        {
            return Err("regions a half may skip left elsewhere");
        }
        let blocking = instructions[block.start..block.end]
            .iter()
            .any(|instruction| {
                matches!(
                    instruction.name(),
                    "s_barrier"
                        | "v_writelane_b32"
                        | "s_setreg_b32"
                        | "s_setreg_imm32_b32"
                        | "s_round_mode"
                        | "s_denorm_mode"
                )
            });
        if blocking {
            return Err("barriers, lane writes and modes where a half may skip");
        }
    }
    let entry = skip.known | 1 << skip.own;
    let mut states: Vec<Option<(Zeros, Set)>> = vec![None; blocks.len()];
    states[skip.nonzero] = Some((entry, Set::MAX));
    let mut pending = vec![skip.nonzero];
    while let Some(at) = pending.pop() {
        let Some((mut known, mut kept)) = states[at] else {
            continue;
        };
        let block = &blocks[at];
        for index in block.start..block.end {
            let after = zeros::scalars_after(&instructions[index], known);
            kept = keep(&uses[index], known, after, entry, kept);
            known = after;
            if !has(known, skip.own.into()) {
                return Err("regions a half may skip that turn its lanes on");
            }
        }
        for next in block.successors() {
            if next == skip.zero {
                if skip.needed & !kept != 0 {
                    return Err("regions a half may skip that change what it reads after");
                }
                continue;
            }
            let merged =
                states[next].map_or((known, kept), |(zeros, same)| (zeros & known, same & kept));
            if states[next] != Some(merged) {
                states[next] = Some(merged);
                pending.push(next);
            }
        }
    }
    Ok(())
}

/// Why a wave of 64 running `instructions`, in `blocks`, cannot run as two
/// PC waves of 32, one for each half; `None` when it can.
pub(super) fn refusal(instructions: &[Instruction], blocks: &[BasicBlock]) -> Option<&'static str> {
    check(instructions, blocks).err()
}

/// Checks that a wave of 64 running `instructions` can run as two PC
/// waves of 32.
fn check(instructions: &[Instruction], blocks: &[BasicBlock]) -> Result<(), &'static str> {
    let uses = instructions
        .iter()
        .map(usage)
        .collect::<Result<Vec<_>, _>>()?;
    let tags = entry_tags(instructions, blocks, &uses)?;
    shared_memory(instructions, blocks)?;
    let live = liveness(blocks, &uses);
    let zeros = zeros::known_zeros(instructions, blocks, 0).entries;
    for (index, block) in blocks.iter().enumerate() {
        let (Exit::Branch { taken, fall }, Some(mut state)) = (block.exit, tags[index]) else {
            continue;
        };
        let mut known = zeros[index];
        for at in block.start..block.end {
            state = tag(&instructions[at], &uses[at], state)?;
            known = zeros::scalars_after(&instructions[at], known);
        }
        let branch = &instructions[block.end - 1];
        let Some((nonzero, zero)) = divergence(branch, state.test, taken, fall)? else {
            continue;
        };
        if nonzero == zero {
            continue;
        }
        let after = tags[zero].unwrap_or_default();
        for own in [EXEC_LO, EXEC_LO + 1] {
            let other = if own == EXEC_LO {
                after.high & !after.low
            } else {
                after.low & !after.high
            };
            let skip = Skip {
                nonzero,
                zero,
                own,
                known,
                needed: live[zero] & !other & !EXEC,
            };
            skipped(instructions, blocks, &uses, skip)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use ravana_d3d::Gpu;

    use super::refusal;
    use crate::isa;
    use crate::signature::Signatures;
    use crate::translate::cfg;
    use crate::translate::run::{
        BASE, LITERAL, compute, dispatch, ds, global, inline, sop1, sop2, sopp, v, vop1, vop2,
        vop3, vopc,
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

    /// Why `words` cannot run as two PC waves of 32 per wave of 64.
    fn refused(words: &[u32]) -> Option<&'static str> {
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let instructions = isa::decode(&code).unwrap();
        refusal(&instructions, &cfg::blocks(&instructions))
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
        assert_eq!(folded.threads, [threads / 2, 1, 1], "folded");
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let memory = vec![0; threads as usize];
        for (translation, form) in [(&split, "split"), (&folded, "folded")] {
            let found = dispatch(&mut gpu, translation, 1, &[BASE, 0], &memory, &[], &[]);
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

    /// The programs above run split; what ties a wave's halves together
    /// keeps it on one PC wave.
    #[test]
    fn keeps_waves_whole_where_halves_meet() {
        assert_eq!(refused(&branches(&[], &seven())), None);
        assert_eq!(refused(&looping()), None);
        let mut shared = Code::default();
        shared.put(&[offset()]);
        shared.put(&ds("ds_write_b32", 3, [0, 0], 0, 0));
        shared.put(&[sopp("s_waitcnt", 0)]);
        shared.put(&ds("ds_read_b32", 5, [0, 0], 1, 0));
        assert_eq!(
            refused(&shared.done()),
            Some("data share reads after writes with no barrier")
        );
        let read = branches(&[], &[]);
        let mut counted = looping();
        let end = counted.len() - 1;
        counted.insert(end, vop2("v_add_nc_u32", 1, 8, 1));
        for words in [read, counted] {
            assert_eq!(
                refused(&words),
                Some("regions a half may skip that change what it reads after")
            );
        }
        let barrier = branches(&[sopp("s_barrier", 0)], &seven());
        assert_eq!(
            refused(&barrier),
            Some("barriers, lane writes and modes where a half may skip")
        );
        let lit = branches(&[sop1("s_mov_b64", EXEC, inline(-1))], &seven());
        assert_eq!(
            refused(&lit),
            Some("regions a half may skip that turn its lanes on")
        );
        let counting = [sop1("s_bcnt1_i32_b64", 2, EXEC), sopp("s_endpgm", 0)];
        assert_eq!(refused(&counting), Some("lane masks taken as numbers"));
        let first = [vop1("v_readfirstlane_b32", 2, v(0)), sopp("s_endpgm", 0)];
        assert_eq!(refused(&first), Some("reads of a wave's first lane"));
    }
}
