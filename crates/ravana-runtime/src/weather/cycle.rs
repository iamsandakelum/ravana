//! The game's weather cycle, fixed where its own code goes wrong, unless
//! `RAVANA_WEATHER_CYCLE=0`. The game shifts its weather schedule from the
//! world's clock by whole days (`+0xAB46140`) and a fraction of a day
//! (`+0xAB46144`): the live weather (`+0x2370F50`) reads the schedule the
//! fraction's hours ahead, its evaluation adding the days, and a hold on
//! the schedule (`+0xAB461C8`, seconds since 1970) ends once the clock
//! shifted by both passes it (`+0x23710A0`). Five of its steps go wrong:
//!
//! - when a timed change hands the weather back to the schedule, the
//!   release (the second stage of `+0x2371B40`) looks at the schedule
//!   ahead twice (`+0x2371C86`, `+0x2371CEB`) and the hand-back looks at
//!   it now (`+0x2370E5A`), each leaving out the fraction, and works out
//!   the hold from the unshifted clock: after a mission the weather stood
//!   still for up to a schedule's days, or turned over at once. The looks
//!   now add the fraction as the live weather does, and the hold's date
//!   and the comparison after it take the clock shifted as the hold's end
//!   is (`+0x2371DF3`);
//! - the schedule's previous day (`+0x2370F00`) is `(day - 1) % n`
//!   unsigned, so day 0 read `0xFFFFFFFF % n`, another day unless n is a
//!   power of two; it is now `(day + n - 1) % n`;
//! - a script's clear of a persisting weather (`+0x3EB8510`) did nothing
//!   while none was persisting, yet a timed change under way that
//!   persists (`+0x3E950F0` starts one) then made its weather persist when
//!   it ended, and nothing let go of it; the clear now has such a change
//!   hand back to the schedule at its end;
//! - a timed change counted its time down on every pass of its update,
//!   though only the frame's last may end it, so the camera's extra pass
//!   on a frame that cuts took a second frame's time off; that pass now
//!   counts none (`+0x2371B90`);
//! - the blend of a weather value (`+0x5384EE0`) stored the new value
//!   before it read the old one, so its limit of 0.1 a second on how fast
//!   three values move measured `new - new`, and they jumped to each new
//!   weather's at once; the old value is now read first. The fourth value
//!   that asks for the limit is scaled after the blend and stored back in
//!   place (`+0x1F6D228`), so it no longer asks (`+0x1F6D11E`) and keeps
//!   the value whole, as it always had it.
//!
//! Build 1.0.2.1 only: every site is checked first, and nothing is
//! written where one differs.

use std::sync::atomic::AtomicU64;

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, Frame, PatchError, detour};

/// Whether the game's weather cycle is fixed: `RAVANA_WEATHER_CYCLE`, on
/// unless 0.
static WEATHER_CYCLE: Flag = Flag::new("RAVANA_WEATHER_CYCLE", Rule::OnUnlessZero);

/// The world's clock: 32 bytes, the day, month and year from its fifth
/// byte, the hour, minute and second from its seventeenth.
const CLOCK: usize = 0xAB5_CDC0;

/// The schedule's shift in whole days, four bytes.
const DAY_OFFSET: usize = 0xAB4_6140;

/// The schedule's shift in a fraction of a day, a float.
const TIME_OFFSET: usize = 0xAB4_6144;

/// The game's 24.0, the hours of a day.
const HOURS_PER_DAY: usize = 0x615_AEC0;

/// The game's 86400.0, the seconds of a day.
const SECONDS_PER_DAY: usize = 0x615_AEC4;

/// `add_seconds(date_time, seconds)`.
const ADD_SECONDS: usize = 0x51A_CFB0;

/// `add_days(date_time, days)`.
const ADD_DAYS: usize = 0x51A_D0A0;

/// The date's constructor, the date in `rcx`.
const DATE_INIT: usize = 0x51A_CD00;

