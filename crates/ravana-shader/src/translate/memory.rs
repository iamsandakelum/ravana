//! Memory: the game's memory through Ravana's page directory, buffers by
//! their descriptors with the console's range checks, and the local data
//! share as group-shared memory.
//!
//! A translated program finds game memory through a directory of 64 KiB
//! pages: entry `p` at byte `8p` holds the resource heap index of a raw
//! buffer view and the byte offset of page `p` in it. Index 0 is a view
//! of nothing, which reads zero and drops writes. An access is found by
//! its first page and runs on in the same view, so memory a buffer covers
//! must be contiguous in one view.

use super::{Refusal, Translator, split};
use crate::dxil::op::{BARRIER_GROUP_SHARED, Operation};
use crate::dxil::{Atomic, Binary, Cast, Predicate, Type, Value};
use crate::isa::{Encoding, Instruction, Op, bits, byte, half};

/// The context dword holding the directory's resource heap index.
pub(super) const DIRECTORY_SLOT: u32 = 32;

/// The context dword holding the resource heap index of the sampled
/// bitmap: a bit per resource heap index, set by the programs that read
/// the view group starting there, so Ravana knows which textures are in
/// use.
pub(super) const SAMPLED_SLOT: u32 = 33;

/// The DXIL code of an atomic `or`.
const ATOMIC_OR: u32 = 2;

/// The context dwords holding the game memory address of the program's
/// code, low half first: programs read constant tables placed after their
/// code relative to `s_getpc_b64`.
pub(super) const CODE_SLOT: u32 = 34;

/// The bits of a directory page's offset.
const PAGE_BITS: u64 = 16;

/// How many pages the directory covers: 128 GiB.
const PAGES: u64 = 1 << 21;

/// The scalar field value that names no register.
const NO_REGISTER: u8 = 125;

/// The other scalar base that means none: `exec_hi`.
const NO_BASE: u8 = 0x7F;

/// A buffer descriptor's fields.
#[derive(Debug, Clone, Copy)]
pub(super) struct Descriptor {
    /// The base address.
    base: Value,
    /// The record stride in bytes.
    stride: Value,
    /// The number of records, or bytes for raw buffers.
    records: Value,
    /// The range check mode: 0 structured with offset, 1 structured, 2 only
    /// an empty buffer, 3 raw.
    check: Value,
    /// Whether the lane's index in the wave adds to the record index.
    add_lane: Value,
    /// The element format; 0 marks a buffer bound to nothing.
    pub(super) format: Value,
    /// The source of each of the four result channels, three bits each.
    pub(super) selects: Value,
}

/// Where one half's buffer access lands.
#[derive(Debug, Clone, Copy)]
pub(super) struct BufferPlace {
    /// The view holding the memory.
    pub(super) handle: Value,
    /// The byte offset of the access in the view.
    pub(super) start: Value,
    /// The buffer's descriptor.
    pub(super) descriptor: Descriptor,
    /// The record index.
    index: Value,
    /// The byte offset within the record.
    offset: Value,
    /// The byte offset in the buffer: the record's plus the offset in it.
    within: Value,
    /// The scalar register's byte offset, added to the base.
    scalar_offset: Value,
    /// The game address of the access.
    pub(super) address: Value,
}

/// How a buffer or global atomic changes memory.
#[derive(Debug, Clone, Copy)]
enum MemoryAtomic {
    /// By the PC's atomic operation of this code.
    Direct(u32),
    /// By comparing and swapping.
    CompareSwap,
    /// To the float minimum or, with `true`, maximum of memory and data.
    Float(bool),
}

/// A data share atomic, by what it makes of the old value.
#[derive(Debug, Clone, Copy)]
enum SharedAtomic {
    /// One the PC does as it is.
    Direct(Atomic),
    /// Stores the second data value where the old one equals the first.
    CompareStore,
    /// The data minus the old value.
    ReverseSubtract,
    /// The old value plus one, wrapping to zero at the data.
    Increment,
    /// The old value minus one, wrapping to the data at zero and above it.
    Decrement,
    /// The old value with the first data's bits cleared and the second's set.
    MaskOr,
}

/// How many dwords a memory opcode moves, by its name.
fn dwords_of(name: &str) -> u32 {
    if name.ends_with("x4") || name.ends_with("b128") {
        4
    } else if name.ends_with("x3") || name.ends_with("b96") {
        3
    } else if name.ends_with("x2") || name.ends_with("b64") {
        2
    } else if name.ends_with("x8") {
        8
    } else if name.ends_with("x16") {
        16
    } else {
        1
    }
}

