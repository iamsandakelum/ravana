//! Runs translated programs on this PC's graphics card in tests. Console
//! machine code is assembled by opcode name, translated, and dispatched or
//! drawn with a context, a page directory, one buffer of game memory at
//! [`BASE`] and any textures and samplers a test gives, so results can be
//! checked against the console's.

use ravana_d3d::{
    Buffer, ComputeProgram, DescriptorHeap, Gpu, GraphicsProgram, MemoryKind, RootParameter,
    SamplerHeap, SamplerState, Texture, TextureView, VertexInput,
};

use super::image::SAMPLER_SLOT;
use super::memory::DIRECTORY_SLOT;
use super::scalar::POPS_PACKER;
use super::{CONTEXT_BYTES, ORDERED_SPACE, ORDERED_SPACES, StaticSampler, Translation, translate};
use crate::isa::Encoding;
use crate::native::{Dispatch, Program, Stage, StageIo};
use crate::signature::{Signature, SignatureElement, Signatures};

/// The game address the test memory starts at: page 1 of the directory.
pub(crate) const BASE: u32 = 0x1_0000;

/// The source field of the literal dword after an instruction.
pub(crate) const LITERAL: u32 = 255;

/// The first source field of a DPP8 instruction, its dword following.
pub(crate) const DPP8: u32 = 233;

/// The first source field of a DPP8 instruction that fetches inactive
/// lanes.
pub(crate) const DPP8_FETCH: u32 = 234;

/// The first source field of an SDWA instruction, its dword following.
pub(crate) const SDWA: u32 = 249;

/// The first source field of a DPP16 instruction, its dword following.
pub(crate) const DPP16: u32 = 250;

/// The heap index of the page directory's view.
const DIRECTORY_VIEW: u32 = 1;

/// The heap index of the test memory's view.
const MEMORY_VIEW: u32 = 2;

/// The user registers a test program gets.
const USER_REGISTERS: u32 = 24;

/// How many views the resource heap holds.
const VIEWS: u32 = 64;

/// How many samplers the sampler heap holds.
const SAMPLERS: u32 = 128;

/// The sampler heap index of the first sampler made for the samplers a
/// program builds from constants.
const STATIC_SAMPLERS: u32 = 64;

/// A texture view a test program reads or writes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Image<'t> {
    /// Its resource heap index.
    pub(crate) index: u32,
    /// The texture.
    pub(crate) texture: &'t Texture,
    /// How the view sees the texture.
    pub(crate) view: TextureView,
    /// Whether the view is for writing.
    pub(crate) writable: bool,
}

/// The sampler a test makes for a sampler a program builds from constants:
/// bilinear when its descriptor asks for it, wrapping when it wraps.
fn static_state(sampler: StaticSampler) -> SamplerState {
    let [first, _, third, _] = sampler.words;
    SamplerState {
        linear: (third >> 20) & 3 != 0,
        wrap: first.trailing_zeros() >= 3,
        compare: sampler.compare,
    }
}

/// The lanes a slot of test results holds: a wave of 64.
pub(crate) const SLOT: usize = 64;

/// The source field naming vector register `register`.
pub(crate) const fn v(register: u32) -> u32 {
    256 + register
}

/// The source field of the inline integer `value`, from -16 to 64.
pub(crate) const fn inline(value: i32) -> u32 {
    if value < 0 {
        (192 - value).cast_unsigned()
    } else {
        128 + value.cast_unsigned()
    }
}

/// The opcode of `name` in `encoding`.
pub(crate) fn opcode(encoding: Encoding, name: &str) -> u32 {
    let at = encoding
        .table()
        .iter()
        .position(|op| op.as_ref().is_some_and(|op| op.name == name))
        .unwrap_or_else(|| panic!("no {name} in {}", encoding.name()));
    u32::try_from(at).unwrap()
}

/// A one-source vector operation writing `destination`.
pub(crate) fn vop1(name: &str, destination: u32, source: u32) -> u32 {
    0x3F << 25 | destination << 17 | opcode(Encoding::Vop1, name) << 9 | source
}

/// A two-source vector operation writing `destination`; the second source
/// is a vector register, given as a source field or a register number.
pub(crate) fn vop2(name: &str, destination: u32, source: u32, vector: u32) -> u32 {
    opcode(Encoding::Vop2, name) << 25 | destination << 17 | (vector & 0xFF) << 9 | source
}

