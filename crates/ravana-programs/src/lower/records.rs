//! Buffers read through their records
//! ([`super::options::HostFacts::buffer_records`]). A load of a buffer a
//! table's entry holds as a view for reading reads the entry's slot in the
//! image of the title's view heap: its kind word and the console's buffer
//! descriptor, once at the program's start where no value moves the place;
//! a slot past the image's reads as one that does not read by address.
//!
//! Where the kind word says the buffer reads by address, one copy holds
//! every byte of its range, so a byte's place in the copy's view is its
//! address less the copy's start. That place is found once for the
//! descriptor's base: in the fed graphics heap's view where the fed heap
//! holds the base; else in the copy the memory directory gives the base's
//! page, or a split page's sub-page, a page with no copy reading zeros and
//! recorded as a fault. A record at a fixed place has its base's place
//! found at the program's start with no branch, its fault recorded in the
//! first block reading it; one at a computed place has it found once a
//! block, the directory read only where the fed heap does not hold the
//! base. Each access then reads the twin for reading of the copy's view in
//! the copies run ([`super::options::HostFacts::copies_run`]) at the
//! base's place plus its own offset, each dword bounded as the console
//! bounds it, out of range reading 0, the view's index the wave's where the
//! descriptor is. Any other record reads through the entry's view as
//! before; the two ways branch on the kind word.
//!
//! Where buffers are read through their handles
//! ([`super::options::HostFacts::buffer_handles`]), a record that does not
//! read by address reads through the view of the buffer handle its kind
//! word names instead, or the null of a raw view where it names none, so
//! no such load reads the entry's view. Both ways are then raw views for
//! reading in the view heap, so no access branches: the record's view, the
//! copy's twin or the handle's, and its base's place in it, the one found
//! or 0, are picked once a record, and each access reads that view once,
//! bounded as the console bounds it. A branch and a load in each way for
//! every access left the driver's compiler minutes on the largest
//! programs. A typed load of 32-bit channels reads the handle's view, or a
//! typed null, too. A record at a fixed place has its view made at the
//! program's start.

use std::collections::BTreeSet;

use super::attempt::{Attempt, Form};
use super::buffer::{NARROW_INDEX, Narrow, UNKNOWN_STRIDE, ZERO};
use super::descriptor::{Need, OUTSIDE_HEAPS, VIEW_SHIFT};
use super::global::BaseEntry;
use super::operand::UNREAD;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Block, Cast, Predicate};
use crate::emit::binding::{
    BY_ADDRESS, BY_HANDLE, DESCRIPTOR_BYTE, FED_START_SHIFT, FED_VALUE, HostWord, IMAGE_SLOT,
    KIND_BYTE, NOT_EXACT, RAW_BUFFER_NULL, TYPED_BUFFER_NULL, VIEW_DESCRIPTOR_BYTES,
};
use crate::emit::program::HeapAccess;
use crate::front::ir::{Op, Site, Value};
use crate::hash::FastMap;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, Memory, NULL};
use crate::native::{ResourceKind, RootKind};
use crate::trace::{Address, Base, Source};

/// The out-of-range select bounding an index by the records and an offset
/// by the stride.
const STRIDED: u32 = 0;

/// The out-of-range select bounding by the records being some alone.
const ANY_RECORDS: u32 = 2;

/// The out-of-range select bounding an offset by the records as bytes.
const BYTES: u32 = 3;

/// The bits of a descriptor's stride.
const STRIDE_BITS: u32 = 0x3FFF;

/// The bits of a descriptor's base above its low dword.
const HIGH_BITS: u32 = 0xFFFF;

/// The bits of a byte's place within a view slot.
const IN_SLOT: u32 = VIEW_DESCRIPTOR_BYTES - 1;

/// What a lowering keeps of the records it reads.
#[derive(Debug, Default)]
pub(super) struct Records {
    /// The records at places no value moves, read in the entry block, by
    /// root parameter and byte.
    early: FastMap<(usize, u32), Record>,
    /// The records at places the program computes, by the block they may
    /// be read in, the descriptor load and its dword.
    made: FastMap<(Block, Site, u32), Record>,
    /// The places of records' bases, by the block they may be read in, the
    /// descriptor load and its dword.
    placed: FastMap<(Block, Site, u32), Placed>,
    /// The places of the bases of the records at places no value moves,
    /// found in the entry block, by root parameter and byte.
    hoisted: FastMap<(usize, u32), Hoisted>,
    /// Those of them whose page's fault is recorded.
    faulted: BTreeSet<(usize, u32)>,
    /// The table entries read through records at places named outright,
    /// by root slot and number.
    pub(super) read: BTreeSet<(u8, u32)>,
    /// The table entries at places named outright whose views are read
    /// outside the arms of records that do not read by address.
    pub(super) viewed: BTreeSet<(u8, u32)>,
    /// How deep in such arms lowering is.
    arms: u32,
    /// The views of the buffer handles records at places no value moves
    /// name, made in the entry block, by root parameter, byte, resource
    /// properties and whether the index may differ between lanes.
    handles_early: FastMap<(usize, u32, [u32; 2], bool), dxil::Value>,
    /// The views of the buffer handles records at places the program
    /// computes name, by the block they are made in, the descriptor load,
    /// its dword and the resource properties.
    handles_made: FastMap<(Block, Site, u32, [u32; 2]), dxil::Value>,
    /// The views records at places no value moves are read through and
    /// their bases' places in them, made in the entry block, by root
    /// parameter and byte.
    views_early: FastMap<(usize, u32), [dxil::Value; 2]>,
    /// The views records at places the program computes are read through
    /// and their bases' places in them, by the block they may be read in,
    /// the descriptor load and its dword.
    views_made: FastMap<(Block, Site, u32), [dxil::Value; 2]>,
}

