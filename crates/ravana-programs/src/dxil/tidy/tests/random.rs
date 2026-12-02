//! Random structured programs do and write the same before and after
//! every set of passes. A program loads its registers from shared memory,
//! works on them in straight runs, branches and loops nested three deep,
//! and stores them back; half its instructions are appended as they are,
//! so folding has work to do, and the arms of its branches store what
//! every comparison of a recent pair of operands gives there, so a wrong
//! fact shows. A one-lane machine runs each program on several contents
//! of memory and records every write, and a checker holds each tidied
//! module to what any module must be.

use std::mem;

use crate::dxil::live::Effect;
use crate::dxil::module::{Constant, Op, Terminator, TypeDef};
use crate::dxil::op::Operation;
use crate::dxil::tests::raw;
use crate::dxil::{Atomic, Binary, Block, Cast, Module, Passes, Predicate, Type, Value};
use crate::encode::Random;

/// How many programs are made.
const PROGRAMS: usize = 400;

/// How many contents of shared memory each program runs on.
const INPUTS: usize = 6;

/// The dwords of shared memory.
const SHARED: u32 = 64;

/// The dword the first register is stored to at the end.
const RESULTS: u32 = 32;

/// The constant table's dwords.
const TABLE: [u64; 8] = [3, 1, 4, 1, 5, 9, 2, 6];

/// How deep branches and loops nest.
const DEPTH: u32 = 3;

/// The most instructions one run carries out.
const STEPS: usize = 1_000_000;

/// Where an address keeps its global variable, one more than its index,
/// above the dword it names.
const GLOBAL_SHIFT: u32 = 40;

/// The sets of passes every program is tidied with.
const PASS_SETS: [Passes; 8] = [
    Passes::DEAD,
    Passes::FOLD,
    Passes::REUSE,
    Passes::FACTS,
    Passes::LOADS,
    Passes::from_bits(Passes::FOLD.bits() | Passes::FACTS.bits()),
    Passes::from_bits(Passes::DEAD.bits() | Passes::FOLD.bits() | Passes::REUSE.bits()),
    Passes::ALL,
];

/// The integer predicates in pairs, each the negation of the other.
const NEGATIONS: [(Predicate, Predicate); 5] = [
    (Predicate::Eq, Predicate::Ne),
    (Predicate::UGt, Predicate::ULe),
    (Predicate::UGe, Predicate::ULt),
    (Predicate::SGt, Predicate::SLe),
    (Predicate::SGe, Predicate::SLt),
];

/// What a part of a program goes back to when it ends: the registers'
/// values and how many values of each kind were available.
struct Scope {
    /// The registers' values.
    registers: Vec<Value>,
    /// How many integers were available.
    ints: usize,
    /// How many conditions were available.
    conditions: usize,
    /// How many comparisons were available.
    compares: usize,
    /// How many instructions were available to make again.
    made: usize,
    /// How many addresses of shared memory were available.
    addresses: usize,
}

/// Makes a random structured program.
struct Maker<'a> {
    /// The numbers it draws.
    random: &'a mut Random,
    /// The program.
    module: Module,
    /// The block being filled.
    block: Block,
    /// `i32`.
    int: Type,
    /// `i1`.
    bit: Type,
    /// The memory the thread group shares.
    lds: Value,
    /// The constant table.
    table: Value,
    /// The function of the unsigned minimum.
    minimum: Value,
    /// The function of the first lane's value.
    first_lane: Value,
    /// The registers' values here.
    registers: Vec<Value>,
    /// The integers available here: made where they dominate the block
    /// being filled.
    ints: Vec<Value>,
    /// The conditions available here.
    conditions: Vec<Value>,
    /// The comparisons available here: predicate and operands.
    compares: Vec<(Predicate, Value, Value)>,
    /// The instructions without effect available here, to make again.
    made: Vec<(Type, Op)>,
    /// The addresses of shared memory available here.
    addresses: Vec<Value>,
}