/// A two-source scalar operation writing `destination`.
pub(crate) fn sop2(name: &str, destination: u32, first: u32, second: u32) -> u32 {
    0b10 << 30 | opcode(Encoding::Sop2, name) << 23 | destination << 16 | second << 8 | first
}

/// A scalar comparison setting SCC.
pub(crate) fn sopc(name: &str, first: u32, second: u32) -> u32 {
    0x17E << 23 | opcode(Encoding::Sopc, name) << 16 | second << 8 | first
}

/// A comparison of `source` with the vector register `vector`, given as a
/// source field or a register number.
pub(crate) fn vopc(name: &str, source: u32, vector: u32) -> u32 {
    0x3E << 25 | opcode(Encoding::Vopc, name) << 17 | (vector & 0xFF) << 9 | source
}

/// A long-form vector operation writing `destination` from the source
/// fields `sources`, with the `op_sel` bits `select`.
pub(crate) fn vop3(name: &str, destination: u32, sources: [u32; 3], select: u32) -> [u32; 2] {
    [
        0x35 << 26 | opcode(Encoding::Vop3, name) << 16 | select << 11 | destination,
        sources[2] << 18 | sources[1] << 9 | sources[0],
    ]
}

/// The DPP16 dword reading vector register `source` through `control`,
/// reading zero where the source is missing when `bound`, fetching
/// inactive lanes when `fetch`, and writing the rows and banks of `masks`.
pub(crate) fn dpp16(source: u32, control: u32, bound: bool, fetch: bool, masks: [u32; 2]) -> u32 {
    masks[0] << 28
        | masks[1] << 24
        | u32::from(bound) << 19
        | u32::from(fetch) << 18
        | control << 8
        | source
}

/// The DPP8 dword reading vector register `source`, each lane of a group of
/// eight reading the lane `selects` gives it.
pub(crate) fn dpp8(source: u32, selects: [u32; 8]) -> u32 {
    (0..).zip(selects).fold(source, |word, (lane, select)| {
        word | select << (8 + 3 * lane)
    })
}

/// The SDWA dword of a VOP1 or VOP2 instruction reading vector register
/// `source`, with the source parts `parts`, writing part `part` of its
/// destination and doing as `unused` says with the rest.
pub(crate) fn sdwa(source: u32, parts: [u32; 2], part: u32, unused: u32) -> u32 {
    parts[1] << 24 | parts[0] << 16 | unused << 11 | part << 8 | source
}

/// A one-source scalar operation writing `destination`.
pub(crate) fn sop1(name: &str, destination: u32, source: u32) -> u32 {
    0x17D << 23 | destination << 16 | opcode(Encoding::Sop1, name) << 8 | source
}

/// Code setting the 16- and 64-bit rounding mode bits of `MODE` to `mode`.
pub(crate) fn rounding(mode: u32) -> [u32; 2] {
    mode_bits(2, 2, mode)
}

/// Code setting `size` bits of `MODE` from bit `offset` to `value`.
pub(crate) fn mode_bits(offset: u32, size: u32, value: u32) -> [u32; 2] {
    [
        0b1011 << 28
            | opcode(Encoding::Sopk, "s_setreg_imm32_b32") << 23
            | (size - 1) << 11
            | offset << 6
            | 1,
        value,
    ]
}

/// A program-control operation with `immediate`.
pub(crate) fn sopp(name: &str, immediate: u16) -> u32 {
    0x17F << 23 | opcode(Encoding::Sopp, name) << 16 | u32::from(immediate)
}

/// A data share operation at the byte address in `address` plus `offset`.
pub(crate) fn ds(
    name: &str,
    address: u32,
    data: [u32; 2],
    destination: u32,
    offset: u16,
) -> [u32; 2] {
    [
        0x36 << 26 | opcode(Encoding::Ds, name) << 18 | u32::from(offset),
        destination << 24 | data[1] << 16 | data[0] << 8 | address,
    ]
}

