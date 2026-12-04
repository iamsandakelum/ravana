//! Cases 8.3.3, 8.3.4, 8.3.5 and 8.3.9: rewritten write sites and changed
//! frame-rate reads, run against the instructions they replace. A small
//! harness loads every general register, the flags and every ymm register
//! from a register file, calls the code under test and stores them back.

use ravana_loader::patch::rate::{RateSite, SiteKind};
use ravana_loader::patch::sites;
use ravana_sys::vm::{self, Placement};

use crate::changes::{self, Skipped};

/// Quadwords of a register file: the sixteen general registers by number
/// (`rsp`'s unused), the flags, then the sixteen ymm registers, four
/// quadwords each.
const FILE: usize = 16 + 1 + 64;

/// Where the flags are in a register file.
const FLAGS: usize = 16;

/// Where the ymm registers start in a register file.
const YMM: usize = 17;

/// The status flags: carry, parity, adjust, zero, sign and overflow.
const STATUS: u64 = 0x8D5;

/// The status flags a byte `or` defines: all but adjust.
const OR_STATUS: u64 = 0x8C5;

/// `rsp`'s number.
const RSP: usize = 4;

/// `PAGE_EXECUTE_READWRITE`.
const EXECUTE_READ_WRITE: u32 = 0x40;

/// `PAGE_READWRITE`.
const READ_WRITE: u32 = 0x04;

/// `PAGE_READONLY`.
const READ_ONLY: u32 = 0x02;

/// Pages of the test's own, freed when dropped.
#[derive(Debug)]
struct Pages {
    /// The first byte.
    base: usize,
}

impl Pages {
    /// `count` committed pages with `protection`.
    fn new(count: usize, protection: u32) -> Self {
        let base = vm::allocate(
            None,
            count * 0x1000,
            0x3000,
            protection,
            Placement::ANYWHERE,
        )
        .unwrap();
        Self { base }
    }

    /// The address of `offset`.
    fn at(&self, offset: usize) -> usize {
        self.base + offset
    }

    /// Writes `bytes` at `offset`.
    fn write(&self, offset: usize, bytes: &[u8]) {
        let at = std::ptr::with_exposed_provenance_mut::<u8>(self.at(offset));
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len()) };
    }

    /// The `length` bytes at `offset`.
    fn read(&self, offset: usize, length: usize) -> Vec<u8> {
        let at = std::ptr::with_exposed_provenance::<u8>(self.at(offset));
        unsafe { std::slice::from_raw_parts(at, length) }.to_vec()
    }
}

impl Drop for Pages {
    /// Frees the pages.
    fn drop(&mut self) {
        let _ = unsafe { vm::free(self.base, 0, 0x8000) };
    }
}

/// `[rcx + 8 * number]` loaded into (`0x8B`) or stored from (`0x89`)
/// general register `number`.
fn general(code: &mut Vec<u8>, op: u8, number: u8) {
    let rex = 0x48 | if number >= 8 { 0x04 } else { 0 };
    code.extend([rex, op, 0x40 | ((number & 7) << 3) | 0x01, number * 8]);
}

/// `movdqu` of xmm `number` to (`0x7F`) or from (`0x6F`) `[rsp + at]`.
fn xmm_on_stack(code: &mut Vec<u8>, op: u8, number: u8, at: u32) {
    code.push(0xF3);
    if number >= 8 {
        code.push(0x44);
    }
    code.extend([0x0F, op, 0x84 | ((number & 7) << 3), 0x24]);
    code.extend(at.to_le_bytes());
}

/// `vmovdqu` of ymm `number` from (`0x6F`) or to (`0x7F`) `[rcx + at]`.
fn ymm_in_file(code: &mut Vec<u8>, op: u8, number: u8, at: u32) {
    let vex = if number >= 8 { 0x7E } else { 0xFE };
    code.extend([0xC5, vex, op, 0x81 | ((number & 7) << 3)]);
    code.extend(at.to_le_bytes());
}