impl Maker<'_> {
    /// A program of 2 to 6 registers.
    fn program(random: &mut Random) -> Module {
        let mut module = Module::new();
        let int = module.int(32);
        let bit = module.int(1);
        let shared = module.array(u64::from(SHARED), int);
        let lds = module.global("lds", shared, 3, None);
        let table_type = module.array(u64::try_from(TABLE.len()).unwrap(), int);
        let data = module.data(table_type, &TABLE);
        let table = module.global("table", table_type, 0, Some(data));
        module.entry("main");
        let minimum = module.operation(Operation::UMin, int, int, &[int, int]);
        let first_lane = module.operation(Operation::WaveReadLaneFirst, int, int, &[int]);
        let block = module.block();
        let mut maker = Maker {
            random,
            module,
            block,
            int,
            bit,
            lds,
            table,
            minimum,
            first_lane,
            registers: Vec::new(),
            ints: Vec::new(),
            conditions: Vec::new(),
            compares: Vec::new(),
            made: Vec::new(),
            addresses: Vec::new(),
        };
        for at in 0..2 + maker.random.below(5_u32) {
            let index = maker.module.i32(at);
            let address = maker.address(maker.lds, index);
            let value = maker.module.load(maker.block, address, false);
            maker.registers.push(value);
            maker.ints.push(value);
        }
        maker.region(0);
        for (at, value) in (RESULTS..).zip(maker.registers.clone()) {
            let index = maker.module.i32(at);
            let address = maker.address(maker.lds, index);
            maker.module.store(maker.block, address, value);
        }
        maker.module.ret(maker.block);
        maker.module
    }

    /// One to four parts at nesting `depth`: straight runs, and above the
    /// deepest level, branches and loops.
    fn region(&mut self, depth: u32) {
        let kinds = if depth < DEPTH { 4_u32 } else { 2 };
        for _ in 0..=self.random.below(4_u32) {
            match self.random.below(kinds) {
                2 => self.diamond(depth + 1),
                3 => self.looped(depth + 1),
                _ => self.straight(),
            }
        }
    }

    /// One to eight instructions.
    fn straight(&mut self) {
        for _ in 0..=self.random.below(8_u32) {
            self.instruction();
        }
    }

    /// One instruction of a kind drawn at random.
    fn instruction(&mut self) {
        match self.random.below(16_u32) {
            0..=2 => self.arithmetic(),
            3 => self.shift(),
            4 => self.division(),
            5 => self.comparison(),
            6 => self.related(),
            7 => self.logic(),
            8 => self.choice(),
            9 => self.widen(),
            10 => self.read_shared(),
            11 => self.write_shared(),
            12 => self.read_table(),
            13 => self.call(),
            14 => self.remake(),
            _ => self.identity(),
        }
    }

    /// What `restore` goes back to.
    fn save(&self) -> Scope {
        Scope {
            registers: self.registers.clone(),
            ints: self.ints.len(),
            conditions: self.conditions.len(),
            compares: self.compares.len(),
            made: self.made.len(),
            addresses: self.addresses.len(),
        }
    }

    /// Goes back to `scope`: what was made since is not available.
    fn restore(&mut self, scope: &Scope) {
        self.registers.clone_from(&scope.registers);
        self.ints.truncate(scope.ints);
        self.conditions.truncate(scope.conditions);
        self.compares.truncate(scope.compares);
        self.made.truncate(scope.made);
        self.addresses.truncate(scope.addresses);
    }

    /// An integer available here, or now and then a constant.
    fn integer(&mut self) -> Value {
        if self.random.below(6_u32) == 0 {
            let constant = self.random.pick(&[0, 1, 2, 7, 0x8000_0000, u32::MAX]);
            self.module.i32(constant)
        } else {
            self.random.pick(&self.ints)
        }
    }

    /// A condition available here, a new comparison now and then.
    fn condition(&mut self) -> Value {
        if self.conditions.is_empty() || self.random.below(3_u32) == 0 {
            self.comparison();
        }
        recent(self.random, &self.conditions)
    }

    /// Makes `value` available, and half the time a register's value.
    fn assign(&mut self, value: Value) {
        self.ints.push(value);
        if self.random.below(2_u32) == 0 {
            let at = self.random.below(self.registers.len());
            self.registers[at] = value;
        }
    }

    /// Appends `op` giving `ty` to the block being filled: half the time
    /// as it is, else through the builder, which may fold it.
    fn emit(&mut self, ty: Type, op: Op) -> Value {
        let value = if self.random.below(2_u32) == 0 {
            raw(&mut self.module, self.block, ty, op)
        } else {
            match op {
                Op::Binary(kind, a, b) => self.module.binary(self.block, kind, a, b),
                Op::Compare(predicate, a, b) => self.module.compare(self.block, predicate, a, b),
                Op::Select(condition, a, b) => self.module.select(self.block, condition, a, b),
                Op::Cast(kind, value) => self.module.cast(self.block, kind, value, ty),
                other => raw(&mut self.module, self.block, ty, other),
            }
        };
        self.record(value);
        value
    }

    /// Keeps the instruction `value` to make again when it has no effect.
    fn record(&mut self, value: Value) {
        if let Value::Instruction(at) = value {
            let instruction = &self.module.instructions[at as usize];
            if self.module.effect(&instruction.op) == Effect::Pure {
                self.made.push((instruction.ty, instruction.op.clone()));
            }
        }
    }

    /// The address of dword `index` of the array `global`.
    fn address(&mut self, global: Value, index: Value) -> Value {
        let zero = self.module.i32(0);
        self.module.element(self.block, global, &[zero, index])
    }

    /// The index of a dword below `length`, a power of two: a constant, or
    /// an integer's low bits.
    fn index(&mut self, length: u32) -> Value {
        if self.random.below(2_u32) == 0 {
            let index = self.random.below(length);
            self.module.i32(index)
        } else {
            let low = self.module.i32(length - 1);
            let source = self.integer();
            self.emit(self.int, Op::Binary(Binary::And, source, low))
        }
    }

    /// Integer arithmetic or logic on two integers.
    fn arithmetic(&mut self) {
        let kind = self.random.pick(&[
            Binary::Add,
            Binary::Sub,
            Binary::Mul,
            Binary::And,
            Binary::Or,
            Binary::Xor,
        ]);
        let (a, b) = (self.integer(), self.integer());
        let value = self.emit(self.int, Op::Binary(kind, a, b));
        self.assign(value);
    }

    /// A shift by a constant below 32 or by an integer's low five bits.
    fn shift(&mut self) {
        let kind = self.random.pick(&[Binary::Shl, Binary::LShr, Binary::AShr]);
        let amount = self.index(32);
        let value = self.integer();
        let shifted = self.emit(self.int, Op::Binary(kind, value, amount));
        self.assign(shifted);
    }

    /// An unsigned quotient or remainder by a constant from 1 to 7.
    fn division(&mut self) {
        let kind = self.random.pick(&[Binary::UDiv, Binary::URem]);
        let divisor = 1 + self.random.below(7_u32);
        let divisor = self.module.i32(divisor);
        let value = self.integer();
        let result = self.emit(self.int, Op::Binary(kind, value, divisor));
        self.assign(result);
    }

    /// An integer predicate.
    fn predicate(&mut self) -> Predicate {
        let (holds, fails) = self.random.pick(&NEGATIONS);
        if self.random.below(2_u32) == 0 {
            holds
        } else {
            fails
        }
    }

    /// A comparison of two integers.
    fn comparison(&mut self) {
        let predicate = self.predicate();
        let (a, b) = (self.integer(), self.integer());
        let value = self.emit(self.bit, Op::Compare(predicate, a, b));
        self.compares.push((predicate, a, b));
        self.conditions.push(value);
    }

    /// A comparison of the operands of one available here, in its order
    /// or the other: by its predicate, its negation or any other.
    fn related(&mut self) {
        if self.compares.is_empty() {
            self.comparison();
        } else {
            let (predicate, a, b) = recent(self.random, &self.compares);
            let predicate = match self.random.below(4_u32) {
                0 => predicate,
                1 => negation(predicate),
                _ => self.predicate(),
            };
            let (a, b) = if self.random.below(2_u32) == 0 {
                (a, b)
            } else {
                (b, a)
            };
            let value = raw(
                &mut self.module,
                self.block,
                self.bit,
                Op::Compare(predicate, a, b),
            );
            self.conditions.push(value);
        }
    }

    /// The outcomes of every integer predicate on the operands of a
    /// comparison available here, packed into a dword and stored: what
    /// the conditions known where it runs must agree with.
    fn probe(&mut self) {
        if self.compares.is_empty() {
            self.comparison();
        }
        let (_, a, b) = recent(self.random, &self.compares);
        let predicates = NEGATIONS.iter().flat_map(|&(holds, fails)| [holds, fails]);
        let mut packed = self.module.i32(0);
        for (at, predicate) in (0..).zip(predicates) {
            let holds = raw(
                &mut self.module,
                self.block,
                self.bit,
                Op::Compare(predicate, a, b),
            );
            let widened = self.emit(self.int, Op::Cast(Cast::ZExt, holds));
            let amount = self.module.i32(at);
            let shifted = self.emit(self.int, Op::Binary(Binary::Shl, widened, amount));
            packed = self.emit(self.int, Op::Binary(Binary::Or, packed, shifted));
        }
        let address = self.shared_address();
        self.module.store(self.block, address, packed);
    }

    /// Both or either of two conditions, or the negation of one.
    fn logic(&mut self) {
        let (a, b) = (self.condition(), self.condition());
        let op = match self.random.below(3_u32) {
            0 => Op::Binary(Binary::And, a, b),
            1 => Op::Binary(Binary::Or, a, b),
            _ => Op::Binary(Binary::Xor, a, self.module.bool(true)),
        };
        let value = self.emit(self.bit, op);
        self.conditions.push(value);
    }

    /// A choice between two integers by a condition available here.
    fn choice(&mut self) {
        let condition = self.condition();
        let (a, b) = (self.integer(), self.integer());
        let value = self.emit(self.int, Op::Select(condition, a, b));
        self.assign(value);
    }

    /// A condition widened to an integer.
    fn widen(&mut self) {
        let condition = self.condition();
        let value = self.emit(self.int, Op::Cast(Cast::ZExt, condition));
        self.assign(value);
    }

    /// The address of a dword of shared memory: one available here half
    /// the time, else a new one.
    fn shared_address(&mut self) -> Value {
        if !self.addresses.is_empty() && self.random.below(2_u32) == 0 {
            return self.random.pick(&self.addresses);
        }
        let index = self.index(SHARED);
        let address = self.address(self.lds, index);
        self.addresses.push(address);
        address
    }

    /// One or two reads of a dword of shared memory.
    fn read_shared(&mut self) {
        let address = self.shared_address();
        for _ in 0..=self.random.below(2_u32) {
            let value = self.module.load(self.block, address, false);
            self.assign(value);
        }
    }

    /// A store to a dword of shared memory, or an atomic addition to one.
    fn write_shared(&mut self) {
        let address = self.shared_address();
        let value = self.integer();
        if self.random.below(2_u32) == 0 {
            self.module.store(self.block, address, value);
        } else {
            let old = self.module.atomic(self.block, Atomic::Add, address, value);
            self.assign(old);
        }
    }

    /// A read of the constant table.
    fn read_table(&mut self) {
        let index = self.index(u32::try_from(TABLE.len()).unwrap());
        let address = self.address(self.table, index);
        let value = self.emit(self.int, Op::Load(address, false));
        self.assign(value);
    }

    /// The unsigned minimum of two integers or the first lane's value of
    /// one, called once or twice.
    fn call(&mut self) {
        let (function, operation, arguments) = if self.random.below(2_u32) == 0 {
            let arguments = vec![self.integer(), self.integer()];
            (self.minimum, Operation::UMin, arguments)
        } else {
            let arguments = vec![self.integer()];
            (self.first_lane, Operation::WaveReadLaneFirst, arguments)
        };
        for _ in 0..=self.random.below(2_u32) {
            let value = self
                .module
                .call_operation(self.block, function, operation, &arguments);
            self.record(value);
            self.assign(value);
        }
    }

    /// An instruction without effect available here made again as it
    /// is, or half the time with the operands of a comparison or of
    /// arithmetic defined for all operands the other way round.
    fn remake(&mut self) {
        if self.made.is_empty() {
            self.arithmetic();
        } else {
            let at = self.random.below(self.made.len());
            let (ty, mut op) = self.made[at].clone();
            if self.random.below(2_u32) == 0
                && let Op::Binary(
                    Binary::Add
                    | Binary::Sub
                    | Binary::Mul
                    | Binary::And
                    | Binary::Or
                    | Binary::Xor,
                    a,
                    b,
                )
                | Op::Compare(_, a, b) = &mut op
            {
                mem::swap(a, b);
            }
            let value = raw(&mut self.module, self.block, ty, op);
            if ty == self.bit {
                self.conditions.push(value);
            } else if ty == self.int {
                self.assign(value);
            }
        }
    }

    /// An identity of an integer, or arithmetic on two constants, as it
    /// is: what folding takes away.
    fn identity(&mut self) {
        let value = self.integer();
        let [zero, one, ones] = [0, 1, u32::MAX].map(|constant| self.module.i32(constant));
        let op = match self.random.below(9_u32) {
            0 => Op::Binary(Binary::Add, value, zero),
            1 => Op::Binary(Binary::Sub, value, zero),
            2 => Op::Binary(Binary::Mul, one, value),
            3 => Op::Binary(Binary::Or, value, value),
            4 => Op::Binary(Binary::And, ones, value),
            5 => Op::Binary(Binary::Xor, value, zero),
            6 => Op::Binary(Binary::LShr, value, zero),
            7 => Op::Binary(Binary::UDiv, value, one),
            _ => self.constant_arithmetic(),
        };
        let result = raw(&mut self.module, self.block, self.int, op);
        self.assign(result);
    }

    /// Arithmetic on two constants, a shift by less than 32 and a division
    /// by 1 to 7.
    fn constant_arithmetic(&mut self) -> Op {
        let kind = self.random.pick(&[
            Binary::Add,
            Binary::Sub,
            Binary::Mul,
            Binary::And,
            Binary::Or,
            Binary::Xor,
            Binary::Shl,
            Binary::LShr,
            Binary::AShr,
            Binary::UDiv,
            Binary::URem,
        ]);
        let first = self.random.pick(&[0, 1, 5, 0x8000_0000, u32::MAX]);
        let second = match kind {
            Binary::Shl | Binary::LShr | Binary::AShr => self.random.below(32_u32),
            Binary::UDiv | Binary::URem => 1 + self.random.below(7_u32),
            _ => self.random.pick(&[0, 3, 0xFFFF, u32::MAX]),
        };
        Op::Binary(kind, self.module.i32(first), self.module.i32(second))
    }

    /// A branch to one arm and the join, or to two arms that meet at the
    /// join, on a new comparison, a new combination of conditions or a
    /// condition available here; each arm starts with a probe half the
    /// time.
    fn diamond(&mut self, depth: u32) {
        let condition = match self.random.below(3_u32) {
            0 => {
                self.comparison();
                *self.conditions.last().unwrap()
            }
            1 => {
                self.logic();
                *self.conditions.last().unwrap()
            }
            _ => self.condition(),
        };
        let start = self.block;
        let scope = self.save();
        let join = self.module.block();
        let mut targets = Vec::new();
        let mut ends = Vec::new();
        for _ in 0..=self.random.below(2_u32) {
            let arm = self.module.block();
            targets.push(arm);
            self.block = arm;
            if self.random.below(2_u32) == 0 {
                self.probe();
            }
            self.region(depth);
            self.module.jump(self.block, join);
            ends.push((self.block, self.registers.clone()));
            self.restore(&scope);
        }
        if targets.len() == 1 {
            targets.push(join);
            ends.push((start, scope.registers.clone()));
        }
        if self.random.below(2_u32) == 0 {
            targets.reverse();
        }
        self.module.branch(start, condition, targets[0], targets[1]);
        self.block = join;
        self.meet(&ends);
    }

    /// Gives each register its value at the join: the arms' value where
    /// they agree, now and then through a phi of that one value, else a
    /// phi, now and then with a twin listing the values in another order;
    /// and sometimes adds a phi of constants.
    fn meet(&mut self, ends: &[(Block, Vec<Value>)]) {
        for at in 0..self.registers.len() {
            let incoming: Vec<(Value, Block)> = ends
                .iter()
                .map(|(block, registers)| (registers[at], *block))
                .collect();
            let agreed = incoming.iter().all(|&(value, _)| value == incoming[0].0);
            if agreed && self.random.below(4_u32) != 0 {
                self.registers[at] = incoming[0].0;
                continue;
            }
            let phi = self.phi(&incoming);
            self.ints.push(phi);
            self.registers[at] = phi;
            if self.random.below(4_u32) == 0 {
                let reversed: Vec<(Value, Block)> = incoming.iter().rev().copied().collect();
                let twin = self.phi(&reversed);
                self.assign(twin);
            }
        }
        if self.random.below(4_u32) == 0 {
            let constants: Vec<(Value, Block)> = ends
                .iter()
                .map(|&(block, _)| {
                    let constant = self.random.below(4_u32);
                    (self.module.i32(constant), block)
                })
                .collect();
            let phi = self.phi(&constants);
            self.assign(phi);
        }
    }

    /// A phi at the start of the block being filled taking `incoming`.
    fn phi(&mut self, incoming: &[(Value, Block)]) -> Value {
        let phi = self.module.phi(self.block, self.int);
        for &(value, from) in incoming {
            self.module.incoming(phi, value, from);
        }
        phi
    }

    /// A loop whose body runs 1 to 3 times, a counter and each register
    /// carried in phis of its header, and a latch that may change the
    /// registers on the way back; after it, the registers have their
    /// values at the exit's branch.
    fn looped(&mut self, depth: u32) {
        let preheader = self.block;
        let header = self.module.block();
        self.module.jump(preheader, header);
        let before = self.save();
        self.block = header;
        let counter = self.module.phi(header, self.int);
        let carried: Vec<Value> = (0..self.registers.len())
            .map(|_| self.module.phi(header, self.int))
            .collect();
        self.registers.clone_from(&carried);
        self.ints.push(counter);
        self.ints.extend(&carried);
        self.region(depth);
        let one = self.module.i32(1);
        let next = self.module.binary(self.block, Binary::Add, counter, one);
        let bound = 1 + self.random.below(3_u32);
        let bound = self.module.i32(bound);
        let again = self.module.compare(self.block, Predicate::ULt, next, bound);
        let latch = self.module.block();
        let exit = self.module.block();
        self.module.branch(self.block, again, latch, exit);
        self.ints.push(next);
        self.conditions.push(again);
        self.compares.push((Predicate::ULt, next, bound));
        let after = self.save();
        self.block = latch;
        if self.random.below(2_u32) == 0 {
            self.straight();
        }
        self.module.jump(latch, header);
        let zero = self.module.i32(0);
        self.module.incoming(counter, zero, preheader);
        self.module.incoming(counter, next, latch);
        for ((&phi, &start), &back) in carried.iter().zip(&before.registers).zip(&self.registers) {
            self.module.incoming(phi, start, preheader);
            self.module.incoming(phi, back, latch);
        }
        self.restore(&after);
        self.block = exit;
    }
}

