//! The allocation idiom: what the driver checks before it calls local
//! waves exact. The title's compute programs use wave operations to
//! reserve slots: a count or sum over the wave, the wave's first lane
//! reserving that many slots with an atomic add, every lane taking the
//! base it returned plus its own place among the lanes. Run per host wave
//! each lane still gets a slot of its own, only in another order. Every
//! value is classed by what it holds of the wave, the classes taken over
//! the program in reverse postorder until they settle, and the program is
//! then checked once more, refused at the first instruction that uses a
//! value of the wave other than so. A whole-wave section's values take
//! what the console's lanes make of them: a reduction of a plain value is
//! a total, a prefix sum of one a place, and so is either of a total under
//! a mask of the first lane. With the further rules, a lane's number made
//! by counting the lanes below it in a constant mask is plain, a 24-bit
//! multiply-add of a place by a plain size keeps the place or the base, a
//! guarded write of a plain value over a value of the wave stays plain to
//! what reads it under the same guard in the same block, and a program
//! whose group shares a counter in LDS may reserve on it. Lane masks the
//! lane form follows, `EXEC` and the loops' own masks saved, narrowed and
//! restored around them among them, are control rather than data: never
//! classed, never mixed, and no operand of what reads them; the old word of
//! a VGPR an instruction writes, which the lanes it skips keep, is no
//! operand either, and a guarded plain write over a value of the wave is
//! mixed.

use std::collections::{BTreeMap, BTreeSet};

use super::attempt::has_effect;
use super::section::{Reduction, Simulated, section_end_in, simulated};
use crate::front::graph::reverse_postorder;
use crate::front::ir::{Op, Program, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field};
use crate::lanes::bdd::{Atom, Node};
use crate::lanes::form::{LaneExit, LaneForm};

/// The rounds the classes may take to settle.
const ROUNDS: usize = 16;

/// The instructions that accumulate into the VGPR they write, which is an
/// operand of theirs too.
const ACCUMULATING: [&str; 6] = [
    "v_mac_",
    "v_fmac_",
    "v_pk_fmac_",
    "v_dot2c_",
    "v_dot4c_",
    "v_dot8c_",
];

/// Why a program whose classes do not settle, or that mixes a value of the
/// wave with others on some paths, is refused.
const MIXED: &str = "a value that depends on the wave on some paths only";

/// Why a program using the wave's first lane's number as data is refused.
const FIRST_AS_DATA: &str = "a wave's first-lane number used as data";

/// Why a program using a count or sum over the wave as data is refused.
const TOTAL_AS_DATA: &str = "a count or sum over the wave used as data";

/// Why a program using a lane's place among the wave's lanes without a
/// reserved base is refused.
const PREFIX_AS_DATA: &str = "a lane's place in the wave used without a reserved base";

/// Why a program whose first lane writes other than its reservation is
/// refused.
const FIRST_WRITES: &str = "a write by the wave's first lane other than its reservation";

/// The rules the check takes beyond its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Rules {
    /// A lane's number `v_mbcnt` makes of a constant mask is plain, as
    /// local waves give each lane the console's; a place times a plain size
    /// by `v_mad_u32_u24`, onto the base or not, is the base or a place;
    /// and a guarded write of a plain value over a value of the wave,
    /// mixed, is plain to what reads it under the same guard in the same
    /// block, as is a write over such a value.
    pub(crate) further: bool,
    /// The first lane may reserve with `ds_add_rtn_u32` on a counter in
    /// the group's LDS, as it does with an atomic of the buffer.
    pub(crate) lds_counter: bool,
}

/// What a value holds of the wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// Nothing of the wave.
    Plain,
    /// The number of the wave's first lane.
    First,
    /// A count or sum over the wave, by the operation that combines it.
    Total(Combine),
    /// The lane's place among the wave's lanes, or a sum below it.
    Prefix,
    /// Derived from what the first lane's reservation returned.
    Base,
    /// Of the wave on some paths only.
    Mixed,
}

/// How a total combines the lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Combine {
    /// A sum.
    Add,
    /// The unsigned minimum.
    UMin,
    /// The unsigned maximum.
    UMax,
    /// The signed minimum.
    SMin,
    /// The signed maximum.
    SMax,
    /// Bitwise or.
    Or,
    /// Bitwise and.
    And,
    /// Bitwise exclusive or.
    Xor,
}

