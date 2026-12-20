//! Textures read through their records
//! ([`super::options::HostFacts::image_records`]). A texture a table's
//! entry holds as a view for reading of eight dwords, loaded, sampled,
//! gathered, asked its size or level of detail or read as numbers, takes
//! its view from the kind word of the entry's slot in the image of the
//! title's view heap, read once at the program's start where no value moves
//! the place. A word naming an image handle the region holds gives the
//! handle's view, at the region's first slot plus its number. A word naming
//! a view of another kind, or a handle past the region, gives the null of
//! the texture's dimension and class past the handles. A word naming no
//! view, as a full region leaves one, an unmarked word and a slot past the
//! image give the entry's view as before, through its table's list or title
//! slot. The index is chosen among the three with no branch, the wave's
//! unless the descriptor differs between lanes, and its handle made once
//! where the place is fixed.

use std::collections::BTreeSet;

use super::attempt::Attempt;
use super::descriptor::{Need, OUTSIDE_HEAPS, Pick, VIEW_SHIFT};
use super::reads;
use crate::dxil::{self, Binary, Block, Predicate};
use crate::emit::binding::{
    IMAGE_KIND, IMAGE_SLOT, KIND_BYTE, NO_KIND, VIEW_DESCRIPTOR_BYTES, texture_null,
};
use crate::emit::program::HeapAccess;
use crate::front::ir::{Site, Value};
use crate::hash::FastMap;
use crate::native::ResourceKind;
use crate::trace::Address;

/// Why a check on made-up views cannot give a program a texture it reads
/// through its record.
const THROUGH_RECORDS: &str = "a texture read through its record";

/// The dwords of the image descriptor a texture's entry declares.
const IMAGE_DWORDS: u8 = 8;

/// The bits of a byte's place within a view slot.
const IN_SLOT: u32 = VIEW_DESCRIPTOR_BYTES - 1;

/// The bit a kind word's mark starts at.
const MARK_SHIFT: u32 = 24;

/// The bits of a handle's element naming its component type.
const COMPONENT: u32 = 0xFF;

/// What a lowering keeps of the textures' records it reads.
#[derive(Debug, Default)]
pub(super) struct Images {
    /// The kind words of records at places no value moves, read in the
    /// entry block, by root parameter and byte.
    early: FastMap<(usize, u32), dxil::Value>,
    /// The handles made of those records in the entry block, by root
    /// parameter, byte, resource properties and whether the index may
    /// differ between lanes.
    handles: FastMap<(usize, u32, [u32; 2], bool), dxil::Value>,
    /// The kind words of the other records, by the block they may be read
    /// in, the descriptor load and its dword.
    made: FastMap<(Block, Site, u32), dxil::Value>,
    /// The table entries whose textures are read through their records at
    /// places named outright, by root slot and number.
    pub(super) read: BTreeSet<(u8, u32)>,
}