/// A buffer's record as an access reads it.
#[derive(Debug, Clone, Copy)]
struct Record {
    /// Its kind word, 0 for a slot past the image.
    kind: dxil::Value,
    /// Its descriptor's four dwords.
    words: [dxil::Value; 4],
    /// Whether its kind word says the buffer reads by address.
    by_address: dxil::Value,
    /// Its descriptor's base, the low dword.
    low: dxil::Value,
    /// Its base's bits 32 to 47.
    high: dxil::Value,
    /// Its stride.
    stride: dxil::Value,
    /// Its records.
    records: dxil::Value,
    /// Whether the fed heap holds its base, and the base's byte in the fed
    /// heap's view; none without the fed path.
    fed: Option<[dxil::Value; 2]>,
    /// What its out-of-range select bounds.
    bounds: Bounds,
}

/// What a descriptor's out-of-range select bounds, worked out once.
#[derive(Debug, Clone, Copy)]
struct Bounds {
    /// Whether it has records at all.
    any: dxil::Value,
    /// Whether it bounds an index and offsets by the stride: select 0.
    strided: dxil::Value,
    /// Whether it bounds by records at all alone: select 2.
    unindexed: dxil::Value,
    /// Whether it bounds offsets by the records as bytes: select 3.
    bytes: dxil::Value,
    /// Whether it bounds no offset: selects 1 and 2.
    untested: dxil::Value,
    /// What it bounds offsets by: the stride for select 0, else the
    /// records.
    limit: dxil::Value,
    /// What an access with no index has room to: the limit, 0 where its
    /// gate shuts.
    cap: dxil::Value,
    /// The room of an access with no index where no offset is bounded:
    /// every byte, none where its gate shuts.
    open: dxil::Value,
}

/// Where the base of a record at a fixed place reads by address, found in
/// the entry block: the copy's value in the copies run and the base's byte
/// in its view, and whether the base's page has no copy, and that page.
#[derive(Debug, Clone, Copy)]
struct Hoisted {
    /// The copy's value.
    value: dxil::Value,
    /// The base's byte in its view.
    byte: dxil::Value,
    /// Whether the record reads by address through the directory and its
    /// base's page has no copy.
    absent: dxil::Value,
    /// The base's page.
    page: dxil::Value,
}

/// Where a record's base reads by address: the copy's value in the copies
/// run and the base's byte in its view.
#[derive(Debug, Clone, Copy)]
struct Placed {
    /// The copy's value.
    value: dxil::Value,
    /// The base's byte in its view.
    byte: dxil::Value,
}

/// What a vector load through a record moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Moved {
    /// One to four dwords.
    Dwords(u8),
    /// A byte or 16 bits.
    Field(Narrow),
}

/// The parts of a vector access's place.
#[derive(Debug, Clone, Copy)]
struct Parts {
    /// The index, where the access takes one.
    index: Option<dxil::Value>,
    /// The offset register's bytes and the immediate's.
    local: dxil::Value,
    /// The scalar offset's bytes.
    scalar: dxil::Value,
}

impl<'a> Attempt<'a> {
    /// The descriptor load and its dword of the buffer `source` names where
    /// loads read it through its record: one loaded from a table whose
    /// entry the program declares a view for reading of four dwords, at a
    /// slot's first byte or a place the program computes; none for any
    /// other, or with records off.
    pub(super) fn record_entry(&self, source: &Source) -> Option<(Site, u32)> {
        if !self.host.buffer_records {
            return None;
        }
        let Source::Loaded { load, first } = *source else {
            return None;
        };
        let binding = self.table_binding(load, first)?;
        let address = self.trace.accesses.get(&load)?;
        let byte = address.offset.wrapping_add(4 * first);
        let placed = address.computed.is_some() || byte & IN_SLOT == 0;
        (binding.kind == ResourceKind::Srv && binding.descriptor_dwords == 4 && placed)
            .then_some((load, first))
    }

