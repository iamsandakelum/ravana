//! Buffer instructions: cache invalidations, which emit nothing, and raw
//! loads and stores of one to four dwords through the resource their
//! descriptor names, at the byte their address, scalar offset and
//! descriptor give.

use super::attempt::Attempt;
use super::descriptor::Need;
use super::operand::UNREAD;
use crate::dxil::{self, op::Operation};
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, Memory, NULL};
use crate::native::ResourceKind;
use crate::trace::Role;

/// Why a buffer access to the local data share or with tfe is refused.
const LDS_OR_TFE: &str = "a buffer access to LDS or with tfe";

/// Why a buffer access whose descriptor the trace does not follow is
/// refused.
const UNTRACKED: &str = "an untracked buffer";

/// Why an indexed access whose stride is not a whole number of dwords is
/// refused.
const UNKNOWN_STRIDE: &str = "a structured buffer of unknown stride";

/// The source code of the inline constant 0.
const ZERO: u16 = 128;

/// Where an access goes in its resource: an element and the byte in it,
/// or a byte and nothing.
type At = [dxil::Value; 2];

impl Attempt<'_> {
    /// Lowers the buffer instruction `op`: a cache invalidation emits
    /// nothing; a raw load or store of one to four dwords goes through the
    /// resource its descriptor names, a load written under the guard and a
    /// store made only in the lanes the guard holds in.
    ///
    /// # Errors
    ///
    /// Refuses an access to the local data share or with tfe, an access
    /// of another kind by its name, an untracked descriptor, an index of
    /// a stride that is not a whole number of dwords, and whatever the
    /// address, the resource or the guard cannot have.
    pub(super) fn buffer(&mut self, op: &Op) -> Result<(), &'static str> {
        let name = op.machine.name();
        if matches!(name, "buffer_gl0_inv" | "buffer_gl1_inv") {
            return Ok(());
        }
        let memory = op.fields.memory.ok_or(name)?;
        if memory.flags.lds || memory.flags.tfe {
            return Err(LDS_OR_TFE);
        }
        let (store, count) = raw(name).ok_or(name)?;
        let source = self.descriptor(Role::Resource).ok_or(UNTRACKED)?;
        let used = self.used(source);
        let kind = used.map(|binding| binding.kind);
        if kind == Some(ResourceKind::Cbv) {
            return Err(name);
        }
        let (index, mut offset) = self.address(op, &memory)?;
        let stride = used.map_or(0, |binding| binding.stride);
        let index = match index {
            Some(index) if stride == 1 => {
                offset = Some(self.plus(offset, index));
                None
            }
            Some(_) if stride < 4 || !stride.is_multiple_of(4) => return Err(UNKNOWN_STRIDE),
            other => other,
        };
        let unordered = store || kind == Some(ResourceKind::Uav);
        let need = match index {
            Some(_) => Need::Structured,
            None => Need::Raw { unordered },
        };
        let resource = self.resource(source, need)?;
        if let Some(bytes) = resource.offset {
            offset = Some(self.plus(offset, bytes));
        }
        let offset = offset.unwrap_or_else(|| self.int(0));
        let at = match index {
            Some(index) => [index, offset],
            None => [offset, self.out.module.undef(self.out.types.int)],
        };
        let data = memory.data.ok_or(name)?;
        if store {
            let words = (0..count)
                .map(|dword| self.dword(op, data, dword))
                .collect::<Result<Vec<_>, _>>()?;
            let guard = self.guard()?;
            self.guarded(guard, |attempt| {
                attempt.store_raw(resource.handle, at, &words);
            });
            return Ok(());
        }
        let Field::Vector { register, .. } = data else {
            return Err(name);
        };
        let guard = self.guard()?;
        let words = self.load_raw(resource.handle, at, count);
        for (register, word) in (u16::from(register)..).zip(words) {
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// The index and byte offset the address of `op`, whose memory fields
    /// are `memory`, gives: the index from the first address VGPR when it
    /// has one; the offset the immediate, the next address VGPR when it
    /// has one, and the scalar offset unless that is the null SGPR or 0,
    /// none when all are 0.
    ///
    /// # Errors
    ///
    /// Returns why a register it reads is missing.
    fn address(
        &mut self,
        op: &Op,
        memory: &Memory,
    ) -> Result<(Option<dxil::Value>, Option<dxil::Value>), &'static str> {
        let vgpr = |attempt: &mut Self, dword| match memory.address[0] {
            Some(field) => attempt.dword(op, field, dword),
            None => Err(UNREAD),
        };
        let index = if memory.flags.idxen {
            Some(vgpr(self, 0)?)
        } else {
            None
        };
        let mut offset = (memory.offset != 0).then(|| self.int(memory.offset.cast_unsigned()));
        if memory.flags.offen {
            let vector = vgpr(self, u8::from(memory.flags.idxen))?;
            offset = Some(self.plus(offset, vector));
        }
        match memory.soffset {
            None | Some(Field::Scalar { code: NULL, .. } | Field::Inline(ZERO)) => {}
            Some(field) => {
                let scalar = self.dword(op, field, 0)?;
                offset = Some(self.plus(offset, scalar));
            }
        }
        Ok((index, offset))
    }

    /// The `count` dwords at `at` of the buffer `handle`, loaded in the
    /// current block.
    pub(super) fn load_raw(&mut self, handle: dxil::Value, at: At, count: u8) -> Vec<dxil::Value> {
        let types = self.out.types;
        let words = self.out.module.result_type(types.int);
        let function = self.out.module.operation(
            Operation::RawBufferLoad,
            types.int,
            words,
            &[types.handle, types.int, types.int, types.byte, types.int],
        );
        let mask = self.out.module.i8(mask(count));
        let align = self.int(4);
        let loaded = self.out.module.call_operation(
            self.current,
            function,
            Operation::RawBufferLoad,
            &[handle, at[0], at[1], mask, align],
        );
        (0..u32::from(count))
            .map(|dword| self.out.module.extract(self.current, loaded, dword))
            .collect()
    }

    /// Stores `words`, one to four, at `at` of the buffer `handle`, in the
    /// current block.
    fn store_raw(&mut self, handle: dxil::Value, at: At, words: &[dxil::Value]) {
        let types = self.out.types;
        let function = self.out.module.operation(
            Operation::RawBufferStore,
            types.int,
            types.void,
            &[
                types.handle,
                types.int,
                types.int,
                types.int,
                types.int,
                types.int,
                types.int,
                types.byte,
                types.int,
            ],
        );
        let undef = self.out.module.undef(types.int);
        let mut values = [undef; 4];
        for (value, &word) in values.iter_mut().zip(words) {
            *value = word;
        }
        let count = u8::try_from(words.len()).unwrap_or(4);
        let mask = self.out.module.i8(mask(count));
        let align = self.int(4);
        let [first, second, third, fourth] = values;
        self.out.module.call_operation(
            self.current,
            function,
            Operation::RawBufferStore,
            &[
                handle, at[0], at[1], first, second, third, fourth, mask, align,
            ],
        );
    }
}

/// Whether the raw access `name` stores, and how many dwords it moves;
/// none for any other buffer instruction.
fn raw(name: &str) -> Option<(bool, u8)> {
    let (store, width) = name
        .strip_prefix("buffer_load_")
        .map(|width| (false, width))
        .or_else(|| {
            name.strip_prefix("buffer_store_")
                .map(|width| (true, width))
        })?;
    let count = match width {
        "dword" => 1,
        "dwordx2" => 2,
        "dwordx3" => 3,
        "dwordx4" => 4,
        _ => return None,
    };
    Some((store, count))
}

/// The channel mask of `count` dwords.
const fn mask(count: u8) -> u8 {
    (1 << count) - 1
}