/// The time's constructor, the time in `rcx`.
const TIME_INIT: usize = 0x4EB_B6E0;

/// `set_date(date, day, month, year)`.
const SET_DATE: usize = 0x51A_CD40;

/// `set_time(time, from)`.
const SET_TIME: usize = 0x189_5250;

/// The schedule's evaluation the hours in `xmm0` ahead of the clock.
const EVALUATE: usize = 0x158_1280;

/// The schedule's previous day after its loads of the day and the count:
/// `dec eax`, `xor edx, edx`, `div ecx`, the day's weather looked up, and
/// two bytes of the padding after its `ret`; a leaf no unwind entry
/// covers.
const PREVIOUS_DAY: usize = 0x237_0F28;

/// The bytes at [`PREVIOUS_DAY`].
const PREVIOUS_DAY_CODE: [u8; 28] = [
    0xFF, 0xC8, 0x31, 0xD2, 0xF7, 0xF1, 0x41, 0x8B, 0x04, 0x91, 0x48, 0x8D, 0x04, 0x80, 0x48, 0xC1,
    0xE0, 0x04, 0x48, 0x03, 0x05, 0xE7, 0x55, 0x7D, 0x08, 0xC3, 0xCC, 0xCC,
];

/// The previous day as `(day + n - 1) % n`: `lea eax, [rax+rcx-1]` in the
/// decrement's place, the rest two bytes on, the lookup's displacement
/// aimed again.
const PREVIOUS_DAY_FIXED: [u8; 28] = [
    0x8D, 0x44, 0x08, 0xFF, 0x31, 0xD2, 0xF7, 0xF1, 0x41, 0x8B, 0x04, 0x91, 0x48, 0x8D, 0x04, 0x80,
    0x48, 0xC1, 0xE0, 0x04, 0x48, 0x03, 0x05, 0xE5, 0x55, 0x7D, 0x08, 0xC3,
];

/// The clear of a persisting weather after its read of the persisting
/// type: `test ecx, ecx`, `js` to its `ret`, the hand-back with a pick to
/// fall back on, and seven bytes of the padding after it; a leaf.
const CLEAR: usize = 0x3EB_8516;

/// The bytes at [`CLEAR`].
const CLEAR_CODE: [u8; 19] = [
    0x85, 0xC9, 0x78, 0x07, 0xB2, 0x01, 0xE9, 0xEF, 0x86, 0x4B, 0xFE, 0xC3, 0xCC, 0xCC, 0xCC, 0xCC,
    0xCC, 0xCC, 0xCC,
];

/// The clear with none persisting: the timed change's flag that it
/// persists cleared, `mov byte [rip+...], 0`, then `ret`; with a type
/// persisting, the hand-back as before.
const CLEAR_FIXED: [u8; 19] = [
    0x85, 0xC9, 0x79, 0x08, 0xC6, 0x05, 0xA4, 0xDC, 0xC8, 0x06, 0x00, 0xC3, 0xB2, 0x01, 0xE9, 0xE7,
    0x86, 0x4B, 0xFE,
];

/// The hand-back's look at the schedule now: the call of the evaluation,
/// then its `nop`, `add rsp, 0x38` and `ret`.
const LOOK: usize = 0x237_0E5A;

/// The bytes at [`LOOK`].
const LOOK_CODE: [u8; 11] = [
    0xE8, 0x21, 0x04, 0x21, 0xFF, 0x90, 0x48, 0x83, 0xC4, 0x38, 0xC3,
];

/// The release's two looks ahead: `vzeroupper` and the call of
/// [`ADD_SECONDS`] on the copy of the clock.
const PROBES: [usize; 2] = [0x237_1C83, 0x237_1CE8];

/// The bytes at each of [`PROBES`].
const PROBE_CODES: [[u8; 8]; 2] = [
    [0xC5, 0xF8, 0x77, 0xE8, 0x25, 0xB3, 0xE3, 0x02],
    [0xC5, 0xF8, 0x77, 0xE8, 0xC0, 0xB2, 0xE3, 0x02],
];

