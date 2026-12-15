//! Small programs that show how a card's driver runs Ravana's own: the wave
//! probe's, which write the lanes of their waves, and the self-test's
//! checks, console programs whose translation for the card must store what
//! the console's code would. The wave probe's set the bit of their waves'
//! lane count in a word of their own: compute programs of a group of
//! threads asking a wave size or not, a vertex program whose triangles fall
//! inside or outside the area drawn, a pixel program and a mesh program of
//! 64 threads making nothing. The checks are kept as the console's words,
//! as the encoder that writes them is the tests' alone, and are translated
//! on the runtime's ladder for the options given, a card's run's.

use crate::dxil::op::Operation;
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::dxil::{Block, MeshOutputs, Passes, Predicate};
use crate::emit::binding::ROOT_SPACE;
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::feeder::plain_pixel;
use crate::emit::ladder::Ladder;
use crate::emit::program::{Program, Shape};
use crate::emit::translate::{HostProgram, Options, TranslateError};
use crate::lower::options::LowerModes;
use crate::native::{
    self, Binding, Dispatch, ResourceKind, RootKind, RootParameter, Stage, StageIo,
};
use crate::prepare::prepare;

#[cfg(test)]
mod tests;

/// The code of a bitwise or among DXIL's atomic operations.
const OR: u32 = 2;

/// The threads of a mesh probe's group.
const GROUP: u32 = 64;

/// The root parameter slot of a check's root view, the register its
/// translation reads the view at.
const SLOT: u8 = 1;

/// The user-data dword a check's root view's address starts at.
const VIEW_WORD: u8 = 4;

/// The VGPRs a check's program has.
const VGPRS: u16 = 32;

/// The SGPRs a check's program has.
const SGPRS: u16 = 106;

/// The dwords each thread of a check stores.
pub const STORED: usize = 8;

/// Ors the lane count of the wave running it into word `word` of the root
/// view, in `block` of `program`.
fn write_lanes(program: &mut Program, block: Block, word: u32) {
    let types = program.types;
    let words = program.root_uav(0);
    let count = program
        .module
        .operation(Operation::WaveGetLaneCount, types.int, types.int, &[]);
    let lanes = program
        .module
        .call_operation(block, count, Operation::WaveGetLaneCount, &[]);
    let atomic = program.module.operation(
        Operation::AtomicBinOp,
        types.int,
        types.int,
        &[
            types.handle,
            types.int,
            types.int,
            types.int,
            types.int,
            types.int,
        ],
    );
    let code = program.module.i32(OR);
    let at = program.module.i32(word * 4);
    let undefined = program.module.undef(types.int);
    program.module.call_operation(
        block,
        atomic,
        Operation::AtomicBinOp,
        &[words, code, at, undefined, undefined, lanes],
    );
}

/// The container of a compute probe of `threads` threads a group asking
/// its waves to have `asked` lanes, or not asking, writing word `word`.
pub fn compute(threads: u32, asked: Option<u32>, word: u32) -> Vec<u8> {
    let mut program = Program::new(
        Shape::Compute {
            threads: [threads, 1, 1],
        },
        0,
    );
    program.wave_size = asked;
    let block = program.entry;
    write_lanes(&mut program, block, word);
    program.module.ret(block);
    program.finish(Passes::ALL).container
}

/// The element of a position, which a vertex program writes and a mesh
/// program declares.
fn position() -> Element {
    Element {
        name: String::from("SV_Position"),
        index: 0,
        semantic: Semantic::Position,
        component: Component::F32,
        interpolation: Interpolation::NoPerspective,
        rows: 1,
        columns: 4,
        start: Some((0, 0)),
        used: 0xF,
    }
}

