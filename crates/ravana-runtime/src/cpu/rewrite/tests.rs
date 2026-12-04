//! Tests of rewriting, on this processor: SSE4a instructions in code of the
//! test's own fault and are answered, the busy ones are rewritten into
//! jumps to trampolines, and the breakpoint of a rewrite in flight and a
//! fault on the old bytes are answered too. The tests' code pages are never
//! freed, as sites stay known.

use std::sync::Once;

use super::{REWRITE_AFTER, answer, faults};
use crate::cpu::sse4a::{extract, insert};
use crate::cpu::testing::{
    FILE, FLAGS, Page, STATUS, context_of, epilogue, file, prologue, registers_of,
};
use crate::cpu::{CONTINUE_EXECUTION, install};

/// The handler, installed once for every test.
static INSTALLED: Once = Once::new();

/// What an instruction does to a register file.
type Effect = fn(&mut [u64; FILE]);

/// The field length and index in bits 5:0 and 13:8 of `quadword`.
fn fields(quadword: u64) -> (u8, u8) {
    let bytes = quadword.to_le_bytes();
    (bytes[0] & 63, bytes[1] & 63)
}

/// Each form, what it does, and whether it is rewritten.
const CASES: [(&[u8], Effect, bool); 7] = [
    (
        &[0xF2, 0x0F, 0x78, 0xC1, 0x10, 0x10],
        |file| {
            file[0] = insert(file[0], file[2], 16, 16);
            file[1] = 0;
        },
        true,
    ),
    (
        &[0xF2, 0x45, 0x0F, 0x78, 0xDC, 0x08, 0x18],
        |file| {
            file[22] = insert(file[22], file[24], 8, 24);
            file[23] = 0;
        },
        true,
    ),
    (
        &[0x66, 0x0F, 0x78, 0xC2, 0x0C, 0x34],
        |file| {
            file[4] = extract(file[4], 12, 52);
            file[5] = 0;
        },
        true,
    ),
    (
        &[0x66, 0x41, 0x0F, 0x79, 0xC1],
        |file| {
            let (length, index) = fields(file[18]);
            file[0] = extract(file[0], length, index);
            file[1] = 0;
        },
        false,
    ),
    (
        &[0xF2, 0x0F, 0x79, 0xCA],
        |file| {
            let (length, index) = fields(file[5]);
            file[2] = insert(file[2], file[4], length, index);
            file[3] = 0;
        },
        false,
    ),
    (
        &[0xF2, 0x0F, 0x2B, 0x99, 0x20, 0x01, 0x00, 0x00],
        |file| file[36] = file[6],
        false,
    ),
    (
        &[0xF3, 0x0F, 0x2B, 0xA1, 0x28, 0x01, 0x00, 0x00],
        |file| file[37] = (file[37] & !0xFFFF_FFFF) | (file[8] & 0xFFFF_FFFF),
        false,
    ),
];

/// A page holding a function of a register file around `instruction`, and
/// the instruction's offset in it.
fn function(instruction: &[u8]) -> (Page, usize) {
    let page = Page::new();
    let mut code = prologue();
    let site = code.len();
    code.extend(instruction);
    code.extend(epilogue());
    page.write(0, &code);
    (page, site)
}

/// Calls the function on `page` with a register file of `seed`'s and
/// checks it does `effect`, keeping the flags.
fn check(page: &Page, seed: u64, effect: Effect) {
    let before = file(seed, 0x8D7);
    let mut expected = before;
    effect(&mut expected);
    let mut after = before;
    page.call(0, &mut after);
    assert_eq!(after[..32], expected[..32], "seed {seed}");
    assert_eq!(after[FLAGS] & STATUS, 0x8D5, "seed {seed}");
    assert_eq!(after[33..], expected[33..], "seed {seed}");
}

/// Each form faults and is answered at every pass; those with trampolines
/// are rewritten at the fault that makes [`REWRITE_AFTER`] and run natively
/// from then on, and the others stay as they are.
#[test]
fn busy_instructions_are_rewritten() {
    if std::is_x86_feature_detected!("sse4a") {
        return;
    }
    INSTALLED.call_once(install);
    for (instruction, effect, rewritten) in CASES {
        let (page, site) = function(instruction);
        for seed in 1..=REWRITE_AFTER + 4 {
            check(&page, seed, effect);
        }
        let counted = faults(page.at(site));
        let expected = if rewritten {
            REWRITE_AFTER
        } else {
            REWRITE_AFTER + 4
        };
        assert_eq!(counted, Some(expected), "{instruction:02x?}");
        assert_eq!(page.byte(site) == 0xE9, rewritten, "{instruction:02x?}");
        std::mem::forget(page);
    }
}

/// A thread that meets the breakpoint of a rewrite in flight runs the
/// trampoline, and a fault on the old bytes answered late is answered from
/// the instruction kept, whatever the bytes are by then.
#[test]
fn rewrites_in_flight_are_answered() {
    if std::is_x86_feature_detected!("sse4a") {
        return;
    }
    INSTALLED.call_once(install);
    let (instruction, effect, _) = CASES[1];
    let (page, site) = function(instruction);
    for seed in 1..=REWRITE_AFTER {
        check(&page, seed, effect);
    }
    assert_eq!(page.byte(site), 0xE9);
    page.write(site, &[0xCC]);
    check(&page, 100, effect);
    page.write(site, &[0xE9]);
    let before = file(200, 0);
    let mut expected = before;
    effect(&mut expected);
    let mut context = context_of(&before);
    context.Rip = page.at(site);
    let mut stale = [0x90; 16];
    stale[0] = 0xE9;
    assert_eq!(unsafe { answer(&mut context, &stale) }, CONTINUE_EXECUTION);
    assert_eq!(context.Rip, page.at(site) + 7);
    assert_eq!(registers_of(&context), expected[..32].to_vec());
    std::mem::forget(page);
}
