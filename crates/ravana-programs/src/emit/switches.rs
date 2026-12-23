//! The emitter's switches as text sets them: how far a program is tidied
//! and which shortcuts the lowering takes, how many rounds a loop runs
//! before the program gives it up, how far barriers wait, and which forms
//! the ladder tries; the lowering's and the ladder's switches read by
//! name, and the float forms a host takes. A number is decimal or `0x`
//! hexadecimal, spaces around it ignored.

use crate::dxil::Passes;
use crate::dxil::container::Kind;
use crate::emit::early_depth::early_depth_switch;
use crate::emit::screen_effects::ScreenEffects;
use crate::lift::{SeeThrough, Steps};
use crate::lower::options::{AmdForms, LayerForms, LowerSwitches, NodeTests, Programs};

/// The forms a program is given under the compatibility layer by the
/// switch that leaves each out with `0`.
const LAYER_SWITCHES: [(LayerForms, &str); 4] = [
    (LayerForms::ONE_LATCH, "RAVANA_LAYER_ONE_LATCH"),
    (LayerForms::ONE_RETURN, "RAVANA_LAYER_ONE_RETURN"),
    (LayerForms::FLAT_GROUPS, "RAVANA_LAYER_FLAT_GROUPS"),
    (LayerForms::INTEGER_LOADS, "RAVANA_LAYER_INTEGER_LOADS"),
];

/// The AMD card's forms by the switch that leaves each out with `0`.
const AMD_SWITCHES: [(AmdForms, &str); 12] = [
    (AmdForms::SIZE_HANDLES, "RAVANA_AMD_SIZE_HANDLES"),
    (AmdForms::HEAP_FIRST_LANE, "RAVANA_AMD_HEAP_FIRST_LANE"),
    (AmdForms::COHERENT_VIEWS, "RAVANA_AMD_COHERENT_VIEWS"),
    (AmdForms::WHOLE_WAVES, "RAVANA_AMD_WHOLE_WAVES"),
    (AmdForms::BVH_FENCES, "RAVANA_AMD_BVH_FENCES"),
    (AmdForms::JOIN_EDGES, "RAVANA_AMD_JOIN_EDGES"),
    (AmdForms::HALF_WAVES, "RAVANA_AMD_HALF_WAVES"),
    (AmdForms::WRITTEN_VIEWS, "RAVANA_AMD_WRITTEN_VIEWS"),
    (AmdForms::BUFFER_SLOTS, "RAVANA_AMD_BUFFER_SLOTS"),
    (AmdForms::TRIANGLE_QUERIES, "RAVANA_AMD_TRIANGLE_QUERIES"),
    (AmdForms::PLAIN_BRANCHES, "RAVANA_AMD_PLAIN_BRANCHES"),
    (AmdForms::LOOP_EXIT, "RAVANA_AMD_LOOP_EXIT"),
];

/// The float forms an NVIDIA host takes by default, and the bits that
/// mean something there.
const NVIDIA_FLOAT: u32 = 0x17;

/// The float forms an RDNA host takes by default, and the bits that mean
/// something there.
const RDNA_FLOAT: u32 = 15;

/// What the emitter does beyond the plain translation: the clean-up passes
/// in the low five bits, then the lowering's first-lane shortcut, wide
/// loads and constant rows, then the clean-up pass of fixed reads and the
/// gates over work no lane takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Optimisation(u32);

impl Optimisation {
    /// Every pass, the first-lane shortcut, wide loads and constant rows.
    pub const DEFAULT: Self = Self(1023);

    /// The bits that mean something.
    const BITS: u32 = 1023;

    /// The first-lane shortcut's bit.
    const FIRST_LANE: u32 = 32;

    /// The wide loads' bit.
    const WIDE_LOADS: u32 = 64;

    /// The constant rows' bit.
    const CONSTANT_ROWS: u32 = 128;

    /// The setting `text` makes: the default when there is none or it is
    /// no number, bits that mean nothing dropped.
    pub fn parse(text: Option<&str>) -> Self {
        text.and_then(number)
            .map_or(Self::DEFAULT, |bits| Self(bits & Self::BITS))
    }

    /// Its bits.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// The clean-up passes it runs.
    pub const fn passes(self) -> Passes {
        Passes::from_bits(self.0)
    }

    /// Whether a first-lane read of a wave64 program on 32 lanes skips the
    /// round that asks which half has a lane, where every lane runs.
    pub const fn first_lane_shortcut(self) -> bool {
        self.0 & Self::FIRST_LANE != 0
    }

    /// Whether the dwords of one console load are read four per call
    /// instead of one.
    pub const fn wide_loads(self) -> bool {
        self.0 & Self::WIDE_LOADS != 0
    }

    /// Whether a load of constants at a computed byte reads each row its
    /// dwords lie in once, rather than a row a dword.
    pub const fn constant_rows(self) -> bool {
        self.0 & Self::CONSTANT_ROWS != 0
    }

    /// The same without wide loads.
    #[must_use]
    pub const fn without_wide_loads(self) -> Self {
        Self(self.0 & !Self::WIDE_LOADS)
    }

    /// The same without constant rows.
    #[must_use]
    pub const fn without_constant_rows(self) -> Self {
        Self(self.0 & !Self::CONSTANT_ROWS)
    }

    /// The same without the clean-up pass of fixed reads.
    #[must_use]
    pub const fn without_fixed_reads(self) -> Self {
        Self(self.0 & !Passes::FIXED.bits())
    }

    /// The same without the gates over work no lane takes.
    #[must_use]
    pub const fn without_gates(self) -> Self {
        Self(self.0 & !Passes::GATES.bits())
    }
}

/// How many rounds a lane runs a loop, from each entry, before the program
/// gives it up: per stage by default, else one number for every stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LoopLimit(u32);

impl LoopLimit {
    /// The per-stage limits. Set to this value, the limit is still per
    /// stage.
    pub const DEFAULT: Self = Self(1 << 20);

    /// The setting `text` makes: the default when there is none or it is
    /// not a number of at least 1.
    pub fn parse(text: Option<&str>) -> Self {
        text.and_then(number)
            .filter(|&rounds| rounds >= 1)
            .map_or(Self::DEFAULT, Self)
    }

    /// Its value.
    pub const fn value(self) -> u32 {
        self.0
    }

    /// The rounds of a loop in a `kind` program: by default 128 in a pixel
    /// program, 4,096 in a compute program and 256 in the others; else the
    /// value set.
    pub const fn rounds(self, kind: Kind) -> u32 {
        if self.0 != Self::DEFAULT.0 {
            return self.0;
        }
        match kind {
            Kind::Pixel => 128,
            Kind::Compute => 4096,
            Kind::Vertex | Kind::Geometry | Kind::Mesh => 256,
        }
    }
}

