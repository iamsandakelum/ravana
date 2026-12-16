//! Tests of the rewrite before the game runs: the search on code of the
//! tests' own, the plan of each shape and the sites left, each stub run on
//! this processor, and code of the tests' own rewritten and run without a
//! fault where the handler answered before. Where `RAVANA_GAME_DIR` names
//! the game's folder, its executable is searched, and its clearing,
//! rewritten, is run against the handler's answers.

use std::path::Path;
use std::sync::Once;
use std::time::{Duration, Instant};

use iced_x86::{Code, Decoder, DecoderOptions};
use ravana_sys::cpu::Extension;
use ravana_sys::vm::{self, Placement};

use super::scan::{self, Function, Headers, Image, Kind, Plan, Section};
use super::stubs::{self, Wait};
use super::{Fate, Host, Outcome, apply, decide, poll_slots, waitpkg};
use crate::cpu::sse4a::{Field, Sse4a, insert};
use crate::cpu::testing::{FILE, FLAGS, Page, STATUS, epilogue, file, prologue};
use crate::cpu::{compare_flags, install, tally};

/// The handler, installed once for these tests.
static INSTALLED: Once = Once::new();

/// Where the code section of the tests' searched images starts.
const CODE_AT: u32 = 0x1000;

/// Where their data section starts.
const DATA_AT: u32 = 0x8000;

/// Their base.
const BASE: u64 = 0x1_4000_0000;

/// `call` whose displacement holds `CLZERO`'s bytes.
const CALL_HOLDING_CLZERO: &[u8] = &[0xE8, 0x46, 0x0F, 0x01, 0xFC];

/// `mov rax, imm64` whose immediate holds `INSERTQ`'s bytes.
const MOVE_HOLDING_INSERTQ: &[u8] = &[0x48, 0xB8, 0xF2, 0x0F, 0x78, 0xC1, 0x10, 0x10, 0x00, 0x00];

/// `clzero` of the line at `eax`.
const CLZERO_NARROW: &[u8] = &[0x67, 0x0F, 0x01, 0xFC];

/// `clzero`.
const CLZERO: &[u8] = &[0x0F, 0x01, 0xFC];

/// `monitorx`.
const MONITORX: &[u8] = &[0x0F, 0x01, 0xFA];

/// `mwaitx`.
const MWAITX: &[u8] = &[0x0F, 0x01, 0xFB];

/// `insertq xmm8, xmm1, 8, 16`.
const INSERTQ_IMMEDIATE: &[u8] = &[0xF2, 0x44, 0x0F, 0x78, 0xC1, 0x08, 0x10];

/// `extrq xmm2, 8, 4`.
const EXTRQ_IMMEDIATE: &[u8] = &[0x66, 0x0F, 0x78, 0xC2, 0x08, 0x04];

/// `insertq xmm1, xmm2`.
const INSERTQ_REGISTER: &[u8] = &[0xF2, 0x0F, 0x79, 0xCA];

/// `extrq xmm0, xmm9`.
const EXTRQ_REGISTER: &[u8] = &[0x66, 0x41, 0x0F, 0x79, 0xC1];

/// `rdpru`.
const RDPRU: &[u8] = &[0x0F, 0x01, 0xFD];

/// `ret`.
const RET: &[u8] = &[0xC3];

/// `int3`s between functions.
const PAD: &[u8] = &[0xCC, 0xCC, 0xCC, 0xCC];

/// `add rax, 64`, `cmp rax, r10` and `jb` back over all three and the
/// `clzero` before them: a `CLZERO` loop's tail.
const LOOP_TAIL: &[u8] = &[0x48, 0x83, 0xC0, 0x40, 0x4C, 0x39, 0xD0, 0x72, 0xF4];

/// `mov rax, r10` and `add r10, 64`: a pointer loop's head.
const POINTER_HEAD: &[u8] = &[0x4C, 0x89, 0xD0, 0x49, 0x83, 0xC2, 0x40];

/// `cmp r10, r11` and `jb` back over it, the `clzero` and the head: a
/// pointer loop's tail.
const POINTER_TAIL: &[u8] = &[0x4D, 0x39, 0xDA, 0x72, 0xF1];

/// `jb` back over itself and the `clzero` before it.
const BRANCH_BACK: &[u8] = &[0x72, 0xFB];

/// `mov rcx, rax`, which writes no flag.
const MOVE: &[u8] = &[0x48, 0x89, 0xC1];

/// `jmp` to the next instruction, short.
const SHORT_JUMP: &[u8] = &[0xEB, 0x00];

/// `mov rax, [rip + 16]`.
const RIP_LOAD: &[u8] = &[0x48, 0x8B, 0x05, 0x10, 0x00, 0x00, 0x00];

/// `mov eax, [eip + 16]`.
const EIP_LOAD: &[u8] = &[0x67, 0x8B, 0x05, 0x10, 0x00, 0x00, 0x00];

/// `mov rdx, [rdi]`.
const LOAD: &[u8] = &[0x48, 0x8B, 0x17];

/// `call` the next instruction.
const CALL: &[u8] = &[0xE8, 0x00, 0x00, 0x00, 0x00];

/// `jmp rax`.
const COMPUTED_JUMP: &[u8] = &[0xFF, 0xE0];

/// `mov rax, imm64` holding `mov rax, `'s two bytes: code a run decoded
/// from its start reads into the function after it.
const RUN_IN: &[u8] = &[0x48, 0xB8];

