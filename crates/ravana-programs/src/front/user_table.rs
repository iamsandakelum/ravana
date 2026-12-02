//! The table a compute program reads its root parameters from when they do
//! not fit in its user SGPRs. User-data dwords 0 and 1 then hold the
//! table's 40-bit address (s0, and the low byte of s1 as bits 32 to 39),
//! and the parameter the layout puts at user-data index N, 16 or more, is
//! at byte 4 × (N − 16) of the table. Every compute program of the
//! console's ray-tracing structure builder is like this. The table loads
//! are replaced by the parameters themselves, as if they had arrived in
//! SGPRs 16 to 105: the host binds user data by root slot and dword, not
//! by register. A load left alone stays an address the resource trace
//! handles as any other.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::ir::{Op, Program, Value};
use crate::isa::effects::Register;
use crate::isa::fields::Field;
use crate::native::{self, RootKind, Stage, StageIo};

/// The user-data index of the table's first dword.
const TABLE_START: u32 = 16;

/// The last SGPR a parameter from the table may be given.
const LAST_SGPR: u32 = 105;

/// The low byte, which keeps the address bits 32 to 39 of s1.
const HIGH_BYTE: u32 = 0xFF;

/// Whether `program` keeps root parameters in a user table: a compute
/// program with at least two user SGPRs whose layout puts parameters past
/// them, the lowest at user-data index 16.
pub fn has_table(program: &native::Program) -> bool {
    spilled(program).is_some()
}

/// The user-data dwords, first and count, of the parameters a program
/// with a user table keeps in it.
fn spilled(program: &native::Program) -> Option<Vec<(u32, u32)>> {
    let StageIo::Compute(dispatch) = &program.io else {
        return None;
    };
    let users = u32::from(dispatch.user_sgprs());
    if program.stage != Stage::Cs || users < 2 {
        return None;
    }
    let entries: Vec<(u32, u32)> = program
        .layout
        .iter()
        .filter(|entry| entry.kind != RootKind::StaticSampler)
        .map(|entry| (u32::from(entry.user_data), entry.dwords))
        .filter(|&(first, _)| first >= users)
        .collect();
    let lowest = entries.iter().map(|&(first, _)| first).min()?;
    (lowest == TABLE_START).then_some(entries)
}

/// Replaces the user-table loads of `form`, the program form of the
/// compute program `program`, by the parameters they load, and returns how
/// many loads were replaced. A load is replaced when its address is the
/// table's, with no register offset, at a whole dword, and every dword it
/// loads is either a parameter of an SGPR up to s105 or a dword nothing
/// reads. The instructions that formed the address go when nothing reads
/// what they write any more, and so do the entry inputs s0 and s1.
pub fn replace_loads(form: &mut Program, program: &native::Program) -> usize {
    let Some(spilled) = spilled(program) else {
        return 0;
    };
    let (Some(low), Some(high)) = (
        input(form, Register::scalar(0)),
        input(form, Register::scalar(1)),
    ) else {
        return 0;
    };
    let Some(address) = Address::of(form, low, high) else {
        return 0;
    };
    let read = read_values(form, &HashSet::new());
    let mut replaced = Vec::new();
    for (index, block) in form.blocks.iter().enumerate() {
        for (place, op) in block.ops.iter().enumerate() {
            if let Some(dwords) = table_load(op, &address, &spilled, &read) {
                replaced.push(((index, place), dwords));
            }
        }
    }
    let mut map = HashMap::new();
    let mut removed = HashSet::new();
    for (at, dwords) in &replaced {
        for &(value, register) in dwords {
            map.insert(value, entry_value(form, register));
        }
        removed.insert(*at);
    }
    for block in &mut form.blocks {
        for phi in &mut block.phis {
            for argument in &mut phi.arguments {
                *argument = map.get(argument).copied().unwrap_or(*argument);
            }
        }
        for op in &mut block.ops {
            for (_, value) in &mut op.reads {
                *value = map.get(value).copied().unwrap_or(*value);
            }
        }
    }
    loop {
        let read = read_values(form, &removed);
        let idle: Vec<(usize, usize)> = address
            .forming
            .iter()
            .copied()
            .filter(|at| !removed.contains(at))
            .filter(|&(index, place)| {
                form.blocks[index].ops[place]
                    .writes
                    .iter()
                    .all(|(_, value)| !read.contains(value))
            })
            .collect();
        if idle.is_empty() {
            break;
        }
        removed.extend(idle);
    }
    for (index, block) in form.blocks.iter_mut().enumerate() {
        let mut place = 0;
        block.ops.retain(|_| {
            place += 1;
            !removed.contains(&(index, place - 1))
        });
    }
    let read = read_values(form, &HashSet::new());
    form.inputs
        .retain(|(register, value)| !matches!(register.index(), 0 | 1) || read.contains(value));
    replaced.len()
}

/// The values that hold the table's address.
#[derive(Debug, Default)]
struct Address {
    /// Values holding its low 32 bits: s0 on entry and copies.
    lows: HashSet<Value>,
    /// Values holding s1 as it came, the high byte not yet kept alone.
    raw: HashSet<Value>,
    /// Values holding its bits 32 to 39 alone.
    highs: HashSet<Value>,
    /// The instructions that made the values past the entry ones, by
    /// block and place.
    forming: BTreeSet<(usize, usize)>,
}

