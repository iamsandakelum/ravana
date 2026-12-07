//! How a compute program's value changes across a quad of four lanes,
//! worked out where the program makes it of thread ids and values alike in
//! every lane. A thread id changes by a constant step from a quad's first
//! lane to the lane beside it and to the one below it wherever the group's
//! rows keep every quad in one row, or its two-lane rows keep each quad in
//! two. The step follows the value through sums and differences, products
//! and quotients with a value alike in every lane, shifts, multiply-adds,
//! conversions of 32-bit integers to floats, the legacy product and
//! multiply-add, which of finite factors are the plain ones, and choices by
//! a condition alike in every lane; such a value changes by the same step in
//! every quad, so a sample's gradient needs no lane read. Alike in every
//! lane are constants, the group's id, first-lane reads, constant buffer
//! rows, image sizes and functions of their arguments only, of values alike
//! in every lane. Anything else, a load, a phi, a product of two values that
//! change or a value of another width, has no step worked out.

use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Block, Cast, Module, Op, Predicate};
use crate::hash::FastMap;

/// The values looked at for one change at most.
const LOOKS: usize = 256;

/// How a value changes from a quad's first lane to another of its lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    /// Not at all: it is alike in every lane.
    Alike,
    /// By this value, of the value's own type.
    By(dxil::Value),
}

/// How `value` changes from the first lane of a quad of four to the lane
/// `step` past it, 1 beside and 2 below, in a group of `threads`, any change
/// made in `block`; none where it is not made as the module explains.
pub(super) fn quad_change(
    module: &mut Module,
    block: Block,
    value: dxil::Value,
    (step, threads): (u32, [u32; 3]),
) -> Option<Change> {
    Steps {
        module,
        block,
        step,
        threads,
        seen: FastMap::default(),
    }
    .change(value)
}

/// The walk working out one value's change, each value looked at once.
struct Steps<'m> {
    /// The module the value is in, where changes are made.
    module: &'m mut Module,
    /// The block the changes are made in.
    block: Block,
    /// The lane past the quad's first one: 1 beside, 2 below.
    step: u32,
    /// The group's shape.
    threads: [u32; 3],
    /// The changes of the values looked at so far.
    seen: FastMap<dxil::Value, Option<Change>>,
}