/// Where in each of [`PROBE_CODES`] the call starts.
const PROBE_CALL: usize = 3;

/// The release's hold: `lea rbx, [rsp+0x70]`, `mov rdx, rdi`,
/// `mov rcx, rbx`, from [`HOLD_CALL`] the call making the date-time of the
/// clock's date and the time the segment ends (`+0x30136A0`), out in `rcx`
/// and the time in `rdx`, then `lea rcx, [rip+...]`, the clock, the
/// comparison's first argument.
const HOLD: usize = 0x237_1DE8;

/// The bytes at [`HOLD`].
const HOLD_CODE: [u8; 23] = [
    0x48, 0x8D, 0x5C, 0x24, 0x70, 0x48, 0x89, 0xFA, 0x48, 0x89, 0xD9, 0xE8, 0xA8, 0x18, 0xCA, 0x00,
    0x48, 0x8D, 0x0D, 0xC1, 0xAF, 0x7E, 0x08,
];

/// Where in [`HOLD_CODE`] the call starts: it and the `lea` after it are
/// written over.
const HOLD_CALL: usize = 11;

/// The date-time the hold's call makes.
const HOLD_MAKES: usize = 0x301_36A0;

/// The date-time the hold's call makes, whole: the date and the time
/// made, the clock's date set and the time set.
const HOLD_MAKES_CODE: [u8; 60] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xD6, 0x48, 0x89, 0xCF, 0xE8, 0x4E, 0x96,
    0x19, 0x02, 0x48, 0x8D, 0x5F, 0x10, 0x48, 0x89, 0xD9, 0xE8, 0x22, 0x80, 0xEA, 0x01, 0x48, 0x89,
    0xF9, 0xE8, 0xBA, 0xFF, 0xFF, 0xFF, 0x48, 0x89, 0xD9, 0x48, 0x89, 0xF2, 0xE8, 0x7F, 0x1B, 0x88,
    0xFE, 0x48, 0x89, 0xF8, 0x48, 0x83, 0xC4, 0x20, 0x5B, 0x5F, 0x5E, 0xC3,
];

/// The setting of the clock's date the hold's call makes: the clock's day,
/// month and year into `edx`, `r8d` and `r9d`, then on to [`SET_DATE`].
const CLOCK_DATE: usize = 0x301_3680;

/// The bytes at [`CLOCK_DATE`].
const CLOCK_DATE_CODE: [u8; 25] = [
    0x44, 0x8B, 0x0D, 0x45, 0x97, 0xB4, 0x07, 0x44, 0x8B, 0x05, 0x3A, 0x97, 0xB4, 0x07, 0x8B, 0x15,
    0x30, 0x97, 0xB4, 0x07, 0xE9, 0xA7, 0x96, 0x19, 0x02,
];

/// A timed change's update after its loads of the frame's time into
/// `xmm0` and of 1.0 into `xmm6`: `vbroadcastss xmm3, [1.0]` and
/// `vxorps xmm2, xmm2, xmm2`, before `remaining -= time * 1000`; `al`
/// holds the update's flag that its pass may end the change.
const TICK: usize = 0x237_1B90;

/// The bytes at [`TICK`].
const TICK_CODE: [u8; 13] = [
    0xC4, 0xE2, 0x79, 0x18, 0x1D, 0x3F, 0x53, 0xC5, 0x03, 0xC5, 0xE8, 0x57, 0xD2,
];

/// The code the tick calls in its place: `vbroadcastss xmm3, xmm6`,
/// `vxorps xmm2, xmm2, xmm2`, then, where `al` is 0, `vxorps xmm0, xmm0,
/// xmm0`, a pass that counts no time, and `ret`; only `xmm0`, `xmm2`,
/// `xmm3` and the flags change, which the code after reads none of before
/// writing.
const TICK_STUB: [u8; 18] = [
    0xC4, 0xE2, 0x79, 0x18, 0xDE, 0xC5, 0xE8, 0x57, 0xD2, 0x84, 0xC0, 0x75, 0x04, 0xC5, 0xF8, 0x57,
    0xC0, 0xC3,
];