/// The lowering's switches as `read` gives each one's text by name:
/// `RAVANA_SHADER_OPT` the optimisation, without wide loads where
/// `RAVANA_WIDE_LOADS` is `0`, without constant rows where
/// `RAVANA_CONSTANT_ROWS` is, without fixed reads where `RAVANA_FIXED_READS`
/// is and without gates where `RAVANA_SKIP_GATES` is;
/// `RAVANA_STRICT_JOINS` and `RAVANA_MESH_OUTPUT_STRICT` on at any
/// value; `RAVANA_F16_NEAREST`, `RAVANA_FILTER_3D`, `RAVANA_FIRSTLANE_OWN`
/// and `RAVANA_SHADOW_PAIRS_OFF` on at `1`; `RAVANA_MESH_RECORDS`,
/// `RAVANA_FOG_TILE_BOUNDS`, `RAVANA_EARLY_DEPTH`, `RAVANA_MESH_COUNTS`
/// and `RAVANA_MESH_EARLY_STORES` on unless `0`;
/// gathers at a level by hand addressing past the level's edges as their
/// immediate sampler says unless `RAVANA_GATHER_EDGES` is `0`;
/// `RAVANA_GROUP_SYNC` how far barriers wait; the atomics of loops fenced
/// unless `RAVANA_LDS_LOOP_ATOMICS` is `0`; the block closing a loop each
/// lane of a console wave leaves on its own taken as one not every lane
/// runs unless `RAVANA_LANE_LOOPS` is `0`; the halves of a console wave
/// alone in its group taking turns at its LDS counters unless
/// `RAVANA_COUNTER_TURNS` is `0`; a first-lane read with no lane in `EXEC`
/// taking lane 0 unless `RAVANA_FIRSTLANE_EMPTY` is `0`; a scalar a skipped
/// region writes read wave-wide after it unless `RAVANA_SKIPPED_SCALARS` is
/// `0`; the tile count and the tiled renderer reading the tile flags as
/// words unless `RAVANA_TILE_WORDS` is `0`; the listed programs' point
/// samples moved onto the console's texel unless `RAVANA_ROUNDED_POINTS` is
/// `0`; the LDS accesses of compute programs whose console waves run as one
/// host wave each fenced where their order matters unless
/// `RAVANA_LDS_WAVE_FENCE` is `0`; first-lane reads of values alike
/// in every lane taken as each lane's own unless `RAVANA_FIRSTLANE_ALIKE` is
/// `0`; console thread numbers claimed from a counter in groups of more than
/// 32 threads of waves of 32 lanes unless `RAVANA_WAVE_BASES` is `0`; group
/// ids taken from folded dispatches unless `RAVANA_INDIRECT_FOLD` is `0`; LDS
/// a group's first thread sets up stored by it wherever its lane is unless
/// `RAVANA_LDS_FIRST_THREAD` is `0`; node tests read their nodes where
/// `RAVANA_BVH_BUILDER` is `1`, as the title's structure builder then runs,
/// or `RAVANA_NODES_MISS` is `0`, and miss otherwise; NaNs and infinities
/// in float colours and in image and typed buffer stores of float work
/// made 0 unless `RAVANA_NAN_SCRUB` is `0`; legacy products whose sign of
/// zero no use shows made as plain products unless `RAVANA_ZERO_SIGNS` is
/// `0`; each descriptor's handle made once where no value moves its place
/// unless `RAVANA_HANDLES_ONCE` is `0`; loops whose rounds their code
/// states left without a round counter unless `RAVANA_COUNTED_LOOPS` is
/// `0`; every walk with a body and every walk splitting its candidates by
/// facing taking the candidates the card shows it, capped, unless
/// `RAVANA_RT_CANDIDATES` is `0`, the traced shadows' programs and the
/// traced V-buffers' 32-bit builds lifted while it is on unless
/// `RAVANA_RT_LIFT_TRACES` is `0`, and while it is `0` the queries of the
/// listed programs whose walks of candidates not
/// opaque hang the card taking every triangle as opaque unless
/// `RAVANA_RT_OPAQUE` is `0`, the walks with a body of those of them
/// `RAVANA_RT_STEPS` lists stepping through their candidates and those
/// of them `RAVANA_RT_SEE_THROUGH` lists stepping through every triangle,
/// their walks without a body splitting them by facing, unless
/// `RAVANA_RT_SEE_THROUGH_STEPS` is `0`, where their walks with a body
/// skip the triangles not opaque instead; the walks with a body keeping
/// each triangle's own opacity of those `RAVANA_RT_STEPS` lists stepping
/// too unless `RAVANA_RT_STEPS_BOUNDED` is `0`; the bodies of stepped
/// walks taking each lane's own value where the console reads a wave's
/// first lane unless `RAVANA_RT_STEPS_OWN_LANES` is `0`; an NVIDIA
/// card's vertex, pixel and mesh programs reading their user data at rows
/// the driver cannot know unless `RAVANA_USER_ZERO` is `0`; each of the
/// compatibility layer's forms unless its switch is `0`; on an AMD card,
/// the pixel programs `RAVANA_AMD_KILLS_LEAVE` names leaving at their
/// kills, pixel programs' helper lanes keeping their own value at a
/// first-lane read unless `RAVANA_AMD_HELPER_LANES` is `0`, and on one of
/// RDNA 2 the programs `RAVANA_AMD_PER_LANE_HEAPS` names, by default the
/// one its driver needs it in, marking every heap index as differing
/// between lanes; and the screen effects whose switches are `0` left out.
/// The loop limit keeps its default, as only a diagnostics build reads it.
pub fn lower_switches(read: impl Fn(&str) -> Option<String>) -> LowerSwitches {
    let one = |name: &str| read(name).as_deref() == Some("1");
    let mut optimisation = Optimisation::parse(read("RAVANA_SHADER_OPT").as_deref());
    if read("RAVANA_WIDE_LOADS").as_deref() == Some("0") {
        optimisation = optimisation.without_wide_loads();
    }
    if read("RAVANA_CONSTANT_ROWS").as_deref() == Some("0") {
        optimisation = optimisation.without_constant_rows();
    }
    if read("RAVANA_FIXED_READS").as_deref() == Some("0") {
        optimisation = optimisation.without_fixed_reads();
    }
    if read("RAVANA_SKIP_GATES").as_deref() == Some("0") {
        optimisation = optimisation.without_gates();
    }
    LowerSwitches {
        optimisation,
        strict_joins: read("RAVANA_STRICT_JOINS").is_some(),
        f16_nearest: one("RAVANA_F16_NEAREST"),
        early_depth: early_depth_switch(read("RAVANA_EARLY_DEPTH").as_deref()),
        filter_3d: one("RAVANA_FILTER_3D"),
        gather_edges: read("RAVANA_GATHER_EDGES").as_deref() != Some("0"),
        mesh_output_strict: read("RAVANA_MESH_OUTPUT_STRICT").is_some(),
        mesh_counts: read("RAVANA_MESH_COUNTS").as_deref() != Some("0"),
        early_stores: read("RAVANA_MESH_EARLY_STORES").as_deref() != Some("0"),
        group_sync: GroupSync::parse(read("RAVANA_GROUP_SYNC").as_deref()),
        loop_atomics: read("RAVANA_LDS_LOOP_ATOMICS").as_deref() != Some("0"),
        firstlane_own: one("RAVANA_FIRSTLANE_OWN"),
        firstlane_alike: read("RAVANA_FIRSTLANE_ALIKE").as_deref() != Some("0"),
        wave_bases: read("RAVANA_WAVE_BASES").as_deref() != Some("0"),
        mesh_records: read("RAVANA_MESH_RECORDS").as_deref() != Some("0"),
        fog_tile_bounds: read("RAVANA_FOG_TILE_BOUNDS").as_deref() != Some("0"),
        shadow_pairs_off: one("RAVANA_SHADOW_PAIRS_OFF"),
        fold_groups: read("RAVANA_INDIRECT_FOLD").as_deref() != Some("0"),
        first_thread_setup: read("RAVANA_LDS_FIRST_THREAD").as_deref() != Some("0"),
        start_masks: read("RAVANA_START_MASKS").as_deref() != Some("0"),
        section_joins: read("RAVANA_SECTION_JOINS").as_deref() != Some("0"),
        nan_scrub: read("RAVANA_NAN_SCRUB").as_deref() != Some("0"),
        zero_signs: read("RAVANA_ZERO_SIGNS").as_deref() != Some("0"),
        unsigned_factors: read("RAVANA_UNSIGNED_FACTORS").as_deref() != Some("0"),
        legacy_plain: read("RAVANA_LEGACY_PLAIN").as_deref() == Some("1"),
        handles_once: read("RAVANA_HANDLES_ONCE").as_deref() != Some("0"),
        counted_loops: read("RAVANA_COUNTED_LOOPS").as_deref() != Some("0"),
        lane_split: read("RAVANA_LANE_SPLIT").as_deref() != Some("0"),
        byte_moves: read("RAVANA_BYTE_MOVES").as_deref() != Some("0"),
        lds_allocation: read("RAVANA_LDS_ALLOCATION").as_deref() != Some("0"),
        lds_inside: read("RAVANA_LDS_INSIDE").as_deref() != Some("0"),
        lds_zero: read("RAVANA_LDS_ZERO").as_deref() != Some("0"),
        lane_loops: read("RAVANA_LANE_LOOPS").as_deref() != Some("0"),
        counter_turns: read("RAVANA_COUNTER_TURNS").as_deref() != Some("0"),
        first_lane_empty: read("RAVANA_FIRSTLANE_EMPTY").as_deref() != Some("0"),
        skipped_scalars: read("RAVANA_SKIPPED_SCALARS").as_deref() != Some("0"),
        tile_words: read("RAVANA_TILE_WORDS").as_deref() != Some("0"),
        rounded_points: read("RAVANA_ROUNDED_POINTS").as_deref() != Some("0"),
        ray_start: read("RAVANA_RAY_START").as_deref() != Some("0"),
        lds_wave_fence: read("RAVANA_LDS_WAVE_FENCE").as_deref() != Some("0"),
        amd: AMD_SWITCHES
            .iter()
            .fold(AmdForms::ALL, |forms, &(form, name)| {
                if read(name).as_deref() == Some("0") {
                    forms.without(form)
                } else {
                    forms
                }
            }),
        layer: LAYER_SWITCHES
            .iter()
            .fold(LayerForms::ALL, |forms, &(form, name)| {
                if read(name).as_deref() == Some("0") {
                    forms.without(form)
                } else {
                    forms
                }
            }),
        candidates: read("RAVANA_RT_CANDIDATES").as_deref() != Some("0"),
        opaque_rays: read("RAVANA_RT_OPAQUE").as_deref() != Some("0"),
        lift_traces: read("RAVANA_RT_LIFT_TRACES").as_deref() != Some("0"),
        see_through: SeeThrough::parse(read("RAVANA_RT_SEE_THROUGH").as_deref()),
        steps: Steps::parse(read("RAVANA_RT_STEPS").as_deref()),
        see_through_steps: read("RAVANA_RT_SEE_THROUGH_STEPS").as_deref() != Some("0"),
        steps_bounded: read("RAVANA_RT_STEPS_BOUNDED").as_deref() != Some("0"),
        steps_own_lanes: read("RAVANA_RT_STEPS_OWN_LANES").as_deref() != Some("0"),
        node_tests: if one("RAVANA_BVH_BUILDER")
            || read("RAVANA_NODES_MISS").as_deref() == Some("0")
        {
            NodeTests::Read
        } else {
            NodeTests::Missed
        },
        user_zero: read("RAVANA_USER_ZERO").as_deref() != Some("0"),
        kills_leave: Programs::parse(read("RAVANA_AMD_KILLS_LEAVE").as_deref()),
        per_lane_heaps: read("RAVANA_AMD_PER_LANE_HEAPS")
            .map_or(Programs::PER_LANE_HEAPS, |text| {
                Programs::parse(Some(&text))
            }),
        helper_lanes: read("RAVANA_AMD_HELPER_LANES").as_deref() != Some("0"),
        effects_out: ScreenEffects::left_out(&read),
        ..LowerSwitches::default()
    }
}