/// A global memory operation at the scalar pair from `scalar` plus the
/// vector register `address` plus `offset`; `glc` returns atomics' old
/// values to `destination`.
pub(crate) fn global(
    name: &str,
    address: u32,
    data: u32,
    scalar: u32,
    destination: u32,
    offset: u32,
    glc: bool,
) -> [u32; 2] {
    [
        0x37 << 26
            | opcode(Encoding::Global, name) << 18
            | u32::from(glc) << 16
            | 2 << 14
            | (offset & 0xFFF),
        destination << 24 | scalar << 16 | data << 8 | address,
    ]
}

/// A buffer operation through the descriptor in the four scalar registers
/// from `descriptor`, at the byte offset in vector register `address`;
/// `glc` returns atomics' old values to `data`.
pub(crate) fn mubuf(name: &str, address: u32, data: u32, descriptor: u32, glc: bool) -> [u32; 2] {
    let op = opcode(Encoding::Mubuf, name);
    [
        0x38 << 26 | (op >> 7) << 25 | (op & 0x7F) << 18 | u32::from(glc) << 14 | 1 << 12,
        inline(0) << 24 | (descriptor / 4) << 16 | data << 8 | address,
    ]
}

/// Code setting `v3` and `v4` to the addresses of a lane's test results:
/// four times its index, and that plus 2048.
pub(crate) fn addresses() -> [u32; 3] {
    [
        vop2("v_lshlrev_b32", 3, inline(2), v(0)),
        vop2("v_add_nc_u32", 4, LITERAL, v(3)),
        2048,
    ]
}

/// Code storing vector register `register` of every active lane to result
/// slot `slot`, from 0 to 15, through the addresses in `v3` and `v4`.
pub(crate) fn store(register: u32, slot: u32) -> [u32; 2] {
    let address = if slot < 8 { 3 } else { 4 };
    global(
        "global_store_dword",
        address,
        register,
        0,
        0,
        (slot % 8) * 256,
        false,
    )
}

/// A slot of test memory holding `values` in turn in its 64 lanes.
pub(crate) fn filled(values: &[u32]) -> [u32; SLOT] {
    std::array::from_fn(|lane| values[lane % values.len()])
}

/// The vector register and offset of slot `slot` of a lane's memory in
/// the programs of [`slot_prologue`]: `v6` holds the lane's byte offset,
/// `v15` that plus 2048 and `v14` that plus 4096, as the offsets of memory
/// operations stop short of 2048.
const fn slot_address(slot: u32) -> (u32, u32) {
    match slot {
        0..8 => (6, slot * 256),
        8..16 => (15, (slot - 8) * 256),
        _ => (14, (slot - 16) * 256),
    }
}

/// Code loading slot `slot` of each lane's memory into vector register
/// `register`.
pub(crate) fn load_slot(register: u32, slot: u32) -> [u32; 2] {
    let (address, offset) = slot_address(slot);
    global("global_load_dword", address, 0, 0, register, offset, false)
}

/// Code storing vector register `register` of each lane to slot `slot`.
pub(crate) fn store_slot(register: u32, slot: u32) -> [u32; 2] {
    let (address, offset) = slot_address(slot);
    global("global_store_dword", address, register, 0, 0, offset, false)
}

/// Code setting `v6`, `v15` and `v14` to each lane's byte offsets, then
/// loading `inputs` slots into `v1` onwards and waiting for them.
pub(crate) fn slot_prologue(inputs: u32) -> Vec<u32> {
    let mut words = vec![
        vop2("v_lshlrev_b32", 6, inline(2), v(0)),
        vop2("v_add_nc_u32", 15, LITERAL, v(6)),
        2048,
        vop2("v_add_nc_u32", 14, LITERAL, v(6)),
        4096,
    ];
    for input in 0..inputs {
        words.extend(load_slot(1 + input, input));
    }
    words.push(sopp("s_waitcnt", 0));
    words
}

