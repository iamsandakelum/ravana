//! Image instructions: sampling, gathering, loads, stores, atomics and size
//! and level queries, through the console's image and sampler descriptors.
//!
//! Ravana writes every image descriptor (T#) the game's views get, and
//! keeps the PC's view in fields the console leaves unused while metadata
//! compression is off: dword 7 holds the resource heap index of the view's
//! group, and bits 27..25 of dword 6 whether the view is for writing and
//! the class of its format (float, unsigned or signed integer). A group's
//! first view is the PC view of the console view's kind, with one- and
//! two-dimensional views as arrays; a cube's group has an array view of
//! its faces next, for loads. A 64-bit atomic takes the group's view for
//! writing unsigned integers as one 64-bit channel, so that view of a
//! 64-bit image must be two 32-bit unsigned channels.
//!
//! 16-bit data packs two channels to a register, low half first. Results
//! narrow as the texture unit narrows them, floats toward zero as typed
//! buffer loads do and integers clamped; stores widen floats exactly and
//! extend integers by the view's sign.
//!
//! The PC samples only with constant texel offsets: an offset register
//! counts as constant where every lane sampling had it written. Gathers
//! also take offsets made at run time, six bits an axis as on the console.
//!
//! The PC gathers only from a view's first level, so a gather at a level
//! loads its four texels: the level as the sampler's clamps and nearest
//! mip pick it, the footprint where the texture unit's eight bits of
//! sub-texel precision put it, and each texel addressed and bordered as
//! the sampler built from constants says.
//!
//! A sampler descriptor (S#) the program builds from constants becomes a
//! sampler of the program's own, whose heap index the context holds. Other
//! sampler descriptors carry their sampler heap index in bits 29..12 of
//! dword 3, with the comparison form at the next index.

use super::{EXEC_LO, Refusal, Translator};
use crate::dxil::op::Operation;
use crate::dxil::{Binary, Block, Cast, Predicate, Replaced, Value};
use crate::isa::{Instruction, Op, bits, byte};

/// The context dword holding the first static sampler's heap index.
pub(super) const SAMPLER_SLOT: u32 = 36;

/// How many static samplers the context has room for.
const SAMPLER_SLOTS: usize = 28;

/// A view variant of floats.
const FLOAT: u32 = 0;

/// A view variant of unsigned integers.
const UINT: u32 = 1;

/// A view variant of signed integers.
const SINT: u32 = 2;

/// The variant flag of a view for writing.
const WRITABLE: u32 = 4;

/// The sampler address mode repeating the image.
const WRAP: u32 = 0;

/// The sampler address mode mirroring the image at every edge.
const MIRROR: u32 = 1;

/// The sampler address mode clamping to the edge texels.
const CLAMP_EDGE: u32 = 2;

/// The sampler address mode mirroring once, then clamping to the edge.
const MIRROR_ONCE_EDGE: u32 = 3;

/// The sampler address mode giving the border colour beyond the edges.
const CLAMP_BORDER: u32 = 6;

/// The sampler address mode mirroring once, then giving the border colour.
const MIRROR_ONCE_BORDER: u32 = 7;

/// The bits of sub-texel precision the texture unit snaps coordinates to.
const SUBTEXEL_BITS: u32 = 8;

/// The largest snapped coordinate, in 256ths of a texel, a gather at a
/// level keeps: beyond it every address mode gives the same texels.
const FIXED_LIMIT: f32 = 1_073_741_824.0;

/// Every view variant, the first standing for unknown ones.
const ANY: [u32; 6] = [
    FLOAT,
    UINT,
    SINT,
    WRITABLE | FLOAT,
    WRITABLE | UINT,
    WRITABLE | SINT,
];

/// The DXIL kind of a three-dimensional texture.
const TEXTURE_3D: u32 = 4;

/// The DXIL kind of an array of one-dimensional textures.
const TEXTURE_1D_ARRAY: u32 = 6;

/// The DXIL kind of an array of two-dimensional textures.
const TEXTURE_2D_ARRAY: u32 = 7;

/// The DXIL kind of an array of cubes.
const CUBE_ARRAY: u32 = 9;

/// The DXIL kind of a sampler.
const SAMPLER: u32 = 14;

/// The property flag of a view for writing.
const UAV: u32 = 0x1000;

/// Whether the views an ordered section writes are made rasterizer
/// ordered, taken through the tables of the ordered register spaces: this
/// card hangs on ordered views taken from the heap by index. Off, the
/// section's accesses go to plain views, which may leave overlapping
/// pixels out of order.
pub(super) const ORDER_BY_VIEWS: bool = true;

/// The property flag of a comparison sampler.
const COMPARISON: u32 = 0x8000;

/// The dimension of one-dimensional images.
const DIM_1D: u32 = 0;

/// The dimension of two-dimensional images.
const DIM_2D: u32 = 1;

/// The dimension of three-dimensional images.
const DIM_3D: u32 = 2;

/// The dimension of cubes.
const DIM_CUBE: u32 = 3;

/// The dimension of arrays of one-dimensional images.
const DIM_1D_ARRAY: u32 = 4;

/// The dimension of arrays of two-dimensional images.
const DIM_2D_ARRAY: u32 = 5;

/// A sampler a program builds from constants, which Ravana makes for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StaticSampler {
    /// The console sampler descriptor.
    pub words: [u32; 4],
    /// Whether it compares depths.
    pub compare: bool,
}

/// A sampler whose descriptor words were not all known where it was used,
/// as in a loop not closed yet.
#[derive(Debug, Clone, Copy)]
pub(super) struct PendingSampler {
    /// The words of its descriptor.
    words: [Value; 4],
    /// Whether it compares depths.
    compare: bool,
    /// The heap handle call whose index it gives.
    handle: Value,
}

/// An image instruction's fields.
#[derive(Debug, Clone)]
pub(super) struct Fields {
    /// The dimension.
    dimension: u32,
    /// The channels read or written.
    pub(super) dmask: u32,
    /// The instruction's first two dwords, for its flag bits.
    words: [u32; 2],
    /// The first data register.
    pub(super) data: u8,
    /// The first register of the image descriptor.
    pub(super) resource: u8,
    /// The first register of the sampler descriptor.
    sampler: u8,
    /// The address registers, in order.
    pub(super) addresses: Vec<u8>,
}

impl Fields {
    /// The fields of `instruction`.
    fn decode(instruction: &Instruction) -> Self {
        let words = instruction.words;
        let (first, second) = (words[0], words[1]);
        let extra = bits(first, 1, 2) as usize;
        let start = byte(second, 0, 8);
        let addresses = if extra == 0 {
            (0..13_u8).map(|step| start.wrapping_add(step)).collect()
        } else {
            std::iter::once(start)
                .chain(
                    words
                        .iter()
                        .skip(2)
                        .take(extra)
                        .flat_map(|word| word.to_le_bytes()),
                )
                .collect()
        };
        Self {
            dimension: bits(first, 3, 3),
            dmask: bits(first, 8, 4),
            words: [first, second],
            data: byte(second, 8, 8),
            resource: byte(second, 16, 5) * 4,
            sampler: byte(second, 21, 5) * 4,
            addresses,
        }
    }

    /// How many channels it reads or writes.
    fn channels(&self) -> usize {
        self.dmask.count_ones() as usize
    }

    /// Whether coordinates are texel ones rather than normalized.
    const fn unorm(&self) -> bool {
        bits(self.words[0], 12, 1) != 0
    }

    /// Whether atomics give back the old value.
    const fn glc(&self) -> bool {
        bits(self.words[0], 13, 1) != 0
    }

    /// Whether addresses are 16-bit, two to a register.
    pub(super) const fn a16(&self) -> bool {
        bits(self.words[1], 30, 1) != 0
    }

    /// Whether data is 16-bit, two to a register.
    pub(super) const fn d16(&self) -> bool {
        bits(self.words[1], 31, 1) != 0
    }

    /// Whether it takes a 128-bit image descriptor.
    pub(super) const fn r128(&self) -> bool {
        bits(self.words[0], 15, 1) != 0
    }

    /// Whether it asks for a status dword after the data.
    const fn status(&self) -> bool {
        bits(self.words[0], 16, 2) != 0
    }
}

/// What a sampling or gathering instruction's name asks for, as a set of
/// flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Sampling(u8);

impl Sampling {
    /// A gather rather than a sample.
    const GATHER: u8 = 1;
    /// Compares with a depth.
    const COMPARE: u8 = 2;
    /// Takes gradients.
    const GRADIENTS: u8 = 4;
    /// Takes a level.
    const LOD: u8 = 8;
    /// Uses the first level.
    const ZERO_LOD: u8 = 16;
    /// Takes a level bias.
    const BIAS: u8 = 32;
    /// Takes a level clamp.
    const CLAMP: u8 = 64;
    /// Takes texel offsets.
    const OFFSET: u8 = 128;

    /// The parts of opcode `name`, if it samples or gathers in a way
    /// translation knows.
    fn of(name: &str) -> Option<Self> {
        let (gather, rest) = match name.strip_prefix("image_gather4") {
            Some(rest) => (Self::GATHER, rest),
            None => (0, name.strip_prefix("image_sample")?),
        };
        let mut flags = gather;
        for part in rest.split('_').filter(|part| !part.is_empty()) {
            flags |= match part {
                "c" => Self::COMPARE,
                "d" => Self::GRADIENTS,
                "l" => Self::LOD,
                "lz" => Self::ZERO_LOD,
                "b" => Self::BIAS,
                "cl" => Self::CLAMP,
                "o" => Self::OFFSET,
                _ => return None,
            };
        }
        Some(Self(flags))
    }

    /// Whether it has `flag`.
    const fn has(self, flag: u8) -> bool {
        self.0 & flag != 0
    }
}

/// What a gather at a level takes from a sampler built from constants:
/// the address modes across and down, the border colour type, and the
/// levels of detail it clamps to, in 256ths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Gathering {
    /// The address modes across and down.
    modes: [u32; 2],
    /// The border colour type: transparent black, opaque black, opaque
    /// white, or one of a table.
    border: u32,
    /// The least and most level of detail, in 256ths.
    lod_range: [u32; 2],
}

impl Gathering {
    /// What a gather at a level takes from the S# `words`.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for half borders, border colours of a table,
    /// unnormalized or truncated coordinates, and level biases.
    fn of(words: [u32; 4]) -> Result<Self, Refusal> {
        let field = |word: u32, low: u32, width: u32| (word >> low) & ((1 << width) - 1);
        let [first, second, third, fourth] = words;
        let modes = [field(first, 0, 3), field(first, 3, 3)];
        if modes.iter().any(|mode| matches!(mode, 4 | 5)) {
            return Err(Refusal::Feature("gathers at a level with half borders"));
        }
        if field(first, 15, 1) != 0 || field(first, 19, 1) != 0 || field(first, 27, 1) != 0 {
            return Err(Refusal::Feature(
                "gathers at a level of unnormalized or truncated coordinates",
            ));
        }
        if field(third, 0, 14) != 0 {
            return Err(Refusal::Feature("gathers at a level with a level bias"));
        }
        let border = field(fourth, 30, 2);
        let bordered = modes
            .iter()
            .any(|&mode| matches!(mode, CLAMP_BORDER | MIRROR_ONCE_BORDER));
        if border == 3 && bordered {
            return Err(Refusal::Feature(
                "gathers at a level with border colours of a table",
            ));
        }
        let low = field(second, 0, 12);
        let high = if field(third, 26, 2) == 0 {
            low
        } else {
            field(second, 12, 12)
        };
        let preclamped = field(third, 28, 1) != 0;
        if !preclamped && (low % 256 != 0 || high % 256 != 0) {
            return Err(Refusal::Feature(
                "gathers at a level clamped to fractions after rounding",
            ));
        }
        Ok(Self {
            modes,
            border,
            lod_range: [low, high],
        })
    }
}

/// Reads an image instruction's address registers in order.
#[derive(Debug)]
struct Addresses<'f> {
    /// The registers.
    registers: &'f [u8],
    /// The next one to read.
    next: usize,
    /// The half they are read for.
    half: u8,
}

/// The coordinates an image of dimension `dimension` takes, its slice or
/// face included; `None` for multisampled images.
const fn coordinate_count(dimension: u32) -> Option<usize> {
    Some(match dimension {
        DIM_1D => 1,
        DIM_2D | DIM_1D_ARRAY => 2,
        DIM_3D | DIM_CUBE | DIM_2D_ARRAY => 3,
        _ => return None,
    })
}

/// The gradient components per direction of dimension `dimension`.
const fn gradient_count(dimension: u32) -> usize {
    match dimension {
        DIM_1D | DIM_1D_ARRAY => 1,
        DIM_3D => 3,
        _ => 2,
    }
}

/// The DXIL kind a sampling instruction of dimension `dimension` reads.
const fn sampled_kind(dimension: u32) -> u32 {
    match dimension {
        DIM_1D | DIM_1D_ARRAY => TEXTURE_1D_ARRAY,
        DIM_3D => TEXTURE_3D,
        DIM_CUBE => CUBE_ARRAY,
        _ => TEXTURE_2D_ARRAY,
    }
}

/// The DXIL kind a load, store or atomic of dimension `dimension` uses,
/// and how far into its view group the view is: a cube's faces follow the
/// cube unless the view is for writing, which has no cube form.
const fn texel_kind(dimension: u32, variant: u32) -> (u32, u32) {
    match dimension {
        DIM_1D | DIM_1D_ARRAY => (TEXTURE_1D_ARRAY, 0),
        DIM_3D => (TEXTURE_3D, 0),
        DIM_CUBE if variant & WRITABLE == 0 => (TEXTURE_2D_ARRAY, 1),
        _ => (TEXTURE_2D_ARRAY, 0),
    }
}

/// The values of `channels` picked by the channel mask `dmask`, in order.
fn picked(channels: [Value; 4], dmask: u32) -> Vec<Value> {
    channels
        .into_iter()
        .zip(0..)
        .filter(|&(_, channel)| dmask >> channel & 1 != 0)
        .map(|(value, _)| value)
        .collect()
}

