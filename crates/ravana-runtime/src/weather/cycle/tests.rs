//! Tests of the weather cycle's fixes: the sites against the game's
//! executable, the places their code names, and the fixed code run where
//! it can run alone: the previous day's arithmetic, the blend, the tick's
//! stand-in and the code the looks, the probes and the hold call.

use std::sync::{Mutex, MutexGuard, PoisonError};

use ravana_sys::vm::{self, Placement};

use super::{
    ADD_DAYS, ADD_SECONDS, BLEND, BLEND_CODE, BLEND_FIXED, CLEAR, CLEAR_CODE, CLEAR_FIXED, CLOCK,
    CLOCK_DATE, CLOCK_DATE_CODE, DATE_INIT, DAY_OFFSET, EVALUATE, EXPIRY, EXPIRY_CODE, HOLD,
    HOLD_CALL, HOLD_CODE, HOLD_FRAME, HOLD_MAKES, HOLD_MAKES_CODE, HOURS_PER_DAY, LIVE, LIVE_CODE,
    LOOK, LOOK_CODE, PREVIOUS_DAY, PREVIOUS_DAY_CODE, PREVIOUS_DAY_FIXED, PROBE_CALL, PROBE_CODES,
    PROBES, Places, SCALED_FIXED, SECONDS_PER_DAY, SET_DATE, SET_TIME, TICK, TICK_CODE, TICK_STUB,
    TIME_INIT, TIME_OFFSET, call_over, hold_code, look_code, probe_code, sites,
};

/// The blend's start.
const BLEND_START: usize = 0x538_4EE0;

/// The blend from its start to [`BLEND`]: the next and previous weather's
/// values blended, and the forced one's blended in by its weight.
const BLEND_HEAD: [u8; 39] = [
    0xC5, 0xEA, 0x5C, 0xC1, 0xC4, 0xE2, 0x71, 0x99, 0x05, 0xAB, 0x12, 0x7C, 0x05, 0x83, 0x3D, 0xBC,
    0x12, 0x7C, 0x05, 0xFF, 0x8A, 0x44, 0x24, 0x28, 0x74, 0x0D, 0xC5, 0xE2, 0x5C, 0xC8, 0xC4, 0xE2,
    0x71, 0xB9, 0x05, 0xB5, 0x12, 0x7C, 0x05,
];

/// Each RIP-relative field of the blend, from its start: where its four
/// bytes are and where its instruction ends.
const FIELDS: [(usize, usize); 7] = [
    (0x09, 0x0D),
    (0x0F, 0x14),
    (0x23, 0x27),
    (0x31, 0x36),
    (0x3D, 0x41),
    (0x46, 0x4A),
    (0x52, 0x56),
];

/// What the blend's fields name, in the order of the data the tests lay
/// out for them: the blend's fraction, the timed change's type, -1 for
/// none, its weight, the frame's time, the sign bit and 0.1.
const NAMED: [usize; 6] = [
    0xAB4_6198, 0xAB4_61B0, 0xAB4_61BC, 0xABB_EF4C, 0x5FC_6F10, 0x5FC_7020,
];

/// The hand-back the clear goes on to.
const HAND_BACK: usize = 0x237_0C10;

/// The flag that a timed change persists when it ends.
const PERSISTS: usize = 0xAB4_61C5;

/// The previous and next weather types and their blend.
const PREVIOUS: usize = 0xAB4_6190;

/// The game's 1.0.
const ONE: usize = 0x5FC_6ED8;

/// The schedule's weather records.
const RECORDS: usize = 0xAB4_6528;

/// The address the 32-bit displacement at `field` names, for code at `at`
/// whose instruction ends at `end`.
fn named(code: &[u8], at: usize, field: usize, end: usize) -> usize {
    let displacement = i32::from_le_bytes(code[field..field + 4].try_into().unwrap());
    (at + end).wrapping_add_signed(isize::try_from(displacement).unwrap())
}