/// Runs `words`, ended, in waves of 32 and of 64 over the slots `inputs`,
/// its user registers holding the memory's address and then `user`, and
/// checks each slot after the inputs against `expected`.
pub(crate) fn check_slots(
    mut words: Vec<u32>,
    inputs: &[[u32; SLOT]],
    user: &[u32],
    expected: &[&dyn Fn(usize) -> u32],
) {
    words.push(sopp("s_endpgm", 0));
    let mut memory = inputs.concat();
    memory.resize((inputs.len() + expected.len()) * SLOT, 0);
    let mut registers = vec![BASE, 0];
    registers.extend_from_slice(user);
    for lanes in [32, 64] {
        let program = compute(&words, lanes == 64, u32::try_from(lanes).unwrap(), 0);
        let Some(results) = run(&program, 1, &registers, &memory) else {
            return;
        };
        for (slot, want) in expected.iter().enumerate() {
            let at = (inputs.len() + slot) * SLOT;
            for lane in 0..lanes {
                assert_eq!(
                    results[at + lane],
                    want(lane),
                    "slot {slot}, lane {lane}, wave of {lanes}"
                );
            }
        }
    }
}

/// Lanes `0..lanes` of result slot `slot` of `memory`.
pub(crate) fn stored(memory: &[u32], slot: usize, lanes: usize) -> &[u32] {
    &memory[slot * SLOT..slot * SLOT + lanes]
}

/// Runs `words` as one wave of 64 lanes or 32 storing to 16 result slots,
/// its user registers holding their address and then `user`; the slots, or
/// `None` on a PC without a graphics card.
pub(crate) fn results(words: &[u32], wave64: bool, user: &[u32]) -> Option<Vec<u32>> {
    let lanes = if wave64 { 64 } else { 32 };
    let mut registers = vec![BASE, 0];
    registers.extend_from_slice(user);
    run(
        &compute(words, wave64, lanes, 0),
        1,
        &registers,
        &[0; 16 * SLOT],
    )
}

/// A compute program of `words`, with eight user registers, the thread's
/// index in `v0`, groups of `threads` and `lds_bytes` of data share.
pub(crate) fn compute(words: &[u32], wave64: bool, threads: u32, lds_bytes: u32) -> Program {
    Program {
        stage: Stage::Cs,
        wave64,
        vgprs: 32,
        sgprs: 32,
        lds_bytes,
        layout: Vec::new(),
        bindings: Vec::new(),
        io: StageIo::Compute(Dispatch {
            rsrc2: USER_REGISTERS << 1,
            threads: [threads, 1, 1],
        }),
        code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
    }
}

/// A pixel program writing zero to render target 0, to draw with the
/// vertex and mesh programs tested.
pub(crate) fn plain_pixel() -> Vec<u8> {
    translate(
        &pixel_program(&[0xF800_180F_u32, 0, sopp("s_endpgm", 0)]),
        &target_zero(),
    )
    .unwrap()
    .container
}

/// A pixel program counting at a texel in an ordered section, as
/// [`ordered_words`] makes it, to draw with the vertex programs tested.
pub(crate) fn ordered_pixel() -> Vec<u8> {
    translate(
        &pixel_program(&ordered_words(Some(true), false)),
        &target_zero(),
    )
    .unwrap()
    .container
}

/// The scalar source field of `src_pops_exiting_wave_id`.
const EXITING_WAVE: u32 = 239;

/// The scalar field of `EXEC`'s low dword.
pub(crate) const EXEC: u32 = 126;

/// The scalar field of `VCC`'s low dword.
const VCC: u32 = 106;

/// The scalar field of the null register.
pub(crate) const NULL: u32 = 125;

/// A coherent image instruction `name` of four channels from `v2`, at the
/// texel `v[0:1]` of the two-dimensional image whose descriptor is in
/// `s[8:15]`.
fn texel(name: &str) -> [u32; 2] {
    let op = opcode(Encoding::Mimg, name);
    [
        0x3C << 26 | op << 18 | 1 << 13 | 0xF << 8 | 1 << 3,
        2 << 16 | 2 << 8,
    ]
}

