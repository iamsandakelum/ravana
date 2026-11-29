//! What a module's instructions use that its shader flags and its feature
//! part must declare, found from the instructions themselves so the
//! declarations cannot drift from the code.

use super::module::{Module, Op, Type, TypeDef, Value};

/// Something a module may use that it must declare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// 64-bit integers.
    Int64,
    /// Double-precision floats.
    Doubles,
    /// Wave operations.
    Wave,
    /// Resources from the heap by index.
    ResourceHeap,
    /// Samplers from the heap by index.
    SamplerHeap,
}

impl Need {
    /// Every need.
    const ALL: [Self; 5] = [
        Self::Int64,
        Self::Doubles,
        Self::Wave,
        Self::ResourceHeap,
        Self::SamplerHeap,
    ];

    /// Its bit in a [`Usage`].
    const fn bit(self) -> u8 {
        1 << self as u8
    }

    /// Its shader flag.
    const fn shader_flag(self) -> u64 {
        match self {
            Self::Int64 => 0x10_0000,
            Self::Doubles => 0x4,
            Self::Wave => 0x8_0000,
            Self::ResourceHeap => 0x4000_0000,
            Self::SamplerHeap => 0x8000_0000,
        }
    }

    /// Its flag in the features part.
    const fn feature(self) -> u64 {
        match self {
            Self::Int64 => 0x8000,
            Self::Doubles => 0x1,
            Self::Wave => 0x4000,
            Self::ResourceHeap => 0x200_0000,
            Self::SamplerHeap => 0x400_0000,
        }
    }
}

/// The set of things a module uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage(u8);

impl Usage {
    /// Adds `need`.
    pub const fn add(&mut self, need: Need) {
        self.0 |= need.bit();
    }

    /// Whether it holds `need`.
    pub const fn has(self, need: Need) -> bool {
        self.0 & need.bit() != 0
    }

    /// The shader flags these uses need.
    pub fn shader_flags(self) -> u64 {
        Need::ALL
            .into_iter()
            .filter(|&need| self.has(need))
            .fold(0, |flags, need| flags | need.shader_flag())
    }

    /// The features part's flags these uses need.
    pub fn features(self) -> u64 {
        Need::ALL
            .into_iter()
            .filter(|&need| self.has(need))
            .fold(0, |flags, need| flags | need.feature())
    }
}

impl Module {
    /// What the module's reached instructions use.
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
                    usage.add(Need::Wave);
                }
                if name == "dx.op.createHandleFromHeap" {
                    let sampler = arguments.get(2).and_then(|&value| self.int_value(value));
                    usage.add(if sampler.is_some_and(|value| value != 0) {
                        Need::SamplerHeap
                    } else {
                        Need::ResourceHeap
                    });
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
    fn note_type(&self, usage: &mut Usage, ty: Type) {
        match self.definition(ty) {
            TypeDef::Int(64) => usage.add(Need::Int64),
            TypeDef::Double => usage.add(Need::Doubles),
            _ => {}
        }
    }
}