/// One of `items`, half the time one of the last four.
fn recent<T: Copy>(random: &mut Random, items: &[T]) -> T {
    let start = if random.below(2_u32) == 0 {
        items.len().saturating_sub(4)
    } else {
        0
    };
    random.pick(&items[start..])
}

/// The integer predicate that holds exactly where `predicate` does not.
fn negation(predicate: Predicate) -> Predicate {
    NEGATIONS
        .iter()
        .find_map(|&(holds, fails)| {
            if predicate == holds {
                Some(fails)
            } else if predicate == fails {
                Some(holds)
            } else {
                None
            }
        })
        .unwrap()
}

/// `value` cut to its low `bits`.
const fn mask(value: u64, bits: u32) -> u64 {
    if bits >= 64 {
        value
    } else {
        value & ((1 << bits) - 1)
    }
}

/// `value`, an integer of 1 to 64 `bits`, as a signed number.
const fn signed(value: u64, bits: u32) -> i64 {
    let shift = 64 - bits;
    (value << shift).cast_signed() >> shift
}

/// `x op y` on integers of `bits`; why not where it has no value.
fn binary(op: Binary, x: u64, y: u64, bits: u32) -> Result<u64, String> {
    let width = u64::from(bits);
    let result = match op {
        Binary::Add => x.wrapping_add(y),
        Binary::Sub => x.wrapping_sub(y),
        Binary::Mul => x.wrapping_mul(y),
        Binary::And => x & y,
        Binary::Or => x | y,
        Binary::Xor => x ^ y,
        Binary::Shl if y < width => x << y,
        Binary::LShr if y < width => x >> y,
        Binary::AShr if y < width => (signed(x, bits) >> y).cast_unsigned(),
        Binary::UDiv if y != 0 => x / y,
        Binary::URem if y != 0 => x % y,
        _ => return Err(format!("{op:?} of {x:#x} and {y:#x}")),
    };
    Ok(mask(result, bits))
}