/// `parts` one after another, and the address of each in a code section
/// at [`CODE_AT`].
fn joined(parts: &[&[u8]]) -> (Vec<u8>, Vec<u32>) {
    let mut code = Vec::new();
    let mut starts = Vec::new();
    for part in parts {
        starts.push(CODE_AT + u32::try_from(code.len()).unwrap());
        code.extend_from_slice(part);
    }
    (code, starts)
}

/// An image of the code section `code` at [`CODE_AT`] and the data
/// section `data` at [`DATA_AT`], with `functions` as its exception table
/// and `pointers` as its relocations' pointers.
fn image_of<'a>(
    code: &'a [u8],
    data: &'a [u8],
    functions: Vec<Function>,
    pointers: Vec<u32>,
) -> Image<'a> {
    Image {
        base: BASE,
        sections: vec![
            Section {
                rva: CODE_AT,
                bytes: code,
                code: true,
            },
            Section {
                rva: DATA_AT,
                bytes: data,
                code: false,
            },
        ],
        functions,
        pointers,
    }
}

/// A processor with none of the console's extensions, with `UMWAIT` or
/// not.
fn bare(waitpkg: bool) -> Host {
    Host {
        runs: |_| false,
        waitpkg,
    }
}

/// Each console instruction is found where the decoding from the code's
/// start meets it, with its length and operands; the same bytes inside a
/// call's displacement and a move's immediate are not, nor the `CLZERO`
/// inside a prefixed one.
#[test]
fn finds_instructions_where_they_start() {
    let (code, starts) = joined(&[
        CALL_HOLDING_CLZERO,
        MOVE_HOLDING_INSERTQ,
        CLZERO_NARROW,
        MONITORX,
        MWAITX,
        INSERTQ_IMMEDIATE,
        EXTRQ_IMMEDIATE,
        INSERTQ_REGISTER,
        RDPRU,
        RET,
    ]);
    let image = image_of(&code, &[], Vec::new(), Vec::new());
    let found = scan::find(&image);
    let sites: Vec<(u32, u32, Kind)> = found
        .sites
        .iter()
        .map(|site| (site.rva, site.length, site.kind))
        .collect();
    let immediate = Sse4a::Insert {
        dest: 8,
        source: 1,
        field: Field::Immediate(8, 16),
    };
    let extract = Sse4a::Extract {
        dest: 2,
        source: 2,
        field: Field::Immediate(8, 4),
    };
    let register = Sse4a::Insert {
        dest: 1,
        source: 2,
        field: Field::Register,
    };
    assert_eq!(
        sites,
        vec![
            (starts[2], 4, Kind::Clzero { narrow: true }),
            (starts[3], 3, Kind::Monitorx { narrow: false }),
            (starts[4], 3, Kind::Mwaitx),
            (starts[5], 7, Kind::Sse4a(immediate)),
            (starts[6], 6, Kind::Sse4a(extract)),
            (starts[7], 4, Kind::Sse4a(register)),
            (starts[8], 3, Kind::Rdpru),
        ]
    );
}

/// A function of the exception table is decoded from its own start: a
/// `CLZERO` that the decoding from the section's start reads as part of
/// an immediate is found once the function is known, and not before.
#[test]
fn functions_are_decoded_from_their_start() {
    let (code, starts) = joined(&[RUN_IN, CLZERO, LOOP_TAIL, RET]);
    let unknown = image_of(&code, &[], Vec::new(), Vec::new());
    assert_eq!(scan::find(&unknown).sites.len(), 0);
    let end = CODE_AT + u32::try_from(code.len()).unwrap();
    let function = Function {
        start: starts[1],
        end,
        unwind: DATA_AT,
    };
    let known = image_of(&code, &[1, 0, 0, 0], vec![function], Vec::new());
    let found = scan::find(&known);
    assert_eq!(found.sites.len(), 1);
    assert_eq!(found.sites[0].rva, starts[1]);
    assert_eq!(found.runs[found.sites[0].run].unwind, Some(DATA_AT));
}

/// The plan of `found`'s site at `rva`, with `armed` for `MONITORX`.
fn plan_at(found: &scan::Found, rva: u32, armed: bool) -> Result<Plan, &'static str> {
    let site = found.sites.iter().find(|site| site.rva == rva).unwrap();
    scan::plan(found, site, armed)
}

/// Each shape gets its plan: a `CLZERO` loop runs whole; a `CLZERO` of a
/// pointer loop moves the compare after it, its flags free to change; one
/// before a branch or a move keeps the flags; an SSE4a instruction of five
/// bytes or more goes alone, a shorter one with what follows; a `MONITORX`
/// with nothing to arm becomes a no-op, and with a line to arm moves what
/// follows, as `MWAITX` does; an `RDPRU` reads the clock in its place.
#[test]
fn plans_each_shape() {
    let (code, starts) = joined(&[
        CLZERO,
        LOOP_TAIL,
        RET,
        PAD,
        POINTER_HEAD,
        CLZERO,
        POINTER_TAIL,
        RET,
        PAD,
        CLZERO,
        BRANCH_BACK,
        RET,
        PAD,
        CLZERO,
        MOVE,
        RET,
        PAD,
        INSERTQ_IMMEDIATE,
        RET,
        PAD,
        INSERTQ_REGISTER,
        MOVE,
        RET,
        PAD,
        MONITORX,
        LOAD,
        MWAITX,
        LOAD,
        RET,
        PAD,
        RDPRU,
        RET,
    ]);
    let image = image_of(&code, &[], Vec::new(), Vec::new());
    let found = scan::find(&image);
    assert_eq!(found.sites.len(), 9);
    let moved = |site: usize, keep_flags: bool| Plan::Moved {
        moved: vec![starts[site + 1]],
        end: starts[site + 2],
        keep_flags,
    };
    assert_eq!(
        plan_at(&found, starts[0], true),
        Ok(Plan::Loop {
            limit: 10,
            end: starts[2]
        })
    );
    assert_eq!(
        plan_at(&found, starts[5], true),
        Ok(Plan::Moved {
            moved: vec![starts[6]],
            end: starts[6] + 3,
            keep_flags: false
        })
    );
    assert_eq!(plan_at(&found, starts[9], true), Ok(moved(9, true)));
    assert_eq!(plan_at(&found, starts[13], true), Ok(moved(13, true)));
    assert_eq!(plan_at(&found, starts[17], true), Ok(Plan::Alone));
    assert_eq!(plan_at(&found, starts[20], true), Ok(moved(20, false)));
    assert_eq!(plan_at(&found, starts[24], false), Ok(Plan::Nothing));
    assert_eq!(plan_at(&found, starts[24], true), Ok(moved(24, false)));
    assert_eq!(plan_at(&found, starts[26], true), Ok(moved(26, false)));
    assert_eq!(plan_at(&found, starts[30], true), Ok(Plan::Clock));
}

