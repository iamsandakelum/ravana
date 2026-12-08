//! Heap slots made once. A descriptor loaded at a place no value of the
//! program moves, a table's start and a constant byte past it, names the
//! same slot wherever it is read, so its index, the clamp of that index
//! and its handle are made once in the entry block for every block that
//! reads it; where its table is read through a list, the slot is the
//! list's word, read once there. Each index is clamped by one minimum: a
//! view index past the title slots a capped card's heap shows, of the heap
//! or of a table starting among them, at the view of nothing that ends
//! them; a list's word and any other view index at the null slot; a
//! sampler index at the last sampler.

use super::attempt::{Attempt, Form};
use super::descriptor::{OUTSIDE_HEAPS, Pick, SAMPLER_SHIFT, VIEW_SHIFT};
use super::options::HostFacts;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Predicate};
use crate::emit::binding::LAST_SAMPLER;
use crate::emit::program::HeapAccess;
use crate::front::ir::{Site, Value};
use crate::hash::FastMap;
use crate::native::RootKind;
use crate::trace::{Address, Base};

/// What a lowering makes once in the entry block for heap slots.
#[derive(Debug, Default)]
pub(super) struct Early {
    /// The slots of descriptors at a place no value of the program moves,
    /// by root parameter, byte of what it points at and whether of a
    /// sampler: the index and the index a handle takes.
    slots: FastMap<(usize, u32, bool), [dxil::Value; 2]>,
    /// The handles at those slots, by root parameter, byte, resource
    /// properties and whether the index may differ between lanes.
    handles: FastMap<(usize, u32, [u32; 2], bool), dxil::Value>,
    /// The slot each table's view indices stop at, by root parameter.
    limits: FastMap<usize, dxil::Value>,
}

/// A descriptor's slot in its heap, as a handle takes it.
#[derive(Debug, Clone, Copy)]
pub(super) struct HeapSlot {
    /// The index a handle takes.
    pub(super) index: dxil::Value,
    /// The root parameter and byte of a slot made in the entry block.
    pub(super) early: Option<(usize, u32)>,
    /// Whether the index is clamped already.
    pub(super) bounded: bool,
}

