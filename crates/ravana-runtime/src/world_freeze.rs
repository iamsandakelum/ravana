//! The whole world held still while its frames are drawn
//! (`RAVANA_FREEZE=seconds,length`, off unless set), for measuring how the
//! picture changes frame to frame with nothing moving. That many seconds
//! after the game opens its input, the clock `RAVANA_PRESS` counts from,
//! Ravana asks for the game's own pause for the player the way the game's
//! pause function does, without a menu: the timer update takes the request
//! at the next frame's start, the world's clocks stop and the world's
//! updates stand, while the frame loop, the real-time clocks, the drawing
//! and the streaming go on and the camera stays where it is. Every
//! timeline is given a step of nothing as well, as `RAVANA_HOLD` does.
//! After the length the pause's end is asked for; a pause already on at
//! the start is left as it is. A pause the game ends inside the window is
//! asked for again, said once. The start and the end are said, and each
//! second a line tells the game's clock and frames, which stand, the
//! frames the loop went on drawing and the time of day. Build 1.0.2.1
//! only, the pause's two request functions, the timer update's taking of
//! them and its reads of the clocks checked first.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ravana_core::switches::Text;
use ravana_sys::patch;

/// `RAVANA_FREEZE`: from when, in seconds after the game opens its input,
/// and for how long the world stands still.
static FREEZE: Text = Text::new("RAVANA_FREEZE");

/// Whether the world is held still now.
static HOLDING: AtomicBool = AtomicBool::new(false);

/// The request for the pause for the player, a byte: the timer update
/// sets the pause where it finds 1 and clears the request.
const PAUSE_ASKED: usize = 0x744_627A;

/// The request for that pause's end, a byte, taken the same way after it.
const END_ASKED: usize = 0x744_627B;

/// The pause for the player, a byte: while it is set the timer update
/// stops the world's clocks and the world's updates stand.
const PAUSED: usize = 0xABB_E2E0;

/// The game's clock, milliseconds, a word, its count of frames after it:
/// both stand while the world is paused.
const GAME_CLOCK: usize = 0xABB_EF40;

/// The count of frames of the timer's real-time clock, a word, which
/// counts every frame, paused or not.
const LOOP_FRAMES: usize = 0xA94_378C;

/// The game's function that asks for the pause: the request set, the
/// end's request cleared.
const ASK_AT: usize = 0x222_6A50;

/// The code at [`ASK_AT`], whole: `mov byte [PAUSE_ASKED], 1`,
/// `mov byte [END_ASKED], 0`, `ret`.
const ASK_CODE: [u8; 15] = [
    0xC6, 0x05, 0x23, 0xF8, 0x21, 0x05, 0x01, 0xC6, 0x05, 0x1D, 0xF8, 0x21, 0x05, 0x00, 0xC3,
];

/// The game's function that asks for the pause's end.
const END_AT: usize = 0x222_6A60;

/// The code at [`END_AT`], whole: `mov byte [PAUSE_ASKED], 0`,
/// `mov byte [END_ASKED], 1`, `ret`.
const END_CODE: [u8; 15] = [
    0xC6, 0x05, 0x13, 0xF8, 0x21, 0x05, 0x00, 0xC6, 0x05, 0x0D, 0xF8, 0x21, 0x05, 0x01, 0xC3,
];

/// Where the timer update takes the two requests, before it moves its
/// clocks.
const TAKE_AT: usize = 0x222_65D7;

/// The code at [`TAKE_AT`]: where [`PAUSE_ASKED`] is 1, [`PAUSED`] set and
/// the request cleared; where [`END_ASKED`] is 1, both cleared.
const TAKE_CODE: [u8; 46] = [
    0x80, 0x3D, 0x9C, 0xFC, 0x21, 0x05, 0x01, 0x75, 0x0E, 0xC6, 0x05, 0xF9, 0x7C, 0x99, 0x08, 0x01,
    0xC6, 0x05, 0x8C, 0xFC, 0x21, 0x05, 0x00, 0x80, 0x3D, 0x86, 0xFC, 0x21, 0x05, 0x01, 0x75, 0x0E,
    0x31, 0xC0, 0x88, 0x05, 0xE1, 0x7C, 0x99, 0x08, 0x88, 0x05, 0x76, 0xFC, 0x21, 0x05,
];

/// The timer update's reads, at its end, of [`LOOP_FRAMES`] and of
/// [`GAME_CLOCK`], each `mov eax, [rip + displacement]`.
const READS: [(usize, [u8; 6]); 2] = [
    (0x222_68FF, [0x8B, 0x05, 0x87, 0xCE, 0x71, 0x08]),
    (0x222_695A, [0x8B, 0x05, 0xE0, 0x85, 0x99, 0x08]),
];

/// How often the holder looks at the input's clock and the pause.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// How often a line tells the clocks while the world stands still.
const LINE_EVERY: Duration = Duration::from_secs(1);