impl Address {
    /// The address values of `form` from the entry values `low` of s0 and
    /// `high` of s1, through `s_mov_b32` copies and `s_and_b32` with 0xFF.
    /// None when the high byte is never kept alone.
    fn of(form: &Program, low: Value, high: Value) -> Option<Self> {
        let mut address = Self {
            lows: HashSet::from([low]),
            raw: HashSet::from([high]),
            ..Self::default()
        };
        let mut changed = true;
        while changed {
            changed = false;
            for (index, block) in form.blocks.iter().enumerate() {
                for (place, op) in block.ops.iter().enumerate() {
                    if address.take(op) {
                        address.forming.insert((index, place));
                        changed = true;
                    }
                }
            }
        }
        (!address.highs.is_empty()).then_some(address)
    }

    /// Adds what `op` writes when it copies an address value or keeps the
    /// high byte of a raw one; whether it added a value.
    fn take(&mut self, op: &Op) -> bool {
        let Some(&(_, written)) = op
            .writes
            .iter()
            .find(|(register, _)| *register != Register::SCC)
        else {
            return false;
        };
        let [(_, read)] = op.reads.as_slice() else {
            return false;
        };
        match op.machine.name() {
            "s_mov_b32" => {
                if self.lows.contains(read) {
                    self.lows.insert(written)
                } else if self.highs.contains(read) {
                    self.highs.insert(written)
                } else if self.raw.contains(read) {
                    self.raw.insert(written)
                } else {
                    false
                }
            }
            "s_and_b32" => {
                let sources: Vec<Field> = op.fields.sources().collect();
                let masks = matches!(
                    sources.as_slice(),
                    [Field::Literal(HIGH_BYTE), Field::Scalar { .. }]
                        | [Field::Scalar { .. }, Field::Literal(HIGH_BYTE)]
                );
                masks && self.raw.contains(read) && self.highs.insert(written)
            }
            _ => false,
        }
    }
}

/// The dwords of `op` to replace, each value with the SGPR of its
/// parameter, when `op` is a table load all of whose dwords can go: an
/// `s_load_dword*` from a low and a high address value, with no register
/// offset, at a whole dword, each dword a parameter of an SGPR up to s105
/// or a dword not in `read`.
fn table_load(
    op: &Op,
    address: &Address,
    spilled: &[(u32, u32)],
    read: &HashSet<Value>,
) -> Option<Vec<(Value, u32)>> {
    if !op.machine.name().starts_with("s_load_dword") {
        return None;
    }
    let memory = op.fields.memory.as_ref()?;
    let Some(Field::Scalar { code, .. }) = memory.rsrc else {
        return None;
    };
    if !matches!(memory.soffset, None | Some(Field::Inline(128)))
        || memory.offset < 0
        || memory.offset % 4 != 0
    {
        return None;
    }
    let base = |code: u16| {
        op.reads
            .iter()
            .find(|(register, _)| *register == Register::scalar(code))
            .map(|(_, value)| *value)
    };
    let low = base(u16::from(code))?;
    let high = base(u16::from(code) + 1)?;
    if !address.lows.contains(&low) || !address.highs.contains(&high) {
        return None;
    }
    let start = TABLE_START + memory.offset.unsigned_abs() / 4;
    let mut dwords = Vec::new();
    for (index, &(_, value)) in (start..).zip(&op.writes) {
        let covered = spilled
            .iter()
            .any(|&(first, count)| index >= first && index - first < count);
        if !covered {
            if read.contains(&value) {
                return None;
            }
        } else if index > LAST_SGPR {
            return None;
        } else {
            dwords.push((value, index));
        }
    }
    Some(dwords)
}

/// The entry value of `register` when it is an entry input.
fn input(form: &Program, register: Register) -> Option<Value> {
    form.inputs
        .iter()
        .find(|(known, _)| *known == register)
        .map(|(_, value)| *value)
}

/// The entry value of SGPR `index`: its entry input's, or a new input's,
/// numbered after every value and kept in register order.
fn entry_value(form: &mut Program, index: u32) -> Value {
    let register = Register::scalar(u16::try_from(index).unwrap_or(u16::MAX));
    if let Some(value) = input(form, register) {
        return value;
    }
    let value = Value(form.values);
    form.values += 1;
    let at = form.inputs.partition_point(|(known, _)| *known < register);
    form.inputs.insert(at, (register, value));
    value
}

/// The values read by phis and by the instructions not in `removed`.
fn read_values(form: &Program, removed: &HashSet<(usize, usize)>) -> HashSet<Value> {
    let mut read = HashSet::new();
    for (index, block) in form.blocks.iter().enumerate() {
        for phi in &block.phis {
            read.extend(phi.arguments.iter().copied());
        }
        for (place, op) in block.ops.iter().enumerate() {
            if !removed.contains(&(index, place)) {
                read.extend(op.reads.iter().map(|(_, value)| *value));
            }
        }
    }
    read
}