    /// Lowers the load `op`, whose memory fields are `memory`, of what
    /// `moved` says through the buffer `source` names, whose record the
    /// descriptor load `load` reads from its dword `first`: where buffers
    /// are read through their handles, once through the record's view,
    /// each dword bounded as the console bounds it; else by address where
    /// the record says so, bounded so too, or as before through the entry's
    /// view, bounded by it; written under the guard.
    ///
    /// # Errors
    ///
    /// Refuses data in anything but VGPRs by the instruction's name, and an
    /// index of a stride the entry's binding gives that is not a whole
    /// number of dwords; returns why the record, a register or the view
    /// cannot be had.
    pub(super) fn record_load(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        (load, first): (Site, u32),
        moved: Moved,
    ) -> Result<(), &'static str> {
        let name = op.machine.name();
        let Some(Field::Vector { register, .. }) = memory.data else {
            return Err(name);
        };
        let guard = self.guard()?;
        let record = self.record(load, first)?;
        let parts = self.parts(op, memory)?;
        let offset = self.folded(source, parts, moved)?;
        let ends: Vec<u32> = match moved {
            Moved::Dwords(count) => (1..=u32::from(count)).map(|dword| 4 * dword).collect(),
            Moved::Field(narrow) => vec![narrow.bits / 8],
        };
        let inside = self.inside(&record, parts, &ends);
        let placed = self.record_place(&record, (load, first));
        let view = self.record_view(&record, placed, (load, first));
        let [handle, byte] = view;
        let words = if self.reads_handles() {
            let at = self.binary(Binary::Add, byte, offset);
            let words = self.moved_at(handle, at, moved);
            self.bounded(&words, &inside)
        } else {
            let words = self.arms(
                record.by_address,
                |attempt| {
                    let at = attempt.binary(Binary::Add, byte, offset);
                    let words = attempt.moved_at(handle, at, moved);
                    Ok(attempt.bounded(&words, &inside))
                },
                |attempt| attempt.in_arm(|arm| arm.entry_load(op, memory, source, moved)),
            )?;
            self.keep(record, (placed, view), (load, first));
            words
        };
        for (word, register) in words.into_iter().zip(u16::from(register)..) {
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// The `count` dwords the scalar buffer load `op`, whose memory fields
    /// are `memory`, reads through the buffer `source` names, whose record
    /// the descriptor load `load` reads from its dword `first`, at the
    /// base's place and offsets rounded down to dwords, each dword past the
    /// records, times the stride where it has one, read as 0: where buffers
    /// are read through their handles, once through the record's view;
    /// else by address where the record says so, or as before, bounded by
    /// the entry's view.
    ///
    /// # Errors
    ///
    /// Returns why the record, the scalar offset or the view cannot be had.
    pub(super) fn record_scalar(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        (load, first): (Site, u32),
        count: u8,
    ) -> Result<Vec<dxil::Value>, &'static str> {
        let record = self.record(load, first)?;
        let total = self.scalar_bytes(op, memory)?;
        let inside = self.scalar_inside(&record, total, count);
        let placed = self.record_place(&record, (load, first));
        let view = self.record_view(&record, placed, (load, first));
        let [handle, byte] = view;
        if self.reads_handles() {
            let byte = self.masked(byte, !3);
            let at = self.binary(Binary::Add, byte, total);
            let words = self.raw_words(handle, at, count);
            return Ok(self.bounded(&words, &inside));
        }
        let words = self.arms(
            record.by_address,
            |attempt| {
                let byte = attempt.masked(byte, !3);
                let at = attempt.binary(Binary::Add, byte, total);
                let words = attempt.raw_words(handle, at, count);
                Ok(attempt.bounded(&words, &inside))
            },
            |attempt| {
                attempt.in_arm(|arm| {
                    let resource = arm.resource(source, Need::Raw { unordered: false })?;
                    let byte = arm.scalar_offsets(op, memory, resource.offset)?;
                    Ok(arm.raw_words(resource.handle, byte, count))
                })
            },
        )?;
        self.keep(record, (placed, view), (load, first));
        Ok(words)
    }

    /// What `emit` gives, lowered as the arm of a record that does not read
    /// by address, or as the way a texture's record takes where it names no
    /// view, so the views it reads leave their entries among those read
    /// through records.
    pub(super) fn in_arm<T>(&mut self, emit: impl FnOnce(&mut Self) -> T) -> T {
        self.records.arms += 1;
        let made = emit(self);
        self.records.arms -= 1;
        made
    }

    /// Notes that the view of the descriptor the load `load` reads from its
    /// dword `first` is read, where that is outside the arms of records
    /// that do not read by address and the place is a table's named
    /// outright: its entry is then not one whose list word only records
    /// read.
    pub(super) fn note_viewed(&mut self, load: Site, first: u32) {
        if self.records.arms != 0 {
            return;
        }
        let Some(address) = self.trace.accesses.get(&load) else {
            return;
        };
        let Some(parameter) = self.place_of(address) else {
            return;
        };
        if address.computed.is_none() {
            let byte = address.offset.wrapping_add(4 * first);
            self.records.viewed.insert((parameter, byte >> VIEW_SHIFT));
        }
    }

    /// The root slot of the table `address` counts from; none for anything
    /// else.
    fn place_of(&self, address: &Address) -> Option<u8> {
        let Base::Parameter(place) = address.base else {
            return None;
        };
        self.native
            .layout
            .get(place)
            .filter(|parameter| parameter.kind == RootKind::Table)
            .map(|parameter| parameter.slot)
    }

    /// Gives each dword of the descriptor load at `site` that `read` says
    /// is read as a number, of a descriptor read through its record, its
    /// record's dword where its kind word says the slot holds a buffer's
    /// descriptor, else what `forms` held of it, or 0.
    pub(super) fn record_numbers(&mut self, site: Site, read: &[bool], forms: &mut [Form]) {
        let count = u32::try_from(forms.len()).unwrap_or(0);
        for first in (0..count).step_by(4) {
            let place = |dword: u32| usize::try_from(first + dword).unwrap_or(usize::MAX);
            let wanted = (0..4).any(|dword| read.get(place(dword)).copied().unwrap_or(false));
            let source = Source::Loaded { load: site, first };
            if !wanted || self.record_entry(&source).is_none() {
                continue;
            }
            let Ok(record) = self.record(site, first) else {
                continue;
            };
            let twenty = self.int(20);
            let top = self.binary(Binary::LShr, record.kind, twenty);
            let [address, handled, inexact] = [BY_ADDRESS, BY_HANDLE, NOT_EXACT].map(|word| {
                let kind = self.int(word >> 20);
                self.compare(Predicate::Eq, top, kind)
            });
            let either = self.binary(Binary::Or, address, handled);
            let described = self.binary(Binary::Or, either, inexact);
            let zero = self.int(0);
            for (dword, &word) in (0..).zip(&record.words) {
                let at = place(dword);
                if !read.get(at).copied().unwrap_or(false) {
                    continue;
                }
                let Some(form) = forms.get_mut(at) else {
                    continue;
                };
                let kept = match *form {
                    Form::Number(number) => number,
                    _ => zero,
                };
                *form = Form::Number(self.select(described, word, kept));
            }
        }
    }