impl Steps<'_> {
    /// How `value` changes: a constant not at all; else as its instruction
    /// makes it, a change by a step kept only for a 32-bit integer or a
    /// float; none past [`LOOKS`] values.
    fn change(&mut self, value: dxil::Value) -> Option<Change> {
        if let dxil::Value::Constant(_) = value {
            return Some(Change::Alike);
        }
        if let Some(&known) = self.seen.get(&value) {
            return known;
        }
        if self.seen.len() >= LOOKS {
            return None;
        }
        self.seen.insert(value, None);
        let made = self
            .made(value)
            .filter(|&change| change == Change::Alike || self.stepped(value));
        self.seen.insert(value, made);
        made
    }

    /// Whether `value` is a 32-bit integer or a float, whose change by a
    /// step is exact.
    fn stepped(&mut self, value: dxil::Value) -> bool {
        let ty = self.module.type_of(value);
        ty == self.module.float() || ty == self.module.int(32)
    }

    /// How the instruction making `value` makes it change.
    fn made(&mut self, value: dxil::Value) -> Option<Change> {
        let op = self.module.op_of(value)?.clone();
        match op {
            Op::Binary(binary, left, right) => {
                let changes = [self.change(left)?, self.change(right)?];
                self.combined(binary, [left, right], changes)
            }
            Op::Cast(cast, inner) => match self.change(inner)? {
                Change::Alike => Some(Change::Alike),
                Change::By(by) if matches!(cast, Cast::UiToFp | Cast::SiToFp) => {
                    let to = self.module.type_of(value);
                    Some(Change::By(self.converted(by, to)))
                }
                Change::By(_) => None,
            },
            Op::Compare(_, left, right) => self.alike(&[left, right]),
            Op::Select(condition, if_true, if_false) => self.chosen(condition, if_true, if_false),
            Op::Extract(aggregate, _) => self.alike(&[aggregate]),
            Op::Call(function, arguments) => self.called(function, &arguments),
            _ => None,
        }
    }

    /// Alike in every lane where every one of `values` is.
    fn alike(&mut self, values: &[dxil::Value]) -> Option<Change> {
        for &value in values {
            if self.change(value)? != Change::Alike {
                return None;
            }
        }
        Some(Change::Alike)
    }

    /// How `binary` of `operands`, changing by `changes`, changes.
    fn combined(
        &mut self,
        binary: Binary,
        operands: [dxil::Value; 2],
        changes: [Change; 2],
    ) -> Option<Change> {
        match binary {
            _ if changes == [Change::Alike; 2] => Some(Change::Alike),
            Binary::Add | Binary::FAdd | Binary::Sub | Binary::FSub => {
                Some(self.summed(binary, changes))
            }
            Binary::Mul | Binary::FMul | Binary::Shl | Binary::FDiv => {
                self.scaled(binary, operands, changes)
            }
            _ => None,
        }
    }

    /// How the sum or difference `binary` of values changing by `changes`
    /// changes: by the sum or difference of the changes.
    fn summed(&mut self, binary: Binary, changes: [Change; 2]) -> Change {
        let by = match changes {
            [Change::Alike, Change::Alike] => return Change::Alike,
            [Change::Alike, Change::By(by)] if matches!(binary, Binary::Sub | Binary::FSub) => {
                let zero = self.zero_of(by);
                self.arithmetic(binary, zero, by)
            }
            [Change::By(by), Change::Alike] | [Change::Alike, Change::By(by)] => by,
            [Change::By(first), Change::By(second)] => self.arithmetic(binary, first, second),
        };
        Change::By(by)
    }

    /// How the product, quotient or left shift `binary` of `operands`,
    /// changing by `changes`, changes: by the change times, over or shifted
    /// by the other operand, alike in every lane; a product's either way
    /// round. None where both change, or a divisor or shift does.
    fn scaled(
        &mut self,
        binary: Binary,
        [left, right]: [dxil::Value; 2],
        changes: [Change; 2],
    ) -> Option<Change> {
        let by = match changes {
            [Change::Alike, Change::Alike] => return Some(Change::Alike),
            [Change::By(by), Change::Alike] => self.arithmetic(binary, by, right),
            [Change::Alike, Change::By(by)] if matches!(binary, Binary::Mul | Binary::FMul) => {
                self.arithmetic(binary, left, by)
            }
            _ => return None,
        };
        Some(Change::By(by))
    }

    /// `binary` of `left` and `right`, worked out here where both are float
    /// constants or one factor is 1.
    fn arithmetic(&mut self, binary: Binary, left: dxil::Value, right: dxil::Value) -> dxil::Value {
        let [first, second] = [left, right].map(|value| self.module.f32_value(value));
        if let (Some(first), Some(second)) = (first, second) {
            let worked = match binary {
                Binary::FAdd => Some(first + second),
                Binary::FSub => Some(first - second),
                Binary::FMul => Some(first * second),
                Binary::FDiv => Some(first / second),
                _ => None,
            };
            if let Some(worked) = worked {
                return self.module.f32(worked.to_bits());
            }
        }
        match binary {
            Binary::FMul if first == Some(1.0) => right,
            Binary::FMul | Binary::FDiv if second == Some(1.0) => left,
            _ => self.module.binary(self.block, binary, left, right),
        }
    }

    /// The float of type `to` the 32-bit integer step `by` is, a constant
    /// where `by` is one.
    fn converted(&mut self, by: dxil::Value, to: dxil::Type) -> dxil::Value {
        match self
            .module
            .int_value(by)
            .and_then(|whole| i32::try_from(whole).ok())
        {
            Some(whole) => self.module.f32(float_of(whole).to_bits()),
            None => self.module.cast(self.block, Cast::SiToFp, by, to),
        }
    }

    /// The zero of the type of `value`: 0.0 for a float, else 0.
    fn zero_of(&mut self, value: dxil::Value) -> dxil::Value {
        let ty = self.module.type_of(value);
        if ty == self.module.float() {
            self.module.f32(0)
        } else {
            self.module.i32(0)
        }
    }

    /// How the choice of `if_true` where `condition` holds, else `if_false`,
    /// changes: a legacy product's as its product; else, by a condition
    /// alike in every lane, by the same choice of the arms' changes.
    fn chosen(
        &mut self,
        condition: dxil::Value,
        if_true: dxil::Value,
        if_false: dxil::Value,
    ) -> Option<Change> {
        if legacy_product(self.module, condition, if_true, if_false) {
            return self.change(if_false);
        }
        if self.change(condition)? != Change::Alike {
            return None;
        }
        let arms = [self.change(if_true)?, self.change(if_false)?];
        if arms == [Change::Alike; 2] {
            return Some(Change::Alike);
        }
        let zero = self.zero_of(if_true);
        let [first, second] = arms.map(|arm| match arm {
            Change::By(by) => by,
            Change::Alike => zero,
        });
        Some(Change::By(
            self.module.select(self.block, condition, first, second),
        ))
    }

    /// How the call of `function` with `arguments`, the operation's code
    /// first, changes: a thread id's or lane index's by its step; the
    /// group's id, a first-lane read and the lane count not at all; a
    /// multiply-add's as a product and a sum; a constant buffer row, an
    /// image size, a handle or any other function of its arguments only,
    /// of arguments alike in every lane, not at all. None for an input of
    /// another stage's.
    fn called(&mut self, function: dxil::Value, arguments: &[dxil::Value]) -> Option<Change> {
        let dxil::Value::Function(at) = function else {
            return None;
        };
        let pure = self.module.functions.get(at as usize)?.attributes == dxil::Attributes::ReadNone;
        let (&code, operands) = arguments.split_first()?;
        let code = self.module.int_value(code)?;
        if INPUTS.into_iter().any(|input| input as i64 == code) {
            return None;
        }
        let operation = KNOWN
            .into_iter()
            .find(|&operation| operation as i64 == code);
        match operation {
            Some(Operation::ThreadId | Operation::ThreadIdInGroup) => {
                let axis = self.module.int_value(*operands.first()?)?;
                let by = id_step(self.threads, u32::try_from(axis).ok()?, self.step)?;
                Some(self.id(by))
            }
            Some(Operation::FlattenedThreadIdInGroup | Operation::WaveGetLaneIndex) => {
                Some(self.id(self.step))
            }
            Some(
                Operation::GroupId | Operation::WaveReadLaneFirst | Operation::WaveGetLaneCount,
            ) => Some(Change::Alike),
            Some(Operation::FMad) => self.multiply_add(operands),
            _ if pure || operation.is_some() => self.alike(operands),
            _ => None,
        }
    }

    /// The change of a thread id by `by`: alike where it is 0.
    fn id(&mut self, by: u32) -> Change {
        if by == 0 {
            Change::Alike
        } else {
            Change::By(self.module.i32(by))
        }
    }

    /// How `a × b + c` of `operands` changes: as the product, then the sum;
    /// a legacy multiply-add's as that of its factors before the legacy
    /// test took them as 0.
    fn multiply_add(&mut self, operands: &[dxil::Value]) -> Option<Change> {
        let &[left, right, added] = operands else {
            return None;
        };
        let [left, right] = legacy_factors(self.module, left, right).unwrap_or([left, right]);
        let factors = [self.change(left)?, self.change(right)?];
        let product = self.scaled(Binary::FMul, [left, right], factors)?;
        let sum = self.change(added)?;
        Some(self.summed(Binary::FAdd, [product, sum]))
    }
}

