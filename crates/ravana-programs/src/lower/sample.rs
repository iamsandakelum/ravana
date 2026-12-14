//! Samples and gathers: texels a sampler filters from the texture view the
//! descriptor names. A pixel program's sample without a level takes it
//! from its quad's derivatives, by its bias and up to its clamp. A compute
//! program's takes it as the console does, from the quad of four lanes its
//! lane is in: the coordinates of the quad's first lane, of the one beside
//! it and of the one below give its gradients, the same in the quad's four
//! lanes, which the host samples along, scaled by two to the bias where
//! there is one, up to its clamp. A coordinate made of thread ids and
//! values alike in every lane changes by a step worked out as it is
//! lowered; any other is read across the host wave, whose quads of lanes
//! are the console's. A program of another stage has no
//! derivatives, so a sample there takes level 0, or its bias as the level,
//! unless it names a level or gradients. The address dwords hold, in order,
//! an offset word, a bias, a comparison's reference, the x and the y
//! gradients, the coordinates, then a level or a clamp; with 16-bit
//! addresses the gradients, the coordinates, the level or clamp and the
//! bias are halves. A cube's coordinates, a face's two and the face, become
//! a direction.

use super::attempt::Attempt;
use super::descriptor::Samplers;
use super::image::{DIMENSION, Shape};
use super::rounded_points::rounds;
use super::steps::{Change, quad_change};
use crate::dxil::op::{Operation, properties};
use crate::dxil::{self, Binary, Cast, Predicate};
use crate::emit::samplers::StaticSampler;
use crate::front::ir::Op;
use crate::isa::fields::Memory;
use crate::native::{Stage, StageIo};
use crate::trace::{Role, Source};

/// Why sampling through a view for writing is refused.
const SAMPLED_UAV: &str = "sampling a UAV";

/// Why a comparison of 16-bit coordinates or of several channels is
/// refused.
const COMPARED_CHANNELS: &str = "a comparison sample of 16-bit coordinates or several channels";

/// Why a cube sample at texel coordinates is refused.
const CUBE_TEXELS: &str = "a cube sample with texel coordinates or a level query";

/// Why a gather of several channels is refused.
const GATHERED_CHANNELS: &str = "a gather of several channels";

/// Why a gather at the level derivatives would give is refused.
const IMPLICIT_GATHER: &str = "a gather with implicit level";

/// Why a gather of an image the host cannot gather from is refused.
const GATHERED_KIND: &str = "a gather of a 1D or 3D image";

/// Why an offset the host cannot take as its constants is refused.
const OFFSET: &str = "a sample offset outside -8..7 or computed";

/// The bits of each axis's offset in an offset word, a byte apart.
const OFFSET_BITS: i64 = 0x3F;

/// The sign bit of an axis's offset.
const OFFSET_SIGN: i64 = 0x20;

/// The offsets the host takes as constants.
const HOST_OFFSETS: std::ops::RangeInclusive<i64> = -8..=7;

/// The texture kind code of a 2D texture.
const FLAT: u32 = 2;

/// A 512th, as a float's bits: the part of a texel a rounded point sample
/// moves up by.
const TEXEL_STEP: u32 = 0x3B00_0000;

/// The element of a texture's dimensions holding its count of levels.
const LEVELS: u32 = 3;

/// The texture kind code of a cube.
const CUBE: u32 = 5;

/// The texture kind code of a volume.
const VOLUME: u32 = 4;

/// The host's filters a sample filtered by hand may name: minification and
/// magnification linear, the levels' either way.
const LINEAR_FILTERS: [u32; 2] = [0x14, 0x15];

/// The host's address mode that wraps.
const WRAP: u32 = 1;

/// The host's address mode that mirrors.
const MIRROR: u32 = 2;

/// The host's address mode that clamps to the edge.
const CLAMP: u32 = 3;

/// The host's address mode that reads the border colour past the edge.
const BORDER: u32 = 4;

/// The host's address mode that mirrors once, then clamps.
const MIRROR_ONCE: u32 = 5;

/// The host's border colour that is opaque black.
const OPAQUE_BLACK: u32 = 1;

/// The host's border colour that is opaque white.
const OPAQUE_WHITE: u32 = 2;

/// The channel of alpha.
const ALPHA: u32 = 3;

/// The texture kind codes of 1D and 2D arrays.
const ARRAYS: [u32; 2] = [6, 7];

/// The texture kind codes the host gathers from: 2D textures and arrays
/// and cubes.
const GATHERED_KINDS: [u32; 3] = [FLAT, CUBE, 7];

/// The bits of the float 1.0.
const ONE: u32 = 0x3F80_0000;

/// The bits of the float -1.0.
const MINUS_ONE: u32 = 0xBF80_0000;

/// The bits of the float 0.5.
const HALF: u32 = 0x3F00_0000;

/// The bits of the float 2.0.
const TWO: u32 = 0x4000_0000;

/// The bits of the float 3.0.
const THREE: u32 = 0x4040_0000;

/// The lanes of a quad of lanes, less one: a lane's quad starts at its
/// index with these bits clear.
const QUAD_LANES: u32 = 3;

/// What a sampling instruction's name says of it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "the parts of a name")]
struct Form {
    /// A gather of one channel of four texels.
    gather: bool,
    /// Compared with a reference: `_c`.
    compare: bool,
    /// Along the gradients it gives: `_d`.
    gradients: bool,
    /// At the level it gives: `_l`.
    level: bool,
    /// At level 0: `_lz`.
    zero: bool,
    /// With a bias: `_b`.
    bias: bool,
    /// With its level clamped: `_cl`.
    clamp: bool,
    /// With an offset word: `_o`.
    offset: bool,
}

/// Where a filtered sample's level comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    /// Level 0.
    Zero,
    /// The level operand.
    Operand,
    /// The bias.
    Bias,
}

/// Where a program's samples without a level take their derivatives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Derivatives {
    /// A pixel program's: the host's quads of pixels, the console's.
    Pixels,
    /// A compute program's: the console's quads of four lanes, whose
    /// coordinates the lanes read across the host wave.
    Lanes,
    /// A program of another stage: none.
    None,
}