    /// The dwords `then` gives where `condition` holds and those `otherwise`
    /// gives elsewhere, each made in a block of its own and joined after
    /// them, where lowering goes on.
    ///
    /// # Errors
    ///
    /// Returns why either cannot give its dwords.
    pub(super) fn arms(
        &mut self,
        condition: dxil::Value,
        then: impl FnOnce(&mut Self) -> Result<Vec<dxil::Value>, &'static str>,
        otherwise: impl FnOnce(&mut Self) -> Result<Vec<dxil::Value>, &'static str>,
    ) -> Result<Vec<dxil::Value>, &'static str> {
        let taken = self.out.module.block();
        let other = self.out.module.block();
        let joined = self.out.module.block();
        self.out
            .module
            .branch(self.current, condition, taken, other);
        self.current = taken;
        let first = then(self)?;
        let first_end = self.current;
        self.out.module.jump(first_end, joined);
        self.current = other;
        let second = otherwise(self)?;
        let second_end = self.current;
        self.out.module.jump(second_end, joined);
        self.current = joined;
        let int = self.out.types.int;
        Ok(first
            .into_iter()
            .zip(second)
            .map(|(one, two)| {
                let phi = self.out.module.phi(joined, int);
                self.out.module.incoming(phi, one, first_end);
                self.out.module.incoming(phi, two, second_end);
                phi
            })
            .collect())
    }

    /// The dwords `emit` gives where `condition` holds, made in a block
    /// only those lanes enter, and `kept` in the others, joined after it,
    /// where lowering goes on.
    pub(super) fn when(
        &mut self,
        condition: dxil::Value,
        kept: &[dxil::Value],
        emit: impl FnOnce(&mut Self) -> Vec<dxil::Value>,
    ) -> Vec<dxil::Value> {
        let before = self.current;
        let inside = self.out.module.block();
        let after = self.out.module.block();
        self.out.module.branch(before, condition, inside, after);
        self.current = inside;
        let made = emit(self);
        let end = self.current;
        self.out.module.jump(end, after);
        self.current = after;
        let int = self.out.types.int;
        made.into_iter()
            .zip(kept)
            .map(|(made, &kept)| {
                let phi = self.out.module.phi(after, int);
                self.out.module.incoming(phi, made, end);
                self.out.module.incoming(phi, kept, before);
                phi
            })
            .collect()
    }

    /// The record the descriptor load `load` reads from its dword `first`:
    /// read once in the entry block where no value moves its place and
    /// handles are made once, else once a block; its entry named among
    /// those read through records where its place is named outright.
    ///
    /// # Errors
    ///
    /// Refuses a load from anything but a table or a heap, and returns why
    /// the computed part of its place is missing.
    fn record(&mut self, load: Site, first: u32) -> Result<Record, &'static str> {
        let address = *self.trace.accesses.get(&load).ok_or(OUTSIDE_HEAPS)?;
        let (place, _) = self.heap_parameter(&address)?;
        let byte = address.offset.wrapping_add(4 * first);
        self.note_record(place, address, byte);
        if address.computed.is_none() && self.switches.handles_once {
            if let Some(&made) = self.records.early.get(&(place, byte)) {
                return Ok(made);
            }
            let current = std::mem::replace(&mut self.current, self.out.entry);
            let made = self.read_record(place, byte, None);
            self.current = current;
            let made = made?;
            self.records.early.insert((place, byte), made);
            return Ok(made);
        }
        let key = (self.current, load, first);
        if let Some(&made) = self.records.made.get(&key) {
            return Ok(made);
        }
        let made = self.read_record(place, byte, address.computed)?;
        self.records.made.insert(key, made);
        Ok(made)
    }

    /// Keeps `record`, the place of its base `placed` and the view it is
    /// read through `view`, of the descriptor the load `load` reads from
    /// its dword `first`, for the accesses lowered on in the current block,
    /// which the block they were made in leads to.
    fn keep(
        &mut self,
        record: Record,
        (placed, view): (Placed, [dxil::Value; 2]),
        (load, first): (Site, u32),
    ) {
        let key = (self.current, load, first);
        self.records.made.insert(key, record);
        self.records.placed.insert(key, placed);
        self.records.views_made.insert(key, view);
    }

    /// Notes the record at byte `byte` of the table of the root parameter
    /// at `place` read at `address`: its entry among those read through
    /// records where the place is named outright. A check on made-up views
    /// gives every buffer view it makes a record, so the program stays one
    /// it can run.
    fn note_record(&mut self, place: usize, address: Address, byte: u32) {
        if address.computed.is_some() {
            return;
        }
        if let Some(parameter) = self.native.layout.get(place) {
            self.records
                .read
                .insert((parameter.slot, byte >> VIEW_SHIFT));
        }
    }

    /// The record at byte `byte`, plus the value `computed` where there is
    /// one, of the table of the root parameter at `place`, read from the
    /// image in the current block: the kind word and the descriptor of the
    /// slot holding it, the table's place in the image its
    /// [`HostWord::TableRecords`] word, the descriptor's fields taken apart,
    /// what its out-of-range select bounds and, with the fed path, its base
    /// tested against the fed heap. A slot at or past the image's
    /// [`HostWord::ImageSlots`] is read at slot 0 and never reads by
    /// address.
    ///
    /// # Errors
    ///
    /// Refuses a place past the layout, and returns why the computed part
    /// is missing.
    fn read_record(
        &mut self,
        place: usize,
        byte: u32,
        computed: Option<Value>,
    ) -> Result<Record, &'static str> {
        let [slot_start, held] = self.record_slot(place, byte, computed)?;
        let zero = self.int(0);
        let image = self.out.root_srv(IMAGE_SLOT);
        let undefined = self.out.module.undef(self.out.types.int);
        let [kind_at, words_at] = [KIND_BYTE, DESCRIPTOR_BYTE].map(|skip| {
            let skip = self.int(skip);
            self.binary(Binary::Add, slot_start, skip)
        });
        let kind = self.load_raw(image, [kind_at, undefined], 1)[0];
        let kind = self.select(held, kind, zero);
        let words = self.load_raw(image, [words_at, undefined], 4);
        let marked = self.int(BY_ADDRESS);
        let by_address = self.compare(Predicate::Eq, kind, marked);
        let high = self.masked(words[1], HIGH_BITS);
        let sixteen = self.int(16);
        let raised = self.binary(Binary::LShr, words[1], sixteen);
        let stride = self.masked(raised, STRIDE_BITS);
        let bounds = self.bounds(words[3], stride, words[2]);
        let fed = if self.host.fed_path {
            Some(self.fed_of(words[0], high))
        } else {
            None
        };
        Ok(Record {
            kind,
            words: [words[0], words[1], words[2], words[3]],
            by_address,
            low: words[0],
            high,
            stride,
            records: words[2],
            fed,
            bounds,
        })
    }

    /// Where the record at byte `byte`, plus the value `computed` where
    /// there is one, of the table of the root parameter at `place` lies in
    /// the image, in the current block: the byte its slot starts at, the
    /// table's place in the image its [`HostWord::TableRecords`] word, slot
    /// 0's for a slot at or past the image's [`HostWord::ImageSlots`]; and
    /// whether the image holds it.
    ///
    /// # Errors
    ///
    /// Refuses a place past the layout, and returns why the computed part
    /// is missing.
    pub(super) fn record_slot(
        &mut self,
        place: usize,
        byte: u32,
        computed: Option<Value>,
    ) -> Result<[dxil::Value; 2], &'static str> {
        let slot = self
            .native
            .layout
            .get(place)
            .map(|parameter| u32::from(parameter.slot))
            .ok_or(OUTSIDE_HEAPS)?;
        let start = self.host_word(HostWord::TableRecords, slot, 0);
        let skip = self.int(byte);
        let mut at = self.binary(Binary::Add, start, skip);
        if let Some(computed) = computed {
            let computed = self.number(computed)?;
            at = self.binary(Binary::Add, at, computed);
        }
        let shift = self.int(VIEW_SHIFT);
        let index = self.binary(Binary::LShr, at, shift);
        let slots = self.host_word(HostWord::ImageSlots, 0, 0);
        let held = self.compare(Predicate::ULt, index, slots);
        let slot_start = self.masked(at, !IN_SLOT);
        let zero = self.int(0);
        Ok([self.select(held, slot_start, zero), held])
    }

    /// What the out-of-range select of the descriptor whose dword 3 is
    /// `fourth`, of `stride` and `records`, bounds, in the current block.
    fn bounds(&mut self, fourth: dxil::Value, stride: dxil::Value, records: dxil::Value) -> Bounds {
        let twenty_eight = self.int(28);
        let top = self.binary(Binary::LShr, fourth, twenty_eight);
        let range = self.masked(top, 3);
        let zero = self.int(0);
        let any = self.compare(Predicate::Ne, records, zero);
        let [strided, unindexed, bytes] = [STRIDED, ANY_RECORDS, BYTES].map(|select| {
            let select = self.int(select);
            self.compare(Predicate::Eq, range, select)
        });
        let truth = self.out.module.bool(true);
        let tested = self.binary(Binary::Or, strided, bytes);
        let untested = self.binary(Binary::Xor, tested, truth);
        let ungated = self.select(bytes, truth, any);
        let limit = self.select(strided, stride, records);
        let [cap, open] = self.room_of(ungated, limit);
        Bounds {
            any,
            strided,
            unindexed,
            bytes,
            untested,
            limit,
            cap,
            open,
        }
    }

    /// The cap and the open room of an access whose gate is `gate`, of a
    /// descriptor bounding offsets by `limit`: the limit and every byte
    /// where the gate opens, 0 and 0 where it shuts.
    fn room_of(&mut self, gate: dxil::Value, limit: dxil::Value) -> [dxil::Value; 2] {
        let zero = self.int(0);
        let all = self.int(u32::MAX);
        [self.select(gate, limit, zero), self.select(gate, all, zero)]
    }

    /// Whether the fed heap, as its host words give it, holds the base
    /// `[low, high]`, and the base's byte in the fed heap's view.
    fn fed_of(&mut self, low: dxil::Value, high: dxil::Value) -> [dxil::Value; 2] {
        let start = self.host_word(HostWord::FedStart, 0, 0);
        let length = self.host_word(HostWord::FedLength, 0, 0);
        let shift = self.int(FED_START_SHIFT);
        let start_low = self.binary(Binary::Shl, start, shift);
        let rest = self.int(32 - FED_START_SHIFT);
        let start_high = self.binary(Binary::LShr, start, rest);
        let byte = self.binary(Binary::Sub, low, start_low);
        let borrowed = self.compare(Predicate::ULt, low, start_low);
        let borrow = self.widen(borrowed);
        let above = self.binary(Binary::Sub, high, start_high);
        let above = self.binary(Binary::Sub, above, borrow);
        let zero = self.int(0);
        let same = self.compare(Predicate::Eq, above, zero);
        let inside = self.compare(Predicate::ULt, byte, length);
        [self.binary(Binary::And, same, inside), byte]
    }

    /// Where the base of `record`, of the descriptor the load `load` reads
    /// from its dword `first`, reads by address, once a block: as the entry
    /// block found it for a record at a fixed place, its fault recorded in
    /// the first block that reads it where the program may write views of
    /// its own; else found in the current block.
    fn record_place(&mut self, record: &Record, (load, first): (Site, u32)) -> Placed {
        if let Some(&made) = self.records.placed.get(&(self.current, load, first)) {
            return made;
        }
        let placed = match self.fixed_place(load, first) {
            Some(key) => {
                let hoisted = self.hoisted(record, key);
                if self.out.reports_views() && self.records.faulted.insert(key) {
                    self.fault_at(hoisted.page, hoisted.absent);
                }
                Placed {
                    value: hoisted.value,
                    byte: hoisted.byte,
                }
            }
            None => self.block_place(record),
        };
        self.records
            .placed
            .insert((self.current, load, first), placed);
        placed
    }

    /// The root parameter and byte of the record the descriptor load `load`
    /// reads from its dword `first`, where it lies at a place no value moves
    /// and handles are made once, so it is read in the entry block; none for
    /// any other.
    fn fixed_place(&self, load: Site, first: u32) -> Option<(usize, u32)> {
        self.trace
            .accesses
            .get(&load)
            .filter(|address| address.computed.is_none() && self.switches.handles_once)
            .and_then(|address| {
                let (place, _) = self.heap_parameter(address).ok()?;
                Some((place, address.offset.wrapping_add(4 * first)))
            })
    }

    /// Where the base of `record`, of a descriptor read at the fixed place
    /// `key`, reads by address, found once in the entry block with no
    /// branch: the fed heap's value where the fed heap holds the base, else
    /// the copy's the directory gives it, read whatever the record says.
    fn hoisted(&mut self, record: &Record, key: (usize, u32)) -> Hoisted {
        if let Some(&made) = self.records.hoisted.get(&key) {
            return made;
        }
        let current = std::mem::replace(&mut self.current, self.out.entry);
        let fed = self.int(FED_VALUE);
        let zero = self.int(0);
        let falsity = self.out.module.bool(false);
        let [held, fed_byte] = record.fed.unwrap_or([falsity, zero]);
        let wanted = self.select(held, falsity, record.by_address);
        let BaseEntry { value, byte, page } = self.base_entry([record.low, record.high], true);
        let value = self.select(wanted, value, fed);
        let byte = self.select(wanted, byte, fed_byte);
        let none = self.compare(Predicate::Eq, value, zero);
        let absent = self.binary(Binary::And, wanted, none);
        self.current = current;
        let made = Hoisted {
            value,
            byte,
            absent,
            page,
        };
        self.records.hoisted.insert(key, made);
        made
    }

    /// Where the base of `record`, of a descriptor read at a place the
    /// program computes, reads by address, found in the current block: the
    /// fed heap's value where the fed heap holds the base; else, where the
    /// record reads by address, the copy's the directory gives it, read in
    /// a block only such lanes enter, a page with no copy recorded where
    /// the program may write views of its own.
    fn block_place(&mut self, record: &Record) -> Placed {
        let fed = self.int(FED_VALUE);
        let zero = self.int(0);
        let falsity = self.out.module.bool(false);
        let [held, byte] = record.fed.unwrap_or([falsity, zero]);
        let wanted = self.select(held, falsity, record.by_address);
        let found = self.when(wanted, &[fed, byte], |attempt| {
            let BaseEntry { value, byte, page } =
                attempt.base_entry([record.low, record.high], false);
            if attempt.out.reports_views() {
                let zero = attempt.int(0);
                let absent = attempt.compare(Predicate::Eq, value, zero);
                attempt.fault_at(page, absent);
            }
            vec![value, byte]
        });
        Placed {
            value: found[0],
            byte: found[1],
        }
    }

    /// The view `record`, of the descriptor the load `load` reads from its
    /// dword `first`, is read through and its base's place in it, the place
    /// of its base by address being `placed`: where buffers are read
    /// through their handles, the twin of the copy's view at that place
    /// where the record reads by address, else the view of the buffer
    /// handle it names from 0, picked with no branch; else the twin, for
    /// the record's way by address. Made once in the entry block for a
    /// record at a fixed place, else once a block.
    fn record_view(
        &mut self,
        record: &Record,
        placed: Placed,
        (load, first): (Site, u32),
    ) -> [dxil::Value; 2] {
        if let Some(key) = self.fixed_place(load, first) {
            if let Some(&made) = self.records.views_early.get(&key) {
                return made;
            }
            let current = std::mem::replace(&mut self.current, self.out.entry);
            let made = self.picked_view(record, placed, load);
            self.current = current;
            self.records.views_early.insert(key, made);
            return made;
        }
        let key = (self.current, load, first);
        if let Some(&made) = self.records.views_made.get(&key) {
            return made;
        }
        let made = self.picked_view(record, placed, load);
        self.records.views_made.insert(key, made);
        made
    }

    /// The view [`Attempt::record_view`] makes, and the base's place in it,
    /// in the current block, its index the wave's unless the descriptor the
    /// load `load` reads differs between lanes.
    fn picked_view(&mut self, record: &Record, placed: Placed, load: Site) -> [dxil::Value; 2] {
        let base = self.host_word(HostWord::CopiesBase, 0, 0);
        let past = self.int(self.host.copies_run);
        let twins = self.binary(Binary::Add, base, past);
        let twin = self.binary(Binary::Add, twins, placed.value);
        let need = Need::Raw { unordered: false };
        let (index, byte) = if self.reads_handles() {
            let handle = self.handle_index(record, need);
            let zero = self.int(0);
            (
                self.select(record.by_address, twin, handle),
                self.select(record.by_address, placed.byte, zero),
            )
        } else {
            (twin, placed.byte)
        };
        let view = self.out.heap(
            self.current,
            index,
            HeapAccess {
                sampler: false,
                non_uniform: self.per_lane_load(load),
                properties: Self::described(need),
                bounded: false,
            },
        );
        [view, byte]
    }

    /// The parts of the place of the vector access `op`, whose memory
    /// fields are `memory`: its index where it takes one, its offset
    /// register's bytes and its immediate's, and its scalar offset's.
    ///
    /// # Errors
    ///
    /// Returns why a register it reads is missing.
    fn parts(&mut self, op: &Op, memory: &Memory) -> Result<Parts, &'static str> {
        let vgpr = |attempt: &mut Self, dword| match memory.address[0] {
            Some(field) => attempt.dword(op, field, dword),
            None => Err(UNREAD),
        };
        let index = if memory.flags.idxen {
            Some(vgpr(self, 0)?)
        } else {
            None
        };
        let mut local = self.int(memory.offset.cast_unsigned());
        if memory.flags.offen {
            let vector = vgpr(self, u8::from(memory.flags.idxen))?;
            local = self.binary(Binary::Add, local, vector);
        }
        let scalar = match memory.soffset {
            None | Some(Field::Scalar { code: NULL, .. } | Field::Inline(ZERO)) => self.int(0),
            Some(field) => self.dword(op, field, 0)?,
        };
        Ok(Parts {
            index,
            local,
            scalar,
        })
    }

    /// The byte of the buffer `source` names an access of `parts` moving
    /// what `moved` says reaches: its offsets, and its index times the
    /// stride the entry's binding gives, or itself for a stride of one, as
    /// the entry's view is read.
    ///
    /// # Errors
    ///
    /// Refuses an index of a stride that is not a whole number of dwords.
    fn folded(
        &mut self,
        source: &Source,
        parts: Parts,
        moved: Moved,
    ) -> Result<dxil::Value, &'static str> {
        let offset = self.binary(Binary::Add, parts.local, parts.scalar);
        let Some(index) = parts.index else {
            return Ok(offset);
        };
        let stride = self.used(source).map_or(0, |binding| binding.stride);
        if stride == 1 {
            return Ok(self.binary(Binary::Add, offset, index));
        }
        if stride < 4 || !stride.is_multiple_of(4) {
            return Err(if matches!(moved, Moved::Field(_)) {
                NARROW_INDEX
            } else {
                UNKNOWN_STRIDE
            });
        }
        let stride = self.int(stride);
        let bytes = self.binary(Binary::Mul, index, stride);
        Ok(self.binary(Binary::Add, offset, bytes))
    }

    /// Whether each piece of an access of `parts` through `record` ending
    /// at `ends` bytes past its start lies in range, as the console's
    /// out-of-range select says: select 0 an index below the records and
    /// the offset register's and immediate's bytes, to the piece's end,
    /// within the stride; 1 the index alone, or for no index records at
    /// all; 2 records at all; 3 the offsets, to the piece's end, within the
    /// records as bytes.
    fn inside(&mut self, record: &Record, parts: Parts, ends: &[u32]) -> Vec<dxil::Value> {
        let bounds = record.bounds;
        let [cap, open] = match parts.index {
            Some(index) => {
                let counted = self.compare(Predicate::ULt, index, record.records);
                let gate = self.select(bounds.unindexed, bounds.any, counted);
                let truth = self.out.module.bool(true);
                let gate = self.select(bounds.bytes, truth, gate);
                self.room_of(gate, bounds.limit)
            }
            None => [bounds.cap, bounds.open],
        };
        let offset = self.binary(Binary::Add, parts.local, parts.scalar);
        let checked = self.select(bounds.strided, parts.local, offset);
        let least = self.integer_binary(Operation::UMin, checked, cap);
        let room = self.binary(Binary::Sub, cap, least);
        let room = self.select(bounds.untested, open, room);
        ends.iter()
            .map(|&end| {
                let end = self.int(end);
                self.compare(Predicate::UGe, room, end)
            })
            .collect()
    }

    /// `words` with each one whose piece `inside` says lies out of range
    /// 0.
    fn bounded(&mut self, words: &[dxil::Value], inside: &[dxil::Value]) -> Vec<dxil::Value> {
        let zero = self.int(0);
        words
            .iter()
            .zip(inside)
            .map(|(&word, &inside)| self.select(inside, word, zero))
            .collect()
    }

    /// What `moved` says of the raw view `handle` at `byte`.
    fn moved_at(
        &mut self,
        handle: dxil::Value,
        byte: dxil::Value,
        moved: Moved,
    ) -> Vec<dxil::Value> {
        match moved {
            Moved::Dwords(count) => {
                let undefined = self.out.module.undef(self.out.types.int);
                self.load_raw(handle, [byte, undefined], count)
            }
            Moved::Field(narrow) => vec![self.narrow_at(handle, byte, narrow)],
        }
    }

    /// What `moved` says of the buffer `source` names, as the access `op`,
    /// whose memory fields are `memory`, read it before records: through
    /// the entry's raw view.
    ///
    /// # Errors
    ///
    /// As [`Attempt::raw_place`].
    fn entry_load(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        moved: Moved,
    ) -> Result<Vec<dxil::Value>, &'static str> {
        match moved {
            Moved::Dwords(count) => {
                let (handle, at) = self.raw_place(op, memory, source, false)?;
                Ok(self.load_raw(handle, at, count))
            }
            Moved::Field(narrow) => {
                let (handle, [byte, _]) = self.place(op, memory, source, (false, true))?;
                Ok(vec![self.narrow_at(handle, byte, narrow)])
            }
        }
    }

    /// The bytes a scalar buffer load `op`, whose memory fields are
    /// `memory`, reads from past its descriptor's base: its immediate and
    /// its scalar offset, unless that is the null SGPR, each rounded down
    /// to a dword.
    ///
    /// # Errors
    ///
    /// Returns why the scalar offset is missing.
    fn scalar_bytes(&mut self, op: &Op, memory: &Memory) -> Result<dxil::Value, &'static str> {
        let mut total = self.int(memory.offset.cast_unsigned() & !3);
        if let Some(field @ Field::Scalar { code, .. }) = memory.soffset
            && code != NULL
        {
            let scalar = self.dword(op, field, 0)?;
            let scalar = self.masked(scalar, !3);
            total = self.binary(Binary::Add, total, scalar);
        }
        Ok(total)
    }

    /// Whether each of `count` dwords a scalar load reads `total` bytes
    /// past the base of `record` lies within its records, times its stride
    /// where it has one.
    fn scalar_inside(
        &mut self,
        record: &Record,
        total: dxil::Value,
        count: u8,
    ) -> Vec<dxil::Value> {
        let long = self.out.module.int(64);
        let [records, stride, total] = [record.records, record.stride, total]
            .map(|dword| self.out.module.cast(self.current, Cast::ZExt, dword, long));
        let strided = self.binary(Binary::Mul, records, stride);
        let none = self.out.module.i64(0);
        let unstrided = self.compare(Predicate::Eq, stride, none);
        let limit = self.select(unstrided, records, strided);
        let fits = self.compare(Predicate::ULe, total, limit);
        let room = self.binary(Binary::Sub, limit, total);
        (1..=u64::from(count))
            .map(|dword| {
                let end = self.out.module.i64(4 * dword);
                let enough = self.compare(Predicate::UGe, room, end);
                self.binary(Binary::And, fits, enough)
            })
            .collect()
    }

    /// Whether a record that does not read by address reads through the
    /// buffer handle its kind word names: with records, buffer handles and
    /// a region of handles.
    pub(super) const fn reads_handles(&self) -> bool {
        self.host.buffer_records && self.host.buffer_handles && self.host.handles != 0
    }

    /// The view a typed load needing `need` through the buffer `source`
    /// names reads where buffers are read through their handles: for a load
    /// of four floats through a table's view for reading whose record is
    /// read, the view of the buffer handle the record names or a typed
    /// null; none for any other load, which reads as before.
    ///
    /// # Errors
    ///
    /// Returns why the record cannot be had.
    pub(super) fn typed_record(
        &mut self,
        source: &Source,
        need: Need,
    ) -> Result<Option<dxil::Value>, &'static str> {
        if !self.reads_handles() || need != (Need::Typed { unordered: false }) {
            return Ok(None);
        }
        let Some(entry) = self.record_entry(source) else {
            return Ok(None);
        };
        let record = self.record(entry.0, entry.1)?;
        Ok(Some(self.handled_view(&record, entry, need)))
    }

    /// The view of the buffer handle `record` names, of the descriptor the
    /// load `load` reads from its dword `first`, taken as `need` needs: the
    /// region's first slot plus the number its kind word gives, or the null
    /// of `need`'s kind past the handles for a kind word of another kind or
    /// a number past them. Made once in the entry block for a record at a
    /// fixed place, else once a block, its index the wave's unless the
    /// descriptor differs between lanes.
    fn handled_view(
        &mut self,
        record: &Record,
        (load, first): (Site, u32),
        need: Need,
    ) -> dxil::Value {
        let described = Self::described(need);
        let per_lane = self.per_lane_load(load);
        if let Some((place, byte)) = self.fixed_place(load, first) {
            let key = (place, byte, described, per_lane);
            if let Some(&made) = self.records.handles_early.get(&key) {
                return made;
            }
            let current = std::mem::replace(&mut self.current, self.out.entry);
            let made = self.handle_of(record, need, per_lane);
            self.current = current;
            self.records.handles_early.insert(key, made);
            return made;
        }
        let key = (self.current, load, first, described);
        if let Some(&made) = self.records.handles_made.get(&key) {
            return made;
        }
        let made = self.handle_of(record, need, per_lane);
        self.records.handles_made.insert(key, made);
        made
    }

    /// The view [`Attempt::handled_view`] makes, in the current block, its
    /// index marked as differing between lanes where `per_lane`.
    fn handle_of(&mut self, record: &Record, need: Need, per_lane: bool) -> dxil::Value {
        let index = self.handle_index(record, need);
        self.out.heap(
            self.current,
            index,
            HeapAccess {
                sampler: false,
                non_uniform: per_lane,
                properties: Self::described(need),
                bounded: false,
            },
        )
    }

    /// The heap index of the view of the buffer handle `record` names,
    /// taken as `need` needs, in the current block: the region's first
    /// slot plus the number its kind word gives, or the null of `need`'s
    /// kind past the handles for a kind word of another kind or a number
    /// past them. The kind word less the buffer handle kind's is the
    /// handle's number; any word of another kind, or none, lies 2^20 or
    /// more past it, beyond every region, so one comparison with the
    /// handles tells both.
    fn handle_index(&mut self, record: &Record, need: Need) -> dxil::Value {
        let first = self.int(BY_HANDLE);
        let number = self.binary(Binary::Sub, record.kind, first);
        let handles = self.int(self.host.handles);
        let taken = self.compare(Predicate::ULt, number, handles);
        let base = self.int(self.host.handle_base);
        let slot = self.binary(Binary::Add, base, number);
        let place = match need {
            Need::Typed { .. } => TYPED_BUFFER_NULL,
            Need::TypedWord { .. } => TYPED_BUFFER_NULL + 1,
            _ => RAW_BUFFER_NULL,
        };
        let nulls = self.host.handle_base.saturating_add(self.host.handles);
        let null = self.int(nulls.saturating_add(place));
        self.select(taken, slot, null)
    }
}