impl Combine {
    /// How the section reduction `reduction` combines lanes as a total
    /// does; none for a float's.
    const fn of(reduction: Reduction) -> Option<Self> {
        Some(match reduction {
            Reduction::Add => Self::Add,
            Reduction::MinU => Self::UMin,
            Reduction::MaxU => Self::UMax,
            Reduction::MinI => Self::SMin,
            Reduction::MaxI => Self::SMax,
            Reduction::Or => Self::Or,
            Reduction::And => Self::And,
            Reduction::Xor => Self::Xor,
            Reduction::AddFloat
            | Reduction::AddHalf
            | Reduction::MinFloat
            | Reduction::MaxFloat => return None,
        })
    }
}

impl Class {
    /// Whether the value holds something of the wave a lane cannot use as
    /// it is.
    const fn wild(self) -> bool {
        matches!(
            self,
            Self::First | Self::Total(_) | Self::Prefix | Self::Mixed
        )
    }

    /// The class a join of `self` and `other` takes: the common one; plain
    /// with a base or a place, the latter; else mixed.
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (a, b) if a == b => a,
            (Self::Plain, other @ (Self::Base | Self::Prefix))
            | (other @ (Self::Base | Self::Prefix), Self::Plain) => other,
            _ => Self::Mixed,
        }
    }

    /// Why using a value of this class as data is refused.
    const fn refusal(self) -> &'static str {
        match self {
            Self::First => FIRST_AS_DATA,
            Self::Total(_) => TOTAL_AS_DATA,
            Self::Prefix => PREFIX_AS_DATA,
            Self::Plain | Self::Base | Self::Mixed => MIXED,
        }
    }
}

/// Checks the allocation idiom over `program`, whose lane form is `lanes`,
/// with `rules` besides the check's own: every value classed, the classes
/// taken over the program in reverse postorder until they and the masks of
/// the wave's first lane settle, at most 16 rounds, then the program
/// checked once more.
///
/// # Errors
///
/// Returns the byte offset and reason of the first instruction that uses
/// a value of the wave other than the idiom does; offset 0 and
/// [`MIXED`] where the classes do not settle.
pub(crate) fn check_local_idiom(
    program: &Program,
    lanes: &LaneForm,
    rules: Rules,
) -> Result<(), (u32, &'static str)> {
    let (order, place) = reverse_postorder(program);
    let mut check = Check {
        program,
        lanes,
        rules,
        place,
        classes: vec![Class::Plain; program.values as usize + 1],
        firsts: BTreeSet::new(),
        held: BTreeMap::new(),
        changed: false,
        strict: false,
    };
    let mut settled = false;
    for _ in 0..ROUNDS {
        check.changed = false;
        check.held.clear();
        for &block in &order {
            check.block(block)?;
        }
        if !check.changed {
            settled = true;
            break;
        }
    }
    if !settled {
        return Err((0, MIXED));
    }
    check.strict = true;
    check.held.clear();
    for &block in &order {
        check.block(block)?;
    }
    Ok(())
}

/// One pass of the check.
struct Check<'a> {
    /// The program.
    program: &'a Program,
    /// Its lane form.
    lanes: &'a LaneForm,
    /// The rules taken beyond the check's own.
    rules: Rules,
    /// Each block's place in reverse postorder; `usize::MAX` for one not
    /// reached.
    place: Vec<usize>,
    /// Each value's class.
    classes: Vec<Class>,
    /// The low dwords of the masks of the wave's first lane.
    firsts: BTreeSet<Value>,
    /// The values a guarded write made plain in its own lanes alone, mixed
    /// where lanes outside the guard keep a value of the wave, by the
    /// block and guard of the write, gathered anew each pass.
    held: BTreeMap<Value, (usize, Node)>,
    /// Whether a class or mask changed in this round.
    changed: bool,
    /// Whether an instruction that does not keep the idiom refuses the
    /// program, rather than mixing what it writes.
    strict: bool,
}