/// A pixel program adding 1 to the texel at the origin of the image whose
/// descriptor `s0` points to; with `section`, in an ordered section entered
/// as the console's compiler enters one: the collision wave ID in `s1`
/// taken apart, its packer field only when `section` holds true, the
/// packer named, and a wait for the waves it overlaps. `after` stores the
/// texel again once the section is over.
pub(crate) fn ordered_words(section: Option<bool>, after: bool) -> Vec<u32> {
    let mut words = vec![sop1("s_mov_b32", 2, 0), sop1("s_mov_b32", 3, inline(0))];
    words.extend(smem("s_load_dwordx8", 8, 2, NULL, 0));
    match section {
        Some(true) => words.extend([sop2("s_bfe_u32", 16, 1, LITERAL), 0x0002_001C]),
        Some(false) => words.push(sop1("s_mov_b32", 16, inline(0))),
        None => {}
    }
    if section.is_some() {
        words.extend(entry());
    }
    words.extend([
        vop1("v_mov_b32", 0, inline(0)),
        vop1("v_mov_b32", 1, inline(0)),
    ]);
    words.extend(texel("image_load"));
    words.push(vop2("v_add_f32", 2, 242, v(2)));
    words.extend(texel("image_store"));
    if section.is_some() {
        words.push(sopp("s_sendmsg", 7));
    }
    if after {
        words.extend(texel("image_store"));
    }
    words.extend([0xF800_180F, 0x0202_0202, sopp("s_endpgm", 0)]);
    words
}

/// The entry to an ordered section after the packer field of the collision
/// wave ID in `s1` is taken into `s16`: the rest of it taken apart, the
/// packer named, and the wait for the waves holding earlier primitives at
/// the wave's pixels.
pub(crate) fn entry() -> [u32; 22] {
    [
        sop2("s_bfe_u32", 17, 1, LITERAL),
        0x000A_0000,
        sop2("s_lshl_b32", 16, 16, inline(1)),
        sop2("s_bfe_u32", 18, 1, LITERAL),
        0x000A_0010,
        sop1("s_not_b32", 17, 17),
        sop2("s_lshr_b32", 19, 1, inline(31)),
        sop2("s_or_b32", 16, 16, inline(1)),
        sop2("s_add_i32", 18, 18, 17),
        sopc("s_cmp_eq_u32", 19, inline(0)),
        0xB << 28 | opcode(Encoding::Sopk, "s_setreg_b32") << 23 | 16 << 16 | 2 << 11 | POPS_PACKER,
        sop2("s_cselect_b32", 20, EXEC, inline(0)),
        sop2("s_add_i32", 21, EXITING_WAVE, 17),
        sopc("s_cmp_gt_u32", 21, 18),
        sop2("s_cselect_b32", 22, EXEC, inline(0)),
        sop2("s_or_b32", 20, 20, 22),
        sop2("s_and_b32", VCC, EXEC, 20),
        sopp("s_cbranch_vccnz", 4),
        sopp("s_sleep", 0xFFFF),
        sop2("s_add_i32", 21, EXITING_WAVE, 17),
        sopc("s_cmp_lt_u32", 18, 21),
        sopp("s_cbranch_scc0", 0xFFFC),
    ]
}

/// A pixel program of `words`, with no inputs.
pub(crate) fn pixel_program(words: &[u32]) -> Program {
    Program {
        stage: Stage::Ps,
        wave64: false,
        vgprs: 8,
        sgprs: 24,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io: StageIo::Pixel {
            inputs: Vec::new(),
            input_address: 0,
            shader_control: 0,
            patches: Vec::new(),
        },
        code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
    }
}

/// Signatures writing a float to render target 0.
pub(crate) fn target_zero() -> Signatures {
    let target = SignatureElement {
        stream: 0,
        name: String::from("SV_Target"),
        index: 0,
        system_value: 64,
        component: 3,
        register: Some(0),
        mask: 0xF,
        used: 0,
        precision: 0,
    };
    Signatures {
        output: Signature {
            elements: vec![target],
        },
        ..Signatures::default()
    }
}

/// A buffer of `words` in system memory.
fn buffer_of(gpu: &Gpu, words: &[u32], size: usize, unordered: bool) -> Buffer {
    let buffer = Buffer::committed(gpu, MemoryKind::System, size as u64, unordered).unwrap();
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    assert!(buffer.write(0, &bytes));
    buffer
}

/// Translates `program` and runs `groups` groups of it with its user
/// registers holding `user`, over `memory` placed at [`BASE`]; the memory
/// afterwards, or `None` on a PC without a graphics card. The device comes
/// after the translation, so other threads' tests use the card meanwhile.
pub(crate) fn run(
    program: &Program,
    groups: u32,
    user: &[u32],
    memory: &[u32],
) -> Option<Vec<u32>> {
    let translation = translate(program, &Signatures::default()).unwrap();
    let mut gpu = Gpu::new().ok()?;
    Some(dispatch(
        &mut gpu,
        &translation,
        groups,
        user,
        memory,
        &[],
        &[],
    ))
}