/// The clocks a line tells, as read at one time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Clocks {
    /// The game's clock, milliseconds.
    game_ms: u32,
    /// The game's clock's frames.
    game_frames: u32,
    /// The real-time clock's frames.
    loop_frames: u32,
}

/// Whether the world is held still now: every timeline then moves a step
/// of nothing.
pub(crate) fn holding() -> bool {
    HOLDING.load(Ordering::Relaxed)
}

/// The byte at `address`, none where it cannot be read.
fn byte(address: usize) -> Option<u8> {
    let mut out = [0_u8; 1];
    ravana_sys::safe::read(address, &mut out).then_some(out[0])
}

/// The word at `address`, none where it cannot be read.
fn word(address: usize) -> Option<u32> {
    let mut out = [0_u8; 4];
    ravana_sys::safe::read(address, &mut out).then(|| u32::from_le_bytes(out))
}

/// The clocks of the image at `base`, none where one cannot be read.
fn clocks(base: usize) -> Option<Clocks> {
    Some(Clocks {
        game_ms: word(base + GAME_CLOCK)?,
        game_frames: word(base + GAME_CLOCK + 4)?,
        loop_frames: word(base + LOOP_FRAMES)?,
    })
}

/// Writes the two requests of the image at `base` as the game's own
/// functions do, the one cleared before the other is set: the pause asked
/// for when `pause`, else its end. Whether both were written.
fn ask(base: usize, pause: bool) -> bool {
    let (clear, set) = if pause {
        (END_ASKED, PAUSE_ASKED)
    } else {
        (PAUSE_ASKED, END_ASKED)
    };
    ravana_sys::safe::write(base + clear, &[0]) && ravana_sys::safe::write(base + set, &[1])
}

/// Whether the pause must be asked for again: Ravana asked for it, the
/// timer took the request and the pause is off.
const fn lifted(asked_by_us: bool, paused: u8, still_asked: u8) -> bool {
    asked_by_us && paused == 0 && still_asked == 0
}

/// Whether the input's clock has reached `seconds`.
fn reached(seconds: f64) -> bool {
    ravana_input::press::since_opened().is_some_and(|since| since.as_secs_f64() >= seconds)
}

/// Tells the clocks `now` of the image at `base`, against `before`, read
/// `elapsed` earlier, with the time of day.
fn tell(base: usize, before: Clocks, now: Clocks, elapsed: Duration) {
    let time = crate::game_clock::time_at(base + crate::game_clock::CLOCK_AT);
    tracing::info!(
        target: "host",
        game_ms = now.game_ms,
        game_moved_ms = now.game_ms.wrapping_sub(before.game_ms),
        game_frames = now.game_frames,
        game_frames_moved = now.game_frames.wrapping_sub(before.game_frames),
        loop_frames_moved = now.loop_frames.wrapping_sub(before.loop_frames),
        seconds = format_args!("{:.2}", elapsed.as_secs_f64()),
        time_of_day = %crate::game_clock::shown(time),
        "the world stands still (RAVANA_FREEZE)"
    );
}

/// Holds the world of the image at `base` still from `from` seconds after
/// the game opens its input for `length` seconds.
fn hold(base: usize, (from, length): (f64, f64)) {
    while !reached(from) {
        std::thread::sleep(LOOK_EVERY);
    }
    let had = byte(base + PAUSED).is_some_and(|paused| paused != 0);
    let asked = !had && ask(base, true);
    HOLDING.store(true, Ordering::Relaxed);
    tracing::info!(target: "host", from, seconds = length, already_paused = had, asked, "the world is held still: the game's pause for the player asked for, every timeline a step of nothing (RAVANA_FREEZE)");
    let mut said_lifted = false;
    let mut before = clocks(base);
    let mut since = Instant::now();
    while !reached(from + length) {
        std::thread::sleep(LOOK_EVERY);
        let paused = byte(base + PAUSED).unwrap_or(0);
        let still_asked = byte(base + PAUSE_ASKED).unwrap_or(0);
        if lifted(asked, paused, still_asked) && ask(base, true) && !said_lifted {
            said_lifted = true;
            tracing::warn!(target: "host", "the game ended the pause inside the window; it is asked for again (RAVANA_FREEZE)");
        }
        if since.elapsed() >= LINE_EVERY {
            let now = clocks(base);
            if let (Some(before), Some(now)) = (before, now) {
                tell(base, before, now, since.elapsed());
            }
            before = now;
            since = Instant::now();
        }
    }
    HOLDING.store(false, Ordering::Relaxed);
    let ended = asked && ask(base, false);
    tracing::info!(target: "host", ended, "the world moves again (RAVANA_FREEZE)");
}

