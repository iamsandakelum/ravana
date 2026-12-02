//! The registers a program starts with: what each holds, made in the entry
//! block before the body, and the user data a root parameter's SGPRs hold,
//! made on first read.

use super::UserDword;
use super::attempt::{Attempt, Form};
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary};
use crate::front::ir::Value;
use crate::isa::effects::Register;
use crate::native::RootKind;
use crate::stage_io::Meaning;

/// Why SCC is missing at the start.
const SCC_ON_ENTRY: &str = "SCC on entry";

/// Why an SGPR the hardware fills with what the lowering does not give is
/// missing.
const HARDWARE_SGPR: &str = "a hardware SGPR input";

/// Why an input the stage's signature would give is missing.
const SIGNATURE: &str = "an input the signature lacks";

/// Why a root descriptor's dwords are missing: the host binds it as a
/// view, not as an address.
const ROOT_DESCRIPTOR: &str = "a root descriptor";

/// Why a root parameter of no kind that holds dwords is missing.
const NO_DWORDS: &str = "a root parameter without dwords";

/// Why a parameter's dword before the user data's start is missing.
const BEFORE_USER_DATA: &str = "a root parameter before the user data";

/// The last SGPR that reads 0 when the hardware does not fill it.
const LAST_PLAIN_SGPR: u16 = 105;

/// The first scalar code of the registers the program form parks
/// scalars in.
const PARKED: u16 = 128;

/// The user-data index the parameters of a program with a user table
/// start at.
const TABLE_START: u32 = 16;

impl Attempt<'_> {
    /// Makes the value of every input register the program form lists, in
    /// the entry block: what a raised meaning says; 0 for a VGPR without
    /// one and for an SGPR the hardware does not fill, up to s105, or one
    /// the program form parks scalars in; missing for SCC and the other
    /// SGPRs. A root parameter's SGPR is made on first read.
    pub(super) fn inputs(&mut self) {
        let ir = self.ir;
        for &(register, value) in &ir.inputs {
            if self.trace.params.contains_key(&value) {
                continue;
            }
            let form = match self.io.inputs.get(&value) {
                Some(&meaning) => self.meaning(meaning),
                None => self.plain(register),
            };
            self.set(value, form);
        }
    }

    /// The value an input register without a raised meaning starts with.
    fn plain(&mut self, register: Register) -> Form {
        if register == Register::SCC {
            return Form::Missing(SCC_ON_ENTRY);
        }
        let code = register.0;
        let unfilled = self
            .io
            .initialized_sgprs
            .is_some_and(|filled| code >= filled && code <= LAST_PLAIN_SGPR);
        if register.is_vector() || unfilled || (PARKED..Register::SCC.0).contains(&code) {
            Form::Number(self.int(0))
        } else {
            Form::Missing(HARDWARE_SGPR)
        }
    }

    /// The value an input register meaning `meaning` starts with: a
    /// component of the thread's id in its group or of the group's id, or
    /// the wave's index in its group in bits 24 and up; missing for the
    /// thread-group info and for what the signature gives.
    fn meaning(&mut self, meaning: Meaning) -> Form {
        match meaning {
            Meaning::ThreadId(component) => {
                Form::Number(self.system(Operation::ThreadIdInGroup, Some(component)))
            }
            Meaning::GroupId(component) => {
                Form::Number(self.system(Operation::GroupId, Some(component)))
            }
            Meaning::WaveIndex => {
                let flat = self.system(Operation::FlattenedThreadIdInGroup, None);
                let wave = self.int(if self.ir.wave64 { 6 } else { 5 });
                let entry = self.out.entry;
                let index = self.out.module.binary(entry, Binary::LShr, flat, wave);
                let place = self.int(24);
                Form::Number(self.out.module.binary(entry, Binary::Shl, index, place))
            }
            Meaning::GroupInfo => Form::Missing(HARDWARE_SGPR),
            _ => Form::Missing(SIGNATURE),
        }
    }

    /// The thread id operation `operation`, of `component` when it takes
    /// one, in the entry block.
    fn system(&mut self, operation: Operation, component: Option<u8>) -> dxil::Value {
        let int = self.out.types.int;
        let parameters: &[_] = if component.is_some() { &[int] } else { &[] };
        let function = self.out.module.operation(operation, int, int, parameters);
        let arguments: Vec<dxil::Value> = component
            .map(|component| self.int(u32::from(component)))
            .into_iter()
            .collect();
        let entry = self.out.entry;
        self.out
            .module
            .call_operation(entry, function, operation, &arguments)
    }

    /// The form of `value` when it is an SGPR holding a root parameter's
    /// dword: 0 for a heap's; a constant's or table's user word, recorded
    /// as read; missing for a root descriptor's. None for any other value.
    pub(super) fn parameter(&mut self, value: Value) -> Option<Form> {
        let &(place, dword) = self.trace.params.get(&value)?;
        let parameter = *self.native.layout.get(place)?;
        Some(match parameter.kind {
            RootKind::ResourceHeap | RootKind::SamplerHeap => Form::Number(self.int(0)),
            RootKind::Constants | RootKind::Table => {
                let first = if self.spilled { TABLE_START } else { 0 };
                let Some(index) = u32::from(parameter.user_data)
                    .checked_add(dword)
                    .and_then(|index| index.checked_sub(first))
                else {
                    return Some(Form::Missing(BEFORE_USER_DATA));
                };
                self.user_data.insert(
                    index,
                    UserDword {
                        index,
                        slot: parameter.slot,
                        kind: parameter.kind,
                        dword,
                    },
                );
                Form::Number(self.out.user_word(index))
            }
            RootKind::Descriptor => Form::Missing(ROOT_DESCRIPTOR),
            RootKind::StaticSampler | RootKind::Other(_) => Form::Missing(NO_DWORDS),
        })
    }
}
