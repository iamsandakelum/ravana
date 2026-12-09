//! Loops whose rounds the code states. A loop whose one closing edge is
//! taken on a 32-bit scalar compare of a counter with a constant, the
//! counter starting at one constant from every way in and stepped by a
//! constant each round, ends after the rounds those constants give, in
//! every lane alike, as every lane that reaches a scalar instruction runs
//! it. Such a loop needs no round counter, which is for a loop whose end
//! its data decides, and one stating more rounds than the stage's limit
//! runs them all, as the console does. A program ruled so states a loop's
//! rounds by a test of such a counter outside its closing branch, which
//! selects every lane into the lanes that leave once it holds.

use super::operand::inline;
use crate::dxil::Predicate;
use crate::front::ir::{Def, Exit, Op, Program, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field};

/// The programs whose loops end on a count of their own outside the
/// loop's closing branch, by the console offset of the compare that
/// ends them: the fog march of the fourth classified scattering gather,
/// 7c1419b5888b6d38, whose lanes all leave after the march's
/// 10,000th pass, as 0x3114 compares the pass count s77, stepped by 1
/// at 0x30f4 from 0 at 0x960, with 9999 and 0x3118 selects EXEC by it
/// into the lanes that leave at 0x3124.
const ENDED_ON_COUNT: [(u64, u32); 1] = [(0x7C14_19B5_888B_6D38, 0x3114)];

/// The most rounds followed: a loop stating more keeps its counter.
const MOST_ROUNDS: u32 = 1 << 20;

/// The copies and steps followed back from a value.
const DEPTH: usize = 64;

/// A scalar compare of a value with a constant.
#[derive(Debug, Clone, Copy)]
struct Test {
    /// The relation, signed or not.
    predicate: Predicate,
    /// The value compared.
    value: Value,
    /// The constant.
    bound: u32,
}

impl Test {
    /// Whether `value` meets the relation with the constant.
    fn meets(self, value: u32) -> bool {
        let bound = self.bound;
        let [signed, limit] = [value, bound].map(u32::cast_signed);
        match self.predicate {
            Predicate::Eq => value == bound,
            Predicate::Ne => value != bound,
            Predicate::UGt => value > bound,
            Predicate::UGe => value >= bound,
            Predicate::ULt => value < bound,
            Predicate::ULe => value <= bound,
            Predicate::SGt => signed > limit,
            Predicate::SGe => signed >= limit,
            Predicate::SLt => signed < limit,
            Predicate::SLe => signed <= limit,
            _ => false,
        }
    }
}

/// The rounds the loop headed by `header` makes each time it is entered,
/// where the code states them: its one closing edge, from `closer`, taken
/// on an `s_cbranch_scc0` or `s_cbranch_scc1` of a 32-bit scalar compare
/// of a value with a constant, the value a join of `header` plus a
/// constant, the join one constant from every other edge a lane comes by,
/// as `entered` says of the edge's block, and itself plus a constant other
/// than 0 from `closer`; none for any other loop, or one stating more than
/// 2^20 rounds. `defs` says what defines each value of `ir`.
pub(super) fn stated_rounds(
    ir: &Program,
    defs: &[Def],
    header: usize,
    closer: usize,
    entered: impl Fn(usize) -> bool,
) -> Option<u32> {
    let Exit::Branch { taken, not_taken } = ir.blocks.get(closer)?.exit else {
        return None;
    };
    if (taken == header) == (not_taken == header) {
        return None;
    }
    let branch = ir.blocks[closer].ops.last()?;
    let on_set = match branch.machine.name() {
        "s_cbranch_scc1" => true,
        "s_cbranch_scc0" => false,
        _ => return None,
    };
    let stays = on_set == (taken == header);
    let test = scalar_test(ir, defs, branch.read(Register::SCC)?)?;
    rounds_of(ir, defs, test, (header, closer), entered, stays)
}