/// The float the 32-bit integer `whole` converts to, rounded to the
/// nearest as the host's conversion rounds it.
#[expect(clippy::cast_precision_loss, reason = "an integer step to a float")]
fn float_of(whole: i32) -> f32 {
    whole as f32
}

/// The operations a call's change is known for: the thread ids, lane
/// index, group id, first-lane read, lane count and multiply-add, then those
/// alike where their arguments are, though they read.
const KNOWN: [Operation; 13] = [
    Operation::ThreadId,
    Operation::ThreadIdInGroup,
    Operation::FlattenedThreadIdInGroup,
    Operation::WaveGetLaneIndex,
    Operation::GroupId,
    Operation::WaveReadLaneFirst,
    Operation::WaveGetLaneCount,
    Operation::FMad,
    Operation::CBufferLoadLegacy,
    Operation::GetDimensions,
    Operation::CreateHandleFromBinding,
    Operation::CreateHandleFromHeap,
    Operation::AnnotateHandle,
];

/// The inputs of other stages, functions of the lane their arguments do
/// not name.
const INPUTS: [Operation; 4] = [
    Operation::LoadInput,
    Operation::Coverage,
    Operation::PrimitiveId,
    Operation::AttributeAtVertex,
];

/// Whether the choice of `if_true` where `condition` holds, else
/// `if_false`, is a legacy product: the float 0 where a factor of the
/// product `if_false` is 0, else the product, tested as [`legacy_test`]
/// takes it.
fn legacy_product(
    module: &Module,
    condition: dxil::Value,
    if_true: dxil::Value,
    if_false: dxil::Value,
) -> bool {
    let Some(&Op::Binary(Binary::FMul, left, right)) = module.op_of(if_false) else {
        return false;
    };
    module.f32_value(if_true) == Some(0.0) && legacy_test(module, condition, [left, right])
}