/// A site whose jump would cover a call, a return or another site, or run
/// past the code's end, has no plan, nor an SSE4a form no stub does.
#[test]
fn plans_nothing_that_cannot_move() {
    let (code, starts) = joined(&[
        CLZERO,
        CALL,
        RET,
        PAD,
        CLZERO,
        RET,
        PAD,
        CLZERO,
        MWAITX,
        LOAD,
        RET,
        PAD,
        EXTRQ_REGISTER,
        RET,
        PAD,
        CLZERO,
    ]);
    let image = image_of(&code, &[], Vec::new(), Vec::new());
    let found = scan::find(&image);
    let cannot = Err("the instruction after it cannot move: a call, a return or a computed jump");
    assert_eq!(plan_at(&found, starts[0], true), cannot);
    assert_eq!(plan_at(&found, starts[4], true), cannot);
    assert_eq!(
        plan_at(&found, starts[7], true),
        Err("another site follows it")
    );
    assert_eq!(
        plan_at(&found, starts[12], true),
        Err("no stub does its work")
    );
    assert_eq!(
        plan_at(&found, starts[15], true),
        Err("its code ends before its jump would")
    );
}

/// `opcode` and the 32-bit distance from the end of an instruction of
/// `length` bytes at `from` to `to`.
fn near(opcode: &[u8], from: u64, length: u64, to: u64) -> Vec<u8> {
    let distance = i64::try_from(to).unwrap() - i64::try_from(from + length).unwrap();
    let mut code = opcode.to_vec();
    code.extend(i32::try_from(distance).unwrap().to_le_bytes());
    code
}

/// Instructions moved into a stub are aimed again from where they land: a
/// short branch back to the site becomes a near one to the stub's entry, a
/// short jump a near one to where it went, and a RIP-relative load reads
/// what it read; a load relative to a 32-bit `eip` does not move.
#[test]
fn moved_code_is_aimed_again() {
    let (code, starts) = joined(&[CLZERO, BRANCH_BACK, SHORT_JUMP, RIP_LOAD, EIP_LOAD, RET]);
    let image = image_of(&code, &[], Vec::new(), Vec::new());
    let at = BASE + 0x10_0000;
    let entry = at - 0x40;
    let moved = |rva: u32| scan::moved_code(&image, rva, at, starts[0], entry);
    assert_eq!(moved(starts[1]), Some(near(&[0x0F, 0x82], at, 6, entry)));
    let next = BASE + u64::from(starts[3]);
    assert_eq!(moved(starts[2]), Some(near(&[0xE9], at, 5, next)));
    let read = BASE + u64::from(starts[3]) + 7 + 16;
    assert_eq!(
        moved(starts[3]),
        Some(near(&[0x48, 0x8B, 0x05], at, 7, read))
    );
    assert_eq!(moved(starts[4]), None);
}

/// The fates of the sites of `image` on a processor without the console's
/// extensions, by address.
fn fates_of(image: &Image<'_>) -> Vec<(u32, Fate)> {
    let outcome = decide(image, bare(true));
    outcome
        .found
        .sites
        .iter()
        .map(|site| site.rva)
        .zip(outcome.fates)
        .collect()
}

/// A site whose moved code is in a function with a computed jump or an
/// exception handler is left, as is one whose moved code a branch, a table
/// word or a relocated pointer may enter; the same site with nothing
/// entering it is rewritten.
#[test]
fn leaves_code_that_may_be_entered() {
    let (code, starts) = joined(&[
        CLZERO,
        MOVE,
        COMPUTED_JUMP,
        PAD,
        CLZERO,
        MOVE,
        RET,
        PAD,
        CLZERO,
        MOVE,
        RET,
        PAD,
        CLZERO,
        MOVE,
        RET,
        PAD,
        CLZERO,
        MOVE,
        RET,
        PAD,
        CLZERO,
        MOVE,
        RET,
        PAD,
        &[0xEB, 0x00],
    ]);
    let branch_at = starts[24];
    let mut code = code;
    let distance = i8::try_from(i64::from(starts[9]) - i64::from(branch_at + 2)).unwrap();
    code[usize::try_from(branch_at - CODE_AT).unwrap() + 1] = distance.cast_unsigned();
    let mut data = vec![0_u8; 32];
    data[..4].copy_from_slice(&[0x09, 0, 0, 0]);
    data[8..12].copy_from_slice(&starts[13].to_le_bytes());
    data[16..24].copy_from_slice(&(BASE + u64::from(starts[17])).to_le_bytes());
    let handled = Function {
        start: starts[4],
        end: starts[7],
        unwind: DATA_AT,
    };
    let image = image_of(&code, &data, vec![handled], vec![DATA_AT + 16]);
    let fates = fates_of(&image);
    let fate = |at: u32| {
        fates
            .iter()
            .find(|(rva, _)| *rva == at)
            .map(|(_, fate)| fate.clone())
    };
    let entered = Fate::Left("a branch, table or pointer may enter the code its jump covers");
    assert_eq!(
        fate(starts[0]),
        Some(Fate::Left("its function has a computed jump"))
    );
    assert_eq!(
        fate(starts[4]),
        Some(Fate::Left("its function has an exception handler"))
    );
    assert_eq!(fate(starts[8]), Some(entered.clone()));
    assert_eq!(fate(starts[12]), Some(entered.clone()));
    assert_eq!(fate(starts[16]), Some(entered));
    assert!(matches!(
        fate(starts[20]),
        Some(Fate::Rewritten(Plan::Moved { .. }))
    ));
}

