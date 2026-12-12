//! Scalar memory. A load of descriptors from a table or a heap makes
//! nothing: an instruction using a descriptor makes its handle where it
//! uses it, and the loaded dwords are numbers only where the program reads
//! them as sizes, which the host view gives. A load whose
//! address lies in the program's code reads the constant table the
//! compiler put after the code. A scalar buffer load reads its dwords
//! through the constant buffer or raw buffer its descriptor names, or
//! from the constant table for a descriptor built around the code. Every
//! result is written without a guard.

use std::collections::BTreeMap;

use super::attempt::{Attempt, Form};
use super::descriptor::Need;
use super::sized::{AS_DATA, stale};
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Predicate};
use crate::front::ir::Op;
use crate::front::ir::Site;
use crate::isa::fields::{Field, Memory, NULL};
use crate::native::ResourceKind;
use crate::trace::{Address, Base, Role, Source};

/// Why a scalar buffer load of a width the lowering does not take is
/// refused.
const SCALAR_BUFFER: &str = "a scalar buffer load";

/// Why a scalar buffer load whose descriptor the trace does not follow is
/// refused.
const UNTRACKED: &str = "an untracked descriptor";

/// Why a constant table is refused when no address lies in the code.
const CODE_TABLE: &str = "a code table";

/// Why a constant table is refused when its first byte is past the code.
const PAST_CODE: &str = "a code table past the code";

/// The bytes of a constant buffer's row.
const ROW_SHIFT: u32 = 4;

/// The constant table after the code, made once per attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CodeTable {
    /// The constant global array of its words.
    words: dxil::Value,
    /// The byte of the code its first word starts at.
    first: u32,
    /// How many words it has.
    count: u32,
}