impl Attempt<'_> {
    /// The root parameter a descriptor at `address` is loaded through, and
    /// its kind.
    ///
    /// # Errors
    ///
    /// Refuses an address counting from anything but a table or a heap.
    pub(super) fn heap_parameter(
        &self,
        address: &Address,
    ) -> Result<(usize, RootKind), &'static str> {
        let Base::Parameter(place) = address.base else {
            return Err(OUTSIDE_HEAPS);
        };
        let kind = self
            .native
            .layout
            .get(place)
            .map(|parameter| parameter.kind)
            .ok_or(OUTSIDE_HEAPS)?;
        if !matches!(
            kind,
            RootKind::Table | RootKind::ResourceHeap | RootKind::SamplerHeap
        ) {
            return Err(OUTSIDE_HEAPS);
        }
        Ok((place, kind))
    }

    /// The byte the root parameter at `place` points at in its heap: a
    /// table's start, from its user word, 0 for a heap.
    ///
    /// # Errors
    ///
    /// Returns why the table's start is missing.
    pub(super) fn table_start(&mut self, place: usize) -> Result<dxil::Value, &'static str> {
        match self.parameter_word(place, 0) {
            Some(Form::Number(start)) => Ok(start),
            Some(Form::Bit(bit)) => Ok(self.widen(bit)),
            Some(Form::Missing(reason)) => Err(reason),
            None => Err(OUTSIDE_HEAPS),
        }
    }

    /// The slot of the descriptor the scalar load at `load` reads from its
    /// dword `first`, picked as `pick` says, clamped: made once in the
    /// entry block where no value moves its place, else in the current
    /// block; a view picked for its handle reports its reads in the
    /// current block where the host takes reports.
    ///
    /// # Errors
    ///
    /// Refuses a load from anything but a table or a heap, and returns why
    /// the table's start or the address's computed part is missing.
    pub(super) fn slot_once(
        &mut self,
        load: Site,
        first: u32,
        pick: Pick,
    ) -> Result<HeapSlot, &'static str> {
        let address = *self.trace.accesses.get(&load).ok_or(OUTSIDE_HEAPS)?;
        let (place, kind) = self.heap_parameter(&address)?;
        let sampler = pick == Pick::Sampler;
        let byte = address.offset.wrapping_add(4 * first);
        let listed = self.listed_entry((kind, place), address, first, sampler);
        let [index, clamped] = match address.computed {
            None => self.early_slot((place, kind), byte, sampler, listed)?,
            Some(computed) => self.slot_chain(place, kind, (byte, Some(computed)), sampler)?,
        };
        if pick == Pick::Reported && listed.is_none() {
            self.report_slot(place, kind, index)?;
        }
        Ok(HeapSlot {
            index: clamped,
            early: address.computed.is_none().then_some((place, byte)),
            bounded: true,
        })
    }

    /// The index and clamped index of the slot at byte `byte` of what the
    /// root parameter at `place`, of `kind`, points at, of a sampler where
    /// `sampler`, made once in the entry block: the slot the tables' lists
    /// give the entry `listed` where it is read through its table's list.
    ///
    /// # Errors
    ///
    /// Returns why the table's start is missing.
    fn early_slot(
        &mut self,
        (place, kind): (usize, RootKind),
        byte: u32,
        sampler: bool,
        listed: Option<(u8, u32)>,
    ) -> Result<[dxil::Value; 2], &'static str> {
        if let Some(&made) = self.early.slots.get(&(place, byte, sampler)) {
            return Ok(made);
        }
        let current = std::mem::replace(&mut self.current, self.out.entry);
        let made = match listed {
            Some(entry) => Ok(self.listed_slot(entry)),
            None => self.slot_chain(place, kind, (byte, None), sampler),
        };
        self.current = current;
        let made = made?;
        self.early.slots.insert((place, byte, sampler), made);
        Ok(made)
    }

    /// The index of the slot at byte `byte`, plus the value `computed`
    /// where there is one, of what the root parameter at `place`, of
    /// `kind`, points at, in descriptors of 32 bytes a view and 16 a
    /// sampler as `sampler` says, and that index clamped, in the current
    /// block.
    ///
    /// # Errors
    ///
    /// Returns why the table's start or the computed part is missing.
    fn slot_chain(
        &mut self,
        place: usize,
        kind: RootKind,
        (byte, computed): (u32, Option<Value>),
        sampler: bool,
    ) -> Result<[dxil::Value; 2], &'static str> {
        let start = self.table_start(place)?;
        let skip = self.int(byte);
        let mut at = self.binary(Binary::Add, start, skip);
        if let Some(computed) = computed {
            let computed = self.number(computed)?;
            at = self.binary(Binary::Add, at, computed);
        }
        let shift = self.int(if sampler { SAMPLER_SHIFT } else { VIEW_SHIFT });
        let index = self.binary(Binary::LShr, at, shift);
        let limit = if sampler {
            Some(self.int(LAST_SAMPLER))
        } else {
            self.view_limit(place, kind)?
        };
        let clamped = match limit {
            Some(limit) => self.least(index, limit),
            None => index,
        };
        Ok([index, clamped])
    }

    /// The heap slot the tables' lists give the table entry `entry`, its
    /// table slot and byte, and that slot clamped at the null slot, in the
    /// current block: the host made every word, so no title slot is tested.
    fn listed_slot(&mut self, entry: (u8, u32)) -> [dxil::Value; 2] {
        let word = self.list_word(entry);
        let null_slot = self.host.null_slot;
        if null_slot == 0 {
            return [word, word];
        }
        let null = self.int(null_slot);
        [word, self.least(word, null)]
    }

    /// The slot the view indices of the root parameter at `place`, of
    /// `kind`, stop at: on a capped card the view of nothing past the
    /// title slots, for the heap and for a table starting among them, else
    /// the null slot; none without a null slot.
    ///
    /// # Errors
    ///
    /// Returns why the table's start is missing.
    fn view_limit(
        &mut self,
        place: usize,
        kind: RootKind,
    ) -> Result<Option<dxil::Value>, &'static str> {
        let HostFacts {
            null_slot,
            title_slots,
            ..
        } = self.host;
        if null_slot == 0 {
            return Ok(None);
        }
        let capped = title_slots != 0 && title_slots < null_slot;
        let limit = match kind {
            RootKind::ResourceHeap if capped => self.int(title_slots),
            RootKind::Table if capped => self.table_limit(place)?,
            _ => self.int(null_slot),
        };
        Ok(Some(limit))
    }

    /// The slot the view indices of the table of the root parameter at
    /// `place` stop at on a capped card, made once in the entry block: the
    /// view of nothing past the title slots for a table starting among
    /// them, the null slot for one starting past them, as a table made
    /// afresh in the host's own slots reads its own there.
    ///
    /// # Errors
    ///
    /// Returns why the table's start is missing.
    fn table_limit(&mut self, place: usize) -> Result<dxil::Value, &'static str> {
        if let Some(&limit) = self.early.limits.get(&place) {
            return Ok(limit);
        }
        let current = std::mem::replace(&mut self.current, self.out.entry);
        let made = self.table_start(place).map(|start| {
            let shift = self.int(VIEW_SHIFT);
            let base = self.binary(Binary::LShr, start, shift);
            let title = self.int(self.host.title_slots);
            let null = self.int(self.host.null_slot);
            let among = self.compare(Predicate::ULt, base, title);
            self.select(among, title, null)
        });
        self.current = current;
        let limit = made?;
        self.early.limits.insert(place, limit);
        Ok(limit)
    }

    /// The lesser of the unsigned dwords `a` and `b`, in the current block
    /// unless both are constants.
    fn least(&mut self, a: dxil::Value, b: dxil::Value) -> dxil::Value {
        let known = |value| {
            self.out
                .module
                .int_value(value)
                .and_then(|known| u32::try_from(known & 0xFFFF_FFFF).ok())
        };
        if let (Some(a), Some(b)) = (known(a), known(b)) {
            return self.int(a.min(b));
        }
        self.integer_binary(Operation::UMin, a, b)
    }

    /// Reports in the current block the lanes picking the view at `index`
    /// of the root parameter at `place`, of `kind`, as
    /// [`Attempt::report_reads`] counts them, where the host takes reports.
    ///
    /// # Errors
    ///
    /// Returns why the table's start is missing.
    fn report_slot(
        &mut self,
        place: usize,
        kind: RootKind,
        index: dxil::Value,
    ) -> Result<(), &'static str> {
        if self.host.report_from == 0 {
            return Ok(());
        }
        let start = self.table_start(place)?;
        let Some(reported) = self.reported_title(kind, start, index) else {
            return Ok(());
        };
        if let Some(past) = self.past_title(kind, start, index) {
            self.report_reads(reported, past);
        }
        Ok(())
    }

    /// The handle at `slot` for `access`, at the raw twin of the slot
    /// where `raw_twin`: made once in the entry block for a slot made
    /// there, else in the current block, clamped there unless the slot or
    /// its twin is.
    pub(super) fn slot_handle(
        &mut self,
        slot: HeapSlot,
        access: HeapAccess,
        raw_twin: bool,
    ) -> dxil::Value {
        let bounded = access.bounded || slot.bounded || raw_twin;
        let Some((place, byte)) = slot.early else {
            let index = if raw_twin {
                self.twin(slot.index)
            } else {
                slot.index
            };
            return self
                .out
                .heap(self.current, index, HeapAccess { bounded, ..access });
        };
        let key = (place, byte, access.properties, access.non_uniform);
        if let Some(&made) = self.early.handles.get(&key) {
            return made;
        }
        let entry = self.out.entry;
        let current = std::mem::replace(&mut self.current, entry);
        let index = if raw_twin {
            self.twin(slot.index)
        } else {
            slot.index
        };
        self.current = current;
        let handle = self
            .out
            .heap(entry, index, HeapAccess { bounded, ..access });
        self.early.handles.insert(key, handle);
        handle
    }
}