/// Quadwords of a register file for [`harness`].
const SLOTS: usize = 64;

/// The general registers a register file holds, by number: `rax`, `rcx`,
/// `rdx`, `rbx`, `rsi`, `rdi`, `r8`, `r9` and `r10`.
const HELD: [u8; 9] = [0, 1, 2, 3, 6, 7, 8, 9, 10];

/// Where a register file holds the general registers going in.
const HELD_IN: usize = 0;

/// Where it holds them coming out.
const HELD_OUT: usize = 16;

/// Where it holds the flags going in.
const FLAGS_IN: usize = 32;

/// Where it holds the flags coming out.
const FLAGS_OUT: usize = 33;

/// Where it holds `ymm0` going in.
const YMM_IN: usize = 36;

/// Where it holds `ymm0` coming out.
const YMM_OUT: usize = 40;

/// The flags a register file starts with: every status flag set.
const START_FLAGS: u64 = 0x8D7;

/// The displacement of quadword `slot` of a register file.
fn slot(slot: usize) -> [u8; 4] {
    u32::try_from(8 * slot).unwrap().to_le_bytes()
}

/// `mov register, [r11 + slot]` with `op` 0x8B, or the store back with
/// 0x89.
fn file_move(code: &mut Vec<u8>, op: u8, register: u8, at: usize) {
    code.extend([
        0x49 | ((register >> 3) << 2),
        op,
        0x83 | ((register & 7) << 3),
    ]);
    code.extend(slot(at));
}

/// A function of a register file at `rcx`: keeps the caller's `rbx`, `rsi`
/// and `rdi`, loads the flags, `ymm0` and the held registers from the
/// file, runs `body`, stores them all back and returns.
fn harness(body: &[u8]) -> Vec<u8> {
    let mut code = vec![0x53, 0x56, 0x57, 0x49, 0x89, 0xCB, 0x41, 0xFF, 0xB3];
    code.extend(slot(FLAGS_IN));
    code.extend([0x9D, 0xC4, 0xC1, 0x7E, 0x6F, 0x83]);
    code.extend(slot(YMM_IN));
    for (at, &register) in HELD.iter().enumerate() {
        file_move(&mut code, 0x8B, register, HELD_IN + at);
    }
    code.extend(body);
    for (at, &register) in HELD.iter().enumerate() {
        file_move(&mut code, 0x89, register, HELD_OUT + at);
    }
    code.extend([0x9C, 0x41, 0x8F, 0x83]);
    code.extend(slot(FLAGS_OUT));
    code.extend([0xC4, 0xC1, 0x7E, 0x7F, 0x83]);
    code.extend(slot(YMM_OUT));
    code.extend([0xC5, 0xF8, 0x77, 0x5F, 0x5E, 0x5B, 0xC3]);
    code
}

/// Runs `body` in a [`harness`] of its own page on `file`.
fn run_body(body: &[u8], file: &mut [u64; SLOTS]) {
    let page = Page::new();
    page.write(0, &harness(body));
    let function =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(*mut u64)>(page.base) };
    unsafe { function(file.as_mut_ptr()) };
}

/// A register file of distinct values, `rax` holding `rax` and the flags
/// [`START_FLAGS`].
fn registers(rax: u64) -> [u64; SLOTS] {
    let mut file = [0; SLOTS];
    for (at, value) in (0_u64..).zip(file.iter_mut()) {
        *value = 0x5A5A_0000_0000_0000 | (at * 0x0101_0101);
    }
    file[HELD_IN] = rax;
    file[FLAGS_IN] = START_FLAGS;
    file
}

/// Whether `after` holds the registers and `ymm0` `before` went in with.
fn kept(before: &[u64; SLOTS], after: &[u64; SLOTS]) -> bool {
    after[HELD_OUT..HELD_OUT + HELD.len()] == before[HELD_IN..HELD_IN + HELD.len()]
        && after[YMM_OUT..YMM_OUT + 4] == before[YMM_IN..YMM_IN + 4]
}

/// A page of the tests' own below 4 GiB, where a 32-bit address reaches;
/// freed when dropped.
#[derive(Debug)]
struct Low {
    /// Its first byte.
    base: usize,
}

impl Low {
    /// A new readable and writable page below 4 GiB.
    fn new() -> Self {
        let placement = Placement {
            lowest: 0x10_0000,
            highest: 0xFFFF_FFFF,
            alignment: 0,
            top_down: false,
        };
        let base = vm::allocate(None, 0x1000, 0x3000, 0x04, placement).unwrap();
        Self { base }
    }