/// The container of a vertex probe: each vertex placed by its id in a
/// triangle covering the area drawn when `covering`, else outside it, so
/// every triangle is clipped; writing word `word` where one is given.
pub fn vertex(covering: bool, word: Option<u32>) -> Vec<u8> {
    let mut program = Program::new(Shape::Vertex, 0);
    let block = program.entry;
    let types = program.types;
    let [low, high, zero, one] =
        [-1.0_f32, 3.0, 0.0, 1.0].map(|value| program.module.f32(value.to_bits()));
    let away = program.module.f32(2.0_f32.to_bits());
    let place = if covering {
        program.inputs = vec![Element {
            name: String::from("SV_VertexID"),
            index: 0,
            semantic: Semantic::VertexId,
            component: Component::U32,
            interpolation: Interpolation::Undefined,
            rows: 1,
            columns: 1,
            start: Some((0, 0)),
            used: 1,
        }];
        let load = program.module.operation(
            Operation::LoadInput,
            types.int,
            types.int,
            &[types.int, types.int, types.byte, types.int],
        );
        let [element, row] = [0, 0].map(|value| program.module.i32(value));
        let column = program.module.i8(0);
        let undefined = program.module.undef(types.int);
        let id = program.module.call_operation(
            block,
            load,
            Operation::LoadInput,
            &[element, row, column, undefined],
        );
        let [second, third] = [1, 2].map(|value| program.module.i32(value));
        let right = program.module.compare(block, Predicate::Eq, id, second);
        let up = program.module.compare(block, Predicate::Eq, id, third);
        [
            program.module.select(block, right, high, low),
            program.module.select(block, up, high, low),
        ]
    } else {
        [away, away]
    };
    program.outputs = vec![position()];
    let store = program.module.operation(
        Operation::StoreOutput,
        types.float,
        types.void,
        &[types.int, types.int, types.byte, types.float],
    );
    let [element, row] = [0, 0].map(|value| program.module.i32(value));
    for (column, value) in (0_u8..).zip([place[0], place[1], zero, one]) {
        let column = program.module.i8(column);
        program.module.call_operation(
            block,
            store,
            Operation::StoreOutput,
            &[element, row, column, value],
        );
    }
    if let Some(word) = word {
        write_lanes(&mut program, block, word);
    }
    program.module.ret(block);
    program.finish(Passes::ALL).container
}

/// The container of a pixel probe writing 0 to its render target and word
/// `word`.
pub fn pixel(word: u32) -> Vec<u8> {
    let mut program = Program::new(Shape::Pixel { early_depth: false }, 0);
    program.outputs = vec![Element {
        name: String::from("SV_Target"),
        index: 0,
        semantic: Semantic::Target,
        component: Component::F32,
        interpolation: Interpolation::Undefined,
        rows: 1,
        columns: 4,
        start: Some((0, 0)),
        used: 0xF,
    }];
    let block = program.entry;
    let types = program.types;
    write_lanes(&mut program, block, word);
    let zero = program.module.f32(0);
    let store = program.module.operation(
        Operation::StoreOutput,
        types.float,
        types.void,
        &[types.int, types.int, types.byte, types.float],
    );
    let [element, row] = [0, 0].map(|value| program.module.i32(value));
    for column in 0..4 {
        let column = program.module.i8(column);
        program.module.call_operation(
            block,
            store,
            Operation::StoreOutput,
            &[element, row, column, zero],
        );
    }
    program.module.ret(block);
    program.finish(Passes::ALL).container
}

/// The container of a mesh probe of 64 threads a group, each placing a
/// vertex of its own outside the area drawn and making no triangle,
/// writing word `word`.
pub fn mesh(word: u32) -> Vec<u8> {
    let mut program = Program::new(
        Shape::Mesh(MeshOutputs {
            threads: [GROUP, 1, 1],
            vertices: GROUP,
            primitives: 1,
            topology: 2,
        }),
        0,
    );
    program.outputs = vec![position()];
    let block = program.entry;
    let types = program.types;
    let counts = program.module.operation(
        Operation::SetMeshOutputCounts,
        types.void,
        types.void,
        &[types.int, types.int],
    );
    let [vertices, triangles] = [GROUP, 0].map(|value| program.module.i32(value));
    program.module.call_operation(
        block,
        counts,
        Operation::SetMeshOutputCounts,
        &[vertices, triangles],
    );
    let flat = program.module.operation(
        Operation::FlattenedThreadIdInGroup,
        types.int,
        types.int,
        &[],
    );
    let thread =
        program
            .module
            .call_operation(block, flat, Operation::FlattenedThreadIdInGroup, &[]);
    let store = program.module.operation(
        Operation::StoreVertexOutput,
        types.float,
        types.void,
        &[types.int, types.int, types.byte, types.float, types.int],
    );
    let [element, row] = [0, 0].map(|value| program.module.i32(value));
    let place = [2.0_f32, 2.0, 0.0, 1.0].map(|value| program.module.f32(value.to_bits()));
    for (column, value) in (0_u8..).zip(place) {
        let column = program.module.i8(column);
        program.module.call_operation(
            block,
            store,
            Operation::StoreVertexOutput,
            &[element, row, column, value, thread],
        );
    }
    write_lanes(&mut program, block, word);
    program.module.ret(block);
    program.finish(Passes::ALL).container
}

