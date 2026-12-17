//! The local data share: the dwords a thread group shares, an array the
//! size of the title's own. A dword's place is the address VGPR plus the
//! byte offset, over 4. An access past the title's dwords reads 0 and a
//! write or atomic there is dropped, as on the console; where the place's
//! making shows it inside them, the access goes without that test. Reads
//! write their VGPRs under the guard; writes and atomics are made in
//! blocks only the lanes the guard holds in, and in bounds, enter; a float
//! maximum or minimum is a compare-exchange loop, as the host has no float
//! atomic on shared memory. `ds_swizzle_b32` and
//! `ds_bpermute_b32` read other lanes instead, a back-permute in a wave of
//! 64 lanes within the lane's own half, as RDNA2 permutes; `s_barrier`
//! waits for the group, fencing what it shares. In a compute program whose
//! console waves each run as one host wave, an access whose order matters
//! between the wave's lanes takes a fence of that memory first, as the
//! console's lanes run in step and the host's need not.

use super::attempt::Attempt;
use super::halves::HALF;
use super::options::LowerSwitches;
use super::quad::swizzle_lanes;
use super::shuffle::Read;
use crate::dxil::op::Operation;
use crate::dxil::{self, Atomic, Binary, Predicate};
use crate::emit::switches::GroupSync;
use crate::front::ir::Op;
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, Memory};
use crate::native;

/// Why a global data share access is refused.
const GDS: &str = "GDS";

/// Why an LDS access of a program without LDS is refused.
const UNALLOCATED: &str = "LDS the program does not allocate";

/// Why an LDS operation the lowering does not take is refused.
const OPERATION: &str = "an LDS operation";

/// The barrier's mode bits: wait for the group.
pub(super) const WAIT: u32 = 1;

/// The barrier's mode bits: fence views for writing.
const UAV_FENCE: u32 = 2;

/// The barrier's mode bits: fence the memory the group shares.
pub(super) const SHARED_FENCE: u32 = 8;

/// The message id of a mesh program's allocation request.
pub(super) const ALLOCATION: u16 = 9;

/// The bits of a message's id in `s_sendmsg`'s immediate.
pub(super) const MESSAGE_ID: u16 = 0xF;

/// How many instructions down a place's making is looked into.
const MAKING: u32 = 16;

/// Where an LDS access's elements lie: how many, the dwords of each, and
/// the bytes each offset counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    /// Elements: one, or two for the two-address forms.
    elements: u8,
    /// Dwords an element.
    width: u8,
    /// Bytes an offset counts: 1 for one element, else the element's
    /// bytes, times 64 for the stride-64 forms.
    scale: u32,
}

/// The bytes of group memory a program of `native` lowered with `switches`
/// may reach: the console's allocation where the switch is on
/// ([`native::Program::lds_allocated`]), else what its record names.
pub(super) fn lds_reach(native: &native::Program, switches: LowerSwitches) -> u32 {
    if switches.lds_allocation {
        native.lds_allocated()
    } else {
        native.lds_bytes
    }
}

/// The layout of the dword access `name`, a `ds_read` or `ds_write` of
/// `rest`; none for an access of bytes or halves.
fn layout(rest: &str) -> Option<Layout> {
    let (two, stride, width) = match rest.strip_prefix("2st64_") {
        Some(width) => (true, 64, width),
        None => match rest.strip_prefix('2') {
            Some(width) => (true, 1, width.strip_prefix('_')?),
            None => (false, 1, rest.strip_prefix('_')?),
        },
    };
    let width = match width {
        "b32" => 1,
        "b64" => 2,
        "b96" if !two => 3,
        "b128" if !two => 4,
        _ => return None,
    };
    Some(if two {
        Layout {
            elements: 2,
            width,
            scale: 4 * u32::from(width) * stride,
        }
    } else {
        Layout {
            elements: 1,
            width,
            scale: 1,
        }
    })
}