    /// Every byte set to `byte`.
    fn fill(&self, byte: u8) {
        unsafe { std::ptr::write_bytes(self.base as *mut u8, byte, 0x1000) };
    }

    /// Its bytes.
    fn bytes(&self) -> Vec<u8> {
        unsafe { std::slice::from_raw_parts(self.base as *const u8, 0x1000) }.to_vec()
    }

    /// The address of its byte at `offset`.
    fn at(&self, offset: usize) -> u64 {
        u64::try_from(self.base + offset).unwrap()
    }
}

impl Drop for Low {
    /// Frees the page.
    fn drop(&mut self) {
        let _ = unsafe { vm::free(self.base, 0, 0x8000) };
    }
}

/// A `CLZERO` stub zeroes the line holding the address in `rax`, or in
/// `eax`, and nothing around it, and keeps every register, all of `ymm0`,
/// and the flags where it must.
#[test]
fn a_line_is_zeroed() {
    let buffer = Low::new();
    for (narrow, keep_flags) in [(false, true), (false, false), (true, true), (true, false)] {
        buffer.fill(0xAA);
        let inside = buffer.at(64 + 13);
        let rax = if narrow {
            0xDEAD_BEEF_0000_0000 | inside
        } else {
            inside
        };
        let before = registers(rax);
        let mut after = before;
        run_body(&stubs::zero_line(narrow, keep_flags), &mut after);
        let bytes = buffer.bytes();
        assert!(
            bytes[64..128].iter().all(|&byte| byte == 0),
            "{narrow} {keep_flags}"
        );
        assert!(
            bytes[..64]
                .iter()
                .chain(&bytes[128..])
                .all(|&byte| byte == 0xAA)
        );
        assert!(kept(&before, &after), "{narrow} {keep_flags}");
        if keep_flags {
            assert_eq!(after[FLAGS_OUT] & STATUS, START_FLAGS & STATUS);
        }
    }
}

/// A `CLZERO` loop's stub zeroes the lines of every pass the loop would
/// make, at least one, from inside a line or its start, leaves `rax` and
/// the flags as the loop's last compare does, and keeps every other
/// register and all of `ymm0`, with the limit in `r10`, `rdx` or `rcx`.
#[test]
fn a_loop_is_zeroed_whole() {
    let buffer = Low::new();
    for limit in [10_u8, 2, 1] {
        let held = HELD.iter().position(|&register| register == limit).unwrap();
        for (start, end) in [(64, 64 * 9), (64 + 13, 64 * 5 + 1), (128, 128), (192, 0)] {
            buffer.fill(0xAA);
            let mut before = registers(buffer.at(start));
            before[HELD_IN + held] = buffer.at(end);
            let mut after = before;
            run_body(&stubs::zero_loop(limit).unwrap(), &mut after);
            let mut rax = buffer.at(start);
            let mut lines = Vec::new();
            loop {
                lines.push(usize::try_from(rax & !63).unwrap() - buffer.base);
                rax += 64;
                if rax >= buffer.at(end) {
                    break;
                }
            }
            let bytes = buffer.bytes();
            for (line, bytes) in bytes.chunks(64).enumerate() {
                let zeroed = lines.contains(&(64 * line));
                assert!(
                    bytes
                        .iter()
                        .all(|&byte| byte == if zeroed { 0 } else { 0xAA })
                );
            }
            assert_eq!(after[HELD_OUT], rax);
            let mut expected = before;
            expected[HELD_IN] = rax;
            assert!(kept(&expected, &after), "{limit} {start} {end}");
            let flags = compare_flags(0x8D7, rax, buffer.at(end));
            assert_eq!(after[FLAGS_OUT] & STATUS, u64::from(flags) & STATUS);
        }
    }
    assert_eq!(stubs::zero_loop(0), None);
    assert_eq!(stubs::zero_loop(4), None);
}

/// The waits this processor can run: the short spin, the polled wait on
/// two TLS slots, and `UMWAIT` where it has it.
fn waits_here() -> Vec<Wait> {
    let mut waits = vec![Wait::Pause];
    if let Some((address, hash)) = poll_slots() {
        waits.push(Wait::Poll { address, hash });
    }
    if waitpkg() {
        waits.push(Wait::Umwait {
            cap: stubs::WAIT_TICKS,
        });
    }
    waits
}

/// A `MONITORX` and an `MWAITX` rewritten for each wait this processor
/// runs come back, with the timer asked for and without, and keep every
/// register, the flags and `ymm0`; a polled wait lets its slot go.
#[test]
fn waits_come_back() {
    let line = Low::new();
    for wait in waits_here() {
        for timer in [2_u64, 0] {
            let mut body = stubs::arm(wait, false).unwrap_or_default();
            body.extend(stubs::wait_for_line(wait).unwrap());
            let mut before = registers(line.at(0));
            before[HELD_IN + 1] = timer;
            before[HELD_IN + 3] = 50_000;
            let mut after = before;
            let started = Instant::now();
            run_body(&body, &mut after);
            assert!(started.elapsed() < Duration::from_secs(1), "{wait:?}");
            assert!(kept(&before, &after), "{wait:?} {timer}");
            assert_eq!(after[FLAGS_OUT] & STATUS, START_FLAGS & STATUS);
        }
    }
    assert_eq!(stubs::arm(Wait::Pause, false), None);
}