/// Runs a module on one lane.
struct Machine<'a> {
    /// The module.
    module: &'a Module,
    /// Each instruction's last value, none before it has one.
    values: Vec<Option<u64>>,
    /// The shared memory.
    memory: Vec<u32>,
    /// The writes so far: dword and value.
    written: Vec<(u32, u32)>,
    /// The instructions carried out so far.
    steps: usize,
}

impl Machine<'_> {
    /// The width in bits of the integer type `ty`, 64 for any other.
    fn width(&self, ty: Type) -> u32 {
        match self.module.definition(ty) {
            &TypeDef::Int(bits) => bits,
            _ => 64,
        }
    }

    /// The value `value` has now.
    fn value(&self, value: Value) -> Result<u64, String> {
        match value {
            Value::Instruction(at) => self.values[at as usize]
                .ok_or_else(|| format!("%{at} is read before it has a value")),
            Value::Constant(at) => match &self.module.constants[at as usize] {
                (ty, Constant::Int(number)) => Ok(mask(number.cast_unsigned(), self.width(*ty))),
                (_, Constant::Float(bits)) => Ok(*bits),
                (_, Constant::Null) => Ok(0),
                (_, other) => Err(format!("the constant {other:?} is read")),
            },
            Value::Global(at) => Ok(u64::from(at + 1) << GLOBAL_SHIFT),
            Value::Function(at) => Err(format!("function {at} is read as a value")),
        }
    }

    /// The global variable and the dword in it `pointer` addresses.
    fn place(&self, pointer: Value) -> Result<(usize, u32), String> {
        let address = self.value(pointer)?;
        let global = usize::try_from(address >> GLOBAL_SHIFT)
            .ok()
            .and_then(|global| global.checked_sub(1))
            .filter(|&global| global < self.module.globals.len());
        let dword = u32::try_from(mask(address, GLOBAL_SHIFT)).ok();
        global
            .zip(dword)
            .ok_or_else(|| format!("{address:#x} is not an address"))
    }

    /// The address of the element `indices` select from the array
    /// `pointer` addresses.
    fn element(&self, pointer: Value, indices: &[Value]) -> Result<u64, String> {
        let &[first, index] = indices else {
            return Err(format!("an element of {} indices", indices.len()));
        };
        let (global, start) = self.place(pointer)?;
        let index = self.value(index)?;
        let length = match self.module.definition(self.module.globals[global].ty) {
            &TypeDef::Array(length, _) => length,
            _ => 1,
        };
        if self.value(first)? != 0 || start != 0 || index >= length {
            return Err(format!("element {index} of {length}"));
        }
        Ok(self.value(pointer)? + index)
    }

    /// The dword `pointer` addresses.
    fn load(&self, pointer: Value) -> Result<u64, String> {
        let (global, dword) = self.place(pointer)?;
        let at = dword as usize;
        let global = &self.module.globals[global];
        let word = match global.initializer {
            None => self.memory.get(at).map(|&word| u64::from(word)),
            Some(Value::Constant(constant)) => match &self.module.constants[constant as usize].1 {
                Constant::Data(words) => words.get(at).copied(),
                _ => None,
            },
            Some(_) => None,
        };
        word.ok_or_else(|| format!("dword {dword} of {} cannot be read", global.name))
    }

    /// Writes `value` to the dword of shared memory `pointer` addresses.
    fn store(&mut self, pointer: Value, value: u64) -> Result<(), String> {
        let (global, dword) = self.place(pointer)?;
        let word = u32::try_from(value).map_err(|_| format!("{value:#x} is no dword"))?;
        let place = self
            .memory
            .get_mut(dword as usize)
            .filter(|_| self.module.globals[global].initializer.is_none())
            .ok_or_else(|| format!("dword {dword} of global {global} cannot be written"))?;
        *place = word;
        self.written.push((dword, word));
        Ok(())
    }

    /// Whether `a` and `b` meet the integer `predicate`.
    fn compare(&self, predicate: Predicate, a: Value, b: Value) -> Result<bool, String> {
        let bits = self.width(self.module.type_of(a));
        let (x, y) = (self.value(a)?, self.value(b)?);
        Ok(match predicate {
            Predicate::Eq => x == y,
            Predicate::Ne => x != y,
            Predicate::UGt => x > y,
            Predicate::UGe => x >= y,
            Predicate::ULt => x < y,
            Predicate::ULe => x <= y,
            Predicate::SGt => signed(x, bits) > signed(y, bits),
            Predicate::SGe => signed(x, bits) >= signed(y, bits),
            Predicate::SLt => signed(x, bits) < signed(y, bits),
            Predicate::SLe => signed(x, bits) <= signed(y, bits),
            _ => return Err(format!("{predicate:?} of integers")),
        })
    }

    /// `value` converted by `kind` to an integer of `bits`.
    fn cast(&self, kind: Cast, value: Value, bits: u32) -> Result<u64, String> {
        let word = self.value(value)?;
        match kind {
            Cast::ZExt | Cast::Trunc | Cast::Bitcast => Ok(mask(word, bits)),
            Cast::SExt => {
                let from = self.width(self.module.type_of(value));
                Ok(mask(signed(word, from).cast_unsigned(), bits))
            }
            _ => Err(format!("{kind:?} of {word:#x}")),
        }
    }

    /// What a call of `function` with `arguments` gives: the unsigned
    /// minimum, or the one lane's value.
    fn call(&self, function: Value, arguments: &[Value]) -> Result<u64, String> {
        let values = arguments
            .iter()
            .map(|&argument| self.value(argument))
            .collect::<Result<Vec<u64>, String>>()?;
        let minimum = u64::from(Operation::UMin as u32);
        let first_lane = u64::from(Operation::WaveReadLaneFirst as u32);
        match values[..] {
            [code, a, b] if code == minimum => Ok(a.min(b)),
            [code, value] if code == first_lane => Ok(value),
            _ => Err(format!("a call of {function:?} with {values:?}")),
        }
    }

    /// Carries out instruction `at`.
    fn step(&mut self, at: u32) -> Result<(), String> {
        self.steps += 1;
        if self.steps > STEPS {
            return Err(String::from("the run does not end"));
        }
        let module = self.module;
        let instruction = &module.instructions[at as usize];
        let bits = self.width(instruction.ty);
        let result = match instruction.op {
            Op::Binary(op, a, b) => Some(binary(op, self.value(a)?, self.value(b)?, bits)?),
            Op::Compare(predicate, a, b) => Some(u64::from(self.compare(predicate, a, b)?)),
            Op::Select(condition, a, b) => {
                let (yes, no) = (self.value(a)?, self.value(b)?);
                Some(if self.value(condition)? & 1 == 1 {
                    yes
                } else {
                    no
                })
            }
            Op::Cast(kind, value) => Some(self.cast(kind, value, bits)?),
            Op::Element(_, pointer, ref indices) => Some(self.element(pointer, indices)?),
            Op::Load(pointer, _) => Some(self.load(pointer)?),
            Op::Store(pointer, value) => {
                self.store(pointer, self.value(value)?)?;
                None
            }
            Op::Atomic(Atomic::Add, pointer, value) => {
                let old = self.load(pointer)?;
                self.store(pointer, mask(old + self.value(value)?, 32))?;
                Some(old)
            }
            Op::Call(function, ref arguments) => Some(self.call(function, arguments)?),
            ref other => return Err(format!("%{at} does {other:?}")),
        };
        self.values[at as usize] = result;
        Ok(())
    }

    /// Carries out `block`, come to from `previous`: its phis all at once,
    /// then the rest in order.
    fn enter(&mut self, block: usize, previous: usize) -> Result<(), String> {
        let module = self.module;
        let instructions = &module.blocks[block].instructions;
        let leading = instructions
            .iter()
            .take_while(|&&at| matches!(module.instructions[at as usize].op, Op::Phi(_)))
            .count();
        let mut chosen = Vec::with_capacity(leading);
        for &at in &instructions[..leading] {
            let &(value, _) = module
                .incoming_values(Value::Instruction(at))
                .iter()
                .find(|&&(_, from)| from.0 as usize == previous)
                .ok_or_else(|| format!("phi %{at} has nothing from block {previous}"))?;
            chosen.push((at, self.value(value)?));
        }
        for (at, value) in chosen {
            self.values[at as usize] = Some(value);
        }
        for &at in &instructions[leading..] {
            self.step(at)?;
        }
        Ok(())
    }
}

