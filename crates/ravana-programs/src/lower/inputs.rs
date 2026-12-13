//! The registers a program starts with: what each holds, made in the entry
//! block before the body, and the user data a root parameter's SGPRs hold,
//! made on first read, in a graphics stage on an NVIDIA card at rows the
//! driver cannot know.

use super::attempt::{Attempt, Form};
use super::ordered::only_taken_apart;
use crate::dxil::op::Operation;
use crate::dxil::signature::Semantic;
use crate::dxil::{self, Binary};
use crate::emit::binding::{HostWord, SPILLED_FIRST, UserWord, WordKind};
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

impl Attempt<'_> {
    /// Makes the value of every input register the program form lists, in
    /// the entry block: what a raised meaning says; 0 for a VGPR without
    /// one and for an SGPR the hardware does not fill, up to s105, or one
    /// the program form parks scalars in; missing for SCC and the other
    /// SGPRs. A root parameter's SGPR is made on first read.
    pub(super) fn inputs(&mut self) {
        let ir = self.ir;
        for &(register, value) in &ir.inputs {
            if self.trace.params.contains_key(&value)
                || matches!(
                    self.io.inputs.get(&value),
                    Some(Meaning::Barycentric { .. })
                )
            {
                continue;
            }
            let form = match self.io.inputs.get(&value) {
                Some(&meaning) => self.meaning(meaning),
                None => self.plain(register, value),
            };
            self.set(value, form);
        }
    }

    /// The value the input register `register`, without a raised meaning,
    /// starts with as `value`: 0 for a VGPR, an SGPR the hardware does not
    /// fill, one the program form parks scalars in, and in a program with
    /// an ordered section the collision id it only takes apart; missing for
    /// SCC and the other SGPRs.
    fn plain(&mut self, register: Register, value: Value) -> Form {
        if register == Register::SCC {
            return Form::Missing(SCC_ON_ENTRY);
        }
        let code = register.0;
        let unfilled = self
            .io
            .initialized_sgprs
            .is_some_and(|filled| code >= filled && code <= LAST_PLAIN_SGPR);
        let collision = !self.ordered.is_empty() && only_taken_apart(self.ir, value);
        if register.is_vector()
            || unfilled
            || collision
            || (PARKED..Register::SCC.0).contains(&code)
        {
            Form::Number(self.int(0))
        } else {
            Form::Missing(HARDWARE_SGPR)
        }
    }

    /// The value an input register meaning `meaning` starts with: a
    /// component of the thread's id in its group or of the group's id, the
    /// wave's index in its group in bits 24 and up, a vertex's id or
    /// instance, or an attribute's channel; missing for the thread-group
    /// info and for the rest of what the signature gives.
    fn meaning(&mut self, meaning: Meaning) -> Form {
        match meaning {
            Meaning::ThreadId(component) if self.console_lanes => {
                Form::Number(self.console_thread(component))
            }
            Meaning::ThreadId(component) => {
                Form::Number(self.system(Operation::ThreadIdInGroup, Some(component)))
            }
            Meaning::GroupId(component) => Form::Number(self.group_id(component)),
            Meaning::WaveIndex => {
                let flat = if self.console_lanes {
                    self.console_number()
                } else {
                    self.system(Operation::FlattenedThreadIdInGroup, None)
                };
                let wave = self.int(if self.ir.wave64 { 6 } else { 5 });
                let entry = self.out.entry;
                let index = self.out.module.binary(entry, Binary::LShr, flat, wave);
                let place = self.int(24);
                Form::Number(self.out.module.binary(entry, Binary::Shl, index, place))
            }
            Meaning::GroupInfo => Form::Missing(HARDWARE_SGPR),
            Meaning::VertexId => self.system_input(Semantic::VertexId, "SV_VertexID"),
            Meaning::InstanceId => self.system_input(Semantic::InstanceId, "SV_InstanceID"),
            Meaning::Attribute { row, channel, .. } => self.attribute_input(row, channel),
            Meaning::Position(channel) => self.position_input(channel),
            Meaning::FrontFace => self.front_face_input(),
            Meaning::MeshGroup => {
                let group = self.system(Operation::GroupId, Some(0));
                let threads = self.mesh.map_or(1, |outputs| outputs.threads[0]);
                let threads = self.int(threads);
                let entry = self.out.entry;
                Form::Number(self.out.module.binary(entry, Binary::Mul, group, threads))
            }
            _ => Form::Missing(SIGNATURE),
        }
    }

    /// The thread id operation `operation`, of `component` when it takes
    /// one, in the entry block.
    pub(super) fn system(&mut self, operation: Operation, component: Option<u8>) -> dxil::Value {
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
        self.parameter_word(place, dword)
    }

    /// The form of dword `dword` of the root parameter at `place` in the
    /// layout: 0 for a heap's; a constant's or table's user word, recorded
    /// as read; missing for a root descriptor's. None past the layout.
    pub(super) fn parameter_word(&mut self, place: usize, dword: u32) -> Option<Form> {
        let parameter = *self.native.layout.get(place)?;
        let kind = match parameter.kind {
            RootKind::ResourceHeap | RootKind::SamplerHeap => {
                return Some(Form::Number(self.int(0)));
            }
            RootKind::Constants => WordKind::Constants,
            RootKind::Table => WordKind::Table,
            RootKind::Descriptor => return Some(Form::Missing(ROOT_DESCRIPTOR)),
            RootKind::StaticSampler | RootKind::Other(_) => {
                return Some(Form::Missing(NO_DWORDS));
            }
        };
        let Some(index) = u32::from(parameter.user_data)
            .checked_add(dword)
            .and_then(|index| index.checked_sub(self.first_word()))
        else {
            return Some(Form::Missing(BEFORE_USER_DATA));
        };
        self.user_data.insert(
            index,
            UserWord {
                index,
                slot: u32::from(parameter.slot),
                kind,
                dword,
            },
        );
        Some(Form::Number(self.user_read(index)))
    }

    /// The host word `word` for root parameter `slot` and `dword`, read as
    /// every user word is (`user_read`).
    pub(super) fn host_word(&mut self, word: HostWord, slot: u32, dword: u32) -> dxil::Value {
        let index = self.host_index(word, slot, dword);
        self.user_read(index)
    }

    /// User word `index`: in a program that hides its rows from the driver
    /// ([`super::options::HostFacts::hides_rows`]), read at its row plus the
    /// host's zero word, which the driver cannot know when it compiles the
    /// program; else at its row.
    fn user_read(&mut self, index: u32) -> dxil::Value {
        match self.zero_word() {
            Some(zero) => self.out.user_word_hidden(index, zero),
            None => self.out.user_word(index),
        }
    }

    /// The host's zero word ([`HostWord::Zero`]), read once at its own row,
    /// where the program hides the rows of its other user words: a vertex,
    /// pixel or mesh program on an NVIDIA card unless `RAVANA_USER_ZERO` is
    /// `0`; none in any other.
    fn zero_word(&mut self) -> Option<dxil::Value> {
        if !self.host.hides_rows(&self.switches, self.kind) {
            return None;
        }
        let index = self.host_index(HostWord::Zero, 0, 0);
        Some(self.out.user_word(index))
    }

    /// The index of the host word `word` for root parameter `slot` and
    /// `dword`: the one it was given when asked before, else the first free
    /// index past the layout's own words, given it now. The host's zero
    /// takes the first free index no root constant or table word of the
    /// layout can take before that, a root descriptor's or a heap's dwords
    /// among them, where the layout has one, so it most often takes no
    /// dword of the user data of its own.
    fn host_index(&mut self, word: HostWord, slot: u32, dword: u32) -> u32 {
        let kind = WordKind::Host(word);
        let asked = self
            .user_data
            .values()
            .find(|read| read.kind == kind && read.slot == slot && read.dword == dword)
            .map(|read| read.index);
        if let Some(index) = asked {
            return index;
        }
        let first = self.first_word();
        let past = self
            .native
            .layout
            .iter()
            .map(|parameter| {
                (u32::from(parameter.user_data) + parameter.dwords).saturating_sub(first)
            })
            .max()
            .unwrap_or(0);
        let unclaimed = (word == HostWord::Zero)
            .then(|| {
                (0..past).find(|&index| {
                    !self.user_data.contains_key(&index) && !self.claimed(index + first)
                })
            })
            .flatten();
        let index = unclaimed.unwrap_or_else(|| {
            (past..=u32::MAX)
                .find(|index| !self.user_data.contains_key(index))
                .unwrap_or(past)
        });
        self.user_data.insert(
            index,
            UserWord {
                index,
                slot,
                kind,
                dword,
            },
        );
        index
    }

    /// Whether a root constant or a table word of the layout lies at the
    /// console user-data index `at`, which the program may read as a user
    /// word ([`Attempt::parameter_word`]).
    fn claimed(&self, at: u32) -> bool {
        self.native.layout.iter().any(|parameter| {
            let start = u32::from(parameter.user_data);
            matches!(parameter.kind, RootKind::Constants | RootKind::Table)
                && (start..start.saturating_add(parameter.dwords)).contains(&at)
        })
    }

    /// The console user-data index the host's user words count from: past
    /// the spilled table's start when the program has one.
    const fn first_word(&self) -> u32 {
        if self.spilled { SPILLED_FIRST } else { 0 }
    }
}
