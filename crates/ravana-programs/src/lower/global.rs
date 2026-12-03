//! Global memory. A global load whose address the trace places in the code
//! reads the constant table there, at the byte each lane's address gives; a
//! load of a byte or 16 bits takes its field out of the dword holding it,
//! widened by its sign for the signed forms. Title memory by address and
//! root views reached through global instructions wait for the memory
//! directory.

use super::attempt::Attempt;
use crate::dxil::{self, Binary};
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::isa::fields::Field;
use crate::trace::Base;

/// Why a global access whose address the trace does not follow is refused.
const UNTRACKED: &str = "an untracked global address";

/// Why a global access to title memory by address is refused.
const BY_ADDRESS: &str = "a global access to title memory by address";

/// Why a global access through a root parameter's address is refused.
const THROUGH_ROOT: &str = "a global access through a root view";

/// How many bits a dword has.
const DWORD_BITS: u32 = 32;

/// What a global load moves: its dwords, or one field of a dword of its
/// width in bits and whether its sign widens it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Width {
    /// Whole dwords, this many.
    Dwords(u8),
    /// A field of a dword.
    Field {
        /// Its bits.
        bits: u32,
        /// Whether its sign widens it.
        signed: bool,
    },
}

/// What the global load `name` moves; none for any other instruction.
fn width(name: &str) -> Option<Width> {
    Some(match name.strip_prefix("global_load_")? {
        "dword" => Width::Dwords(1),
        "dwordx2" => Width::Dwords(2),
        "dwordx3" => Width::Dwords(3),
        "dwordx4" => Width::Dwords(4),
        "ubyte" => Width::Field {
            bits: 8,
            signed: false,
        },
        "sbyte" => Width::Field {
            bits: 8,
            signed: true,
        },
        "ushort" => Width::Field {
            bits: 16,
            signed: false,
        },
        "sshort" => Width::Field {
            bits: 16,
            signed: true,
        },
        _ => return None,
    })
}

impl Attempt<'_> {
    /// Lowers the global instruction `op`: a load from the constant table
    /// at the byte its address gives in the code, its dwords or its field
    /// written under the guard.
    ///
    /// # Errors
    ///
    /// Refuses any instruction but a load by its name, an untracked
    /// address, one in title memory or through a root view, and returns
    /// why the address, the table or the guard cannot be had.
    pub(super) fn global(&mut self, op: &Op) -> Result<(), &'static str> {
        let name = op.machine.name();
        let width = width(name).ok_or(name)?;
        let address = *self.trace.accesses.get(&self.site).ok_or(UNTRACKED)?;
        match address.base {
            Base::Code => {}
            Base::Memory => return Err(BY_ADDRESS),
            Base::Parameter(_) => return Err(THROUGH_ROOT),
        }
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return Err(name);
        };
        let byte = self.address_byte(&address)?;
        let words = match width {
            Width::Dwords(count) => self.table_dwords(byte, count)?,
            Width::Field { bits, signed } => vec![self.table_field(byte, bits, signed)?],
        };
        let guard = self.guard()?;
        for (word, register) in words.into_iter().zip(u16::from(register)..) {
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// The field of `bits` bits at `byte` of the constant table, read from
    /// the dword holding its first byte, widened by its sign where `signed`.
    ///
    /// # Errors
    ///
    /// Returns why the table cannot be had.
    fn table_field(
        &mut self,
        byte: dxil::Value,
        bits: u32,
        signed: bool,
    ) -> Result<dxil::Value, &'static str> {
        let aligned = self.masked(byte, !3);
        let dword = self.table_dwords(aligned, 1)?[0];
        let within = self.masked(byte, 3);
        let three = self.int(3);
        let shift = self.binary(Binary::Shl, within, three);
        let lowered = self.binary(Binary::LShr, dword, shift);
        let spare = self.int(DWORD_BITS - bits);
        let raised = self.binary(Binary::Shl, lowered, spare);
        let back = if signed { Binary::AShr } else { Binary::LShr };
        Ok(self.binary(back, raised, spare))
    }
}