/// What `module` writes, run on one lane over shared memory holding
/// `memory` at the start: dword and value, in order; or why it cannot run.
fn run(module: &Module, memory: &[u32]) -> Result<Vec<(u32, u32)>, String> {
    let mut machine = Machine {
        module,
        values: vec![None; module.instructions.len()],
        memory: memory.to_vec(),
        written: Vec::new(),
        steps: 0,
    };
    let mut block = 0;
    let mut previous = usize::MAX;
    loop {
        machine.enter(block, previous)?;
        previous = block;
        block = match &module.blocks[block].terminator {
            Some(Terminator::Return) => return Ok(machine.written),
            Some(Terminator::Jump(to)) => to.0 as usize,
            Some(Terminator::Branch(condition, yes, no)) => {
                let taken = if machine.value(*condition)? & 1 == 1 {
                    yes
                } else {
                    no
                };
                taken.0 as usize
            }
            other => return Err(format!("block {block} ends with {other:?}")),
        };
    }
}

/// For each block, whether each block dominates it, over the blocks in
/// `order` coming from their `predecessors`.
fn dominators(order: &[usize], predecessors: &[Vec<usize>]) -> Vec<Vec<bool>> {
    let count = predecessors.len();
    let mut sets = vec![vec![true; count]; count];
    let mut changed = true;
    while changed {
        changed = false;
        for (position, &block) in order.iter().enumerate() {
            let mut set = vec![position > 0; count];
            for &from in &predecessors[block] {
                for (kept, &dominates) in set.iter_mut().zip(&sets[from]) {
                    *kept &= dominates;
                }
            }
            set[block] = true;
            if set != sets[block] {
                sets[block] = set;
                changed = true;
            }
        }
    }
    sets
}