/// The factors of a legacy multiply-add whose operands `left` and `right`
/// are each the float 0 where one condition holds, else a factor, the
/// condition testing those factors as a legacy product's does; none for
/// operands not so made.
fn legacy_factors(
    module: &Module,
    left: dxil::Value,
    right: dxil::Value,
) -> Option<[dxil::Value; 2]> {
    let Some(&Op::Select(condition, zero, first)) = module.op_of(left) else {
        return None;
    };
    let Some(&Op::Select(other, also_zero, second)) = module.op_of(right) else {
        return None;
    };
    let zeros = [zero, also_zero]
        .into_iter()
        .all(|value| module.f32_value(value) == Some(0.0));
    (condition == other && zeros && legacy_test(module, condition, [first, second]))
        .then_some([first, second])
}

/// Whether `condition` holds where a factor of `factors` is 0, as a legacy
/// product tests it: by a factor or the lesser of their magnitudes compared
/// with 0, or by either of two such tests of the factors.
fn legacy_test(module: &Module, condition: dxil::Value, [left, right]: [dxil::Value; 2]) -> bool {
    let factor = |tested: dxil::Value| tested == left || tested == right;
    let least = |tested: dxil::Value| {
        least_magnitude(module, tested)
            .is_some_and(|pair| pair == [left, right] || pair == [right, left])
    };
    match module.op_of(condition) {
        Some(&Op::Binary(Binary::Or, first, second)) => [first, second]
            .into_iter()
            .all(|test| zero_test(module, test).is_some_and(factor)),
        _ => zero_test(module, condition).is_some_and(|tested| factor(tested) || least(tested)),
    }
}

/// The value `test` compares equal to the float 0, where it is such a
/// comparison.
fn zero_test(module: &Module, test: dxil::Value) -> Option<dxil::Value> {
    match module.op_of(test) {
        Some(&Op::Compare(Predicate::Oeq, tested, zero)) if module.f32_value(zero) == Some(0.0) => {
            Some(tested)
        }
        _ => None,
    }
}

