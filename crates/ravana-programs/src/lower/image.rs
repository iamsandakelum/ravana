//! Image instructions: loads of texels, stores of all four channels, size
//! queries, samples and gathers, and atomics, through the texture view
//! their descriptor names. An address operand is a dword of the address
//! VGPRs, or its own VGPR in the form with separate addresses; with 16-bit
//! addresses two operands share a dword, the first in its low half. Results
//! are the channels the data mask names, in order, as bits, or two halves a
//! dword for 16-bit data. An image a program counts in with one-channel
//! integer atomics is a texture of one 32-bit integer, which a store of one
//! channel sets.

use super::atomic::{Atomic, image_atomic};
use super::attempt::Attempt;
use super::descriptor::Need;
use super::operand::UNREAD;
use crate::dxil::op::{Operation, properties};
use crate::dxil::{self, Binary};
use crate::front::ir::{Op, Site, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{Field, Memory};
use crate::native::ResourceKind;
use crate::trace::{Base, Role, Source};

/// Why an image access with tfe or lwe is refused.
const TFE_OR_LWE: &str = "an image access with tfe or lwe";

/// Why an image of a dimension the access cannot have is refused.
pub(super) const DIMENSION: &str = "an image dimension (cube loads or MSAA)";

/// Why an image access whose descriptor the trace does not follow is
/// refused.
const UNTRACKED: &str = "an untracked image";

/// Why a store to a mip level is refused.
const STORE_TO_LEVEL: &str = "an image store to a mip level";

/// Why a store of fewer than four channels is refused.
const SOME_CHANNELS: &str = "an image store of some channels";

/// Why a 16-bit image atomic is refused.
const HALF_ATOMIC: &str = "a 16-bit image atomic";

/// Why an image atomic of a data mask of neither width is refused.
const ATOMIC_MASK: &str = "an image atomic data mask";

/// Why a 16-bit store of one channel other than a small constant is
/// refused.
const HALF_COUNTER: &str = "a 16-bit image store of one channel";

/// The least 16-bit value a counter's 16-bit store may not set.
const HALF_COUNTER_LIMIT: i64 = 0x8000;

/// The integer atomics an image a program counts in takes, by name.
const COUNTING: [&str; 9] = [
    "image_atomic_add",
    "image_atomic_sub",
    "image_atomic_and",
    "image_atomic_or",
    "image_atomic_xor",
    "image_atomic_smin",
    "image_atomic_smax",
    "image_atomic_umin",
    "image_atomic_umax",
];

/// The data mask of all four channels.
const ALL_CHANNELS: u8 = 0xF;

/// The channels of a size query: width, height, depth or layers, levels.
const SIZE_CHANNELS: u32 = 4;

/// What an image's dimension makes of it: the kind of texture and how
/// many coordinates address it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shape {
    /// The texture kind code of its handle.
    pub(super) kind: u32,
    /// The coordinates that address a texel.
    pub(super) coordinates: u8,
}

impl Shape {
    /// The shape of dimension `dim`; a cube's only where `cube`, as only
    /// samples, gathers and size queries take cubes; none for any other.
    pub(super) const fn of(dim: u8, cube: bool) -> Option<Self> {
        let (kind, coordinates) = match dim {
            0 => (1, 1),
            1 => (2, 2),
            2 => (4, 3),
            3 if cube => (5, 3),
            4 => (6, 2),
            5 => (7, 3),
            _ => return None,
        };
        Some(Self { kind, coordinates })
    }

    /// Whether a size query of this kind has a field for its channel
    /// `channel`: width and levels always, height but in 1D, and depth or
    /// layers in 3D and 2D arrays, a 1D array's layers being its height.
    const fn has(self, channel: u32) -> bool {
        match (self.kind, channel) {
            (_, 0 | 3) => true,
            (1, _) | (2 | 5 | 6, 2) => false,
            _ => true,
        }
    }
}