/// The no-ops a `MONITORX` with nothing to arm becomes decode as no-ops of
/// its lengths.
#[test]
fn no_ops_fit_their_site() {
    for length in [3, 4] {
        let bytes = stubs::no_op(length).unwrap();
        let instruction = Decoder::new(64, bytes, DecoderOptions::NONE).decode();
        assert_eq!(instruction.code(), Code::Nop_rm32);
        assert_eq!(instruction.len(), length);
    }
    assert_eq!(stubs::no_op(5), None);
}

/// `zero(start, end)`, a loop of its own pointer as the game's: `mov r8,
/// rcx`, then `mov rax, r8`, `add r8, 64`, `clzero`, `cmp r8, rdx` and `jb`
/// back to the `mov`, and `ret`.
const POINTER_LOOP: &[u8] = &[
    0x49, 0x89, 0xC8, 0x4C, 0x89, 0xC0, 0x49, 0x83, 0xC0, 0x40, 0x0F, 0x01, 0xFC, 0x49, 0x39, 0xD0,
    0x72, 0xF1, 0xC3,
];

/// `zero(start, end)`, a `CLZERO` loop: `mov rax, rcx`, `clzero`, `add rax,
/// 64`, `cmp rax, rdx`, `jb` back to the `clzero`, and `ret`.
const ZEROING_LOOP: &[u8] = &[
    0x48, 0x89, 0xC8, 0x0F, 0x01, 0xFC, 0x48, 0x83, 0xC0, 0x40, 0x48, 0x39, 0xD0, 0x72, 0xF4, 0xC3,
];

/// `zero(start)`, a `CLZERO` with a return after it, which cannot move:
/// `mov rax, rcx`, `clzero` and `ret`.
const LINE_THEN_RETURN: &[u8] = &[0x48, 0x89, 0xC8, 0x0F, 0x01, 0xFC, 0xC3];

/// `wait(line, ticks)`: `push rbx`, the line into `rax` and the ticks into
/// `ebx`, `ecx` and `edx` cleared, `monitorx`, `mov ecx, 2` for the timer,
/// `xor eax, eax`, `mwaitx`, `xor eax, eax`, `pop rbx` and `ret`.
const WAIT_ON_LINE: &[u8] = &[
    0x53, 0x48, 0x89, 0xC8, 0x89, 0xD3, 0x31, 0xC9, 0x31, 0xD2, 0x0F, 0x01, 0xFA, 0xB9, 0x02, 0x00,
    0x00, 0x00, 0x31, 0xC0, 0x0F, 0x01, 0xFB, 0x31, 0xC0, 0x5B, 0xC3,
];

/// `read()`: `rdpru` and `ret`, the counter in `edx:eax`.
const READ_COUNTER: &[u8] = &[0x0F, 0x01, 0xFD, 0xC3];

/// `insertq xmm11, xmm12, 8, 24`.
const INSERTQ_WIDE: &[u8] = &[0xF2, 0x45, 0x0F, 0x78, 0xDC, 0x08, 0x18];

/// `insertq xmm1, xmm2` and `mov rax, rax`, moved with it: the function
/// of a register file's own bytes after it, a store's `7F 99`, read as a
/// short branch into the first instruction after the `insertq`, so that
/// one is not the function's first.
const INSERTQ_THEN_MOVE: &[u8] = &[0xF2, 0x0F, 0x79, 0xCA, 0x48, 0x89, 0xC0];

/// Where the code of [`rewritten_code_runs_without_faults`] lies on its
/// page, each part's code and its site's offsets.
const PARTS: [(usize, &[u8], &[usize]); 5] = [
    (0x000, POINTER_LOOP, &[10]),
    (0x040, ZEROING_LOOP, &[3]),
    (0x080, LINE_THEN_RETURN, &[3]),
    (0x0C0, WAIT_ON_LINE, &[10, 20]),
    (0x100, READ_COUNTER, &[0]),
];

/// Where the functions of a register file around [`INSERTQ_WIDE`] and
/// [`INSERTQ_THEN_MOVE`] lie on the page.
const SSE4A_AT: [usize; 2] = [0x400, 0x800];

/// The page of [`rewritten_code_runs_without_faults`]: `int3`s, the
/// [`PARTS`], and a function of a register file around each SSE4a
/// instruction; the offset of each SSE4a site.
fn rewritten_page() -> (Page, [usize; 2]) {
    let page = Page::new();
    page.write(0, &[0xCC; 0x1000]);
    for (at, code, _) in PARTS {
        page.write(at, code);
    }
    let mut sites = [0; 2];
    for ((at, instruction), site) in SSE4A_AT
        .into_iter()
        .zip([INSERTQ_WIDE, INSERTQ_THEN_MOVE])
        .zip(&mut sites)
    {
        let mut code = prologue();
        *site = at + code.len();
        code.extend(instruction);
        code.extend(epilogue());
        page.write(at, &code);
    }
    (page, sites)
}

/// Rewrites the code on `page`, on a processor without the console's
/// extensions; what became of its sites.
fn rewrite_page(page: &Page) -> Outcome {
    let bytes = unsafe { std::slice::from_raw_parts(page.base as *const u8, 0x1000) };
    let image = Image {
        base: page.at(0),
        sections: vec![Section {
            rva: 0,
            bytes,
            code: true,
        }],
        functions: Vec::new(),
        pointers: Vec::new(),
    };
    let mut outcome = decide(&image, bare(waitpkg()));
    apply(&image, &mut outcome);
    outcome
}

/// Calls `zero(start, end)` at `offset` on `page`.
fn zero(page: &Page, offset: usize, start: u64, end: u64) {
    let function =
        unsafe { std::mem::transmute::<u64, unsafe extern "system" fn(u64, u64)>(page.at(offset)) };
    unsafe { function(start, end) };
}

