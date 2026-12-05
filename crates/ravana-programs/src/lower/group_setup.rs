//! LDS a group's first thread sets up for the others. A compute program
//! often has its first thread alone store constants to fixed dwords of the
//! group's LDS, under `v_cmpx_eq_u32` of 0 and its place in the group, the
//! bitwise or of the components of its id, before a barrier. The console makes
//! those stores only where the first thread's lane still runs there: a
//! group whose first thread left before them (its pixel outside what the
//! program works on, say) starts from what the group before it on the same
//! unit left in LDS, on the console a neighbouring group's working and on a
//! PC card anything, so such groups come out wrong as whole tiles. Where
//! the switch asks, the group's first thread makes those stores whether its
//! lane runs or not.

use super::attempt::Attempt;
use super::operand::inline;
use crate::dxil::Predicate;
use crate::dxil::op::Operation;
use crate::front::ir::{Def, Op, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field};
use crate::native::{Stage, StageIo};
use crate::stage_io::Meaning;

/// The source code of the inline constant 0.
const ZERO: u16 = 128;

/// The most values a thread's place is followed through.
const MOST_PARTS: usize = 8;

impl Attempt<'_> {
    /// The LDS dwords, by index, and the constants the dword write `op`
    /// stores at the address in `address`, each dword `offsets` bytes past
    /// it from the VGPR dwords `data`, where the switch asks and the write
    /// is a compute program's set-up by its first thread: constants to
    /// constant places inside the program's LDS, under the last change of
    /// EXEC before it in its block, a `v_cmpx_eq_u32` of 0 and the thread's
    /// place, made of every component of its id along an axis of more than
    /// one thread.
    pub(super) fn first_thread_setup(
        &self,
        op: &Op,
        address: Option<Field>,
        offsets: &[u32],
        data: &[(Field, u8)],
    ) -> Option<Vec<(u32, u32)>> {
        if !self.switches.first_thread_setup || self.native.stage != Stage::Cs {
            return None;
        }
        let StageIo::Compute(dispatch) = &self.native.io else {
            return None;
        };
        let axes = self.thread_axes(self.place_tested()?)?;
        let whole = dispatch
            .threads
            .iter()
            .zip(axes)
            .all(|(&threads, taken)| threads <= 1 || taken);
        if !whole || offsets.len() != data.len() {
            return None;
        }
        let base = self.constant_in(op, address?, 0)?;
        let dwords = self.native.lds_bytes / 4;
        let mut stores = Vec::with_capacity(offsets.len());
        for (&offset, &(field, dword)) in offsets.iter().zip(data) {
            let byte = base.checked_add(offset)?;
            if byte % 4 != 0 || byte / 4 >= dwords {
                return None;
            }
            stores.push((byte / 4, self.constant_in(op, field, dword)?));
        }
        Some(stores)
    }

    /// Stores each constant of `stores` at its LDS dword, by index, in a
    /// block only the group's first thread enters.
    pub(super) fn set_up_by_first_thread(&mut self, stores: &[(u32, u32)]) {
        let flat = if self.console_lanes {
            self.console_number()
        } else {
            self.system(Operation::FlattenedThreadIdInGroup, None)
        };
        let zero = self.int(0);
        let first = self.compare(Predicate::Eq, flat, zero);
        let shared = self.out.shared();
        self.guarded(Some(first), |attempt| {
            for &(index, constant) in stores {
                let index = attempt.int(index);
                let value = attempt.int(constant);
                let pointer = attempt
                    .out
                    .module
                    .element(attempt.current, shared, &[zero, index]);
                attempt.out.module.store(attempt.current, pointer, value);
            }
        });
    }

    /// The place the last change of EXEC before the instruction being
    /// lowered, in its block, tests: the VGPR a `v_cmpx_eq_u32` without
    /// modifiers compares with 0.
    fn place_tested(&self) -> Option<Value> {
        let exec = Register::scalar(u16::from(EXEC));
        let site = self.site;
        let before = self.ir.blocks.get(site.block)?.ops.get(..site.op)?;
        let change = before
            .iter()
            .rev()
            .find(|op| op.writes.iter().any(|&(written, _)| written == exec))?;
        if change.machine.name() != "v_cmpx_eq_u32" || change.fields.has_modifiers() {
            return None;
        }
        let ([
            Some(Field::Inline(ZERO)),
            Some(Field::Vector { register, .. }),
            None,
            None,
        ]
        | [
            Some(Field::Vector { register, .. }),
            Some(Field::Inline(ZERO)),
            None,
            None,
        ]) = change.fields.sources
        else {
            return None;
        };
        change.read(Register::vector(u16::from(register)))
    }

    /// The axes whose thread id components `place` is made of, where it is
    /// such a component or made of them by `v_or_b32` and `v_or3_b32`
    /// alone.
    fn thread_axes(&self, place: Value) -> Option<[bool; 3]> {
        let mut axes = [false; 3];
        let mut open = vec![place];
        let mut followed = 0;
        while let Some(value) = open.pop() {
            followed += 1;
            if followed > MOST_PARTS {
                return None;
            }
            if let Some(&Meaning::ThreadId(component)) = self.io.inputs.get(&value) {
                *axes.get_mut(usize::from(component))? = true;
                continue;
            }
            let Some(&Def::Op { site, .. }) = self.defs.get(value.0 as usize) else {
                return None;
            };
            let made = self.ir.op(site);
            let ors = matches!(made.machine.name(), "v_or_b32" | "v_or3_b32");
            if !ors || made.fields.has_modifiers() {
                return None;
            }
            for field in made.fields.sources() {
                let Field::Vector { register, .. } = field else {
                    return None;
                };
                open.push(made.read(Register::vector(u16::from(register)))?);
            }
        }
        Some(axes)
    }

    /// The constant dword `dword` of the VGPRs of `field` holds where `op`
    /// reads it: one a `v_mov_b32` without modifiers made of an inline
    /// constant or a literal.
    fn constant_in(&self, op: &Op, field: Field, dword: u8) -> Option<u32> {
        let Field::Vector { register, .. } = field else {
            return None;
        };
        let value = op.read(Register::vector(u16::from(register) + u16::from(dword)))?;
        let Some(&Def::Op { site, .. }) = self.defs.get(value.0 as usize) else {
            return None;
        };
        let made = self.ir.op(site);
        if made.machine.name() != "v_mov_b32" || made.fields.has_modifiers() {
            return None;
        }
        match made.fields.sources[0]? {
            Field::Inline(code) => inline(code),
            Field::Literal(word) => Some(word),
            _ => None,
        }
    }
}