impl Attempt<'_> {
    /// Whether the texture the descriptor load `load` reads from its dword
    /// `first` takes its view from its record for an access needing
    /// `need`: with records of textures on and a region of handles, a
    /// texture for reading whose accesses keep no order of primitives,
    /// loaded from a table whose entry the program declares a view for
    /// reading of eight dwords, at a slot's first byte or at a place the
    /// program computes.
    pub(super) fn image_entry(&self, load: Site, first: u32, need: Need) -> bool {
        let Need::Texture {
            unordered: false,
            ordered: false,
            ..
        } = need
        else {
            return false;
        };
        if !self.host.image_records || self.host.handles == 0 {
            return false;
        }
        let (Some(binding), Some(address)) = (
            self.table_binding(load, first),
            self.trace.accesses.get(&load),
        ) else {
            return false;
        };
        let byte = address.offset.wrapping_add(4 * first);
        let placed = address.computed.is_some() || byte & IN_SLOT == 0;
        binding.kind == ResourceKind::Srv && binding.descriptor_dwords == IMAGE_DWORDS && placed
    }

    /// The handle of the texture the descriptor load `load` reads from its
    /// dword `first`, for an access needing `need` whose handle declares
    /// `described`, its view the one [`Attempt::image_index`] picks by the
    /// record: made once in the entry block where the entry's view as
    /// before is, at a place no value moves with handles made once, else in
    /// the current block. Its index differs between lanes where the
    /// descriptor does, and is clamped where that view's is not.
    ///
    /// # Errors
    ///
    /// Refuses a load from anything but a table or a heap, and returns why
    /// the record or the entry's view cannot be had.
    pub(super) fn image_handle(
        &mut self,
        (load, first): (Site, u32),
        need: Need,
        described: [u32; 2],
    ) -> Result<dxil::Value, &'static str> {
        let address = *self.trace.accesses.get(&load).ok_or(OUTSIDE_HEAPS)?;
        let (place, _) = self.heap_parameter(&address)?;
        let byte = address.offset.wrapping_add(4 * first);
        self.note_image(place, address, byte);
        let before = self.in_arm(|attempt| attempt.heap_slot(load, first, Pick::Unreported))?;
        let null = self.null_of(need);
        let access = HeapAccess {
            sampler: false,
            non_uniform: self.per_lane_load(load),
            properties: described,
            bounded: before.bounded,
        };
        let Some(key) = before.early else {
            let kind = self.block_kind((load, first), place, (byte, address.computed))?;
            let index = self.image_index(kind, before.index, null);
            return Ok(self.out.heap(self.current, index, access));
        };
        let held = (key.0, key.1, described, access.non_uniform);
        if let Some(&made) = self.images.handles.get(&held) {
            return Ok(made);
        }
        let current = std::mem::replace(&mut self.current, self.out.entry);
        let made = self.early_kind(key).map(|kind| {
            let index = self.image_index(kind, before.index, null);
            self.out.heap(self.current, index, access)
        });
        self.current = current;
        let made = made?;
        self.images.handles.insert(held, made);
        Ok(made)
    }

    /// The kind word of the record at byte `byte` of the table of the root
    /// parameter at `place`, `key`, read once in the entry block, where
    /// lowering stands.
    ///
    /// # Errors
    ///
    /// As [`Attempt::kind_word`].
    fn early_kind(&mut self, key: (usize, u32)) -> Result<dxil::Value, &'static str> {
        if let Some(&made) = self.images.early.get(&key) {
            return Ok(made);
        }
        let made = self.kind_word(key.0, key.1, None)?;
        self.images.early.insert(key, made);
        Ok(made)
    }

    /// The kind word of the record the descriptor load `load` reads from
    /// its dword `first`, at byte `byte`, plus the value `computed` where
    /// there is one, of the table of the root parameter at `place`, read
    /// once a block.
    ///
    /// # Errors
    ///
    /// As [`Attempt::kind_word`].
    fn block_kind(
        &mut self,
        (load, first): (Site, u32),
        place: usize,
        (byte, computed): (u32, Option<Value>),
    ) -> Result<dxil::Value, &'static str> {
        let key = (self.current, load, first);
        if let Some(&made) = self.images.made.get(&key) {
            return Ok(made);
        }
        let made = self.kind_word(place, byte, computed)?;
        self.images.made.insert(key, made);
        Ok(made)
    }

    /// The kind word of the record at byte `byte`, plus the value `computed`
    /// where there is one, of the table of the root parameter at `place`,
    /// read from the image in the current block; 0 for a slot past the
    /// image.
    ///
    /// # Errors
    ///
    /// As [`Attempt::record_slot`].
    fn kind_word(
        &mut self,
        place: usize,
        byte: u32,
        computed: Option<Value>,
    ) -> Result<dxil::Value, &'static str> {
        let [start, held] = self.record_slot(place, byte, computed)?;
        let skip = self.int(KIND_BYTE);
        let at = self.binary(Binary::Add, start, skip);
        let image = self.out.root_srv(IMAGE_SLOT);
        let undefined = self.out.module.undef(self.out.types.int);
        let kind = self.load_raw(image, [at, undefined], 1)[0];
        let zero = self.int(0);
        Ok(self.select(held, kind, zero))
    }

    /// The heap index a texture's record of kind word `kind` gives, in the
    /// current block: the view of the image handle it names where the
    /// region holds that handle; `before`, the index of the entry's view as
    /// read before, where it names no view or is unmarked, as a slot past
    /// the image reads; else the slot `null`, as for a view of another kind
    /// or a handle past the region.
    fn image_index(&mut self, kind: dxil::Value, before: dxil::Value, null: u32) -> dxil::Value {
        let image = self.int(IMAGE_KIND);
        let number = self.binary(Binary::Sub, kind, image);
        let handles = self.int(self.host.handles);
        let named = self.compare(Predicate::ULt, number, handles);
        let base = self.int(self.host.handle_base);
        let slot = self.binary(Binary::Add, number, base);
        let none = self.int(NO_KIND);
        let unnamed = self.compare(Predicate::Eq, kind, none);
        let shift = self.int(MARK_SHIFT);
        let top = self.binary(Binary::LShr, kind, shift);
        let mark = self.int(NO_KIND >> MARK_SHIFT);
        let unmarked = self.compare(Predicate::Ne, top, mark);
        let viewed = self.binary(Binary::Or, unnamed, unmarked);
        let null = self.int(null);
        let other = self.select(viewed, before, null);
        self.select(named, slot, other)
    }

    /// The heap slot of the null of the texture an access needing `need`
    /// declares, past the handles: at the place of its dimension and of its
    /// element's class, unsigned for an unsigned integer, signed for a
    /// signed one and float otherwise.
    fn null_of(&self, need: Need) -> u32 {
        let (kind, element) = match need {
            Need::Texture { kind, element, .. } => (kind, element),
            _ => (0, 0),
        };
        let class = match element & COMPONENT {
            3 | 5 | 7 => 1,
            2 | 4 | 6 => 2,
            _ => 0,
        };
        self.host
            .handle_base
            .saturating_add(self.host.handles)
            .saturating_add(texture_null(kind, class))
    }

    /// Notes the record at byte `byte` of the table of the root parameter
    /// at `place`, read at `address`, as a texture's: its entry among those
    /// whose textures are read through records where the place is named
    /// outright, and the program as one a check on made-up views cannot
    /// run.
    fn note_image(&mut self, place: usize, address: Address, byte: u32) {
        reads::unseen(THROUGH_RECORDS);
        if address.computed.is_some() {
            return;
        }
        if let Some(parameter) = self.native.layout.get(place) {
            self.images
                .read
                .insert((parameter.slot, byte >> VIEW_SHIFT));
        }
    }
}