/// The harness: `harness(file, code)` loads the registers from `file`,
/// calls `code` and stores them back, keeping what the caller must keep.
fn harness() -> Vec<u8> {
    let general_numbers = [0_u8, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    let flags = u32::try_from(8 * FLAGS).unwrap();
    let ymm = |number: u8| u32::try_from(8 * YMM).unwrap() + 32 * u32::from(number);
    let mut code = vec![
        0x53, 0x55, 0x56, 0x57, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57,
    ];
    code.extend([0x48, 0x81, 0xEC, 0xA8, 0, 0, 0]);
    for index in 0..10_u8 {
        xmm_on_stack(&mut code, 0x7F, 6 + index, 16 * u32::from(index));
    }
    code.extend([0x51, 0x52]);
    for number in 0..16 {
        ymm_in_file(&mut code, 0x6F, number, ymm(number));
    }
    code.extend([0xFF, 0xB1]);
    code.extend(flags.to_le_bytes());
    code.push(0x9D);
    for number in general_numbers {
        general(&mut code, 0x8B, number);
    }
    general(&mut code, 0x8B, 1);
    code.extend([0xFF, 0x14, 0x24, 0x51, 0x48, 0x8B, 0x4C, 0x24, 0x10]);
    for number in general_numbers {
        general(&mut code, 0x89, number);
    }
    code.extend([0x58, 0x48, 0x89, 0x41, 0x08, 0x9C, 0x58, 0x48, 0x89, 0x81]);
    code.extend(flags.to_le_bytes());
    for number in 0..16 {
        ymm_in_file(&mut code, 0x7F, number, ymm(number));
    }
    code.extend([0x48, 0x83, 0xC4, 0x10]);
    for index in 0..10_u8 {
        xmm_on_stack(&mut code, 0x6F, 6 + index, 16 * u32::from(index));
    }
    code.extend([0x48, 0x81, 0xC4, 0xA8, 0, 0, 0]);
    code.extend([
        0x41, 0x5F, 0x41, 0x5E, 0x41, 0x5D, 0x41, 0x5C, 0x5F, 0x5E, 0x5D, 0x5B,
    ]);
    code.extend([0xC5, 0xF8, 0x77, 0xC3]);
    code
}

/// A machine: the harness, the original instruction under test and its
/// rewritten copy, each followed by `ret`, in pages of their own.
#[derive(Debug)]
struct Machine {
    /// The harness's page.
    harness: Pages,
    /// The original's page.
    original: Pages,
    /// The rewritten copy's page.
    rewritten: Pages,
}

/// Where the code under test starts in its page.
const SITE: usize = 0x800;

impl Machine {
    /// A machine for `instruction`, rewritten with AVX2; `None` when the
    /// rewrite is refused.
    fn new(instruction: &[u8]) -> Result<Self, Skipped> {
        let machine = Self {
            harness: Pages::new(1, EXECUTE_READ_WRITE),
            original: Pages::new(1, EXECUTE_READ_WRITE),
            rewritten: Pages::new(1, EXECUTE_READ_WRITE),
        };
        machine.harness.write(0, &harness());
        for pages in [&machine.original, &machine.rewritten] {
            pages.write(SITE, instruction);
            pages.write(SITE + instruction.len(), &[0xC3; 17]);
        }
        changes::rewrite_site(machine.rewritten.at(SITE), true)?;
        Ok(machine)
    }

    /// Runs the code at `site` with `file`.
    fn run(&self, site: usize, file: &mut [u64; FILE]) {
        let harness = unsafe {
            std::mem::transmute::<usize, unsafe extern "system" fn(*mut u64, usize)>(
                self.harness.at(0),
            )
        };
        unsafe { harness(file.as_mut_ptr(), site) };
    }
}

/// A source of test values.
#[derive(Debug)]
struct Numbers(u64);

impl Numbers {
    /// The next value.
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A register file of its own, flags held to the status flags.
    fn file(&mut self) -> [u64; FILE] {
        let mut file = [0; FILE];
        for slot in &mut file {
            *slot = self.next();
        }
        file[FLAGS] = (file[FLAGS] & STATUS) | 0x2;
        file
    }
}

/// Runs `instruction`'s original and rewritten forms on the same register
/// file and memory (`buffer`, which `prepare` points the file at) and
/// checks they agree in memory, registers and the flags in `status`.
fn agree(machine: &Machine, buffer: &Pages, mut file: [u64; FILE], memory: &[u8], status: u64) {
    buffer.write(0, memory);
    let mut original = file;
    machine.run(machine.original.at(SITE), &mut original);
    let after_original = buffer.read(0, memory.len());
    buffer.write(0, memory);
    machine.run(machine.rewritten.at(SITE), &mut file);
    let after_rewritten = buffer.read(0, memory.len());
    assert_eq!(after_original, after_rewritten);
    for number in (0..16).filter(|&number| number != RSP) {
        assert_eq!(original[number], file[number], "register {number}");
    }
    assert_eq!(original[FLAGS] & status, file[FLAGS] & status, "flags");
    assert_eq!(original[YMM..], file[YMM..], "vector registers");
}

/// Case 8.3.3: a rewritten byte `or`, with and without a REX prefix, gives
/// the memory, registers and defined flags the original gives for every
/// old byte and five constants.
#[test]
fn rewritten_ors_agree_for_every_byte() {
    let buffer = Pages::new(1, READ_WRITE);
    let mut numbers = Numbers(0x0DD_BA11);
    for constant in [0x40_u8, 0x04, 0x7E, 0xFF, 0x21] {
        for (instruction, base, target) in [
            (vec![0x80, 0x8B, 0x40, 0x01, 0x00, 0x00, constant], 3, 0x140),
            (vec![0x41, 0x80, 0x4B, 0x27, constant], 11, 0x27),
        ] {
            let machine = Machine::new(&instruction).unwrap();
            for old in 0..=255_u8 {
                let mut file = numbers.file();
                file[base] = buffer.at(0) as u64;
                let mut memory = vec![0x99_u8; 0x200];
                memory[target] = old;
                agree(&machine, &buffer, file, &memory, OR_STATUS);
            }
        }
    }
}

/// Case 8.3.5: a rewritten `or` over a byte that already has its bits
/// writes nothing, so it runs over a read-only page without a fault.
#[test]
fn an_or_with_nothing_to_set_writes_nothing() {
    let machine = Machine::new(&[0x41, 0x80, 0x4B, 0x27, 0x40]).unwrap();
    let buffer = Pages::new(1, READ_WRITE);
    buffer.write(0x27, &[0x4C]);
    unsafe { vm::protect(buffer.base, 0x1000, READ_ONLY) }.unwrap();
    let mut file = Numbers(0x51DE).file();
    file[11] = buffer.at(0) as u64;
    machine.run(machine.rewritten.at(SITE), &mut file);
    assert_eq!(buffer.read(0x27, 1), [0x4C]);
}

/// A store of case 8.3.4: instruction, base register, index register and
/// its scale, and the alignment the address needs.
type Store = (&'static [u8], usize, Option<(usize, u64)>, u64);

/// The stores of case 8.3.4.
const STORES: [Store; 14] = [
    (&[0x89, 0x83, 0x40, 0x00, 0x00, 0x00], 3, None, 1),
    (&[0x48, 0x89, 0xB3, 0x48, 0x00, 0x00, 0x00], 3, None, 1),
    (
        &[0x4C, 0x89, 0x84, 0x8B, 0x10, 0x00, 0x00, 0x00],
        3,
        Some((1, 4)),
        1,
    ),
    (&[0x44, 0x89, 0x6C, 0x3D, 0x18], 5, Some((7, 1)), 1),
    (&[0x49, 0x89, 0x54, 0x24, 0x30], 12, None, 1),
    (
        &[0xC7, 0x83, 0x20, 0x00, 0x00, 0x00, 0x78, 0x56, 0x34, 0x12],
        3,
        None,
        1,
    ),
    (
        &[0x48, 0xC7, 0x43, 0x28, 0xF0, 0xFF, 0xFF, 0xFF],
        3,
        None,
        1,
    ),
    (
        &[0x49, 0xC7, 0x44, 0x24, 0x08, 0x00, 0x00, 0x00, 0x80],
        12,
        None,
        1,
    ),
    (&[0xC5, 0xFE, 0x7F, 0x43, 0x20], 3, None, 1),
    (&[0xC5, 0xFA, 0x7F, 0x4B, 0x10], 3, None, 1),
    (&[0xC5, 0x7C, 0x11, 0x4E, 0x08], 6, None, 1),
    (&[0xC5, 0x78, 0x29, 0x4F, 0x40], 7, None, 16),
    (&[0xC4, 0xC1, 0x7C, 0x29, 0x4D, 0x20], 13, None, 32),
    (&[0xC5, 0x7E, 0x7F, 0x4C, 0x4B, 0x08], 3, Some((1, 2)), 1),
];

/// Case 8.3.4: rewritten moves of registers and constants and vector
/// stores give the memory, registers and flags the originals give, over
/// memory that differs and memory that already holds what they store;
/// the latter they leave alone even on a read-only page.
#[test]
fn rewritten_stores_agree() {
    let buffer = Pages::new(1, READ_WRITE);
    let mut numbers = Numbers(0xFEED_F00D);
    for (instruction, base, index, alignment) in STORES {
        let machine =
            Machine::new(instruction).unwrap_or_else(|why| panic!("{instruction:02x?}: {why:?}"));
        for round in 0..200 {
            let mut file = numbers.file();
            let offset = usize::try_from(numbers.next() % 8).unwrap() * 64;
            let at = (buffer.at(0x100 + offset) as u64).next_multiple_of(alignment);
            file[base] = at;
            if let Some((register, scale)) = index {
                let step = numbers.next() % 8;
                file[register] = step;
                file[base] = at - step * scale;
            }
            let mut memory: Vec<u8> = (0..0x800)
                .map(|_| numbers.next().to_le_bytes()[0])
                .collect();
            if round % 2 == 1 {
                buffer.write(0, &memory);
                let mut first = file;
                machine.run(machine.original.at(SITE), &mut first);
                memory = buffer.read(0, memory.len());
                unsafe { vm::protect(buffer.base, 0x1000, READ_ONLY) }.unwrap();
                let mut quiet = file;
                machine.run(machine.rewritten.at(SITE), &mut quiet);
                assert_eq!(buffer.read(0, memory.len()), memory);
                unsafe { vm::protect(buffer.base, 0x1000, READ_WRITE) }.unwrap();
            }
            agree(&machine, &buffer, file, &memory, STATUS);
        }
    }
}

/// Case 8.3.4: a store too short for a jump is not rewritten, and its
/// bytes stay as they are.
#[test]
fn a_store_too_short_for_a_jump_stays() {
    let page = Pages::new(1, EXECUTE_READ_WRITE);
    page.write(SITE, &[0x48, 0x89, 0x43, 0x10, 0xC3]);
    assert!(matches!(
        changes::rewrite_site(page.at(SITE), true),
        Err(Skipped::Site(_))
    ));
    assert_eq!(page.read(SITE, 5), [0x48, 0x89, 0x43, 0x10, 0xC3]);
}

/// Case 8.3.3, the list applied: of the image's sites only the one that is
/// a recognised write is rewritten.
#[test]
fn a_site_list_rewrites_what_it_can() {
    let page = Pages::new(1, EXECUTE_READ_WRITE);
    page.write(0, &[0x90; 0x80]);
    page.write(0x40, &[0x41, 0x80, 0x4B, 0x27, 0x40, 0xC3]);
    let text = "Other.exe 40\nT.EXE 0x40\nt.exe 40\nt.exe 7\nt.exe\n";
    let offsets = sites::sites(text, "t.exe", 0x1000);
    assert_eq!(offsets, [0x40, 7]);
    assert_eq!(changes::rewrite_sites(page.base, &offsets, true), 1);
    assert_eq!(page.read(0x40, 1), [0xE9]);
    assert_eq!(page.read(7, 1), [0x90]);
}

/// Case 8.3.9: in a test page, a site whose bytes hash as recorded has its
/// first bytes changed and no others; a site that differs in one byte and
/// one that runs past the end are left as they are; a changed simulation
/// rate read gives the rate asked for when called.
#[test]
fn frame_rate_sites_in_a_test_page() {
    let page = Pages::new(1, EXECUTE_READ_WRITE);
    let stock: Vec<u8> = (0..56_u8)
        .map(|byte| byte.wrapping_mul(29).wrapping_add(3))
        .collect();
    let hash: &'static str = blake3::hash(&stock).to_hex().to_string().leak();
    page.write(0x100, &stock);
    let mut other = stock.clone();
    other[17] ^= 0x01;
    page.write(0x200, &other);
    page.write(0xFE0, &stock[..0x20]);
    let setting = |rva| RateSite {
        rva,
        kind: SiteKind::SettingLoad,
        length: 56,
        hash,
    };
    let mut simulation = vec![0xCC_u8; 20];
    simulation.extend([0xC5, 0xFA, 0x2A, 0xC0, 0xC3]);
    page.write(0x300, &simulation);
    let simulation_hash: &'static str = blake3::hash(&simulation).to_hex().to_string().leak();
    let simulation_site = RateSite {
        rva: 0x300,
        kind: SiteKind::SimulationRate,
        length: 25,
        hash: simulation_hash,
    };
    let sites = [
        setting(0x100),
        setting(0x200),
        setting(0xFE0),
        simulation_site,
    ];
    assert_eq!(changes::change_rate(page.base, 0x1000, &sites, 75), 2);
    assert_eq!(page.read(0x100, 6), [0xB8, 0x4B, 0, 0, 0, 0x90]);
    assert_eq!(page.read(0x106, 50), stock[6..]);
    assert_eq!(page.read(0x200, 56), other);
    assert_eq!(page.read(0xFE0, 0x20), stock[..0x20]);
    let rate =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn() -> f32>(page.at(0x300)) };
    assert!((unsafe { rate() } - 75.0).abs() < f32::EPSILON);
}