/// The container of a pixel program writing 0 to its one render target and
/// no word, which finishes a vertex or mesh probe's pipeline.
pub fn quiet_pixel() -> Vec<u8> {
    plain_pixel().container
}

/// The register space of the root view the probes write their words in,
/// at register 0.
pub const WORDS_SPACE: u32 = ROOT_SPACE;

/// The console's words of [`Check::Lanes`], a compute program of 128
/// threads in console waves of 64 lanes with four root constants in `s0`
/// to `s3` and its root view's address in `s4` and `s5`:
///
/// ```text
/// s_mov_b32 s8, s4 · s_mov_b32 s9, s5 · s_mov_b32 s10, -1
/// s_mov_b32 s11, 0x11014fac
/// v_mul_u32_u24 v6, 3, v0 · v_add_nc_u32 v6, 1, v6
/// v_lshlrev_b32 v7, 5, v0
/// v_mbcnt_lo_u32_b32 v8, -1, 0 · v_mbcnt_hi_u32_b32 v8, -1, v8
/// v_readfirstlane_b32 s21, v6 · v_readlane_b32 s22, v6, 37
/// s_bcnt1_i32_b64 s23, exec
/// v_add_nc_u32 v20, 40, v8 · v_lshlrev_b32 v20, 2, v20
/// ds_bpermute_b32 v14, v20, v6
/// v_cmp_gt_u32 vcc, s0, v8 · s_mov_b64 s[24:25], vcc
/// v_cmp_le_u32 vcc, s0, v8 · s_and_saveexec_b64 s[26:27], vcc
/// v_readfirstlane_b32 s28, v6 · s_mov_b64 exec, s[26:27]
/// v_mov_b32 v10, s21 · v_mov_b32 v11, s22 · v_mov_b32 v12, v8
/// v_mov_b32 v13, s23 · v_mov_b32 v15, s24 · v_mov_b32 v16, s25
/// v_mov_b32 v17, s28
/// buffer_store_dwordx4 v[10:13], v7, s[8:11], 0 offen
/// buffer_store_dwordx4 v[14:17], v7, s[8:11], 0 offen offset:16
/// s_endpgm
/// ```
const LANES_WORDS: [u32; 38] = [
    0xBE88_0304,
    0xBE89_0305,
    0xBE8A_03C1,
    0xBE8B_03FF,
    0x1101_4FAC,
    0x160C_0083,
    0x4A0C_0C81,
    0x340E_0085,
    0xD765_0008,
    0x0001_00C1,
    0xD766_0008,
    0x0002_10C1,
    0x7E2A_0506,
    0xD760_0016,
    0x0001_4B06,
    0xBE97_107E,
    0x4A28_10A8,
    0x3428_2882,
    0xDACC_0000,
    0x0E00_0614,
    0x7D88_1000,
    0xBE98_046A,
    0x7D86_1000,
    0xBE9A_246A,
    0x7E38_0506,
    0xBEFE_041A,
    0x7E14_0215,
    0x7E16_0216,
    0x7E18_0308,
    0x7E1A_0217,
    0x7E1E_0218,
    0x7E20_0219,
    0x7E22_021C,
    0xE078_1000,
    0x8002_0A07,
    0xE078_1010,
    0x8002_0E07,
    0xBF81_0000,
];