impl Translator<'_> {
    /// The view handle and byte offset of game memory at the `i64`
    /// `address`; `varying` when lanes may differ.
    pub(super) fn locate(&mut self, address: Value, varying: bool) -> (Value, Value) {
        let types = self.types;
        let shift = self.long(PAGE_BITS);
        let page = self.binary(Binary::LShr, address, shift);
        let limit = self.long(PAGES);
        let inside = self.compare(Predicate::ULt, page, limit);
        let page = self.cast(Cast::Trunc, page, types.int);
        let zero = self.int(0);
        let page = self.select(inside, page, zero);
        let eight = self.int(8);
        let entry_offset = self.binary(Binary::Mul, page, eight);
        let result = self.module.result_type(types.int);
        let undef = self.module.undef(types.int);
        let mask = self.module.i8(3);
        let alignment = self.int(8);
        let directory = self.directory;
        let entry = self.call(
            Operation::RawBufferLoad,
            types.int,
            result,
            &[types.handle, types.int, types.int, types.byte, types.int],
            &[directory, entry_offset, undef, mask, alignment],
        );
        let view = self.module.extract(self.block, entry, 0);
        let base = self.module.extract(self.block, entry, 1);
        let view = self.select(inside, view, zero);
        let handle = self.heap_buffer(view, varying);
        let low = self.cast(Cast::Trunc, address, types.int);
        let page_mask = self.int(0xFFFF);
        let within = self.binary(Binary::And, low, page_mask);
        (handle, self.binary(Binary::Add, base, within))
    }

    /// Notes in the sampled bitmap that the view group at resource heap
    /// index `index` was read: its bit is set with an atomic only while it
    /// is clear, and once a block for the same index.
    pub(super) fn mark_sampled(&mut self, index: Value) {
        let block = self.block;
        if self.marked.contains(&(block, index)) {
            return;
        }
        self.marked.push((block, index));
        let types = self.types;
        let five = self.int(5);
        let word = self.binary(Binary::LShr, index, five);
        let four = self.int(4);
        let offset = self.binary(Binary::Mul, word, four);
        let low_bits = self.int(31);
        let low = self.binary(Binary::And, index, low_bits);
        let one = self.int(1);
        let bit = self.binary(Binary::Shl, one, low);
        let sampled = self.sampled;
        let zero = self.int(0);
        let loaded = self
            .load_dwords(sampled, offset, 1)
            .into_iter()
            .next()
            .unwrap_or(zero);
        let held = self.binary(Binary::And, loaded, bit);
        let clear = self.compare(Predicate::Eq, held, zero);
        let parameters = [
            types.handle,
            types.int,
            types.int,
            types.int,
            types.int,
            types.int,
        ];
        let _ = self.guarded_value(clear, types.int, |translator| {
            let undef = translator.module.undef(types.int);
            let code = translator.int(ATOMIC_OR);
            translator.call(
                Operation::AtomicBinOp,
                types.int,
                types.int,
                &parameters,
                &[sampled, code, offset, undef, undef, bit],
            )
        });
    }

    /// Loads `count` dwords, at most four, at `offset` of view `handle`.
    pub(super) fn load_dwords(&mut self, handle: Value, offset: Value, count: u32) -> Vec<Value> {
        let types = self.types;
        let result = self.module.result_type(types.int);
        let undef = self.module.undef(types.int);
        let mask = self
            .module
            .i8(u8::try_from((1_u32 << count) - 1).unwrap_or(0xF));
        let alignment = self.int(4);
        let loaded = self.call(
            Operation::RawBufferLoad,
            types.int,
            result,
            &[types.handle, types.int, types.int, types.byte, types.int],
            &[handle, offset, undef, mask, alignment],
        );
        (0..count)
            .map(|index| self.module.extract(self.block, loaded, index))
            .collect()
    }

    /// Stores `values`, at most four dwords, at `offset` of view `handle`.
    pub(super) fn store_dwords(&mut self, handle: Value, offset: Value, values: &[Value]) {
        let types = self.types;
        let undef = self.module.undef(types.int);
        let mut slots = [undef; 4];
        for (slot, &value) in slots.iter_mut().zip(values) {
            *slot = value;
        }
        let mask = self
            .module
            .i8(u8::try_from((1_u32 << values.len()) - 1).unwrap_or(0xF));
        let alignment = self.int(4);
        self.call(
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
            &[
                handle, offset, undef, slots[0], slots[1], slots[2], slots[3], mask, alignment,
            ],
        );
    }

    /// Replaces the dword at `offset` of view `handle` by what `change`
    /// makes of it, compare-and-exchanging until no other lane wrote the
    /// dword in between; the dword as it was.
    pub(super) fn swap_dword(
        &mut self,
        handle: Value,
        offset: Value,
        change: impl FnOnce(&mut Self, Value) -> Value,
    ) -> Value {
        let types = self.types;
        let guess = self
            .load_dwords(handle, offset, 1)
            .into_iter()
            .next()
            .unwrap_or_else(|| self.int(0));
        let start = self.block;
        let header = self.module.block();
        let done = self.module.block();
        self.module.jump(start, header);
        self.ssa.connect(start, header);
        self.block = header;
        let old = self.module.phi(header, types.int);
        let new = change(self, old);
        let undef = self.module.undef(types.int);
        let parameters = [
            types.handle,
            types.int,
            types.int,
            types.int,
            types.int,
            types.int,
        ];
        let seen = self.call(
            Operation::AtomicCompareExchange,
            types.int,
            types.int,
            &parameters,
            &[handle, offset, undef, undef, old, new],
        );
        let stored = self.compare(Predicate::Eq, seen, old);
        let tail = self.block;
        self.module.branch(tail, stored, done, header);
        self.module.incoming(old, guess, start);
        self.module.incoming(old, seen, tail);
        self.ssa.connect(tail, header);
        self.ssa.connect(tail, done);
        self.ssa.seal(&mut self.module, header);
        self.ssa.seal(&mut self.module, done);
        self.block = done;
        old
    }

    /// Runs `body` only in lanes where `condition` holds, in blocks of its
    /// own, which keep what they find of the active lanes to themselves;
    /// the `ty` value it gives, zero in other lanes.
    pub(super) fn guarded_value(
        &mut self,
        condition: Value,
        ty: Type,
        body: impl FnOnce(&mut Self) -> Value,
    ) -> Value {
        let start = self.block;
        let active = self.active;
        let then = self.module.block();
        let rest = self.module.block();
        self.module.branch(start, condition, then, rest);
        self.ssa.connect(start, then);
        self.ssa.connect(start, rest);
        self.ssa.seal(&mut self.module, then);
        self.block = then;
        let value = body(self);
        let finished = self.block;
        self.module.jump(finished, rest);
        self.ssa.connect(finished, rest);
        self.ssa.seal(&mut self.module, rest);
        self.block = rest;
        self.active = active;
        let phi = self.module.phi(rest, ty);
        let zero = self.module.null(ty);
        self.module.incoming(phi, value, finished);
        self.module.incoming(phi, zero, start);
        phi
    }

    /// Runs `body` only in lanes where `condition` holds, in blocks of its
    /// own, which keep what they find of the active lanes to themselves;
    /// the values of types `types` it gives, zero in other lanes.
    pub(super) fn guarded_values(
        &mut self,
        condition: Value,
        types: &[Type],
        body: impl FnOnce(&mut Self) -> Vec<Value>,
    ) -> Vec<Value> {
        let start = self.block;
        let active = self.active;
        let then = self.module.block();
        let rest = self.module.block();
        self.module.branch(start, condition, then, rest);
        self.ssa.connect(start, then);
        self.ssa.connect(start, rest);
        self.ssa.seal(&mut self.module, then);
        self.block = then;
        let values = body(self);
        let finished = self.block;
        self.module.jump(finished, rest);
        self.ssa.connect(finished, rest);
        self.ssa.seal(&mut self.module, rest);
        self.block = rest;
        self.active = active;
        types
            .iter()
            .zip(&values)
            .map(|(&ty, &value)| {
                let phi = self.module.phi(rest, ty);
                let zero = self.module.null(ty);
                self.module.incoming(phi, value, finished);
                self.module.incoming(phi, zero, start);
                phi
            })
            .collect()
    }

    /// Runs `body` only in lanes where `condition` holds, in blocks of
    /// their own, which keep what they find of the active lanes to
    /// themselves.
    pub(super) fn guarded(&mut self, condition: Value, body: impl FnOnce(&mut Self)) {
        let active = self.active;
        let then = self.module.block();
        let rest = self.module.block();
        self.module.branch(self.block, condition, then, rest);
        self.ssa.connect(self.block, then);
        self.ssa.connect(self.block, rest);
        self.ssa.seal(&mut self.module, then);
        self.block = then;
        body(self);
        self.module.jump(self.block, rest);
        self.ssa.connect(self.block, rest);
        self.ssa.seal(&mut self.module, rest);
        self.block = rest;
        self.active = active;
    }

    /// Lowers a scalar memory load.
    pub(super) fn lower_scalar_memory(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Result<(), Refusal> {
        let name = op.name;
        if name.starts_with("s_dcache") || name.starts_with("s_gl1") {
            return Ok(());
        }
        let buffer = name.starts_with("s_buffer_load_dword");
        if !buffer && !name.starts_with("s_load_dword") {
            return Err(Refusal::Opcode(name));
        }
        let (first, second) = (instruction.words[0], instruction.words[1]);
        let base_register = byte(first, 0, 6) * 2;
        let data = byte(first, 6, 7);
        let immediate = (bits(second, 0, 21).cast_signed() << 11) >> 11;
        let register = byte(second, 25, 7);
        let mut offset = self.int(immediate.cast_unsigned());
        if register != NO_REGISTER {
            let extra = self.scalar(register);
            offset = self.binary(Binary::Add, offset, extra);
        }
        let mask = self.int(!3);
        let offset = self.binary(Binary::And, offset, mask);
        let count = dwords_of(name);
        let (address, limit) = if buffer {
            let descriptor = self.descriptor(base_register);
            let size = self.descriptor_bytes(&descriptor);
            (descriptor.base, Some(size))
        } else {
            let base = self.scalar_pair(base_register);
            let base_mask = self.long((1 << 48) - 1);
            (self.binary(Binary::And, base, base_mask), None)
        };
        let long = self.types.long;
        let wide_offset = self.cast(Cast::SExt, offset, long);
        let target = self.binary(Binary::Add, address, wide_offset);
        let (handle, start) = self.locate(target, false);
        let mut loaded = Vec::new();
        for chunk in 0..count.div_ceil(4) {
            let shift = self.int(chunk * 16);
            let at = self.binary(Binary::Add, start, shift);
            loaded.extend(self.load_dwords(handle, at, (count - chunk * 4).min(4)));
        }
        for (index, value) in (0_u32..).zip(loaded) {
            let value = if let Some(size) = limit {
                let end = self.int(index * 4 + 4);
                let reach = self.binary(Binary::Add, offset, end);
                let inside = self.compare(Predicate::ULe, reach, size);
                let zero = self.int(0);
                self.select(inside, value, zero)
            } else {
                value
            };
            self.set_scalar(data.wrapping_add(u8::try_from(index).unwrap_or(0)), value);
        }
        Ok(())
    }

    /// The buffer descriptor in the four scalar registers from `register`.
    fn descriptor(&mut self, register: u8) -> Descriptor {
        let words: Vec<Value> = (0..4)
            .map(|index| self.scalar(register.wrapping_add(index)))
            .collect();
        let base_high_mask = self.int(0xFFFF);
        let high = self.binary(Binary::And, words[1], base_high_mask);
        let base = self.join(words[0], high);
        let sixteen = self.int(16);
        let stride = self.binary(Binary::LShr, words[1], sixteen);
        let stride_mask = self.int(0x3FFF);
        let stride = self.binary(Binary::And, stride, stride_mask);
        let twenty_eight = self.int(28);
        let check = self.binary(Binary::LShr, words[3], twenty_eight);
        let three = self.int(3);
        let check = self.binary(Binary::And, check, three);
        let twenty_three = self.int(23);
        let add_lane = self.binary(Binary::LShr, words[3], twenty_three);
        let one = self.int(1);
        let add_lane = self.binary(Binary::And, add_lane, one);
        let twelve = self.int(12);
        let format = self.binary(Binary::LShr, words[3], twelve);
        let format_mask = self.int(0x7F);
        let format = self.binary(Binary::And, format, format_mask);
        let select_mask = self.int(0xFFF);
        let selects = self.binary(Binary::And, words[3], select_mask);
        Descriptor {
            base,
            stride,
            records: words[2],
            check,
            add_lane,
            format,
            selects,
        }
    }

    /// The bytes a descriptor covers for scalar loads: its records, times
    /// its stride when it has one.
    fn descriptor_bytes(&mut self, descriptor: &Descriptor) -> Value {
        let zero = self.int(0);
        let raw = self.compare(Predicate::Eq, descriptor.stride, zero);
        let scaled = self.binary(Binary::Mul, descriptor.records, descriptor.stride);
        self.select(raw, descriptor.records, scaled)
    }

    /// Lowers a buffer or global memory instruction.
    pub(super) fn lower_vector_memory(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Result<(), Refusal> {
        let name = op.name;
        if name.starts_with("buffer_gl") {
            return Ok(());
        }
        if instruction.encoding == Encoding::Global {
            if name.contains("addtid") {
                return Err(Refusal::Opcode(name));
            }
            if bits(instruction.words[0], 13, 1) != 0 {
                return Err(Refusal::Feature("global loads to the data share"));
            }
        }
        if name.contains("_format_") {
            return self.lower_typed(instruction, name);
        }
        if name.contains("_atomic_") {
            for half in 0..self.halves {
                self.memory_atomic(instruction, name, half)?;
            }
            return Ok(());
        }
        if instruction.encoding == Encoding::Global && self.narrow_global(instruction, name) {
            return Ok(());
        }
        if instruction.encoding == Encoding::Mubuf && self.narrow_buffer(instruction, name)? {
            return Ok(());
        }
        let load = name.contains("load_dword");
        let store = name.contains("store_dword");
        if !load && !store {
            return Err(Refusal::Opcode(name));
        }
        for half in 0..self.halves {
            if instruction.encoding == Encoding::Global {
                self.global_access(instruction, name, load, half);
            } else {
                self.buffer_access(instruction, name, load, half)?;
            }
        }
        Ok(())
    }

    /// Where one half's buffer access lands. Bit 16 marks loads to the
    /// data share in the untyped encoding only: the typed one keeps an
    /// opcode bit there.
    pub(super) fn buffer_place(
        &mut self,
        instruction: &Instruction,
        half: u8,
    ) -> Result<BufferPlace, Refusal> {
        let (first, second) = (instruction.words[0], instruction.words[1]);
        let to_data_share = instruction.encoding == Encoding::Mubuf && bits(first, 16, 1) != 0;
        if to_data_share || bits(second, 23, 1) != 0 {
            return Err(Refusal::Feature(
                "buffer loads to the data share and with feedback",
            ));
        }
        let (offset_enabled, index_enabled) = (bits(first, 12, 1) != 0, bits(first, 13, 1) != 0);
        let address_register = byte(second, 0, 8);
        let descriptor = self.descriptor(byte(second, 16, 5) * 4);
        let scalar_offset = self.source(half_field(second, 24), crate::isa::Ty::U32, 0, 0)?;
        let mut index = if index_enabled {
            self.vgpr(address_register, half)
        } else {
            self.int(0)
        };
        let lane_index = self.console_lane(half);
        let zero = self.int(0);
        let add_lane = self.compare(Predicate::Ne, descriptor.add_lane, zero);
        let lane_term = self.select(add_lane, lane_index, zero);
        index = self.binary(Binary::Add, index, lane_term);
        let vector_offset = if offset_enabled {
            self.vgpr(address_register.wrapping_add(u8::from(index_enabled)), half)
        } else {
            self.int(0)
        };
        let immediate = self.int(bits(first, 0, 12));
        let offset = self.binary(Binary::Add, vector_offset, immediate);
        let scaled = self.binary(Binary::Mul, index, descriptor.stride);
        let within = self.binary(Binary::Add, scaled, offset);
        let shifted = self.binary(Binary::Add, within, scalar_offset);
        let long = self.types.long;
        let shifted = self.cast(Cast::ZExt, shifted, long);
        let address = self.binary(Binary::Add, descriptor.base, shifted);
        let (handle, start) = self.locate(address, true);
        Ok(BufferPlace {
            handle,
            start,
            descriptor,
            index,
            offset,
            within,
            scalar_offset,
            address,
        })
    }

    /// Whether a buffer's descriptor binds it to nothing, so untyped
    /// accesses neither read nor write: its format is 0.
    pub(super) fn unbound(&mut self, descriptor: &Descriptor) -> Value {
        let zero = self.int(0);
        self.compare(Predicate::Eq, descriptor.format, zero)
    }

    /// One half's buffer load or store.
    fn buffer_access(
        &mut self,
        instruction: &Instruction,
        name: &str,
        load: bool,
        half: u8,
    ) -> Result<(), Refusal> {
        let data = byte(instruction.words[1], 8, 8);
        let place = self.buffer_place(instruction, half)?;
        let (handle, start) = (place.handle, place.start);
        let zero = self.int(0);
        let count = dwords_of(name);
        let unbound = self.unbound(&place.descriptor);
        let outside: Vec<Value> = (0..count)
            .map(|dword| {
                let end = self.int(dword * 4 + 4);
                let beyond = self.out_of_range(&place, end);
                self.binary(Binary::Or, beyond, unbound)
            })
            .collect();
        if load {
            let loaded = self.load_dwords(handle, start, count);
            for (dword, value) in (0_u8..).zip(loaded) {
                let value = self.select(outside[usize::from(dword)], zero, value);
                self.set_vgpr(data.wrapping_add(dword), half, value);
            }
        } else {
            for dword in 0..count {
                let value = self.vgpr(data.wrapping_add(u8::try_from(dword).unwrap_or(0)), half);
                let active = self.active(half);
                let yes = self.module.bool(true);
                let inside = self.binary(Binary::Xor, outside[dword as usize], yes);
                let condition = self.binary(Binary::And, active, inside);
                let four = self.int(dword * 4);
                let at = self.binary(Binary::Add, start, four);
                self.guarded(condition, |translator| {
                    translator.store_dwords(handle, at, &[value]);
                });
            }
        }
        Ok(())
    }

    /// Whether an access at `place` reaching `end` bytes past its start is
    /// out of the descriptor's range. Raw buffers count the scalar offset
    /// against their size; a buffer checked only for being empty is out of
    /// range when it has no records.
    pub(super) fn out_of_range(&mut self, place: &BufferPlace, end: Value) -> Value {
        let descriptor = &place.descriptor;
        let structured = self.compare(Predicate::UGe, place.index, descriptor.records);
        let beyond_stride = self.compare(Predicate::UGe, place.offset, descriptor.stride);
        let with_offset = self.binary(Binary::Or, structured, beyond_stride);
        let long = self.types.long;
        let [within, scalar_offset, end, records] =
            [place.within, place.scalar_offset, end, descriptor.records]
                .map(|term| self.cast(Cast::ZExt, term, long));
        let reach = self.binary(Binary::Add, within, scalar_offset);
        let reach = self.binary(Binary::Add, reach, end);
        let raw = self.compare(Predicate::UGt, reach, records);
        let zero = self.int(0);
        let empty = self.compare(Predicate::Eq, descriptor.records, zero);
        let [one, three] = [1, 3].map(|mode| self.int(mode));
        let is_zero = self.compare(Predicate::Eq, descriptor.check, zero);
        let is_one = self.compare(Predicate::Eq, descriptor.check, one);
        let is_three = self.compare(Predicate::Eq, descriptor.check, three);
        let raw_or_empty = self.select(is_three, raw, empty);
        let structured_or = self.select(is_one, structured, raw_or_empty);
        self.select(is_zero, with_offset, structured_or)
    }

    /// Where one half's global access lands: the view and the byte offset
    /// in it.
    fn global_place(&mut self, instruction: &Instruction, half: u8) -> (Value, Value) {
        let address = self.global_address(instruction, half);
        self.locate(address, true)
    }

    /// The 64-bit game address one half's global access names. Both `off`
    /// encodings of the scalar base give a 64-bit vector address.
    pub(super) fn global_address(&mut self, instruction: &Instruction, half: u8) -> Value {
        let (first, second) = (instruction.words[0], instruction.words[1]);
        let address_register = byte(second, 0, 8);
        let scalar_register = byte(second, 16, 7);
        let immediate = i64::from((bits(first, 0, 12).cast_signed() << 20) >> 20);
        let long = self.types.long;
        let address = if matches!(scalar_register, NO_REGISTER | NO_BASE) {
            let low = self.vgpr(address_register, half);
            let high = self.vgpr(address_register.wrapping_add(1), half);
            self.join(low, high)
        } else {
            let base = self.scalar_pair(scalar_register);
            let offset = self.vgpr(address_register, half);
            let offset = self.cast(Cast::ZExt, offset, long);
            self.binary(Binary::Add, base, offset)
        };
        let immediate = self.long(immediate.cast_unsigned());
        self.binary(Binary::Add, address, immediate)
    }

    /// One half's global load or store.
    fn global_access(&mut self, instruction: &Instruction, name: &str, load: bool, half: u8) {
        let second = instruction.words[1];
        let data = byte(second, 8, 8);
        let destination = byte(second, 24, 8);
        let (handle, start) = self.global_place(instruction, half);
        let count = dwords_of(name);
        if load {
            let loaded = self.load_dwords(handle, start, count);
            for (dword, value) in (0_u8..).zip(loaded) {
                self.set_vgpr(destination.wrapping_add(dword), half, value);
            }
        } else {
            let values: Vec<Value> = (0..count)
                .map(|dword| self.vgpr(data.wrapping_add(u8::try_from(dword).unwrap_or(0)), half))
                .collect();
            let active = self.active(half);
            self.guarded(active, |translator| {
                translator.store_dwords(handle, start, &values);
            });
        }
    }

    /// One half's buffer or global atomic on 32-bit integers or floats,
    /// giving the memory's old value to the data register, or to the
    /// destination for global ones, when asked. Lanes out of a buffer's
    /// range neither change memory nor read it, and get zero.
    fn memory_atomic(
        &mut self,
        instruction: &Instruction,
        name: &'static str,
        half: u8,
    ) -> Result<(), Refusal> {
        let stem = name
            .trim_start_matches("buffer_atomic_")
            .trim_start_matches("global_atomic_");
        let atomic = match stem {
            "add" | "sub" => MemoryAtomic::Direct(0),
            "and" => MemoryAtomic::Direct(1),
            "or" => MemoryAtomic::Direct(2),
            "xor" => MemoryAtomic::Direct(3),
            "smin" => MemoryAtomic::Direct(4),
            "smax" => MemoryAtomic::Direct(5),
            "umin" => MemoryAtomic::Direct(6),
            "umax" => MemoryAtomic::Direct(7),
            "swap" => MemoryAtomic::Direct(8),
            "cmpswap" => MemoryAtomic::CompareSwap,
            "fmin" => MemoryAtomic::Float(false),
            "fmax" => MemoryAtomic::Float(true),
            _ => return Err(Refusal::Opcode(name)),
        };
        let (first, second) = (instruction.words[0], instruction.words[1]);
        let data = byte(second, 8, 8);
        let yes = self.module.bool(true);
        let (handle, start, inside, returning, target) = if instruction.encoding == Encoding::Global
        {
            let (handle, start) = self.global_place(instruction, half);
            (
                handle,
                start,
                yes,
                bits(first, 16, 1) != 0,
                byte(second, 24, 8),
            )
        } else {
            let place = self.buffer_place(instruction, half)?;
            let four = self.int(4);
            let beyond = self.out_of_range(&place, four);
            let unbound = self.unbound(&place.descriptor);
            let outside = self.binary(Binary::Or, beyond, unbound);
            let inside = self.binary(Binary::Xor, outside, yes);
            (
                place.handle,
                place.start,
                inside,
                bits(first, 14, 1) != 0,
                data,
            )
        };
        let value = self.vgpr(data, half);
        let value = if stem == "sub" {
            let zero = self.int(0);
            self.binary(Binary::Sub, zero, value)
        } else {
            value
        };
        let compare = if matches!(atomic, MemoryAtomic::CompareSwap) {
            self.vgpr(data.wrapping_add(1), half)
        } else {
            value
        };
        let active = self.active(half);
        let condition = self.binary(Binary::And, active, inside);
        let types = self.types;
        let parameters = [
            types.handle,
            types.int,
            types.int,
            types.int,
            types.int,
            types.int,
        ];
        let old = self.guarded_value(condition, types.int, |translator| {
            let undef = translator.module.undef(types.int);
            match atomic {
                MemoryAtomic::Direct(code) => {
                    let code = translator.int(code);
                    translator.call(
                        Operation::AtomicBinOp,
                        types.int,
                        types.int,
                        &parameters,
                        &[handle, code, start, undef, undef, value],
                    )
                }
                MemoryAtomic::CompareSwap => translator.call(
                    Operation::AtomicCompareExchange,
                    types.int,
                    types.int,
                    &parameters,
                    &[handle, start, undef, undef, compare, value],
                ),
                MemoryAtomic::Float(max) => {
                    translator.swap_dword(handle, start, |translator, old| {
                        translator.float_pick(old, value, max)
                    })
                }
            }
        });
        if returning {
            self.set_vgpr(target, half, old);
        }
        Ok(())
    }

    /// The group-shared array standing for the local data share, made the
    /// first time.
    fn data_share(&mut self) -> Result<(Value, u32), Refusal> {
        let dwords = self.program.lds_bytes.div_ceil(4).max(1);
        if let Some(found) = self.shared {
            return Ok((found, dwords));
        }
        if self.program.lds_bytes == 0 {
            return Err(Refusal::Feature("data share use without a size"));
        }
        let int = self.types.int;
        let ty = self.module.array(u64::from(dwords), int);
        let global = self.module.global("ravana.lds", ty, 3, None);
        self.shared = Some(global);
        Ok((global, dwords))
    }

    /// The address of dword `index` of the data share, clamped into it, and
    /// whether it was inside.
    fn shared_element(&mut self, index: Value) -> Result<(Value, Value), Refusal> {
        let (array, dwords) = self.data_share()?;
        let limit = self.int(dwords);
        let inside = self.compare(Predicate::ULt, index, limit);
        let zero = self.int(0);
        let clamped = self.select(inside, index, zero);
        let element = self.module.element(self.block, array, &[zero, clamped]);
        Ok((element, inside))
    }

    /// Lowers a data share instruction.
    pub(super) fn lower_data_share(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Result<(), Refusal> {
        let name = op.name;
        if bits(instruction.words[0], 17, 1) != 0 {
            return Err(Refusal::Feature("global data share"));
        }
        if name.contains("_src2_") {
            return Err(Refusal::Opcode(name));
        }
        match name {
            "ds_swizzle_b32" => return self.swizzle(instruction),
            "ds_bpermute_b32" => return self.backward_permute(instruction),
            "ds_permute_b32" => return Err(Refusal::Opcode(name)),
            _ => {}
        }
        if let (Some(split::Trade::Order), Some(upper)) = (self.trade(), self.upper) {
            return self.data_share_in_turn(instruction, name, upper);
        }
        for half in 0..self.halves {
            self.data_share_half(instruction, name, half)?;
        }
        Ok(())
    }

    /// Lowers a data share instruction whose lanes in both halves of a wave
    /// may reach the same place, each half on a PC wave of its own, `upper`
    /// telling which: the lower half's first, then, past a barrier, the
    /// upper's, as the console's higher lanes land last.
    fn data_share_in_turn(
        &mut self,
        instruction: &Instruction,
        name: &'static str,
        upper: Value,
    ) -> Result<(), Refusal> {
        let yes = self.module.bool(true);
        let lower = self.binary(Binary::Xor, upper, yes);
        let mut first = Ok(());
        self.guarded(lower, |translator| {
            first = translator.data_share_half(instruction, name, 0);
        });
        first?;
        self.barrier(BARRIER_GROUP_SHARED);
        let mut second = Ok(());
        self.guarded(upper, |translator| {
            second = translator.data_share_half(instruction, name, 0);
        });
        second
    }

    /// One half's data share instruction.
    fn data_share_half(
        &mut self,
        instruction: &Instruction,
        name: &'static str,
        half: u8,
    ) -> Result<(), Refusal> {
        let (first, second) = (instruction.words[0], instruction.words[1]);
        let offset0 = bits(first, 0, 8);
        let offset1 = bits(first, 8, 8);
        let address = self.vgpr(byte(second, 0, 8), half);
        let data0 = byte(second, 8, 8);
        let data1 = byte(second, 16, 8);
        let destination = byte(second, 24, 8);
        let two = self.int(2);
        let dword_at = |translator: &mut Self, offset: u32| {
            let offset = translator.int(offset);
            let byte_address = translator.binary(Binary::Add, address, offset);
            translator.binary(Binary::LShr, byte_address, two)
        };
        let paired = name.contains("read2") || name.contains("write2");
        let scale = if name.contains("st64") { 64 } else { 1 };
        let element_dwords = if name.contains("b64") { 2 } else { 1 };
        let positions: Vec<u32> = if paired {
            let unit = 4 * scale * element_dwords;
            vec![offset0 * unit, offset1 * unit]
        } else {
            vec![offset0 | offset1 << 8]
        };
        if name.starts_with("ds_read") {
            if name.contains("addtid") {
                return Err(Refusal::Opcode(name));
            }
            if name.contains("u8")
                || name.contains("i8")
                || name.contains("u16")
                || name.contains("i16")
            {
                let position = positions.first().copied().unwrap_or(0);
                let offset = self.int(position);
                let byte_address = self.binary(Binary::Add, address, offset);
                return self.shared_read_small(name, byte_address, destination, half);
            }
            let per = if paired {
                element_dwords
            } else {
                dwords_of(name)
            };
            let mut target = destination;
            for &position in &positions {
                let base = dword_at(self, position);
                for dword in 0..per {
                    let step = self.int(dword);
                    let index = self.binary(Binary::Add, base, step);
                    let (element, inside) = self.shared_element(index)?;
                    let value = self.module.load(self.block, element, false);
                    let zero = self.int(0);
                    let value = self.select(inside, value, zero);
                    self.set_vgpr(target, half, value);
                    target = target.wrapping_add(1);
                }
            }
            return Ok(());
        }
        if name.starts_with("ds_write") {
            if name.contains("addtid") {
                return Err(Refusal::Opcode(name));
            }
            if name.contains("b8") || name.contains("b16") {
                let position = positions.first().copied().unwrap_or(0);
                let offset = self.int(position);
                let byte_address = self.binary(Binary::Add, address, offset);
                return self.shared_write_small(name, byte_address, data0, half);
            }
            let per = if paired {
                element_dwords
            } else {
                dwords_of(name)
            };
            let sources = if paired {
                vec![data0, data1]
            } else {
                vec![data0]
            };
            for (&position, &source) in positions.iter().zip(&sources) {
                let base = dword_at(self, position);
                for dword in 0..per {
                    let step = self.int(dword);
                    let index = self.binary(Binary::Add, base, step);
                    let value =
                        self.vgpr(source.wrapping_add(u8::try_from(dword).unwrap_or(0)), half);
                    let (element, inside) = self.shared_element(index)?;
                    let active = self.active(half);
                    let condition = self.binary(Binary::And, active, inside);
                    self.guarded(condition, |translator| {
                        translator.module.store(translator.block, element, value);
                    });
                }
            }
            return Ok(());
        }
        let position = positions.first().copied().unwrap_or(0);
        let offset = self.int(position);
        let byte_address = self.binary(Binary::Add, address, offset);
        self.data_share_atomic(name, byte_address, [data0, data1], destination, half)
    }

    /// One half's data share atomic at byte `byte_address`, on the data
    /// registers `data`, writing the old value to `destination` for `_rtn_`
    /// forms.
    fn data_share_atomic(
        &mut self,
        name: &'static str,
        byte_address: Value,
        data: [u8; 2],
        destination: u8,
        half: u8,
    ) -> Result<(), Refusal> {
        let returning = name.contains("_rtn_");
        let stem = name.trim_start_matches("ds_").replace("rtn_", "");
        let atomic = match stem.as_str() {
            "add_u32" => SharedAtomic::Direct(Atomic::Add),
            "sub_u32" => SharedAtomic::Direct(Atomic::Sub),
            "and_b32" => SharedAtomic::Direct(Atomic::And),
            "or_b32" => SharedAtomic::Direct(Atomic::Or),
            "xor_b32" => SharedAtomic::Direct(Atomic::Xor),
            "min_i32" => SharedAtomic::Direct(Atomic::Min),
            "max_i32" => SharedAtomic::Direct(Atomic::Max),
            "min_u32" => SharedAtomic::Direct(Atomic::UMin),
            "max_u32" => SharedAtomic::Direct(Atomic::UMax),
            "wrxchg_b32" => SharedAtomic::Direct(Atomic::Exchange),
            "cmpst_b32" => SharedAtomic::CompareStore,
            "rsub_u32" => SharedAtomic::ReverseSubtract,
            "inc_u32" => SharedAtomic::Increment,
            "dec_u32" => SharedAtomic::Decrement,
            "mskor_b32" => SharedAtomic::MaskOr,
            _ => return Err(Refusal::Opcode(name)),
        };
        let two = self.int(2);
        let index = self.binary(Binary::LShr, byte_address, two);
        let first = self.vgpr(data[0], half);
        let second = match atomic {
            SharedAtomic::CompareStore | SharedAtomic::MaskOr => self.vgpr(data[1], half),
            _ => first,
        };
        let (element, inside) = self.shared_element(index)?;
        let active = self.active(half);
        let condition = self.binary(Binary::And, active, inside);
        let int = self.types.int;
        let old = self.guarded_value(condition, int, |translator| match atomic {
            SharedAtomic::Direct(operation) => {
                translator
                    .module
                    .atomic(translator.block, operation, element, first)
            }
            SharedAtomic::CompareStore => {
                let pair =
                    translator
                        .module
                        .compare_exchange(translator.block, element, first, second);
                translator.module.extract(translator.block, pair, 0)
            }
            _ => translator.shared_update(element, |translator, old| {
                translator.shared_new_value(atomic, old, first, second)
            }),
        });
        if returning {
            self.set_vgpr(destination, half, old);
        }
        Ok(())
    }

    /// What `atomic` makes of the old value `old` with data `first` and
    /// `second`.
    fn shared_new_value(
        &mut self,
        atomic: SharedAtomic,
        old: Value,
        first: Value,
        second: Value,
    ) -> Value {
        let [zero, one] = [0, 1].map(|value| self.int(value));
        match atomic {
            SharedAtomic::ReverseSubtract => self.binary(Binary::Sub, first, old),
            SharedAtomic::Increment => {
                let wraps = self.compare(Predicate::UGe, old, first);
                let next = self.binary(Binary::Add, old, one);
                self.select(wraps, zero, next)
            }
            SharedAtomic::Decrement => {
                let empty = self.compare(Predicate::Eq, old, zero);
                let above = self.compare(Predicate::UGt, old, first);
                let wraps = self.binary(Binary::Or, empty, above);
                let previous = self.binary(Binary::Sub, old, one);
                self.select(wraps, first, previous)
            }
            SharedAtomic::MaskOr => {
                let ones = self.int(u32::MAX);
                let keep = self.binary(Binary::Xor, first, ones);
                let kept = self.binary(Binary::And, old, keep);
                self.binary(Binary::Or, kept, second)
            }
            SharedAtomic::Direct(_) | SharedAtomic::CompareStore => old,
        }
    }

    /// Replaces the data share dword at `element` by what `update` makes of
    /// it, retrying until no other lane wrote it in between; the old value.
    fn shared_update(
        &mut self,
        element: Value,
        update: impl FnOnce(&mut Self, Value) -> Value,
    ) -> Value {
        let int = self.types.int;
        let start = self.block;
        let guess = self.module.load(start, element, false);
        let header = self.module.block();
        let done = self.module.block();
        self.module.jump(start, header);
        self.ssa.connect(start, header);
        self.block = header;
        let old = self.module.phi(header, int);
        let new = update(self, old);
        let tail = self.block;
        let pair = self.module.compare_exchange(tail, element, old, new);
        let seen = self.module.extract(tail, pair, 0);
        let stored = self.module.extract(tail, pair, 1);
        self.module.branch(tail, stored, done, header);
        self.module.incoming(old, guess, start);
        self.module.incoming(old, seen, tail);
        self.ssa.connect(tail, header);
        self.ssa.connect(tail, done);
        self.ssa.seal(&mut self.module, header);
        self.ssa.seal(&mut self.module, done);
        self.block = done;
        seen
    }

    /// Sets the bits `mask` selects in data share dword `index` to `bits` in
    /// active lanes where `condition` holds, leaving the rest of the dword
    /// as other lanes write it.
    fn shared_merge(
        &mut self,
        index: Value,
        mask: Value,
        bits: Value,
        condition: Value,
        half: u8,
    ) -> Result<(), Refusal> {
        let (element, inside) = self.shared_element(index)?;
        let active = self.active(half);
        let condition = self.binary(Binary::And, condition, active);
        let condition = self.binary(Binary::And, condition, inside);
        let ones = self.int(u32::MAX);
        let keep = self.binary(Binary::Xor, mask, ones);
        self.guarded(condition, |translator| {
            translator.shared_update(element, |translator, old| {
                let kept = translator.binary(Binary::And, old, keep);
                translator.binary(Binary::Or, kept, bits)
            });
        });
        Ok(())
    }

    /// The dword index, and the bit shift within it, of data share byte
    /// `byte_address`.
    fn shared_byte(&mut self, byte_address: Value) -> (Value, Value) {
        let [two, three] = [2, 3].map(|value| self.int(value));
        let index = self.binary(Binary::LShr, byte_address, two);
        let within = self.binary(Binary::And, byte_address, three);
        (index, self.binary(Binary::Shl, within, three))
    }

    /// The `width`-bit value at data share byte `byte_address`, zero
    /// extended; bytes outside the data share read as zero.
    fn shared_bytes(&mut self, byte_address: Value, width: u32) -> Result<Value, Refusal> {
        let (index, shift) = self.shared_byte(byte_address);
        let zero = self.int(0);
        let (element, inside) = self.shared_element(index)?;
        let low = self.module.load(self.block, element, false);
        let low = self.select(inside, low, zero);
        let mut value = self.binary(Binary::LShr, low, shift);
        if width == 16 {
            let one = self.int(1);
            let next = self.binary(Binary::Add, index, one);
            let (element, inside) = self.shared_element(next)?;
            let high = self.module.load(self.block, element, false);
            let high = self.select(inside, high, zero);
            let eight = self.int(8);
            let carried = self.binary(Binary::Shl, high, eight);
            let last = self.int(24);
            let straddles = self.compare(Predicate::Eq, shift, last);
            let carried = self.select(straddles, carried, zero);
            value = self.binary(Binary::Or, value, carried);
        }
        let mask = self.int((1 << width) - 1);
        Ok(self.binary(Binary::And, value, mask))
    }

    /// One half's data share read of a byte or 16-bit value at byte
    /// `byte_address`, sign or zero extended into `destination`, or into
    /// its low or high half for the `d16` forms, which keep the other half.
    fn shared_read_small(
        &mut self,
        name: &str,
        byte_address: Value,
        destination: u8,
        half: u8,
    ) -> Result<(), Refusal> {
        let width = if name.contains("u16") || name.contains("i16") {
            16
        } else {
            8
        };
        let value = self.shared_bytes(byte_address, width)?;
        let value = if name.contains("_i8") || name.contains("_i16") {
            let shift = self.int(32 - width);
            let raised = self.binary(Binary::Shl, value, shift);
            self.binary(Binary::AShr, raised, shift)
        } else {
            value
        };
        let value = if name.contains("_d16") {
            let old = self.vgpr(destination, half);
            let low_mask = self.int(0xFFFF);
            let short = self.binary(Binary::And, value, low_mask);
            if name.ends_with("_hi") {
                let sixteen = self.int(16);
                let moved = self.binary(Binary::Shl, short, sixteen);
                let kept = self.binary(Binary::And, old, low_mask);
                self.binary(Binary::Or, moved, kept)
            } else {
                let high_mask = self.int(0xFFFF_0000);
                let kept = self.binary(Binary::And, old, high_mask);
                self.binary(Binary::Or, short, kept)
            }
        } else {
            value
        };
        self.set_vgpr(destination, half, value);
        Ok(())
    }

    /// One half's data share write of a byte or 16-bit value at byte
    /// `byte_address`, from the low bits of register `data` or from its high
    /// half for the `d16_hi` forms. A 16-bit value may straddle two dwords.
    fn shared_write_small(
        &mut self,
        name: &str,
        byte_address: Value,
        data: u8,
        half: u8,
    ) -> Result<(), Refusal> {
        let width = if name.contains("b16") { 16 } else { 8 };
        let value = self.vgpr(data, half);
        let value = if name.ends_with("_hi") {
            let sixteen = self.int(16);
            self.binary(Binary::LShr, value, sixteen)
        } else {
            value
        };
        let ones = self.int((1 << width) - 1);
        let value = self.binary(Binary::And, value, ones);
        let (index, shift) = self.shared_byte(byte_address);
        let mask = self.binary(Binary::Shl, ones, shift);
        let bits = self.binary(Binary::Shl, value, shift);
        let yes = self.module.bool(true);
        self.shared_merge(index, mask, bits, yes, half)?;
        if width == 16 {
            let last = self.int(24);
            let straddles = self.compare(Predicate::Eq, shift, last);
            let one = self.int(1);
            let next = self.binary(Binary::Add, index, one);
            let eight = self.int(8);
            let rest = self.binary(Binary::LShr, value, eight);
            let byte_mask = self.int(0xFF);
            self.shared_merge(next, byte_mask, rest, straddles, half)?;
        }
        Ok(())
    }
}

/// The 8-bit scalar source field at bit `low` of `word`, as a source field.
fn half_field(word: u32, low: u32) -> u16 {
    half(word, low, 8)
}

#[cfg(test)]
mod tests {
    use crate::signature::Signatures;
    use crate::translate::run::{
        BASE, LITERAL, compute, ds, global, inline, mubuf, run, sop2, sopc, sopp, v, vop1, vop2,
    };
    use crate::translate::translate;

    /// The words of `parts`, in order.
    fn program(parts: &[&[u32]]) -> Vec<u32> {
        parts.concat()
    }

    /// Bytes and 16-bit values written to and read from the data share at
    /// any alignment land where the console puts them, sign extended where
    /// asked.
    #[test]
    fn moves_small_values_through_the_data_share() {
        let wait = [sopp("s_waitcnt", 0), sopp("s_barrier", 0)];
        let words = program(&[
            &[vop2("v_add_nc_u32", 1, LITERAL, v(0)), 0xC0],
            &[vop2("v_lshlrev_b32", 3, inline(2), v(0))],
            &[vop1("v_mov_b32", 4, inline(-1))],
            &ds("ds_write_b32", 3, [4, 0], 0, 0),
            &wait,
            &ds("ds_write_b8", 0, [1, 0], 0, 0),
            &[vop2("v_lshlrev_b32", 5, inline(1), v(0))],
            &[vop2("v_add_nc_u32", 5, inline(63), v(5))],
            &[vop2("v_mul_u32_u24", 6, LITERAL, v(0)), 0x101],
            &[vop2("v_add_nc_u32", 6, LITERAL, v(6)), 0x2010],
            &ds("ds_write_b16", 5, [6, 0], 0, 0),
            &wait,
            &ds("ds_read_b32", 3, [0, 0], 7, 0),
            &ds("ds_read_u16", 5, [0, 0], 8, 0),
            &ds("ds_read_i8", 0, [0, 0], 9, 0),
            &[sopp("s_waitcnt", 0)],
            &global("global_store_dword", 3, 7, 0, 0, 0, false),
            &global("global_store_dword", 3, 8, 0, 0, 128, false),
            &global("global_store_dword", 3, 9, 0, 0, 256, false),
            &[sopp("s_endpgm", 0)],
        ]);
        let Some(memory) = run(&compute(&words, false, 32, 512), 1, &[BASE, 0], &[0; 96]) else {
            return;
        };
        let mut shared = [0xFF_u8; 128];
        for (lane, byte) in (0..32_u8).zip(0_usize..) {
            shared[byte] = 0xC0 + lane;
            let value = (0x101 * u32::from(lane) + 0x2010).to_le_bytes();
            shared[63 + 2 * byte] = value[0];
            shared[64 + 2 * byte] = value[1];
        }
        for (lane, at) in (0..32_u32).zip(0_usize..) {
            let dword = u32::from_le_bytes(shared[at * 4..at * 4 + 4].try_into().unwrap());
            assert_eq!(memory[at], dword, "dword {lane}");
            assert_eq!(memory[32 + at], 0x101 * lane + 0x2010, "short {lane}");
            assert_eq!(memory[64 + at], (0xC0 + lane) | 0xFFFF_FF00, "byte {lane}");
        }
    }

    /// A loop the program enters in the middle, from either side, runs as
    /// the console runs it.
    #[test]
    fn enters_loops_in_the_middle() {
        let words = program(&[
            &[vop1("v_mov_b32", 1, inline(0))],
            &[sopc("s_cmp_eq_u32", 2, inline(0))],
            &[sopp("s_cbranch_scc0", 1)],
            &[vop2("v_add_nc_u32", 1, inline(1), v(1))],
            &[vop2("v_add_nc_u32", 1, inline(2), v(1))],
            &[sop2("s_add_u32", 3, 3, inline(1))],
            &[sopc("s_cmp_lt_u32", 3, inline(3))],
            &[sopp("s_cbranch_scc1", 0xFFFB)],
            &[vop2("v_lshlrev_b32", 3, inline(2), v(0))],
            &global("global_store_dword", 3, 1, 0, 0, 0, false),
            &[sopp("s_endpgm", 0)],
        ]);
        for (side, expected) in [(0, 9), (1, 8)] {
            let user = [BASE, 0, side, 0];
            let Some(memory) = run(&compute(&words, false, 32, 0), 1, &user, &[0; 32]) else {
                return;
            };
            assert!(
                memory.iter().all(|&value| value == expected),
                "{side}: {memory:?}"
            );
        }
    }

    /// Atomics on the data share, global memory and buffers give each lane
    /// its own old value; a buffer's range check drops lanes outside it.
    #[test]
    fn runs_atomics() {
        let wait = [sopp("s_waitcnt", 0), sopp("s_barrier", 0)];
        let words = program(&[
            &[vop1("v_mov_b32", 4, inline(0))],
            &[vop1("v_mov_b32", 1, inline(1))],
            &[vop1("v_mov_b32", 5, LITERAL), 1000],
            &ds("ds_write_b32", 4, [4, 0], 0, 0),
            &wait,
            &ds("ds_inc_rtn_u32", 4, [5, 0], 2, 0),
            &wait,
            &ds("ds_read_b32", 4, [0, 0], 6, 0),
            &global("global_atomic_add", 4, 1, 0, 8, 0, true),
            &[vop2("v_lshlrev_b32", 3, inline(2), v(0))],
            &[vop2("v_add_nc_u32", 9, LITERAL, v(0)), 100],
            &[vop1("v_mov_b32", 10, inline(1))],
            &mubuf("buffer_atomic_cmpswap", 3, 9, 4, true),
            &[sopp("s_waitcnt", 0)],
            &global("global_store_dword", 3, 2, 0, 0, 4, false),
            &global("global_store_dword", 3, 8, 0, 0, 132, false),
            &global("global_store_dword", 3, 6, 0, 0, 260, false),
            &global("global_store_dword", 3, 9, 0, 0, 388, false),
            &[sopp("s_endpgm", 0)],
        ]);
        let mut memory = vec![0_u32; 512];
        memory[256..260].copy_from_slice(&[0, 1, 2, 3]);
        let descriptor = [BASE + 1024, 0, 16, 3 << 28 | 20 << 12];
        let user = [
            BASE,
            0,
            0,
            0,
            descriptor[0],
            descriptor[1],
            descriptor[2],
            descriptor[3],
        ];
        let Some(memory) = run(&compute(&words, false, 32, 512), 1, &user, &memory) else {
            return;
        };
        let sorted = |range: std::ops::Range<usize>| {
            let mut values = memory[range].to_vec();
            values.sort_unstable();
            values
        };
        let lanes: Vec<u32> = (0..32).collect();
        assert_eq!(memory[0], 32);
        assert_eq!(sorted(1..33), lanes);
        assert_eq!(sorted(33..65), lanes);
        assert!(memory[65..97].iter().all(|&value| value == 32));
        for (lane, &returned) in (0_u32..).zip(&memory[97..129]) {
            let old = if lane < 4 { lane } else { 0 };
            assert_eq!(returned, old, "returned {lane}");
        }
        assert_eq!(&memory[256..260], &[0, 101, 2, 3]);
    }

    /// Global accesses by lane number or into the data share, data share
    /// copies, and programs without code are refused.
    #[test]
    fn refuses_unsupported_accesses() {
        let refused = |words: &[u32]| {
            let mut words = words.to_vec();
            if !words.is_empty() {
                words.push(sopp("s_endpgm", 0));
            }
            translate(&compute(&words, false, 32, 0), &Signatures::default()).is_err()
        };
        assert!(refused(&global(
            "global_load_dword_addtid",
            0,
            0,
            0,
            1,
            0,
            false
        )));
        let [first, second] = global("global_load_dword", 2, 0, 0, 1, 0, false);
        assert!(refused(&[first | 1 << 13, second]));
        assert!(!refused(&[first, second]));
        assert!(refused(&ds("ds_write_src2_b32", 1, [0, 0], 0, 4)));
        assert!(refused(&[]));
    }

    /// A global access whose scalar base is `exec_hi` takes its whole
    /// address from a pair of vector registers.
    #[test]
    fn reads_vector_addresses_without_a_base() {
        let words = program(&[
            &[vop2("v_lshlrev_b32", 3, inline(2), v(0))],
            &[vop2("v_add_nc_u32", 6, 0, v(3))],
            &[vop1("v_mov_b32", 7, inline(0))],
            &[sopc("s_cmp_eq_u32", inline(0), inline(0))],
            &global("global_load_dword", 6, 0, 0x7F, 5, 0, false),
            &[sopp("s_waitcnt", 0)],
            &global("global_store_dword", 3, 5, 0, 0, 256, false),
            &[sopp("s_endpgm", 0)],
        ]);
        let memory: Vec<u32> = (100..196).collect();
        let Some(memory) = run(&compute(&words, false, 32, 0), 1, &[BASE, 0], &memory) else {
            return;
        };
        let expected: Vec<u32> = (100..132).collect();
        assert_eq!(&memory[64..96], &expected[..]);
    }
}