/// The two floats whose magnitudes' minimum `value` is, where it is the
/// host's minimum of two magnitudes.
fn least_magnitude(module: &Module, value: dxil::Value) -> Option<[dxil::Value; 2]> {
    let &[first, second] = operands_of(module, value, Operation::FMin)? else {
        return None;
    };
    let magnitude = |of: dxil::Value| match operands_of(module, of, Operation::FAbs)? {
        &[inner] => Some(inner),
        _ => None,
    };
    Some([magnitude(first)?, magnitude(second)?])
}

/// The operands after the code of `value`, where it is a call of the
/// operation `operation`.
fn operands_of(
    module: &Module,
    value: dxil::Value,
    operation: Operation,
) -> Option<&[dxil::Value]> {
    let Op::Call(_, arguments) = module.op_of(value)? else {
        return None;
    };
    let (&code, operands) = arguments.split_first()?;
    (module.int_value(code)? == operation as i64).then_some(operands)
}

/// How thread id component `axis` changes from a quad's first lane to the
/// lane `step` past it in a group of `threads`: the lanes of a quad are
/// four flat ids from a multiple of four, so in rows of a multiple of four
/// the step is along x; in rows of two, beside along x and below along y,
/// rows paired; in rows of one, along y, in columns of a multiple of four.
/// None for any other shape.
fn id_step([x, y, _]: [u32; 3], axis: u32, step: u32) -> Option<u32> {
    let along = |wanted: u32| if axis == wanted { step } else { 0 };
    if x % 4 == 0 {
        return Some(along(0));
    }
    match (x, step) {
        (2, 1) if y % 2 == 0 => Some(along(0)),
        (2, 2) if y % 2 == 0 => Some(u32::from(axis == 1)),
        (1, _) if y % 4 == 0 => Some(along(1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, id_step, quad_change};
    use crate::dxil::op::Operation;
    use crate::dxil::{Binary, Block, Cast, Module, Op, Predicate, Value};

    /// A module with, in its block, thread id component `axis` and the
    /// float that id is plus a half.
    fn screen(axis: u32) -> (Module, Block, Value, Value) {
        let mut module = Module::default();
        let block = module.block();
        let int = module.int(32);
        let float = module.float();
        let id = module.operation(Operation::ThreadIdInGroup, int, int, &[int]);
        let component = module.i32(axis);
        let thread = module.call_operation(block, id, Operation::ThreadIdInGroup, &[component]);
        let wide = module.cast(block, Cast::UiToFp, thread, float);
        let half = module.f32(0.5_f32.to_bits());
        let centre = module.binary(block, Binary::FAdd, wide, half);
        (module, block, thread, centre)
    }

    /// The float constant a change is by, where it is by one.
    fn float_step(module: &Module, change: Option<Change>) -> Option<f32> {
        match change? {
            Change::By(by) => module.f32_value(by),
            Change::Alike => None,
        }
    }

    /// Thread ids step along x in rows of a multiple of four, beside along x
    /// and below along y in rows of two, along y in rows of one; and not in
    /// rows of three.
    #[test]
    fn thread_ids_step_by_the_group_shape() {
        assert_eq!(id_step([8, 8, 1], 0, 2), Some(2));
        assert_eq!(id_step([8, 8, 1], 1, 2), Some(0));
        assert_eq!(id_step([2, 16, 1], 0, 1), Some(1));
        assert_eq!(id_step([2, 16, 1], 0, 2), Some(0));
        assert_eq!(id_step([2, 16, 1], 1, 2), Some(1));
        assert_eq!(id_step([1, 64, 1], 1, 1), Some(1));
        assert_eq!(id_step([3, 4, 1], 0, 1), None);
    }

    /// A screen pass's coordinate, the thread's x plus a half, times an
    /// eighth, through a legacy product, changes by an eighth to the lane
    /// beside and by a quarter to the lane below in rows of 32, and so does
    /// the same through a multiply-add and a legacy multiply-add, its
    /// factors 0 where either is; one made of a phi has no step.
    #[test]
    fn a_screen_coordinate_steps_by_its_scale() {
        let (mut module, block, _, centre) = screen(0);
        let float = module.float();
        let eighth = module.f32(0.125_f32.to_bits());
        let product = module.binary(block, Binary::FMul, centre, eighth);
        let zero = module.f32(0);
        let test = module.compare(block, Predicate::Oeq, centre, zero);
        let legacy = module.select(block, test, zero, product);
        let fused = module.operation(Operation::FMad, float, float, &[float; 3]);
        let added = module.call_operation(block, fused, Operation::FMad, &[centre, eighth, zero]);
        let tests =
            [centre, eighth].map(|factor| module.compare(block, Predicate::Oeq, factor, zero));
        let either = module.binary(block, Binary::Or, tests[0], tests[1]);
        let factors = [centre, eighth].map(|factor| module.select(block, either, zero, factor));
        let legacy_added = module.call_operation(
            block,
            fused,
            Operation::FMad,
            &[factors[0], factors[1], zero],
        );
        for coordinate in [legacy, added, legacy_added] {
            for (step, wanted) in [(1, 0.125), (2, 0.25)] {
                let change = quad_change(&mut module, block, coordinate, (step, [32, 1, 1]));
                assert_eq!(float_step(&module, change), Some(wanted), "step {step}");
            }
        }
        let joined = module.phi(block, float);
        let scaled = module.binary(block, Binary::FMul, joined, eighth);
        assert_eq!(
            quad_change(&mut module, block, scaled, (1, [32, 1, 1])),
            None
        );
    }

    /// A choice of 0 or a product by a test of something other than the
    /// product's factors is no legacy product and has no step, nor has a
    /// multiply-add of factors so chosen; a choice by a condition alike in
    /// every lane changes as the arm it chooses.
    #[test]
    fn choices_step_only_as_they_choose() {
        let (mut module, block, thread, centre) = screen(0);
        let int = module.int(32);
        let float = module.float();
        let eighth = module.f32(0.125_f32.to_bits());
        let product = module.binary(block, Binary::FMul, centre, eighth);
        let zero = module.f32(0);
        let four = module.i32(4);
        let early = module.compare(block, Predicate::ULt, thread, four);
        let cut = module.select(block, early, zero, product);
        assert_eq!(quad_change(&mut module, block, cut, (1, [32, 1, 1])), None);
        let fused = module.operation(Operation::FMad, float, float, &[float; 3]);
        let factors = [centre, eighth].map(|factor| module.select(block, early, zero, factor));
        let added = module.call_operation(
            block,
            fused,
            Operation::FMad,
            &[factors[0], factors[1], zero],
        );
        assert_eq!(
            quad_change(&mut module, block, added, (1, [32, 1, 1])),
            None
        );
        let group = module.operation(Operation::GroupId, int, int, &[int]);
        let axis = module.i32(0);
        let first = module.call_operation(block, group, Operation::GroupId, &[axis]);
        let even = module.compare(block, Predicate::Eq, first, axis);
        let chosen = module.select(block, even, product, zero);
        let change = quad_change(&mut module, block, chosen, (1, [32, 1, 1]));
        let Some(Change::By(by)) = change else {
            panic!("no step: {change:?}");
        };
        assert!(matches!(module.op_of(by), Some(Op::Select(..))));
    }

    /// A value made of itself again and again, each sum looked at once,
    /// steps by the sum of its steps; a thread's y is alike in a quad of a
    /// row of 32.
    #[test]
    fn shared_values_are_looked_at_once() {
        let (mut module, block, thread, _) = screen(0);
        let mut doubled = thread;
        for _ in 0..30 {
            doubled = module.binary(block, Binary::Add, doubled, doubled);
        }
        let change = quad_change(&mut module, block, doubled, (1, [32, 1, 1]));
        let Some(Change::By(by)) = change else {
            panic!("no step: {change:?}");
        };
        assert_eq!(module.int_value(by), Some(1 << 30));
        let (mut module, block, row, _) = screen(1);
        assert_eq!(
            quad_change(&mut module, block, row, (2, [32, 1, 1])),
            Some(Change::Alike)
        );
    }
}