/// The blend from its store of the new value to the end of the padding
/// after it; a leaf, `rcx` the value, a byte on the stack asking for the
/// limit and `al` holding it.
const BLEND: usize = 0x538_4F07;

/// The bytes at [`BLEND`].
const BLEND_CODE: [u8; 105] = [
    0xC5, 0xFA, 0x11, 0x01, 0x84, 0xC0, 0x74, 0x09, 0x83, 0x3D, 0x9A, 0x12, 0x7C, 0x05, 0xFF, 0x74,
    0x01, 0xC3, 0xC5, 0xFA, 0x10, 0x0D, 0x2B, 0xA0, 0x83, 0x05, 0xC4, 0xE2, 0x79, 0x18, 0x1D, 0xE6,
    0x1F, 0xC4, 0x00, 0xC5, 0xFA, 0x5C, 0xD0, 0xC5, 0xF2, 0x59, 0x0D, 0xEA, 0x20, 0xC4, 0x00, 0xC5,
    0xE8, 0x57, 0xE3, 0xC5, 0xDA, 0x5F, 0xE2, 0xC5, 0xF8, 0x2E, 0xCC, 0x77, 0xD4, 0xC5, 0xD8, 0x57,
    0xE4, 0xC5, 0xF0, 0x57, 0xDB, 0xC5, 0xDA, 0xC2, 0xD2, 0x01, 0xC4, 0xE3, 0x61, 0x4A, 0xC9, 0x20,
    0xC5, 0xFA, 0x58, 0xC1, 0xC5, 0xFA, 0x11, 0x01, 0xEB, 0xB7, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
    0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
];

/// The blend with the old value read first into `xmm5`, which the blend
/// does not use: the difference and the step taken from it, and the new
/// value stored on each way out that takes it whole, in a tail where the
/// padding was. Each instruction with a RIP-relative field stays where it
/// was.
const BLEND_FIXED: [u8; 105] = [
    0xC5, 0xFA, 0x10, 0x29, 0x84, 0xC0, 0x74, 0x52, 0x83, 0x3D, 0x9A, 0x12, 0x7C, 0x05, 0xFF, 0x75,
    0x49, 0x90, 0xC5, 0xFA, 0x10, 0x0D, 0x2B, 0xA0, 0x83, 0x05, 0xC4, 0xE2, 0x79, 0x18, 0x1D, 0xE6,
    0x1F, 0xC4, 0x00, 0xC5, 0xFA, 0x5C, 0xD5, 0xC5, 0xF2, 0x59, 0x0D, 0xEA, 0x20, 0xC4, 0x00, 0xC5,
    0xE8, 0x57, 0xE3, 0xC5, 0xDA, 0x5F, 0xE2, 0xC5, 0xF8, 0x2E, 0xCC, 0x77, 0x1D, 0xC5, 0xD8, 0x57,
    0xE4, 0xC5, 0xF0, 0x57, 0xDB, 0xC5, 0xDA, 0xC2, 0xD2, 0x01, 0xC4, 0xE3, 0x61, 0x4A, 0xC9, 0x20,
    0xC5, 0xD2, 0x58, 0xC1, 0xC5, 0xFA, 0x11, 0x01, 0xC3, 0xCC, 0xC5, 0xFA, 0x11, 0x01, 0xC3, 0xCC,
    0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
];

/// The scaled value's call of the blend asking for the limit:
/// `mov byte [rsp+0x20], 1`.
const SCALED: usize = 0x1F6_D11E;

/// The bytes at [`SCALED`].
const SCALED_CODE: [u8; 5] = [0xC6, 0x44, 0x24, 0x20, 0x01];