/// The ladder's switches as `read` gives each one's text by name:
/// `RAVANA_WAVE_LOCAL`, `RAVANA_WAVE_WIDE`, `RAVANA_LOOPS_WAVE` and
/// `RAVANA_WAVE_FORMS` as their settings read, the marks unless the
/// last says otherwise; the form without skips
/// with scalars followed tried unless `RAVANA_WAVE_DEEP_SKIPS` is `0`, the
/// exact forms in place of an inexact first emission unless
/// `RAVANA_EXACT_FIRST` is `0`, lane pairs unless `RAVANA_LANE_PAIRS` is
/// `0`, more lane pairs unless `RAVANA_LANE_PAIRS_MORE` is `0`, lane
/// pairs before widening unless `RAVANA_LANE_PAIRS_FIRST` is `0`, the
/// water's volumetrics widened first unless `RAVANA_WATER_WIDE` is `0`,
/// the branches every stripped form leaves out kept only where
/// `RAVANA_SKIPS_KEPT` is `1`, and the sun's cascade shadow renderer
/// replaced only where `RAVANA_CASCADE_LANES` is `1`.
pub fn ladder_switches(read: impl Fn(&str) -> Option<String>) -> LadderSwitches {
    LadderSwitches {
        local: WaveLocal::parse(read("RAVANA_WAVE_LOCAL").as_deref()),
        wide: WaveWide::parse(read("RAVANA_WAVE_WIDE").as_deref()),
        deep_skips: read("RAVANA_WAVE_DEEP_SKIPS").as_deref() != Some("0"),
        loops: LoopsWave::parse(read("RAVANA_LOOPS_WAVE").as_deref()),
        exact_first: read("RAVANA_EXACT_FIRST").as_deref() != Some("0"),
        forms: WaveForms::parse(read("RAVANA_WAVE_FORMS").as_deref()),
        lane_pairs: read("RAVANA_LANE_PAIRS").as_deref() != Some("0"),
        more_pairs: read("RAVANA_LANE_PAIRS_MORE").as_deref() != Some("0"),
        pairs_first: read("RAVANA_LANE_PAIRS_FIRST").as_deref() != Some("0"),
        water_first: read("RAVANA_WATER_WIDE").as_deref() != Some("0"),
        skips_kept: read("RAVANA_SKIPS_KEPT").as_deref() == Some("1"),
        cascade_lanes: read("RAVANA_CASCADE_LANES").as_deref() == Some("1"),
    }
}

/// The switches what records read stands on, each on unless `0`: the
/// address map, the view heaps' images, the fed graphics heap whose sends
/// carry them, and the slots' shader words.
const RECORDS_NEED: [&str; 4] = [
    "RAVANA_ADDRESS_MAP",
    "RAVANA_HEAP_IMAGE",
    "RAVANA_HEAP_FEED",
    "RAVANA_SHADER_WORDS",
];

/// Whether buffers whose records do not read by address are read through
/// the buffer handles their records name
/// ([`crate::lower::options::HostFacts::buffer_handles`]), as `read` gives
/// `RAVANA_BUFFER_HANDLES`: only at `1`, and only where buffers are read
/// through their records.
pub fn buffer_handles(read: impl Fn(&str) -> Option<String>) -> bool {
    buffer_records(&read) && read("RAVANA_BUFFER_HANDLES").as_deref() == Some("1")
}

/// Whether buffers read through a table's entries are read through their
/// records ([`crate::lower::options::HostFacts::buffer_records`]), as
/// `read` gives the switches: `RAVANA_BUFFER_RECORDS` at `1`, with none of
/// what they stand on (`RECORDS_NEED`) at `0`, so the stage turns on
/// whole or not at all.
pub fn buffer_records(read: impl Fn(&str) -> Option<String>) -> bool {
    read("RAVANA_BUFFER_RECORDS").as_deref() == Some("1")
        && RECORDS_NEED
            .iter()
            .all(|name| read(name).as_deref() != Some("0"))
}

/// The views of the address map's run, as `read` gives
/// `RAVANA_ADDRESS_RUN`, a whole number, spaces around it ignored
/// ([`crate::emit::binding::copies_run`]).
pub fn address_run(read: impl Fn(&str) -> Option<String>) -> u32 {
    let asked = read("RAVANA_ADDRESS_RUN").and_then(|text| text.trim().parse::<i64>().ok());
    crate::emit::binding::copies_run(asked)
}

/// Whether textures read through a table's entries take their views from
/// their records ([`crate::lower::options::HostFacts::image_records`]), as
/// `read` gives `RAVANA_IMAGE_RECORDS`: only at `1`, what that stands on
/// read apart ([`images_need`]).
pub fn image_records(read: impl Fn(&str) -> Option<String>) -> bool {
    read("RAVANA_IMAGE_RECORDS").as_deref() == Some("1")
}

/// The float forms an NVIDIA host takes, as `RAVANA_HOST_FLOAT`'s `text`
/// sets them: masked to the bits exact there; all of them when unset or
/// unreadable, none at 0.
pub fn host_float(text: Option<&str>) -> u32 {
    text.and_then(number)
        .map_or(NVIDIA_FLOAT, |bits| bits & NVIDIA_FLOAT)
}

/// The float forms an RDNA host takes, as `RAVANA_RDNA_FLOAT`'s `text`
/// sets them: masked to 15; all of them when unset or unreadable.
pub fn rdna_float(text: Option<&str>) -> u32 {
    text.and_then(number)
        .map_or(RDNA_FLOAT, |bits| bits & RDNA_FLOAT)
}

/// The widest wave programs are lowered for on a card whose waves have
/// `least` to `most` lanes, as `RAVANA_HOST_WAVE`'s `text` asks: a power
/// of two among them, else the most.
pub fn host_wave((least, most): (u32, u32), text: Option<&str>) -> u32 {
    text.and_then(number)
        .filter(|&lanes| lanes.is_power_of_two() && (least..=most).contains(&lanes))
        .unwrap_or(most)
}

/// How far barriers wait for the whole thread group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupSync {
    /// None waits: barriers and meetings only fence.
    Fences,
    /// The title's barriers wait only in blocks every lane runs of a
    /// program no lane can be cut out of at a loop's limit; meetings wait.
    Partly,
    /// Every barrier and meeting waits.
    Every,
}

impl GroupSync {
    /// Every barrier waits.
    pub const DEFAULT: Self = Self::Every;

    /// The setting `text` makes, spaces around it ignored: `0` fences only,
    /// `1` waits partly, anything else or nothing waits everywhere.
    pub fn parse(text: Option<&str>) -> Self {
        match text.map(str::trim) {
            Some("0") => Self::Fences,
            Some("1") => Self::Partly,
            _ => Self::Every,
        }
    }

    /// Whether any barrier waits.
    pub const fn waits(self) -> bool {
        !matches!(self, Self::Fences)
    }
}

/// Whether and how the ladder lowers a program in local waves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WaveLocal {
    /// Never.
    Off,
    /// Only where the allocation idiom is proven; no approximate forms.
    Idiom,
    /// Where the idiom is proven, then where it is not, then with every
    /// mask read per host wave.
    On,
}

impl WaveLocal {
    /// The setting `text` makes: `0` off, `idiom` only where proven,
    /// anything else or nothing on.
    pub fn parse(text: Option<&str>) -> Self {
        match text {
            Some("0") => Self::Off,
            Some("idiom") => Self::Idiom,
            _ => Self::On,
        }
    }
}