/// How the host takes a sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sampling {
    /// Filtered at a level.
    Level(Level),
    /// Filtered at the level the quad's derivatives give, a pixel
    /// program's, by the bias where `biased`.
    Derived {
        /// Whether the bias adds to the level.
        biased: bool,
    },
    /// Filtered along the gradients the coordinates of its quad of four
    /// lanes give, a compute program's, scaled by two to the bias where
    /// `biased`.
    LaneDerived {
        /// Whether the bias scales the gradients.
        biased: bool,
    },
    /// Compared with the reference at level 0.
    Compared,
    /// Compared with the reference at the level the quad's derivatives
    /// give.
    DerivedCompared,
    /// Filtered along the gradients.
    Gradients,
    /// One channel of four texels gathered.
    Gather,
}

impl Form {
    /// The form of the sampling instruction `name`; none for any other.
    fn of(name: &str) -> Option<Self> {
        let (gather, rest) = match name.strip_prefix("image_sample") {
            Some(rest) => (false, rest),
            None => (true, name.strip_prefix("image_gather4")?),
        };
        let mut form = Self {
            gather,
            ..Self::default()
        };
        for part in rest.split('_').filter(|part| !part.is_empty()) {
            let flag = match part {
                "c" => &mut form.compare,
                "d" => &mut form.gradients,
                "l" => &mut form.level,
                "lz" => &mut form.zero,
                "b" => &mut form.bias,
                "cl" => &mut form.clamp,
                "o" => &mut form.offset,
                _ => return None,
            };
            *flag = true;
        }
        Some(form)
    }

    /// How a program whose samples take their derivatives from
    /// `derivatives` takes the sample; none for a form it cannot take,
    /// refused by name.
    ///
    /// # Errors
    ///
    /// Refuses a gather at the level derivatives would give.
    fn sampling(self, derivatives: Derivatives) -> Result<Option<Sampling>, &'static str> {
        if self.gather {
            return match (self.compare || self.bias, self.level || self.zero) {
                (true, _) => Ok(None),
                (false, true) => Ok(Some(Sampling::Gather)),
                (false, false) => Err(IMPLICIT_GATHER),
            };
        }
        let implicit = !(self.gradients || self.level || self.zero);
        if derivatives == Derivatives::Pixels && implicit {
            return Ok(match self {
                Self {
                    compare: true,
                    bias: false,
                    ..
                } => Some(Sampling::DerivedCompared),
                Self { compare: true, .. } => None,
                Self { bias, .. } => Some(Sampling::Derived { biased: bias }),
            });
        }
        if derivatives == Derivatives::Lanes && implicit && !self.compare {
            return Ok(Some(Sampling::LaneDerived { biased: self.bias }));
        }
        Ok(match self {
            Self {
                compare: true,
                zero: true,
                ..
            } => Some(Sampling::Compared),
            Self { compare: true, .. } => None,
            Self {
                gradients: true, ..
            } => Some(Sampling::Gradients),
            Self { level: true, .. } => Some(Sampling::Level(Level::Operand)),
            Self { bias: true, .. } => Some(Sampling::Level(Level::Bias)),
            _ => Some(Sampling::Level(Level::Zero)),
        })
    }
}

/// Where a sampling instruction's operands lie among its address dwords.
#[derive(Debug, Clone, Copy)]
struct Layout {
    /// The dword its x gradients start at, after the offset word, bias and
    /// reference it has.
    gradients: u8,
    /// The dwords each of its two gradients takes.
    gradient_dwords: u8,
    /// The dword its coordinates start at.
    coordinates: u8,
    /// Its axes but an array's slice.
    spatial: u8,
}

impl Layout {
    /// The layout of a sampling instruction of `form` of an image of
    /// `shape`, with 16-bit addresses where `a16`.
    fn of(form: Form, shape: Shape, a16: bool) -> Self {
        let gradients = u8::from(form.offset) + u8::from(form.bias) + u8::from(form.compare);
        let spatial = shape.coordinates - u8::from(ARRAYS.contains(&shape.kind));
        let components = if shape.kind == CUBE { 2 } else { spatial };
        let gradient_dwords = match (form.gradients, a16) {
            (false, _) => 0,
            (true, false) => components,
            (true, true) => components.div_ceil(2),
        };
        Self {
            gradients,
            gradient_dwords,
            coordinates: gradients + 2 * gradient_dwords,
            spatial,
        }
    }
}

/// What a sample asks for: its name's form, how the host takes it, the
/// image's shape, where its operands lie, its data mask, and the gradients
/// its quad of lanes gives where it takes them so.
#[derive(Debug, Clone, Copy)]
struct Request {
    /// Its name's form.
    form: Form,
    /// How the host takes it.
    sampling: Sampling,
    /// The image's shape.
    shape: Shape,
    /// Where its operands lie.
    layout: Layout,
    /// Its data mask, 1 for none.
    mask: u8,
    /// The x and the y gradients of its quad of lanes, undefined past the
    /// image's axes; none for a sample that does not take them.
    gradients: Option<[[dxil::Value; 3]; 2]>,
}

/// What each of the host's sampling operations takes: the texture and the
/// sampler, four coordinates and three offsets.
#[derive(Debug, Clone, Copy)]
struct Inputs {
    /// The texture and the sampler.
    handles: [dxil::Value; 2],
    /// The coordinates, undefined past the image's.
    coordinates: [dxil::Value; 4],
    /// The offsets, undefined past the image's or without any.
    offsets: [dxil::Value; 3],
}