/// The scaled value's call asking for no limit.
const SCALED_FIXED: [u8; 5] = [0xC6, 0x44, 0x24, 0x20, 0x00];

/// The hold's end, from its read of the whole days: the clock shifted by
/// [`ADD_DAYS`] and by [`ADD_SECONDS`] of `trunc(fraction * 86400)`, the
/// shift the fixes take after it.
const EXPIRY: usize = 0x237_10A9;

/// The bytes at [`EXPIRY`].
const EXPIRY_CODE: [u8; 54] = [
    0x8B, 0x15, 0x91, 0x50, 0x7D, 0x08, 0x48, 0x8D, 0x74, 0x24, 0x20, 0x48, 0x89, 0xF1, 0xC5, 0xFC,
    0x11, 0x06, 0xC5, 0xF8, 0x77, 0xE8, 0xDD, 0xBF, 0xE3, 0x02, 0xC5, 0xFA, 0x10, 0x05, 0x79, 0x50,
    0x7D, 0x08, 0x48, 0x89, 0xF1, 0xC5, 0xFA, 0x59, 0x05, 0xEE, 0x9D, 0xDE, 0x03, 0xC5, 0xFA, 0x2C,
    0xD0, 0xE8, 0xD1, 0xBE, 0xE3, 0x02,
];

/// The live weather's look at the schedule: the fraction times 24.0 hours
/// ahead into [`EVALUATE`], the look the hand-back's now matches.
const LIVE: usize = 0x237_0FD8;

/// The bytes at [`LIVE`].
const LIVE_CODE: [u8; 31] = [
    0xC5, 0xFA, 0x10, 0x05, 0x64, 0x51, 0x7D, 0x08, 0x4C, 0x8D, 0x05, 0xA9, 0x51, 0x7D, 0x08, 0x48,
    0x89, 0xF2, 0xC5, 0xFA, 0x59, 0x05, 0xCE, 0x9E, 0xDE, 0x03, 0xE8, 0x89, 0x02, 0x21, 0xFF,
];

/// The bytes the hold's code keeps on the stack below its return address.
const HOLD_FRAME: u8 = 0x48;

/// The most bytes the hold's code takes.
const HOLD_ROOM: u64 = 256;

/// The most bytes the look's and a probe's code take.
const STEP_ROOM: u64 = 48;

/// The clock shifted as the hold's end is, which the hold's code writes and
/// hands the comparison after it; the weather's update alone runs it.
static SHIFTED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The addresses the code put in the game's place calls and reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Places {
    /// The world's clock.
    clock: u64,
    /// The shift in whole days.
    day_offset: u64,
    /// The shift in a fraction of a day.
    time_offset: u64,
    /// The game's 24.0.
    hours_per_day: u64,
    /// The game's 86400.0.
    seconds_per_day: u64,
    /// `add_seconds`.
    add_seconds: u64,
    /// `add_days`.
    add_days: u64,
    /// The date's constructor.
    date_init: u64,
    /// The time's constructor.
    time_init: u64,
    /// `set_date`.
    set_date: u64,
    /// `set_time`.
    set_time: u64,
    /// The schedule's evaluation.
    evaluate: u64,
    /// The shifted clock.
    shifted: u64,
}

impl Places {
    /// The places in the image at `base`, the shifted clock Ravana's.
    fn of(base: u64) -> Self {
        let at = |offset: usize| base + offset as u64;
        Self {
            clock: at(CLOCK),
            day_offset: at(DAY_OFFSET),
            time_offset: at(TIME_OFFSET),
            hours_per_day: at(HOURS_PER_DAY),
            seconds_per_day: at(SECONDS_PER_DAY),
            add_seconds: at(ADD_SECONDS),
            add_days: at(ADD_DAYS),
            date_init: at(DATE_INIT),
            time_init: at(TIME_INIT),
            set_date: at(SET_DATE),
            set_time: at(SET_TIME),
            evaluate: at(EVALUATE),
            shifted: SHIFTED.as_ptr() as u64,
        }
    }
}