/// The console's words of [`Check::Floats`], a compute program of 32
/// threads in console waves of 32 lanes with four root constants in `s0`
/// to `s3`, +0, -0, -2^-30 and a NaN, and its root view's address in `s4`
/// and `s5`:
///
/// ```text
/// s_mov_b32 s8, s4 · s_mov_b32 s9, s5 · s_mov_b32 s10, -1
/// s_mov_b32 s11, 0x11014fac
/// v_lshlrev_b32 v7, 5, v0 · v_mov_b32 v20, s0 · v_mov_b32 v21, s1
/// v_max_f32 v10, s1, v20 · v_max_f32 v11, s0, v21
/// v_min_f32 v12, s0, v21 · v_min_f32 v13, s1, v20
/// v_fract_f32 v14, s2 · v_med3_f32 v15, s3, 0, 1.0
/// v_add_f32 v22, 2.0, v20 · v_med3_f32 v16, v22, 0, 1.0
/// v_add_f32 v23, -2.0, v20 · v_med3_f32 v17, v23, 0, 1.0
/// buffer_store_dwordx4 v[10:13], v7, s[8:11], 0 offen
/// buffer_store_dwordx4 v[14:17], v7, s[8:11], 0 offen offset:16
/// s_endpgm
/// ```
const FLOATS_WORDS: [u32; 26] = [
    0xBE88_0304,
    0xBE89_0305,
    0xBE8A_03C1,
    0xBE8B_03FF,
    0x1101_4FAC,
    0x340E_0085,
    0x7E28_0200,
    0x7E2A_0201,
    0x2014_2801,
    0x2016_2A00,
    0x1E18_2A00,
    0x1E1A_2801,
    0x7E1C_4002,
    0xD557_000F,
    0x03C9_0003,
    0x062C_28F4,
    0xD557_0010,
    0x03C9_0116,
    0x062E_28F5,
    0xD557_0011,
    0x03C9_0117,
    0xE078_1000,
    0x8002_0A07,
    0xE078_1010,
    0x8002_0E07,
    0xBF81_0000,
];

/// The bits of -0.0.
const NEGATIVE_ZERO: u32 = 0x8000_0000;

/// The bits of -2^-30, whose fraction rounds to 1 but for the console's
/// rule.
const TINY_BELOW_ZERO: u32 = 0xB080_0000;

/// The bits of the quiet NaN the floats check takes its median of.
const NAN: u32 = 0x7FC0_0000;

/// The bits of 1.0.
const ONE: u32 = 0x3F80_0000;

/// The bits of the largest float below 1, the console's fraction of a tiny
/// negative value.
const BELOW_ONE: u32 = 0x3F7F_FFFF;

/// The lane of a console wave the lanes check reads by number.
const READ_LANE: u32 = 37;

/// How many lanes on a lane of the lanes check reads by back-permute,
/// within its own half of the console wave.
const PERMUTED: u32 = 40;

/// The lanes of a console wave of 64.
const WAVE: u32 = 64;

/// The lanes below which the lanes check's ballot is set, and from which
/// its narrowed mask runs.
const NARROWED: u32 = 40;

/// A check of the self-test: a console program whose translation for the
/// card, run once, must store what the console's code would.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// Two console waves of 64 lanes read each other's lanes: the first
    /// lane, lane 37, each lane's number and the lanes of the mask, a
    /// back-permute within the lane's half, the 64 bits of a compare's
    /// mask, and the first lane of a narrowed mask.
    Lanes,
    /// Float operations whose host forms the float forms stand for: the
    /// maximum and minimum of zeros of either sign, the fraction of a tiny
    /// negative value, and medians of a value and two constants.
    Floats,
}

impl Check {
    /// Every check, in the order the doctor shows them.
    pub const ALL: [Self; 2] = [Self::Lanes, Self::Floats];

