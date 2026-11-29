//! What a module's instructions use that its shader flags and its feature
//! part must declare, found from the instructions themselves so the
//! declarations cannot drift from the code.

use super::module::{Module, Op, TypeDef, Value};

/// The shader flag of 64-bit integer operations.
const FLAG_INT64: u64 = 0x10_0000;

/// The shader flag of wave operations.
const FLAG_WAVE: u64 = 0x8_0000;

/// The shader flag of double-precision floats.
const FLAG_DOUBLES: u64 = 0x4;

/// The shader flag of resources taken from the heap by index.
const FLAG_RESOURCE_HEAP: u64 = 0x4000_0000;

/// The shader flag of samplers taken from the heap by index.
const FLAG_SAMPLER_HEAP: u64 = 0x8000_0000;

/// The feature of double-precision floats.
const FEATURE_DOUBLES: u64 = 0x1;

/// The feature of wave operations.
const FEATURE_WAVE: u64 = 0x4000;

/// The feature of 64-bit integer operations.
const FEATURE_INT64: u64 = 0x8000;

/// The feature of resources taken from the heap by index.
const FEATURE_RESOURCE_HEAP: u64 = 0x200_0000;

/// The feature of samplers taken from the heap by index.
const FEATURE_SAMPLER_HEAP: u64 = 0x400_0000;

/// What a module uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// 64-bit integers.
    pub int64: bool,
    /// Double-precision floats.
    pub doubles: bool,
    /// Wave operations.
    pub wave: bool,
    /// Resources from the heap by index.
    pub resource_heap: bool,
    /// Samplers from the heap by index.
    pub sampler_heap: bool,
}

impl Usage {
    /// The shader flags these uses need.
    pub const fn shader_flags(self) -> u64 {
        let mut flags = 0;
        if self.int64 {
            flags |= FLAG_INT64;
        }
        if self.doubles {
            flags |= FLAG_DOUBLES;
        }
        if self.wave {
            flags |= FLAG_WAVE;
        }
        if self.resource_heap {
            flags |= FLAG_RESOURCE_HEAP;
        }
        if self.sampler_heap {
            flags |= FLAG_SAMPLER_HEAP;
        }
        flags
    }

    /// The features part's flags these uses need.
    pub const fn features(self) -> u64 {
        let mut flags = 0;
        if self.int64 {
            flags |= FEATURE_INT64;
        }
        if self.doubles {
            flags |= FEATURE_DOUBLES;
        }
        if self.wave {
            flags |= FEATURE_WAVE;
        }
        if self.resource_heap {
            flags |= FEATURE_RESOURCE_HEAP;
        }
        if self.sampler_heap {
            flags |= FEATURE_SAMPLER_HEAP;
        }
        flags
    }
}

impl Module {
    /// What the module's instructions use.
    pub fn usage(&self) -> Usage {
        let mut usage = Usage::default();
        let reached: std::collections::HashSet<u32> = self
            .blocks
            .iter()
            .flat_map(|block| block.instructions.iter().copied())
            .collect();
        for (at, instruction) in (0_u32..).zip(&self.instructions) {
            if !reached.contains(&at) {
                continue;
            }
            self.note_type(&mut usage, instruction.ty);
            if let Op::Call(Value::Function(function), arguments) = &instruction.op {
                let name = self.functions[*function as usize].name.as_str();
                if name.starts_with("dx.op.wave") {
                    usage.wave = true;
                }
                if name == "dx.op.createHandleFromHeap" {
                    let sampler = arguments.get(2).and_then(|&value| self.int_value(value));
                    if sampler.is_some_and(|value| value != 0) {
                        usage.sampler_heap = true;
                    } else {
                        usage.resource_heap = true;
                    }
                }
                for &argument in arguments {
                    self.note_type(&mut usage, self.type_of(argument));
                }
            }
            if let Op::Cast(_, value) = &instruction.op {
                self.note_type(&mut usage, self.type_of(*value));
            }
        }
        usage
    }

    /// Notes in `usage` what a value of type `ty` needs.
    fn note_type(&self, usage: &mut Usage, ty: super::module::Type) {
        match self.definition(ty) {
            TypeDef::Int(64) => usage.int64 = true,
            TypeDef::Double => usage.doubles = true,
            _ => {}
        }
    }
}