/// Which programs the ladder takes branches of by the whole console wave.
/// Widening is exact, but every branch a console wave takes as one costs
/// the two host waves a vote through the memory the group shares between
/// two barriers, so a loop of such branches runs dozens of barriers a
/// round: the light atlas of the particles' sprites, widened, ran one
/// group past the card's two seconds in the story.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WaveWide {
    /// The default order: the programs ruled to be widened first or after
    /// their exact forms are, and every other program stuck after the
    /// approximate local forms is widened last of all.
    Ruled,
    /// Every program in console waves of 64 on a host of 32 that is stuck
    /// otherwise.
    Every,
    /// The scene kernels, the compiler's wave loops of programs it made
    /// natively, programs reading a lane mask as data, and programs left
    /// only with forms that may give a lane otherwise than the console,
    /// where widening them is exact: the others in local waves.
    Scenes,
    /// As [`WaveWide::Scenes`], but programs left only with forms that may
    /// give a lane otherwise than the console are not widened, however
    /// exact: the scene kernels, the whole-wave table and the programs
    /// reading a lane mask as data alone.
    Kernels,
    /// None.
    Never,
    /// Only programs reading a lane mask as data.
    MaskOnly,
    /// Every program in console waves of 64 on a host of 32 that is stuck
    /// or inexact as built is widened as built before any other form, each
    /// branch its console wave takes with no lane left taken by the whole
    /// wave: the console's own branches, to hold other forms to; else the
    /// default order.
    Whole,
}

impl WaveWide {
    /// The setting `text` makes: unset or `ruled` the default order,
    /// `scenes` the earlier one with the scene kernels and the exact
    /// widenings, `kernels` that with the scene kernels alone, `whole` every
    /// program stuck or inexact widened as built first, `1` every program,
    /// `0` none, and anything else only programs reading a lane mask as
    /// data.
    pub fn parse(text: Option<&str>) -> Self {
        match text {
            Some("1") => Self::Every,
            None | Some("ruled") => Self::Ruled,
            Some("scenes") => Self::Scenes,
            Some("kernels") => Self::Kernels,
            Some("whole") => Self::Whole,
            Some("0") => Self::Never,
            Some(_) => Self::MaskOnly,
        }
    }
}

/// Which programs the loop-wide retry takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoopsWave {
    /// None.
    Never,
    /// Compute programs in console waves of 64 on a host of 32.
    Halves,
    /// Every compute program.
    Compute,
}

impl LoopsWave {
    /// The setting `text` makes, spaces around it ignored: `0` none, `2`
    /// every compute program, anything else or nothing those in halves.
    pub fn parse(text: Option<&str>) -> Self {
        match text.map(str::trim) {
            Some("0") => Self::Never,
            Some("2") => Self::Compute,
            _ => Self::Halves,
        }
    }
}

/// The forms of the spec the ladder takes besides its own for console
/// waves of 64 lanes on a host of 32, each on its own or all together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WaveForms {
    /// The allocation idiom's further rules: a place times a plain size by
    /// a 24-bit multiply-add, a guarded write held plain to what reads it
    /// under the same guard, and for the programs whose group shares a
    /// counter in LDS a reservation there.
    pub idiom: bool,
    /// The stripped forms of the programs ruled so keep the branches they
    /// leave out as marks: a console wave with no lane left ends at an
    /// early-out or walks the region inert, and the skips whose loops it
    /// would leave by their ways are left out too. On by default.
    pub marks: bool,
}

impl WaveForms {
    /// Every form.
    pub const ALL: Self = Self {
        idiom: true,
        marks: true,
    };

    /// No form.
    pub const NONE: Self = Self {
        idiom: false,
        marks: false,
    };

    /// The forms taken unless the switch names others: the marks.
    pub const DEFAULT: Self = Self {
        idiom: false,
        marks: true,
    };

    /// The setting `text` makes, spaces around each name ignored: unset,
    /// [`Self::DEFAULT`]; `1` or `all` every form; else the forms of the
    /// names it holds, commas between, `idiom` and `marks`, so none for
    /// `0`, `none` or other names.
    pub fn parse(text: Option<&str>) -> Self {
        let Some(text) = text else {
            return Self::DEFAULT;
        };
        let names: Vec<&str> = text.split(',').map(str::trim).collect();
        if names.iter().any(|&name| matches!(name, "1" | "all")) {
            return Self::ALL;
        }
        Self {
            idiom: names.contains(&"idiom"),
            marks: names.contains(&"marks"),
        }
    }
}

/// The switches the ladder reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches, each one setting"
)]
pub struct LadderSwitches {
    /// Whether and how local waves are tried.
    pub local: WaveLocal,
    /// Which programs are widened.
    pub wide: WaveWide,
    /// Whether the form without skips with scalars followed is tried.
    pub deep_skips: bool,
    /// Which programs take the loop-wide retry.
    pub loops: LoopsWave,
    /// Whether a compute program in console waves of 64 on a host of 32
    /// whose first emission lowers only inexactly takes the first exact of
    /// its forms without early-outs, without skips and in local waves where
    /// the allocation idiom holds.
    pub exact_first: bool,
    /// The spec's forms taken besides the ladder's own.
    pub forms: WaveForms,
    /// Whether the programs ruled to run two console lanes a host thread
    /// do so before any other form, a host wave holding a whole console
    /// wave.
    pub lane_pairs: bool,
    /// Whether the programs paired under their own switch, apart from
    /// lane pairs, run two console lanes a host thread before any other
    /// form.
    pub more_pairs: bool,
    /// Whether every other compute program in console waves of 64 on a
    /// host of 32 that its first emission leaves stuck, or refuses for a
    /// lane mask read as data, runs two console lanes a host thread where
    /// that lowers exact once its exact forms are refused, before it is
    /// widened and before any form that may give a lane otherwise than the
    /// console; a program widened first is widened before them still.
    pub pairs_first: bool,
    /// Whether the water's transmission volumetrics are widened as built
    /// before any other form, their skips taken by the whole console wave.
    pub water_first: bool,
    /// Whether every program's stripped forms keep the branches they leave
    /// out as marks, whatever the spec's forms say, and widening starts
    /// from the program as built, its skips taken by the whole console
    /// wave: no console wave with no lane left runs what its console code
    /// skips.
    pub skips_kept: bool,
    /// Whether the sun's tiled cascade shadow renderer takes its built-in
    /// replacement, a host thread a console lane, where the host takes the
    /// built-in replacements: its translation is then made in the group of
    /// threads the replacement runs, a host thread a console lane, rather
    /// than two console lanes a host thread, and reads its tables' constant
    /// buffers through views, as the replacement does. Off by default: the
    /// sun's shadow mask it wrote lost the shadows of whole palms and bushes
    /// on some frames in play.
    pub cascade_lanes: bool,
}

impl Default for LadderSwitches {
    fn default() -> Self {
        Self {
            local: WaveLocal::On,
            wide: WaveWide::Ruled,
            deep_skips: true,
            loops: LoopsWave::Halves,
            exact_first: true,
            forms: WaveForms::DEFAULT,
            lane_pairs: true,
            more_pairs: true,
            pairs_first: true,
            water_first: true,
            skips_kept: false,
            cascade_lanes: false,
        }
    }
}

/// The number `text` holds, spaces around it ignored: decimal, or
/// hexadecimal after `0x`; none when it holds anything else or more than
/// 32 bits.
fn number(text: &str) -> Option<u32> {
    let text = text.trim();
    match text.strip_prefix("0x") {
        Some(digits) => u32::from_str_radix(digits, 16).ok(),
        None => text.parse().ok(),
    }
}

/// The switches reading textures through their records stands on, each on
/// unless `0`: the slots' shader words, the view heaps' images, the fed
/// graphics heap whose sends carry them, and the address map, whose views
/// the table of Ravana's own views a draw reads the image through holds.
const IMAGES_NEED: [&str; 4] = [
    "RAVANA_SHADER_WORDS",
    "RAVANA_HEAP_IMAGE",
    "RAVANA_HEAP_FEED",
    "RAVANA_ADDRESS_MAP",
];

/// Whether what reading textures through their records stands on is on,
/// as `read` gives the switches (`IMAGES_NEED`): the slots' shader words,
/// the view heaps' images, the fed heap and the address map, each unless
/// `0`; and the handles `RAVANA_HANDLE_SLOTS` asks a region to hold
/// ([`crate::emit::binding::handles_asked`]). With `RAVANA_IMAGE_RECORDS`
/// at `1`, the region laid out where it holds any
/// ([`crate::emit::binding::handle_region`]), the runtime and `ravana warm`
/// tell the translator alike.
pub fn images_need(read: impl Fn(&str) -> Option<String>) -> (bool, u32) {
    let standing = IMAGES_NEED
        .iter()
        .all(|name| read(name).as_deref() != Some("0"));
    let asked = read("RAVANA_HANDLE_SLOTS").and_then(|text| text.trim().parse::<i64>().ok());
    (standing, crate::emit::binding::handles_asked(asked))
}

/// What reading textures through their records stands on, apart from the
/// other switches' tests.
#[cfg(test)]
mod images_need_tests {
    use super::{IMAGES_NEED, images_need};