impl Attempt<'_> {
    /// Lowers the scalar memory instruction `op`: a load of one to sixteen
    /// dwords, written to its SGPRs without a guard.
    ///
    /// # Errors
    ///
    /// Refuses any other scalar memory instruction by its name, a scalar
    /// buffer load of another width, an untracked descriptor, a load from
    /// title memory by address, and whatever the address, the resource or
    /// the constant table cannot have.
    pub(super) fn smem(&mut self, op: &Op) -> Result<(), &'static str> {
        let name = op.machine.name();
        let memory = op.fields.memory.ok_or(name)?;
        let mut described = false;
        let forms: Vec<Form> = if let Some(width) = name.strip_prefix("s_buffer_load_") {
            let count = dwords(width).ok_or(SCALAR_BUFFER)?;
            let words = self.scalar_buffer_load(op, &memory, count)?;
            words.into_iter().map(Form::Number).collect()
        } else if let Some(width) = name.strip_prefix("s_load_") {
            let count = dwords(width).ok_or(name)?;
            if let Some(words) = self.scalar_load(op, &memory, count)? {
                words.into_iter().map(Form::Number).collect()
            } else {
                described = true;
                self.descriptor_words(op, count)
            }
        } else {
            return Err(name);
        };
        let Some(Field::Scalar { code, .. }) = memory.data else {
            return Err(name);
        };
        for &(register, value) in &op.writes {
            let form = usize::from(register.0)
                .checked_sub(usize::from(code))
                .and_then(|place| forms.get(place))
                .copied()
                .unwrap_or(Form::Missing(AS_DATA));
            if described && matches!(form, Form::Missing(reason) if stale(reason)) {
                self.stale.insert(value);
            }
            self.set(value, form);
        }
        Ok(())
    }

    /// The `count` dwords the scalar load `op`, whose memory fields are
    /// `memory`, reads: from the constant table for an address in the
    /// code; from title memory through the memory directory for one there;
    /// none for a load of descriptors from a table or a heap, whose dwords
    /// no number is made of.
    ///
    /// # Errors
    ///
    /// Returns why the address or the constant table cannot be had.
    fn scalar_load(
        &mut self,
        op: &Op,
        memory: &Memory,
        count: u8,
    ) -> Result<Option<Vec<dxil::Value>>, &'static str> {
        let address = *self.trace.accesses.get(&self.site).ok_or(UNTRACKED)?;
        match address.base {
            Base::Code => {
                let byte = self.address_byte(&address)?;
                Ok(Some(self.table_dwords(byte, count)?))
            }
            Base::Memory => Ok(Some(self.scalar_by_address(op, memory, count)?)),
            Base::Parameter(_) => Ok(None),
        }
    }

    /// The `count` dwords a scalar buffer load whose memory fields are
    /// `memory` reads: from the constant table for a descriptor built
    /// around the code; for a buffer the table's list may give by address,
    /// as [`Attempt::listed_dwords`] reads it; else
    /// through the descriptor's buffer, raw where the buffer used is a view
    /// for reading or writing, else a constant buffer.
    ///
    /// # Errors
    ///
    /// Refuses an untracked descriptor and one picked from the heap with
    /// no used resource, and returns why the address, the resource or the
    /// constant table cannot be had.
    fn scalar_buffer_load(
        &mut self,
        op: &Op,
        memory: &Memory,
        count: u8,
    ) -> Result<Vec<dxil::Value>, &'static str> {
        let source = self.descriptor(Role::Resource).ok_or(UNTRACKED)?;
        if let Source::Built { address, .. } = source
            && address.base == Base::Code
        {
            let built = self.address_byte(address)?;
            let byte = self.scalar_offsets(op, memory, Some(built))?;
            return self.table_dwords(byte, count);
        }
        let kind = self.used(source).map(|binding| binding.kind);
        if let Some(kind @ (ResourceKind::Cbv | ResourceKind::Srv)) = kind
            && self.listed_of(source, kind)
        {
            let byte = self.scalar_offsets(op, memory, None)?;
            if let Some(words) = self.listed_dwords(source, kind, byte, count)? {
                return Ok(words);
            }
        }
        if let Source::Loaded { load, first } = source
            && kind.is_none()
            && self.heap_loaded(*load)
        {
            return self.picked_dwords(op, memory, *load, *first, count);
        }
        let raw = matches!(kind, Some(ResourceKind::Srv | ResourceKind::Uav));
        let need = if raw {
            Need::Raw { unordered: false }
        } else {
            Need::Constant
        };
        let resource = self.resource(source, need)?;
        let byte = self.scalar_offsets(op, memory, resource.offset)?;
        Ok(if raw {
            self.raw_words(resource.handle, byte, count)
        } else {
            self.constant_dwords(resource.handle, byte, count)
        })
    }

    /// The `count` dwords the scalar buffer load `op`, whose memory fields
    /// are `memory`, reads through the view the descriptor loaded by `load`
    /// from its dword `first` picks from the heap: where the host's stride
    /// table gives a buffer view there, raw dwords; else a constant
    /// buffer's at the same index; joined in a block after both.
    ///
    /// # Errors
    ///
    /// Returns why the index, the stride or an offset cannot be had.
    fn picked_dwords(
        &mut self,
        op: &Op,
        memory: &Memory,
        load: Site,
        first: u32,
        count: u8,
    ) -> Result<Vec<dxil::Value>, &'static str> {
        let stride = self.heap_stride(load, first)?;
        let none = self.int(0);
        let buffer = self.compare(Predicate::Ne, stride, none);
        let raw = self.out.module.block();
        let constant = self.out.module.block();
        let joined = self.out.module.block();
        self.out.module.branch(self.current, buffer, raw, constant);
        let mut arms = Vec::with_capacity(2);
        for (block, need) in [
            (raw, Need::Raw { unordered: false }),
            (constant, Need::Constant),
        ] {
            self.current = block;
            let handle = self.loaded(load, first, need)?;
            let byte = self.scalar_offsets(op, memory, None)?;
            let words = if need == Need::Constant {
                self.constant_dwords(handle, byte, count)
            } else {
                self.raw_words(handle, byte, count)
            };
            self.out.module.jump(self.current, joined);
            arms.push((words, self.current));
        }
        self.current = joined;
        let int = self.out.types.int;
        Ok((0..usize::from(count))
            .map(|dword| {
                let phi = self.out.module.phi(joined, int);
                for (words, block) in &arms {
                    self.out.module.incoming(phi, words[dword], *block);
                }
                phi
            })
            .collect())
    }

    /// The byte the scalar buffer load `op`, whose memory fields are
    /// `memory`, reads first: its immediate offset, the bytes `offset` its
    /// descriptor adds, and its scalar offset unless that is the null
    /// SGPR.
    ///
    /// # Errors
    ///
    /// Returns why the scalar offset is missing.
    fn scalar_offsets(
        &mut self,
        op: &Op,
        memory: &Memory,
        offset: Option<dxil::Value>,
    ) -> Result<dxil::Value, &'static str> {
        let mut byte = (memory.offset != 0).then(|| self.int(memory.offset.cast_unsigned()));
        if let Some(offset) = offset {
            byte = Some(self.plus(byte, offset));
        }
        if let Some(field @ Field::Scalar { code, .. }) = memory.soffset
            && code != NULL
        {
            let scalar = self.dword(op, field, 0)?;
            byte = Some(self.plus(byte, scalar));
        }
        Ok(byte.unwrap_or_else(|| self.int(0)))
    }

    /// The byte `address` gives: its constant part and the value computed
    /// at run time, in the current block.
    ///
    /// # Errors
    ///
    /// Returns why the computed value is missing.
    pub(super) fn address_byte(&mut self, address: &Address) -> Result<dxil::Value, &'static str> {
        let constant = self.int(address.offset);
        match address.computed {
            Some(computed) => {
                let computed = self.number(computed)?;
                Ok(self.binary(Binary::Add, constant, computed))
            }
            None => Ok(constant),
        }
    }

    /// The `count` dwords from `byte` on of the raw buffer `handle`: one
    /// load a dword, or one a four dwords with wide loads.
    pub(super) fn raw_words(
        &mut self,
        handle: dxil::Value,
        byte: dxil::Value,
        count: u8,
    ) -> Vec<dxil::Value> {
        let step: u8 = if self.switches.optimisation.wide_loads() {
            4
        } else {
            1
        };
        let undefined = self.out.module.undef(self.out.types.int);
        let mut words = Vec::with_capacity(usize::from(count));
        let mut first = 0;
        while first < count {
            let taken = step.min(count - first);
            let skip = self.int(4 * u32::from(first));
            let at = self.binary(Binary::Add, byte, skip);
            words.extend(self.load_raw(handle, [at, undefined], taken));
            first += taken;
        }
        words
    }

    /// The `count` dwords from `byte` on of the constant buffer `handle`:
    /// at a constant byte each row read once for the dwords in it; at a
    /// computed byte each dword its row, its place in it picked, or with
    /// constant rows each row the dwords lie in read once.
    pub(super) fn constant_dwords(
        &mut self,
        handle: dxil::Value,
        byte: dxil::Value,
        count: u8,
    ) -> Vec<dxil::Value> {
        let known = self
            .out
            .module
            .int_value(byte)
            .map(|value| u32::try_from(value & 0xFFFF_FFFF).unwrap_or(0));
        if known.is_none() && self.switches.optimisation.constant_rows() {
            return self.constant_rows(handle, byte, count);
        }
        let mut rows = BTreeMap::new();
        (0..u32::from(count))
            .map(|dword| {
                if let Some(start) = known {
                    let at = start.wrapping_add(4 * dword);
                    let row = *rows
                        .entry(at >> ROW_SHIFT)
                        .or_insert_with(|| self.constant_row_at(handle, at >> ROW_SHIFT));
                    return self.out.module.extract(self.current, row, (at >> 2) & 3);
                }
                let skip = self.int(4 * dword);
                let at = self.binary(Binary::Add, byte, skip);
                self.constant_dword(handle, at)
            })
            .collect()
    }

    /// The `count` dwords from the computed byte `byte` on of the constant
    /// buffer `handle`, each row they lie in read once: the first dword's
    /// place in its row found once, and each dword picked from the four it
    /// can be by three selects on that place. A row past the last one a
    /// dword lies in is read as that last row again, so no row is read
    /// that the dwords do not lie in, as a row a dword reads them.
    fn constant_rows(
        &mut self,
        handle: dxil::Value,
        byte: dxil::Value,
        count: u8,
    ) -> Vec<dxil::Value> {
        let shift = self.int(ROW_SHIFT);
        let first = self.binary(Binary::LShr, byte, shift);
        let two = self.int(2);
        let dwords = self.binary(Binary::LShr, byte, two);
        let place = self.masked(dwords, 3);
        let past = self.int(u32::from(count).saturating_sub(1));
        let reached = self.binary(Binary::Add, place, past);
        let last = self.binary(Binary::LShr, reached, two);
        let most = (u32::from(count) + 2) >> 2;
        let rows: Vec<dxil::Value> = (0..=most)
            .map(|row| {
                if row == 0 {
                    return self.constant_row(handle, first);
                }
                let wanted = self.int(row);
                let inside = self.compare(Predicate::ULt, wanted, last);
                let step = self.select(inside, wanted, last);
                let index = self.binary(Binary::Add, first, step);
                self.constant_row(handle, index)
            })
            .collect();
        let words: Vec<dxil::Value> = rows
            .iter()
            .flat_map(|&row| (0..4).map(move |field| (row, field)))
            .take(usize::from(count) + 3)
            .map(|(row, field)| self.out.module.extract(self.current, row, field))
            .collect();
        let here: Vec<dxil::Value> = (1..4)
            .map(|wanted| {
                let wanted = self.int(wanted);
                self.compare(Predicate::Eq, place, wanted)
            })
            .collect();
        (0..usize::from(count))
            .map(|dword| {
                let mut picked = words[dword];
                for (ahead, &at) in (1..).zip(&here) {
                    picked = self.select(at, words[dword + ahead], picked);
                }
                picked
            })
            .collect()
    }

    /// Row `row` of the constant buffer `handle`, read in the current
    /// block.
    fn constant_row_at(&mut self, handle: dxil::Value, row: u32) -> dxil::Value {
        let row = self.int(row);
        self.constant_row(handle, row)
    }

    /// The row at the index `row` of the constant buffer `handle`, read in
    /// the current block.
    fn constant_row(&mut self, handle: dxil::Value, row: dxil::Value) -> dxil::Value {
        let types = self.out.types;
        let function = self.out.module.operation(
            Operation::CBufferLoadLegacy,
            types.int,
            types.row,
            &[types.handle, types.int],
        );
        self.out.module.call_operation(
            self.current,
            function,
            Operation::CBufferLoadLegacy,
            &[handle, row],
        )
    }

    /// The dword at the computed byte `at` of the constant buffer
    /// `handle`: its row, and the dword in it picked by three selects.
    pub(super) fn constant_dword(&mut self, handle: dxil::Value, at: dxil::Value) -> dxil::Value {
        let shift = self.int(ROW_SHIFT);
        let index = self.binary(Binary::LShr, at, shift);
        let row = self.constant_row(handle, index);
        let two = self.int(2);
        let dwords = self.binary(Binary::LShr, at, two);
        let place = self.masked(dwords, 3);
        let mut picked = self.out.module.extract(self.current, row, 0);
        for component in 1..4 {
            let word = self.out.module.extract(self.current, row, component);
            let wanted = self.int(component);
            let here = self.compare(Predicate::Eq, place, wanted);
            picked = self.select(here, word, picked);
        }
        picked
    }

    /// The `count` dwords of the constant table from `byte` on.
    ///
    /// # Errors
    ///
    /// Returns why the table cannot be had.
    pub(super) fn table_dwords(
        &mut self,
        byte: dxil::Value,
        count: u8,
    ) -> Result<Vec<dxil::Value>, &'static str> {
        (0..u32::from(count))
            .map(|dword| {
                let skip = self.int(4 * dword);
                let at = self.binary(Binary::Add, byte, skip);
                self.table_dword(at)
            })
            .collect()
    }

    /// The dword of the constant table at `byte`: its word counting from
    /// the table's first byte, unsigned, the last for any past it or
    /// before the table.
    ///
    /// # Errors
    ///
    /// Returns why the table cannot be had.
    fn table_dword(&mut self, byte: dxil::Value) -> Result<dxil::Value, &'static str> {
        let table = self.code_table()?;
        let first = self.int(table.first);
        let relative = self.binary(Binary::Sub, byte, first);
        let two = self.int(2);
        let index = self.binary(Binary::LShr, relative, two);
        let last = self.int(table.count - 1);
        let inside = self.compare(Predicate::ULt, index, last);
        let index = self.select(inside, index, last);
        let zero = self.int(0);
        let pointer = self
            .out
            .module
            .element(self.current, table.words, &[zero, index]);
        Ok(self.out.module.load(self.current, pointer, false))
    }

    /// The constant table, made the first time: the code's words from the
    /// least byte an address the trace places in the code starts its reads
    /// at, as [`table_start`] gives it, to the code's end.
    ///
    /// # Errors
    ///
    /// Refuses a program with no address in its code, and a table whose
    /// first byte is past the code.
    fn code_table(&mut self) -> Result<CodeTable, &'static str> {
        if let Some(made) = self.code_table {
            return made;
        }
        let made = self.make_code_table();
        self.code_table = Some(made);
        made
    }

    /// The constant table, as [`Attempt::code_table`] makes it.
    ///
    /// # Errors
    ///
    /// As [`Attempt::code_table`].
    fn make_code_table(&mut self) -> Result<CodeTable, &'static str> {
        let trace = self.trace;
        let loads = trace
            .accesses
            .values()
            .filter(|address| address.base == Base::Code)
            .copied();
        let mut built = Vec::new();
        for descriptor in &trace.descriptors {
            code_addresses(&descriptor.source, &mut built);
        }
        let end = self
            .ir
            .blocks
            .iter()
            .flat_map(|block| &block.ops)
            .map(|op| op.machine.offset + 4 * u32::from(op.machine.len))
            .max()
            .unwrap_or(0);
        let followed = usize::try_from(end).is_ok_and(|bytes| bytes < self.native.code.len());
        let first = loads
            .chain(built)
            .map(|address| table_start(&address, followed.then_some(end)))
            .min()
            .ok_or(CODE_TABLE)?;
        let bytes = usize::try_from(first)
            .ok()
            .and_then(|first| self.native.code.get(first..))
            .filter(|rest| !rest.is_empty())
            .ok_or(PAST_CODE)?;
        let words: Vec<u64> = bytes
            .chunks(4)
            .map(|chunk| {
                let mut word = [0; 4];
                word[..chunk.len()].copy_from_slice(chunk);
                u64::from(u32::from_le_bytes(word))
            })
            .collect();
        let count = u32::try_from(words.len()).map_err(|_| PAST_CODE)?;
        let array = self.out.module.array(u64::from(count), self.out.types.int);
        let data = self.out.module.data(array, &words);
        let words = self.out.module.global("code", array, 0, Some(data));
        Ok(CodeTable {
            words,
            first,
            count,
        })
    }
}