impl Check<'_> {
    /// The class of `value`.
    fn class(&self, value: Value) -> Class {
        self.classes
            .get(value.0 as usize)
            .copied()
            .unwrap_or(Class::Plain)
    }

    /// Classes `value` as `class`.
    fn set(&mut self, value: Value, class: Class) {
        if let Some(slot) = self.classes.get_mut(value.0 as usize)
            && *slot != class
        {
            *slot = class;
            self.changed = true;
        }
    }

    /// Whether `value` is a dword of a lane mask the lane form follows.
    fn mask(&self, value: Value) -> bool {
        self.lanes.masks.contains_key(&value) || self.lanes.highs.contains_key(&value)
    }

    /// Takes `block`: its joins, its instructions, and its closing branch.
    fn block(&mut self, block: usize) -> Result<(), (u32, &'static str)> {
        let program = self.program;
        let body = &program.blocks[block];
        for phi in &body.phis {
            if self.mask(phi.value) {
                continue;
            }
            let class = body
                .predecessors
                .iter()
                .zip(&phi.arguments)
                .filter(|&(&from, _)| self.place.get(from).is_some_and(|&at| at != usize::MAX))
                .map(|(_, &argument)| self.class(argument))
                .reduce(Class::join)
                .unwrap_or(Class::Plain);
            self.set(phi.value, class);
        }
        let mut place = 0;
        while let Some(op) = body.ops.get(place) {
            self.op(block, op)?;
            match section_end_in(&body.ops, place) {
                Some(end) => {
                    self.section(block, place, end);
                    place = end;
                }
                None => place += 1,
            }
        }
        self.branch(block)
    }

    /// Classes the values the whole-wave section of `block` from
    /// instruction `start` to `end` writes by what the console's lanes make
    /// of them: a reduction of a plain or based value is a total, and so is
    /// one of a total of the same kind under a mask of the first lane; a
    /// prefix sum is a place on the same terms; a constant is plain and a
    /// value from before keeps its class; anything else is mixed.
    fn section(&mut self, block: usize, start: usize, end: usize) {
        for (value, made) in simulated(self.program, block, start, end) {
            if self.mask(value) {
                continue;
            }
            let class = match made {
                Simulated::Constant => Class::Plain,
                Simulated::Own(own) => self.class(own),
                Simulated::Active(reduction, source, mask) => Combine::of(reduction)
                    .map_or(Class::Mixed, |combine| {
                        self.summed(source, mask, combine, Class::Total(combine))
                    }),
                Simulated::Prefix(Reduction::Add, source, mask) => {
                    self.summed(source, mask, Combine::Add, Class::Prefix)
                }
                Simulated::Prefix(..) | Simulated::Other => Class::Mixed,
            };
            self.set(value, class);
        }
    }

    /// The class `made` a section's reduction or prefix of the term
    /// `source` under the mask `mask` takes where the source is plain or
    /// based, or a total combined by `combine` under a mask of the first
    /// lane; else mixed.
    fn summed(&self, source: Value, mask: Option<Value>, combine: Combine, made: Class) -> Class {
        let first = mask.is_some_and(|mask| self.firsts.contains(&mask));
        match self.class(source) {
            Class::Plain | Class::Base => made,
            Class::Total(found) if found == combine && first => made,
            _ => Class::Mixed,
        }
    }

    /// Refuses a block closing with a branch on an SCC of the wave the
    /// lane form tests as an SCC.
    fn branch(&self, block: usize) -> Result<(), (u32, &'static str)> {
        let program = self.program;
        let body = &program.blocks[block];
        let Some(last) = body.ops.last() else {
            return Ok(());
        };
        if !last.machine.name().starts_with("s_cbranch_scc") {
            return Ok(());
        }
        let Some(scc) = last.read(Register::SCC) else {
            return Ok(());
        };
        if !self.class(scc).wild() || !self.strict {
            return Ok(());
        }
        let store = &self.lanes.store;
        let tested = match self.lanes.exits.get(block) {
            Some(LaneExit::Branch { when, .. }) => store
                .support(*when)
                .into_iter()
                .any(|variable| matches!(store.atom_of(variable), Some((Atom::Uniform(found), _)) if found == scc)),
            _ => false,
        };
        if tested {
            return Err((last.machine.offset, self.class(scc).refusal()));
        }
        Ok(())
    }

    /// The class of the value `op` reads through its source `index`: plain
    /// for a constant or a mask.
    fn source(&self, op: &Op, index: usize) -> Class {
        let register = match op.fields.sources.get(index).copied().flatten() {
            Some(Field::Vector { register, .. }) => Register::vector(u16::from(register)),
            Some(Field::Scalar { code, .. }) => Register::scalar(u16::from(code)),
            _ => return Class::Plain,
        };
        op.read(register)
            .filter(|&value| !self.mask(value))
            .map_or(Class::Plain, |value| self.class(value))
    }

    /// Whether source `index` of `op` is a VGPR.
    fn vector_source(op: &Op, index: usize) -> bool {
        matches!(
            op.fields.sources.get(index).copied().flatten(),
            Some(Field::Vector { .. })
        )
    }

    /// Whether source `index` of `op` is an SGPR.
    fn scalar_source(op: &Op, index: usize) -> bool {
        matches!(
            op.fields.sources.get(index).copied().flatten(),
            Some(Field::Scalar { .. })
        )
    }

    /// Whether source `index` of `op` is the constant 0.
    fn zero_source(op: &Op, index: usize) -> bool {
        matches!(
            op.fields.sources.get(index).copied().flatten(),
            Some(Field::Inline(128))
        )
    }

    /// Whether source `index` of `op` holds a lane mask.
    fn mask_source(&self, op: &Op, index: usize) -> bool {
        match op.fields.sources.get(index).copied().flatten() {
            Some(Field::Scalar { code, .. }) => op
                .read(Register::scalar(u16::from(code)))
                .is_some_and(|value| self.mask(value)),
            _ => false,
        }
    }

    /// Whether `op` runs where `EXEC` holds only the wave's first lane: the
    /// `EXEC` it reads is a mask of the first lane.
    fn under_first(&self, op: &Op) -> bool {
        op.read(Register::scalar(u16::from(EXEC)))
            .is_some_and(|exec| self.firsts.contains(&exec))
    }

    /// Takes `op` of `block`: classes what it writes, or refuses where it
    /// does not keep the idiom and the pass is strict. A guarded write of a
    /// plain value over a value of the wave, mixed or not, leaves that value
    /// in the lanes outside the guard, so it is mixed; with the further
    /// rules it is held plain to what reads it under the same guard in the
    /// same block, as a guard follows registers one run of a block does not
    /// change.
    fn op(&mut self, block: usize, op: &Op) -> Result<(), (u32, &'static str)> {
        let offset = op.machine.offset;
        let guard = self
            .lanes
            .guards
            .get(block)
            .and_then(|guards| guards.get(self.index_of(block, op)))
            .copied()
            .flatten();
        let held = self.hold(block, guard, op);
        let classed = self.classed(op);
        if classed.is_ok() {
            self.mark_firsts(op);
        }
        self.release(&held);
        let class = match classed {
            Ok(class) => class,
            Err(reason) => return self.refuse(op, offset, reason),
        };
        for &(register, value) in &op.writes {
            if register == Register::SCC {
                let scc = if op.machine.name().starts_with("s_bcnt1_i32") || !class.wild() {
                    Class::Plain
                } else {
                    Class::Mixed
                };
                self.set(value, scc);
                continue;
            }
            if self.mask(value) {
                continue;
            }
            let over = op.read(register).map(|old| self.class(old));
            let mixed =
                register.is_vector() && class == Class::Plain && over.is_some_and(Class::wild);
            let mixed = match guard {
                Some(guard) if mixed => {
                    if self.rules.further {
                        self.held.insert(value, (block, guard));
                    }
                    true
                }
                _ => false,
            };
            self.set(value, if mixed { Class::Mixed } else { class });
        }
        Ok(())
    }

    /// The class `op` gives what it writes, its operands' classes taken
    /// but for lane masks and the old words of the VGPRs it writes.
    ///
    /// # Errors
    ///
    /// Returns why `op` does not keep the idiom: it reads a value of the
    /// wave other than through a named operand, its first lane writes other
    /// than its reservation, or its rule refuses it.
    fn classed(&self, op: &Op) -> Result<Class, &'static str> {
        let wild = op
            .reads
            .iter()
            .filter(|&&(register, value)| {
                !Self::implicit(op, register) && !Self::kept_word(op, register) && !self.mask(value)
            })
            .map(|&(_, value)| self.class(value))
            .find(|class| class.wild());
        if let Some(&(_, value)) = op.reads.iter().find(|&&(register, value)| {
            Self::implicit(op, register) && !self.mask(value) && self.class(value).wild()
        }) {
            return Err(self.class(value).refusal());
        }
        if has_effect(op) && self.under_first(op) && !self.reservation(op) {
            return Err(FIRST_WRITES);
        }
        self.rule(op, wild)
    }

    /// With the further rules, the values `op`, under `guard` in `block`,
    /// reads that a guarded write under the same guard in the same block
    /// held: classed plain until [`Self::release`], uncounted as changes.
    fn hold(&mut self, block: usize, guard: Option<Node>, op: &Op) -> Vec<Value> {
        let Some(guard) = guard.filter(|_| self.rules.further) else {
            return Vec::new();
        };
        let held: Vec<Value> = op
            .reads
            .iter()
            .map(|&(_, value)| value)
            .filter(|value| {
                self.held.get(value) == Some(&(block, guard)) && self.class(*value) == Class::Mixed
            })
            .collect();
        for value in &held {
            if let Some(slot) = self.classes.get_mut(value.0 as usize) {
                *slot = Class::Plain;
            }
        }
        held
    }

    /// Classes the values [`Self::hold`] gave back as mixed again.
    fn release(&mut self, held: &[Value]) {
        for value in held {
            if let Some(slot) = self.classes.get_mut(value.0 as usize) {
                *slot = Class::Mixed;
            }
        }
    }

    /// The place of `op` among `block`'s instructions.
    fn index_of(&self, block: usize, op: &Op) -> usize {
        self.program.blocks[block]
            .ops
            .iter()
            .position(|found| std::ptr::eq(found, op))
            .unwrap_or(usize::MAX)
    }

    /// Where the pass is strict, refuses `op` at `offset` for `reason`;
    /// else mixes every value it writes but its lane masks.
    fn refuse(
        &mut self,
        op: &Op,
        offset: u32,
        reason: &'static str,
    ) -> Result<(), (u32, &'static str)> {
        if self.strict {
            return Err((offset, reason));
        }
        for &(_, value) in &op.writes {
            if !self.mask(value) {
                self.set(value, Class::Mixed);
            }
        }
        Ok(())
    }

    /// Whether `op` reads `register` other than through a named operand:
    /// not one of its source or memory operands, nor `EXEC`, nor a VGPR it
    /// also writes.
    fn implicit(op: &Op, register: Register) -> bool {
        let exec = [EXEC, EXEC + 1].map(|code| Register::scalar(u16::from(code)));
        if exec.contains(&register)
            || (register.is_vector() && op.writes.iter().any(|&(written, _)| written == register))
        {
            return false;
        }
        !Self::named(op, true)
            .into_iter()
            .any(|field| covers(field, register))
    }

    /// Whether `op` reads `register` only for the old word of a VGPR it
    /// writes, which the lanes it skips keep: no operand it reads names it,
    /// the data a load fills not among them, and `op` does not accumulate
    /// into it.
    fn kept_word(op: &Op, register: Register) -> bool {
        let name = op.machine.name();
        let loads = name.contains("_load")
            || name.starts_with("ds_read")
            || name.starts_with("image_sample")
            || name.starts_with("image_gather")
            || name.starts_with("image_get");
        register.is_vector()
            && op.writes.iter().any(|&(written, _)| written == register)
            && !ACCUMULATING.iter().any(|prefix| name.starts_with(prefix))
            && !Self::named(op, !loads)
                .into_iter()
                .any(|field| covers(field, register))
    }

    /// The operands `op` names: its sources and its memory fields, the
    /// data among them where `data`.
    fn named(op: &Op, data: bool) -> Vec<Field> {
        let mut named = op.fields.sources().collect::<Vec<_>>();
        if let Some(memory) = &op.fields.memory {
            named.extend(memory.address.iter().flatten().copied());
            if data {
                named.extend([memory.data, memory.data1].into_iter().flatten());
            }
            named.extend(
                [memory.rsrc, memory.sampler, memory.soffset, memory.saddr]
                    .into_iter()
                    .flatten(),
            );
        }
        named
    }

    /// Whether `op` is the first lane's reservation: an atomic of the
    /// buffer, or with a counter in LDS an add with return there, that
    /// combines one total by its own operation.
    fn reservation(&self, op: &Op) -> bool {
        let name = op.machine.name();
        let Some(combine) = reserving(name, self.rules.lds_counter) else {
            return false;
        };
        let totals: Vec<Class> = op
            .reads
            .iter()
            .map(|&(_, value)| self.class(value))
            .filter(|class| matches!(class, Class::Total(_)))
            .collect();
        totals == [Class::Total(combine)]
    }

    /// The class `op` gives what it writes, `wild` the first value of the
    /// wave among its operands.
    ///
    /// # Errors
    ///
    /// Returns why `op` does not keep the idiom.
    fn rule(&self, op: &Op, wild: Option<Class>) -> Result<Class, &'static str> {
        let name = op.machine.name();
        if matches!(name, "s_ff1_i32_b32" | "s_ff1_i32_b64") && self.mask_source(op, 0) {
            return Ok(Class::First);
        }
        if matches!(name, "s_bcnt1_i32_b32" | "s_bcnt1_i32_b64") && self.mask_source(op, 0) {
            return Ok(Class::Total(Combine::Add));
        }
        if matches!(name, "v_mbcnt_lo_u32_b32" | "v_mbcnt_hi_u32_b32") {
            let added = self.source(op, 1);
            let lane =
                Self::vector_source(op, 0) || (self.rules.further && !Self::scalar_source(op, 0));
            return match added {
                Class::Plain | Class::Base if lane => Ok(Class::Plain),
                Class::Prefix | Class::Plain | Class::Base => Ok(Class::Prefix),
                other => Err(other.refusal()),
            };
        }
        let Some(wild) = wild else {
            let base = op
                .reads
                .iter()
                .any(|&(_, value)| self.class(value) == Class::Base);
            return Ok(if base { Class::Base } else { Class::Plain });
        };
        let [a, b, c] = [0, 1, 2].map(|index| self.source(op, index));
        let made = match name {
            "v_mov_b32" | "s_mov_b32" | "v_readfirstlane_b32" => Some(a),
            "v_cmp_eq_i32" | "v_cmp_eq_u32" | "v_cmpx_eq_i32" | "v_cmpx_eq_u32" => {
                let first_at = [a, b].iter().position(|&class| class == Class::First);
                match first_at {
                    Some(at) => {
                        let other = 1 - at;
                        if !Self::vector_source(op, other) {
                            return Err(FIRST_AS_DATA);
                        }
                        (![a, b][other].wild()).then_some(Class::Plain)
                    }
                    None => None,
                }
            }
            "v_add_nc_u32" | "s_add_i32" | "s_add_u32" => match (a, b) {
                (Class::Prefix, Class::Base) | (Class::Base, Class::Prefix) => Some(Class::Base),
                (Class::Prefix, Class::Plain | Class::Prefix) | (Class::Plain, Class::Prefix) => {
                    Some(Class::Prefix)
                }
                (Class::Total(Combine::Add), Class::Total(Combine::Add)) => {
                    Some(Class::Total(Combine::Add))
                }
                _ => None,
            },
            "v_sub_nc_u32" | "s_sub_i32" | "s_sub_u32" => match (a, b) {
                (Class::Base, Class::Prefix) => Some(Class::Base),
                (Class::Prefix, Class::Plain) => Some(Class::Prefix),
                (Class::Plain, total @ Class::Total(_)) if Self::zero_source(op, 0) => Some(total),
                _ => None,
            },
            "s_mul_i32" | "v_mul_lo_u32" | "v_mul_u32_u24" => match (a, b) {
                (kind @ (Class::Total(_) | Class::Prefix), Class::Plain)
                | (Class::Plain, kind @ (Class::Total(_) | Class::Prefix)) => Some(kind),
                _ => None,
            },
            "s_lshl_b32" => match (a, b) {
                (kind @ (Class::Total(_) | Class::Prefix), Class::Plain) => Some(kind),
                _ => None,
            },
            "v_lshlrev_b32" => match (a, b) {
                (Class::Plain, kind @ (Class::Total(_) | Class::Prefix)) => Some(kind),
                _ => None,
            },
            "v_lshl_add_u32" => match (a, b, c) {
                (Class::Prefix, Class::Plain, Class::Base) => Some(Class::Base),
                (Class::Prefix, Class::Plain, extra) if !extra.wild() => Some(Class::Prefix),
                _ => None,
            },
            "v_mad_u32_u24" if self.rules.further => match (a, b, c) {
                (Class::Prefix, Class::Plain, Class::Base)
                | (Class::Plain, Class::Prefix, Class::Base) => Some(Class::Base),
                (Class::Prefix, Class::Plain, extra) | (Class::Plain, Class::Prefix, extra)
                    if !extra.wild() =>
                {
                    Some(Class::Prefix)
                }
                _ => None,
            },
            _ if reserving(name, self.rules.lds_counter).is_some()
                && self.reservation(op)
                && self.under_first(op) =>
            {
                Some(Class::Base)
            }
            _ => None,
        };
        made.ok_or_else(|| wild.refusal())
    }

    /// Marks the masks `op` makes of the wave's first lane: a compare of
    /// the first lane's number with a lane's VGPR writes one; a mask moved
    /// from one, or anded with one, is one; and a saveexec's new `EXEC` is
    /// one where its source or the old `EXEC` is, the copy it saves only
    /// where the old `EXEC` is.
    fn mark_firsts(&mut self, op: &Op) {
        let name = op.machine.name();
        let first = |register: Register, value: Value| {
            register != Register::SCC && self.firsts.contains(&value)
        };
        let exec = |register: Register| {
            register == Register::scalar(u16::from(EXEC))
                || register == Register::scalar(u16::from(EXEC) + 1)
        };
        let (made, saved) = if matches!(
            name,
            "v_cmp_eq_i32" | "v_cmp_eq_u32" | "v_cmpx_eq_i32" | "v_cmpx_eq_u32"
        ) {
            let [a, b] = [0, 1].map(|index| self.source(op, index));
            let made = (a == Class::First && Self::vector_source(op, 1) && !b.wild())
                || (b == Class::First && Self::vector_source(op, 0) && !a.wild());
            (made, made)
        } else if name.starts_with("s_and_saveexec_") {
            let old = op
                .reads
                .iter()
                .any(|&(register, value)| exec(register) && first(register, value));
            let source = op
                .reads
                .iter()
                .any(|&(register, value)| !exec(register) && first(register, value));
            (old || source, old)
        } else if name.starts_with("s_mov_b") || name.starts_with("s_and_") {
            let made = op
                .reads
                .iter()
                .any(|&(register, value)| first(register, value));
            (made, made)
        } else {
            (false, false)
        };
        for &(register, value) in &op.writes {
            let marked = if exec(register) { made } else { saved };
            if marked && register != Register::SCC && self.mask(value) && self.firsts.insert(value)
            {
                self.changed = true;
            }
        }
    }
}

/// The operation an atomic of the buffer, `name`, combines a reservation
/// by, and with `lds_counter` an add with return in LDS; none for another
/// instruction.
fn reserving(name: &str, lds_counter: bool) -> Option<Combine> {
    if lds_counter && name == "ds_add_rtn_u32" {
        return Some(Combine::Add);
    }
    let body = name.strip_prefix("buffer_atomic_")?;
    Some(match body {
        "add" => Combine::Add,
        "umin" => Combine::UMin,
        "umax" => Combine::UMax,
        "smin" => Combine::SMin,
        "smax" => Combine::SMax,
        "or" => Combine::Or,
        "and" => Combine::And,
        "xor" => Combine::Xor,
        _ => return None,
    })
}

/// Whether the operand `field` covers `register`.
fn covers(field: Field, register: Register) -> bool {
    match field {
        Field::Scalar { code, dwords } => {
            let first = u16::from(code);
            !register.is_vector() && (first..first + u16::from(dwords)).contains(&register.0)
        }
        Field::Vector {
            register: first,
            dwords,
        } => {
            let first = Register::vector(u16::from(first)).0;
            register.is_vector() && (first..first + u16::from(dwords)).contains(&register.0)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