/// The target of the `call` or `jmp` at `from` in the code at `at`.
fn target(code: &[u8], at: usize, from: usize) -> usize {
    named(code, at, from + 1, from + 5)
}

/// Readable, writable and executable pages of the test's own, freed when
/// dropped.
struct Page(usize);

impl Page {
    /// Two pages, `code` at the first byte.
    fn with(code: &[u8]) -> Self {
        let page = vm::allocate(None, 0x2000, 0x3000, 0x40, Placement::ANYWHERE).unwrap();
        let place = std::ptr::with_exposed_provenance_mut::<u8>(page);
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), place, code.len()) };
        Self(page)
    }
}

impl Drop for Page {
    /// Frees the pages.
    fn drop(&mut self) {
        let _ = unsafe { vm::free(self.0, 0, 0x8000) };
    }
}

/// Where `RAVANA_GAME_DIR` names the game's folder, its executable holds
/// every site, the blend's start and the game's 24.0 and 86400.0.
#[test]
fn the_games_executable_holds_the_cycles_sites() {
    let Some(game) = crate::tests::game_executable() else {
        return;
    };
    let read = |offset: usize, len: usize| {
        crate::tests::image_bytes(&game, u32::try_from(offset).unwrap(), len)
    };
    for (offset, code) in sites() {
        assert_eq!(read(offset, code.len()), Some(code.to_vec()), "{offset:#x}");
    }
    assert_eq!(
        read(BLEND_START, BLEND_HEAD.len()),
        Some(BLEND_HEAD.to_vec())
    );
    assert_eq!(
        read(HOURS_PER_DAY, 4),
        Some(24.0_f32.to_le_bytes().to_vec())
    );
    assert_eq!(
        read(SECONDS_PER_DAY, 4),
        Some(86_400.0_f32.to_le_bytes().to_vec())
    );
}

/// The checked code names the places the fixes read and call, and the
/// fixed code names what the code it replaces named.
#[test]
fn the_checked_code_names_the_places() {
    assert_eq!(named(&PREVIOUS_DAY_CODE, PREVIOUS_DAY, 21, 25), RECORDS);
    assert_eq!(named(&PREVIOUS_DAY_FIXED, PREVIOUS_DAY, 23, 27), RECORDS);
    assert_eq!(target(&CLEAR_CODE, CLEAR, 6), HAND_BACK);
    assert_eq!(target(&CLEAR_FIXED, CLEAR, 14), HAND_BACK);
    assert_eq!(named(&CLEAR_FIXED, CLEAR, 6, 11), PERSISTS);
    assert_eq!(&CLEAR_FIXED[11..14], &[0xC3, 0xB2, 0x01]);
    assert_eq!(4 + usize::from(CLEAR_FIXED[3]), 12);
    assert_eq!(target(&LOOK_CODE, LOOK, 0), EVALUATE);
    for (offset, code) in PROBES.into_iter().zip(&PROBE_CODES) {
        assert_eq!(target(code, offset, PROBE_CALL), ADD_SECONDS);
    }
    assert_eq!(target(&HOLD_CODE, HOLD, HOLD_CALL), HOLD_MAKES);
    assert_eq!(named(&HOLD_CODE, HOLD, 19, 23), CLOCK);
    assert_eq!(target(&HOLD_MAKES_CODE, HOLD_MAKES, 13), DATE_INIT);
    assert_eq!(target(&HOLD_MAKES_CODE, HOLD_MAKES, 25), TIME_INIT);
    assert_eq!(target(&HOLD_MAKES_CODE, HOLD_MAKES, 33), CLOCK_DATE);
    assert_eq!(target(&HOLD_MAKES_CODE, HOLD_MAKES, 44), SET_TIME);
    assert_eq!(named(&CLOCK_DATE_CODE, CLOCK_DATE, 3, 7), CLOCK + 0xC);
    assert_eq!(named(&CLOCK_DATE_CODE, CLOCK_DATE, 10, 14), CLOCK + 8);
    assert_eq!(named(&CLOCK_DATE_CODE, CLOCK_DATE, 16, 20), CLOCK + 4);
    assert_eq!(target(&CLOCK_DATE_CODE, CLOCK_DATE, 20), SET_DATE);
    assert_eq!(named(&TICK_CODE, TICK, 5, 9), ONE);
    assert_eq!(named(&EXPIRY_CODE, EXPIRY, 2, 6), DAY_OFFSET);
    assert_eq!(target(&EXPIRY_CODE, EXPIRY, 21), ADD_DAYS);
    assert_eq!(named(&EXPIRY_CODE, EXPIRY, 30, 34), TIME_OFFSET);
    assert_eq!(named(&EXPIRY_CODE, EXPIRY, 41, 45), SECONDS_PER_DAY);
    assert_eq!(target(&EXPIRY_CODE, EXPIRY, 49), ADD_SECONDS);
    assert_eq!(named(&LIVE_CODE, LIVE, 4, 8), TIME_OFFSET);
    assert_eq!(named(&LIVE_CODE, LIVE, 11, 15), PREVIOUS);
    assert_eq!(named(&LIVE_CODE, LIVE, 22, 26), HOURS_PER_DAY);
    assert_eq!(target(&LIVE_CODE, LIVE, 26), EVALUATE);
    for code in [BLEND_CODE, BLEND_FIXED] {
        assert_eq!(named(&code, BLEND, 10, 15), NAMED[1]);
        assert_eq!(named(&code, BLEND, 22, 26), NAMED[3]);
        assert_eq!(named(&code, BLEND, 31, 35), NAMED[4]);
        assert_eq!(named(&code, BLEND, 43, 47), NAMED[5]);
    }
    assert_eq!(BLEND_START + BLEND_HEAD.len(), BLEND);
    assert_eq!(SCALED_FIXED[4], 0);
}