impl Attempt<'_> {
    /// Lowers the sample or gather `op`, whose memory fields are `memory`:
    /// the data mask's channels of the texel filtered, the comparison's
    /// result, or the four texels' channel gathered, written under the
    /// guard.
    ///
    /// # Errors
    ///
    /// Refuses a form the program's stage cannot take by its name, a
    /// gather at an implicit level, of several channels or of a 1D or 3D
    /// image, a comparison of 16-bit coordinates or several channels, a
    /// cube at texel coordinates, sampling a view for writing and an
    /// offset the host cannot take, and whatever the image, the sampler,
    /// the address or the guard cannot have.
    pub(super) fn sample(&mut self, op: &Op, memory: &Memory) -> Result<(), &'static str> {
        let name = op.machine.name();
        let form = Form::of(name).ok_or(name)?;
        let derivatives = match self.native.stage {
            Stage::Ps => Derivatives::Pixels,
            Stage::Cs => Derivatives::Lanes,
            _ => Derivatives::None,
        };
        let sampling = form.sampling(derivatives)?.ok_or(name)?;
        let shape = Shape::of(memory.dim, true).ok_or(DIMENSION)?;
        let mask = memory.dmask.max(1);
        let compared = matches!(sampling, Sampling::Compared | Sampling::DerivedCompared);
        if compared && (memory.flags.a16 || mask.count_ones() > 1) {
            return Err(COMPARED_CHANNELS);
        }
        if form.gather && mask.count_ones() > 1 {
            return Err(GATHERED_CHANNELS);
        }
        if form.gather && !GATHERED_KINDS.contains(&shape.kind) {
            return Err(GATHERED_KIND);
        }
        if shape.kind == CUBE && memory.flags.unorm {
            return Err(CUBE_TEXELS);
        }
        let (texture, unordered) = self.texture(shape, false, properties::FOUR_FLOATS)?;
        if unordered {
            return Err(SAMPLED_UAV);
        }
        let samplers = self.samplers(compared)?;
        let layout = Layout::of(form, shape, memory.flags.a16);
        let coordinates = self.sample_coordinates(op, memory, (shape, layout), texture)?;
        let offsets = self.offsets(op, memory, (shape, layout), form.offset)?;
        let gradients = matches!(sampling, Sampling::LaneDerived { .. })
            .then(|| self.lane_gradients(coordinates, usize::from(layout.spatial)));
        let request = Request {
            form,
            sampling,
            shape,
            layout,
            mask,
            gradients,
        };
        let inputs = |sampler| Inputs {
            handles: [texture, sampler],
            coordinates,
            offsets,
        };
        let channels = match samplers {
            Samplers::One(sampler) => self.sample_channels(op, memory, request, inputs(sampler))?,
            Samplers::Chosen { index, handles } => {
                self.chained(index, &handles, |attempt, sampler| {
                    attempt.sample_channels(op, memory, request, inputs(sampler))
                })?
            }
        };
        let guard = self.guard()?;
        self.image_results(op, memory, &channels, guard)
    }

    /// The channels the sample `op`, whose memory fields are `memory`,
    /// asking for `request`, gives of `inputs`, in the current block.
    ///
    /// # Errors
    ///
    /// Returns why an operand is missing.
    fn sample_channels(
        &mut self,
        op: &Op,
        memory: &Memory,
        request: Request,
        inputs: Inputs,
    ) -> Result<Vec<dxil::Value>, &'static str> {
        let Request {
            form,
            sampling,
            shape,
            layout,
            mask,
            gradients,
        } = request;
        let [texture, _] = inputs.handles;
        Ok(match sampling {
            Sampling::Level(Level::Zero) if self.hand_filtered(shape) => {
                let texel = self.filtered_by_hand(texture, inputs.coordinates);
                (0..4)
                    .filter(|&channel| (mask >> channel) & 1 == 1)
                    .map(|channel| texel[channel])
                    .collect()
            }
            Sampling::Level(level) => {
                let level = match level {
                    Level::Zero => self.float_constant(0),
                    Level::Operand => {
                        self.float_operand(op, memory, layout.coordinates, shape.coordinates)?
                    }
                    Level::Bias => self.float_operand(op, memory, u8::from(form.offset), 0)?,
                };
                let inputs = self.rounded(memory, (shape, layout), inputs, level);
                let texel = self.sample_level(inputs, level);
                self.masked_channels(memory, texel)
            }
            Sampling::Compared => {
                let reference = self.address_dword(op, memory, layout.gradients - 1)?;
                let reference = self.float_of(reference);
                let texel = self.sample_compared(inputs, reference);
                vec![self.out.module.extract(self.current, texel, 0)]
            }
            Sampling::Derived { biased } => {
                let clamp = self.clamp(op, memory, (form, shape, layout))?;
                let texel = if biased {
                    let bias = self.float_operand(op, memory, u8::from(form.offset), 0)?;
                    self.derived(Operation::SampleBias, inputs, &[bias, clamp])
                } else {
                    self.derived(Operation::Sample, inputs, &[clamp])
                };
                self.masked_channels(memory, texel)
            }
            Sampling::DerivedCompared => {
                let reference = self.address_dword(op, memory, layout.gradients - 1)?;
                let reference = self.float_of(reference);
                let clamp = self.clamp(op, memory, (form, shape, layout))?;
                let texel = self.derived(Operation::SampleCmp, inputs, &[reference, clamp]);
                vec![self.out.module.extract(self.current, texel, 0)]
            }
            Sampling::Gradients => {
                let texel = self.along_gradients(op, memory, (form, shape, layout), inputs)?;
                self.masked_channels(memory, texel)
            }
            Sampling::LaneDerived { biased } => {
                let undefined = self.out.module.undef(self.out.types.float);
                let mut gradients = gradients.unwrap_or([[undefined; 3]; 2]);
                if biased {
                    let bias = self.float_operand(op, memory, u8::from(form.offset), 0)?;
                    let scale = self.float_unary(Operation::Exp, bias);
                    let axes = usize::from(layout.spatial);
                    for gradient in &mut gradients {
                        for value in gradient.iter_mut().take(axes) {
                            *value = self.binary(Binary::FMul, *value, scale);
                        }
                    }
                }
                let clamp = self.clamp(op, memory, (form, shape, layout))?;
                let texel = self.sample_gradients(inputs, gradients, clamp);
                self.masked_channels(memory, texel)
            }
            Sampling::Gather => {
                let channel = mask.trailing_zeros();
                if form.level && shape.kind == FLAT {
                    let level =
                        self.float_operand(op, memory, layout.coordinates, shape.coordinates)?;
                    self.gathered_by_hand(inputs, level, channel)
                } else {
                    self.gathered(inputs, channel)
                }
            }
        })
    }

    /// The channels `sample` gives through the sampler at `index` of
    /// `handles`: a chain of blocks testing the index against each but the
    /// last, each arm sampling through its own sampler, the last arm taking
    /// what is left, and each channel a phi of the arms' after them.
    ///
    /// # Errors
    ///
    /// Returns why an arm's sample cannot be had.
    fn chained(
        &mut self,
        index: dxil::Value,
        handles: &[dxil::Value],
        mut sample: impl FnMut(&mut Self, dxil::Value) -> Result<Vec<dxil::Value>, &'static str>,
    ) -> Result<Vec<dxil::Value>, &'static str> {
        let after = self.out.module.block();
        let mut arms = Vec::with_capacity(handles.len());
        for (position, &handle) in (0..).zip(handles) {
            if position + 1 < handles.len() {
                let wanted = self.int(u32::try_from(position).unwrap_or(0));
                let here = self.compare(Predicate::Eq, index, wanted);
                let arm = self.out.module.block();
                let next = self.out.module.block();
                self.out.module.branch(self.current, here, arm, next);
                self.current = arm;
                let channels = sample(self, handle)?;
                arms.push((channels, self.current));
                self.out.module.jump(self.current, after);
                self.current = next;
            } else {
                let channels = sample(self, handle)?;
                arms.push((channels, self.current));
                self.out.module.jump(self.current, after);
            }
        }
        self.current = after;
        let count = arms.first().map_or(0, |(channels, _)| channels.len());
        let float = self.out.types.float;
        let mut joined = Vec::with_capacity(count);
        for channel in 0..count {
            let phi = self.out.module.phi(after, float);
            for (channels, end) in &arms {
                if let Some(&value) = channels.get(channel) {
                    self.out.module.incoming(phi, value, *end);
                }
            }
            joined.push(phi);
        }
        Ok(joined)
    }

    /// Lowers the level query `op`, whose memory fields are `memory`, of a
    /// pixel program: the level the quad's derivatives of its coordinates
    /// give through its sampler, clamped as the sampler clamps it in
    /// channel 0 and not in channel 1, 0 in the others; the data mask's
    /// channels written under the guard.
    ///
    /// # Errors
    ///
    /// Refuses one outside a pixel program by its name, one of a cube or
    /// through a view for writing, and whatever the image, the sampler, the
    /// address or the guard cannot have.
    pub(super) fn level_query(&mut self, op: &Op, memory: &Memory) -> Result<(), &'static str> {
        let name = op.machine.name();
        if self.native.stage != Stage::Ps {
            return Err(name);
        }
        let shape = Shape::of(memory.dim, true).ok_or(DIMENSION)?;
        if shape.kind == CUBE {
            return Err(CUBE_TEXELS);
        }
        let (texture, unordered) = self.texture(shape, false, properties::FOUR_FLOATS)?;
        if unordered {
            return Err(SAMPLED_UAV);
        }
        let sampler = self.sampler(false)?;
        let layout = Layout::of(Form::default(), shape, memory.flags.a16);
        let coordinates = self.sample_coordinates(op, memory, (shape, layout), texture)?;
        let undefined = self.out.module.undef(self.out.types.float);
        let mut spatial = [undefined; 3];
        for (slot, coordinate) in spatial
            .iter_mut()
            .zip(coordinates)
            .take(usize::from(layout.spatial))
        {
            *slot = coordinate;
        }
        let mask = memory.dmask.max(1);
        let mut channels = Vec::new();
        for channel in (0..4).filter(|&channel| (mask >> channel) & 1 == 1) {
            let made = match channel {
                0 | 1 => self.calculated_level([texture, sampler], spatial, channel == 0),
                _ => self.float_constant(0),
            };
            channels.push(made);
        }
        let guard = self.guard()?;
        self.image_results(op, memory, &channels, guard)
    }

    /// The level the quad's derivatives of `coordinates` give through the
    /// texture and sampler `handles`, clamped as the sampler clamps it
    /// where `clamped`, in the current block.
    fn calculated_level(
        &mut self,
        [texture, sampler]: [dxil::Value; 2],
        [x, y, z]: [dxil::Value; 3],
        clamped: bool,
    ) -> dxil::Value {
        let types = self.out.types;
        let float = types.float;
        let function = self.out.module.operation(
            Operation::CalculateLod,
            float,
            float,
            &[types.handle, types.handle, float, float, float, types.bit],
        );
        let clamped = self.out.module.bool(clamped);
        self.out.module.call_operation(
            self.current,
            function,
            Operation::CalculateLod,
            &[texture, sampler, x, y, z, clamped],
        )
    }

    /// Whether a sample at level 0 of an image of `shape` is filtered by
    /// hand: where the switch asks for it, of a volume through one immediate
    /// sampler that filters linearly, with no anisotropy, comparison or
    /// reduction, and clamps on every axis.
    fn hand_filtered(&self, shape: Shape) -> bool {
        if !self.switches.filter_3d || shape.kind != VOLUME {
            return false;
        }
        self.immediate_static().is_some_and(|sampler| {
            LINEAR_FILTERS.contains(&sampler.filter) && sampler.address == [CLAMP; 3]
        })
    }

    /// The static sampler of the one immediate sampler the instruction
    /// being lowered samples through; none for a sampler from a heap or
    /// immediate samplers flow chooses among.
    fn immediate_static(&self) -> Option<StaticSampler> {
        self.immediate_words()
            .map(|words| StaticSampler::decode(words, false))
    }

    /// The console words of the one immediate sampler the instruction being
    /// lowered samples through; none for a sampler from a heap or
    /// immediate samplers flow chooses among.
    fn immediate_words(&self) -> Option<[u32; 4]> {
        let Some(Source::Constant(words)) = self.descriptor(Role::Sampler) else {
            return None;
        };
        words
            .get(..4)
            .and_then(|words| <[u32; 4]>::try_from(words).ok())
    }

    /// `inputs`, a sample at `level` of an image of `shape` whose operands
    /// lie as `layout` says, its coordinates moved up by a 512th of a texel
    /// of the level the host reads, as
    /// [`rounded_points`](super::rounded_points::rounded_points) says, where the
    /// program's point samples move so: at coordinates of the texture's
    /// size of an image that is not a cube, through the one immediate
    /// sampler of the console, which rounds them.
    fn rounded(
        &mut self,
        memory: &Memory,
        (shape, layout): (Shape, Layout),
        inputs: Inputs,
        level: dxil::Value,
    ) -> Inputs {
        if !self.modes.rounded_points || memory.flags.unorm || shape.kind == CUBE {
            return inputs;
        }
        let Some(words) = self
            .immediate_words()
            .filter(|words| rounds(words[0], words[2]))
        else {
            return inputs;
        };
        let [texture, _] = inputs.handles;
        let read = self.level_read(texture, level, &StaticSampler::decode(words, false));
        let size = self.size_of(texture, read);
        let float = self.out.types.float;
        let step = self.float_constant(TEXEL_STEP);
        let mut coordinates = inputs.coordinates;
        for (axis, coordinate) in
            (0..).zip(coordinates.iter_mut().take(usize::from(layout.spatial)))
        {
            let extent = self.out.module.extract(self.current, size, axis);
            let texels = self
                .out
                .module
                .cast(self.current, Cast::UiToFp, extent, float);
            let moved = self.binary(Binary::FDiv, step, texels);
            *coordinate = self.binary(Binary::FAdd, *coordinate, moved);
        }
        Inputs {
            coordinates,
            ..inputs
        }
    }

    /// The level of the texture `texture` a point sample at `level`
    /// through `sampler` reads on the host: the level plus the sampler's
    /// bias, between its finest and coarsest, rounded half up, and no
    /// further than the texture's last level.
    fn level_read(
        &mut self,
        texture: dxil::Value,
        level: dxil::Value,
        sampler: &StaticSampler,
    ) -> dxil::Value {
        let bias = self.float_constant(sampler.mip_lod_bias.to_bits());
        let biased = self.binary(Binary::FAdd, level, bias);
        let coarsest = self.float_constant(sampler.max_lod.to_bits());
        let finest = self.float_constant(sampler.min_lod.to_bits());
        let capped = self.float_binary(Operation::FMin, biased, coarsest);
        let raised = self.float_binary(Operation::FMax, capped, finest);
        let half = self.float_constant(HALF);
        let nearest = self.binary(Binary::FAdd, raised, half);
        let int = self.out.types.int;
        let whole = self
            .out
            .module
            .cast(self.current, Cast::FpToUi, nearest, int);
        let zero = self.int(0);
        let levels = self.size_of(texture, zero);
        let count = self.out.module.extract(self.current, levels, LEVELS);
        let one = self.int(1);
        let last = self.binary(Binary::Sub, count, one);
        self.integer_binary(Operation::UMin, whole, last)
    }

    /// The four channels of the volume `texture` at `coordinates` filtered
    /// by hand at level 0: per axis the coordinate in texels less half a
    /// texel, the texel at its floor and the next, both clamped into the
    /// volume, and the fraction between them; the eight texels blended
    /// along x, then y, then z, each `a + (b - a) × fraction`.
    fn filtered_by_hand(
        &mut self,
        texture: dxil::Value,
        coordinates: [dxil::Value; 4],
    ) -> [dxil::Value; 4] {
        let types = self.out.types;
        let zero = self.int(0);
        let one = self.int(1);
        let half = self.float_constant(HALF);
        let size = self.size_of(texture, zero);
        let mut texels = [[zero; 2]; 3];
        let mut fractions = [half; 3];
        for ((axis, coordinate), (texel, fraction)) in (0..3)
            .zip(coordinates)
            .zip(texels.iter_mut().zip(fractions.iter_mut()))
        {
            let extent = self.out.module.extract(self.current, size, axis);
            let scale = self
                .out
                .module
                .cast(self.current, Cast::UiToFp, extent, types.float);
            let scaled = self.binary(Binary::FMul, coordinate, scale);
            let centred = self.binary(Binary::FSub, scaled, half);
            let floor = self.float_unary(Operation::RoundNi, centred);
            *fraction = self.binary(Binary::FSub, centred, floor);
            let lower = self
                .out
                .module
                .cast(self.current, Cast::FpToSi, floor, types.int);
            let upper = self.binary(Binary::Add, lower, one);
            let last = self.binary(Binary::Sub, extent, one);
            *texel = [self.within(lower, last), self.within(upper, last)];
        }
        let corners: Vec<[dxil::Value; 4]> = (0..8_usize)
            .map(|corner| {
                let at = [0, 1, 2].map(|axis| texels[axis][(corner >> axis) & 1]);
                let texel = self.texture_load(texture, zero, at);
                [0, 1, 2, 3].map(|channel| self.out.module.extract(self.current, texel, channel))
            })
            .collect();
        [0, 1, 2, 3].map(|channel| {
            let mut row: Vec<dxil::Value> = corners.iter().map(|corner| corner[channel]).collect();
            for fraction in fractions {
                row = row
                    .chunks(2)
                    .map(|pair| self.blended(pair[0], pair[1], fraction))
                    .collect();
            }
            row[0]
        })
    }

    /// `a + (b - a) × fraction`, in the current block.
    fn blended(&mut self, a: dxil::Value, b: dxil::Value, fraction: dxil::Value) -> dxil::Value {
        let step = self.binary(Binary::FSub, b, a);
        let part = self.binary(Binary::FMul, step, fraction);
        self.binary(Binary::FAdd, a, part)
    }

    /// The four coordinates of the sampling instruction `op`, whose memory
    /// fields are `memory`, of an image of `shape` laid out as `layout`
    /// through `texture`, as floats, undefined past its own: for texel
    /// coordinates divided by the level-0 size on each axis but a slice,
    /// and a cube's made a direction.
    ///
    /// # Errors
    ///
    /// Returns why an address operand is missing.
    fn sample_coordinates(
        &mut self,
        op: &Op,
        memory: &Memory,
        (shape, layout): (Shape, Layout),
        texture: dxil::Value,
    ) -> Result<[dxil::Value; 4], &'static str> {
        let float = self.out.types.float;
        let undefined = self.out.module.undef(float);
        let mut coordinates = [undefined; 4];
        for (index, slot) in (0..shape.coordinates).zip(coordinates.iter_mut()) {
            *slot = self.float_operand(op, memory, layout.coordinates, index)?;
        }
        if memory.flags.unorm {
            let zero = self.int(0);
            let size = self.size_of(texture, zero);
            for (axis, slot) in (0..u32::from(layout.spatial)).zip(coordinates.iter_mut()) {
                let extent = self.out.module.extract(self.current, size, axis);
                let extent = self
                    .out
                    .module
                    .cast(self.current, Cast::UiToFp, extent, float);
                *slot = self.binary(Binary::FDiv, *slot, extent);
            }
        }
        if shape.kind == CUBE {
            let [across, down, face, _] = coordinates;
            let [x, y, z] = self.direction(across, down, face);
            coordinates = [x, y, z, undefined];
        }
        Ok(coordinates)
    }

    /// The direction a cube's face coordinates `across` and `down`, each 1
    /// to 2 over the face, and the face `face` give: with u = 2 across - 3
    /// and v = 2 down - 3, (1, -v, -u), (-1, -v, u), (u, 1, v), (u, -1, -v),
    /// (u, -v, 1) and (-u, -v, -1) for faces 0 to 5.
    fn direction(
        &mut self,
        across: dxil::Value,
        down: dxil::Value,
        face: dxil::Value,
    ) -> [dxil::Value; 3] {
        let two = self.float_constant(TWO);
        let three = self.float_constant(THREE);
        let [plus_u, plus_v] = [across, down].map(|coordinate| {
            let doubled = self.binary(Binary::FMul, coordinate, two);
            self.binary(Binary::FSub, doubled, three)
        });
        let int = self.out.types.int;
        let face = self.out.module.cast(self.current, Cast::FpToUi, face, int);
        let is = [0, 1, 2, 3, 4, 5].map(|number| {
            let number = self.int(number);
            self.compare(Predicate::Eq, face, number)
        });
        let one = self.float_constant(ONE);
        let minus_one = self.float_constant(MINUS_ONE);
        let minus_u = self.negative(plus_u);
        let minus_v = self.negative(plus_v);
        let across_rest = self.select(is[5], minus_u, plus_u);
        let across_rest = self.select(is[1], minus_one, across_rest);
        let across_rest = self.select(is[0], one, across_rest);
        let up_rest = self.select(is[3], minus_one, minus_v);
        let up_rest = self.select(is[2], one, up_rest);
        let deep_rest = self.select(is[4], one, minus_one);
        let deep_rest = self.select(is[3], minus_v, deep_rest);
        let deep_rest = self.select(is[2], plus_v, deep_rest);
        let deep_rest = self.select(is[1], plus_u, deep_rest);
        let deep_rest = self.select(is[0], minus_u, deep_rest);
        [across_rest, up_rest, deep_rest]
    }

    /// The offsets of the sampling instruction `op`'s offset word, its
    /// first address dword, as the host's constants, on each axis of an
    /// image of `shape` laid out as `layout` but a slice; undefined without
    /// an offset word, on a cube and past those axes. An axis's offset is
    /// six bits, a byte apart from the next. Under a guard the word is what
    /// the lanes the guard holds in read, as only they keep the results.
    ///
    /// # Errors
    ///
    /// Refuses an offset word computed at run time or with an offset
    /// outside -8..7, and returns why the word is missing.
    fn offsets(
        &mut self,
        op: &Op,
        memory: &Memory,
        (shape, layout): (Shape, Layout),
        offset: bool,
    ) -> Result<[dxil::Value; 3], &'static str> {
        let undefined = self.out.module.undef(self.out.types.int);
        let mut offsets = [undefined; 3];
        if !offset || shape.kind == CUBE {
            return Ok(offsets);
        }
        let mut word = self.address_dword(op, memory, 0)?;
        if self.out.module.int_value(word).is_none()
            && let Some(guard) = self.guard().ok().flatten()
        {
            word = self.out.module.chosen_where(word, guard);
        }
        let word = self.out.module.int_value(word).ok_or(OFFSET)?;
        for (axis, slot) in (0..layout.spatial).zip(offsets.iter_mut()) {
            let field = (word >> (8 * axis)) & OFFSET_BITS;
            let signed = (field ^ OFFSET_SIGN) - OFFSET_SIGN;
            if !HOST_OFFSETS.contains(&signed) {
                return Err(OFFSET);
            }
            *slot = self.int(u32::try_from(signed & 0xFFFF_FFFF).map_err(|_| OFFSET)?);
        }
        Ok(offsets)
    }

    /// Operand `index` of the group of address operands from dword `first`
    /// of the image instruction `op`, whose memory fields are `memory`, as
    /// a float: with 16-bit addresses, its half widened.
    ///
    /// # Errors
    ///
    /// Returns why the operand is missing.
    fn float_operand(
        &mut self,
        op: &Op,
        memory: &Memory,
        first: u8,
        index: u8,
    ) -> Result<dxil::Value, &'static str> {
        let operand = self.address_operand(op, memory, first, index)?;
        Ok(if memory.flags.a16 {
            self.widened(operand)
        } else {
            self.float_of(operand)
        })
    }

    /// The texel filtered along the gradients of the sampling instruction
    /// `op` of `form`, whose memory fields are `memory`, of an image of
    /// `shape` laid out as `layout`, its level clamped where the form says;
    /// for a cube, at the level its face gradients give.
    ///
    /// # Errors
    ///
    /// Returns why an address operand is missing.
    fn along_gradients(
        &mut self,
        op: &Op,
        memory: &Memory,
        (form, shape, layout): (Form, Shape, Layout),
        inputs: Inputs,
    ) -> Result<dxil::Value, &'static str> {
        let components = if shape.kind == CUBE {
            2
        } else {
            layout.spatial
        };
        let undefined = self.out.module.undef(self.out.types.float);
        let mut gradients = [[undefined; 3]; 2];
        let starts = [layout.gradients, layout.gradients + layout.gradient_dwords];
        for (gradient, first) in gradients.iter_mut().zip(starts) {
            for (axis, slot) in (0..components).zip(gradient.iter_mut()) {
                *slot = self.float_operand(op, memory, first, axis)?;
            }
        }
        let clamp = if form.clamp {
            Some(self.float_operand(op, memory, layout.coordinates, shape.coordinates)?)
        } else {
            None
        };
        if shape.kind == CUBE {
            let level = self.cube_level(inputs.handles[0], gradients, clamp);
            return Ok(self.sample_level(inputs, level));
        }
        Ok(self.sample_gradients(inputs, gradients, clamp.unwrap_or(undefined)))
    }

    /// The x and the y gradients of the first `axes` of `coordinates` across
    /// the lane's quad of four lanes, in the current block: how each changes
    /// from the quad's first lane to the lane beside it and to the lane below
    /// it, the same in the quad's four lanes; undefined past them. Where a
    /// coordinate is made of thread ids and values alike in every lane, its
    /// steps are worked out as it is lowered; else the coordinates of those
    /// lanes are read across the host wave, whose lanes are a run of 32 of
    /// the console wave's, so its quads of lanes are the console's.
    fn lane_gradients(
        &mut self,
        coordinates: [dxil::Value; 4],
        axes: usize,
    ) -> [[dxil::Value; 3]; 2] {
        let undefined = self.out.module.undef(self.out.types.float);
        let mut gradients = [[undefined; 3]; 2];
        let threads = match &self.native.io {
            StageIo::Compute(dispatch) => Some(dispatch.threads),
            _ => None,
        };
        let float = self.out.types.float;
        let mut quads = None;
        for (axis, &coordinate) in coordinates.iter().enumerate().take(axes.min(3)) {
            let stepped = threads.filter(|_| self.out.module.type_of(coordinate) == float);
            let worked = stepped.and_then(|threads| {
                let block = self.current;
                let module = &mut self.out.module;
                let across = quad_change(module, block, coordinate, (1, threads))?;
                let down = quad_change(module, block, coordinate, (2, threads))?;
                Some([across, down])
            });
            if let Some(steps) = worked {
                for (gradient, change) in gradients.iter_mut().zip(steps) {
                    gradient[axis] = match change {
                        Change::Alike => self.float_constant(0),
                        Change::By(by) => by,
                    };
                }
                continue;
            }
            let [quad, beside, below] = *quads.get_or_insert_with(|| {
                let lane = self.lane_index();
                let quad = self.masked(lane, !QUAD_LANES);
                let one = self.int(1);
                let two = self.int(2);
                [
                    quad,
                    self.binary(Binary::Or, quad, one),
                    self.binary(Binary::Or, quad, two),
                ]
            });
            let bits = self.bits_of(coordinate);
            let [first, across, down] = [quad, beside, below].map(|at| {
                let read = self.read_at(bits, at);
                self.float_of(read)
            });
            gradients[0][axis] = self.binary(Binary::FSub, across, first);
            gradients[1][axis] = self.binary(Binary::FSub, down, first);
        }
        gradients
    }

    /// The level a sample of the cube `texture` along the face gradients
    /// `gradients` takes: log2 of the longer gradient's length in level-0
    /// texels, at least `clamp` where there is one.
    fn cube_level(
        &mut self,
        texture: dxil::Value,
        gradients: [[dxil::Value; 3]; 2],
        clamp: Option<dxil::Value>,
    ) -> dxil::Value {
        let [x, y] = gradients.map(|[s, t, _]| {
            let across = self.binary(Binary::FMul, s, s);
            let down = self.binary(Binary::FMul, t, t);
            let squared = self.binary(Binary::FAdd, across, down);
            self.float_unary(Operation::Sqrt, squared)
        });
        let longest = self.float_binary(Operation::FMax, x, y);
        let zero = self.int(0);
        let size = self.size_of(texture, zero);
        let width = self.out.module.extract(self.current, size, 0);
        let float = self.out.types.float;
        let width = self
            .out
            .module
            .cast(self.current, Cast::UiToFp, width, float);
        let footprint = self.binary(Binary::FMul, longest, width);
        let level = self.float_unary(Operation::Log, footprint);
        match clamp {
            Some(clamp) => self.float_binary(Operation::FMax, level, clamp),
            None => level,
        }
    }

    /// Channel `channel` of the four texels the host gathers for `inputs`,
    /// at level 0.
    fn gathered(&mut self, inputs: Inputs, channel: u32) -> Vec<dxil::Value> {
        let Inputs {
            handles: [texture, sampler],
            coordinates: [c0, c1, c2, c3],
            offsets: [o0, o1, _],
        } = inputs;
        let channel = self.int(channel);
        let texel = self.sampled(
            Operation::TextureGather,
            &[texture, sampler, c0, c1, c2, c3, o0, o1, channel],
        );
        (0..4)
            .map(|component| self.out.module.extract(self.current, texel, component))
            .collect()
    }

    /// Channel `channel` of the four texels of the 2D texture of `inputs` a
    /// bilinear filter would blend at level `level`, at least 0 and rounded
    /// to the nearest even, loaded from that level: the lower and upper
    /// texel on each axis, offset, in the order (lower x, upper y), (upper
    /// x, upper y), (upper x, lower y) and (lower x, lower y). Each axis
    /// takes the texels past the level's edges as the address mode of the
    /// immediate sampler the gather goes through says, as the console's
    /// sampler takes them: wrapped, mirrored, mirrored once or clamped, a
    /// texel past an edge of an axis that takes the border giving the
    /// border colour's channel. With `RAVANA_GATHER_EDGES` at 0, or
    /// through a sampler from a heap or one flow chooses, every axis
    /// clamps to the edge.
    fn gathered_by_hand(
        &mut self,
        inputs: Inputs,
        level: dxil::Value,
        channel: u32,
    ) -> Vec<dxil::Value> {
        let types = self.out.types;
        let nothing = self.float_constant(0);
        let level = self.float_binary(Operation::FMax, level, nothing);
        let level = self.float_unary(Operation::RoundNe, level);
        let level = self
            .out
            .module
            .cast(self.current, Cast::FpToUi, level, types.int);
        let sampler = if self.switches.gather_edges {
            self.immediate_static()
        } else {
            None
        };
        let modes = sampler.map_or([CLAMP; 2], |sampler| {
            [sampler.address[0], sampler.address[1]]
        });
        let [texture, _] = inputs.handles;
        let size = self.size_of(texture, level);
        let half = self.float_constant(HALF);
        let one = self.int(1);
        let mut bounds = [[(one, None); 2]; 2];
        for ((axis, bound), mode) in (0..2).zip(bounds.iter_mut()).zip(modes) {
            let extent = self.out.module.extract(self.current, size, axis);
            let scale = self
                .out
                .module
                .cast(self.current, Cast::UiToFp, extent, types.float);
            let coordinate = inputs.coordinates[axis as usize];
            let scaled = self.binary(Binary::FMul, coordinate, scale);
            let centred = self.binary(Binary::FSub, scaled, half);
            let floor = self.float_unary(Operation::RoundNi, centred);
            let mut lower = self
                .out
                .module
                .cast(self.current, Cast::FpToSi, floor, types.int);
            let offset = inputs.offsets[axis as usize];
            if self.out.module.int_value(offset).is_some() {
                lower = self.binary(Binary::Add, lower, offset);
            }
            let upper = self.binary(Binary::Add, lower, one);
            *bound = [lower, upper].map(|texel| self.addressed(texel, extent, mode));
        }
        let [[lower_x, upper_x], [lower_y, upper_y]] = bounds;
        let border = sampler.map_or(nothing, |sampler| {
            self.border_channel(sampler.border, channel)
        });
        let undefined = self.out.module.undef(types.int);
        [
            (lower_x, upper_y),
            (upper_x, upper_y),
            (upper_x, lower_y),
            (lower_x, lower_y),
        ]
        .map(|((x, past_x), (y, past_y))| {
            let texel = self.texture_load(texture, level, [x, y, undefined]);
            let value = self.out.module.extract(self.current, texel, channel);
            let past = match (past_x, past_y) {
                (Some(across), Some(down)) => Some(self.binary(Binary::Or, across, down)),
                (Some(past), None) | (None, Some(past)) => Some(past),
                (None, None) => None,
            };
            past.map_or(value, |past| self.select(past, border, value))
        })
        .to_vec()
    }

    /// The texel an axis of the host's address mode `mode` reads for the
    /// signed `texel` of a level `extent` texels long, and, for the mode
    /// that takes the border, whether `texel` lies past the level's edges:
    /// wrapped or mirrored into the level, a level of no texels taken as
    /// one long; mirrored once about the level's start and kept within it;
    /// or kept within it.
    fn addressed(
        &mut self,
        texel: dxil::Value,
        extent: dxil::Value,
        mode: u32,
    ) -> (dxil::Value, Option<dxil::Value>) {
        let zero = self.int(0);
        let one = self.int(1);
        let last = self.binary(Binary::Sub, extent, one);
        match mode {
            WRAP | MIRROR => {
                let empty = self.compare(Predicate::Eq, extent, zero);
                let side = self.select(empty, one, extent);
                let period = if mode == WRAP {
                    side
                } else {
                    self.binary(Binary::Add, side, side)
                };
                let rest = self.binary(Binary::SRem, texel, period);
                let below = self.compare(Predicate::SLt, rest, zero);
                let raised = self.binary(Binary::Add, rest, period);
                let turn = self.select(below, raised, rest);
                if mode == WRAP {
                    return (turn, None);
                }
                let back = self.compare(Predicate::SGe, turn, side);
                let end = self.binary(Binary::Sub, period, one);
                let mirrored = self.binary(Binary::Sub, end, turn);
                (self.select(back, mirrored, turn), None)
            }
            MIRROR_ONCE => {
                let below = self.compare(Predicate::SLt, texel, zero);
                let every = self.int(u32::MAX);
                let turned = self.binary(Binary::Xor, texel, every);
                let turned = self.select(below, turned, texel);
                (self.within(turned, last), None)
            }
            BORDER => {
                let below = self.compare(Predicate::SLt, texel, zero);
                let above = self.compare(Predicate::SGt, texel, last);
                let past = self.binary(Binary::Or, below, above);
                (self.within(texel, last), Some(past))
            }
            _ => (self.within(texel, last), None),
        }
    }

    /// Channel `channel` of the host's border colour `colour`: 1 in every
    /// channel of opaque white and in alpha of opaque black, else 0.
    fn border_channel(&mut self, colour: u32, channel: u32) -> dxil::Value {
        let lit = colour == OPAQUE_WHITE || (colour == OPAQUE_BLACK && channel == ALPHA);
        self.float_constant(if lit { ONE } else { 0 })
    }

    /// The signed `texel` kept within 0 and `last`.
    fn within(&mut self, texel: dxil::Value, last: dxil::Value) -> dxil::Value {
        let zero = self.int(0);
        let below = self.compare(Predicate::SLt, texel, zero);
        let low = self.select(below, zero, texel);
        let above = self.compare(Predicate::SGt, low, last);
        self.select(above, last, low)
    }

    /// The clamp of the sampling instruction `op` of `form`, whose memory
    /// fields are `memory`, of an image of `shape` laid out as `layout`: the
    /// operand after the coordinates for `_cl`, else undefined.
    ///
    /// # Errors
    ///
    /// Returns why the operand is missing.
    fn clamp(
        &mut self,
        op: &Op,
        memory: &Memory,
        (form, shape, layout): (Form, Shape, Layout),
    ) -> Result<dxil::Value, &'static str> {
        if form.clamp {
            self.float_operand(op, memory, layout.coordinates, shape.coordinates)
        } else {
            Ok(self.out.module.undef(self.out.types.float))
        }
    }

    /// The texel the host's sampling `operation` with derivatives gives of
    /// `inputs` and the operands after the offsets, `rest`, in the current
    /// block.
    fn derived(
        &mut self,
        operation: Operation,
        inputs: Inputs,
        rest: &[dxil::Value],
    ) -> dxil::Value {
        let Inputs {
            handles: [texture, sampler],
            coordinates: [c0, c1, c2, c3],
            offsets: [o0, o1, o2],
        } = inputs;
        let mut arguments = vec![texture, sampler, c0, c1, c2, c3, o0, o1, o2];
        arguments.extend_from_slice(rest);
        self.sampled(operation, &arguments)
    }

    /// The texel `inputs` filter at level `level`, in the current block.
    fn sample_level(&mut self, inputs: Inputs, level: dxil::Value) -> dxil::Value {
        let Inputs {
            handles: [texture, sampler],
            coordinates: [c0, c1, c2, c3],
            offsets: [o0, o1, o2],
        } = inputs;
        self.sampled(
            Operation::SampleLevel,
            &[texture, sampler, c0, c1, c2, c3, o0, o1, o2, level],
        )
    }

    /// The comparison with `reference` at level 0 of the texel `inputs`
    /// name, in its first channel, in the current block.
    fn sample_compared(&mut self, inputs: Inputs, reference: dxil::Value) -> dxil::Value {
        let Inputs {
            handles: [texture, sampler],
            coordinates: [c0, c1, c2, c3],
            offsets: [o0, o1, o2],
        } = inputs;
        self.sampled(
            Operation::SampleCmpLevelZero,
            &[texture, sampler, c0, c1, c2, c3, o0, o1, o2, reference],
        )
    }

    /// The texel `inputs` filter along the x and y `gradients`, its level
    /// at least `clamp`, in the current block.
    fn sample_gradients(
        &mut self,
        inputs: Inputs,
        [[x0, x1, x2], [y0, y1, y2]]: [[dxil::Value; 3]; 2],
        clamp: dxil::Value,
    ) -> dxil::Value {
        let Inputs {
            handles: [texture, sampler],
            coordinates: [c0, c1, c2, c3],
            offsets: [o0, o1, o2],
        } = inputs;
        self.sampled(
            Operation::SampleGrad,
            &[
                texture, sampler, c0, c1, c2, c3, o0, o1, o2, x0, x1, x2, y0, y1, y2, clamp,
            ],
        )
    }

    /// The four floats the host's sampling `operation` gives of
    /// `arguments`, in the current block.
    fn sampled(&mut self, operation: Operation, arguments: &[dxil::Value]) -> dxil::Value {
        let float = self.out.types.float;
        let texel = self.out.module.result_type(float);
        let parameters: Vec<dxil::Type> = arguments
            .iter()
            .map(|&argument| self.out.module.type_of(argument))
            .collect();
        let function = self
            .out
            .module
            .operation(operation, float, texel, &parameters);
        self.out
            .module
            .call_operation(self.current, function, operation, arguments)
    }
}