    /// What reading textures through records stands on is on unless one
    /// of its switches is `0`; the region holds 32,768 handles unless a
    /// whole number asks otherwise, none at or below 0, at most 131,072.
    #[test]
    fn reads_what_image_records_stand_on() {
        let need = |set: &[(&str, &str)]| {
            images_need(|name: &str| {
                set.iter()
                    .find(|&&(held, _)| held == name)
                    .map(|&(_, value)| value.to_owned())
            })
        };
        assert_eq!(need(&[]), (true, 32_768));
        assert_eq!(need(&[("RAVANA_HANDLE_SLOTS", " 4096 ")]), (true, 4_096));
        assert_eq!(need(&[("RAVANA_HANDLE_SLOTS", "many")]), (true, 32_768));
        assert_eq!(need(&[("RAVANA_HANDLE_SLOTS", "0")]), (true, 0));
        assert_eq!(need(&[("RAVANA_HANDLE_SLOTS", "-3")]), (true, 0));
        assert_eq!(need(&[("RAVANA_HANDLE_SLOTS", "999999")]), (true, 1 << 17));
        for name in IMAGES_NEED {
            assert!(!need(&[(name, "0")]).0, "{name}");
            assert!(need(&[(name, "1")]).0, "{name}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GroupSync, LadderSwitches, LoopLimit, LoopsWave, Optimisation, RECORDS_NEED, SeeThrough,
        Steps, WaveForms, WaveLocal, WaveWide, address_run, buffer_records, host_float, host_wave,
        image_records, ladder_switches, lower_switches, rdna_float,
    };
    use crate::dxil::Passes;
    use crate::dxil::container::Kind;

    /// Records are read only with `RAVANA_BUFFER_RECORDS` at `1` and every
    /// switch they stand on left on; any of those at `0` turns them off.
    #[test]
    fn records_turn_on_with_what_they_stand_on() {
        let records = |set: &[(&str, &str)]| {
            buffer_records(|name: &str| {
                set.iter()
                    .find(|&&(held, _)| held == name)
                    .map(|&(_, value)| value.to_owned())
            })
        };
        assert!(!records(&[]));
        assert!(!records(&[("RAVANA_BUFFER_RECORDS", "0")]));
        assert!(!records(&[("RAVANA_BUFFER_RECORDS", "2")]));
        assert!(records(&[("RAVANA_BUFFER_RECORDS", "1")]));
        assert!(records(&[
            ("RAVANA_BUFFER_RECORDS", "1"),
            ("RAVANA_ADDRESS_MAP", "1"),
        ]));
        for name in RECORDS_NEED {
            assert!(
                !records(&[("RAVANA_BUFFER_RECORDS", "1"), (name, "0")]),
                "{name}"
            );
        }
    }

    /// The run is 16,384 views unless set, held to 4,096 to 131,072 and
    /// rounded down to 64; text that is no whole number leaves it unset.
    #[test]
    fn reads_the_address_run() {
        let run = |text: Option<&'static str>| {
            address_run(move |name: &str| {
                assert_eq!(name, "RAVANA_ADDRESS_RUN");
                text.map(str::to_owned)
            })
        };
        assert_eq!(run(None), 16_384);
        assert_eq!(run(Some(" 8192 ")), 8_192);
        assert_eq!(run(Some("8200")), 8_192);
        assert_eq!(run(Some("100")), 4_096);
        assert_eq!(run(Some("1000000")), 1 << 17);
        assert_eq!(run(Some("-5")), 16_384);
        assert_eq!(run(Some("many")), 16_384);
    }

    /// The host wave is the card's widest unless the switch names a power
    /// of two the card's waves can have: an RDNA card's 32 is taken, an
    /// NVIDIA card's 32 keeps 32 whatever is asked.
    #[test]
    fn reads_the_host_wave() {
        let rdna = (32, 64);
        assert_eq!(host_wave(rdna, None), 64);
        assert_eq!(host_wave(rdna, Some(" 32 ")), 32);
        assert_eq!(host_wave(rdna, Some("0x20")), 32);
        assert_eq!(host_wave(rdna, Some("48")), 64);
        assert_eq!(host_wave(rdna, Some("128")), 64);
        assert_eq!(host_wave(rdna, Some("wide")), 64);
        assert_eq!(host_wave((32, 32), Some("64")), 32);
        assert_eq!(host_wave((32, 32), Some("16")), 32);
        assert_eq!(host_wave((0, 0), None), 0);
    }

    /// The optimisation setting is trimmed, decimal or `0x` hexadecimal
    /// and masked to 1,023; unset or unreadable, it is 1,023.
    #[test]
    fn reads_the_optimisation() {
        let cases = [
            (None, 1023),
            (Some("0"), 0),
            (Some(" 1 "), 1),
            (Some("0x1"), 1),
            (Some("127"), 127),
            (Some("0xffffffff"), 1023),
            (Some("on"), 1023),
        ];
        for (text, bits) in cases {
            assert_eq!(Optimisation::parse(text).bits(), bits, "{text:?}");
        }
    }

    /// The low five bits, 256 and 512 are the passes; 32 is the first-lane
    /// shortcut, 64 wide loads and 128 constant rows, all on by default,
    /// wide loads, constant rows, fixed reads and gates each taken out
    /// alone.
    #[test]
    fn names_what_the_bits_turn_on() {
        let default = Optimisation::DEFAULT;
        assert_eq!(default.passes(), Passes::ALL);
        assert!(default.first_lane_shortcut() && default.wide_loads() && default.constant_rows());
        assert!(Optimisation::parse(Some("127")).wide_loads());
        assert!(!Optimisation::parse(Some("127")).constant_rows());
        assert!(!Optimisation::parse(Some("63")).wide_loads());
        assert_eq!(default.without_wide_loads().bits(), 959);
        assert_eq!(default.without_constant_rows().bits(), 895);
        assert_eq!(default.without_fixed_reads().bits(), 767);
        assert_eq!(default.without_gates().bits(), 511);
        let unfixed = default.without_fixed_reads().passes();
        assert!(!unfixed.contains(Passes::FIXED));
        assert!(unfixed.contains(Passes::GATES));
        assert!(!default.without_gates().passes().contains(Passes::GATES));
        let some = Optimisation::parse(Some("0x12"));
        assert_eq!(some.passes(), Passes::LOADS | Passes::FOLD);
        assert!(!some.first_lane_shortcut());
        assert_eq!(Optimisation::parse(Some("0")).passes(), Passes::NONE);
    }

    /// The loop limit is trimmed, decimal or `0x` hexadecimal and at least
    /// 1; anything else is the default.
    #[test]
    fn reads_the_loop_limit() {
        let set = [
            (Some("4096"), 4096),
            (Some(" 0x1000 "), 4096),
            (Some("1"), 1),
        ];
        for (text, rounds) in set {
            assert_eq!(LoopLimit::parse(text).value(), rounds, "{text:?}");
        }
        let unread = [
            None,
            Some(""),
            Some("0"),
            Some("-5"),
            Some("\u{2212}5"),
            Some("lots"),
            Some("0x"),
            Some("4294967296"),
        ];
        for text in unread {
            assert_eq!(LoopLimit::parse(text), LoopLimit::DEFAULT, "{text:?}");
        }
    }

    /// The default limit is per stage, even when set to its own value; any
    /// other value holds for every stage.
    #[test]
    fn limits_loops_per_stage() {
        let kinds = [
            Kind::Pixel,
            Kind::Vertex,
            Kind::Geometry,
            Kind::Compute,
            Kind::Mesh,
        ];
        let rounds = |limit: LoopLimit| kinds.map(|kind| limit.rounds(kind));
        assert_eq!(rounds(LoopLimit::DEFAULT), [128, 256, 256, 4096, 256]);
        assert_eq!(
            rounds(LoopLimit::parse(Some("1048576"))),
            [128, 256, 256, 4096, 256]
        );
        assert_eq!(rounds(LoopLimit::parse(Some("7"))), [7; 5]);
    }

    /// The lowering's switches read by name: the optimisation's number,
    /// without wide loads or constant rows where their own switches are 0,
    /// strict joins and strict mesh outputs at any value, the 16-bit
    /// rounding, the hand filter and the host wave's own first lane only
    /// at 1, the group sync as it reads, the mesh records, the mesh counts
    /// asked for, the mesh outputs stored early, early depth, the
    /// atomics of loops, the first-lane reads of values alike in every
    /// lane, the claimed console thread numbers, folded dispatches, the
    /// first thread's LDS set-up and the gathers' edges on but at 0; node
    /// tests missed unless the structure builder runs or their switch is 0;
    /// the see-through and the stepped walks of the default programs unset,
    /// of the programs listed
    /// when set and of none at 0; the see-through programs stepping but at
    /// 0; nothing set gives the defaults.
    #[test]
    fn reads_the_lowering_switches() {
        let none = lower_switches(|_| None);
        assert_eq!(none, super::LowerSwitches::default());
        let set = lower_switches(|name| {
            Some(String::from(match name {
                "RAVANA_SHADER_OPT" => "0x3",
                "RAVANA_STRICT_JOINS" | "RAVANA_MESH_OUTPUT_STRICT" => "no",
                _ => "1",
            }))
        });
        assert_eq!(set.optimisation.bits(), 3);
        for (name, bits) in [
            ("RAVANA_WIDE_LOADS", 959),
            ("RAVANA_CONSTANT_ROWS", 895),
            ("RAVANA_FIXED_READS", 767),
            ("RAVANA_SKIP_GATES", 511),
        ] {
            let alone = lower_switches(|asked| (asked == name).then(|| String::from("0")));
            assert_eq!(alone.optimisation.bits(), bits, "{name}");
        }
        assert!(set.strict_joins && set.mesh_output_strict);
        assert!(set.f16_nearest && set.early_depth && set.filter_3d);
        assert!(set.firstlane_own && set.firstlane_alike && set.loop_atomics);
        assert!(set.mesh_records && set.mesh_counts && set.early_stores);
        assert_eq!(set.group_sync, GroupSync::Partly);
        let other = lower_switches(|name| (name != "RAVANA_SHADER_OPT").then(|| String::from("2")));
        assert!(!other.f16_nearest && other.early_depth && !other.filter_3d);
        assert!(other.strict_joins && other.loop_atomics && !other.firstlane_own);
        assert!(other.firstlane_alike && other.wave_bases && other.mesh_records);
        assert!(other.mesh_counts && other.early_stores);
        assert_eq!(other.group_sync, GroupSync::Every);
        assert!(set.fold_groups && set.first_thread_setup);
        let off = lower_switches(|_| Some(String::from("0")));
        assert!(!off.loop_atomics && !off.fold_groups && !off.first_thread_setup);
        assert!(!off.early_depth && !off.firstlane_alike && !off.wave_bases);
        assert!(!off.mesh_records && !off.mesh_counts && !off.early_stores);
        assert!(set.gather_edges && other.gather_edges && !off.gather_edges);
        assert_eq!(off.node_tests, super::NodeTests::Read);
        assert_eq!(other.node_tests, super::NodeTests::Missed);
        assert_eq!(set.node_tests, super::NodeTests::Read);
        let built =
            lower_switches(|name| (name == "RAVANA_BVH_BUILDER").then(|| String::from("1")));
        assert_eq!(built.node_tests, super::NodeTests::Read);
        assert_eq!(none.node_tests, super::NodeTests::Missed);
        assert_eq!(off.group_sync, GroupSync::Fences);
        assert!(none.opaque_rays && set.opaque_rays && !off.opaque_rays);
        assert_eq!(none.see_through, SeeThrough::default());
        assert_eq!(off.see_through, SeeThrough::NONE);
        let reflections = 0x41d9_4341_5588_0e8a;
        let listed = lower_switches(|name| {
            (name == "RAVANA_RT_SEE_THROUGH").then(|| format!("{reflections:016x}"))
        });
        assert_eq!(listed.see_through, SeeThrough::of([reflections]));
        assert_eq!(none.steps, Steps::default());
        assert_eq!(off.steps, Steps::NONE);
        let probes = 0x3592_426e_3e91_42d8;
        let stepped =
            lower_switches(|name| (name == "RAVANA_RT_STEPS").then(|| format!("{probes:016x}")));
        assert_eq!(stepped.steps, Steps::of([probes]));
        assert_eq!(stepped.see_through, SeeThrough::default());
        assert!(none.see_through_steps && set.see_through_steps && !off.see_through_steps);
        let skipped =
            lower_switches(|name| (name == "RAVANA_RT_SEE_THROUGH_STEPS").then(|| "0".into()));
        assert!(!skipped.see_through_steps);
        assert_eq!(skipped.see_through, SeeThrough::default());
        assert!(none.steps_bounded && set.steps_bounded && !off.steps_bounded);
        let forced = lower_switches(|name| (name == "RAVANA_RT_STEPS_BOUNDED").then(|| "0".into()));
        assert!(!forced.steps_bounded && forced.see_through_steps);
        assert_eq!(forced.steps, Steps::default());
        assert!(none.steps_own_lanes && set.steps_own_lanes && !off.steps_own_lanes);
        let first =
            lower_switches(|name| (name == "RAVANA_RT_STEPS_OWN_LANES").then(|| "0".into()));
        assert!(!first.steps_own_lanes && first.see_through_steps);
    }

    /// Candidate walks are on unless `RAVANA_RT_CANDIDATES` is `0`, any
    /// other value keeping them; while they are on no query is made opaque,
    /// whatever `RAVANA_RT_OPAQUE` says, and at `0` that switch decides
    /// again.
    #[test]
    fn candidate_walks_are_on_unless_switched_off() {
        let set = |values: &[(&str, &str)]| {
            lower_switches(|name| {
                values
                    .iter()
                    .find(|(asked, _)| *asked == name)
                    .map(|(_, value)| String::from(*value))
            })
        };
        let none = set(&[]);
        assert!(none.candidates && none.opaque_rays && !none.opaque_queries());
        assert!(set(&[("RAVANA_RT_CANDIDATES", "1")]).candidates);
        let off = set(&[("RAVANA_RT_CANDIDATES", "0")]);
        assert!(!off.candidates && off.opaque_queries());
        assert_eq!(
            super::LowerSwitches {
                candidates: true,
                ..off
            },
            super::LowerSwitches::default()
        );
        let both = set(&[("RAVANA_RT_CANDIDATES", "0"), ("RAVANA_RT_OPAQUE", "0")]);
        assert!(!both.candidates && !both.opaque_queries());
        assert!(!set(&[("RAVANA_RT_OPAQUE", "0")]).opaque_queries());
    }

    /// The traced shadows and V-buffers are lifted unless
    /// `RAVANA_RT_LIFT_TRACES` is `0`, any other value keeping them, the
    /// switch changing nothing else.
    #[test]
    fn traces_are_lifted_unless_switched_off() {
        let read = |value: &'static str| {
            lower_switches(move |name| (name == "RAVANA_RT_LIFT_TRACES").then(|| value.into()))
        };
        assert!(lower_switches(|_| None).lift_traces);
        assert!(read("1").lift_traces);
        let off = read("0");
        assert!(!off.lift_traces);
        assert_eq!(
            super::LowerSwitches {
                lift_traces: true,
                ..off
            },
            super::LowerSwitches::default()
        );
    }