/// The rounds the loop headed by `header` makes at most where the
/// program of short key `key` is ruled to end it on a count of its own:
/// the instruction at the ruled offset a 32-bit scalar compare of a
/// value with a constant, the value a join of `header` plus a constant,
/// the join one constant from every other edge a lane comes by, as
/// `entered` says of the edge's block, and itself plus a constant other
/// than 0 from `closer`, and the next instruction an `s_cselect_b32` of
/// EXEC's low dword or 0 by it, which puts every lane among those that
/// leave once it holds; the rounds until it holds. None for any other
/// loop or program, or one stating more than 2^20 rounds.
pub(super) fn counted_out(
    key: u64,
    ir: &Program,
    defs: &[Def],
    (header, closer): (usize, usize),
    entered: impl Fn(usize) -> bool,
) -> Option<u32> {
    let &(_, at) = ENDED_ON_COUNT.iter().find(|&&(ruled, _)| ruled == key)?;
    let ops = ir.blocks.iter().find_map(|body| {
        let index = body.ops.iter().position(|op| op.machine.offset == at)?;
        body.ops.get(index..index + 2)
    })?;
    let [compare, select] = ops else {
        return None;
    };
    if !selects_exec(select) {
        return None;
    }
    let test = compare_test(ir, defs, compare)?;
    rounds_of(ir, defs, test, (header, closer), entered, false)
}

/// Whether `op` is an `s_cselect_b32` of EXEC's low dword where the SCC
/// is set and 0 where it is clear.
fn selects_exec(op: &Op) -> bool {
    op.machine.name() == "s_cselect_b32"
        && op.fields.sources[0]
            == Some(Field::Scalar {
                code: EXEC,
                dwords: 1,
            })
        && matches!(op.fields.sources[1], Some(Field::Inline(code)) if inline(code) == Some(0))
}

/// The rounds the loop headed by `header`, closed from `closer`, makes
/// while `test` holds as `stays` says of its counter: the value `test`
/// reads a join of `header` plus a constant, the join one constant from
/// every other edge a lane comes by, as `entered` says of the edge's
/// block, and itself plus a constant other than 0 from `closer`; none for
/// another counter, or past 2^20 rounds.
fn rounds_of(
    ir: &Program,
    defs: &[Def],
    test: Test,
    (header, closer): (usize, usize),
    entered: impl Fn(usize) -> bool,
    stays: bool,
) -> Option<u32> {
    let (join, ahead) = offset(ir, defs, test.value);
    let Some(Def::Phi { block, index }) = defs.get(join.0 as usize).copied() else {
        return None;
    };
    let body = &ir.blocks[header];
    let phi = body.phis.get(index).filter(|_| block == header)?;
    let (mut start, mut step) = (None, None);
    for (&from, &argument) in body.predecessors.iter().zip(&phi.arguments) {
        if from == closer {
            let (back, by) = offset(ir, defs, argument);
            if back != join || by == 0 {
                return None;
            }
            step = Some(by);
        } else if entered(from) {
            let entering = moved_constant(ir, defs, argument)?;
            if start.is_some_and(|known| known != entering) {
                return None;
            }
            start = Some(entering);
        }
    }
    let (mut counter, step) = (start?, step?);
    for rounds in 1..=MOST_ROUNDS {
        if test.meets(counter.wrapping_add(ahead)) != stays {
            return Some(rounds);
        }
        counter = counter.wrapping_add(step);
    }
    None
}

/// The instruction of `ir` that writes `value`, as `defs` says.
fn writer<'a>(ir: &'a Program, defs: &[Def], value: Value) -> Option<&'a Op> {
    let Some(Def::Op { site, .. }) = defs.get(value.0 as usize).copied() else {
        return None;
    };
    ir.blocks.get(site.block)?.ops.get(site.op)
}

/// The value the scalar source `index` of `op` reads, where it reads one
/// dword.
fn scalar_read(op: &Op, index: usize) -> Option<Value> {
    match op.fields.sources.get(index).copied().flatten()? {
        Field::Scalar { code, dwords: 1 } => op.read(Register::scalar(u16::from(code))),
        _ => None,
    }
}

/// The constant the source `index` of `op` gives: an inline constant, the
/// literal, or a register a move of a constant wrote.
fn source_constant(ir: &Program, defs: &[Def], op: &Op, index: usize) -> Option<u32> {
    match op.fields.sources.get(index).copied().flatten()? {
        Field::Inline(code) => inline(code),
        Field::Literal(literal) => Some(literal),
        Field::Scalar { dwords: 1, .. } => moved_constant(ir, defs, scalar_read(op, index)?),
        _ => None,
    }
}