/// Code with each kind of site, rewritten, runs and does its work, and
/// its sites never fault: a pointer loop and a `CLZERO` loop zero their
/// lines, the wait comes back, the counter reads, and the `INSERTQ`s do
/// what the handler would. The `CLZERO` before a return is left, and the
/// handler answers it, one fault a call.
#[test]
fn rewritten_code_runs_without_faults() {
    INSTALLED.call_once(install);
    let (page, sse4a_sites) = rewritten_page();
    let outcome = rewrite_page(&page);
    let left: Vec<u64> = outcome
        .found
        .sites
        .iter()
        .zip(&outcome.fates)
        .filter(|(_, fate)| !matches!(fate, Fate::Rewritten(_)))
        .map(|(site, _)| u64::from(site.rva))
        .collect();
    assert_eq!(outcome.found.sites.len(), 8);
    assert_eq!(left, vec![0x080 + 3], "{:?}", outcome.fates);
    assert!(matches!(
        outcome.fates.last(),
        Some(Fate::Rewritten(Plan::Moved { .. }))
    ));
    let buffer = Low::new();
    for at in [0x000, 0x040] {
        buffer.fill(0xAA);
        zero(&page, at, buffer.at(64), buffer.at(64 * 9));
        let bytes = buffer.bytes();
        assert!(bytes[64..64 * 9].iter().all(|&byte| byte == 0));
        assert!(bytes[64 * 9..].iter().all(|&byte| byte == 0xAA));
    }
    buffer.fill(0xAA);
    zero(&page, 0x080, buffer.at(64 + 5), 0);
    assert!(buffer.bytes()[64..128].iter().all(|&byte| byte == 0));
    zero(&page, 0x0C0, buffer.at(0), 50_000);
    let read =
        unsafe { std::mem::transmute::<u64, unsafe extern "system" fn() -> u64>(page.at(0x100)) };
    let counter = unsafe { read() };
    assert!(u32::try_from(counter).is_ok());
    check_insertqs(&page);
    for (at, _, sites) in PARTS {
        for site in sites {
            let faults = tally::faults_at(page.at(at + site));
            let expected = (at == 0x080 && !Extension::Clzero.is_supported()).then_some(1);
            assert_eq!(faults, expected, "{:#x}", at + site);
        }
    }
    for site in sse4a_sites {
        assert_eq!(tally::faults_at(page.at(site)), None);
    }
    std::mem::forget(page);
}

/// The `INSERTQ`s on `page`, rewritten, do what the handler does: the
/// field of the immediate form, and the field the source's high quadword
/// names in the register form, with the flags and every other register
/// kept.
fn check_insertqs(page: &Page) {
    for seed in 1..=8 {
        let before = file(seed, 0x8D7);
        let mut after = before;
        page.call(SSE4A_AT[0], &mut after);
        let mut expected = before;
        expected[22] = insert(before[22], before[24], 8, 24);
        expected[23] = 0;
        assert_eq!(after[..32], expected[..32]);
        assert_eq!(after[FLAGS] & STATUS, 0x8D5);
        let mut after = before;
        page.call(SSE4A_AT[1], &mut after);
        let [length, index, ..] = before[5].to_le_bytes();
        let mut expected = before;
        expected[2] = insert(before[2], before[4], length & 63, index & 63);
        expected[3] = 0;
        assert_eq!(after[..32], expected[..32]);
        assert_eq!(after[FLAGS] & STATUS, 0x8D5);
        assert_eq!(after[33..FILE], before[33..FILE]);
    }
}

/// The game's executable's file name.
const EXECUTABLE: &str = "game_scarlett_master.exe";

/// The game's clearing of a large object: its address from the image's
/// base and its bytes. Its ten `CLZERO`s zero the object's lines from
/// +0x40 to +0x7440 in five loops of each of two shapes, one for an object
/// on a line and one for any other.
const CLEARING: (u32, usize) = (0x4E8_AA10, 433);

/// The bytes the clearing writes within, from the object.
const SPAN: usize = 0xDB00;

/// Room before the object, to see that nothing below it is written.
const BEFORE: usize = 0x100;

/// The file `name` in the game's folder `RAVANA_GAME_DIR` names, read;
/// none without one.
fn game_file(name: &str) -> Option<Vec<u8>> {
    let folder = std::env::var_os("RAVANA_GAME_DIR")?;
    std::fs::read(Path::new(&folder).join(name)).ok()
}

/// The image `file` holds, its sections read from their raw data, at its
/// preferred base.
fn file_image(file: &[u8]) -> Option<Image<'_>> {
    let headers = Headers::read(file)?;
    let sections = headers
        .sections
        .iter()
        .filter(|section| section.readable)
        .filter_map(|section| {
            let start = usize::try_from(section.file_at).ok()?;
            let length = usize::try_from(section.length).ok()?;
            Some(Section {
                rva: section.rva,
                bytes: file.get(start..start.checked_add(length)?)?,
                code: section.code,
            })
        })
        .collect();
    Some(Image::new(headers.preferred, sections, &headers))
}

