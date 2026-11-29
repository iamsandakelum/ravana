//! Runs translated compute programs on this PC's graphics card in tests.
//! Console machine code is assembled by opcode name, translated, and
//! dispatched with a context, a page directory, one buffer of game memory
//! at [`BASE`] and any textures and samplers a test gives, so results can be
//! checked against the console's.

use ravana_d3d::{
    Buffer, ComputeProgram, DescriptorHeap, Gpu, MemoryKind, RootParameter, SamplerHeap,
    SamplerState, Texture, TextureView,
};

use super::image::SAMPLER_SLOT;
use super::memory::DIRECTORY_SLOT;
use super::{CONTEXT_BYTES, StaticSampler, translate};
use crate::isa::Encoding;
use crate::native::{Dispatch, Program, Stage, StageIo};
use crate::signature::Signatures;

/// The game address the test memory starts at: page 1 of the directory.
pub(crate) const BASE: u32 = 0x1_0000;

/// The source field of the literal dword after an instruction.
pub(crate) const LITERAL: u32 = 255;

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

/// A buffer of `words` in system memory.
fn buffer_of(gpu: &Gpu, words: &[u32], size: usize, unordered: bool) -> Buffer {
    let buffer = Buffer::committed(gpu, MemoryKind::System, size as u64, unordered).unwrap();
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    assert!(buffer.write(0, &bytes));
    buffer
}

/// Translates `program` and runs `groups` groups of it with its user
/// registers holding `user`, over `memory` placed at [`BASE`]; the memory
/// afterwards, or `None` on a PC without a graphics card.
pub(crate) fn run(
    program: &Program,
    groups: u32,
    user: &[u32],
    memory: &[u32],
) -> Option<Vec<u32>> {
    let mut gpu = Gpu::new().ok()?;
    Some(execute(&mut gpu, program, groups, user, memory, &[], &[]))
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
    for (&sampler, slot) in translation.samplers.iter().zip(0_u32..) {
        sampler_heap
            .sampler(gpu, STATIC_SAMPLERS + slot, static_state(sampler))
            .unwrap();
        context[(SAMPLER_SLOT + slot) as usize] = STATIC_SAMPLERS + slot;
    }
    let context = buffer_of(gpu, &context, CONTEXT_BYTES as usize, false);
    let pipeline =
        ComputeProgram::from_dxil(gpu, &translation.container, &[RootParameter::Cbv(0)], true)
            .unwrap();
    gpu.run(|commands| {
        commands.use_heaps(&heap, &sampler_heap);
        commands.use_program(&pipeline);
        commands.root_cbv(0, &context);
        commands.dispatch(groups, 1, 1);
    })
    .unwrap();
    let mut bytes = vec![0; memory.len() * 4];
    assert!(memory_buffer.read(0, &mut bytes));
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect()
}