/// The previous day of day `day` of a schedule of `days`, run through
/// `first`, the code in place of the decrement, then `xor edx, edx` and
/// `div ecx`.
fn previous(first: &[u8], day: u32, days: u32) -> u32 {
    let mut code = vec![0x89, 0xC8, 0x89, 0xD1];
    code.extend_from_slice(first);
    code.extend_from_slice(&[0x31, 0xD2, 0xF7, 0xF1, 0x89, 0xD0, 0xC3]);
    let page = Page::with(&code);
    let run = unsafe { std::mem::transmute::<usize, extern "system" fn(u32, u32) -> u32>(page.0) };
    run(day, days)
}

/// Day 0's previous day is the schedule's last, where the game's read
/// `0xFFFFFFFF % n`; every other day's is the day before, as it was.
#[test]
fn day_zero_reads_the_schedules_last_day() {
    let game = &PREVIOUS_DAY_CODE[..2];
    let fixed = &PREVIOUS_DAY_FIXED[..4];
    for days in [3_u32, 5, 7, 8, 12] {
        assert_eq!(previous(fixed, 0, days), days - 1, "{days} days");
        assert_eq!(previous(game, 0, days), u32::MAX % days, "{days} days");
        for day in 1..days {
            assert_eq!(previous(fixed, day, days), day - 1);
            assert_eq!(previous(game, day, days), day - 1);
        }
    }
    assert_ne!(previous(game, 0, 7), 6);
}

/// The blend's arguments: the value, the previous, next and forced
/// weather's values, and the limit asked.
type BlendFn = extern "system" fn(*mut f32, f32, f32, f32, u8);

/// The blend with `tail` after its head, its fields aimed at data of the
/// test's own: no weather forced, the next weather's whole, a frame of 1
/// second.
struct Blend {
    /// The pages holding the code and the data.
    page: Page,
}

impl Blend {
    /// Where the data starts in the pages.
    const DATA: usize = 0x1000;