    /// The ladder's switches read by name: nothing set gives the defaults;
    /// each set reads as its setting does, the deep skips off only at 0.
    #[test]
    fn reads_the_ladder_switches_by_name() {
        assert_eq!(ladder_switches(|_| None), LadderSwitches::default());
        let set = ladder_switches(|name| {
            Some(String::from(match name {
                "RAVANA_WAVE_LOCAL" => "idiom",
                "RAVANA_LOOPS_WAVE" => "2",
                _ => "0",
            }))
        });
        let expected = LadderSwitches {
            local: WaveLocal::Idiom,
            wide: WaveWide::Never,
            deep_skips: false,
            loops: LoopsWave::Compute,
            exact_first: false,
            forms: WaveForms::NONE,
            lane_pairs: false,
            more_pairs: false,
            pairs_first: false,
            water_first: false,
            skips_kept: false,
            cascade_lanes: false,
        };
        assert_eq!(set, expected);
        let other = ladder_switches(|_| Some(String::from("1")));
        assert_eq!(other.wide, WaveWide::Every);
        assert!(other.deep_skips);
        assert_eq!(other.forms, WaveForms::ALL);
        assert!(other.lane_pairs);
        assert!(other.more_pairs);
        assert!(other.pairs_first);
        assert!(other.water_first);
        assert!(other.skips_kept);
        assert!(other.cascade_lanes);
    }

    /// The sun's cascade shadow renderer is replaced only where
    /// `RAVANA_CASCADE_LANES` is `1`, apart from the lane pairs.
    #[test]
    fn cascade_lanes_are_off_unless_switched_on() {
        assert!(!LadderSwitches::default().cascade_lanes);
        assert!(!ladder_switches(|_| None).cascade_lanes);
        let on =
            ladder_switches(|name| (name == "RAVANA_CASCADE_LANES").then(|| String::from("1")));
        assert!(on.cascade_lanes);
        assert!(on.lane_pairs);
        assert!(on.pairs_first);
    }