/// Where the game's folder is given: the console instructions of each of
/// its executables and libraries, by kind, with each one's fate on a
/// processor without them, why each left one was, and the search's time.
#[test]
#[ignore = "survey: set RAVANA_GAME_DIR; cargo test --release -p ravana-runtime the_games_sites -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "a survey tells what it found")]
fn the_games_sites() {
    let Some(folder) = std::env::var_os("RAVANA_GAME_DIR") else {
        return;
    };
    let mut paths: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|extension| {
                extension.eq_ignore_ascii_case("exe") || extension.eq_ignore_ascii_case("dll")
            })
        })
        .collect();
    paths.sort();
    for path in paths {
        let file = std::fs::read(&path).unwrap();
        let Some(image) = file_image(&file) else {
            continue;
        };
        let started = Instant::now();
        let outcome = decide(&image, bare(true));
        let took = started.elapsed();
        let rewritten = outcome
            .fates
            .iter()
            .filter(|fate| matches!(fate, Fate::Rewritten(_)))
            .count();
        println!(
            "{}: {} sites, {rewritten} rewritten, {} left, searched in {:.0} ms",
            path.display(),
            outcome.found.sites.len(),
            outcome.fates.len() - rewritten,
            took.as_secs_f64() * 1e3
        );
        for (site, fate) in outcome.found.sites.iter().zip(&outcome.fates) {
            println!(
                "  +{:#x} {} ({} bytes): {fate:?}",
                site.rva,
                site.kind.name(),
                site.length
            );
        }
    }
}

/// `code` on its own executable page of `int3`s, at its start.
fn code_page(code: &[u8]) -> Page {
    let page = Page::new();
    page.write(0, &[0xCC; 0x1000]);
    page.write(0, code);
    page
}

/// A buffer of the clearing's span filled with `fill`, with room around
/// it to place an object at any offset in a line.
fn filled(fill: u8) -> Vec<u8> {
    vec![fill; SPAN + 2 * BEFORE + 128]
}

/// The object's address in `buffer`, `offset` past a line.
fn object_in(buffer: &mut [u8], offset: usize) -> u64 {
    let base = buffer.as_mut_ptr().expose_provenance();
    u64::try_from((base + BEFORE).next_multiple_of(64) + offset).unwrap()
}

/// Runs the clearing at `function` on an object `offset` past a line of a
/// buffer filled with `fill`; the buffer.
fn cleared(function: u64, offset: usize, fill: u8) -> Vec<u8> {
    let clear = unsafe { std::mem::transmute::<u64, unsafe extern "system" fn(u64)>(function) };
    let mut buffer = filled(fill);
    let object = object_in(&mut buffer, offset);
    unsafe { clear(object) };
    buffer
}

/// The game's clearing twice on pages of their own: as it is, its
/// `CLZERO`s answered by the handler, and rewritten; with what became of
/// the rewritten one's sites. `None` without the game's folder.
fn clearings() -> Option<(Page, Page, Outcome)> {
    let file = game_file(EXECUTABLE)?;
    let image = file_image(&file)?;
    let code = image.bytes(CLEARING.0, CLEARING.1)?;
    let answered = code_page(code);
    let rewritten = code_page(code);
    let outcome = rewrite_page(&rewritten);
    Some((answered, rewritten, outcome))
}

/// Where the game's folder is given: its clearing's ten `CLZERO`s are all
/// rewritten, and the clearing, rewritten, writes the bytes it writes with
/// each answered by the handler, for an object on a line and one 32 bytes
/// into one, and never faults.
#[test]
fn the_games_clearing_rewritten() {
    let Some((answered, rewritten, outcome)) = clearings() else {
        return;
    };
    INSTALLED.call_once(install);
    assert_eq!(outcome.found.sites.len(), 10);
    assert!(
        outcome
            .fates
            .iter()
            .all(|fate| matches!(fate, Fate::Rewritten(_))),
        "{:?}",
        outcome.fates
    );
    for (offset, fill) in [(0, 0xA5), (32, 0x5A), (0, 0xFF)] {
        let theirs = cleared(answered.at(0), offset, fill);
        let ours = cleared(rewritten.at(0), offset, fill);
        assert!(theirs == ours, "the bytes differ {offset} into a line");
        assert!(ours.iter().any(|&byte| byte != fill));
    }
    for site in &outcome.found.sites {
        assert_eq!(
            tally::faults_at(rewritten.at(0) + u64::from(site.rva)),
            None
        );
    }
    std::mem::forget(answered);
    std::mem::forget(rewritten);
}

/// A bench of a clearing's cost on its thread: the game's own with its
/// `CLZERO`s answered by the handler, against the same rewritten, paired
/// call by call over a few thousand calls. Prints the median and the 90th
/// percentile of each, in microseconds.
#[test]
#[ignore = "bench: set RAVANA_GAME_DIR; cargo test --release -p ravana-runtime clearing_cost -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn clearing_cost() {
    let Some((answered, rewritten, _)) = clearings() else {
        return;
    };
    INSTALLED.call_once(install);
    let mut buffer = filled(0x11);
    let object = object_in(&mut buffer, 0);
    let functions = [answered.at(0), rewritten.at(0)]
        .map(|at| unsafe { std::mem::transmute::<u64, unsafe extern "system" fn(u64)>(at) });
    let mut times = [Vec::new(), Vec::new()];
    for _ in 0..4000 {
        for (function, spans) in functions.iter().zip(&mut times) {
            let began = Instant::now();
            unsafe { function(object) };
            spans.push(began.elapsed());
        }
    }
    for (name, spans) in ["answered by the handler", "rewritten"]
        .iter()
        .zip(&mut times)
    {
        spans.sort_unstable();
        let at = |share: usize| -> Duration { spans[(spans.len() - 1) * share / 100] };
        println!(
            "the game's clearing, {name}: {:.2} us at the half, {:.2} us at the 90th",
            at(50).as_secs_f64() * 1e6,
            at(90).as_secs_f64() * 1e6
        );
    }
    std::mem::forget(answered);
    std::mem::forget(rewritten);
}