impl Translator<'_> {
    /// Lowers an image instruction.
    pub(super) fn lower_image(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Result<(), Refusal> {
        let name = op.name;
        let fields = Fields::decode(instruction);
        if name.starts_with("image_bvh") {
            return self.lower_node_test(&fields, name);
        }
        if fields.status() {
            return Err(Refusal::Feature("image status"));
        }
        if fields.r128() {
            return Err(Refusal::Feature("128-bit image descriptors"));
        }
        if fields.d16()
            && (name.starts_with("image_atomic_")
                || name == "image_get_resinfo"
                || name == "image_get_lod")
        {
            return Err(Refusal::Feature("16-bit image atomics and queries"));
        }
        if coordinate_count(fields.dimension).is_none() {
            return Err(Refusal::Feature("multisampled images"));
        }
        for half in 0..self.halves {
            let exec = self.mask_word(EXEC_LO, half);
            if self.module.int_value(exec) == Some(0) {
                continue;
            }
            let results = match name {
                "image_load" | "image_load_mip" => self.image_load(&fields, name, half)?,
                "image_store" => {
                    self.image_store(&fields, half)?;
                    Vec::new()
                }
                "image_get_resinfo" => self.image_size(&fields, half)?,
                "image_get_lod" => self.image_level(&fields, half)?,
                _ if name.starts_with("image_atomic_") => {
                    self.image_atomic(&fields, name, half)?;
                    Vec::new()
                }
                _ => {
                    let sampling = Sampling::of(name).ok_or(Refusal::Opcode(name))?;
                    self.image_sample(&fields, sampling, half)?
                }
            };
            let results = if fields.d16() {
                self.paired(&results, fields.data, half)
            } else {
                results
            };
            for (offset, value) in (0_u8..).zip(results) {
                self.set_vgpr(fields.data.wrapping_add(offset), half, value);
            }
        }
        Ok(())
    }

    /// The 16-bit `values` two to a register from data register `data` of
    /// `half`, low half first; an odd last one keeps its register's high
    /// half.
    fn paired(&mut self, values: &[Value], data: u8, half: u8) -> Vec<Value> {
        let sixteen = self.int(16);
        let high_mask = self.int(0xFFFF_0000);
        let mut registers = Vec::with_capacity(values.len().div_ceil(2));
        for (step, pair) in (0_u8..).zip(values.chunks(2)) {
            let (low, upper) = match *pair {
                [low, high] => (low, self.binary(Binary::Shl, high, sixteen)),
                [low] => {
                    let old = self.vgpr(data.wrapping_add(step), half);
                    (low, self.binary(Binary::And, old, high_mask))
                }
                _ => continue,
            };
            registers.push(self.binary(Binary::Or, low, upper));
        }
        registers
    }

    /// The 16-bit value a 16-bit image result holds for the 32-bit `value`
    /// a view of variant `variant` gives: float bits rounded toward zero,
    /// integers clamped to 16 bits, signed or not as the view is.
    fn shortened(&mut self, value: Value, variant: u32) -> Value {
        let int = self.types.int;
        let mask = self.int(0xFFFF);
        match variant & 3 {
            UINT => self.call(Operation::UMin, int, int, &[int, int], &[value, mask]),
            SINT => {
                let low = self.int(0xFFFF_8000);
                let high = self.int(0x7FFF);
                let raised = self.call(Operation::IMax, int, int, &[int, int], &[value, low]);
                let clamped = self.call(Operation::IMin, int, int, &[int, int], &[raised, high]);
                self.binary(Binary::And, clamped, mask)
            }
            _ => {
                let float = self.float_of(value);
                self.toward_zero_half(float)
            }
        }
    }

    /// The 32-bit value a view of variant `variant` takes for the 16-bit
    /// `value` a 16-bit store gives: floats widened exactly, integers
    /// extended by the view's sign.
    fn lengthened(&mut self, value: Value, variant: u32) -> Value {
        match variant & 3 {
            UINT => value,
            SINT => {
                let sixteen = self.int(16);
                let raised = self.binary(Binary::Shl, value, sixteen);
                self.binary(Binary::AShr, raised, sixteen)
            }
            _ => {
                let widened = self.widened(value);
                self.float_bits(widened)
            }
        }
    }

    /// The next address register's value.
    fn address(&mut self, addresses: &mut Addresses<'_>) -> Result<Value, Refusal> {
        let register = addresses
            .registers
            .get(addresses.next)
            .copied()
            .ok_or(Refusal::Feature("image addresses beyond their registers"))?;
        addresses.next += 1;
        Ok(self.vgpr(register, addresses.half))
    }

    /// The bits of `count` address values, two 16-bit ones to a register
    /// when `a16`: floats widened to 32 bits when `float`, integers
    /// zero-extended.
    fn packed_addresses(
        &mut self,
        addresses: &mut Addresses<'_>,
        count: usize,
        a16: bool,
        float: bool,
    ) -> Result<Vec<Value>, Refusal> {
        let mut values = Vec::with_capacity(count);
        while values.len() < count {
            let word = self.address(addresses)?;
            if !a16 {
                values.push(word);
                continue;
            }
            values.push(self.half_value(word, false, float));
            if values.len() < count {
                values.push(self.half_value(word, true, float));
            }
        }
        Ok(values)
    }

    /// The 16-bit value in the low or `high` half of `pair` as 32 bits: a
    /// float widened when `float`, else zero-extended.
    fn half_value(&mut self, pair: Value, high: bool, float: bool) -> Value {
        let value = if high {
            let sixteen = self.int(16);
            self.binary(Binary::LShr, pair, sixteen)
        } else {
            pair
        };
        let mask = self.int(0xFFFF);
        let value = self.binary(Binary::And, value, mask);
        if !float {
            return value;
        }
        let types = self.types;
        let widened = self.call(
            Operation::LegacyF16ToF32,
            types.void,
            types.float,
            &[types.int],
            &[value],
        );
        self.float_bits(widened)
    }

    /// The bits of constant `value`, if it is one.
    fn constant_bits(&self, value: Value) -> Option<u32> {
        self.module
            .int_value(value)
            .and_then(|value| u32::try_from(value & 0xFFFF_FFFF).ok())
    }

    /// A handle to heap descriptor `index`, of the sampler heap when
    /// `sampler`, with resource properties `properties`.
    fn heap_handle(&mut self, index: Value, sampler: bool, properties: [u32; 2]) -> Value {
        if ORDER_BY_VIEWS && self.ordering && properties[0] & UAV != 0 {
            return self.ordered_handle(index, false, properties);
        }
        let handle = self.created_handle(index, sampler);
        self.annotated(handle, properties)
    }

    /// The handle to heap descriptor `index`, of the sampler heap when
    /// `sampler`, before its properties are given.
    fn created_handle(&mut self, index: Value, sampler: bool) -> Value {
        let types = self.types;
        let heap = self.module.bool(sampler);
        let uniform = self.module.bool(false);
        self.call(
            Operation::CreateHandleFromHeap,
            types.void,
            types.handle,
            &[types.int, types.bit, types.bit],
            &[index, heap, uniform],
        )
    }

    /// `handle` with resource properties `properties`.
    fn annotated(&mut self, handle: Value, properties: [u32; 2]) -> Value {
        let types = self.types;
        let props = self.module.properties_type();
        let [kind, shape] = properties.map(|value| self.int(value));
        let described = self.module.aggregate(props, &[kind, shape]);
        self.call(
            Operation::AnnotateHandle,
            types.void,
            types.handle,
            &[types.handle, props],
            &[handle, described],
        )
    }

    /// The eight dwords of the image descriptor from scalar register
    /// `register`.
    fn image_descriptor(&mut self, register: u8) -> [Value; 8] {
        let mut words = [self.module.undef(self.types.int); 8];
        for (word, index) in words.iter_mut().zip(0_u8..) {
            *word = self.scalar(register.wrapping_add(index));
        }
        words
    }

    /// The handle of view variant `variant` of DXIL kind `kind`, `step`
    /// views into the group of image descriptor `words`.
    fn view_handle(&mut self, words: &[Value; 8], variant: u32, kind: u32, step: u32) -> Value {
        self.view_handle_of(words, [variant, kind, step], 4)
    }

    /// The handle of view variant `variant` of DXIL kind `kind`, `step`
    /// views into the group of image descriptor `words`, seen as having
    /// `channels` channels.
    fn view_handle_of(
        &mut self,
        words: &[Value; 8],
        [variant, kind, step]: [u32; 3],
        channels: u32,
    ) -> Value {
        let index = if step == 0 {
            words[7]
        } else {
            let step = self.int(step);
            self.binary(Binary::Add, words[7], step)
        };
        if variant & WRITABLE == 0 {
            self.mark_sampled(words[7]);
        }
        let writable = if variant & WRITABLE == 0 { 0 } else { UAV };
        let component = match variant & 3 {
            UINT => 5,
            SINT => 4,
            _ => 9,
        };
        self.heap_handle(index, false, [kind | writable, component | channels << 8])
    }

    /// The handle of the sampler descriptor from scalar register
    /// `register`, in its comparison form when `compare`. One whose words
    /// are not all known yet is looked at again once every loop is closed.
    fn sampler_handle(&mut self, register: u8, compare: bool) -> Result<Value, Refusal> {
        let mut words = [self.module.undef(self.types.int); 4];
        for (word, index) in words.iter_mut().zip(0_u8..) {
            *word = self.scalar(register.wrapping_add(index));
        }
        let kind = if compare {
            COMPARISON | SAMPLER
        } else {
            SAMPLER
        };
        if let [Some(a), Some(b), Some(c), Some(d)] = words.map(|word| self.constant_bits(word)) {
            let slot = self.sampler_slot(StaticSampler {
                words: [a, b, c, d],
                compare,
            })?;
            let index = self.context_dword(SAMPLER_SLOT + slot);
            return Ok(self.heap_handle(index, true, [kind, 0]));
        }
        let twelve = self.int(12);
        let shifted = self.binary(Binary::LShr, words[3], twelve);
        let mask = self.int(0x3_FFFF);
        let index = self.binary(Binary::And, shifted, mask);
        let index = if compare {
            let one = self.int(1);
            self.binary(Binary::Or, index, one)
        } else {
            index
        };
        let handle = self.created_handle(index, true);
        self.pending.push(PendingSampler {
            words,
            compare,
            handle,
        });
        Ok(self.annotated(handle, [kind, 0]))
    }

    /// The context slot of static sampler `sampler`, registered first when
    /// it is new.
    fn sampler_slot(&mut self, sampler: StaticSampler) -> Result<u32, Refusal> {
        let slot = if let Some(slot) = self.samplers.iter().position(|&known| known == sampler) {
            slot
        } else {
            if self.samplers.len() >= SAMPLER_SLOTS {
                return Err(Refusal::Feature(
                    "more static samplers than the context holds",
                ));
            }
            self.samplers.push(sampler);
            self.samplers.len() - 1
        };
        Ok(u32::try_from(slot).unwrap_or(0))
    }

    /// Makes the samplers whose words became constants once every loop was
    /// closed the program's own: their handles take their index from the
    /// context, read in the entry block. `replaced` is what simplifying
    /// the module replaced.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] when the context runs out of sampler slots.
    pub(super) fn settle_samplers(&mut self, replaced: &Replaced) -> Result<(), Refusal> {
        self.block = self.entry;
        for pending in std::mem::take(&mut self.pending) {
            let words = pending
                .words
                .map(|word| self.constant_bits(replaced.get(self.ssa.resolve(word))));
            let [Some(a), Some(b), Some(c), Some(d)] = words else {
                continue;
            };
            let slot = self.sampler_slot(StaticSampler {
                words: [a, b, c, d],
                compare: pending.compare,
            })?;
            let index = self.context_dword(SAMPLER_SLOT + slot);
            self.module.set_argument(pending.handle, 1, index);
        }
        Ok(())
    }

    /// Runs `body` for each of `cases`, variants of the view image
    /// descriptor `words` names, in blocks of their own chosen by the
    /// descriptor, and joins the `count` values each gives; the first case
    /// also stands for variants not listed.
    fn per_variant(
        &mut self,
        words: &[Value; 8],
        cases: &[u32],
        count: usize,
        mut body: impl FnMut(&mut Self, u32) -> Vec<Value>,
    ) -> Vec<Value> {
        let [first, ..] = cases else {
            return Vec::new();
        };
        if cases.len() == 1 {
            return body(self, *first);
        }
        let twenty_five = self.int(25);
        let shifted = self.binary(Binary::LShr, words[6], twenty_five);
        let seven = self.int(7);
        let selector = self.binary(Binary::And, shifted, seven);
        let start = self.block;
        let join = self.module.block();
        let blocks: Vec<Block> = cases.iter().map(|_| self.module.block()).collect();
        let labels: Vec<(Value, Block)> = cases
            .iter()
            .zip(&blocks)
            .skip(1)
            .map(|(&case, &block)| (self.int(case), block))
            .collect();
        let default = blocks.first().copied().unwrap_or(join);
        self.module.switch(start, selector, default, &labels);
        let mut arms = Vec::with_capacity(cases.len());
        for (&case, &block) in cases.iter().zip(&blocks) {
            self.ssa.connect(start, block);
            self.ssa.seal(&mut self.module, block);
            self.block = block;
            let values = body(self, case);
            let end = self.block;
            self.module.jump(end, join);
            self.ssa.connect(end, join);
            arms.push((end, values));
        }
        self.ssa.seal(&mut self.module, join);
        self.block = join;
        let int = self.types.int;
        let zero = self.int(0);
        (0..count)
            .map(|index| {
                let phi = self.module.phi(join, int);
                for (end, values) in &arms {
                    let value = values.get(index).copied().unwrap_or(zero);
                    self.module.incoming(phi, value, *end);
                }
                phi
            })
            .collect()
    }

    /// The float negation of `value`.
    fn negated(&mut self, value: Value) -> Value {
        let negative_zero = self.module.f32(0x8000_0000);
        self.binary(Binary::FSub, negative_zero, value)
    }

    /// The one of `options` that cube face `side` picks, the last for
    /// faces beyond five.
    fn by_face(&mut self, side: Value, options: [Value; 6]) -> Value {
        let mut value = options[5];
        for (face, &option) in (0_u32..5).zip(options.iter()).rev() {
            let face = self.int(face);
            let here = self.compare(Predicate::Eq, side, face);
            value = self.select(here, option, value);
        }
        value
    }

    /// The direction, the cube index and the face of cube coordinates `s`
    /// and `t` (each 1 to 2, as `v_cubesc` and `v_cubetc` make them) and
    /// `face` (eight to a cube): what `v_cubeid` and its kin undo.
    fn cube_direction(
        &mut self,
        face_s: Value,
        face_t: Value,
        face: Value,
    ) -> ([Value; 3], Value, Value) {
        let types = self.types;
        let two = self.module.f32(2.0_f32.to_bits());
        let three = self.module.f32(3.0_f32.to_bits());
        let one = self.module.f32(1.0_f32.to_bits());
        let minus_one = self.module.f32((-1.0_f32).to_bits());
        let centred = |translator: &mut Self, value: Value| {
            let doubled = translator.binary(Binary::FMul, value, two);
            translator.binary(Binary::FSub, doubled, three)
        };
        let across = centred(self, face_s);
        let down = centred(self, face_t);
        let (minus_across, minus_down) = (self.negated(across), self.negated(down));
        let index = self.cast(Cast::FpToUi, face, types.int);
        let three_bits = self.int(3);
        let cube = self.binary(Binary::LShr, index, three_bits);
        let seven = self.int(7);
        let side = self.binary(Binary::And, index, seven);
        let along_x = self.by_face(side, [one, minus_one, across, across, across, minus_across]);
        let along_y = self.by_face(
            side,
            [
                minus_down, minus_down, one, minus_one, minus_down, minus_down,
            ],
        );
        let along_z = self.by_face(
            side,
            [minus_across, across, down, minus_down, one, minus_one],
        );
        let cube = self.cast(Cast::UiToFp, cube, types.float);
        ([along_x, along_y, along_z], cube, side)
    }

    /// The gradient of a cube direction on face `side` whose face
    /// coordinates change by `ds` and `dt`.
    fn cube_gradient(&mut self, side: Value, ds: Value, dt: Value) -> [Value; 3] {
        let two = self.module.f32(2.0_f32.to_bits());
        let zero = self.module.f32(0);
        let a = self.binary(Binary::FMul, ds, two);
        let b = self.binary(Binary::FMul, dt, two);
        let (minus_a, minus_b) = (self.negated(a), self.negated(b));
        [
            self.by_face(side, [zero, zero, a, a, a, minus_a]),
            self.by_face(side, [minus_b, minus_b, zero, zero, minus_b, minus_b]),
            self.by_face(side, [minus_a, a, b, minus_b, zero, zero]),
        ]
    }

    /// The texel offsets in offset dword `offset` of `half` for `count`
    /// axes, as DXIL takes them: constants from -8 to 7, undefined beyond.
    /// The dword is the constant its active lanes hold; a `gather` also
    /// takes six-bit offsets made at run time, as the console does.
    fn offsets(
        &mut self,
        offset: Option<Value>,
        count: usize,
        half: u8,
        gather: bool,
    ) -> Result<[Value; 3], Refusal> {
        let undef = self.module.undef(self.types.int);
        let mut slots = [undef; 3];
        let Some(offset) = offset else {
            return Ok(slots);
        };
        let Some(word) = self.active_constant(offset, half) else {
            if !gather {
                return Err(Refusal::Feature("image offsets made at run time"));
            }
            let twenty_six = self.int(26);
            for (slot, axis) in slots.iter_mut().zip(0_u32..).take(count) {
                let raise = self.int(26 - 8 * axis);
                let raised = self.binary(Binary::Shl, offset, raise);
                *slot = self.binary(Binary::AShr, raised, twenty_six);
            }
            return Ok(slots);
        };
        for (slot, axis) in slots.iter_mut().zip(0_u32..).take(count) {
            let field = (word >> (8 * axis)) & 0x3F;
            let value = (field << 26).cast_signed() >> 26;
            if !(-8..=7).contains(&value) {
                return Err(Refusal::Feature("image offsets beyond -8 to 7"));
            }
            *slot = self.int(value.cast_unsigned());
        }
        Ok(slots)
    }

    /// The PC coordinates of sampling coordinate bits `values` of
    /// dimension `dimension`: four floats, undefined where unused; how many
    /// axes take offsets; and for cubes, the face.
    fn sampled_coordinates(
        &mut self,
        dimension: u32,
        values: &[Value],
    ) -> Result<([Value; 4], usize, Option<Value>), Refusal> {
        let float = self.types.float;
        let undef = self.module.undef(float);
        let zero = self.module.f32(0);
        let floats: Vec<Value> = values.iter().map(|&value| self.float_of(value)).collect();
        Ok(match (dimension, floats.as_slice()) {
            (DIM_1D, &[s, ..]) => ([s, zero, undef, undef], 1, None),
            (DIM_1D_ARRAY, &[s, slice, ..]) => ([s, slice, undef, undef], 1, None),
            (DIM_2D, &[s, t, ..]) => ([s, t, zero, undef], 2, None),
            (DIM_2D_ARRAY, &[s, t, slice, ..]) => ([s, t, slice, undef], 2, None),
            (DIM_3D, &[s, t, r, ..]) => ([s, t, r, undef], 3, None),
            (DIM_CUBE, &[face_s, face_t, face, ..]) => {
                let ([along_x, along_y, along_z], cube, side) =
                    self.cube_direction(face_s, face_t, face);
                ([along_x, along_y, along_z, cube], 0, Some(side))
            }
            _ => return Err(Refusal::Feature("multisampled images")),
        })
    }

    /// The PC gradients of console gradient bits `values`, horizontal then
    /// vertical, for dimension `dimension` on cube face `side`.
    fn sampled_gradients(
        &mut self,
        dimension: u32,
        values: &[Value],
        side: Option<Value>,
    ) -> [[Value; 3]; 2] {
        let undef = self.module.undef(self.types.float);
        let floats: Vec<Value> = values.iter().map(|&value| self.float_of(value)).collect();
        let per = gradient_count(dimension);
        let mut gradients = [[undef; 3]; 2];
        for (gradient, direction) in gradients.iter_mut().zip(floats.chunks(per)) {
            if let (Some(side), &[ds, dt]) = (side, direction) {
                *gradient = self.cube_gradient(side, ds, dt);
            } else {
                for (slot, &value) in gradient.iter_mut().zip(direction) {
                    *slot = value;
                }
            }
        }
        gradients
    }

    /// The four channels of a sampling result `result`, as bits.
    fn result_bits(&mut self, result: Value, float: bool) -> [Value; 4] {
        let mut channels = [result; 4];
        for (channel, field) in channels.iter_mut().zip(0_u32..) {
            let value = self.module.extract(self.block, result, field);
            *channel = if float { self.float_bits(value) } else { value };
        }
        channels
    }

    /// One half's sample or gather; the data dwords.
    fn image_sample(
        &mut self,
        fields: &Fields,
        sampling: Sampling,
        half: u8,
    ) -> Result<Vec<Value>, Refusal> {
        if fields.unorm() {
            return Err(Refusal::Feature("unnormalized image coordinates"));
        }
        if sampling.has(Sampling::GRADIENTS) && fields.a16() {
            return Err(Refusal::Feature("16-bit image gradients"));
        }
        if sampling.has(Sampling::OFFSET) && fields.dimension == DIM_CUBE {
            return Err(Refusal::Feature("cube offsets"));
        }
        let mut addresses = Addresses {
            registers: &fields.addresses,
            next: 0,
            half,
        };
        let offset = if sampling.has(Sampling::OFFSET) {
            Some(self.address(&mut addresses)?)
        } else {
            None
        };
        let bias = if sampling.has(Sampling::BIAS) {
            let word = self.address(&mut addresses)?;
            Some(if fields.a16() {
                self.half_value(word, false, true)
            } else {
                word
            })
        } else {
            None
        };
        let compare = if sampling.has(Sampling::COMPARE) {
            Some(self.address(&mut addresses)?)
        } else {
            None
        };
        let gradient_words = if sampling.has(Sampling::GRADIENTS) {
            2 * gradient_count(fields.dimension)
        } else {
            0
        };
        let gradient_values = (0..gradient_words)
            .map(|_| self.address(&mut addresses))
            .collect::<Result<Vec<_>, _>>()?;
        let count = coordinate_count(fields.dimension).unwrap_or(0);
        let extra = usize::from(sampling.has(Sampling::LOD) || sampling.has(Sampling::CLAMP));
        let values = self.packed_addresses(&mut addresses, count + extra, fields.a16(), true)?;
        let (coordinates, level) = values.split_at(count);
        let (coordinates, offset_axes, side) =
            self.sampled_coordinates(fields.dimension, coordinates)?;
        let gather = sampling.has(Sampling::GATHER);
        let level = level.first().map(|&bits| self.float_of(bits));
        let words = self.image_descriptor(fields.resource);
        if let (true, Some(level)) = (gather && sampling.has(Sampling::LOD), level) {
            return self.image_gather_level(fields, sampling, &words, coordinates, offset, level);
        }
        let offsets = self.offsets(offset, offset_axes, half, gather)?;
        if gather {
            return self.image_gather(fields, sampling, &words, coordinates, offsets);
        }
        let sampler = self.sampler_handle(fields.sampler, sampling.has(Sampling::COMPARE))?;
        let gradients = self.sampled_gradients(fields.dimension, &gradient_values, side);
        let bias = bias.map(|bits| self.float_of(bits));
        let compare = compare.map(|bits| self.float_of(bits));
        let kind = sampled_kind(fields.dimension);
        let handle = self.view_handle(&words, FLOAT, kind, 0);
        let result = self.sample_call(
            sampling,
            [handle, sampler],
            coordinates,
            offsets,
            gradients,
            [bias, compare, level],
        )?;
        let channels = self.result_bits(result, true);
        Ok(self.sized(picked(channels, fields.dmask), FLOAT, fields.d16()))
    }

    /// `values` from a view of variant `variant` as an instruction returns
    /// them: as they are, or as 16-bit values when `d16`.
    fn sized(&mut self, values: Vec<Value>, variant: u32, d16: bool) -> Vec<Value> {
        if !d16 {
            return values;
        }
        values
            .into_iter()
            .map(|value| self.shortened(value, variant))
            .collect()
    }

    /// The DXIL sample call `sampling` makes on view `handles[0]` with
    /// sampler `handles[1]`; `scalars` holds the bias, the depth compared
    /// and the level or clamp, each as given.
    fn sample_call(
        &mut self,
        sampling: Sampling,
        handles: [Value; 2],
        coordinates: [Value; 4],
        offsets: [Value; 3],
        gradients: [[Value; 3]; 2],
        scalars: [Option<Value>; 3],
    ) -> Result<Value, Refusal> {
        let types = self.types;
        let undef = self.module.undef(types.float);
        let [bias, compare, level] = scalars;
        let clamp = if sampling.has(Sampling::CLAMP) {
            level.unwrap_or(undef)
        } else {
            undef
        };
        let mut arguments = vec![handles[0], handles[1]];
        arguments.extend(coordinates);
        arguments.extend(offsets);
        let operation = match (
            sampling.has(Sampling::COMPARE),
            sampling.has(Sampling::GRADIENTS),
            sampling.has(Sampling::LOD),
            sampling.has(Sampling::ZERO_LOD),
            sampling.has(Sampling::BIAS),
        ) {
            (false, false, false, false, false) => {
                arguments.push(clamp);
                Operation::Sample
            }
            (true, false, false, false, false) => {
                arguments.extend([compare.unwrap_or(undef), clamp]);
                Operation::SampleCmp
            }
            (false, false, false, false, true) => {
                arguments.extend([bias.unwrap_or(undef), clamp]);
                Operation::SampleBias
            }
            (false, false, true, false, false) => {
                arguments.push(level.unwrap_or(undef));
                Operation::SampleLevel
            }
            (false, false, false, true, false) => {
                let zero = self.module.f32(0);
                arguments.push(zero);
                Operation::SampleLevel
            }
            (true, false, false, true, false) => {
                arguments.push(compare.unwrap_or(undef));
                Operation::SampleCmpLevelZero
            }
            (false, true, false, false, false) => {
                arguments.extend(gradients.into_iter().flatten());
                arguments.push(clamp);
                Operation::SampleGrad
            }
            _ => return Err(Refusal::Feature("this kind of sampling")),
        };
        let result = self.module.result_type(types.float);
        let mut parameters = vec![types.handle, types.handle];
        parameters.extend([types.float; 4]);
        parameters.extend([types.int; 3]);
        parameters.extend(std::iter::repeat_n(
            types.float,
            arguments.len() - parameters.len(),
        ));
        Ok(self.call(operation, types.float, result, &parameters, &arguments))
    }

    /// Refuses gathers translation does not take: of several channels or
    /// of one- and three-dimensional images.
    ///
    /// # Errors
    ///
    /// Returns the [`Refusal`].
    fn gather_checked(fields: &Fields) -> Result<(), Refusal> {
        if fields.dmask.count_ones() != 1 {
            return Err(Refusal::Feature("gathers of several channels"));
        }
        if matches!(fields.dimension, DIM_1D | DIM_1D_ARRAY | DIM_3D) {
            return Err(Refusal::Feature(
                "gathers of one- and three-dimensional images",
            ));
        }
        Ok(())
    }

    /// One half's gather of four texels at level zero, of the channel the
    /// channel mask names; the four data dwords.
    fn image_gather(
        &mut self,
        fields: &Fields,
        sampling: Sampling,
        words: &[Value; 8],
        coordinates: [Value; 4],
        offsets: [Value; 3],
    ) -> Result<Vec<Value>, Refusal> {
        if sampling.has(Sampling::COMPARE)
            || sampling.has(Sampling::BIAS)
            || sampling.has(Sampling::CLAMP)
            || !sampling.has(Sampling::ZERO_LOD)
        {
            return Err(Refusal::Feature("gathers other than at a given level"));
        }
        Self::gather_checked(fields)?;
        let channel = self.int(fields.dmask.trailing_zeros());
        let sampler = self.sampler_handle(fields.sampler, false)?;
        let kind = sampled_kind(fields.dimension);
        let types = self.types;
        let [first_offset, second_offset, _] = offsets;
        let d16 = fields.d16();
        Ok(
            self.per_variant(words, &[FLOAT, UINT, SINT], 4, |translator, variant| {
                let handle = translator.view_handle(words, variant, kind, 0);
                let float = variant & 3 == FLOAT;
                let overload = if float { types.float } else { types.int };
                let result = translator.module.result_type(overload);
                let mut arguments = vec![handle, sampler];
                arguments.extend(coordinates);
                arguments.extend([first_offset, second_offset, channel]);
                let mut parameters = vec![types.handle, types.handle];
                parameters.extend([types.float; 4]);
                parameters.extend([types.int; 3]);
                let gathered = translator.call(
                    Operation::TextureGather,
                    overload,
                    result,
                    &parameters,
                    &arguments,
                );
                let texels = translator.result_bits(gathered, float).to_vec();
                translator.sized(texels, variant, d16)
            }),
        )
    }

    /// One half's gather of four texels at the level `lod` picks, loaded,
    /// moved by the six-bit texel offsets of `offset`: the four data
    /// dwords.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for gathers comparing or of arrays and cubes,
    /// and for samplers made at run time or with fields not translated.
    fn image_gather_level(
        &mut self,
        fields: &Fields,
        sampling: Sampling,
        words: &[Value; 8],
        coordinates: [Value; 4],
        offset: Option<Value>,
        lod: Value,
    ) -> Result<Vec<Value>, Refusal> {
        if sampling.has(Sampling::COMPARE) {
            return Err(Refusal::Feature("gathers comparing at a level"));
        }
        Self::gather_checked(fields)?;
        if fields.dimension != DIM_2D {
            return Err(Refusal::Feature("gathers at a level of arrays and cubes"));
        }
        let mut sampler = [0; 4];
        for (word, index) in sampler.iter_mut().zip(0_u8..) {
            let value = self.scalar(fields.sampler.wrapping_add(index));
            *word = self.constant_bits(value).ok_or(Refusal::Feature(
                "gathers at a level with samplers made at run time",
            ))?;
        }
        let gathering = Gathering::of(sampler)?;
        let level = self.gather_level(lod, gathering.lod_range);
        let channel = fields.dmask.trailing_zeros();
        let [u, v, ..] = coordinates;
        let [across, down] = [0, 1].map(|axis| match offset {
            Some(word) => {
                let raise = self.int(26 - 8 * axis);
                let raised = self.binary(Binary::Shl, word, raise);
                let twenty_six = self.int(26);
                self.binary(Binary::AShr, raised, twenty_six)
            }
            None => self.int(0),
        });
        let d16 = fields.d16();
        Ok(
            self.per_variant(words, &[FLOAT, UINT, SINT], 4, |translator, variant| {
                let handle = translator.view_handle(words, variant, TEXTURE_2D_ARRAY, 0);
                let (level, [width, height]) = translator.level_size(handle, level);
                let columns = translator.footprint(u, width, across);
                let rows = translator.footprint(v, height, down);
                let columns =
                    columns.map(|column| translator.addressed(gathering.modes[0], column, width));
                let rows = rows.map(|row| translator.addressed(gathering.modes[1], row, height));
                let border = translator.border(gathering.border, channel, variant);
                let texels = [(0, 1), (1, 1), (1, 0), (0, 0)].map(|(column, row)| {
                    translator.gathered_texel(
                        handle,
                        [level, border],
                        [columns[column], rows[row]],
                        variant,
                        channel,
                    )
                });
                translator.sized(texels.to_vec(), variant, d16)
            }),
        )
    }

    /// The level a gather at level of detail `lod` reads, the PC view's
    /// first being 0: the nearest to `lod` clamped to `range`, in 256ths.
    fn gather_level(&mut self, lod: Value, [low, high]: [u32; 2]) -> Value {
        let float = self.types.float;
        let fixed = |value: u32| f32::from(u16::try_from(value).unwrap_or(u16::MAX)) / 256.0;
        let low = self.module.f32(fixed(low).to_bits());
        let high = self.module.f32(fixed(high).to_bits());
        let raised = self.call(Operation::FMax, float, float, &[float, float], &[lod, low]);
        let clamped = self.call(
            Operation::FMin,
            float,
            float,
            &[float, float],
            &[raised, high],
        );
        let half = self.module.f32(0.5_f32.to_bits());
        let lifted = self.binary(Binary::FAdd, clamped, half);
        let ceiling = self.call(Operation::RoundPi, float, float, &[float], &[lifted]);
        let int = self.types.int;
        let whole = self.cast(Cast::FpToSi, ceiling, int);
        let one = self.int(1);
        self.binary(Binary::Sub, whole, one)
    }

    /// Level `level` of the view `handle` clamped to its levels, and the
    /// level's width and height.
    fn level_size(&mut self, handle: Value, level: Value) -> (Value, [Value; 2]) {
        let types = self.types;
        let dimensions = self.module.dimensions_type();
        let zero = self.int(0);
        let first = self.call(
            Operation::GetDimensions,
            types.void,
            dimensions,
            &[types.handle, types.int],
            &[handle, zero],
        );
        let levels = self.module.extract(self.block, first, 3);
        let one = self.int(1);
        let last = self.binary(Binary::Sub, levels, one);
        let below = self.int_operation(Operation::IMin, level, last);
        let level = self.int_operation(Operation::IMax, below, zero);
        let size = self.call(
            Operation::GetDimensions,
            types.void,
            dimensions,
            &[types.handle, types.int],
            &[handle, level],
        );
        let width = self.module.extract(self.block, size, 0);
        let height = self.module.extract(self.block, size, 1);
        (level, [width, height])
    }

    /// The two texel coordinates a gather's footprint spans along one axis
    /// of `size` texels, at normalized coordinate `coordinate` moved by
    /// `offset` texels: the texel below `coordinate · size - 0.5`, snapped
    /// to [`SUBTEXEL_BITS`] bits of fraction, and the one after it.
    fn footprint(&mut self, coordinate: Value, size: Value, offset: Value) -> [Value; 2] {
        let types = self.types;
        let size = self.cast(Cast::UiToFp, size, types.float);
        let scaled = self.binary(Binary::FMul, coordinate, size);
        let half = self.module.f32(0.5_f32.to_bits());
        let shifted = self.binary(Binary::FSub, scaled, half);
        let steps = self.module.f32(256.0_f32.to_bits());
        let fixed = self.binary(Binary::FMul, shifted, steps);
        let low = self.module.f32((-FIXED_LIMIT).to_bits());
        let high = self.module.f32(FIXED_LIMIT.to_bits());
        let float = types.float;
        let raised = self.call(
            Operation::FMax,
            float,
            float,
            &[float, float],
            &[fixed, low],
        );
        let clamped = self.call(
            Operation::FMin,
            float,
            float,
            &[float, float],
            &[raised, high],
        );
        let rounded = self.call(Operation::RoundNe, float, float, &[float], &[clamped]);
        let whole = self.cast(Cast::FpToSi, rounded, types.int);
        let bits = self.int(SUBTEXEL_BITS);
        let texel = self.binary(Binary::AShr, whole, bits);
        let first = self.binary(Binary::Add, texel, offset);
        let one = self.int(1);
        let second = self.binary(Binary::Add, first, one);
        [first, second]
    }

    /// Texel coordinate `coordinate` of an axis of `size` texels as address
    /// mode `mode` places it, and whether it lies inside the image where
    /// the mode gives the border colour beyond.
    fn addressed(&mut self, mode: u32, coordinate: Value, size: Value) -> (Value, Option<Value>) {
        let zero = self.int(0);
        let one = self.int(1);
        let below = self.compare(Predicate::SLt, coordinate, zero);
        let all = self.int(u32::MAX);
        let flipped = self.binary(Binary::Xor, coordinate, all);
        let mirrored_once = self.select(below, flipped, coordinate);
        let last = self.binary(Binary::Sub, size, one);
        let positive = self.int_operation(Operation::IMax, size, one);
        match mode {
            WRAP => {
                let rest = self.binary(Binary::SRem, coordinate, positive);
                let negative = self.compare(Predicate::SLt, rest, zero);
                let lifted = self.binary(Binary::Add, rest, positive);
                (self.select(negative, lifted, rest), None)
            }
            MIRROR => {
                let period = self.binary(Binary::Shl, positive, one);
                let rest = self.binary(Binary::SRem, coordinate, period);
                let negative = self.compare(Predicate::SLt, rest, zero);
                let lifted = self.binary(Binary::Add, rest, period);
                let place = self.select(negative, lifted, rest);
                let back = self.binary(Binary::Sub, period, one);
                let mirrored = self.binary(Binary::Sub, back, place);
                let beyond = self.compare(Predicate::SGe, place, positive);
                (self.select(beyond, mirrored, place), None)
            }
            CLAMP_EDGE | MIRROR_ONCE_EDGE => {
                let start = if mode == CLAMP_EDGE {
                    coordinate
                } else {
                    mirrored_once
                };
                let below = self.int_operation(Operation::IMin, start, last);
                (self.int_operation(Operation::IMax, below, zero), None)
            }
            _ => {
                let start = if mode == CLAMP_BORDER {
                    coordinate
                } else {
                    mirrored_once
                };
                let inside = self.compare(Predicate::ULt, start, size);
                (start, Some(inside))
            }
        }
    }

    /// Channel `channel` of the border colour of type `border` as view
    /// variant `variant` returns it: transparent black, opaque black or
    /// opaque white.
    fn border(&mut self, border: u32, channel: u32, variant: u32) -> Value {
        let lit = match border {
            1 => channel == 3,
            2 => true,
            _ => false,
        };
        let one = if variant & 3 == FLOAT {
            1.0_f32.to_bits()
        } else {
            1
        };
        self.int(if lit { one } else { 0 })
    }

    /// The bits of channel `channel` of the texel at `place` of level
    /// `level` of the view `handle` of variant `variant`, or `border` where
    /// either coordinate lies beyond a bordered edge.
    fn gathered_texel(
        &mut self,
        handle: Value,
        [level, border]: [Value; 2],
        place: [(Value, Option<Value>); 2],
        variant: u32,
        channel: u32,
    ) -> Value {
        let types = self.types;
        let float = variant & 3 == FLOAT;
        let overload = if float { types.float } else { types.int };
        let result = self.module.result_type(overload);
        let undef = self.module.undef(types.int);
        let zero = self.int(0);
        let [(x, inside_x), (y, inside_y)] = place;
        let loaded = self.call(
            Operation::TextureLoad,
            overload,
            result,
            &[
                types.handle,
                types.int,
                types.int,
                types.int,
                types.int,
                types.int,
                types.int,
                types.int,
            ],
            &[handle, level, x, y, zero, undef, undef, undef],
        );
        let channels = self.result_bits(loaded, float);
        let value = channels[channel as usize];
        let inside = match (inside_x, inside_y) {
            (Some(a), Some(b)) => Some(self.binary(Binary::And, a, b)),
            (Some(one), None) | (None, Some(one)) => Some(one),
            (None, None) => None,
        };
        inside.map_or(value, |inside| self.select(inside, value, border))
    }

    /// One half's level query: the clamped and unclamped levels a sample
    /// would use, as the channel mask picks them.
    fn image_level(&mut self, fields: &Fields, half: u8) -> Result<Vec<Value>, Refusal> {
        if fields.unorm() {
            return Err(Refusal::Feature("unnormalized image coordinates"));
        }
        let mut addresses = Addresses {
            registers: &fields.addresses,
            next: 0,
            half,
        };
        let count = coordinate_count(fields.dimension).unwrap_or(0);
        let values = self.packed_addresses(&mut addresses, count, fields.a16(), true)?;
        let (coordinates, _, _) = self.sampled_coordinates(fields.dimension, &values)?;
        let types = self.types;
        let undef = self.module.undef(types.float);
        let [c0, c1, c2, _] = coordinates;
        let axes = match fields.dimension {
            DIM_1D | DIM_1D_ARRAY => [c0, undef, undef],
            DIM_2D | DIM_2D_ARRAY => [c0, c1, undef],
            _ => [c0, c1, c2],
        };
        let words = self.image_descriptor(fields.resource);
        let sampler = self.sampler_handle(fields.sampler, false)?;
        let handle = self.view_handle(&words, FLOAT, sampled_kind(fields.dimension), 0);
        let zero = self.int(0);
        let mut channels = [zero; 4];
        for (channel, clamped) in channels.iter_mut().zip([true, false]) {
            let flag = self.module.bool(clamped);
            let level = self.call(
                Operation::CalculateLod,
                types.float,
                types.float,
                &[
                    types.handle,
                    types.handle,
                    types.float,
                    types.float,
                    types.float,
                    types.bit,
                ],
                &[handle, sampler, axes[0], axes[1], axes[2], flag],
            );
            *channel = self.float_bits(level);
        }
        Ok(picked(channels, fields.dmask))
    }

    /// The PC texel coordinates of integer coordinates `values` of
    /// dimension `dimension`: three, undefined where unused.
    fn texel_coordinates(&mut self, dimension: u32, values: &[Value]) -> [Value; 3] {
        let undef = self.module.undef(self.types.int);
        let zero = self.int(0);
        match (dimension, values) {
            (DIM_1D, &[x, ..]) => [x, zero, undef],
            (DIM_1D_ARRAY, &[x, slice, ..]) => [x, slice, undef],
            (DIM_2D, &[x, y, ..]) => [x, y, zero],
            (_, &[x, y, z, ..]) => [x, y, z],
            _ => [undef; 3],
        }
    }

    /// One half's texel coordinates and, for `image_load_mip`, level.
    fn texel_address(
        &mut self,
        fields: &Fields,
        level: bool,
        half: u8,
    ) -> Result<([Value; 3], Option<Value>), Refusal> {
        let mut addresses = Addresses {
            registers: &fields.addresses,
            next: 0,
            half,
        };
        let count = coordinate_count(fields.dimension).unwrap_or(0);
        let values = self.packed_addresses(
            &mut addresses,
            count + usize::from(level),
            fields.a16(),
            false,
        )?;
        let (coordinates, level) = values.split_at(count);
        let coordinates = self.texel_coordinates(fields.dimension, coordinates);
        Ok((coordinates, level.first().copied()))
    }

    /// One half's image load; the data dwords.
    fn image_load(&mut self, fields: &Fields, name: &str, half: u8) -> Result<Vec<Value>, Refusal> {
        let (coordinates, level) = self.texel_address(fields, name == "image_load_mip", half)?;
        let words = self.image_descriptor(fields.resource);
        let types = self.types;
        let undef = self.module.undef(types.int);
        let zero = self.int(0);
        let dmask = fields.dmask;
        let dimension = fields.dimension;
        let d16 = fields.d16();
        Ok(
            self.per_variant(&words, &ANY, fields.channels(), |translator, variant| {
                let (kind, step) = texel_kind(dimension, variant);
                let handle = translator.view_handle(&words, variant, kind, step);
                let float = variant & 3 == FLOAT;
                let overload = if float { types.float } else { types.int };
                let result = translator.module.result_type(overload);
                let level = if variant & WRITABLE == 0 {
                    level.unwrap_or(zero)
                } else {
                    undef
                };
                let [c0, c1, c2] = coordinates;
                let loaded = translator.call(
                    Operation::TextureLoad,
                    overload,
                    result,
                    &[
                        types.handle,
                        types.int,
                        types.int,
                        types.int,
                        types.int,
                        types.int,
                        types.int,
                        types.int,
                    ],
                    &[handle, level, c0, c1, c2, undef, undef, undef],
                );
                let channels = translator.result_bits(loaded, float);
                translator.sized(picked(channels, dmask), variant, d16)
            }),
        )
    }

    /// One half's image store of four channels.
    fn image_store(&mut self, fields: &Fields, half: u8) -> Result<(), Refusal> {
        if fields.dmask != 0xF {
            return Err(Refusal::Feature("image stores of some channels"));
        }
        let (coordinates, _) = self.texel_address(fields, false, half)?;
        let d16 = fields.d16();
        let values: Vec<Value> = (0_u8..4)
            .map(|channel| {
                if d16 {
                    let register = self.vgpr(fields.data.wrapping_add(channel / 2), half);
                    self.word(register, channel % 2 == 1)
                } else {
                    self.vgpr(fields.data.wrapping_add(channel), half)
                }
            })
            .collect();
        let words = self.image_descriptor(fields.resource);
        let types = self.types;
        let dimension = fields.dimension;
        let mask = self.module.i8(0xF);
        let active = self.active(half);
        self.guarded(active, |translator| {
            let cases = [WRITABLE | FLOAT, WRITABLE | UINT, WRITABLE | SINT];
            translator.per_variant(&words, &cases, 0, |translator, variant| {
                let (kind, step) = texel_kind(dimension, variant);
                let handle = translator.view_handle(&words, variant, kind, step);
                let float = variant & 3 == FLOAT;
                let overload = if float { types.float } else { types.int };
                let mut arguments = vec![handle];
                arguments.extend(coordinates);
                for &value in &values {
                    let value = if d16 {
                        translator.lengthened(value, variant)
                    } else {
                        value
                    };
                    arguments.push(if float {
                        let value = translator.finite_bits(value);
                        translator.float_of(value)
                    } else {
                        value
                    });
                }
                arguments.push(mask);
                translator.call(
                    Operation::TextureStore,
                    overload,
                    types.void,
                    &[
                        types.handle,
                        types.int,
                        types.int,
                        types.int,
                        overload,
                        overload,
                        overload,
                        overload,
                        types.byte,
                    ],
                    &arguments,
                );
                Vec::new()
            });
        });
        Ok(())
    }

    /// One half's image atomic on 32-bit values, or on 64-bit ones when the
    /// channel mask takes two dwords a value, giving the old value back
    /// when asked. A 64-bit one goes through the group's view of unsigned
    /// integers, two 32-bit channels seen as one 64-bit one.
    fn image_atomic(
        &mut self,
        fields: &Fields,
        name: &'static str,
        half: u8,
    ) -> Result<(), Refusal> {
        let operation = name.trim_start_matches("image_atomic_");
        let code = match operation {
            "add" | "sub" => Some(0),
            "and" => Some(1),
            "or" => Some(2),
            "xor" => Some(3),
            "smin" => Some(4),
            "smax" => Some(5),
            "umin" => Some(6),
            "umax" => Some(7),
            "swap" => Some(8),
            "cmpswap" => None,
            _ => return Err(Refusal::Opcode(name)),
        };
        let wide = match (code.is_some(), fields.dmask) {
            (true, 0x1) | (false, 0x3) => false,
            (true, 0x3) | (false, 0xF) => true,
            _ => return Err(Refusal::Feature("image atomics of other channel masks")),
        };
        let (coordinates, _) = self.texel_address(fields, false, half)?;
        let value = self.atomic_operand(fields.data, half, wide);
        let value = if operation == "sub" {
            let zero = if wide { self.long(0) } else { self.int(0) };
            self.binary(Binary::Sub, zero, value)
        } else {
            value
        };
        let compare = if code.is_none() {
            let width = if wide { 2 } else { 1 };
            Some(self.atomic_operand(fields.data.wrapping_add(width), half, wide))
        } else {
            None
        };
        let words = self.image_descriptor(fields.resource);
        let types = self.types;
        let ty = if wide { types.long } else { types.int };
        let dimension = fields.dimension;
        let active = self.active(half);
        let old = self.guarded_value(active, ty, |translator| {
            let cases: &[u32] = if wide {
                &[WRITABLE | UINT]
            } else {
                &[WRITABLE | UINT, WRITABLE | SINT]
            };
            let values = translator.per_variant(&words, cases, 1, |translator, variant| {
                let (kind, step) = texel_kind(dimension, variant);
                let channels = if wide { 1 } else { 4 };
                let handle = translator.view_handle_of(&words, [variant, kind, step], channels);
                let [c0, c1, c2] = coordinates;
                let old = match (code, compare) {
                    (Some(code), _) => {
                        let code = translator.int(code);
                        translator.call(
                            Operation::AtomicBinOp,
                            ty,
                            ty,
                            &[types.handle, types.int, types.int, types.int, types.int, ty],
                            &[handle, code, c0, c1, c2, value],
                        )
                    }
                    (None, compare) => {
                        let compare = compare.unwrap_or(value);
                        translator.call(
                            Operation::AtomicCompareExchange,
                            ty,
                            ty,
                            &[types.handle, types.int, types.int, types.int, ty, ty],
                            &[handle, c0, c1, c2, compare, value],
                        )
                    }
                };
                vec![old]
            });
            values.first().copied().unwrap_or(value)
        });
        if fields.glc() {
            if wide {
                self.set_vgpr_pair(fields.data, half, old);
            } else {
                self.set_vgpr(fields.data, half, old);
            }
        }
        Ok(())
    }

    /// An atomic's operand from data register `register` of `half`: one
    /// dword, or two joined into a 64-bit value when `wide`.
    fn atomic_operand(&mut self, register: u8, half: u8, wide: bool) -> Value {
        let low = self.vgpr(register, half);
        if !wide {
            return low;
        }
        let high = self.vgpr(register.wrapping_add(1), half);
        self.join(low, high)
    }

    /// One half's size query: width, height, depth or layers, and levels
    /// of the level the address names, as the channel mask picks them.
    fn image_size(&mut self, fields: &Fields, half: u8) -> Result<Vec<Value>, Refusal> {
        if !matches!(fields.dimension, DIM_2D | DIM_2D_ARRAY | DIM_3D) || fields.a16() {
            return Err(Refusal::Feature("size queries of this kind of image"));
        }
        let mut addresses = Addresses {
            registers: &fields.addresses,
            next: 0,
            half,
        };
        let level = self.address(&mut addresses)?;
        let words = self.image_descriptor(fields.resource);
        let types = self.types;
        let undef = self.module.undef(types.int);
        let one = self.int(1);
        let dmask = fields.dmask;
        let dimension = fields.dimension;
        let dimensions = self.module.dimensions_type();
        Ok(
            self.per_variant(&words, &ANY, fields.channels(), |translator, variant| {
                let (kind, step) = texel_kind(dimension, variant);
                let handle = translator.view_handle(&words, variant, kind, step);
                let writable = variant & WRITABLE != 0;
                let size = translator.call(
                    Operation::GetDimensions,
                    types.void,
                    dimensions,
                    &[types.handle, types.int],
                    &[handle, if writable { undef } else { level }],
                );
                let mut channels = [one; 4];
                for (channel, field) in channels.iter_mut().zip(0_u32..) {
                    *channel = translator.module.extract(translator.block, size, field);
                }
                if writable {
                    channels[3] = one;
                }
                picked(channels, dmask)
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use ravana_d3d::{Gpu, SamplerState, TexelFormat, Texture, TextureView};

    use super::{DIM_2D, DIM_2D_ARRAY, DIM_CUBE, FLOAT, SINT, StaticSampler, UINT, WRITABLE};
    use crate::isa::Encoding;
    use crate::native::Program;
    use crate::signature::Signatures;
    use crate::translate::run::{
        BASE, Image, LITERAL, compute, execute, global, inline, opcode, smem, sop1, sop2, sopc,
        sopp, v, vop1, vop2,
    };
    use crate::translate::{Refusal, translate};

    /// An image instruction on data registers from `data`, at address
    /// registers `addresses` (several make the form that lists them),
    /// through the image and sampler descriptors from scalar registers
    /// `descriptors`, of dimension `dimension` and channel mask `dmask`;
    /// `glc` gives atomics' old values back.
    fn mimg(
        name: &str,
        data: u32,
        addresses: &[u32],
        [resource, sampler]: [u32; 2],
        [dimension, dmask]: [u32; 2],
        glc: bool,
    ) -> Vec<u32> {
        let op = opcode(Encoding::Mimg, name);
        let rest = &addresses[1..];
        let extra = u32::try_from(rest.len().div_ceil(4)).unwrap();
        let mut words = vec![
            0x3C << 26
                | (op & 0x7F) << 18
                | u32::from(glc) << 13
                | dmask << 8
                | dimension << 3
                | extra << 1
                | op >> 7,
            (sampler / 4) << 21 | (resource / 4) << 16 | data << 8 | addresses[0],
        ];
        for chunk in rest.chunks(4) {
            words.push(
                chunk
                    .iter()
                    .zip([0, 8, 16, 24])
                    .fold(0, |word, (&register, shift)| word | register << shift),
            );
        }
        words
    }

    /// A three-source vector operation, taking the absolute value of the
    /// sources whose bits `absolute` sets.
    fn vop3(name: &str, destination: u32, sources: [u32; 3], absolute: u32) -> [u32; 2] {
        [
            0x35 << 26 | opcode(Encoding::Vop3, name) << 16 | absolute << 8 | destination,
            sources[2] << 18 | sources[1] << 9 | sources[0],
        ]
    }

    /// `s_mov_b32` of a literal into scalar register `register`.
    fn scalar_literal(register: u32, value: u32) -> [u32; 2] {
        [
            0x17D << 23 | register << 16 | opcode(Encoding::Sop1, "s_mov_b32") << 8 | LITERAL,
            value,
        ]
    }

    /// An image descriptor naming the view at heap index `index` of view
    /// variant `variant`.
    const fn descriptor(index: u32, variant: u32) -> [u32; 8] {
        [0, 0, 0, 0, 0, 0, variant << 25, index]
    }

    /// The words of `parts`, in order.
    fn assemble(parts: &[&[u32]]) -> Vec<u32> {
        parts.concat()
    }

    /// The bytes of `words`.
    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    /// The dwords of `bytes`.
    fn words(bytes: &[u8]) -> Vec<u32> {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .collect()
    }

    /// Loads, stores and atomics reach texels by integer coordinates through
    /// the views the image descriptors name.
    #[test]
    fn loads_stores_and_atomics() {
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let source = Texture::new(&gpu, TexelFormat::R32Uint, [4, 4, 2], false).unwrap();
        let texels: Vec<u32> = (0..32)
            .map(|at| 1000 * (at / 16) + 10 * ((at / 4) % 4) + at % 4)
            .collect();
        source.upload(&mut gpu, &bytes(&texels)).unwrap();
        let target = Texture::new(&gpu, TexelFormat::R32Uint, [4, 4, 2], true).unwrap();
        target.upload(&mut gpu, &[0; 128]).unwrap();
        let array = [DIM_2D_ARRAY, 1];
        let code = assemble(&[
            &[vop2("v_and_b32", 1, inline(3), v(0))],
            &[vop2("v_lshrrev_b32", 2, inline(2), v(0))],
            &[vop2("v_and_b32", 2, inline(3), v(2))],
            &[vop2("v_lshrrev_b32", 5, inline(4), v(0))],
            &mimg("image_load", 3, &[1, 2, 5], [4, 0], array, false),
            &[sopp("s_waitcnt", 0)],
            &[vop2("v_add_nc_u32", 8, inline(7), v(3))],
            &mimg(
                "image_store",
                8,
                &[1, 2, 5],
                [12, 0],
                [DIM_2D_ARRAY, 0xF],
                false,
            ),
            &[vop1("v_mov_b32", 12, LITERAL), 100],
            &mimg("image_atomic_add", 12, &[1, 2, 5], [12, 0], array, true),
            &[sopp("s_waitcnt", 0)],
            &[vop2("v_lshlrev_b32", 6, inline(2), v(0))],
            &global("global_store_dword", 6, 3, 0, 0, 0, false),
            &global("global_store_dword", 6, 12, 0, 0, 128, false),
            &[sopp("s_endpgm", 0)],
        ]);
        let user = assemble(&[
            &[BASE, 0, 0, 0],
            &descriptor(3, UINT),
            &descriptor(4, WRITABLE | UINT),
        ]);
        let images = [
            Image {
                index: 3,
                texture: &source,
                view: TextureView::Array,
                writable: false,
            },
            Image {
                index: 4,
                texture: &target,
                view: TextureView::Array,
                writable: true,
            },
        ];
        let program = compute(&code, false, 32, 0);
        let memory = execute(&mut gpu, &program, 1, &user, &[0; 64], &images, &[]);
        let written = words(&target.download(&mut gpu).unwrap());
        for (lane, &texel) in texels.iter().enumerate() {
            assert_eq!(memory[lane], texel, "load {lane}");
            assert_eq!(memory[32 + lane], texel + 7, "atomic {lane}");
            assert_eq!(written[lane], texel + 107, "store {lane}");
        }
    }

    /// Samples and gathers at level zero read the texels the coordinates
    /// name, with samplers from the heap and built from constants alike.
    #[test]
    fn samples_and_gathers() {
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let texture = Texture::new(&gpu, TexelFormat::R32Float, [4, 4, 1], false).unwrap();
        let texel = |x: usize, y: usize| f32::from(u8::try_from(4 * y + x).unwrap()) + 0.25;
        let texels: Vec<u32> = (0..16).map(|at| texel(at % 4, at / 4).to_bits()).collect();
        texture.upload(&mut gpu, &bytes(&texels)).unwrap();
        let mut coordinates = vec![0_u32; 64];
        for lane in 0..32_usize {
            let (x, y) = (lane % 4, (lane / 4) % 4);
            let beyond = if lane >= 16 { 1.0 } else { 0.0 };
            let (x, y) = (
                f32::from(u8::try_from(x).unwrap()),
                f32::from(u8::try_from(y).unwrap()),
            );
            coordinates[2 * lane] = ((x + 0.5) / 4.0 + beyond).to_bits();
            coordinates[2 * lane + 1] = ((y + 0.5) / 4.0).to_bits();
        }
        let flat = [DIM_2D, 1];
        let code = assemble(&[
            &[vop2("v_lshlrev_b32", 6, inline(3), v(0))],
            &global("global_load_dword", 6, 0, 0, 1, 0, false),
            &global("global_load_dword", 6, 0, 0, 2, 4, false),
            &scalar_literal(16, 0x92),
            &scalar_literal(17, 0x00C0_0000),
            &scalar_literal(18, 0x1400_0000),
            &scalar_literal(19, 0),
            &[sopp("s_waitcnt", 0)],
            &mimg("image_sample_lz", 3, &[1, 2], [4, 12], flat, false),
            &mimg("image_sample_lz", 4, &[1, 2], [4, 16], flat, false),
            &mimg("image_gather4_lz", 8, &[1, 2], [4, 12], flat, false),
            &[sopp("s_waitcnt", 0)],
            &[vop2("v_lshlrev_b32", 7, inline(2), v(0))],
            &[vop2("v_lshlrev_b32", 13, inline(4), v(0))],
            &global("global_store_dword", 7, 3, 0, 0, 256, false),
            &global("global_store_dword", 7, 4, 0, 0, 384, false),
            &global("global_store_dwordx4", 13, 8, 0, 0, 512, false),
            &[sopp("s_endpgm", 0)],
        ]);
        let user = assemble(&[&[BASE, 0, 0, 0], &descriptor(3, FLOAT), &[0, 0, 0, 5 << 12]]);
        let images = [Image {
            index: 3,
            texture: &texture,
            view: TextureView::Array,
            writable: false,
        }];
        let samplers = [(5, SamplerState::default())];
        let program = compute(&code, false, 32, 0);
        let memory = execute(
            &mut gpu,
            &program,
            1,
            &user,
            &[coordinates, vec![0; 192]].concat(),
            &images,
            &samplers,
        );
        for lane in 0..32_usize {
            let x = if lane >= 16 { 3 } else { lane % 4 };
            let y = (lane / 4) % 4;
            let expected = texel(x, y).to_bits();
            assert_eq!(memory[64 + lane], expected, "sample {lane}");
            assert_eq!(memory[96 + lane], expected, "static sampler {lane}");
            let right = if lane >= 16 { 3 } else { (x + 1).min(3) };
            let below = (y + 1).min(3);
            let gathered = [
                texel(x, below),
                texel(right, below),
                texel(right, y),
                texel(x, y),
            ]
            .map(f32::to_bits);
            assert_eq!(
                &memory[128 + 4 * lane..132 + 4 * lane],
                &gathered,
                "gather {lane}"
            );
        }
    }

    /// The value of texel (`x`, `y`) of level `level` of the gathered
    /// test texture.
    fn level_texel(level: i32, x: i32, y: i32) -> f32 {
        let value = 100 * level + 10 * y + x;
        f32::from(i16::try_from(value).unwrap()) + 0.25
    }

    /// The samplers the test of gathers at a level builds from constants:
    /// the game's, bordered in transparent black; repeating across and
    /// mirroring down; clamped across and mirrored once down, bordered in
    /// opaque white.
    const LEVEL_SAMPLERS: [[u32; 4]; 3] = [
        [0x1B6, 0x00C0_0000, 0x1850_0000, 0],
        [0x8, 0x00C0_0000, 0x1850_0000, 0],
        [0x3A, 0x00C0_0000, 0x1850_0000, 0x8000_0000],
    ];

    /// What a gather at level of detail `lod` with sampler `words` reads at
    /// normalized `coordinates` moved by `offsets` texels from the test
    /// texture of 8 by 8 texels and four levels.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "levels and snapped coordinates are small whole numbers"
    )]
    fn gathered_at_level(
        words: [u32; 4],
        coordinates: [f32; 2],
        lod: f32,
        offsets: [i32; 2],
    ) -> [u32; 4] {
        let level = ((lod.clamp(0.0, 12.0) + 0.5).ceil() - 1.0).clamp(0.0, 3.0) as i32;
        let size = 8 >> level;
        let whole = f32::from(u8::try_from(size).unwrap());
        let footprint = |coordinate: f32, offset: i32| {
            let fixed = ((coordinate * whole - 0.5) * 256.0).round_ties_even() as i32;
            let first = (fixed >> 8) + offset;
            [first, first + 1]
        };
        let address = |coordinate: i32, mode: u32| -> Option<i32> {
            let once = if coordinate < 0 {
                -1 - coordinate
            } else {
                coordinate
            };
            match mode {
                0 => Some(coordinate.rem_euclid(size)),
                1 => {
                    let place = coordinate.rem_euclid(2 * size);
                    Some(if place >= size {
                        2 * size - 1 - place
                    } else {
                        place
                    })
                }
                2 => Some(coordinate.clamp(0, size - 1)),
                6 => (0..size).contains(&coordinate).then_some(coordinate),
                7 => (0..size).contains(&once).then_some(once),
                _ => None,
            }
        };
        let border = if words[3] >> 30 == 2 { 1.0_f32 } else { 0.0 };
        let modes = [words[0] & 7, (words[0] >> 3) & 7];
        let columns = footprint(coordinates[0], offsets[0]);
        let rows = footprint(coordinates[1], offsets[1]);
        [(0, 1), (1, 1), (1, 0), (0, 0)].map(|(column, row)| {
            let x = address(columns[column], modes[0]);
            let y = address(rows[row], modes[1]);
            match (x, y) {
                (Some(x), Some(y)) => level_texel(level, x, y),
                _ => border,
            }
            .to_bits()
        })
    }

    /// The coordinates, level of detail and offsets lane `lane` of the
    /// test of gathers at a level uses: texel centres made as the game
    /// makes them, some a unit in the last place short, some beyond the
    /// edges, with levels of detail whole, fractional and out of range.
    fn level_lane(lane: u8) -> ([f32; 2], f32, [i32; 2]) {
        let level = lane % 4;
        let size = 8_u8 >> level;
        let texel = |step: u8| f32::from((lane * step) % (size + 2)) - 1.0;
        let centre = |texel: f32| (texel + 0.5) * (1.0 / f32::from(size));
        let mut u = centre(texel(3));
        let v = centre(texel(5));
        if lane % 2 == 1 && u > 0.0 {
            u = f32::from_bits(u.to_bits() - 1);
        }
        if lane == 23 {
            u = 2.3;
        }
        let lods = [1.4, 1.6, 2.5, 9.0, -1.0, 0.49, 0.51, 3.5];
        let lod = if lane < 24 {
            f32::from(level)
        } else {
            lods[usize::from(lane - 24)]
        };
        let offsets = [i32::from(lane % 3) - 1, 1 - 2 * i32::from(lane % 2)];
        ([u, v], lod, offsets)
    }

    /// Gathers at a level load the four texels of the level the level of
    /// detail picks, nearest and clamped, the footprint snapped to eight
    /// bits of sub-texel precision and each texel addressed as the
    /// sampler built from constants says, the border colour beyond
    /// bordered edges; offsets move the footprint.
    #[test]
    fn gathers_at_levels() {
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let texture =
            Texture::with_levels(&gpu, TexelFormat::R32Float, [8, 8, 1], 4, false).unwrap();
        for level in 0..4_i32 {
            let size = 8 >> level;
            let texels: Vec<u32> = (0..size * size)
                .map(|at| level_texel(level, at % size, at / size).to_bits())
                .collect();
            let level = u32::try_from(level).unwrap();
            texture
                .upload_level(&mut gpu, level, &bytes(&texels))
                .unwrap();
        }
        let mut inputs = vec![0_u32; 128];
        for lane in 0..32_u8 {
            let ([u, v], lod, [x, y]) = level_lane(lane);
            let offset = (x.cast_unsigned() & 0x3F) | (y.cast_unsigned() & 0x3F) << 8;
            let at = 4 * usize::from(lane);
            inputs[at..at + 4].copy_from_slice(&[u.to_bits(), v.to_bits(), lod.to_bits(), offset]);
        }
        let flat = [DIM_2D, 1];
        let mut parts: Vec<Vec<u32>> = vec![
            vec![vop2("v_lshlrev_b32", 6, inline(4), v(0))],
            global("global_load_dwordx4", 6, 0, 0, 1, 0, false).to_vec(),
        ];
        for (sampler, register) in LEVEL_SAMPLERS.iter().zip([16, 20, 24]) {
            for (word, at) in sampler.iter().zip(0..) {
                parts.push(scalar_literal(register + at, *word).to_vec());
            }
        }
        parts.extend([
            vec![sopp("s_waitcnt", 0)],
            mimg("image_gather4_l", 8, &[1, 2, 3], [4, 16], flat, false),
            mimg("image_gather4_l", 12, &[1, 2, 3], [4, 20], flat, false),
            mimg("image_gather4_l", 16, &[1, 2, 3], [4, 24], flat, false),
            mimg("image_gather4_l_o", 20, &[4, 1, 2, 3], [4, 16], flat, false),
            vec![sopp("s_waitcnt", 0)],
            vec![vop2("v_lshlrev_b32", 5, inline(6), v(0))],
        ]);
        for (data, offset) in [(8, 512), (12, 528), (16, 544), (20, 560)] {
            parts.push(global("global_store_dwordx4", 5, data, 0, 0, offset, false).to_vec());
        }
        parts.push(vec![sopp("s_endpgm", 0)]);
        let code: Vec<u32> = parts.concat();
        let user = assemble(&[&[BASE, 0, 0, 0], &descriptor(3, FLOAT)]);
        let images = [Image {
            index: 3,
            texture: &texture,
            view: TextureView::Array,
            writable: false,
        }];
        let program = compute(&code, false, 32, 0);
        let memory = execute(
            &mut gpu,
            &program,
            1,
            &user,
            &[inputs, vec![0; 512]].concat(),
            &images,
            &[],
        );
        for lane in 0..32_u8 {
            let (coordinates, lod, offsets) = level_lane(lane);
            let at = 128 + 16 * usize::from(lane);
            for (gather, sampler) in [0, 1, 2].into_iter().zip(LEVEL_SAMPLERS) {
                let wanted = gathered_at_level(sampler, coordinates, lod, [0, 0]);
                let got = &memory[at + 4 * gather..at + 4 * gather + 4];
                assert_eq!(got, &wanted, "lane {lane} sampler {gather}");
            }
            let wanted = gathered_at_level(LEVEL_SAMPLERS[0], coordinates, lod, offsets);
            assert_eq!(&memory[at + 12..at + 16], &wanted, "lane {lane} offsets");
        }
    }

    /// Gathers at a level with samplers made at run time or with half
    /// borders are refused.
    #[test]
    fn refuses_gathers_at_levels_it_cannot_make() {
        let gather = |sampler: Option<u32>| {
            let mut parts: Vec<Vec<u32>> = Vec::new();
            if let Some(word) = sampler {
                for (value, at) in [word, 0, 0x1850_0000, 0].into_iter().zip(0..) {
                    parts.push(scalar_literal(16 + at, value).to_vec());
                }
            }
            parts.push(mimg(
                "image_gather4_l",
                8,
                &[1, 2, 3],
                [4, 16],
                [DIM_2D, 1],
                false,
            ));
            parts.push(vec![sopp("s_endpgm", 0)]);
            let program = compute(&parts.concat(), false, 32, 0);
            translate(&program, &Signatures::default()).err()
        };
        assert_eq!(gather(Some(0x1B6)), None);
        assert_eq!(
            gather(None),
            Some(Refusal::Feature(
                "gathers at a level with samplers made at run time"
            ))
        );
        assert_eq!(
            gather(Some(0x124)),
            Some(Refusal::Feature("gathers at a level with half borders"))
        );
    }

    /// Cube coordinates made by the console's cube instructions sample the
    /// face and texel the direction points at.
    #[test]
    fn samples_cubes() {
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let texture = Texture::new(&gpu, TexelFormat::R32Float, [2, 2, 6], false).unwrap();
        let texels: Vec<u32> = (0..24)
            .map(|at: u8| f32::from((at / 4) * 10 + at % 4 + 1))
            .map(f32::to_bits)
            .collect();
        texture.upload(&mut gpu, &bytes(&texels)).unwrap();
        let directions: Vec<[f32; 3]> = (0..32)
            .map(|lane| {
                let axis = lane % 6;
                let a = [0.3, -0.3, 0.6, -0.6][(lane / 6) % 4];
                let b = [0.4, -0.7, -0.2, 0.7][(lane / 3) % 4];
                let major = if axis % 2 == 0 { 1.0 } else { -1.0 };
                match axis / 2 {
                    0 => [major, a, b],
                    1 => [a, major, b],
                    _ => [a, b, major],
                }
            })
            .collect();
        let mut memory = vec![0_u32; 160];
        for (lane, direction) in directions.iter().enumerate() {
            for (axis, &value) in direction.iter().enumerate() {
                memory[4 * lane + axis] = value.to_bits();
            }
        }
        let cube = [DIM_CUBE, 1];
        let code = assemble(&[
            &[vop2("v_lshlrev_b32", 9, inline(4), v(0))],
            &global("global_load_dwordx3", 9, 0, 0, 1, 0, false),
            &[sopp("s_waitcnt", 0)],
            &vop3("v_cubeid_f32", 4, [v(1), v(2), v(3)], 0),
            &vop3("v_cubesc_f32", 5, [v(1), v(2), v(3)], 0),
            &vop3("v_cubetc_f32", 6, [v(1), v(2), v(3)], 0),
            &vop3("v_cubema_f32", 7, [v(1), v(2), v(3)], 0),
            &vop3("v_rcp_f32", 7, [v(7), 0, 0], 1),
            &vop3("v_fma_f32", 5, [v(5), v(7), LITERAL], 0),
            &[1.5_f32.to_bits()],
            &vop3("v_fma_f32", 6, [v(6), v(7), LITERAL], 0),
            &[1.5_f32.to_bits()],
            &mimg("image_sample_lz", 8, &[5, 6, 4], [4, 12], cube, false),
            &[sopp("s_waitcnt", 0)],
            &[vop2("v_lshlrev_b32", 10, inline(2), v(0))],
            &global("global_store_dword", 10, 8, 0, 0, 512, false),
            &[sopp("s_endpgm", 0)],
        ]);
        let user = assemble(&[&[BASE, 0, 0, 0], &descriptor(3, FLOAT), &[0, 0, 0, 5 << 12]]);
        let images = [Image {
            index: 3,
            texture: &texture,
            view: TextureView::Cubes,
            writable: false,
        }];
        let samplers = [(5, SamplerState::default())];
        let program = compute(&code, false, 32, 0);
        let memory = execute(&mut gpu, &program, 1, &user, &memory, &images, &samplers);
        for (lane, &[x, y, z]) in directions.iter().enumerate() {
            let (face, across, down, major) = if z.abs() >= x.abs() && z.abs() >= y.abs() {
                (
                    4 + usize::from(z < 0.0),
                    if z < 0.0 { -x } else { x },
                    -y,
                    z.abs(),
                )
            } else if y.abs() >= x.abs() {
                (
                    2 + usize::from(y < 0.0),
                    x,
                    if y < 0.0 { -z } else { z },
                    y.abs(),
                )
            } else {
                (
                    usize::from(x < 0.0),
                    if x < 0.0 { z } else { -z },
                    -y,
                    x.abs(),
                )
            };
            let column = usize::from(across / major > 0.0);
            let row = usize::from(down / major > 0.0);
            let expected =
                f32::from(u8::try_from(face * 10 + row * 2 + column + 1).unwrap()).to_bits();
            assert_eq!(
                memory[128 + lane],
                expected,
                "direction {lane}: {x} {y} {z}"
            );
        }
    }

    /// Samplers whose words are bit reversals of constants, or are set
    /// before a loop that samples with them, are the program's own; ones
    /// from user data are not.
    #[test]
    fn finds_static_samplers() {
        let words = assemble(&[
            &scalar_literal(24, 0x92),
            &scalar_literal(25, 0x00C0_0000),
            &[sop1("s_brev_b32", 26, inline(40))],
            &[sop1("s_mov_b32", 27, inline(0))],
            &scalar_literal(28, 0x30B6),
            &scalar_literal(29, 0x00C0_0000),
            &scalar_literal(30, 0x1850_0000),
            &[sop1("s_brev_b32", 31, inline(1))],
            &[sop1("s_mov_b32", 32, inline(0))],
            &mimg("image_sample_lz", 5, &[1], [4, 24], [DIM_2D, 1], false),
            &mimg("image_sample_lz", 6, &[1], [4, 24], [DIM_2D, 1], false),
            &mimg("image_sample_c_lz", 7, &[1], [4, 28], [DIM_2D, 1], false),
            &mimg("image_sample_lz", 8, &[1], [4, 12], [DIM_2D, 1], false),
            &[sop2("s_add_u32", 32, 32, inline(1))],
            &[sopc("s_cmp_lt_u32", 32, inline(4))],
            &[sopp("s_cbranch_scc1", 0xFFF7)],
            &[sopp("s_endpgm", 0)],
        ]);
        let translation =
            translate(&compute(&words, false, 32, 0), &Signatures::default()).unwrap();
        assert_eq!(
            translation.samplers,
            [
                StaticSampler {
                    words: [0x92, 0x00C0_0000, 0x1400_0000, 0],
                    compare: false,
                },
                StaticSampler {
                    words: [0x30B6, 0x00C0_0000, 0x1850_0000, 0x8000_0000],
                    compare: true,
                },
            ]
        );
    }

    /// An image instruction as [`mimg`] makes it, giving no old values
    /// back, its data 16 bits a channel, two to a register.
    fn mimg16(
        name: &str,
        data: u32,
        addresses: &[u32],
        descriptors: [u32; 2],
        shape: [u32; 2],
    ) -> Vec<u32> {
        let mut words = mimg(name, data, addresses, descriptors, shape, false);
        words[1] |= 1 << 31;
        words
    }

    /// Loads the image descriptor at byte `offset` of the test memory into
    /// the eight scalar registers from `register`.
    fn load_descriptor(register: u32, offset: u32) -> [u32; 2] {
        smem("s_load_dwordx8", register, 0, 125, offset)
    }

    /// Stores vector register `register` of every lane at byte `offset` of
    /// the test memory past the byte address in `v10`.
    fn store_at(register: u32, offset: u32) -> [u32; 2] {
        global("global_store_dword", 10, register, 0, 0, offset, false)
    }

    /// Asserts that the validator takes the translation of `program`, where
    /// one is installed.
    fn check_valid(program: &Program) {
        let translation = translate(program, &Signatures::default()).unwrap();
        if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
            assert_eq!(verdict, Ok(()));
        }
    }

    /// The float a 16-bit float's bits stand for.
    fn wide(bits: u16) -> f64 {
        let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
        let exponent = i32::from((bits >> 10) & 0x1F);
        let mantissa = f64::from(bits & 0x3FF);
        match exponent {
            0 => sign * mantissa * 2_f64.powi(-24),
            31 if mantissa == 0.0 => sign * f64::INFINITY,
            31 => f64::NAN,
            _ => sign * (1.0 + mantissa / 1024.0) * 2_f64.powi(exponent - 15),
        }
    }

    /// The bits of the 16-bit float `value` rounds to toward zero, the
    /// largest finite one past it; `value` is no NaN.
    fn toward_zero(value: f32) -> u32 {
        let sign = if value.is_sign_negative() { 0x8000 } else { 0 };
        if value.is_infinite() {
            return sign | 0x7C00;
        }
        let magnitude = f64::from(value.abs());
        let below = (0..0x7C00_u16)
            .rev()
            .find(|&bits| wide(bits) <= magnitude)
            .unwrap_or(0);
        sign | u32::from(below)
    }

    /// The register two 16-bit values make, `low` in its low half.
    const fn pair(low: u32, high: u32) -> u32 {
        low | high << 16
    }

    /// Floats loads of 16-bit data narrow: exact ones, ones between two
    /// 16-bit floats, ones past the largest finite one or below the least.
    const FLOATS: [f32; 16] = [
        1.0,
        0.333_333_34,
        1.000_732_4,
        65519.0,
        65520.0,
        70000.0,
        -70000.0,
        1.0e-6,
        -2.5,
        0.7,
        -0.123_456,
        3.0e-5,
        f32::INFINITY,
        -0.0,
        2.0e-8,
        1234.567,
    ];

    /// Unsigned integers loads of 16-bit data clamp, some past 16 bits.
    const UNSIGNED: [u32; 16] = [
        0,
        1,
        0xFFFF,
        0x1_0000,
        0x1_2345,
        u32::MAX,
        5,
        40000,
        0x8000,
        0x7FFF,
        100,
        65535,
        65536,
        3,
        0x7FFF_FFFF,
        0x8000_0000,
    ];

    /// Signed integers loads of 16-bit data clamp, some past 16 bits.
    const SIGNED: [i32; 16] = [
        0,
        -1,
        32767,
        32768,
        -32768,
        -32769,
        40000,
        -40000,
        i32::MAX,
        i32::MIN,
        5,
        -5,
        100,
        -100,
        0x7FFF,
        -0x8000,
    ];

    /// The low 16 bits of `value` clamped to a 16-bit signed integer.
    const fn short_signed(value: i32) -> u32 {
        let clamped = if value < -0x8000 {
            -0x8000
        } else if value > 0x7FFF {
            0x7FFF
        } else {
            value
        };
        clamped.cast_unsigned() & 0xFFFF
    }

    /// Checks what the program of [`loads_and_stores_16_bit_data`] loaded,
    /// in `memory`, from four-channel texels whose 16-bit floats are
    /// `halves`.
    fn check_16_bit_loads(memory: &[u32], halves: &[u32]) {
        let results = |slot: usize| &memory[128 + 32 * slot..160 + 32 * slot];
        for lane in 0..32 {
            let texel = lane % 16;
            let float = toward_zero(FLOATS[texel]);
            assert_eq!(results(0)[lane], 0xABCD_0000 | float, "float {lane}");
            let clamped = UNSIGNED[texel].min(0xFFFF);
            assert_eq!(results(1)[lane], 0x1234_0000 | clamped, "unsigned {lane}");
            let short = short_signed(SIGNED[texel]);
            assert_eq!(results(2)[lane], 0x5678_0000 | short, "signed {lane}");
            let four = &halves[4 * texel..4 * texel + 4];
            assert_eq!(results(3)[lane], pair(four[0], four[1]), "xy {lane}");
            assert_eq!(results(4)[lane], pair(four[2], four[3]), "zw {lane}");
            assert_eq!(
                results(5)[lane],
                pair(four[0], four[1]),
                "xy of three {lane}"
            );
            assert_eq!(results(6)[lane], 0x9ABC_0000 | four[2], "z of three {lane}");
        }
    }

    /// Checks what the program of [`loads_and_stores_16_bit_data`] stored
    /// to `targets` on `gpu`: the 16-bit floats `halves` to a texture of
    /// 16-bit floats and one of 32-bit floats, and the signed values it
    /// loaded to one of signed integers.
    fn check_16_bit_stores(gpu: &mut Gpu, targets: &[Texture; 3], halves: &[u32]) {
        let stored = targets[0].download(gpu).unwrap();
        let stored: Vec<u32> = stored
            .as_chunks::<2>()
            .0
            .iter()
            .map(|half| u32::from(u16::from_le_bytes(*half)))
            .collect();
        assert_eq!(stored, halves, "16-bit float stores");
        let widened = words(&targets[1].download(gpu).unwrap());
        for (at, (&bits, &half)) in widened.iter().zip(halves).enumerate() {
            let half = u16::try_from(half).unwrap();
            assert_eq!(f64::from(f32::from_bits(bits)), wide(half), "widened {at}");
        }
        let extended = words(&targets[2].download(gpu).unwrap());
        for (texel, &value) in extended.iter().enumerate() {
            let expected = SIGNED[texel].clamp(-0x8000, 0x7FFF);
            assert_eq!(value.cast_signed(), expected, "extended {texel}");
        }
    }

    /// Loads of 16-bit data round floats toward zero and clamp integers to
    /// 16 bits, two to a register, an odd last one keeping its register's
    /// high half; stores of 16-bit data widen floats exactly and extend
    /// integers by the view's sign.
    #[test]
    fn loads_and_stores_16_bit_data() {
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let quads: Vec<f32> = (0..64_u16)
            .map(|at| (f32::from(at) - 20.0) / 7.0 * 1.000_3)
            .collect();
        let made = |format, unordered| Texture::new(&gpu, format, [4, 4, 1], unordered).unwrap();
        let sources = [
            made(TexelFormat::R32Float, false),
            made(TexelFormat::R32Uint, false),
            made(TexelFormat::R32Sint, false),
            made(TexelFormat::Rgba32Float, false),
        ];
        let targets = [
            made(TexelFormat::Rgba16Float, true),
            made(TexelFormat::Rgba32Float, true),
            made(TexelFormat::R32Sint, true),
        ];
        let contents = [
            FLOATS.map(f32::to_bits).to_vec(),
            UNSIGNED.to_vec(),
            SIGNED.map(i32::cast_unsigned).to_vec(),
            quads.iter().map(|value| value.to_bits()).collect(),
        ];
        for (texture, texels) in sources.iter().zip(&contents) {
            texture.upload(&mut gpu, &bytes(texels)).unwrap();
        }
        for (texture, size) in targets.iter().zip([128, 256, 64]) {
            texture.upload(&mut gpu, &vec![0; size]).unwrap();
        }
        let variants = [FLOAT, UINT, SINT, FLOAT, WRITABLE | FLOAT];
        let variants = [&variants[..], &[WRITABLE | FLOAT, WRITABLE | SINT]].concat();
        let mut memory = vec![0_u32; 512];
        for (slot, (index, &variant)) in (3_u32..).zip(&variants).enumerate() {
            memory[8 * slot..8 * slot + 8].copy_from_slice(&descriptor(index, variant));
        }
        let images: Vec<Image<'_>> = sources
            .iter()
            .map(|texture| (texture, false))
            .chain(targets.iter().map(|texture| (texture, true)))
            .zip(3_u32..)
            .map(|((texture, writable), index)| Image {
                index,
                texture,
                view: TextureView::Array,
                writable,
            })
            .collect();
        let flat = |dmask| [DIM_2D, dmask];
        let mut code = assemble(&[
            &[vop2("v_and_b32", 1, inline(3), v(0))],
            &[vop2("v_lshrrev_b32", 2, inline(2), v(0))],
            &[vop2("v_and_b32", 2, inline(3), v(2))],
            &[vop2("v_lshlrev_b32", 10, inline(2), v(0))],
            &[vop2("v_add_nc_u32", 10, LITERAL, v(10)), 512],
        ]);
        for (register, offset) in (4..60).step_by(8).zip((0..).step_by(32)) {
            code.extend(load_descriptor(register, offset));
        }
        code.extend(assemble(&[
            &[vop1("v_mov_b32", 3, LITERAL), 0xABCD_0000],
            &[vop1("v_mov_b32", 4, LITERAL), 0x1234_0000],
            &[vop1("v_mov_b32", 5, LITERAL), 0x5678_0000],
            &[vop1("v_mov_b32", 9, LITERAL), 0x9ABC_0000],
            &[sopp("s_waitcnt", 0)],
            &mimg16("image_load", 3, &[1, 2], [4, 0], flat(0x1)),
            &mimg16("image_load", 4, &[1, 2], [12, 0], flat(0x1)),
            &mimg16("image_load", 5, &[1, 2], [20, 0], flat(0x1)),
            &mimg16("image_load", 6, &[1, 2], [28, 0], flat(0xF)),
            &mimg16("image_load", 8, &[1, 2], [28, 0], flat(0x7)),
            &[sopp("s_waitcnt", 0)],
        ]));
        for (register, offset) in (3..10).zip((0..).step_by(128)) {
            code.extend(store_at(register, offset));
        }
        code.extend(assemble(&[
            &mimg16("image_store", 6, &[1, 2], [36, 0], flat(0xF)),
            &mimg16("image_store", 6, &[1, 2], [44, 0], flat(0xF)),
            &mimg16("image_store", 5, &[1, 2], [52, 0], flat(0xF)),
            &[sopp("s_endpgm", 0)],
        ]));
        let program = compute(&code, false, 32, 0);
        check_valid(&program);
        let memory = execute(&mut gpu, &program, 1, &[BASE, 0], &memory, &images, &[]);
        let halves: Vec<u32> = quads.iter().map(|&value| toward_zero(value)).collect();
        check_16_bit_loads(&memory, &halves);
        check_16_bit_stores(&mut gpu, &targets, &halves);
    }

    /// The float of texel (`x`, `y`) of the sampled test texture.
    fn sampled(x: usize, y: usize) -> f32 {
        (f32::from(u8::try_from(4 * y + x).unwrap()) + 0.1) / 3.0 * 1000.0 - 2000.0
    }

    /// The unsigned integer of texel (`x`, `y`) of the gathered test
    /// texture, past 16 bits from the third texel on.
    fn counted(x: usize, y: usize) -> u32 {
        u32::try_from(25_000 * (4 * y + x)).unwrap()
    }

    /// Channel `channel` of texel (`x`, `y`) of the four-channel sampled
    /// test texture.
    fn colored(x: usize, y: usize, channel: usize) -> f32 {
        sampled(x, y) / 1000.0 + f32::from(u8::try_from(channel).unwrap()) / 3.0
    }

    /// The column and row of texel `texel` of a texture four wide.
    const fn at(texel: usize) -> (usize, usize) {
        (texel % 4, texel / 4)
    }

    /// Checks what the program of [`samples_and_gathers_16_bit_data`]
    /// sampled and gathered, in `memory`.
    fn check_16_bit_samples(memory: &[u32]) {
        let results = |slot: usize| &memory[256 + 32 * slot..288 + 32 * slot];
        for lane in 0..32 {
            let (x, y) = at(lane % 16);
            let (right, below) = ((x + 1).min(3), (y + 1).min(3));
            let short = |x: usize, y: usize| toward_zero(sampled(x, y));
            assert_eq!(results(0)[lane], 0x5A5A_0000 | short(x, y), "sample {lane}");
            assert_eq!(
                [results(1)[lane], results(2)[lane]],
                [
                    pair(short(x, below), short(right, below)),
                    pair(short(right, y), short(x, y))
                ],
                "gather {lane}"
            );
            let clamped = |x: usize, y: usize| counted(x, y).min(0xFFFF);
            assert_eq!(
                [results(3)[lane], results(4)[lane]],
                [
                    pair(clamped(x, below), clamped(right, below)),
                    pair(clamped(right, y), clamped(x, y))
                ],
                "unsigned gather {lane}"
            );
            let channel = |channel: usize| toward_zero(colored(x, y, channel));
            assert_eq!(results(5)[lane], pair(channel(0), channel(1)), "xy {lane}");
            assert_eq!(results(6)[lane], 0x3C3C_0000 | channel(2), "z {lane}");
        }
    }

    /// Samples and gathers of 16-bit data round the texels' floats toward
    /// zero and clamp integers, two to a register.
    #[test]
    fn samples_and_gathers_16_bit_data() {
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let floats = Texture::new(&gpu, TexelFormat::R32Float, [4, 4, 1], false).unwrap();
        let counts = Texture::new(&gpu, TexelFormat::R32Uint, [4, 4, 1], false).unwrap();
        let colors = Texture::new(&gpu, TexelFormat::Rgba32Float, [4, 4, 1], false).unwrap();
        let texels: Vec<u32> = (0..16)
            .map(|texel| sampled(at(texel).0, at(texel).1).to_bits())
            .collect();
        floats.upload(&mut gpu, &bytes(&texels)).unwrap();
        let texels: Vec<u32> = (0..16)
            .map(|texel| counted(at(texel).0, at(texel).1))
            .collect();
        counts.upload(&mut gpu, &bytes(&texels)).unwrap();
        let texels: Vec<u32> = (0..64)
            .map(|channel| colored(at(channel / 4).0, at(channel / 4).1, channel % 4).to_bits())
            .collect();
        colors.upload(&mut gpu, &bytes(&texels)).unwrap();
        let mut memory = vec![0_u32; 512];
        for lane in 0..32_usize {
            let (x, y) = at(lane % 16);
            let (x, y) = (
                f32::from(u8::try_from(x).unwrap()),
                f32::from(u8::try_from(y).unwrap()),
            );
            memory[2 * lane] = ((x + 0.5) / 4.0).to_bits();
            memory[2 * lane + 1] = ((y + 0.5) / 4.0).to_bits();
        }
        for (slot, (index, variant)) in [(3, FLOAT), (4, UINT), (5, FLOAT)].iter().enumerate() {
            let start = 64 + 8 * slot;
            memory[start..start + 8].copy_from_slice(&descriptor(*index, *variant));
        }
        let flat = |dmask| [DIM_2D, dmask];
        let code = assemble(&[
            &[vop2("v_lshlrev_b32", 6, inline(3), v(0))],
            &global("global_load_dword", 6, 0, 0, 1, 0, false),
            &global("global_load_dword", 6, 0, 0, 2, 4, false),
            &load_descriptor(4, 256),
            &load_descriptor(12, 288),
            &load_descriptor(28, 320),
            &scalar_literal(24, 0x92),
            &scalar_literal(25, 0x00C0_0000),
            &scalar_literal(26, 0x1400_0000),
            &scalar_literal(27, 0),
            &[vop1("v_mov_b32", 3, LITERAL), 0x5A5A_0000],
            &[vop1("v_mov_b32", 12, LITERAL), 0x3C3C_0000],
            &[vop2("v_lshlrev_b32", 10, inline(2), v(0))],
            &[vop2("v_add_nc_u32", 10, LITERAL, v(10)), 1024],
            &[sopp("s_waitcnt", 0)],
            &mimg16("image_sample_lz", 3, &[1, 2], [4, 24], flat(0x1)),
            &mimg16("image_gather4_lz", 4, &[1, 2], [4, 24], flat(0x1)),
            &mimg16("image_gather4_lz", 7, &[1, 2], [12, 24], flat(0x1)),
            &mimg16("image_sample_lz", 11, &[1, 2], [28, 24], flat(0x7)),
            &[sopp("s_waitcnt", 0)],
            &store_at(3, 0),
            &store_at(4, 128),
            &store_at(5, 256),
            &store_at(7, 384),
            &store_at(8, 512),
            &store_at(11, 640),
            &store_at(12, 768),
            &[sopp("s_endpgm", 0)],
        ]);
        let images = [(3, &floats), (4, &counts), (5, &colors)].map(|(index, texture)| Image {
            index,
            texture,
            view: TextureView::Array,
            writable: false,
        });
        let program = compute(&code, false, 32, 0);
        check_valid(&program);
        let memory = execute(&mut gpu, &program, 1, &[BASE, 0], &memory, &images, &[]);
        check_16_bit_samples(&memory);
    }

    /// 64-bit image atomics change a texel's two channels as one value,
    /// compare and swap included, and give its old value back when asked.
    #[test]
    fn atomics_on_64_bits() {
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let target = Texture::new(&gpu, TexelFormat::Rg32Uint, [4, 8, 1], true).unwrap();
        let initial: Vec<u64> = (0..32_u64)
            .map(|lane| match lane % 4 {
                0 => 1 << 32 | 5,
                1 => 0xFFFF_FFFF,
                2 => lane << 40 | 0xFFFF_FFF0,
                _ => 7,
            })
            .collect();
        let texels: Vec<u32> = initial.iter().flat_map(|&value| halves_of(value)).collect();
        target.upload(&mut gpu, &bytes(&texels)).unwrap();
        let mut memory = vec![0_u32; 640];
        let mut expected = Vec::new();
        for (lane, &old) in (0..32_u64).zip(&initial) {
            let largest = match lane % 4 {
                0 => 0xFFFF_FFFF,
                1 => 1 << 32,
                2 => lane << 40 | 3,
                _ => u64::MAX,
            };
            let added = match lane % 4 {
                0 => 0xFFFF_FFFF,
                3 => 0x10,
                _ => 1,
            };
            let maximum = old.max(largest);
            let sum = maximum.wrapping_add(added);
            let compared = if lane % 2 == 0 { sum } else { sum ^ 1 };
            let swapped = lane * 0x1_0000_0001 + 0x1234;
            let least = if lane % 3 == 0 { 0 } else { u64::MAX };
            let start = usize::try_from(lane * 8).unwrap();
            for (offset, value) in [largest, added, swapped, compared].into_iter().enumerate() {
                memory[start + 2 * offset..start + 2 * offset + 2]
                    .copy_from_slice(&halves_of(value));
            }
            let start = usize::try_from(256 + lane * 2).unwrap();
            memory[start..start + 2].copy_from_slice(&halves_of(least));
            let after = if sum == compared { swapped } else { sum };
            expected.push(([old, maximum, sum], after.min(least)));
        }
        let flat = [DIM_2D, 0x3];
        let code = assemble(&[
            &[vop2("v_lshlrev_b32", 11, inline(5), v(0))],
            &global("global_load_dwordx4", 11, 0, 0, 3, 0, false),
            &global("global_load_dwordx4", 11, 0, 0, 7, 16, false),
            &[vop2("v_lshlrev_b32", 12, inline(3), v(0))],
            &global("global_load_dwordx2", 12, 0, 0, 13, 1024, false),
            &[vop2("v_and_b32", 1, inline(3), v(0))],
            &[vop2("v_lshrrev_b32", 2, inline(2), v(0))],
            &[sopp("s_waitcnt", 0)],
            &mimg("image_atomic_umax", 3, &[1, 2], [4, 0], flat, true),
            &mimg("image_atomic_add", 5, &[1, 2], [4, 0], flat, true),
            &mimg(
                "image_atomic_cmpswap",
                7,
                &[1, 2],
                [4, 0],
                [DIM_2D, 0xF],
                true,
            ),
            &mimg("image_atomic_umin", 13, &[1, 2], [4, 0], flat, false),
            &[sopp("s_waitcnt", 0)],
            &[vop2("v_lshlrev_b32", 10, inline(2), v(0))],
            &[vop2("v_add_nc_u32", 10, LITERAL, v(10)), 1536],
            &store_at(3, 0),
            &store_at(4, 128),
            &store_at(5, 256),
            &store_at(6, 384),
            &store_at(7, 512),
            &store_at(8, 640),
            &[sopp("s_endpgm", 0)],
        ]);
        let user = assemble(&[&[BASE, 0, 0, 0], &descriptor(3, WRITABLE | UINT)]);
        let images = [Image {
            index: 3,
            texture: &target,
            view: TextureView::Array,
            writable: true,
        }];
        let program = compute(&code, false, 32, 0);
        check_valid(&program);
        let memory = execute(&mut gpu, &program, 1, &user, &memory, &images, &[]);
        let results = |slot: usize| &memory[384 + 32 * slot..416 + 32 * slot];
        let texels = words(&target.download(&mut gpu).unwrap());
        for (lane, (olds, last)) in expected.iter().enumerate() {
            for (step, &old) in olds.iter().enumerate() {
                let found = [results(2 * step)[lane], results(2 * step + 1)[lane]];
                assert_eq!(found, halves_of(old), "old value {step} of lane {lane}");
            }
            assert_eq!(
                texels[2 * lane..2 * lane + 2],
                halves_of(*last),
                "texel {lane}"
            );
        }
    }

    /// Texel coordinates at the centres of a 4 by 4 texture for each lane
    /// of a wave of 32, two dwords a lane, lanes 16 on as lanes 0 on.
    fn centres() -> Vec<u32> {
        let mut memory = vec![0_u32; 64];
        for lane in 0..32_usize {
            let (x, y) = at(lane % 16);
            let (x, y) = (
                f32::from(u8::try_from(x).unwrap()),
                f32::from(u8::try_from(y).unwrap()),
            );
            memory[2 * lane] = ((x + 0.5) / 4.0).to_bits();
            memory[2 * lane + 1] = ((y + 0.5) / 4.0).to_bits();
        }
        memory
    }

    /// The words loading each lane's coordinates from [`centres`] into
    /// `v1` and `v2`, and building a clamping point sampler in `s[16:19]`.
    fn centre_prologue() -> Vec<u32> {
        assemble(&[
            &[vop2("v_lshlrev_b32", 6, inline(3), v(0))],
            &global("global_load_dword", 6, 0, 0, 1, 0, false),
            &global("global_load_dword", 6, 0, 0, 2, 4, false),
            &scalar_literal(16, 0x92),
            &scalar_literal(17, 0x00C0_0000),
            &scalar_literal(18, 0x1400_0000),
            &scalar_literal(19, 0),
            &[sopp("s_waitcnt", 0)],
        ])
    }

    /// A program sampling with an offset register written under the lanes
    /// `s20` keeps, after which `change` changes the lanes by `s21`.
    fn offset_program(change: u32) -> Vec<u32> {
        assemble(&[
            &centre_prologue(),
            &[vop1("v_mov_b32", 7, LITERAL), 0xDEAD],
            &[sop1("s_and_saveexec_b32", 22, 20)],
            &[vop1("v_mov_b32", 3, LITERAL), 0x0101],
            &[change],
            &mimg(
                "image_sample_lz_o",
                7,
                &[3, 1, 2],
                [4, 16],
                [DIM_2D, 1],
                false,
            ),
            &[sopp("s_waitcnt", 0)],
            &[sop1("s_mov_b32", 126, 22)],
            &[vop2("v_lshlrev_b32", 10, inline(2), v(0))],
            &store_at(7, 256),
            &[sopp("s_endpgm", 0)],
        ])
    }

    /// An offset register written under some lanes is the constant it was
    /// given in every lane that samples with it while those lanes only
    /// shrink; once they may grow, its value is not known.
    #[test]
    fn takes_offsets_the_sampling_lanes_hold() {
        let narrowed = compute(
            &offset_program(sop2("s_and_b32", 126, 126, 21)),
            false,
            32,
            0,
        );
        check_valid(&narrowed);
        let saved = sop1("s_and_saveexec_b32", 23, 21);
        let narrowed_again = compute(&offset_program(saved), false, 32, 0);
        check_valid(&narrowed_again);
        let widened = compute(
            &offset_program(sop2("s_or_b32", 126, 126, 21)),
            false,
            32,
            0,
        );
        assert_eq!(
            translate(&widened, &Signatures::default()).map(|_| ()),
            Err(Refusal::Feature("image offsets made at run time"))
        );
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let texture = Texture::new(&gpu, TexelFormat::R32Float, [4, 4, 1], false).unwrap();
        let texels: Vec<u32> = (0..16)
            .map(|texel| sampled(at(texel).0, at(texel).1).to_bits())
            .collect();
        texture.upload(&mut gpu, &bytes(&texels)).unwrap();
        let (kept, narrowing) = (0x00FF_FF0F_u32, 0x0F0F_0F0F_u32);
        let user = assemble(&[
            &[BASE, 0, 0, 0],
            &descriptor(3, FLOAT),
            &[0; 4],
            &[0; 4],
            &[kept, narrowing],
        ]);
        let images = [Image {
            index: 3,
            texture: &texture,
            view: TextureView::Array,
            writable: false,
        }];
        let memory = [centres(), vec![0; 64]].concat();
        for program in [&narrowed, &narrowed_again] {
            let memory = execute(&mut gpu, program, 1, &user, &memory, &images, &[]);
            for lane in 0..32 {
                let (x, y) = at(lane % 16);
                let expected = if (kept & narrowing) >> lane & 1 == 0 {
                    0xDEAD
                } else {
                    sampled((x + 1).min(3), (y + 1).min(3)).to_bits()
                };
                assert_eq!(memory[64 + lane], expected, "lane {lane}");
            }
        }
    }

    /// Gathers take offsets made at run time, six bits signed an axis, the
    /// other bits of the offset dword ignored; a texture 64 texels wide
    /// shows the whole range.
    #[test]
    fn gathers_with_offsets_made_at_run_time() {
        let shifts: [i32; 11] = [-2, -1, 0, 1, 2, 7, -8, 20, -20, 31, -32];
        let offset = |lane: usize| (shifts[lane % 11], shifts[(lane * 3 + 1) % 11] / 8);
        let place = |lane: usize| (16 + lane % 32, lane % 4);
        let field = |value: i32| value.cast_unsigned() & 0x3F;
        let mut memory = vec![0_u32; 352];
        for lane in 0..32 {
            let (x, y) = place(lane);
            let (x, y) = (
                f32::from(u8::try_from(x).unwrap()),
                f32::from(u8::try_from(y).unwrap()),
            );
            memory[2 * lane] = ((x + 0.5) / 64.0).to_bits();
            memory[2 * lane + 1] = ((y + 0.5) / 4.0).to_bits();
            let (dx, dy) = offset(lane);
            memory[64 + lane] = 0xFF00_C0C0 | field(dx) | field(dy) << 8;
        }
        let code = assemble(&[
            &centre_prologue(),
            &[vop2("v_lshlrev_b32", 9, inline(2), v(0))],
            &global("global_load_dword", 9, 0, 0, 3, 256, false),
            &[sopp("s_waitcnt", 0)],
            &mimg(
                "image_gather4_lz_o",
                10,
                &[3, 1, 2],
                [4, 16],
                [DIM_2D, 1],
                false,
            ),
            &[sopp("s_waitcnt", 0)],
            &[vop2("v_lshlrev_b32", 14, inline(4), v(0))],
            &global("global_store_dwordx4", 14, 10, 0, 0, 512, false),
            &[sopp("s_endpgm", 0)],
        ]);
        let program = compute(&code, false, 32, 0);
        check_valid(&program);
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let wide = |x: usize, y: usize| f32::from(u16::try_from(64 * y + x).unwrap()) + 0.5;
        let texture = Texture::new(&gpu, TexelFormat::R32Float, [64, 4, 1], false).unwrap();
        let texels: Vec<u32> = (0..256)
            .map(|texel| wide(texel % 64, texel / 64).to_bits())
            .collect();
        texture.upload(&mut gpu, &bytes(&texels)).unwrap();
        let user = assemble(&[&[BASE, 0, 0, 0], &descriptor(3, FLOAT)]);
        let images = [Image {
            index: 3,
            texture: &texture,
            view: TextureView::Array,
            writable: false,
        }];
        let memory = execute(&mut gpu, &program, 1, &user, &memory, &images, &[]);
        for lane in 0..32 {
            let (x, y) = place(lane);
            let (dx, dy) = offset(lane);
            let left = i32::try_from(x).unwrap() + dx;
            let top = i32::try_from(y).unwrap() + dy;
            let texel = |x: i32, y: i32| {
                let x = usize::try_from(x.clamp(0, 63)).unwrap();
                wide(x, usize::try_from(y.clamp(0, 3)).unwrap()).to_bits()
            };
            let expected = [
                texel(left, top + 1),
                texel(left + 1, top + 1),
                texel(left + 1, top),
                texel(left, top),
            ];
            assert_eq!(
                memory[128 + 4 * lane..132 + 4 * lane],
                expected,
                "lane {lane}"
            );
        }
    }

    /// The low and high dwords of `value`.
    fn halves_of(value: u64) -> [u32; 2] {
        [
            u32::try_from(value & 0xFFFF_FFFF).unwrap(),
            u32::try_from(value >> 32).unwrap(),
        ]
    }

    /// The 64-bit texel lane `lane` of [`halves_of_a_wave_of_64`] starts
    /// with, below or above what its atomic gives.
    fn first_texel(lane: u64) -> u64 {
        if lane.is_multiple_of(3) {
            8 << 32
        } else {
            5 << 32 | 0xFFFF_FFFF
        }
    }

    /// Checks what the program of [`halves_of_a_wave_of_64`] left in
    /// `memory` and the texels `stored`, its four-channel texture holding
    /// `colors`.
    fn check_wave_of_64(memory: &[u32], stored: &[u32], colors: &[f32]) {
        let results = |slot: usize| &memory[256 + 64 * slot..320 + 64 * slot];
        for lane in 0..64 {
            let texel = lane % 16;
            let float = toward_zero(FLOATS[texel]);
            assert_eq!(results(0)[lane], 0xABCD_0000 | float, "float {lane}");
            let channel = |channel: usize| toward_zero(colors[4 * texel + channel]);
            assert_eq!(results(1)[lane], pair(channel(0), channel(1)), "xy {lane}");
            assert_eq!(results(2)[lane], 0x9ABC_0000 | channel(2), "z {lane}");
            let index = u64::try_from(lane).unwrap();
            let old = first_texel(index);
            let found = [results(3)[lane], results(4)[lane]];
            assert_eq!(found, halves_of(old), "old {lane}");
            let largest = old.max(7 << 32 | index);
            assert_eq!(
                stored[2 * lane..2 * lane + 2],
                halves_of(largest),
                "texel {lane}"
            );
        }
    }

    /// In a wave of 64, both halves of each lane get their own 16-bit
    /// results, an odd last one keeping its register's high half, and
    /// their own 64-bit atomics' old values.
    #[test]
    fn halves_of_a_wave_of_64() {
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let made = |format, size: [u32; 2], unordered| {
            Texture::new(&gpu, format, [size[0], size[1], 1], unordered).unwrap()
        };
        let floats = made(TexelFormat::R32Float, [4, 4], false);
        let quads = made(TexelFormat::Rgba32Float, [4, 4], false);
        let target = made(TexelFormat::Rg32Uint, [8, 8], true);
        floats
            .upload(&mut gpu, &bytes(&FLOATS.map(f32::to_bits)))
            .unwrap();
        let colors: Vec<f32> = (0..64_u16)
            .map(|at| (f32::from(at) - 30.0) / 9.0 * 1.000_7)
            .collect();
        let texels: Vec<u32> = colors.iter().map(|value| value.to_bits()).collect();
        quads.upload(&mut gpu, &bytes(&texels)).unwrap();
        let texels: Vec<u32> = (0..64)
            .flat_map(|lane| halves_of(first_texel(lane)))
            .collect();
        target.upload(&mut gpu, &bytes(&texels)).unwrap();
        let mut memory = vec![0_u32; 640];
        for (slot, (index, variant)) in [(3, FLOAT), (4, FLOAT), (5, WRITABLE | UINT)]
            .into_iter()
            .enumerate()
        {
            memory[8 * slot..8 * slot + 8].copy_from_slice(&descriptor(index, variant));
        }
        let code = assemble(&[
            &[vop2("v_and_b32", 1, inline(3), v(0))],
            &[vop2("v_lshrrev_b32", 2, inline(2), v(0))],
            &[vop2("v_and_b32", 2, inline(3), v(2))],
            &[vop2("v_and_b32", 11, inline(7), v(0))],
            &[vop2("v_lshrrev_b32", 12, inline(3), v(0))],
            &[vop1("v_mov_b32", 13, v(0))],
            &[vop1("v_mov_b32", 14, inline(7))],
            &[vop1("v_mov_b32", 3, LITERAL), 0xABCD_0000],
            &[vop1("v_mov_b32", 9, LITERAL), 0x9ABC_0000],
            &[vop2("v_lshlrev_b32", 10, inline(2), v(0))],
            &[vop2("v_add_nc_u32", 10, LITERAL, v(10)), 1024],
            &load_descriptor(4, 0),
            &load_descriptor(12, 32),
            &load_descriptor(20, 64),
            &[sopp("s_waitcnt", 0)],
            &mimg16("image_load", 3, &[1, 2], [4, 0], [DIM_2D, 0x1]),
            &mimg16("image_load", 8, &[1, 2], [12, 0], [DIM_2D, 0x7]),
            &mimg(
                "image_atomic_umax",
                13,
                &[11, 12],
                [20, 0],
                [DIM_2D, 0x3],
                true,
            ),
            &[sopp("s_waitcnt", 0)],
            &store_at(3, 0),
            &store_at(8, 256),
            &store_at(9, 512),
            &store_at(13, 768),
            &store_at(14, 1024),
            &[sopp("s_endpgm", 0)],
        ]);
        let program = compute(&code, true, 64, 0);
        check_valid(&program);
        let images = [(3, &floats, false), (4, &quads, false), (5, &target, true)].map(
            |(index, texture, writable)| Image {
                index,
                texture,
                view: TextureView::Array,
                writable,
            },
        );
        let memory = execute(&mut gpu, &program, 1, &[BASE, 0], &memory, &images, &[]);
        let stored = words(&target.download(&mut gpu).unwrap());
        check_wave_of_64(&memory, &stored, &colors);
    }
}