    /// The spec's forms: the marks alone unset; none at `0`, `none` or for
    /// names that mean nothing; every one at `1` or `all`; else each one
    /// named, spaces around the names ignored.
    #[test]
    fn reads_the_wave_forms() {
        assert_eq!(WaveForms::parse(None), WaveForms::DEFAULT);
        assert_eq!(WaveForms::DEFAULT, WaveForms::parse(Some("marks")));
        assert_eq!(LadderSwitches::default().forms, WaveForms::DEFAULT);
        assert_eq!(WaveForms::parse(Some("0")), WaveForms::NONE);
        assert_eq!(WaveForms::parse(Some("none")), WaveForms::NONE);
        assert_eq!(WaveForms::parse(Some("other")), WaveForms::NONE);
        assert_eq!(WaveForms::parse(Some("1")), WaveForms::ALL);
        assert_eq!(WaveForms::parse(Some(" all ")), WaveForms::ALL);
        assert_eq!(
            WaveForms::parse(Some("other, idiom ")),
            WaveForms {
                idiom: true,
                ..WaveForms::NONE
            }
        );
        assert_eq!(
            WaveForms::parse(Some("marks")),
            WaveForms {
                marks: true,
                ..WaveForms::NONE
            }
        );
        assert_eq!(WaveForms::parse(Some("pairs")), WaveForms::NONE);
    }

    /// Lane pairs are on unless `RAVANA_LANE_PAIRS` is `0`.
    #[test]
    fn lane_pairs_are_on_unless_switched_off() {
        assert!(LadderSwitches::default().lane_pairs);
        assert!(ladder_switches(|_| None).lane_pairs);
        let off = ladder_switches(|name| (name == "RAVANA_LANE_PAIRS").then(|| String::from("0")));
        assert!(!off.lane_pairs);
        assert!(off.more_pairs);
        assert!(off.pairs_first);
    }

    /// Lane pairs before widening are on unless `RAVANA_LANE_PAIRS_FIRST`
    /// is `0`, apart from both lists of lane pairs.
    #[test]
    fn lane_pairs_first_are_on_unless_switched_off() {
        assert!(LadderSwitches::default().pairs_first);
        assert!(ladder_switches(|_| None).pairs_first);
        let off =
            ladder_switches(|name| (name == "RAVANA_LANE_PAIRS_FIRST").then(|| String::from("0")));
        assert!(!off.pairs_first);
        assert!(off.lane_pairs);
        assert!(off.more_pairs);
    }

    /// The closing blocks of loops each lane leaves on its own count as not
    /// run by every lane unless `RAVANA_LANE_LOOPS` is `0`.
    #[test]
    fn lane_loops_are_on_unless_switched_off() {
        assert!(super::LowerSwitches::default().lane_loops);
        assert!(lower_switches(|_| None).lane_loops);
        let off = lower_switches(|name| (name == "RAVANA_LANE_LOOPS").then(|| String::from("0")));
        assert!(!off.lane_loops);
    }

    /// Textures take their views from their records only where
    /// `RAVANA_IMAGE_RECORDS` is `1`.
    #[test]
    fn image_records_only_at_one() {
        assert!(!image_records(|_| None));
        for (value, on) in [("1", true), ("0", false), ("2", false), ("", false)] {
            let read = |name: &str| (name == "RAVANA_IMAGE_RECORDS").then(|| String::from(value));
            assert_eq!(image_records(read), on, "{value:?}");
        }
    }

    /// The tile count and the tiled renderer read the tile flags as words
    /// unless `RAVANA_TILE_WORDS` is `0`.
    #[test]
    fn tile_words_are_on_unless_switched_off() {
        assert!(super::LowerSwitches::default().tile_words);
        assert!(lower_switches(|_| None).tile_words);
        let off = lower_switches(|name| (name == "RAVANA_TILE_WORDS").then(|| String::from("0")));
        assert!(!off.tile_words);
        assert!(off.skipped_scalars);
    }

    /// A ray's least distance below the least normal float starts at +0 on
    /// every card unless `RAVANA_RAY_START` is `0`.
    #[test]
    fn ray_starts_are_held_unless_switched_off() {
        assert!(super::LowerSwitches::default().ray_start);
        assert!(lower_switches(|_| None).ray_start);
        let off = lower_switches(|name| (name == "RAVANA_RAY_START").then(|| String::from("0")));
        assert!(!off.ray_start);
        assert!(off.rounded_points);
    }

    /// The listed programs' point samples move onto the console's texel
    /// unless `RAVANA_ROUNDED_POINTS` is `0`.
    #[test]
    fn rounded_points_are_on_unless_switched_off() {
        assert!(super::LowerSwitches::default().rounded_points);
        assert!(lower_switches(|_| None).rounded_points);
        let off =
            lower_switches(|name| (name == "RAVANA_ROUNDED_POINTS").then(|| String::from("0")));
        assert!(!off.rounded_points);
        assert!(off.tile_words);
    }

    /// The LDS accesses of a console wave one host wave holds are fenced
    /// where their order matters unless `RAVANA_LDS_WAVE_FENCE` is `0`.
    #[test]
    fn lds_wave_fences_are_on_unless_switched_off() {
        assert!(super::LowerSwitches::default().lds_wave_fence);
        assert!(lower_switches(|_| None).lds_wave_fence);
        let off =
            lower_switches(|name| (name == "RAVANA_LDS_WAVE_FENCE").then(|| String::from("0")));
        assert!(!off.lds_wave_fence);
        assert!(off.rounded_points);
    }

    /// A scalar a skipped region writes is read wave-wide after it unless
    /// `RAVANA_SKIPPED_SCALARS` is `0`.
    #[test]
    fn skipped_scalars_are_on_unless_switched_off() {
        assert!(super::LowerSwitches::default().skipped_scalars);
        assert!(lower_switches(|_| None).skipped_scalars);
        let off =
            lower_switches(|name| (name == "RAVANA_SKIPPED_SCALARS").then(|| String::from("0")));
        assert!(!off.skipped_scalars);
        assert!(off.first_lane_empty);
    }

    /// A first-lane read with no lane in `EXEC` takes the console wave's
    /// lane 0 unless `RAVANA_FIRSTLANE_EMPTY` is `0`.
    #[test]
    fn first_lane_empty_is_on_unless_switched_off() {
        assert!(super::LowerSwitches::default().first_lane_empty);
        assert!(lower_switches(|_| None).first_lane_empty);
        let off =
            lower_switches(|name| (name == "RAVANA_FIRSTLANE_EMPTY").then(|| String::from("0")));
        assert!(!off.first_lane_empty);
        assert!(off.counter_turns);
    }

    /// The raster classification gives no tile its paired-pixel class only
    /// where `RAVANA_SHADOW_PAIRS_OFF` is `1`, apart from the other
    /// switches.
    #[test]
    fn shadow_pairs_are_off_only_with_1() {
        assert!(!super::LowerSwitches::default().shadow_pairs_off);
        assert!(!lower_switches(|_| None).shadow_pairs_off);
        let set = |value: &str| {
            lower_switches(|name| (name == "RAVANA_SHADOW_PAIRS_OFF").then(|| String::from(value)))
        };
        for value in ["0", "2", "on", ""] {
            assert!(!set(value).shadow_pairs_off, "{value:?}");
        }
        let off = set("1");
        assert!(off.shadow_pairs_off);
        assert_eq!(
            super::LowerSwitches {
                shadow_pairs_off: false,
                ..off
            },
            super::LowerSwitches::default()
        );
    }

    /// The fog's tile classifier keeps its tiles inside the grid unless
    /// `RAVANA_FOG_TILE_BOUNDS` is `0`.
    #[test]
    fn fog_tile_bounds_are_on_unless_switched_off() {
        assert!(super::LowerSwitches::default().fog_tile_bounds);
        assert!(lower_switches(|_| None).fog_tile_bounds);
        let off =
            lower_switches(|name| (name == "RAVANA_FOG_TILE_BOUNDS").then(|| String::from("0")));
        assert!(!off.fog_tile_bounds);
        assert!(off.mesh_records);
    }

    /// The halves of a console wave alone in its group take turns at its
    /// LDS counters unless `RAVANA_COUNTER_TURNS` is `0`.
    #[test]
    fn counter_turns_are_on_unless_switched_off() {
        assert!(super::LowerSwitches::default().counter_turns);
        assert!(lower_switches(|_| None).counter_turns);
        let off =
            lower_switches(|name| (name == "RAVANA_COUNTER_TURNS").then(|| String::from("0")));
        assert!(!off.counter_turns);
        assert!(off.lane_loops);
    }

    /// An NVIDIA card's graphics stages read their user data at rows the
    /// driver cannot know unless `RAVANA_USER_ZERO` is `0`; any other value
    /// keeps them so.
    #[test]
    fn hidden_rows_are_on_unless_switched_off() {
        assert!(super::LowerSwitches::default().user_zero);
        assert!(lower_switches(|_| None).user_zero);
        let set = |value: &str| {
            lower_switches(|name| (name == "RAVANA_USER_ZERO").then(|| String::from(value)))
        };
        assert!(!set("0").user_zero);
        assert!(set("1").user_zero);
        assert_eq!(
            super::LowerSwitches {
                user_zero: true,
                ..set("0")
            },
            super::LowerSwitches::default()
        );
    }

