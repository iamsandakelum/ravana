//! Runs translated compute programs on this PC's graphics card in tests.
//! Console machine code is assembled by opcode name, translated, and
//! dispatched with a context, a page directory and one buffer of game
//! memory at [`BASE`], so results can be checked against the console's.

use ravana_d3d::{Buffer, ComputeProgram, DescriptorHeap, Gpu, MemoryKind, RootParameter};

use super::memory::DIRECTORY_SLOT;
use super::{CONTEXT_BYTES, translate};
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
const USER_REGISTERS: u32 = 8;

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
fn opcode(encoding: Encoding, name: &str) -> u32 {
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
    let translation = translate(program, &Signatures::default()).unwrap();
    let pages = (memory.len() * 4).div_ceil(1 << 16).max(1);
    let memory_buffer = buffer_of(&gpu, memory, pages << 16, true);
    let first_page = (BASE >> 16) as usize;
    let mut entries = vec![0_u32; (first_page + pages) * 2];
    for page in 0..pages {
        entries[(first_page + page) * 2] = MEMORY_VIEW;
        entries[(first_page + page) * 2 + 1] = u32::try_from(page << 16).unwrap();
    }
    let directory = buffer_of(&gpu, &entries, entries.len() * 4, true);
    let mut context = vec![0_u32; CONTEXT_BYTES as usize / 4];
    context[..user.len()].copy_from_slice(user);
    context[DIRECTORY_SLOT as usize] = DIRECTORY_VIEW;
    let context = buffer_of(&gpu, &context, CONTEXT_BYTES as usize, false);
    let heap = DescriptorHeap::new(&gpu, 3).unwrap();
    heap.raw_view(&gpu, 0, None).unwrap();
    heap.raw_view(&gpu, DIRECTORY_VIEW, Some(&directory))
        .unwrap();
    heap.raw_view(&gpu, MEMORY_VIEW, Some(&memory_buffer))
        .unwrap();
    let pipeline =
        ComputeProgram::from_dxil(&gpu, &translation.container, &[RootParameter::Cbv(0)], true)
            .unwrap();
    gpu.run(|commands| {
        commands.use_heap(&heap);
        commands.use_program(&pipeline);
        commands.root_cbv(0, &context);
        commands.dispatch(groups, 1, 1);
    })
    .unwrap();
    let mut bytes = vec![0; memory.len() * 4];
    assert!(memory_buffer.read(0, &mut bytes));
    Some(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .collect(),
    )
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

/// A one-source scalar operation writing `destination`.
pub(crate) fn sop1(name: &str, destination: u32, source: u32) -> u32 {
    0x17D << 23 | destination << 16 | opcode(Encoding::Sop1, name) << 8 | source
}

/// A two-source scalar operation writing `destination`.
pub(crate) fn sop2(name: &str, destination: u32, a: u32, b: u32) -> u32 {
    0b10 << 30 | opcode(Encoding::Sop2, name) << 23 | destination << 16 | b << 8 | a
}

/// A scalar comparison of `a` and `b` setting the condition code.
pub(crate) fn sopc(name: &str, a: u32, b: u32) -> u32 {
    0x17E << 23 | opcode(Encoding::Sopc, name) << 16 | b << 8 | a
}