impl Attempt<'_> {
    /// Lowers the image instruction `op`: a load of texels, a store of
    /// four channels, a size query, or a sample or gather.
    ///
    /// # Errors
    ///
    /// Refuses tfe and lwe, a dimension the access cannot have, an
    /// untracked descriptor, a store to a mip level or of fewer than four
    /// channels, what a sample cannot have, any other image instruction by
    /// its name, and whatever the address, the data, the view or the guard
    /// cannot have.
    pub(super) fn image(&mut self, op: &Op) -> Result<(), &'static str> {
        let name = op.machine.name();
        let memory = op.fields.memory.ok_or(name)?;
        if memory.flags.tfe || memory.flags.lwe {
            return Err(TFE_OR_LWE);
        }
        match name {
            "image_load" => self.image_load(op, &memory, false),
            "image_load_mip" => self.image_load(op, &memory, true),
            "image_store" => self.image_store(op, &memory),
            "image_store_mip" => Err(STORE_TO_LEVEL),
            "image_get_resinfo" => self.image_size(op, &memory),
            _ if name.starts_with("image_sample") || name.starts_with("image_gather4") => {
                self.sample(op, &memory)
            }
            _ if name.starts_with("image_atomic_") => self.image_atomic(op, &memory),
            "image_get_lod" => self.level_query(op, &memory),
            "image_bvh_intersect_ray" | "image_bvh64_intersect_ray" => self.ray_test(op, &memory),
            _ => Err(name),
        }
    }

    /// The texture view the image instruction being lowered names, of
    /// `shape`, its texels `element`, and whether it is one for writing;
    /// for writing too when `store`.
    ///
    /// # Errors
    ///
    /// Refuses an untracked descriptor, and returns why the view cannot be
    /// had.
    pub(super) fn texture(
        &mut self,
        shape: Shape,
        store: bool,
        element: u32,
    ) -> Result<(dxil::Value, bool), &'static str> {
        let source = self.descriptor(Role::Resource).ok_or(UNTRACKED)?;
        let unordered = store
            || self
                .used(source)
                .is_some_and(|binding| binding.kind == ResourceKind::Uav);
        let need = Need::Texture {
            kind: shape.kind,
            unordered,
            element,
            ordered: unordered && self.ordered.contains(&self.site),
        };
        Ok((self.resource(source, need)?.handle, unordered))
    }

    /// Lowers the image load `op`, whose memory fields are `memory`: the
    /// texel at its integer coordinates, at the level its next operand
    /// gives when `mip`, else level 0; through a view for writing, no
    /// level. The data mask's channels are written under the guard.
    ///
    /// # Errors
    ///
    /// As [`Attempt::image`].
    fn image_load(&mut self, op: &Op, memory: &Memory, mip: bool) -> Result<(), &'static str> {
        let shape = Shape::of(memory.dim, false).ok_or(DIMENSION)?;
        let (handle, unordered) = self.texture(shape, false, properties::FOUR_FLOATS)?;
        let coordinates = self.coordinates(op, memory, shape)?;
        let level = if unordered {
            self.out.module.undef(self.out.types.int)
        } else if mip {
            self.address_operand(op, memory, 0, shape.coordinates)?
        } else {
            self.int(0)
        };
        let guard = self.guard()?;
        let texel = self.texture_load(handle, level, coordinates);
        let channels = self.masked_channels(memory, texel);
        self.image_results(op, memory, &channels, guard)
    }

    /// Lowers the image store `op`, whose memory fields are `memory`: all
    /// four channels, halves widened for 16-bit data, at its integer
    /// coordinates, in the lanes the guard holds in; one channel to an
    /// image the program counts in sets the counter. A channel the
    /// program's float work made, a float value's bits or a float-made
    /// dword ([`Attempt::float_made`]), and a half of a 16-bit store's
    /// float halves, is stored as 0 where it is a NaN or an infinity and
    /// the switches scrub them; one integer work made, which may hold an
    /// integer's bits for an integer view, is stored as it is. Where the
    /// program reports its events, the lanes whose float channels hold a
    /// NaN or an infinity, a bright value or one at the top of 16-bit
    /// floats are counted ([`Attempt::note_floats`]).
    ///
    /// # Errors
    ///
    /// As [`Attempt::image`], and refuses a 16-bit counter store of
    /// anything but a constant below `0x8000`.
    fn image_store(&mut self, op: &Op, memory: &Memory) -> Result<(), &'static str> {
        let name = op.machine.name();
        let shape = Shape::of(memory.dim, false).ok_or(DIMENSION)?;
        if memory.dmask.max(1) == 1 && self.counter() {
            return self.counter_store(op, memory, shape);
        }
        if memory.dmask.max(1) != ALL_CHANNELS {
            return Err(SOME_CHANNELS);
        }
        let (handle, _) = self.texture(shape, true, properties::FOUR_FLOATS)?;
        let coordinates = self.coordinates(op, memory, shape)?;
        let data = memory.data.ok_or(name)?;
        let mut values = Vec::with_capacity(4);
        let mut floats = Vec::with_capacity(4);
        for channel in 0..4 {
            let value = if memory.flags.d16 {
                let dword = self.dword(op, data, channel / 2)?;
                let half = if channel & 1 == 1 {
                    let sixteen = self.int(16);
                    self.binary(Binary::LShr, dword, sixteen)
                } else {
                    self.masked(dword, 0xFFFF)
                };
                let widened = self.widened(half);
                let made = (self.switches.nan_scrub || self.reports_events())
                    && self.half_floats_made(op, data, channel / 2);
                if made {
                    let bits = self.bits_of(widened);
                    floats.push(bits);
                    if self.switches.nan_scrub {
                        let bits = self.scrubbed(bits);
                        self.float_of(bits)
                    } else {
                        widened
                    }
                } else {
                    widened
                }
            } else {
                let bits = self.dword(op, data, channel)?;
                let (stored, made) = self.stored_dword(op, data, channel, bits);
                if made {
                    floats.push(bits);
                }
                self.float_of(stored)
            };
            values.push(value);
        }
        let guard = self.guard()?;
        self.note_floats(&floats, guard);
        self.guarded(guard, |attempt| {
            attempt.texture_store(handle, coordinates, &values);
        });
        Ok(())
    }

    /// Lowers the store `op` of one channel, whose memory fields are
    /// `memory`, to an image of `shape` the program counts in: the dword,
    /// or a 16-bit constant below `0x8000`, set as the texel's one 32-bit
    /// integer at its integer coordinates, in the lanes the guard holds in.
    ///
    /// # Errors
    ///
    /// Refuses a 16-bit store of anything else, and what
    /// [`Attempt::image`] refuses.
    fn counter_store(
        &mut self,
        op: &Op,
        memory: &Memory,
        shape: Shape,
    ) -> Result<(), &'static str> {
        let name = op.machine.name();
        let data = memory.data.ok_or(name)?;
        let dword = self.dword(op, data, 0)?;
        let value = if memory.flags.d16 {
            let low = self.masked(dword, 0xFFFF);
            let small = self
                .out
                .module
                .int_value(low)
                .is_some_and(|constant| constant < HALF_COUNTER_LIMIT);
            if !small {
                return Err(HALF_COUNTER);
            }
            low
        } else {
            dword
        };
        let (handle, _) = self.texture(shape, true, properties::ONE_U32)?;
        let coordinates = self.coordinates(op, memory, shape)?;
        let guard = self.guard()?;
        let int = self.out.types.int;
        self.guarded(guard, |attempt| {
            attempt.texture_store_of(handle, coordinates, &[value; 4], int);
        });
        Ok(())
    }

    /// Whether the image instruction being lowered goes through a
    /// descriptor the program also counts in: one it does a one-channel
    /// integer atomic, other than a swap, through.
    fn counter(&self) -> bool {
        let Some(entry) = self
            .descriptor(Role::Resource)
            .and_then(|source| self.entry(source))
        else {
            return false;
        };
        let ir = self.ir;
        ir.blocks.iter().enumerate().any(|(block, ops)| {
            ops.ops.iter().enumerate().any(|(index, op)| {
                let counting = COUNTING.contains(&op.machine.name())
                    && op
                        .fields
                        .memory
                        .is_some_and(|memory| memory.dmask == 1 && !memory.flags.d16);
                counting
                    && self
                        .descriptors
                        .get(&(Site { block, op: index }, Role::Resource))
                        .and_then(|&place| self.trace.descriptors.get(place))
                        .and_then(|descriptor| self.entry(&descriptor.source))
                        == Some(entry)
            })
        })
    }

    /// Where the descriptor `source` gives is loaded from: what its
    /// address counts from, its constant part with the descriptor's first
    /// dword, and its computed part; none for one not loaded.
    fn entry(&self, source: &Source) -> Option<(Base, u32, Option<Value>)> {
        let Source::Loaded { load, first } = source else {
            return None;
        };
        let address = self.trace.accesses.get(load)?;
        Some((
            address.base,
            address.offset.checked_add(first.checked_mul(4)?)?,
            address.computed,
        ))
    }

    /// Lowers the image atomic `op`, whose memory fields are `memory`: the
    /// host's operation on the texel at its integer coordinates, of 32 bits
    /// or of 64 as its data mask says, through a view of one unsigned
    /// integer of that width, in the lanes the guard holds in; with `glc`
    /// the old value written to the data VGPRs, kept where the guard does
    /// not hold.
    ///
    /// # Errors
    ///
    /// Refuses an operation the host lacks by the instruction's name,
    /// 16-bit data, a data mask of neither width, and what
    /// [`Attempt::image`] refuses.
    fn image_atomic(&mut self, op: &Op, memory: &Memory) -> Result<(), &'static str> {
        let name = op.machine.name();
        let atomic = image_atomic(name).ok_or(name)?;
        if memory.flags.d16 {
            return Err(HALF_ATOMIC);
        }
        let swap = atomic == Atomic::CompareSwap;
        let wide = match (memory.dmask, swap) {
            (1, false) | (3, true) => false,
            (3, false) | (15, true) => true,
            _ => return Err(ATOMIC_MASK),
        };
        let shape = Shape::of(memory.dim, false).ok_or(DIMENSION)?;
        let element = if wide {
            properties::ONE_U64
        } else {
            properties::ONE_U32
        };
        let (handle, _) = self.texture(shape, true, element)?;
        let coordinates = self.coordinates(op, memory, shape)?;
        let data = memory.data.ok_or(name)?;
        let Field::Vector { register, .. } = data else {
            return Err(name);
        };
        let words: u8 = if wide { 2 } else { 1 };
        let value = self.atomic_word(op, data, 0, wide)?;
        let (value, comparand) = match atomic {
            Atomic::CompareSwap => (value, Some(self.atomic_word(op, data, words, wide)?)),
            Atomic::Difference => {
                let ty = self.out.module.type_of(value);
                let zero = self.out.module.int_constant(ty, 0);
                (self.binary(Binary::Sub, zero, value), None)
            }
            Atomic::Binary(_) => (value, None),
        };
        let code = match atomic {
            Atomic::Binary(code) => code,
            Atomic::Difference | Atomic::CompareSwap => 0,
        };
        let registers: Vec<Register> = (0..u16::from(words))
            .map(|word| Register::vector(u16::from(register) + word))
            .collect();
        let kept: Vec<dxil::Value> = registers
            .iter()
            .map(|&register| self.kept(op, register))
            .collect();
        let kept = match kept[..] {
            [low, high] => self.join(low, high),
            _ => kept[0],
        };
        let ty = self.out.module.type_of(value);
        let guard = self.guard()?;
        let old = self.guarded_of(ty, guard, kept, |attempt| {
            attempt.atomic_call(handle, coordinates, (code, comparand), value)
        });
        if memory.flags.glc {
            let olds = if wide {
                self.split(old).to_vec()
            } else {
                vec![old]
            };
            for (word, register) in olds.into_iter().zip(registers) {
                self.write_vgpr(op, register, word, None);
            }
        }
        Ok(())
    }

    /// The operand of an image atomic at data dword `first` of `data`: that
    /// dword, or where `wide` it and the next as a 64-bit integer.
    ///
    /// # Errors
    ///
    /// Returns why a dword is missing.
    fn atomic_word(
        &mut self,
        op: &Op,
        data: Field,
        first: u8,
        wide: bool,
    ) -> Result<dxil::Value, &'static str> {
        let low = self.dword(op, data, first)?;
        if !wide {
            return Ok(low);
        }
        let high = self.dword(op, data, first + 1)?;
        Ok(self.join(low, high))
    }

    /// Lowers the size query `op`, whose memory fields are `memory`: the
    /// width, height, depth or layers and levels of the level its first
    /// operand gives, 1 for a field the kind lacks and for the levels of a
    /// view for writing; the data mask's channels written under the guard.
    ///
    /// # Errors
    ///
    /// As [`Attempt::image`].
    fn image_size(&mut self, op: &Op, memory: &Memory) -> Result<(), &'static str> {
        let shape = Shape::of(memory.dim, true).ok_or(DIMENSION)?;
        let (handle, unordered) = self.texture(shape, false, properties::FOUR_FLOATS)?;
        let level = if unordered {
            self.out.module.undef(self.out.types.int)
        } else {
            self.address_dword(op, memory, 0)?
        };
        let guard = self.guard()?;
        let dimensions = self.size_of(handle, level);
        let mask = memory.dmask.max(1);
        let mut channels = Vec::new();
        for channel in (0..SIZE_CHANNELS).filter(|&channel| (mask >> channel) & 1 == 1) {
            let field = if !shape.has(channel) || (unordered && channel == 3) {
                self.int(1)
            } else {
                self.out.module.extract(self.current, dimensions, channel)
            };
            channels.push(field);
        }
        let name = op.machine.name();
        let Some(Field::Vector { register, .. }) = memory.data else {
            return Err(name);
        };
        for (word, register) in channels.into_iter().zip(u16::from(register)..) {
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// The integer coordinates of the image instruction `op` of `shape`,
    /// whose memory fields are `memory`; undefined past its own.
    ///
    /// # Errors
    ///
    /// Returns why an address operand is missing.
    fn coordinates(
        &mut self,
        op: &Op,
        memory: &Memory,
        shape: Shape,
    ) -> Result<[dxil::Value; 3], &'static str> {
        let undefined = self.out.module.undef(self.out.types.int);
        let mut coordinates = [undefined; 3];
        for (index, slot) in (0..shape.coordinates).zip(coordinates.iter_mut()) {
            *slot = self.address_operand(op, memory, 0, index)?;
        }
        Ok(coordinates)
    }

    /// The address operand at dword `dword` of the image instruction `op`,
    /// whose memory fields are `memory`: that dword of its address VGPRs,
    /// or its own VGPR where each operand has one.
    ///
    /// # Errors
    ///
    /// Returns why the operand is missing.
    pub(super) fn address_dword(
        &mut self,
        op: &Op,
        memory: &Memory,
        dword: u8,
    ) -> Result<dxil::Value, &'static str> {
        if memory.address[1].is_some() {
            let field = memory
                .address
                .get(usize::from(dword))
                .copied()
                .flatten()
                .ok_or(UNREAD)?;
            return self.dword(op, field, 0);
        }
        let field = memory.address[0].ok_or(UNREAD)?;
        self.dword(op, field, dword)
    }

    /// Operand `index` of the group of address operands that starts at
    /// dword `first`: that dword's, or with 16-bit addresses half `index`
    /// & 1 of dword `first` + `index` / 2, without its sign.
    ///
    /// # Errors
    ///
    /// Returns why the operand is missing.
    pub(super) fn address_operand(
        &mut self,
        op: &Op,
        memory: &Memory,
        first: u8,
        index: u8,
    ) -> Result<dxil::Value, &'static str> {
        if !memory.flags.a16 {
            return self.address_dword(op, memory, first + index);
        }
        let dword = self.address_dword(op, memory, first + index / 2)?;
        if index & 1 == 1 {
            let sixteen = self.int(16);
            return Ok(self.binary(Binary::LShr, dword, sixteen));
        }
        Ok(self.masked(dword, 0xFFFF))
    }

    /// The channels of `texel`, four floats, the data mask of `memory`
    /// names, in order; one for an empty mask.
    pub(super) fn masked_channels(
        &mut self,
        memory: &Memory,
        texel: dxil::Value,
    ) -> Vec<dxil::Value> {
        let mask = memory.dmask.max(1);
        (0..4)
            .filter(|&channel| (mask >> channel) & 1 == 1)
            .map(|channel| self.out.module.extract(self.current, texel, channel))
            .collect()
    }

    /// Writes the float `channels` of the image instruction `op`, whose
    /// memory fields are `memory`, to its data VGPRs under `guard`: each
    /// channel's bits, or for 16-bit data two halves a dword, the first in
    /// the low half, a last one alone.
    ///
    /// # Errors
    ///
    /// Refuses data in anything but VGPRs, by the instruction's name.
    pub(super) fn image_results(
        &mut self,
        op: &Op,
        memory: &Memory,
        channels: &[dxil::Value],
        guard: Option<dxil::Value>,
    ) -> Result<(), &'static str> {
        let Some(Field::Vector { register, .. }) = memory.data else {
            return Err(op.machine.name());
        };
        let words: Vec<dxil::Value> = if memory.flags.d16 {
            channels
                .chunks(2)
                .map(|pair| {
                    let low = self.narrowed(pair[0]);
                    match pair.get(1) {
                        Some(&second) => {
                            let high = self.narrowed(second);
                            let sixteen = self.int(16);
                            let shifted = self.binary(Binary::Shl, high, sixteen);
                            self.binary(Binary::Or, low, shifted)
                        }
                        None => low,
                    }
                })
                .collect()
        } else {
            channels
                .iter()
                .map(|&channel| self.bits_of(channel))
                .collect()
        };
        for (word, register) in words.into_iter().zip(u16::from(register)..) {
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// The texel at `coordinates` of level `level` of the texture
    /// `handle`, four floats, loaded in the current block.
    pub(super) fn texture_load(
        &mut self,
        handle: dxil::Value,
        level: dxil::Value,
        coordinates: [dxil::Value; 3],
    ) -> dxil::Value {
        let types = self.out.types;
        let texel = self.out.module.result_type(types.float);
        let int = types.int;
        let function = self.out.module.operation(
            Operation::TextureLoad,
            types.float,
            texel,
            &[types.handle, int, int, int, int, int, int, int],
        );
        let undefined = self.out.module.undef(int);
        let [x, y, z] = coordinates;
        self.out.module.call_operation(
            self.current,
            function,
            Operation::TextureLoad,
            &[handle, level, x, y, z, undefined, undefined, undefined],
        )
    }

    /// Stores the four float `values` as the texel at `coordinates` of the
    /// texture `handle`, in the current block.
    fn texture_store(
        &mut self,
        handle: dxil::Value,
        coordinates: [dxil::Value; 3],
        values: &[dxil::Value],
    ) {
        let float = self.out.types.float;
        self.texture_store_of(handle, coordinates, values, float);
    }

    /// Stores the four `values` of type `ty` as the texel at `coordinates`
    /// of the texture `handle`, in the current block.
    fn texture_store_of(
        &mut self,
        handle: dxil::Value,
        coordinates: [dxil::Value; 3],
        values: &[dxil::Value],
        ty: dxil::Type,
    ) {
        let types = self.out.types;
        let int = types.int;
        let function = self.out.module.operation(
            Operation::TextureStore,
            ty,
            types.void,
            &[types.handle, int, int, int, ty, ty, ty, ty, types.byte],
        );
        let mask = self.out.module.i8(ALL_CHANNELS);
        let [x, y, z] = coordinates;
        let mut arguments = vec![handle, x, y, z];
        arguments.extend_from_slice(values);
        arguments.push(mask);
        self.out
            .module
            .call_operation(self.current, function, Operation::TextureStore, &arguments);
    }

    /// The size and levels of level `level` of the texture `handle`, read
    /// in the current block.
    pub(super) fn size_of(&mut self, handle: dxil::Value, level: dxil::Value) -> dxil::Value {
        let types = self.out.types;
        let dimensions = self.out.module.dimensions_type();
        let function = self.out.module.operation(
            Operation::GetDimensions,
            types.int,
            dimensions,
            &[types.handle, types.int],
        );
        self.out.module.call_operation(
            self.current,
            function,
            Operation::GetDimensions,
            &[handle, level],
        )
    }
}