/// `opcode` and the eight bytes of `value`: `mov rax, imm64` for
/// `[0x48, 0xB8]`, `mov rcx, imm64` for `[0x48, 0xB9]`.
fn wide(code: &mut Vec<u8>, opcode: [u8; 2], value: u64) {
    code.extend_from_slice(&opcode);
    code.extend_from_slice(&value.to_le_bytes());
}

/// `mov rax, imm64`.
const MOVE_RAX: [u8; 2] = [0x48, 0xB8];

/// `mov rcx, imm64`.
const MOVE_RCX: [u8; 2] = [0x48, 0xB9];

/// `call rax`.
const CALL_RAX: [u8; 2] = [0xFF, 0xD0];

/// `jmp rax`.
const JUMP_RAX: [u8; 2] = [0xFF, 0xE0];

/// The code a probe calls in place of `add_seconds(date_time, seconds)`:
/// `trunc(fraction * 86400)` added to the seconds in `edx`, as the hold's
/// end shifts the clock, then on to `add_seconds`. Only `rax` and `xmm0`
/// change, neither an argument; no stack.
fn probe_code(places: &Places) -> Vec<u8> {
    let mut code = Vec::with_capacity(44);
    wide(&mut code, MOVE_RAX, places.time_offset);
    code.extend_from_slice(&[0xC5, 0xFA, 0x10, 0x00]);
    wide(&mut code, MOVE_RAX, places.seconds_per_day);
    code.extend_from_slice(&[0xC5, 0xFA, 0x59, 0x00, 0xC5, 0xFA, 0x2C, 0xC0, 0x01, 0xC2]);
    wide(&mut code, MOVE_RAX, places.add_seconds);
    code.extend_from_slice(&JUMP_RAX);
    code
}

/// The code the hand-back's look calls in place of the evaluation the
/// hours in `xmm0` ahead: `fraction * 24` added to the hours, as the live
/// weather reads the schedule, then on to the evaluation; at 0 hours the
/// live weather's own hours to the bit. Only `rax` and `xmm1` change,
/// neither an argument; no stack.
fn look_code(places: &Places) -> Vec<u8> {
    let mut code = Vec::with_capacity(44);
    wide(&mut code, MOVE_RAX, places.time_offset);
    code.extend_from_slice(&[0xC5, 0xFA, 0x10, 0x08]);
    wide(&mut code, MOVE_RAX, places.hours_per_day);
    code.extend_from_slice(&[0xC5, 0xF2, 0x59, 0x08, 0xC5, 0xFA, 0x58, 0xC1]);
    wide(&mut code, MOVE_RAX, places.evaluate);
    code.extend_from_slice(&JUMP_RAX);
    code
}

/// `mov rcx, [rsp+0x30]`, the date-time made, kept in the frame.
const OUT_IN_RCX: [u8; 5] = [0x48, 0x8B, 0x4C, 0x24, 0x30];

/// `add rcx, 0x10`, the time of a date-time.
const TIME_OF_RCX: [u8; 4] = [0x48, 0x83, 0xC1, 0x10];

