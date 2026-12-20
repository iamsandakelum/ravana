//! Global memory and title memory by address. A global load whose address
//! the trace places in the code reads the constant table there, at the byte
//! each lane's address gives; a load of a byte or 16 bits takes its field
//! out of the dword holding it, widened by its sign for the signed forms.
//! Title memory by address goes through the memory directory: each 64 KiB
//! page's entry gives its copy's place in the heap past the copies' base
//! and the byte the page starts at there. A page without a copy reads
//! zeros through the null view at the base and drops what is written, and
//! is recorded in the fault list for the host to copy for later frames. A
//! buffer read through its record reads a split page's entry for the
//! sub-page its base lies in.

use super::atomic::{Atomic, atomic_operation};
use super::attempt::Attempt;
use super::reads;
use crate::dxil::op::properties;
use crate::dxil::{self, Binary, Cast, Predicate};
use crate::emit::binding::{
    DIRECTORY_PAGES, HostWord, SPLIT_ENTRIES, SPLIT_SLOT_BYTES, SUB_PAGE_SHIFT,
};
use crate::emit::program::HeapAccess;
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, Memory};
use crate::trace::Base;

/// Why a check on made-up views cannot give a program title memory it
/// reaches by address.
const BY_ADDRESS: &str = "title memory reached by address";

/// Why a global access whose address the trace does not follow is refused.
const UNTRACKED: &str = "an untracked global address";

/// Why a global access by address with a scalar base or to the local data
/// share is refused.
const SCALAR_BASE: &str = "a global address with a scalar base";

/// Why a global access by address not in a pair of VGPRs is refused.
const NOT_VGPRS: &str = "a global address not in VGPRs";

/// Why a global access through a root parameter's address is refused.
const THROUGH_ROOT: &str = "a global access through a root view";

/// How many bits a dword has.
const DWORD_BITS: u32 = 32;

/// The root SRV slot of the memory directory: two dwords a 64 KiB page of
/// title memory, its copy's place past the copies' base, bit 31 marking a
/// copy only for reading, and the byte the page starts at in the copy.
const DIRECTORY: u32 = 254;

/// The root UAV slot of the fault list: past its sink at dword 0, a dword
/// for each page reached without a copy.
const FAULTS: u32 = 253;

/// The last page the directory has an entry for.
const LAST_PAGE: u32 = (1 << 21) - 1;

/// The most rounds of a float maximum's or minimum's compare-exchange
/// loop.
const EXTREME_ROUNDS: u32 = 1 << 16;

/// The quiet bit of a float NaN.
const QUIET: u32 = 0x0040_0000;

/// The bits of a float but its sign.
const MAGNITUDE: u32 = 0x7FFF_FFFF;

/// The bits of +infinity.
const INFINITY: u32 = 0x7F80_0000;

/// The bit of a directory entry that marks a copy only for reading.
const READ_ONLY: u32 = 1 << 31;

/// The fault list's dwords past its sink.
const FAULT_SLOTS: u32 = 4095;

/// The bytes of a page within it.
const IN_PAGE: u32 = 0xFFFF;

/// The most dwords one load of title memory moves.
const GROUP: u8 = 4;

/// What title memory a buffer's record reads by address reads through.
#[derive(Debug, Clone, Copy)]
pub(super) struct BaseEntry {
    /// The copies run's value, 0 for none.
    pub(super) value: dxil::Value,
    /// The address's byte in that value's view.
    pub(super) byte: dxil::Value,
    /// The address's page, the directory's last for one past it.
    pub(super) page: dxil::Value,
}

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