/// The dwords a load of `width` moves; none for another width.
fn dwords(width: &str) -> Option<u8> {
    Some(match width {
        "dword" => 1,
        "dwordx2" => 2,
        "dwordx4" => 4,
        "dwordx8" => 8,
        "dwordx16" => 16,
        _ => return None,
    })
}

/// The first byte of the code the address `address` in it reads from,
/// rounded down to a dword: its constant part, or the byte after the
/// instructions, `instructions_end` where data follows them, for one with
/// a computed part whose constant part lies among the instructions. Such a
/// constant part is the `s_getpc_b64` base alone, or none where paths into
/// tables in the code join, the table's own offset being computed; the
/// compiler puts its tables after the instructions, and a table taking them
/// in too would hold thousands of words in each thread.
pub(super) fn table_start(address: &Address, instructions_end: Option<u32>) -> u32 {
    let offset = address.offset & !3;
    match instructions_end {
        Some(end) if address.computed.is_some() && offset < end => end,
        _ => offset,
    }
}

/// Adds to `found` every address in the code a descriptor among the
/// leaves of `source` is built around.
fn code_addresses(source: &Source, found: &mut Vec<Address>) {
    match source {
        Source::Built { address, .. } if address.base == Base::Code => found.push(*address),
        Source::Join { edges, .. } => {
            for edge in edges {
                code_addresses(edge, found);
            }
        }
        Source::LaneJoin { edges, .. } => {
            for edge in edges.iter().flatten() {
                code_addresses(edge, found);
            }
        }
        Source::Select { set, clear, .. } | Source::Lanes { set, clear, .. } => {
            code_addresses(set, found);
            code_addresses(clear, found);
        }
        Source::Constant(_)
        | Source::Built { .. }
        | Source::Loaded { .. }
        | Source::Fetched { .. } => {}
    }
}
