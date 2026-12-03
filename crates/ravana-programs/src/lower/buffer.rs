//! Buffer instructions: cache invalidations, which emit nothing; raw loads
//! and stores of one to four dwords, at the byte their address, scalar
//! offset and descriptor give, an index of a table entry's elements
//! counted in its stride; typed loads and stores of one to four channels
//! at the element their index gives; and loads of a constant buffer's
//! rows. Each goes through the resource its descriptor names.

use super::atomic::atomic;
use super::attempt::Attempt;
use super::descriptor::Need;
use super::operand::UNREAD;
use crate::dxil::{self, Binary, Predicate, op::Operation};
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, Memory, NULL};
use crate::native::ResourceKind;
use crate::trace::{Role, Source};

/// Why a buffer access to the local data share or with tfe is refused.
const LDS_OR_TFE: &str = "a buffer access to LDS or with tfe";

/// Why a buffer access whose descriptor the trace does not follow is
/// refused.
const UNTRACKED: &str = "an untracked buffer";

/// The bit of the host's view word that marks an integer format.
const INTEGER_FORMAT: u32 = 1 << 31;

/// The bit of the host's view word that marks a signed integer format.
const SIGNED_FORMAT: u32 = 1 << 30;

/// The bits of a half.
const HALF_BITS: u32 = 0xFFFF;

/// Why an indexed access whose stride is not a whole number of dwords is
/// refused.
const UNKNOWN_STRIDE: &str = "a structured buffer of unknown stride";

/// Why a typed load at an offset is refused.
const TYPED_LOAD_AT: &str = "a typed buffer load at an offset";

/// Why a typed store of some channels, or at an offset, is refused.
const TYPED_STORE: &str = "a typed buffer store of some channels or at an offset";

/// The source code of the inline constant 0.
const ZERO: u16 = 128;

/// The bytes of a constant buffer's row.
const ROW: u32 = 16;

/// What a buffer instruction moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Access {
    /// Whether it stores.
    store: bool,
    /// How many dwords or channels it moves.
    count: u8,
    /// Whether it moves elements of the view's format.
    typed: bool,
    /// Whether its channels are 16 bits, two a dword.
    d16: bool,
}

/// Where an access goes in its resource: an element and the byte in it,
/// or a byte and nothing.
type At = [dxil::Value; 2];

