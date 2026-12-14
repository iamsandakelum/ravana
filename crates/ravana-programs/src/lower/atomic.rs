//! Buffer atomics: an operation on a dword of a raw view for writing, made
//! in a block only the lanes the guard holds in enter. With `glc` the old
//! value comes back into the data VGPR, whose own value lanes outside the
//! guard keep. Image atomics name their operations alike. On an AMD card
//! the structure builder's memory atomics come after a fence of the
//! memory every group writes.

use super::attempt::Attempt;
use super::options::AmdForms;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary};
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, Memory};
use crate::trace::Source;

/// The barrier mode that fences the memory every group writes, waiting
/// for nothing else.
const GLOBAL_FENCE: u32 = 2;

/// What a buffer atomic does: the host's operation code, the value
/// negated for a difference, or a compare-swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Atomic {
    /// The host's operation of this code on the value.
    Binary(u32),
    /// A sum with the value negated.
    Difference,
    /// The value swapped in where the comparand is there.
    CompareSwap,
}

/// The atomic buffer instruction `name` is, by its operation; none for
/// any other instruction and for the atomics the host has no operation
/// for.
pub(super) fn atomic(name: &str) -> Option<Atomic> {
    atomic_operation(name.strip_prefix("buffer_atomic_")?)
}

/// The atomic image instruction `name` is, by its operation; none for any
/// other instruction and for the atomics the host has no operation for.
pub(super) fn image_atomic(name: &str) -> Option<Atomic> {
    atomic_operation(name.strip_prefix("image_atomic_")?)
}

/// The atomic whose operation is named `operation`; none for one the host
/// has no operation for.
pub(super) fn atomic_operation(operation: &str) -> Option<Atomic> {
    Some(match operation {
        "add" => Atomic::Binary(0),
        "and" => Atomic::Binary(1),
        "or" => Atomic::Binary(2),
        "xor" => Atomic::Binary(3),
        "smin" => Atomic::Binary(4),
        "smax" => Atomic::Binary(5),
        "umin" => Atomic::Binary(6),
        "umax" => Atomic::Binary(7),
        "swap" => Atomic::Binary(8),
        "sub" => Atomic::Difference,
        "cmpswap" => Atomic::CompareSwap,
        _ => return None,
    })
}

impl<'a> Attempt<'a> {
    /// Lowers the buffer atomic `op` doing `atomic`, whose memory fields
    /// are `memory`, through the view `source` names: on the dword its
    /// address picks, in the lanes the guard holds in; with `glc` the old
    /// value written to the data VGPR, kept where the guard does not hold.
    ///
    /// # Errors
    ///
    /// Refuses data in anything but VGPRs, by the instruction's name, and
    /// returns why the address, the view, the data or the guard cannot be
    /// had.
    pub(super) fn buffer_atomic(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        atomic: Atomic,
    ) -> Result<(), &'static str> {
        let name = op.machine.name();
        self.builder_fence();
        let (handle, at) = self.raw_place(op, memory, source, true)?;
        let data = memory.data.ok_or(name)?;
        let Field::Vector { register, .. } = data else {
            return Err(name);
        };
        let value = self.dword(op, data, 0)?;
        let (value, comparand) = match atomic {
            Atomic::CompareSwap => (value, Some(self.dword(op, data, 1)?)),
            Atomic::Difference => {
                let zero = self.int(0);
                (self.binary(Binary::Sub, zero, value), None)
            }
            Atomic::Binary(_) => (value, None),
        };
        let code = match atomic {
            Atomic::Binary(code) => code,
            Atomic::Difference | Atomic::CompareSwap => 0,
        };
        let register = Register::vector(u16::from(register));
        let kept = self.kept(op, register);
        let guard = self.guard()?;
        let undefined = self.out.module.undef(self.out.types.int);
        let [first, second] = at;
        let old = self.guarded_value(guard, kept, |attempt| {
            attempt.atomic_call(handle, [first, second, undefined], (code, comparand), value)
        });
        if memory.flags.glc {
            self.write_vgpr(op, register, old, None);
        }
        Ok(())
    }

    /// A fence of the memory every group writes, in the current block,
    /// ahead of a memory atomic of the structure builder's programs on an
    /// AMD card: what a group wrote reaches memory before another group
    /// sees the atomic that hands it on.
    pub(super) fn builder_fence(&mut self) {
        if !self.spilled || !self.host.takes(&self.switches, AmdForms::BVH_FENCES) {
            return;
        }
        let int = self.out.types.int;
        let void = self.out.types.void;
        let function = self
            .out
            .module
            .operation(Operation::Barrier, void, void, &[int]);
        let mode = self.int(GLOBAL_FENCE);
        self.out
            .module
            .call_operation(self.current, function, Operation::Barrier, &[mode]);
    }

    /// The old value of the element of `handle` at `at`, of the type of
    /// `value`, made in the current block as the operation `code` of
    /// `value`, or where `comparand` is given a swap of `value` in where
    /// the comparand is there; a raw byte held where the host asks
    /// ([`Attempt::bounded_byte`]).
    pub(super) fn atomic_call(
        &mut self,
        handle: dxil::Value,
        [first, second, third]: [dxil::Value; 3],
        (code, comparand): (u32, Option<dxil::Value>),
        value: dxil::Value,
    ) -> dxil::Value {
        let first = self.bounded_byte(first, second);
        let types = self.out.types;
        let int = types.int;
        let ty = self.out.module.type_of(value);
        let (operation, arguments, parameters) = if let Some(comparand) = comparand {
            (
                Operation::AtomicCompareExchange,
                vec![handle, first, second, third, comparand, value],
                vec![types.handle, int, int, int, ty, ty],
            )
        } else {
            let code = self.int(code);
            (
                Operation::AtomicBinOp,
                vec![handle, code, first, second, third, value],
                vec![types.handle, int, int, int, int, ty],
            )
        };
        let function = self.out.module.operation(operation, ty, ty, &parameters);
        self.out
            .module
            .call_operation(self.current, function, operation, &arguments)
    }
}