/// The code the hold calls in place of the date-time of the clock's date
/// and the time the segment ends (`rcx` out, `rdx` the time): the clock
/// copied into the shifted clock and shifted by the whole days and
/// `trunc(fraction * 86400)` seconds, as the hold's end shifts it; then the
/// game's steps, the date made, the time made, the shifted clock's date
/// set and the time set; `rax` the date-time made, as the game's answers,
/// and `rcx` the shifted clock, the comparison's first argument after it.
/// Its frame is `sub rsp, 0x48` alone, the date-time and the time kept in
/// it: no other register of the caller's is touched.
fn hold_code(places: &Places) -> Vec<u8> {
    let call = |code: &mut Vec<u8>, function: u64| {
        wide(code, MOVE_RAX, function);
        code.extend_from_slice(&CALL_RAX);
    };
    let mut code = Vec::with_capacity(240);
    code.extend_from_slice(&[0x48, 0x83, 0xEC, HOLD_FRAME]);
    code.extend_from_slice(&[0x48, 0x89, 0x4C, 0x24, 0x30, 0x48, 0x89, 0x54, 0x24, 0x38]);
    wide(&mut code, MOVE_RAX, places.clock);
    code.extend_from_slice(&[0xC5, 0xFC, 0x10, 0x00]);
    wide(&mut code, MOVE_RCX, places.shifted);
    code.extend_from_slice(&[0xC5, 0xFC, 0x11, 0x01, 0xC5, 0xF8, 0x77]);
    wide(&mut code, MOVE_RAX, places.day_offset);
    code.extend_from_slice(&[0x8B, 0x10]);
    call(&mut code, places.add_days);
    wide(&mut code, MOVE_RAX, places.time_offset);
    code.extend_from_slice(&[0xC5, 0xFA, 0x10, 0x00]);
    wide(&mut code, MOVE_RAX, places.seconds_per_day);
    code.extend_from_slice(&[0xC5, 0xFA, 0x59, 0x00, 0xC5, 0xFA, 0x2C, 0xD0]);
    wide(&mut code, MOVE_RCX, places.shifted);
    call(&mut code, places.add_seconds);
    code.extend_from_slice(&OUT_IN_RCX);
    call(&mut code, places.date_init);
    code.extend_from_slice(&OUT_IN_RCX);
    code.extend_from_slice(&TIME_OF_RCX);
    call(&mut code, places.time_init);
    wide(&mut code, MOVE_RAX, places.shifted);
    code.extend_from_slice(&[
        0x8B, 0x50, 0x04, 0x44, 0x8B, 0x40, 0x08, 0x44, 0x8B, 0x48, 0x0C,
    ]);
    code.extend_from_slice(&OUT_IN_RCX);
    call(&mut code, places.set_date);
    code.extend_from_slice(&OUT_IN_RCX);
    code.extend_from_slice(&TIME_OF_RCX);
    code.extend_from_slice(&[0x48, 0x8B, 0x54, 0x24, 0x38]);
    call(&mut code, places.set_time);
    wide(&mut code, MOVE_RCX, places.shifted);
    code.extend_from_slice(&[0x48, 0x8B, 0x44, 0x24, 0x30]);
    code.extend_from_slice(&[0x48, 0x83, 0xC4, HOLD_FRAME, 0xC3]);
    code
}

/// `call rel32` at `site` to `target`, then `fill`, `length` bytes in all.
fn call_over(site: u64, target: u64, length: usize, fill: &[u8]) -> Result<Vec<u8>, PatchError> {
    let offset = patch::rel32(site + 5, target).ok_or(PatchError::OutOfReach)?;
    let mut code = vec![0xE8];
    code.extend_from_slice(&offset);
    code.extend_from_slice(fill);
    (code.len() == length)
        .then_some(code)
        .ok_or(PatchError::Unplaced)
}

/// The 7-byte `nop`, over the hold's `lea` of the clock.
const NOP_7: [u8; 7] = [0x0F, 0x1F, 0x80, 0x00, 0x00, 0x00, 0x00];