impl<'a> Attempt<'a> {
    /// Lowers the buffer instruction `op`: a cache invalidation emits
    /// nothing; a raw load or store of one to four dwords, or a typed one
    /// of one to four channels, goes through the resource its descriptor
    /// names, a load written under the guard and a store made only in the
    /// lanes the guard holds in. A load through a constant buffer reads
    /// its rows; a `tbuffer` load decodes the format it names; an atomic
    /// works on its dword.
    ///
    /// # Errors
    ///
    /// Refuses an access to the local data share or with tfe, an access
    /// of another kind by its name, an untracked descriptor, an index of
    /// a stride that is not a whole number of dwords, a typed access at an
    /// offset or a typed store of fewer than four channels, and whatever
    /// the address, the resource or the guard cannot have.
    pub(super) fn buffer(&mut self, op: &Op) -> Result<(), &'static str> {
        let name = op.machine.name();
        if matches!(name, "buffer_gl0_inv" | "buffer_gl1_inv") {
            return Ok(());
        }
        let memory = op.fields.memory.ok_or(name)?;
        if memory.flags.lds || memory.flags.tfe {
            return Err(LDS_OR_TFE);
        }
        if let Some(width) = name.strip_prefix("tbuffer_load_format_") {
            let (d16, width) = match width.strip_prefix("d16_") {
                Some(rest) => (true, rest),
                None => (false, width),
            };
            let count = match width {
                "x" => 1,
                "xy" => 2,
                "xyz" => 3,
                "xyzw" => 4,
                _ => return Err(name),
            };
            let source = self.descriptor(Role::Resource).ok_or(UNTRACKED)?;
            let kind = self.used(source).map(|binding| binding.kind);
            return self.formatted(op, &memory, source, (count, d16), kind);
        }
        if let Some(atomic) = atomic(name) {
            let source = self.descriptor(Role::Resource).ok_or(UNTRACKED)?;
            return self.buffer_atomic(op, &memory, source, atomic);
        }
        let access = access(name).ok_or(name)?;
        let source = self.descriptor(Role::Resource).ok_or(UNTRACKED)?;
        let kind = self.used(source).map(|binding| binding.kind);
        if access.typed {
            return self.typed(op, &memory, source, access, kind);
        }
        if kind == Some(ResourceKind::Cbv) {
            let (index, offset) = self.address(op, &memory)?;
            return self.constant_buffer(op, &memory, source, [index, offset], access.count);
        }
        let Access { store, count, .. } = access;
        let unordered = store || kind == Some(ResourceKind::Uav);
        let (handle, at) = self.raw_place(op, &memory, source, unordered)?;
        let data = memory.data.ok_or(name)?;
        if store {
            let words = (0..count)
                .map(|dword| self.dword(op, data, dword))
                .collect::<Result<Vec<_>, _>>()?;
            let guard = self.guard()?;
            self.guarded(guard, |attempt| {
                attempt.store_raw(handle, at, &words);
            });
            return Ok(());
        }
        let Field::Vector { register, .. } = data else {
            return Err(name);
        };
        let guard = self.guard()?;
        let words = self.load_raw(handle, at, count);
        for (register, word) in (u16::from(register)..).zip(words) {
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// The view and place a raw access `op`, whose memory fields are
    /// `memory`, reaches through the view `source` names, one for writing
    /// where `unordered`: an index adds to the byte through elements of one
    /// byte; through a view picked from the heap with no entry of the
    /// program's, it adds itself times the stride the host's table gives
    /// that slot; through a table entry, or a root view reached by address,
    /// of elements a whole number of dwords long it adds itself times their
    /// size; any other index stays one into a structured view.
    ///
    /// # Errors
    ///
    /// Refuses an index into elements of a size that is not a whole number
    /// of dwords, and returns why the address, the stride or the view
    /// cannot be had.
    pub(super) fn raw_place(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        unordered: bool,
    ) -> Result<(dxil::Value, At), &'static str> {
        let used = self.used(source);
        let (index, mut offset) = self.address(op, memory)?;
        let stride = used.map_or(0, |binding| binding.stride);
        let folded =
            (matches!(source, Source::Loaded { .. }) && used.is_some()) || self.by_address(source);
        let picked = match source {
            Source::Loaded { load, first } if used.is_none() && self.heap_loaded(*load) => {
                Some((*load, *first))
            }
            _ => None,
        };
        let index = if let (Some(index), Some((load, first))) = (index, picked) {
            let stride = self.heap_stride(load, first)?;
            let bytes = self.binary(Binary::Mul, index, stride);
            offset = Some(self.plus(offset, bytes));
            None
        } else {
            index
        };
        let index = match index {
            Some(index) if stride == 1 => {
                offset = Some(self.plus(offset, index));
                None
            }
            Some(_) if stride < 4 || !stride.is_multiple_of(4) => return Err(UNKNOWN_STRIDE),
            Some(index) if folded => {
                let stride = self.int(stride);
                let bytes = self.binary(Binary::Mul, index, stride);
                offset = Some(self.plus(offset, bytes));
                None
            }
            other => other,
        };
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
        Ok((resource.handle, at))
    }