/// The read of bytes or halves `name` is: its width in bits, whether it
/// is signed, and which half of the destination it fills, none for all of
/// it; none for another read.
fn narrow_read(name: &str) -> Option<(u32, bool, Option<bool>)> {
    let rest = name.strip_prefix("ds_read_")?;
    let (base, half) = match rest.strip_suffix("_d16_hi") {
        Some(base) => (base, Some(true)),
        None => match rest.strip_suffix("_d16") {
            Some(base) => (base, Some(false)),
            None => (rest, None),
        },
    };
    let (bits, signed) = match base {
        "u8" => (8, false),
        "i8" => (8, true),
        "u16" => (16, false),
        "i16" => (16, true),
        _ => return None,
    };
    Some((bits, signed, half))
}

/// What an LDS atomic does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shared {
    /// The host's operation on the data.
    Operation(Atomic),
    /// A sum with the data negated: the host has no atomic difference on
    /// shared memory.
    Difference,
    /// The second data stored where the first is there.
    CompareStore,
    /// The console's float maximum where true, else minimum: the host has
    /// no float atomic on shared memory.
    Extreme(bool),
}

/// The atomic `name` is, by its operation; none for another.
fn lds_atomic(name: &str) -> Option<Shared> {
    let rest = name.strip_prefix("ds_")?;
    let rest = rest.replace("_rtn", "");
    let operation = match rest.as_str() {
        "add_u32" => Atomic::Add,
        "and_b32" => Atomic::And,
        "or_b32" => Atomic::Or,
        "xor_b32" => Atomic::Xor,
        "min_i32" => Atomic::Min,
        "max_i32" => Atomic::Max,
        "min_u32" => Atomic::UMin,
        "max_u32" => Atomic::UMax,
        "wrxchg_b32" => Atomic::Exchange,
        "sub_u32" => return Some(Shared::Difference),
        "cmpst_b32" => return Some(Shared::CompareStore),
        "max_f32" => return Some(Shared::Extreme(true)),
        "min_f32" => return Some(Shared::Extreme(false)),
        _ => return None,
    };
    Some(Shared::Operation(operation))
}