/// Whether what any module must hold holds where control reaches: each
/// instruction in one place, phis leading their blocks with one value per
/// edge in, and every value read made where it dominates the reading.
fn verify(module: &Module) -> Result<(), String> {
    let order = module.layout();
    let mut predecessors = vec![Vec::new(); module.blocks.len()];
    for &block in &order {
        for next in module.successors(block) {
            predecessors[next].push(block);
        }
    }
    let dominators = dominators(&order, &predecessors);
    let mut home = vec![None; module.instructions.len()];
    for &block in &order {
        for (position, &at) in module.blocks[block].instructions.iter().enumerate() {
            if home[at as usize].replace((block, position)).is_some() {
                return Err(format!("%{at} is in two places"));
            }
        }
    }
    let made_before = |value: Value, block: usize, position: usize| match value {
        Value::Instruction(at) => home[at as usize].is_some_and(|(from, made)| {
            if from == block {
                made < position
            } else {
                dominators[block][from]
            }
        }),
        _ => true,
    };
    for &block in &order {
        let data = &module.blocks[block];
        let mut leading = true;
        for (position, &at) in data.instructions.iter().enumerate() {
            let op = &module.instructions[at as usize].op;
            if let Op::Phi(incoming) = op {
                let mut from: Vec<usize> =
                    incoming.iter().map(|&(_, from)| from.0 as usize).collect();
                from.sort_unstable();
                let mut edges = predecessors[block].clone();
                edges.sort_unstable();
                let unmade = incoming
                    .iter()
                    .any(|&(value, from)| !made_before(value, from.0 as usize, usize::MAX));
                if !leading || from != edges || unmade {
                    return Err(format!(
                        "phi %{at} of block {block}: {incoming:?} for {edges:?}"
                    ));
                }
            } else {
                leading = false;
                let mut read = Vec::new();
                op.for_each_operand(|value| read.push(value));
                if let Some(value) = read
                    .into_iter()
                    .find(|&value| !made_before(value, block, position))
                {
                    return Err(format!(
                        "%{at} of block {block} reads {value:?} before it is made"
                    ));
                }
            }
        }
        if let Some(Terminator::Branch(condition, ..)) = data.terminator
            && !made_before(condition, block, usize::MAX)
        {
            return Err(format!(
                "block {block} branches on {condition:?} before it is made"
            ));
        }
    }
    Ok(())
}