    /// Lowers the typed buffer access `op`, whose memory fields are
    /// `memory`, through the view `source` names, used as `kind`: a load of
    /// `access.count` channels at the element its index gives, 0 without
    /// one, each channel's bits written under the guard; or a store of all
    /// four channels there, made in the lanes the guard holds in. 16-bit
    /// channels are halves two a dword, low first: a float format's taken
    /// from and given as halves, an integer format's, where the host's
    /// table says the view has one, as the value's low 16 bits, extended
    /// by its sign for a signed format.
    ///
    /// # Errors
    ///
    /// Refuses an access at an offset, a store of fewer than four
    /// channels, and whatever the index, the data, the view or the guard
    /// cannot have.
    fn typed(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        access: Access,
        kind: Option<ResourceKind>,
    ) -> Result<(), &'static str> {
        let name = op.machine.name();
        let at_offset = memory.flags.offen
            || memory.offset != 0
            || !matches!(
                memory.soffset,
                None | Some(Field::Scalar { code: NULL, .. } | Field::Inline(ZERO))
            );
        if access.store && (access.count != 4 || at_offset) {
            return Err(TYPED_STORE);
        }
        if at_offset {
            return Err(TYPED_LOAD_AT);
        }
        let unordered = access.store || kind == Some(ResourceKind::Uav);
        let resource = self.resource(source, Need::Typed { unordered })?;
        let index = match (memory.flags.idxen, memory.address[0]) {
            (true, Some(field)) => self.dword(op, field, 0)?,
            (true, None) => return Err(UNREAD),
            (false, _) => self.int(0),
        };
        let data = memory.data.ok_or(name)?;
        let format = match (access.d16, source) {
            (true, Source::Loaded { load, first }) => Some(self.view_word(*load, *first)?),
            _ => None,
        };
        let integer = format.map(|word| self.format_kind(word));
        if access.store {
            let mut channels = Vec::with_capacity(4);
            for channel in 0..4 {
                let value = if access.d16 {
                    let dword = self.dword(op, data, channel / 2)?;
                    self.stored_half(dword, channel & 1 == 1, integer)
                } else {
                    let bits = self.dword(op, data, channel)?;
                    self.float_of(bits)
                };
                channels.push(value);
            }
            let guard = self.guard()?;
            self.guarded(guard, |attempt| {
                attempt.store_typed(resource.handle, index, &channels);
            });
            return Ok(());
        }
        let Field::Vector { register, .. } = data else {
            return Err(name);
        };
        let guard = self.guard()?;
        let element = self.load_typed(resource.handle, index);
        let mut words = Vec::new();
        for channel in 0..u32::from(access.count) {
            let float = self.out.module.extract(self.current, element, channel);
            let bits = self.bits_of(float);
            words.push(if access.d16 {
                self.loaded_half(float, bits, integer)
            } else {
                bits
            });
        }
        if access.d16 {
            words = words
                .chunks(2)
                .map(|pair| match pair {
                    [low, high] => {
                        let sixteen = self.int(16);
                        let raised = self.binary(Binary::Shl, *high, sixteen);
                        self.binary(Binary::Or, *low, raised)
                    }
                    _ => pair[0],
                })
                .collect();
        }
        for (word, register) in words.into_iter().zip(u16::from(register)..) {
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// Whether the host's view `word` says is of an integer format, and of
    /// a signed one, as bits.
    fn format_kind(&mut self, word: dxil::Value) -> [dxil::Value; 2] {
        let zero = self.int(0);
        [INTEGER_FORMAT, SIGNED_FORMAT].map(|bit| {
            let set = self.masked(word, bit);
            self.compare(Predicate::Ne, set, zero)
        })
    }

    /// The channel a 16-bit typed store gives from the high half of
    /// `dword` where `high`, else its low half: the half widened, or where
    /// `integer` says the view has an integer format the half as an
    /// integer, extended by its sign for a signed one, as a float's bits.
    fn stored_half(
        &mut self,
        dword: dxil::Value,
        high: bool,
        integer: Option<[dxil::Value; 2]>,
    ) -> dxil::Value {
        let sixteen = self.int(16);
        let half = if high {
            self.binary(Binary::LShr, dword, sixteen)
        } else {
            self.masked(dword, HALF_BITS)
        };
        let widened = self.widened(half);
        let Some([integer, signed]) = integer else {
            return widened;
        };
        let raised = self.binary(Binary::Shl, half, sixteen);
        let extended = self.binary(Binary::AShr, raised, sixteen);
        let whole = self.select(signed, extended, half);
        let whole = self.float_of(whole);
        self.select(integer, whole, widened)
    }

    /// The half a 16-bit typed load gives of the channel `float` with bits
    /// `bits`: the float narrowed, or where `integer` says the view has an
    /// integer format its low 16 bits.
    fn loaded_half(
        &mut self,
        float: dxil::Value,
        bits: dxil::Value,
        integer: Option<[dxil::Value; 2]>,
    ) -> dxil::Value {
        let narrowed = self.narrowed(float);
        let Some([integer, _]) = integer else {
            return narrowed;
        };
        let low = self.masked(bits, HALF_BITS);
        self.select(integer, low, narrowed)
    }

    /// Lowers the buffer access `op`, whose memory fields are `memory`, as
    /// a load of `count` dwords from the rows of the constant buffer
    /// `source` names, at the byte the index in rows and offset `at` give,
    /// each written under the guard.
    ///
    /// # Errors
    ///
    /// Returns why the buffer or the guard cannot be had.
    fn constant_buffer(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        [index, offset]: [Option<dxil::Value>; 2],
        count: u8,
    ) -> Result<(), &'static str> {
        let name = op.machine.name();
        let resource = self.resource(source, Need::Constant)?;
        let mut byte = offset;
        if let Some(bytes) = resource.offset {
            byte = Some(self.plus(byte, bytes));
        }
        if let Some(index) = index {
            let row = self.int(ROW);
            let rows = self.binary(Binary::Mul, index, row);
            byte = Some(self.plus(byte, rows));
        }
        let byte = byte.unwrap_or_else(|| self.int(0));
        let Some(Field::Vector { register, .. }) = memory.data else {
            return Err(name);
        };
        let guard = self.guard()?;
        for (dword, register) in (0..u32::from(count)).zip(u16::from(register)..) {
            let skip = self.int(4 * dword);
            let at = self.binary(Binary::Add, byte, skip);
            let word = self.constant_dword(resource.handle, at);
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// The four float channels of the element at `index` of the typed
    /// buffer `handle`, loaded in the current block.
    fn load_typed(&mut self, handle: dxil::Value, index: dxil::Value) -> dxil::Value {
        let types = self.out.types;
        let element = self.out.module.result_type(types.float);
        let function = self.out.module.operation(
            Operation::BufferLoad,
            types.float,
            element,
            &[types.handle, types.int, types.int],
        );
        let undefined = self.out.module.undef(types.int);
        self.out.module.call_operation(
            self.current,
            function,
            Operation::BufferLoad,
            &[handle, index, undefined],
        )
    }

    /// Stores the four float `channels` as the element at `index` of the
    /// typed buffer `handle`, in the current block.
    fn store_typed(&mut self, handle: dxil::Value, index: dxil::Value, channels: &[dxil::Value]) {
        let types = self.out.types;
        let function = self.out.module.operation(
            Operation::BufferStore,
            types.float,
            types.void,
            &[
                types.handle,
                types.int,
                types.int,
                types.float,
                types.float,
                types.float,
                types.float,
                types.byte,
            ],
        );
        let undefined = self.out.module.undef(types.int);
        let mask = self.out.module.i8(0xF);
        let mut arguments = vec![handle, index, undefined];
        arguments.extend_from_slice(channels);
        arguments.push(mask);
        self.out
            .module
            .call_operation(self.current, function, Operation::BufferStore, &arguments);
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
    pub(super) fn address(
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
    pub(super) fn store_raw(&mut self, handle: dxil::Value, at: At, words: &[dxil::Value]) {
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

/// What the raw or typed access `name` moves; none for any other buffer
/// instruction.
fn access(name: &str) -> Option<Access> {
    let (store, width) = name
        .strip_prefix("buffer_load_")
        .map(|width| (false, width))
        .or_else(|| {
            name.strip_prefix("buffer_store_")
                .map(|width| (true, width))
        })?;
    let (typed, d16, channels) = if let Some(channels) = width.strip_prefix("format_d16_") {
        (true, true, channels)
    } else if let Some(channels) = width.strip_prefix("format_") {
        (true, false, channels)
    } else {
        (false, false, width)
    };
    let count = match (typed, channels) {
        (false, "dword") | (true, "x") => 1,
        (false, "dwordx2") | (true, "xy") => 2,
        (false, "dwordx3") | (true, "xyz") => 3,
        (false, "dwordx4") | (true, "xyzw") => 4,
        _ => return None,
    };
    Some(Access {
        store,
        count,
        typed,
        d16,
    })
}

/// The channel mask of `count` dwords.
const fn mask(count: u8) -> u8 {
    (1 << count) - 1
}