    /// The blend with `tail`.
    fn with(tail: &[u8]) -> Self {
        let mut code = BLEND_HEAD.to_vec();
        code.extend_from_slice(tail);
        for (field, end) in FIELDS {
            let slot = NAMED
                .iter()
                .position(|&known| known == named(&code, BLEND_START, field, end))
                .unwrap();
            let to = i32::try_from(Self::DATA + slot * 4).unwrap() - i32::try_from(end).unwrap();
            code[field..field + 4].copy_from_slice(&to.to_le_bytes());
        }
        let blend = Self {
            page: Page::with(&code),
        };
        for (slot, value) in [
            1.0_f32.to_bits(),
            u32::MAX,
            0,
            1.0_f32.to_bits(),
            0x8000_0000,
            0.1_f32.to_bits(),
        ]
        .into_iter()
        .enumerate()
        {
            blend.set(slot, value);
        }
        blend
    }

    /// Writes `value` into data slot `slot`.
    fn set(&self, slot: usize, value: u32) {
        let at = std::ptr::with_exposed_provenance_mut::<u32>(self.page.0 + Self::DATA + slot * 4);
        unsafe { at.write(value) };
    }

    /// The value `old` blended from 0, the previous weather's, toward
    /// `next`, `limit` asked.
    fn from(&self, old: f32, next: f32, limit: bool) -> f32 {
        let run = unsafe { std::mem::transmute::<usize, BlendFn>(self.page.0) };
        let mut out = old;
        run(&raw mut out, 0.0, next, 0.0, u8::from(limit));
        out
    }
}

/// The game's blend jumps to the new value with the limit asked; the fixed
/// one moves a step of 0.1 a second from the old value, takes the new
/// value within a step or with no limit asked, and leaves a forced weather
/// to its weight.
#[test]
fn the_blend_moves_a_step_where_it_jumped() {
    let cases = [
        ("the game's jumps", BLEND_CODE, 0.0, 1.0, true, 1.0),
        ("a step up", BLEND_FIXED, 0.0, 1.0, true, 0.1),
        ("a step down", BLEND_FIXED, 1.0, 0.0, true, 0.9),
        ("from the old value", BLEND_FIXED, 0.5, 1.0, true, 0.6),
        ("within a step", BLEND_FIXED, 0.95, 1.0, true, 1.0),
        ("no limit asked", BLEND_FIXED, 0.0, 1.0, false, 1.0),
    ];
    for (name, tail, old, next, limit, want) in cases {
        assert_eq!(Blend::with(&tail).from(old, next, limit), want, "{name}");
    }
    let forced = Blend::with(&BLEND_FIXED);
    forced.set(1, 3);
    forced.set(2, 0.5_f32.to_bits());
    assert_eq!(forced.from(0.0, 1.0, true), 0.5);
}

/// Over 60 frames of a sixtieth of a second toward a steady 1.0, a value
/// asking for the limit moves 0.1 and one at its target stays; the scaled
/// value, which asks for none, keeps its own as it always had it.
#[test]
fn a_steady_weather_keeps_its_values() {
    let fixed = Blend::with(&BLEND_FIXED);
    fixed.set(3, (1.0_f32 / 60.0).to_bits());
    let frames = |limit: bool, scale: f32, start: f32| {
        (0..60).fold(start, |out, _| fixed.from(out, 1.0, limit) * scale)
    };
    let cases = [
        ("a value asking for the limit", true, 1.0, 0.0, 0.1),
        ("at its target", true, 1.0, 1.0, 1.0),
        ("the scaled value", SCALED_FIXED[4] != 0, 0.5, 0.5, 0.5),
    ];
    for (name, limit, scale, start, want) in cases {
        let got = frames(limit, scale, start);
        assert!((got - want).abs() < 1e-5, "{name}: {got}");
    }
}