    /// The console's words.
    const fn words(self) -> &'static [u32] {
        match self {
            Self::Lanes => &LANES_WORDS,
            Self::Floats => &FLOATS_WORDS,
        }
    }

    /// Whether its console waves have 64 lanes, and the threads of its one
    /// group.
    const fn shape(self) -> (bool, u32) {
        match self {
            Self::Lanes => (true, 2 * WAVE),
            Self::Floats => (false, 32),
        }
    }

    /// Its root constants, `s0` to `s3`.
    pub const fn constants(self) -> [u32; 4] {
        match self {
            Self::Lanes => [NARROWED, 0, 0, 0],
            Self::Floats => [0, NEGATIVE_ZERO, TINY_BELOW_ZERO, NAN],
        }
    }

    /// The words its root view holds: [`STORED`] for each thread.
    pub const fn stored_words(self) -> usize {
        self.shape().1 as usize * STORED
    }

    /// The register and register space every check's translation reads its
    /// root view at.
    pub fn view() -> (u32, u32) {
        (u32::from(SLOT), ROOT_SPACE)
    }

    /// The console's program.
    fn native(self) -> native::Program {
        let (wave64, threads) = self.shape();
        native::Program {
            stage: Stage::Cs,
            wave64,
            vgprs: VGPRS,
            sgprs: SGPRS,
            lds_bytes: 0,
            layout: vec![
                RootParameter {
                    kind: RootKind::Constants,
                    table_offset: 0,
                    dwords: 4,
                    base_register: 0,
                    user_data: 0,
                    slot: 0,
                },
                RootParameter {
                    kind: RootKind::Descriptor,
                    table_offset: 0,
                    dwords: 2,
                    base_register: 0,
                    user_data: VIEW_WORD,
                    slot: SLOT,
                },
            ],
            bindings: vec![Binding {
                kind: ResourceKind::Uav,
                root: RootKind::Descriptor,
                table_offset: 0,
                lower_bound: 0,
                stride: 1,
                descriptor_dwords: 4,
                user_data: VIEW_WORD,
                slot: SLOT,
            }],
            io: StageIo::Compute(Dispatch {
                rsrc2: 6 << 1,
                threads: [threads, 1, 1],
            }),
            code: self
                .words()
                .iter()
                .flat_map(|word| word.to_le_bytes())
                .collect(),
        }
    }

    /// Its program translated for `options` as a run's translator
    /// translates the game's: readied by the front end, then lowered on the
    /// ladder.
    ///
    /// # Errors
    ///
    /// Returns the front end's error or the ladder's refusal.
    pub fn translated(self, options: &Options) -> Result<HostProgram, TranslateError> {
        let native = self.native();
        let prepared = prepare(&native)?;
        let ladder = Ladder {
            native: &native,
            signatures: &ConsoleSignatures::default(),
            options,
            digest: [0; 16],
            key: 0,
            accc_only: false,
            modes: LowerModes::default(),
        };
        ladder.run(&prepared).0.map_err(TranslateError::from)
    }

    /// The words the console's code stores.
    pub fn wanted(self) -> Vec<u32> {
        let (_, threads) = self.shape();
        (0..threads)
            .flat_map(|thread| match self {
                Self::Lanes => lanes_of(thread),
                Self::Floats => FLOATS_STORED,
            })
            .collect()
    }

    /// The names of the parts of it whose words in `got` differ from the
    /// console's, in order, each once; none where every word is the
    /// console's. Words missing differ.
    pub fn differing(self, got: &[u32]) -> Vec<&'static str> {
        let names = match self {
            Self::Lanes => &LANES_PARTS,
            Self::Floats => &FLOATS_PARTS,
        };
        let wanted = self.wanted();
        let mut differing: Vec<&'static str> = Vec::new();
        for (at, want) in wanted.iter().enumerate() {
            let name = names[at % STORED];
            if got.get(at) != Some(want) && !differing.contains(&name) {
                differing.push(name);
            }
        }
        differing
    }
}

/// What each of a lanes check thread's stored words reads, in order.
const LANES_PARTS: [&str; STORED] = [
    "first lane",
    "lane by number",
    "lane numbers",
    "lane counts",
    "back-permutes",
    "ballots",
    "ballots",
    "first lane of a mask",
];

/// What each of a floats check thread's stored words takes, in order.
const FLOATS_PARTS: [&str; STORED] = [
    "zeros' order",
    "zeros' order",
    "zeros' order",
    "zeros' order",
    "fractions",
    "medians",
    "medians",
    "medians",
];

/// The words each thread of the floats check stores: the maximum of -0 and
/// +0 either way round, +0; their minimum either way round, -0; the
/// fraction of -2^-30, the largest float below 1; and the medians of a NaN,
/// of 2 and of -2 with 0 and 1, 0, 1 and 0.
const FLOATS_STORED: [u32; STORED] = [0, 0, NEGATIVE_ZERO, NEGATIVE_ZERO, BELOW_ONE, 0, ONE, 0];

/// The words thread `thread` of the lanes check stores, its value three
/// times its thread id plus one: its console wave's first lane's value,
/// lane 37's, its lane number, the 64 lanes of the mask, the value of the
/// lane 40 on within its half, the two dwords of the mask of the lanes
/// below 40, and the value of lane 40, the first of the lanes from it.
fn lanes_of(thread: u32) -> [u32; STORED] {
    let value = |thread: u32| 3 * thread + 1;
    let first = thread & !(WAVE - 1);
    let lane = thread % WAVE;
    let half = lane & 32;
    let permuted = half | ((lane + PERMUTED) & 31);
    [
        value(first),
        value(first + READ_LANE),
        lane,
        WAVE,
        value(first + permuted),
        u32::MAX,
        (1 << (NARROWED - 32)) - 1,
        value(first + NARROWED),
    ]
}