    /// Every loop gets one latch under the compatibility layer unless
    /// `RAVANA_LAYER_ONE_LATCH` is `0`, and the host takes it only under
    /// the layer.
    #[test]
    fn one_latch_is_on_unless_switched_off() {
        use crate::lower::options::{HostFacts, LayerForms};
        assert!(lower_switches(|_| None).layer.keeps(LayerForms::ONE_LATCH));
        let set = |value: &str| {
            lower_switches(|name| (name == "RAVANA_LAYER_ONE_LATCH").then(|| String::from(value)))
        };
        assert!(!set("0").layer.keeps(LayerForms::ONE_LATCH));
        assert!(set("1").layer.keeps(LayerForms::ONE_LATCH));
        let windows = HostFacts::default();
        let layered = HostFacts {
            layered: true,
            ..HostFacts::default()
        };
        let on = lower_switches(|_| None);
        assert!(!windows.takes_layer(&on, LayerForms::ONE_LATCH));
        assert!(layered.takes_layer(&on, LayerForms::ONE_LATCH));
        assert!(!layered.takes_layer(&set("0"), LayerForms::ONE_LATCH));
    }

    /// Every return is made in one block under the compatibility layer
    /// unless `RAVANA_LAYER_ONE_RETURN` is `0`, apart from the other forms.
    #[test]
    fn one_return_is_on_unless_switched_off() {
        use crate::lower::options::LayerForms;
        assert!(lower_switches(|_| None).layer.keeps(LayerForms::ONE_RETURN));
        let off =
            lower_switches(|name| (name == "RAVANA_LAYER_ONE_RETURN").then(|| String::from("0")));
        assert!(!off.layer.keeps(LayerForms::ONE_RETURN));
        assert!(off.layer.keeps(LayerForms::ONE_LATCH));
    }

    /// Groups are declared as one row under the compatibility layer unless
    /// `RAVANA_LAYER_FLAT_GROUPS` is `0`, apart from the other forms.
    #[test]
    fn flat_groups_are_on_unless_switched_off() {
        use crate::lower::options::LayerForms;
        assert!(
            lower_switches(|_| None)
                .layer
                .keeps(LayerForms::FLAT_GROUPS)
        );
        let off =
            lower_switches(|name| (name == "RAVANA_LAYER_FLAT_GROUPS").then(|| String::from("0")));
        assert!(!off.layer.keeps(LayerForms::FLAT_GROUPS));
        assert!(
            off.layer
                .keeps(LayerForms::ONE_LATCH.union(LayerForms::ONE_RETURN))
        );
    }

    /// Texel loads of integers are read as integers under the
    /// compatibility layer unless `RAVANA_LAYER_INTEGER_LOADS` is `0`,
    /// apart from the other forms.
    #[test]
    fn integer_loads_are_on_unless_switched_off() {
        use crate::lower::options::LayerForms;
        assert!(
            lower_switches(|_| None)
                .layer
                .keeps(LayerForms::INTEGER_LOADS)
        );
        let off = lower_switches(|name| {
            (name == "RAVANA_LAYER_INTEGER_LOADS").then(|| String::from("0"))
        });
        assert!(!off.layer.keeps(LayerForms::INTEGER_LOADS));
        assert_eq!(
            off.layer,
            LayerForms::ALL.without(LayerForms::INTEGER_LOADS)
        );
    }

    /// More lane pairs are on unless `RAVANA_LANE_PAIRS_MORE` is `0`, apart
    /// from lane pairs.
    #[test]
    fn more_lane_pairs_are_on_unless_switched_off() {
        assert!(LadderSwitches::default().more_pairs);
        assert!(ladder_switches(|_| None).more_pairs);
        let off =
            ladder_switches(|name| (name == "RAVANA_LANE_PAIRS_MORE").then(|| String::from("0")));
        assert!(!off.more_pairs);
        assert!(off.lane_pairs);
    }

    /// The water's volumetrics are widened first unless `RAVANA_WATER_WIDE`
    /// is `0`, apart from the other forms.
    #[test]
    fn water_widening_is_on_unless_switched_off() {
        assert!(LadderSwitches::default().water_first);
        assert!(ladder_switches(|_| None).water_first);
        let off = ladder_switches(|name| (name == "RAVANA_WATER_WIDE").then(|| String::from("0")));
        assert!(!off.water_first);
        assert!(off.more_pairs);
        assert!(off.deep_skips);
    }

    /// The skips are kept only where `RAVANA_SKIPS_KEPT` is `1`, apart
    /// from the spec's forms: unset or `0` gives the forms without them.
    #[test]
    fn skips_are_kept_only_with_1() {
        assert!(!LadderSwitches::default().skips_kept);
        assert!(!ladder_switches(|_| None).skips_kept);
        let set = |value: &'static str| {
            ladder_switches(move |name| (name == "RAVANA_SKIPS_KEPT").then(|| String::from(value)))
        };
        assert!(!set("0").skips_kept);
        let kept = set("1");
        assert!(kept.skips_kept);
        assert_eq!(kept.forms, WaveForms::DEFAULT);
        assert!(kept.water_first);
    }

    /// The host float forms: NVIDIA's all four exact bits by default, masked
    /// to them, none at 0; RDNA's 15 by default, masked to 15.
    #[test]
    fn reads_the_float_forms() {
        assert_eq!(host_float(None), 0x17);
        assert_eq!(host_float(Some("0")), 0);
        assert_eq!(host_float(Some("0xff")), 0x17);
        assert_eq!(host_float(Some(" 3 ")), 3);
        assert_eq!(host_float(Some("all")), 0x17);
        assert_eq!(rdna_float(None), 15);
        assert_eq!(rdna_float(Some("0x1f")), 15);
        assert_eq!(rdna_float(Some("8")), 8);
    }

    /// Barriers wait unless set to 0, which fences only, or 1, which waits
    /// partly; spaces around the value are ignored.
    #[test]
    fn reads_the_group_sync() {
        let cases = [
            (None, GroupSync::Every),
            (Some("2"), GroupSync::Every),
            (Some(" 0 "), GroupSync::Fences),
            (Some("1"), GroupSync::Partly),
            (Some("yes"), GroupSync::Every),
        ];
        for (text, sync) in cases {
            assert_eq!(GroupSync::parse(text), sync, "{text:?}");
        }
        assert!(!GroupSync::Fences.waits() && GroupSync::Partly.waits());
    }

    /// Spec 12 5.1: local waves are off at `0` and only proven at `idiom`;
    /// widening is for the scene kernels unset or at `scenes`, every
    /// program at `1`, none at `0`, else lane masks only; the loop-wide
    /// retry never at `0`, every compute program at `2`, else those in
    /// halves.
    #[test]
    fn reads_the_ladder_switches() {
        assert_eq!(WaveLocal::parse(None), WaveLocal::On);
        assert_eq!(WaveLocal::parse(Some("0")), WaveLocal::Off);
        assert_eq!(WaveLocal::parse(Some("idiom")), WaveLocal::Idiom);
        assert_eq!(WaveLocal::parse(Some("1")), WaveLocal::On);
        assert_eq!(WaveWide::parse(None), WaveWide::Ruled);
        assert_eq!(WaveWide::parse(Some("ruled")), WaveWide::Ruled);
        assert_eq!(WaveWide::parse(Some("1")), WaveWide::Every);
        assert_eq!(WaveWide::parse(Some("scenes")), WaveWide::Scenes);
        assert_eq!(WaveWide::parse(Some("kernels")), WaveWide::Kernels);
        assert_eq!(WaveWide::parse(Some("whole")), WaveWide::Whole);
        assert_eq!(WaveWide::parse(Some("0")), WaveWide::Never);
        assert_eq!(WaveWide::parse(Some("yes")), WaveWide::MaskOnly);
        assert_eq!(LoopsWave::parse(None), LoopsWave::Halves);
        assert_eq!(LoopsWave::parse(Some(" 0 ")), LoopsWave::Never);
        assert_eq!(LoopsWave::parse(Some("2")), LoopsWave::Compute);
        assert_eq!(LoopsWave::parse(Some("1")), LoopsWave::Halves);
    }

    /// Buffers are read through their handles only where
    /// `RAVANA_BUFFER_HANDLES` is `1` and they are read through their
    /// records.
    #[test]
    fn buffer_handles_only_at_one_with_records() {
        let read = |records: &'static str, handles: &'static str| {
            move |name: &str| match name {
                "RAVANA_BUFFER_RECORDS" => Some(String::from(records)),
                "RAVANA_BUFFER_HANDLES" => Some(String::from(handles)),
                _ => None,
            }
        };
        assert!(super::buffer_handles(read("1", "1")));
        for (records, handles) in [("1", "0"), ("1", "2"), ("0", "1"), ("", "1")] {
            assert!(
                !super::buffer_handles(read(records, handles)),
                "{records:?} {handles:?}"
            );
        }
        assert!(!super::buffer_handles(|_| None));
    }
}