/// [`TICK_STUB`] run with `al`, the frame's time in `xmm0` and 1.0 in
/// `xmm6`: what it leaves in `xmm0`, `xmm2` and `xmm3`'s low lanes.
fn tick(al: u8, time: f32) -> (f32, f32, f32) {
    let page = Page::with(&TICK_STUB);
    let (mut x0, x2, x3): (f32, f32, f32);
    x0 = time;
    unsafe {
        std::arch::asm!(
            "call {f}",
            f = in(reg) page.0,
            in("al") al,
            inout("xmm0") x0,
            out("xmm2") x2,
            out("xmm3") x3,
            in("xmm6") 1.0_f32,
            clobber_abi("C"),
        );
    }
    (x0, x2, x3)
}

/// The frame's last pass counts the frame's time, the camera's extra pass
/// none; both leave 1.0 and 0 where the tick did.
#[test]
fn the_extra_pass_counts_no_time() {
    assert_eq!(tick(1, 0.016), (0.016, 0.0, 1.0));
    assert_eq!(tick(0, 0.016), (0.0, 0.0, 1.0));
}

/// What the stand-ins of the game's functions were called with, in order.
static CALLED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Held by each test that calls the stand-ins, one at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// [`ONE_AT_A_TIME`] held, as a poisoned lock stands.
fn alone() -> MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A stand-in of `add_seconds`: told, and the seconds added to the
/// date-time's second.
extern "system" fn add_seconds(date_time: *mut u32, seconds: i32) {
    CALLED
        .lock()
        .unwrap()
        .push(format!("add_seconds {seconds}"));
    let second = unsafe { date_time.add(6) };
    let was = unsafe { second.read() };
    unsafe { second.write(was.wrapping_add_signed(seconds)) };
}

/// A stand-in of `add_days`: told, and the days added to the date's day.
extern "system" fn add_days(date_time: *mut u32, days: i32) {
    CALLED.lock().unwrap().push(format!("add_days {days}"));
    let day = unsafe { date_time.add(1) };
    let was = unsafe { day.read() };
    unsafe { day.write(was.wrapping_add_signed(days)) };
}

/// A stand-in of a constructor: told with what it was given, which it
/// answers.
extern "system" fn made(at: usize) -> usize {
    CALLED.lock().unwrap().push(format!("made {at:#x}"));
    at
}

/// A stand-in of `set_date`: told.
extern "system" fn set_date(date: usize, day: u32, month: u32, year: u32) {
    CALLED
        .lock()
        .unwrap()
        .push(format!("set_date {date:#x} {day} {month} {year}"));
}

/// A stand-in of `set_time`: told.
extern "system" fn set_time(time: usize, from: usize) {
    CALLED
        .lock()
        .unwrap()
        .push(format!("set_time {time:#x} {from:#x}"));
}

/// A stand-in of the evaluation: told the hours.
extern "system" fn evaluate(hours: f32, _found: usize, _out: usize) {
    CALLED.lock().unwrap().push(format!("evaluate {hours}"));
}

/// Places of the test's own: a clock of 10 May 2026 at noon, a shift of
/// 3 days and a quarter of a day, the stand-ins and the shifted clock.
struct Owned {
    /// The clock's words.
    clock: [u32; 8],
    /// The whole days.
    days: i32,
    /// The fraction.
    fraction: f32,
    /// 24.0.
    hours: f32,
    /// 86400.0.
    seconds: f32,
    /// The shifted clock.
    shifted: [u32; 8],
}

impl Owned {
    /// The places.
    fn new() -> Self {
        Self {
            clock: [0, 10, 5, 2026, 12, 0, 0, 0],
            days: 3,
            fraction: 0.25,
            hours: 24.0,
            seconds: 86_400.0,
            shifted: [0; 8],
        }
    }