/// Runs `program` on `gpu` as [`run`] does, with `images` in the resource
/// heap and `samplers` in the sampler heap at their indices; samplers the
/// program builds from constants are made as [`static_state`] says.
pub(crate) fn execute(
    gpu: &mut Gpu,
    program: &Program,
    groups: u32,
    user: &[u32],
    memory: &[u32],
    images: &[Image<'_>],
    samplers: &[(u32, SamplerState)],
) -> Vec<u32> {
    let translation = translate(program, &Signatures::default()).unwrap();
    dispatch(gpu, &translation, groups, user, memory, images, samplers)
}

/// What a translated program runs with: game memory, its context and the
/// heaps of views and samplers.
struct Bound {
    /// The game memory at [`BASE`].
    memory: Buffer,
    /// The page directory, which the heap of views names.
    _directory: Buffer,
    /// The context.
    context: Buffer,
    /// The heap of views.
    views: DescriptorHeap,
    /// The heap of samplers.
    samplers: SamplerHeap,
}

/// Runs `translation` on `gpu` as [`execute`] runs a program.
pub(crate) fn dispatch(
    gpu: &mut Gpu,
    translation: &Translation,
    groups: u32,
    user: &[u32],
    memory: &[u32],
    images: &[Image<'_>],
    samplers: &[(u32, SamplerState)],
) -> Vec<u32> {
    let bound = bind(gpu, &[translation], (user, memory), images, samplers);
    let pipeline =
        ComputeProgram::from_dxil(gpu, &translation.container, &[RootParameter::Cbv(0)], true)
            .unwrap();
    gpu.run(|commands| {
        commands.use_heaps(&bound.views, &bound.samplers);
        commands.use_program(&pipeline);
        commands.root_cbv(0, &bound.context);
        commands.dispatch(groups, 1, 1);
    })
    .unwrap();
    let mut bytes = vec![0; memory.len() * 4];
    assert!(bound.memory.read(0, &mut bytes));
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect()
}

/// Draws the triangles of `vertices`, `stride` bytes each, over `size` by
/// `size` pixels with the translated vertex and pixel programs `stages`
/// and the vertex layout `inputs`, as [`execute`] runs a program, with no
/// render target bound: what the pixel program writes to `images` is what
/// it leaves.
pub(crate) fn draw(
    gpu: &mut Gpu,
    stages: [&Translation; 2],
    inputs: &[VertexInput],
    (vertices, stride): (&[u8], u32),
    size: u32,
    (user, memory): (&[u32], &[u32]),
    images: &[Image<'_>],
) {
    let [vertex, pixel] = stages;
    let bound = bind(gpu, &stages, (user, memory), images, &[]);
    let ordered = RootParameter::HeapViews {
        first: ORDERED_SPACE,
        count: ORDERED_SPACES,
    };
    let program = GraphicsProgram::vertex(
        gpu,
        &vertex.container,
        &pixel.container,
        inputs,
        &[RootParameter::Cbv(0), ordered],
        true,
    )
    .unwrap();
    let bytes = u64::try_from(vertices.len()).unwrap();
    let buffer = Buffer::committed(gpu, MemoryKind::Upload, bytes, false).unwrap();
    assert!(buffer.write(0, vertices));
    let count = u32::try_from(vertices.len()).unwrap() / stride;
    let offsets: Vec<u32> = inputs
        .iter()
        .scan(0, |at, input| {
            let offset = *at;
            *at += 4 * u32::from(input.columns);
            Some(offset)
        })
        .collect();
    gpu.run(|commands| {
        commands.use_heaps(&bound.views, &bound.samplers);
        commands.use_graphics(&program);
        commands.graphics_root_cbv(0, &bound.context);
        commands.graphics_root_heap(1, &bound.views);
        commands.draw_triangles((&buffer, stride, &offsets), count, [size, size]);
    })
    .unwrap();
}

/// The memory, context and heaps the `translations` run with: their user
/// registers holding `user`, `memory` placed at [`BASE`], `images` in the
/// resource heap and `samplers` in the sampler heap at their indices, and
/// the samplers the programs build from constants made as
/// [`static_state`] says.
fn bind(
    gpu: &Gpu,
    translations: &[&Translation],
    (user, memory): (&[u32], &[u32]),
    images: &[Image<'_>],
    samplers: &[(u32, SamplerState)],
) -> Bound {
    let pages = (memory.len() * 4).div_ceil(1 << 16).max(1);
    let memory_buffer = buffer_of(gpu, memory, pages << 16, true);
    let first_page = (BASE >> 16) as usize;
    let mut entries = vec![0_u32; (first_page + pages) * 2];
    for page in 0..pages {
        entries[(first_page + page) * 2] = MEMORY_VIEW;
        entries[(first_page + page) * 2 + 1] = u32::try_from(page << 16).unwrap();
    }
    let directory = buffer_of(gpu, &entries, entries.len() * 4, true);
    let mut context = vec![0_u32; CONTEXT_BYTES as usize / 4];
    context[..user.len()].copy_from_slice(user);
    context[DIRECTORY_SLOT as usize] = DIRECTORY_VIEW;
    let heap = DescriptorHeap::new(gpu, VIEWS).unwrap();
    heap.raw_view(gpu, 0, None).unwrap();
    heap.raw_view(gpu, DIRECTORY_VIEW, Some(&directory))
        .unwrap();
    heap.raw_view(gpu, MEMORY_VIEW, Some(&memory_buffer))
        .unwrap();
    for image in images {
        heap.texture_view(gpu, image.index, image.texture, image.view, image.writable)
            .unwrap();
    }
    let sampler_heap = SamplerHeap::new(gpu, SAMPLERS).unwrap();
    for &(index, state) in samplers {
        sampler_heap.sampler(gpu, index, state).unwrap();
    }
    let made = translations
        .iter()
        .flat_map(|translation| translation.samplers.iter());
    for (&sampler, slot) in made.zip(0_u32..) {
        sampler_heap
            .sampler(gpu, STATIC_SAMPLERS + slot, static_state(sampler))
            .unwrap();
        context[(SAMPLER_SLOT + slot) as usize] = STATIC_SAMPLERS + slot;
    }
    Bound {
        memory: memory_buffer,
        _directory: directory,
        context: buffer_of(gpu, &context, CONTEXT_BYTES as usize, false),
        views: heap,
        samplers: sampler_heap,
    }
}

/// The addressing flag of a buffer operation whose vector address holds a
/// byte offset.
pub(crate) const OFFEN: u32 = 1;

/// The addressing flag of a buffer operation whose vector address holds a
/// record index, before any byte offset.
pub(crate) const IDXEN: u32 = 2;

/// A typed buffer operation of either encoding through the descriptor in
/// the four scalar registers from `descriptor`, the typed encoding's
/// naming `format`; `address` holds what `addressing` flags and `offset`
/// adds to the byte offset.
pub(crate) fn typed_buffer(
    name: &str,
    format: u32,
    addressing: u32,
    address: u32,
    data: u32,
    descriptor: u32,
    offset: u32,
) -> [u32; 2] {
    let second = inline(0) << 24 | (descriptor / 4) << 16 | data << 8 | address;
    let flags = addressing << 12 | (offset & 0xFFF);
    if name.starts_with("tbuffer") {
        let op = opcode(Encoding::Mtbuf, name);
        [
            0x3A << 26 | format << 19 | (op & 7) << 16 | flags,
            second | (op >> 3) << 21,
        ]
    } else {
        let op = opcode(Encoding::Mubuf, name);
        [
            0x38 << 26 | (op >> 7) << 25 | (op & 0x7F) << 18 | flags,
            second,
        ]
    }
}

/// A scalar memory load into scalar registers from `data`, at the scalar
/// pair from `base` plus scalar register `register` plus `offset`.
pub(crate) fn smem(name: &str, data: u32, base: u32, register: u32, offset: u32) -> [u32; 2] {
    [
        0x3D << 26 | opcode(Encoding::Smem, name) << 18 | data << 6 | (base / 2),
        register << 25 | (offset & 0x1F_FFFF),
    ]
}