/// The instructions in the blocks control reaches.
fn size(module: &Module) -> usize {
    module
        .layout()
        .iter()
        .map(|&block| module.blocks[block].instructions.len())
        .sum()
}

/// Contents of shared memory: half of it 0, 1 or 2, so that values are
/// often equal, the rest numbers by the sign bit and by the top, and any.
fn memory(random: &mut Random) -> Vec<u32> {
    (0..SHARED)
        .map(|_| match random.below(6_u32) {
            0..=2 => random.below(3_u32),
            3 => 0x8000_0000 | random.below(4_u32),
            4 => u32::MAX - random.below(4_u32),
            _ => u32::try_from(random.next() >> 32).unwrap(),
        })
        .collect()
}

/// Random structured programs of 2 to 6 registers, with branches and
/// loops nested three deep, each run on six contents of shared memory:
/// after every set of passes they write the same values in the same
/// order and the module holds what a module must. Over all the programs
/// each set leaves the instructions it left when the passes were written,
/// from 113,068: dead 75,799, fold 95,538, reuse 103,388, facts 111,542,
/// loads 111,249, fold and facts 78,506, dead, fold and reuse 59,058, and
/// all 49,000.
#[test]
fn keeps_what_random_programs_do() {
    let mut random = Random(0x0DD5_EED5_1DE5_7A11);
    let mut original = 0;
    let mut kept = [0; PASS_SETS.len()];
    for program in 0..PROGRAMS {
        let module = Maker::program(&mut random);
        verify(&module).unwrap_or_else(|error| panic!("program {program}: {error}"));
        let inputs: Vec<Vec<u32>> = (0..INPUTS).map(|_| memory(&mut random)).collect();
        let expected: Vec<Vec<(u32, u32)>> = inputs
            .iter()
            .map(|contents| {
                run(&module, contents).unwrap_or_else(|error| panic!("program {program}: {error}"))
            })
            .collect();
        original += size(&module);
        for (&passes, kept) in PASS_SETS.iter().zip(&mut kept) {
            let mut tidied = module.clone();
            tidied.tidy(passes);
            verify(&tidied)
                .unwrap_or_else(|error| panic!("program {program}, {passes:?}: {error}"));
            for (contents, expected) in inputs.iter().zip(&expected) {
                assert_eq!(
                    run(&tidied, contents).as_ref(),
                    Ok(expected),
                    "program {program}, {passes:?}"
                );
            }
            *kept += size(&tidied);
        }
    }
    assert_eq!(original, 113_068);
    assert_eq!(
        kept,
        [
            75_799, 95_538, 103_388, 111_542, 111_249, 78_506, 59_058, 49_000
        ]
    );
}