/// The dwords the global store of width `width` moves; none for another.
fn store_dwords(width: &str) -> Option<u8> {
    Some(match width {
        "dword" => 1,
        "dwordx2" => 2,
        "dwordx3" => 3,
        "dwordx4" => 4,
        _ => return None,
    })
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
        let address = *self.trace.accesses.get(&self.site).ok_or(UNTRACKED)?;
        match address.base {
            Base::Code => {}
            Base::Memory => return self.global_by_address(op),
            Base::Parameter(_) => return Err(THROUGH_ROOT),
        }
        let width = width(name).ok_or(name)?;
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

    /// Lowers the global instruction `op` reaching title memory at the
    /// address in its pair of VGPRs plus its immediate offset, through the
    /// memory directory: a load of one to four dwords written under the
    /// guard; a store of one to four dwords, or an atomic on a dword, made
    /// in the lanes the guard holds in, the atomic's old value written back
    /// without a guard with `glc`.
    ///
    /// # Errors
    ///
    /// Refuses a scalar base and the local data share, an address not in a
    /// pair of VGPRs, any other instruction by its name, and returns why
    /// the address, the data or the guard cannot be had.
    fn global_by_address(&mut self, op: &Op) -> Result<(), &'static str> {
        let name = op.machine.name();
        let memory = op.fields.memory.ok_or(name)?;
        if memory.saddr.is_some() || memory.flags.lds {
            return Err(SCALAR_BASE);
        }
        let Some(pair @ Field::Vector { dwords: 2, .. }) = memory.address[0] else {
            return Err(NOT_VGPRS);
        };
        let low = self.dword(op, pair, 0)?;
        let high = self.dword(op, pair, 1)?;
        let address = self.offset_address([low, high], i64::from(memory.offset));
        let guard = self.guard()?;
        if let Some(Width::Dwords(count)) = width(name) {
            let Some(Field::Vector { register, .. }) = op.fields.destination else {
                return Err(name);
            };
            let (handle, byte) = self.memory_place(address, guard, false);
            let undefined = self.out.module.undef(self.out.types.int);
            let words = self.load_raw(handle, [byte, undefined], count);
            for (word, register) in words.into_iter().zip(u16::from(register)..) {
                self.write_vgpr(op, Register::vector(register), word, guard);
            }
            return Ok(());
        }
        if let Some(count) = name.strip_prefix("global_store_").and_then(store_dwords) {
            let data = memory.data.ok_or(name)?;
            let words = (0..count)
                .map(|dword| self.dword(op, data, dword))
                .collect::<Result<Vec<_>, _>>()?;
            let (handle, byte) = self.memory_place(address, guard, true);
            let undefined = self.out.module.undef(self.out.types.int);
            self.guarded(guard, |attempt| {
                attempt.store_raw(handle, [byte, undefined], &words);
            });
            return Ok(());
        }
        if let Some(greatest) = match name {
            "global_atomic_fmax" => Some(true),
            "global_atomic_fmin" => Some(false),
            _ => None,
        } {
            return self.extreme_by_address(op, &memory, (address, guard), greatest);
        }
        let operation = name
            .strip_prefix("global_atomic_")
            .and_then(atomic_operation)
            .filter(|&atomic| atomic != Atomic::CompareSwap)
            .ok_or(name)?;
        self.atomic_by_address(op, &memory, (address, guard), operation)
    }

    /// Lowers the global float maximum `op` where `greatest`, else minimum,
    /// whose memory fields are `memory`, on the dword of title memory at
    /// `address`, in the lanes `guard` holds in: the host has no float
    /// atomic on a raw view, so a compare-exchange loop puts in the value
    /// the console's pick gives the dword seen and the data, until the
    /// exchange finds what was seen or [`EXTREME_ROUNDS`] rounds pass; with
    /// `glc` the value seen written to the destination without a guard,
    /// kept where the guard does not hold.
    ///
    /// # Errors
    ///
    /// Returns why the data or the destination cannot be had.
    fn extreme_by_address(
        &mut self,
        op: &Op,
        memory: &Memory,
        (address, guard): ([dxil::Value; 2], Option<dxil::Value>),
        greatest: bool,
    ) -> Result<(), &'static str> {
        let name = op.machine.name();
        let data = memory.data.ok_or(name)?;
        let value = self.dword(op, data, 0)?;
        let (handle, byte) = self.memory_place(address, guard, true);
        let destination = match op.fields.destination {
            Some(Field::Vector { register, .. }) if memory.flags.glc => {
                Some(Register::vector(u16::from(register)))
            }
            _ => None,
        };
        let kept = match destination {
            Some(register) => self.kept(op, register),
            None => self.int(0),
        };
        let old = self.guarded_value(guard, kept, |attempt| {
            attempt.extreme_loop(handle, byte, value, greatest)
        });
        if let Some(register) = destination {
            self.write_vgpr(op, register, old, None);
        }
        Ok(())
    }

    /// The dword of `handle` at `byte` seen before the loop that puts in
    /// the console's pick of it and `value`, the greater where `greatest`,
    /// else the lesser, by compare-exchange until one finds what was seen
    /// or [`EXTREME_ROUNDS`] rounds pass; lowering goes on after the loop.
    fn extreme_loop(
        &mut self,
        handle: dxil::Value,
        byte: dxil::Value,
        value: dxil::Value,
        greatest: bool,
    ) -> dxil::Value {
        let undefined = self.out.module.undef(self.out.types.int);
        let at = [byte, undefined, undefined];
        let first = self.load_raw(handle, [byte, undefined], 1)[0];
        let int = self.out.types.int;
        let before = self.current;
        let round = self.out.module.block();
        let after = self.out.module.block();
        self.out.module.jump(before, round);
        self.current = round;
        let seen = self.out.module.phi(round, int);
        let counted = self.out.module.phi(round, int);
        let picked = self.picked_extreme(seen, value, greatest);
        let found = self.atomic_call(handle, at, (0, Some(seen)), picked);
        let one = self.int(1);
        let next = self.binary(Binary::Add, counted, one);
        let limit = self.int(EXTREME_ROUNDS);
        let spent = self.compare(Predicate::UGe, next, limit);
        let taken = self.compare(Predicate::Eq, found, seen);
        let done = self.binary(Binary::Or, taken, spent);
        let zero = self.int(0);
        self.out.module.incoming(seen, first, before);
        self.out.module.incoming(seen, found, round);
        self.out.module.incoming(counted, zero, before);
        self.out.module.incoming(counted, next, round);
        self.out.module.branch(round, done, after, round);
        self.current = after;
        seen
    }

    /// What the console's float maximum, where `greatest`, else minimum,
    /// puts in a dword holding `seen` for `value`: a signalling NaN of
    /// `value` quieted; else one of `seen` quieted; else `seen` where only
    /// `value` is a NaN; else `value` where `seen` is one; else the greater
    /// or lesser as floats, -0 below +0.
    pub(super) fn picked_extreme(
        &mut self,
        seen: dxil::Value,
        value: dxil::Value,
        greatest: bool,
    ) -> dxil::Value {
        let [value_nan, value_signalling] = self.nan_kinds(value);
        let [seen_nan, seen_signalling] = self.nan_kinds(seen);
        let [value_key, seen_key] = [value, seen].map(|bits| self.order_key(bits));
        let predicate = if greatest {
            Predicate::SGt
        } else {
            Predicate::SLt
        };
        let better = self.compare(predicate, value_key, seen_key);
        let ordered = self.select(better, value, seen);
        let picked = self.select(seen_nan, value, ordered);
        let unmatched = self.binary(Binary::Xor, seen_nan, value_nan);
        let only_value = self.binary(Binary::And, value_nan, unmatched);
        let picked = self.select(only_value, seen, picked);
        let quiet = self.int(QUIET);
        let quieted_seen = self.binary(Binary::Or, seen, quiet);
        let picked = self.select(seen_signalling, quieted_seen, picked);
        let quieted_value = self.binary(Binary::Or, value, quiet);
        self.select(value_signalling, quieted_value, picked)
    }

    /// Whether the float `bits` is a NaN, and a signalling one.
    fn nan_kinds(&mut self, bits: dxil::Value) -> [dxil::Value; 2] {
        let magnitude = self.masked(bits, MAGNITUDE);
        let infinity = self.int(INFINITY);
        let nan = self.compare(Predicate::UGt, magnitude, infinity);
        let quiet = self.masked(bits, QUIET);
        let zero = self.int(0);
        let unquiet = self.compare(Predicate::Eq, quiet, zero);
        [nan, self.binary(Binary::And, nan, unquiet)]
    }

    /// The float `bits` as a signed number that orders as the floats do,
    /// -0 below +0: the bits with every bit but the sign flipped where the
    /// sign is set.
    fn order_key(&mut self, bits: dxil::Value) -> dxil::Value {
        let thirty_one = self.int(31);
        let sign = self.binary(Binary::AShr, bits, thirty_one);
        let flips = self.masked(sign, MAGNITUDE);
        self.binary(Binary::Xor, bits, flips)
    }

    /// Lowers the global atomic `op` doing `atomic`, whose memory fields
    /// are `memory`, on the dword of title memory at `address`, in the
    /// lanes `guard` holds in; with `glc` its old value written to the
    /// destination without a guard, kept where the guard does not hold.
    ///
    /// # Errors
    ///
    /// Returns why the data or the destination cannot be had.
    fn atomic_by_address(
        &mut self,
        op: &Op,
        memory: &Memory,
        (address, guard): ([dxil::Value; 2], Option<dxil::Value>),
        atomic: Atomic,
    ) -> Result<(), &'static str> {
        let name = op.machine.name();
        let data = memory.data.ok_or(name)?;
        let value = self.dword(op, data, 0)?;
        let (code, value) = match atomic {
            Atomic::Binary(code) => (code, value),
            Atomic::Difference | Atomic::CompareSwap => {
                let zero = self.int(0);
                (0, self.binary(Binary::Sub, zero, value))
            }
        };
        self.builder_fence();
        let (handle, byte) = self.memory_place(address, guard, true);
        let undefined = self.out.module.undef(self.out.types.int);
        let destination = match op.fields.destination {
            Some(Field::Vector { register, .. }) if memory.flags.glc => {
                Some(Register::vector(u16::from(register)))
            }
            _ => None,
        };
        let kept = match destination {
            Some(register) => self.kept(op, register),
            None => self.int(0),
        };
        let old = self.guarded_value(guard, kept, |attempt| {
            attempt.atomic_call(handle, [byte, undefined, undefined], (code, None), value)
        });
        if let Some(register) = destination {
            self.write_vgpr(op, register, old, None);
        }
        Ok(())
    }

    /// The `count` dwords of title memory a scalar load at the address its
    /// base pair, scalar offset and immediate offset give reads, through
    /// the memory directory, four at a time, for every lane.
    ///
    /// # Errors
    ///
    /// Returns why the base or the scalar offset is missing.
    pub(super) fn scalar_by_address(
        &mut self,
        op: &Op,
        memory: &Memory,
        count: u8,
    ) -> Result<Vec<dxil::Value>, &'static str> {
        let name = op.machine.name();
        let base = memory.rsrc.ok_or(name)?;
        let low = self.dword(op, base, 0)?;
        let high = self.dword(op, base, 1)?;
        let address = match memory.soffset {
            Some(soffset) => {
                let added = self.dword(op, soffset, 0)?;
                self.address_plus([low, high], added)
            }
            None => [low, high],
        };
        Ok(self.dwords_at(address, i64::from(memory.offset), count))
    }

    /// The `count` dwords of title memory at the 64-bit address `[low,
    /// high]` plus the dword `byte`, unsigned, through the memory
    /// directory, four at a time, for every lane.
    pub(super) fn title_dwords(
        &mut self,
        address: [dxil::Value; 2],
        byte: dxil::Value,
        count: u8,
    ) -> Vec<dxil::Value> {
        let address = self.address_plus(address, byte);
        self.dwords_at(address, 0, count)
    }

    /// The 64-bit address `[low, high]` plus the dword `added`, unsigned.
    fn address_plus(
        &mut self,
        [low, high]: [dxil::Value; 2],
        added: dxil::Value,
    ) -> [dxil::Value; 2] {
        let wide = self.join(low, high);
        let long = self.out.module.int(64);
        let added = self.out.module.cast(self.current, Cast::ZExt, added, long);
        let moved = self.binary(Binary::Add, wide, added);
        self.split(moved)
    }

    /// The `count` dwords of title memory from `offset` bytes past the
    /// 64-bit address `address`, through the memory directory, four at a
    /// time.
    fn dwords_at(&mut self, address: [dxil::Value; 2], offset: i64, count: u8) -> Vec<dxil::Value> {
        let mut words = Vec::with_capacity(usize::from(count));
        for first in (0..count).step_by(usize::from(GROUP)) {
            let at = self.offset_address(address, offset + 4 * i64::from(first));
            let (handle, byte) = self.memory_place(at, None, false);
            let undefined = self.out.module.undef(self.out.types.int);
            words.extend(self.load_raw(handle, [byte, undefined], (count - first).min(GROUP)));
        }
        words
    }

    /// The 64-bit address `[low, high]` plus `offset`, a borrow or carry
    /// reaching the high dword.
    fn offset_address(&mut self, [low, high]: [dxil::Value; 2], offset: i64) -> [dxil::Value; 2] {
        if offset == 0 {
            return [low, high];
        }
        let wide = self.join(low, high);
        let offset = self.out.module.i64(offset.cast_unsigned());
        let moved = self.binary(Binary::Add, wide, offset);
        self.split(moved)
    }

    /// The raw view and byte of title memory at `address`, as
    /// [`Attempt::memory_lookup`] gives them.
    fn memory_place(
        &mut self,
        address: [dxil::Value; 2],
        guard: Option<dxil::Value>,
        store: bool,
    ) -> (dxil::Value, dxil::Value) {
        let (handle, byte, _) = self.memory_lookup(address, guard, store);
        (handle, byte)
    }

    /// The raw view and byte of title memory at the 40-bit address
    /// `[low, high]`, and whether its page has a copy: the copy the memory
    /// directory gives the page, past the copies' base in the heap, and the
    /// byte the page starts at there plus the address's within the page. A
    /// page without a copy reads zeros through the null view at the base
    /// and drops what is written; in the lanes `guard` holds in it is
    /// recorded in the fault list. A store, where `store`, through a copy
    /// only for reading goes to the null view. A check on made-up views
    /// cannot run the program, as it makes no title memory at the address.
    pub(super) fn memory_lookup(
        &mut self,
        [low, high]: [dxil::Value; 2],
        guard: Option<dxil::Value>,
        store: bool,
    ) -> (dxil::Value, dxil::Value, dxil::Value) {
        reads::unseen(BY_ADDRESS);
        let (page, _, found) = self.page_entry([low, high]);
        let (first, start) = (found[0], found[1]);
        let copy = self.masked(first, !READ_ONLY);
        let zero = self.int(0);
        let absent = self.compare(Predicate::Eq, copy, zero);
        let present = self.compare(Predicate::Ne, copy, zero);
        let missing = match guard {
            Some(guard) => self.binary(Binary::And, absent, guard),
            None => absent,
        };
        self.fault_at(page, missing);
        let copy = if store {
            let marked = self.masked(first, READ_ONLY);
            let read_only = self.compare(Predicate::Ne, marked, zero);
            self.select(read_only, zero, copy)
        } else {
            copy
        };
        let base = self.host_word(HostWord::CopiesBase, 0, 0);
        let slot = self.binary(Binary::Add, base, copy);
        let described = self.coherent_described([properties::RAW_BUFFER | properties::WRITABLE, 0]);
        let handle = self.out.heap(
            self.current,
            slot,
            HeapAccess {
                sampler: false,
                non_uniform: true,
                properties: described,
                bounded: false,
            },
        );
        let within = self.masked(low, IN_PAGE);
        let byte = self.binary(Binary::Add, start, within);
        (handle, byte, present)
    }

    /// The page of the 40-bit address `[low, high]`, the directory's last
    /// for one past it, the byte of its entry in the directory, and the
    /// entry: its value and the byte the page starts at in the value's
    /// view.
    fn page_entry(
        &mut self,
        [low, high]: [dxil::Value; 2],
    ) -> (dxil::Value, dxil::Value, Vec<dxil::Value>) {
        let sixteen = self.int(16);
        let low_page = self.binary(Binary::LShr, low, sixteen);
        let high_byte = self.masked(high, 0xFF);
        let high_page = self.binary(Binary::Shl, high_byte, sixteen);
        let page = self.binary(Binary::Or, low_page, high_page);
        let last = self.int(LAST_PAGE);
        let inside = self.compare(Predicate::ULt, page, last);
        let page = self.select(inside, page, last);
        let eight = self.int(8);
        let entry = self.binary(Binary::Mul, page, eight);
        let directory = self.out.root_srv(DIRECTORY);
        let undefined = self.out.module.undef(self.out.types.int);
        let found = self.load_raw(directory, [entry, undefined], 2);
        (page, entry, found)
    }

    /// Records page `page` in the fault list in the lanes `missing` holds
    /// in, lowering going on after it.
    pub(super) fn fault_at(&mut self, page: dxil::Value, missing: dxil::Value) {
        let faults = self.out.root_uav(FAULTS);
        self.guarded(Some(missing), |attempt| {
            let slots = attempt.int(FAULT_SLOTS);
            let slot = attempt.binary(Binary::URem, page, slots);
            let one = attempt.int(1);
            let dword = attempt.binary(Binary::Add, slot, one);
            let four = attempt.int(4);
            let at = attempt.binary(Binary::Mul, dword, four);
            let undefined = attempt.out.module.undef(attempt.out.types.int);
            attempt.store_raw(faults, [at, undefined], &[page]);
        });
    }

    /// What title memory at the 40-bit address `[low, high]` a buffer's
    /// record reads by address reads through: the copy the memory
    /// directory gives the page, or where the host has split pages and the
    /// page's entry names a split page's slot, the one the slot gives the
    /// sub-page the address lies in, read with no branch where `flat`, a
    /// page not split then reading its own entry again for nothing; its
    /// value 0, the view of nothing, where no copy is.
    pub(super) fn base_entry(&mut self, [low, high]: [dxil::Value; 2], flat: bool) -> BaseEntry {
        let (page, at, found) = self.page_entry([low, high]);
        let entry = [found[0], found[1]];
        let [first, start] = match (self.host.split_first, flat) {
            (0, _) => entry,
            (_, false) => self.split_entry(entry, low),
            (_, true) => self.split_flat(entry, at, low),
        };
        let value = self.masked(first, !READ_ONLY);
        let within = self.masked(low, IN_PAGE);
        BaseEntry {
            value,
            byte: self.binary(Binary::Add, start, within),
            page,
        }
    }

    /// The entry the sub-page of the address whose low dword is `low` reads
    /// through, where the page's entry `entry` names a split page's slot,
    /// read in a block only such lanes enter; `entry` itself for any other
    /// page.
    fn split_entry(&mut self, entry: [dxil::Value; 2], low: dxil::Value) -> [dxil::Value; 2] {
        let value = self.masked(entry[0], !READ_ONLY);
        let first = self.int(self.host.split_first);
        let split = self.compare(Predicate::UGe, value, first);
        let made = self.when(split, &entry, |attempt| {
            attempt.slot_entry(value, low, None).to_vec()
        });
        [made[0], made[1]]
    }

    /// As [`Attempt::split_entry`], with no branch: a page not split reads
    /// its own entry, at byte `at` of the directory, in place of the
    /// slot's nibble and entry, so no read leaves the page entries, and
    /// keeps `entry`.
    fn split_flat(
        &mut self,
        entry: [dxil::Value; 2],
        at: dxil::Value,
        low: dxil::Value,
    ) -> [dxil::Value; 2] {
        let value = self.masked(entry[0], !READ_ONLY);
        let first = self.int(self.host.split_first);
        let split = self.compare(Predicate::UGe, value, first);
        let held = self.select(split, value, first);
        let [named, start] = self.slot_entry(held, low, Some((split, at)));
        [
            self.select(split, named, entry[0]),
            self.select(split, start, entry[1]),
        ]
    }

    /// The entry of the split slot of split value `value` that the
    /// sub-page of the address whose low dword is `low` names: the slot's
    /// nibble for the sub-page picks one of its entries, 0 naming nothing.
    /// Where `kept` gives a condition and a byte, each read is made at that
    /// byte of the directory where the condition does not hold.
    fn slot_entry(
        &mut self,
        value: dxil::Value,
        low: dxil::Value,
        kept: Option<(dxil::Value, dxil::Value)>,
    ) -> [dxil::Value; 2] {
        let directory = self.out.root_srv(DIRECTORY);
        let first = self.int(self.host.split_first);
        let index = self.binary(Binary::Sub, value, first);
        let bytes = self.int(SPLIT_SLOT_BYTES);
        let into = self.binary(Binary::Mul, index, bytes);
        let slots = self.int(DIRECTORY_PAGES * 8);
        let slot = self.binary(Binary::Add, slots, into);
        let within = self.masked(low, IN_PAGE);
        let shift = self.int(SUB_PAGE_SHIFT);
        let sub = self.binary(Binary::LShr, within, shift);
        let three = self.int(3);
        let dword = self.binary(Binary::LShr, sub, three);
        let four = self.int(4);
        let skip = self.binary(Binary::Mul, dword, four);
        let nibbles = self.int(SPLIT_ENTRIES * 8);
        let at = self.binary(Binary::Add, slot, nibbles);
        let at = self.binary(Binary::Add, at, skip);
        let kept_at = |attempt: &mut Self, at: dxil::Value| match kept {
            Some((held, other)) => attempt.select(held, at, other),
            None => at,
        };
        let at = kept_at(self, at);
        let undefined = self.out.module.undef(self.out.types.int);
        let word = self.load_raw(directory, [at, undefined], 1)[0];
        let place = self.masked(sub, 7);
        let bits = self.binary(Binary::Mul, place, four);
        let shifted = self.binary(Binary::LShr, word, bits);
        let named = self.masked(shifted, 0xF);
        let eight = self.int(8);
        let skip = self.binary(Binary::Mul, named, eight);
        let at = self.binary(Binary::Add, slot, skip);
        let at = kept_at(self, at);
        let pair = self.load_raw(directory, [at, undefined], 2);
        [pair[0], pair[1]]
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