/// The 16-bit immediate of `op`, widened by its sign where `signed`.
fn widened_immediate(op: &Op, signed: bool) -> u32 {
    let immediate = op.fields.immediate;
    if signed {
        i32::from(immediate.cast_signed()).cast_unsigned()
    } else {
        u32::from(immediate)
    }
}

/// The 32-bit scalar compare of a register with a constant that writes
/// the SCC `scc`.
fn scalar_test(ir: &Program, defs: &[Def], scc: Value) -> Option<Test> {
    compare_test(ir, defs, writer(ir, defs, scc)?)
}

/// The test `op` makes, where it is a 32-bit scalar compare of a register
/// with a constant.
fn compare_test(ir: &Program, defs: &[Def], op: &Op) -> Option<Test> {
    let name = op.machine.name();
    let (sixteen, rest) = match name.strip_prefix("s_cmpk_") {
        Some(rest) => (true, rest),
        None => (false, name.strip_prefix("s_cmp_")?),
    };
    let (relation, kind) = rest.split_once('_')?;
    let signed = match kind {
        "i32" => true,
        "u32" => false,
        _ => return None,
    };
    let predicate = match (relation, signed) {
        ("eq", _) => Predicate::Eq,
        ("lg", _) => Predicate::Ne,
        ("gt", true) => Predicate::SGt,
        ("gt", false) => Predicate::UGt,
        ("ge", true) => Predicate::SGe,
        ("ge", false) => Predicate::UGe,
        ("lt", true) => Predicate::SLt,
        ("lt", false) => Predicate::ULt,
        ("le", true) => Predicate::SLe,
        ("le", false) => Predicate::ULe,
        _ => return None,
    };
    let value = scalar_read(op, 0)?;
    let bound = if sixteen {
        widened_immediate(op, signed)
    } else {
        source_constant(ir, defs, op, 1)?
    };
    Some(Test {
        predicate,
        value,
        bound,
    })
}

/// The value one scalar instruction `op` copies, or steps by a constant,
/// and the step: a move of a register, an add or subtract of a constant,
/// or an add of a 16-bit immediate to the register it writes.
fn step_of(ir: &Program, defs: &[Def], op: &Op) -> Option<(Value, u32)> {
    match op.machine.name() {
        "s_mov_b32" => Some((scalar_read(op, 0)?, 0)),
        "s_add_i32" | "s_add_u32" => [(0, 1), (1, 0)].into_iter().find_map(|(read, step)| {
            Some((scalar_read(op, read)?, source_constant(ir, defs, op, step)?))
        }),
        "s_sub_i32" | "s_sub_u32" => Some((
            scalar_read(op, 0)?,
            source_constant(ir, defs, op, 1)?.wrapping_neg(),
        )),
        "s_addk_i32" => {
            let Some(Field::Scalar { code, dwords: 1 }) = op.fields.destination else {
                return None;
            };
            let from = op.read(Register::scalar(u16::from(code)))?;
            Some((from, widened_immediate(op, true)))
        }
        _ => None,
    }
}

/// `value` as another value plus a constant, through scalar copies and
/// steps by constants.
fn offset(ir: &Program, defs: &[Def], value: Value) -> (Value, u32) {
    let (mut value, mut by) = (value, 0_u32);
    for _ in 0..DEPTH {
        let Some((from, step)) = writer(ir, defs, value).and_then(|op| step_of(ir, defs, op))
        else {
            break;
        };
        by = by.wrapping_add(step);
        value = from;
    }
    (value, by)
}

/// The constant `value` is, where a scalar move of a constant writes it,
/// through scalar copies.
fn moved_constant(ir: &Program, defs: &[Def], value: Value) -> Option<u32> {
    let mut value = value;
    for _ in 0..DEPTH {
        let op = writer(ir, defs, value)?;
        match op.machine.name() {
            "s_movk_i32" => return Some(widened_immediate(op, true)),
            "s_mov_b32" => match op.fields.sources[0]? {
                Field::Inline(code) => return inline(code),
                Field::Literal(literal) => return Some(literal),
                Field::Scalar { dwords: 1, .. } => value = scalar_read(op, 0)?,
                _ => return None,
            },
            _ => return None,
        }
    }
    None
}