/// Starts the holder of the freeze `RAVANA_FREEZE` asks for in the image
/// at `base` whose executable hashes to `build`, where the build is the
/// known one and its pause's requests, their taking and the clocks' reads
/// are where they were found. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let Some(text) = FREEZE.get() else {
        return;
    };
    let Some(window) = crate::title_pace::hold_of(text) else {
        tracing::warn!(target: "host", text, "a freeze is not seconds,length with a length above 0; the world is not held (RAVANA_FREEZE)");
        return;
    };
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        tracing::warn!(target: "host", "the game's pause is known only in build 1.0.2.1; the world is not held (RAVANA_FREEZE)");
        return;
    }
    let differs = [
        (ASK_AT, &ASK_CODE[..]),
        (END_AT, &END_CODE[..]),
        (TAKE_AT, &TAKE_CODE[..]),
        (READS[0].0, &READS[0].1[..]),
        (READS[1].0, &READS[1].1[..]),
        (
            crate::game_clock::READ_AT,
            &crate::game_clock::READ_CODE[..],
        ),
    ]
    .into_iter()
    .find(|&(offset, bytes)| !patch::holds(base + offset, bytes));
    if let Some((offset, _)) = differs {
        tracing::warn!(target: "host", offset = format_args!("{offset:#x}"), "the game's pause differs from the known build's; the world is not held (RAVANA_FREEZE)");
        return;
    }
    let started = std::thread::Builder::new()
        .name("ravana freeze".to_owned())
        .spawn(move || hold(base, window));
    if let Err(error) = started {
        tracing::warn!(target: "host", %error, "the holder of the world could not start (RAVANA_FREEZE)");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ASK_AT, ASK_CODE, END_ASKED, END_AT, END_CODE, GAME_CLOCK, LOOP_FRAMES, PAUSE_ASKED,
        PAUSED, READS, TAKE_AT, TAKE_CODE, lifted,
    };

    /// The address the 4-byte displacement at `at` of the code at
    /// `offset`, `bytes`, names, its instruction ending `end` bytes past
    /// the code's start.
    fn named(offset: usize, bytes: &[u8], at: usize, end: usize) -> usize {
        let displacement =
            i32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        (offset + end).wrapping_add_signed(isize::try_from(displacement).unwrap())
    }

    /// The asking function sets the pause's request and clears the end's;
    /// the ending one the other way round.
    #[test]
    fn the_request_functions_write_the_two_requests() {
        assert_eq!(named(ASK_AT, &ASK_CODE, 2, 7), PAUSE_ASKED);
        assert_eq!(ASK_CODE[6], 1);
        assert_eq!(named(ASK_AT, &ASK_CODE, 9, 14), END_ASKED);
        assert_eq!(ASK_CODE[13], 0);
        assert_eq!(named(END_AT, &END_CODE, 2, 7), PAUSE_ASKED);
        assert_eq!(END_CODE[6], 0);
        assert_eq!(named(END_AT, &END_CODE, 9, 14), END_ASKED);
        assert_eq!(END_CODE[13], 1);
    }

    /// The timer update compares the pause's request with 1, sets the pause
    /// and clears the request, then compares the end's request with 1 and
    /// clears the pause and that request.
    #[test]
    fn the_timer_takes_both_requests() {
        assert_eq!(named(TAKE_AT, &TAKE_CODE, 2, 7), PAUSE_ASKED);
        assert_eq!(named(TAKE_AT, &TAKE_CODE, 11, 16), PAUSED);
        assert_eq!(named(TAKE_AT, &TAKE_CODE, 18, 23), PAUSE_ASKED);
        assert_eq!(named(TAKE_AT, &TAKE_CODE, 25, 30), END_ASKED);
        assert_eq!(named(TAKE_AT, &TAKE_CODE, 36, 40), PAUSED);
        assert_eq!(named(TAKE_AT, &TAKE_CODE, 42, 46), END_ASKED);
    }

    /// The timer's reads name the real-time clock's frames and the game's
    /// clock.
    #[test]
    fn the_reads_name_the_clocks() {
        let [(loop_at, loop_code), (game_at, game_code)] = READS;
        assert_eq!(named(loop_at, &loop_code, 2, 6), LOOP_FRAMES);
        assert_eq!(named(game_at, &game_code, 2, 6), GAME_CLOCK);
    }

    /// The pause is asked for again only where Ravana asked for it, the
    /// request was taken and the pause is off.
    #[test]
    fn a_lifted_pause_is_asked_for_again() {
        assert!(lifted(true, 0, 0));
        assert!(!lifted(true, 1, 0));
        assert!(!lifted(true, 0, 1));
        assert!(!lifted(false, 0, 0));
    }

    /// Where `RAVANA_GAME_DIR` names the game's folder, its executable
    /// holds every piece of code checked.
    #[test]
    fn the_games_executable_holds_the_pause() {
        let Some(game) = crate::tests::game_executable() else {
            return;
        };
        for (offset, bytes) in [
            (ASK_AT, &ASK_CODE[..]),
            (END_AT, &END_CODE[..]),
            (TAKE_AT, &TAKE_CODE[..]),
            (READS[0].0, &READS[0].1[..]),
            (READS[1].0, &READS[1].1[..]),
        ] {
            assert_eq!(
                crate::tests::image_bytes(&game, u32::try_from(offset).unwrap(), bytes.len()),
                Some(bytes.to_vec()),
                "{offset:#x}"
            );
        }
    }
}