impl Attempt<'_> {
    /// Lowers the local data share instruction `op`.
    ///
    /// # Errors
    ///
    /// Refuses the global data share, a program without LDS, and the
    /// operations the lowering does not take; returns why an address, the
    /// data, the old value or the guard cannot be had.
    pub(super) fn lds(&mut self, op: &Op) -> Result<(), &'static str> {
        let name = op.machine.name();
        let memory = op.fields.memory.ok_or(name)?;
        if memory.flags.gds {
            return Err(GDS);
        }
        match name {
            "ds_swizzle_b32" => return self.swizzle(op, &memory),
            "ds_bpermute_b32" => return self.bpermute(op, &memory),
            _ => {}
        }
        if self.title_lds() < 4 {
            return Err(UNALLOCATED);
        }
        if let Some(rest) = name.strip_prefix("ds_read") {
            if let Some(layout) = layout(rest) {
                return self.lds_read(op, &memory, layout);
            }
            let (bits, signed, half) = narrow_read(name).ok_or(OPERATION)?;
            return self.lds_read_narrow(op, &memory, (bits, signed), half);
        }
        if let Some(rest) = name.strip_prefix("ds_write") {
            if let Some(layout) = layout(rest) {
                return self.lds_write(op, &memory, layout);
            }
            return self.lds_write_narrow(op, &memory, rest);
        }
        let atomic = lds_atomic(name).ok_or(OPERATION)?;
        self.lds_atomic(op, &memory, atomic)
    }

    /// The byte offset of the single-address LDS access `memory`.
    fn single_offset(memory: &Memory) -> u32 {
        u32::try_from(memory.offset).unwrap_or(0) | (u32::from(memory.offset1) << 8)
    }

    /// The byte each dword of an access of `layout` at `memory` names, in
    /// order: each element's dwords, the elements from offset 0 then 1.
    fn bytes(
        &mut self,
        op: &Op,
        memory: &Memory,
        layout: Layout,
    ) -> Result<Vec<dxil::Value>, &'static str> {
        let address = self.dword(op, memory.address[0].ok_or(OPERATION)?, 0)?;
        let mut bytes = Vec::new();
        for offset in Self::dword_offsets(memory, layout) {
            let at = self.int(offset);
            bytes.push(self.binary(Binary::Add, address, at));
        }
        Ok(bytes)
    }

    /// The bytes past its address each dword of an access of `layout` at
    /// `memory` lies, in the order of [`Self::bytes`].
    fn dword_offsets(memory: &Memory, layout: Layout) -> Vec<u32> {
        let offsets = if layout.elements == 1 {
            vec![Self::single_offset(memory)]
        } else {
            let first = u32::try_from(memory.offset).unwrap_or(0);
            vec![
                first * layout.scale,
                u32::from(memory.offset1) * layout.scale,
            ]
        };
        offsets
            .into_iter()
            .flat_map(|offset| (0..u32::from(layout.width)).map(move |dword| offset + 4 * dword))
            .collect()
    }

    /// The bytes of group memory the program's code may reach: as
    /// [`lds_reach`] gives them.
    pub(super) fn title_lds(&self) -> u32 {
        lds_reach(self.native, self.switches)
    }

    /// Whether the dword at `byte` is known inside the title's LDS, where
    /// the switch is on: the greatest byte its making can give lies in it.
    fn known_inside(&self, byte: dxil::Value) -> bool {
        self.switches.lds_inside
            && self
                .out
                .module
                .greatest(byte, self.out.group(), MAKING)
                .is_some_and(|most| most / 4 < u64::from(self.title_lds() / 4))
    }

    /// The pointer to the shared dword at `byte` and, unless it is known
    /// inside the title's LDS, whether it is; outside, the pointer is the
    /// last dword's.
    fn shared_dword(&mut self, byte: dxil::Value) -> (dxil::Value, Option<dxil::Value>) {
        let two = self.int(2);
        let index = self.binary(Binary::LShr, byte, two);
        let (index, inside) = if self.known_inside(byte) {
            (index, None)
        } else {
            let dwords = self.title_lds() / 4;
            let limit = self.int(dwords);
            let inside = self.compare(Predicate::ULt, index, limit);
            let last = self.int(dwords - 1);
            (self.select(inside, index, last), Some(inside))
        };
        let shared = self.out.shared();
        let zero = self.int(0);
        let pointer = self
            .out
            .module
            .element(self.current, shared, &[zero, index]);
        (pointer, inside)
    }

    /// The shared dword at `byte`, 0 outside the title's LDS, loaded in the
    /// current block.
    fn shared_load(&mut self, byte: dxil::Value) -> dxil::Value {
        let (pointer, inside) = self.shared_dword(byte);
        let loaded = self.out.module.load(self.current, pointer, false);
        let Some(inside) = inside else {
            return loaded;
        };
        let zero = self.int(0);
        self.select(inside, loaded, zero)
    }

    /// `guard` and `inside` together: what either alone holds where the
    /// other is none.
    fn held_inside(
        &mut self,
        guard: Option<dxil::Value>,
        inside: Option<dxil::Value>,
    ) -> Option<dxil::Value> {
        match (guard, inside) {
            (Some(guard), Some(inside)) => Some(self.binary(Binary::And, guard, inside)),
            (one, None) | (None, one) => one,
        }
    }

    /// Lowers the dword read `op` of `layout`: every dword loaded, 0
    /// outside the title's LDS, written to consecutive VGPRs under the
    /// guard.
    fn lds_read(&mut self, op: &Op, memory: &Memory, layout: Layout) -> Result<(), &'static str> {
        let bytes = self.bytes(op, memory, layout)?;
        let words: Vec<dxil::Value> = bytes
            .into_iter()
            .map(|byte| self.shared_load(byte))
            .collect();
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return Err(op.machine.name());
        };
        let guard = self.guard()?;
        for (register, word) in (u16::from(register)..).zip(words) {
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// Lowers the read of `bits` bits, `signed` or not, `op`: the dword at
    /// its byte shifted down to it, extended or masked, into the whole
    /// destination, or where `half` says into its high or low half, the
    /// other kept; under the guard.
    fn lds_read_narrow(
        &mut self,
        op: &Op,
        memory: &Memory,
        (bits, signed): (u32, bool),
        half: Option<bool>,
    ) -> Result<(), &'static str> {
        let layout = Layout {
            elements: 1,
            width: 1,
            scale: 1,
        };
        let byte = self.bytes(op, memory, layout)?[0];
        let word = self.shared_load(byte);
        let within = self.masked(byte, 3);
        let three = self.int(3);
        let shift = self.binary(Binary::Shl, within, three);
        let shifted = self.binary(Binary::LShr, word, shift);
        let value = if signed {
            let up = self.int(32 - bits);
            let raised = self.binary(Binary::Shl, shifted, up);
            self.binary(Binary::AShr, raised, up)
        } else {
            self.masked(shifted, (1 << bits) - 1)
        };
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return Err(op.machine.name());
        };
        let register = Register::vector(u16::from(register));
        let made = match half {
            None => value,
            Some(high) => {
                let old = self.kept(op, register);
                let low = self.masked(value, 0xFFFF);
                if high {
                    let kept = self.masked(old, 0xFFFF);
                    let sixteen = self.int(16);
                    let up = self.binary(Binary::Shl, low, sixteen);
                    self.binary(Binary::Or, kept, up)
                } else {
                    let kept = self.masked(old, 0xFFFF_0000);
                    self.binary(Binary::Or, kept, low)
                }
            }
        };
        let guard = self.guard()?;
        self.write_vgpr(op, register, made, guard);
        Ok(())
    }

    /// Lowers the dword write `op` of `layout`: each dword stored in a
    /// block the lanes the guard holds in enter where that dword is inside
    /// the title's LDS; the group's set-up by its first thread stored by
    /// that thread whether its lane runs or not.
    fn lds_write(&mut self, op: &Op, memory: &Memory, layout: Layout) -> Result<(), &'static str> {
        let fields = [memory.data, memory.data1]
            .into_iter()
            .take(usize::from(layout.elements));
        let data: Vec<(Field, u8)> = fields
            .flatten()
            .flat_map(|field| (0..layout.width).map(move |dword| (field, dword)))
            .collect();
        let offsets = Self::dword_offsets(memory, layout);
        if let Some(stores) = self.first_thread_setup(op, memory.address[0], &offsets, &data) {
            self.set_up_by_first_thread(&stores);
            return Ok(());
        }
        let bytes = self.bytes(op, memory, layout)?;
        let mut values = Vec::with_capacity(bytes.len());
        for (element, field) in [memory.data, memory.data1]
            .into_iter()
            .take(usize::from(layout.elements))
            .enumerate()
        {
            let field = field.ok_or(OPERATION)?;
            for dword in 0..layout.width {
                values.push((element, self.dword(op, field, dword)?));
            }
        }
        let guard = self.guard()?;
        for (byte, (_, value)) in bytes.into_iter().zip(values) {
            let (pointer, inside) = self.shared_dword(byte);
            let held = self.held_inside(guard, inside);
            self.guarded(held, |attempt| {
                attempt.out.module.store(attempt.current, pointer, value);
            });
        }
        Ok(())
    }

    /// Lowers the write of bytes or halves `op`, `ds_write` of `rest`: the
    /// data VGPR, or its high half for `_d16_hi`, masked and shifted to its
    /// byte, by two atomics on the dword, a clear of its place and a set,
    /// in a block the lanes the guard holds in, in bounds, enter.
    ///
    /// # Errors
    ///
    /// Refuses other writes, and returns why the address, the data or the
    /// guard cannot be had.
    fn lds_write_narrow(
        &mut self,
        op: &Op,
        memory: &Memory,
        rest: &str,
    ) -> Result<(), &'static str> {
        let (bits, high) = match rest {
            "_b8" => (8, false),
            "_b16" => (16, false),
            "_b8_d16_hi" => (8, true),
            "_b16_d16_hi" => (16, true),
            _ => return Err(OPERATION),
        };
        let layout = Layout {
            elements: 1,
            width: 1,
            scale: 1,
        };
        let byte = self.bytes(op, memory, layout)?[0];
        let data = self.dword(op, memory.data.ok_or(OPERATION)?, 0)?;
        let data = if high {
            let sixteen = self.int(16);
            self.binary(Binary::LShr, data, sixteen)
        } else {
            data
        };
        let field = (1_u32 << bits) - 1;
        let value = self.masked(data, field);
        let within = self.masked(byte, 3);
        let three = self.int(3);
        let shift = self.binary(Binary::Shl, within, three);
        let placed = self.binary(Binary::Shl, value, shift);
        let mask = self.int(field);
        let mask = self.binary(Binary::Shl, mask, shift);
        let all = self.int(u32::MAX);
        let clear = self.binary(Binary::Xor, mask, all);
        let (pointer, inside) = self.shared_dword(byte);
        let guard = self.guard()?;
        let held = self.held_inside(guard, inside);
        self.guarded(held, |attempt| {
            attempt
                .out
                .module
                .atomic(attempt.current, Atomic::And, pointer, clear);
            attempt
                .out
                .module
                .atomic(attempt.current, Atomic::Or, pointer, placed);
        });
        Ok(())
    }

    /// Lowers the LDS atomic `op` doing `atomic` on the shared dword at its
    /// byte, in a block the lanes the guard holds in, in bounds, enter; its
    /// old value, 0 out of bounds and the destination's own outside the
    /// guard, written where it returns one. Where the halves take turns at
    /// it, a counter, the lower half's lanes update it first and the upper
    /// half's after the halves meet.
    fn lds_atomic(&mut self, op: &Op, memory: &Memory, atomic: Shared) -> Result<(), &'static str> {
        let layout = Layout {
            elements: 1,
            width: 1,
            scale: 1,
        };
        let byte = self.bytes(op, memory, layout)?[0];
        let data = self.dword(op, memory.data.ok_or(OPERATION)?, 0)?;
        let extreme = match atomic {
            Shared::Extreme(greatest) => Some(greatest),
            _ => None,
        };
        let (atomic, data) = match atomic {
            Shared::Operation(operation) => (Some(operation), data),
            Shared::Difference => {
                let zero = self.int(0);
                (Some(Atomic::Add), self.binary(Binary::Sub, zero, data))
            }
            Shared::CompareStore | Shared::Extreme(_) => (None, data),
        };
        let new = match (atomic, extreme) {
            (None, None) => Some(self.dword(op, memory.data1.ok_or(OPERATION)?, 0)?),
            _ => None,
        };
        let (pointer, inside) = self.shared_dword(byte);
        let destination = match op.fields.destination {
            Some(Field::Vector { register, .. }) => Some(Register::vector(u16::from(register))),
            _ => None,
        };
        let kept = match destination {
            Some(register) => self.kept(op, register),
            None => self.int(0),
        };
        let guard = self.guard()?;
        let update = |attempt: &mut Self| {
            let zero = attempt.int(0);
            attempt.guarded_value(inside, zero, |attempt| match (extreme, atomic, new) {
                (Some(greatest), _, _) => attempt.shared_extreme(pointer, data, greatest),
                (None, Some(atomic), _) => {
                    attempt
                        .out
                        .module
                        .atomic(attempt.current, atomic, pointer, data)
                }
                (None, None, Some(new)) => {
                    let pair =
                        attempt
                            .out
                            .module
                            .compare_exchange(attempt.current, pointer, data, new);
                    attempt.out.module.extract(attempt.current, pair, 0)
                }
                (None, None, None) => zero,
            })
        };
        let old = match self.counter_turn(op) {
            None => self.guarded_value(guard, kept, update),
            Some(lower) => {
                let upper = self.not(lower);
                let first = self.held_inside(guard, Some(lower));
                let lower_old = self.guarded_value(first, kept, update);
                self.meet();
                let second = self.held_inside(guard, Some(upper));
                self.guarded_value(second, lower_old, update)
            }
        };
        if let Some(register) = destination {
            self.write_vgpr(op, register, old, None);
        }
        Ok(())
    }

    /// The shared dword at `pointer` seen before the loop that puts in the
    /// console's pick of it and `value`, the greater where `greatest`, else
    /// the lesser, by compare-exchange until one finds what was seen: the
    /// host has no float atomic on shared memory. Each round some lane's
    /// exchange succeeds, so the loop needs no limit; lowering goes on
    /// after it.
    fn shared_extreme(
        &mut self,
        pointer: dxil::Value,
        value: dxil::Value,
        greatest: bool,
    ) -> dxil::Value {
        let first = self.out.module.load(self.current, pointer, false);
        let int = self.out.types.int;
        let before = self.current;
        let round = self.out.module.block();
        let after = self.out.module.block();
        self.out.module.jump(before, round);
        self.current = round;
        let seen = self.out.module.phi(round, int);
        let picked = self.picked_extreme(seen, value, greatest);
        let pair = self
            .out
            .module
            .compare_exchange(self.current, pointer, seen, picked);
        let found = self.out.module.extract(self.current, pair, 0);
        let taken = self.compare(Predicate::Eq, found, seen);
        self.out.module.incoming(seen, first, before);
        self.out.module.incoming(seen, found, round);
        self.out.module.branch(round, taken, after, round);
        self.current = after;
        seen
    }

    /// Whether the program sends its allocation request before the byte
    /// `offset` of its code.
    fn allocated_before(&self, offset: u32) -> bool {
        self.ir
            .blocks
            .iter()
            .flat_map(|block| &block.ops)
            .any(|op| {
                op.machine.name() == "s_sendmsg"
                    && op.machine.offset < offset
                    && op.fields.immediate & MESSAGE_ID == ALLOCATION
            })
    }

    /// Lowers `ds_swizzle_b32`: the address VGPR's value in the lane its
    /// offset's pattern picks within each group of 32, 0 from a lane the
    /// console holds inactive, under the guard. Bit 15 picks within quads
    /// by four 2-bit selects; else masks of and, or and exclusive or apply
    /// to the lane's index. A pattern that stays in the quad of a program
    /// whose quads are the host's reads the quad.
    fn swizzle(&mut self, op: &Op, memory: &Memory) -> Result<(), &'static str> {
        let offset = Self::single_offset(memory);
        if self.host_quads()
            && let Some(lanes) = swizzle_lanes(offset)
        {
            return self.quad_swizzle(op, memory.address[0].ok_or(OPERATION)?, lanes);
        }
        self.lanes_allowed()?;
        let value = self.dword(op, memory.address[0].ok_or(OPERATION)?, 0)?;
        let lane = self.lane_index();
        let source = if offset & 0x8000 != 0 {
            let quad = self.masked(lane, !3);
            let position = self.masked(lane, 3);
            let one = self.int(1);
            let shift = self.binary(Binary::Shl, position, one);
            let selects = self.int(offset & 0xFF);
            let picked = self.binary(Binary::LShr, selects, shift);
            let picked = self.masked(picked, 3);
            self.binary(Binary::Or, quad, picked)
        } else {
            let and = offset & 0x1F;
            let or = (offset >> 5) & 0x1F;
            let xor = (offset >> 10) & 0x1F;
            let kept = self.masked(lane, and | !0x1F);
            let set = self.int(or);
            let set = self.binary(Binary::Or, kept, set);
            let flipped = self.int(xor);
            self.binary(Binary::Xor, set, flipped)
        };
        self.lane_result(op, value, source)
    }

    /// Lowers `ds_bpermute_b32`: the data VGPR's value in the lane the
    /// address plus the offset names in bytes, within the lane's own half
    /// of 32 lanes, as RDNA2 permutes a wave of 64, 0 from a lane the
    /// console holds inactive, under the guard. A console wave run as two
    /// host waves so reads its own host wave, and its halves never
    /// exchange for it.
    fn bpermute(&mut self, op: &Op, memory: &Memory) -> Result<(), &'static str> {
        self.lanes_allowed()?;
        let address = self.dword(op, memory.address[0].ok_or(OPERATION)?, 0)?;
        let value = self.dword(op, memory.data.ok_or(OPERATION)?, 0)?;
        let offset = self.int(Self::single_offset(memory));
        let byte = self.binary(Binary::Add, address, offset);
        let two = self.int(2);
        let lane = self.binary(Binary::LShr, byte, two);
        let within = self.masked(lane, HALF - 1);
        let source = if self.wave > HALF {
            let own = self.lane_index();
            let half = self.masked(own, HALF);
            self.binary(Binary::Or, half, within)
        } else {
            within
        };
        self.lane_result(op, value, source)
    }

    /// Writes to `op`'s destination, under the guard, what `value` holds in
    /// lane `source`, 0 where that lane is one the console holds inactive.
    fn lane_result(
        &mut self,
        op: &Op,
        value: dxil::Value,
        source: dxil::Value,
    ) -> Result<(), &'static str> {
        let lane = self.lane_index();
        let read = Read {
            source,
            bounded: None,
            fetch_inactive: false,
            zero: true,
            held: false,
        };
        let (made, _) = self.read_valid(value, lane, read)?;
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return Err(op.machine.name());
        };
        let guard = self.guard()?;
        self.write_vgpr(op, Register::vector(u16::from(register)), made, guard);
        Ok(())
    }

    /// Lowers `s_barrier` at the byte `offset` of the code: the group waits
    /// there, fencing the memory it shares, and views for writing when the
    /// program writes any; it only fences where barriers do not wait, or
    /// wait partly and this one is in a block that only fences. A mesh
    /// program without LDS waits nowhere, and one with it not after its
    /// allocation request, past which lanes the console counts out may have
    /// left: a host's wait some thread never reaches holds the group.
    pub(super) fn barrier(&mut self, offset: u32) {
        if self.mesh.is_some() && (self.title_lds() < 4 || self.allocated_before(offset)) {
            return;
        }
        let writes = self
            .ir
            .blocks
            .iter()
            .flat_map(|block| &block.ops)
            .any(|op| {
                let name = op.machine.name();
                matches!(
                    op.machine.encoding,
                    Encoding::Mubuf
                        | Encoding::Mtbuf
                        | Encoding::Mimg
                        | Encoding::Global
                        | Encoding::Flat
                ) && (name.contains("store") || name.contains("atomic"))
            });
        let wait = match self.switches.group_sync {
            GroupSync::Fences => false,
            GroupSync::Partly => !self.fence_only(self.site.block),
            GroupSync::Every => true,
        };
        let mode = if wait { WAIT } else { 0 } | SHARED_FENCE | if writes { UAV_FENCE } else { 0 };
        self.group_wait(mode);
    }

    /// The group's barrier of the mode bits `mode`, in the current block,
    /// a meeting of the region it stands in.
    pub(super) fn group_wait(&mut self, mode: u32) {
        self.met(self.current);
        self.barrier_call(mode);
    }

    /// Before an LDS access a fence goes before, as the order of the
    /// program's accesses says: a fence of the memory the group shares,
    /// which no thread waits at, in the current block, so the host keeps
    /// the access after the accesses before it as the console's wave,
    /// running its lanes in step, keeps them.
    pub(super) fn wave_fence(&mut self) {
        if self.order.fenced.contains(&self.site) {
            self.barrier_call(SHARED_FENCE);
        }
    }

    /// The barrier of the mode bits `mode`, in the current block.
    fn barrier_call(&mut self, mode: u32) {
        let int = self.out.types.int;
        let void = self.out.types.void;
        let function = self
            .out
            .module
            .operation(Operation::Barrier, void, void, &[int]);
        let mode = self.int(mode);
        self.out
            .module
            .call_operation(self.current, function, Operation::Barrier, &[mode]);
    }
}