/// Every site and the bytes it holds, checked before anything is written.
fn sites() -> [(usize, &'static [u8]); 13] {
    [
        (PREVIOUS_DAY, &PREVIOUS_DAY_CODE),
        (CLEAR, &CLEAR_CODE),
        (LOOK, &LOOK_CODE),
        (PROBES[0], &PROBE_CODES[0]),
        (PROBES[1], &PROBE_CODES[1]),
        (HOLD, &HOLD_CODE),
        (HOLD_MAKES, &HOLD_MAKES_CODE),
        (CLOCK_DATE, &CLOCK_DATE_CODE),
        (TICK, &TICK_CODE),
        (BLEND, &BLEND_CODE),
        (SCALED, &SCALED_CODE),
        (EXPIRY, &EXPIRY_CODE),
        (LIVE, &LIVE_CODE),
    ]
}

/// The fixes written to the image at `base`, its sites checked: the code
/// they call placed first, then each site; the blend's only once the
/// scaled value's call no longer asks for the limit.
///
/// # Errors
///
/// Why a fix could not be written; those before it stand.
///
/// # Safety
///
/// The image at `base` is the known build's, its sites checked, and none
/// of its code runs yet.
unsafe fn fix(base: usize) -> Result<(), PatchError> {
    let at = |offset: usize| u64::try_from(base + offset).map_err(|_| PatchError::OutOfReach);
    let places = Places::of(at(0)?);
    let probe = patch::place(at(PROBES[0])?, STEP_ROOM, |_| Some(probe_code(&places)))?;
    let look = patch::place(at(LOOK)?, STEP_ROOM, |_| Some(look_code(&places)))?;
    let frame = Frame {
        prolog: 4,
        bytes: HOLD_FRAME,
    };
    let hold = patch::place_function(at(HOLD + HOLD_CALL)?, HOLD_ROOM, frame, |_| {
        Some(hold_code(&places))
    })?;
    let mut writes: Vec<(usize, &[u8], Vec<u8>)> = vec![
        (
            PREVIOUS_DAY,
            &PREVIOUS_DAY_CODE,
            PREVIOUS_DAY_FIXED.to_vec(),
        ),
        (CLEAR, &CLEAR_CODE, CLEAR_FIXED.to_vec()),
        (LOOK, &LOOK_CODE[..5], call_over(at(LOOK)?, look, 5, &[])?),
        (
            HOLD + HOLD_CALL,
            &HOLD_CODE[HOLD_CALL..],
            call_over(at(HOLD + HOLD_CALL)?, hold, 12, &NOP_7)?,
        ),
    ];
    for (offset, code) in PROBES.into_iter().zip(&PROBE_CODES) {
        let site = offset + PROBE_CALL;
        writes.push((
            site,
            &code[PROBE_CALL..],
            call_over(at(site)?, probe, 5, &[])?,
        ));
    }
    for (offset, old, new) in writes {
        unsafe { detour::rewrite(base + offset, old, &new) }?;
    }
    unsafe { detour::call_stub(base + TICK, &TICK_CODE, &TICK_STUB) }?;
    unsafe { detour::rewrite(base + SCALED, &SCALED_CODE, &SCALED_FIXED) }?;
    unsafe { detour::rewrite(base + BLEND, &BLEND_CODE, &BLEND_FIXED) }
}

/// Fixes the game's weather cycle in the image at `base`, whose executable
/// hashes to `build`, unless `RAVANA_WEATHER_CYCLE=0`: every site checked
/// first, the game's code kept where one differs, said once. Called before
/// the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !WEATHER_CYCLE.on() {
        return;
    }
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        tracing::info!(target: "host", "this build is unknown to Ravana; its weather cycle is as the game has it (RAVANA_WEATHER_CYCLE)");
        return;
    }
    if let Some((offset, _)) = sites()
        .into_iter()
        .find(|(offset, code)| !patch::holds(base + offset, code))
    {
        tracing::warn!(target: "host", at = format_args!("{offset:#x}"), "the game's weather cycle differs from the known build's; it is left as the game has it (RAVANA_WEATHER_CYCLE)");
        return;
    }
    match unsafe { fix(base) } {
        Ok(()) => {
            tracing::info!(target: "host", "the game's weather cycle is fixed: the release's hold and looks shift as the live weather, day 0's previous day, a clear during a timed change, the camera's extra pass and the blend's limit (RAVANA_WEATHER_CYCLE)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the game's weather cycle could not be fixed whole; what was written before stands (RAVANA_WEATHER_CYCLE)");
        }
    }
}

#[cfg(test)]
mod tests;