    /// The places as the code takes them.
    fn places(&mut self) -> Places {
        let at = |value: *const u8| value as u64;
        Places {
            clock: at(self.clock.as_ptr().cast()),
            day_offset: at((&raw const self.days).cast()),
            time_offset: at((&raw const self.fraction).cast()),
            hours_per_day: at((&raw const self.hours).cast()),
            seconds_per_day: at((&raw const self.seconds).cast()),
            add_seconds: add_seconds as *const () as u64,
            add_days: add_days as *const () as u64,
            date_init: made as *const () as u64,
            time_init: made as *const () as u64,
            set_date: set_date as *const () as u64,
            set_time: set_time as *const () as u64,
            evaluate: evaluate as *const () as u64,
            shifted: at(self.shifted.as_mut_ptr().cast()),
        }
    }
}

/// The calls told since the last look, taken.
fn told() -> Vec<String> {
    std::mem::take(&mut *CALLED.lock().unwrap())
}

/// A probe adds `trunc(fraction * 86400)` seconds before `add_seconds`;
/// the look adds `fraction * 24` hours before the evaluation, to the bit
/// the live weather's hours at 0.
#[test]
fn the_looks_add_the_fraction() {
    let _alone = alone();
    let mut owned = Owned::new();
    let places = owned.places();
    let probe = Page::with(&probe_code(&places));
    let run = unsafe { std::mem::transmute::<usize, extern "system" fn(*mut u32, i32)>(probe.0) };
    let mut date_time = [0_u32; 8];
    told();
    run(date_time.as_mut_ptr(), 90);
    assert_eq!(told(), ["add_seconds 21690"]);
    assert_eq!(date_time[6], 21_690);
    let look = Page::with(&look_code(&places));
    let run =
        unsafe { std::mem::transmute::<usize, extern "system" fn(f32, usize, usize)>(look.0) };
    run(0.0, 0, 0);
    run(2.0, 0, 0);
    assert_eq!(told(), ["evaluate 6", "evaluate 8"]);
}

/// The hold's code shifts a copy of the clock by the whole days and the
/// fraction's seconds, makes the date-time as the game's does with the
/// shifted clock's date and the time given, answers it, and leaves the
/// shifted clock for the comparison; its frame is one `sub rsp`.
#[test]
fn the_hold_takes_the_shifted_clock() {
    let _alone = alone();
    let mut owned = Owned::new();
    let places = owned.places();
    let code = hold_code(&places);
    assert_eq!(&code[..4], &[0x48, 0x83, 0xEC, HOLD_FRAME]);
    let tail = code.len() - 20;
    assert_eq!(&code[tail..tail + 2], &[0x48, 0xB9]);
    assert_eq!(
        u64::from_le_bytes(code[tail + 2..tail + 10].try_into().unwrap()),
        places.shifted
    );
    assert_eq!(
        &code[code.len() - 5..],
        &[0x48, 0x83, 0xC4, HOLD_FRAME, 0xC3]
    );
    let page = Page::with(&code);
    let run =
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize) -> usize>(page.0) };
    let (out, time) = (0x1000_usize, 0x2000_usize);
    told();
    assert_eq!(run(out, time), out);
    assert_eq!(
        told(),
        [
            "add_days 3",
            "add_seconds 21600",
            "made 0x1000",
            "made 0x1010",
            "set_date 0x1000 13 5 2026",
            "set_time 0x1010 0x2000",
        ]
    );
    assert_eq!(owned.shifted[1], 13);
    assert_eq!(owned.shifted[6], 21_600);
    assert_eq!(owned.clock[1], 10, "the clock itself is left");
}

/// A call over a site goes to its target and fills the site.
#[test]
fn a_call_over_a_site_fills_it() {
    let code = call_over(0x1000, 0x2000, 12, &[0x0F, 0x1F, 0x80, 0, 0, 0, 0]).unwrap();
    assert_eq!(code.len(), 12);
    assert_eq!(code[0], 0xE8);
    assert_eq!(target(&code, 0x1000, 0), 0x2000);
    assert!(call_over(0x1000, 0x2000, 5, &[0x90]).is_err());
}
