//! A run recording the book, `RAVANA_RECORD_BOOK=1`, drives the game itself
//! until it makes its render phases. Its window is brought to the front
//! before each press, as the game takes no press while another window,
//! such as the console that started it, is in front. Counted from the
//! first screen of the game's menus the logo's look finds, or 14 s after
//! the game opened its input: Down, then A 7 s later, which on a new
//! profile's legal notices reaches the second notice and goes on once the
//! game allows it, 5 to 6 s after; then A, Down, A, Down and A, which ticks the next
//! screen's two boxes and goes on; then A every 3 s, past the start screen
//! and the opening, until the run ends itself. Where those screens do not
//! show, the first presses start the game and the rest pass the opening.
//! The picture is covered by a panel saying it is not play, the player's
//! keys, mouse and pads go nowhere (`ravana-input`), and the run's sound
//! is muted while it records, and a mark beside the book
//! says so until it is given back, so a start after a recording that was
//! ended before it could give the sound back gives it back, and takes away
//! the progress that recording told beside the book. Each step the driver
//! starts is said to the book's progress with how long it lasts, for the
//! cover and the warm to show, and that it went on without seeing the
//! game's first screen where so.

use std::time::Duration;

use ravana_core::recording::Step;
use ravana_graphics::output::start_screen_seen;
use ravana_graphics::pipeline::book::{self, progress};
use ravana_input::action::Control;
use ravana_input::press::{press_now, since_opened};

/// How often the driver looks for the game's input and first screen.
const LOOK_EVERY: Duration = Duration::from_millis(250);

/// The latest the first screen counts as shown, after the game opened its
/// input, when the logo's look finds none.
const FIRST_SCREEN_LATEST: Duration = Duration::from_secs(14);

/// The wait on the first screen before the first press.
const SETTLE: Duration = Duration::from_secs(2);

/// How long the second legal notice is shown before A, past the time the
/// game makes the player read it.
const NOTICE_READ: Duration = Duration::from_secs(7);

/// The wait for the next screen after a press that leaves one.
const NEXT_SCREEN: Duration = Duration::from_secs(3);

/// The wait between the presses on one screen.
const BETWEEN: Duration = Duration::from_millis(900);

/// The presses that tick the boxes of the screen after the legal notices
/// and go on.
const BOXES: [Control; 5] = [
    Control::A,
    Control::Down,
    Control::A,
    Control::Down,
    Control::A,
];

/// How often A is pressed once the first screens are passed.
const A_EVERY: Duration = Duration::from_secs(3);

/// When the presses stop, after the game opened its input.
const LAST_PRESS: Duration = Duration::from_secs(280);

/// The longest the driver waits for the game to open its input.
const OPEN_LATEST: Duration = Duration::from_secs(180);

/// The file beside the book that says a recording muted the game's sound
/// and has not given it back.
const MUTED: &str = "recording-muted.txt";

/// Mutes the sound and starts the driver on a thread of its own when this
/// run records the book; otherwise gives back the sound a recording left
/// muted and takes away the progress one left told beside the book.
pub(crate) fn start() {
    if !book::recording() {
        unmute_left();
        if let Some(folder) = book::folder() {
            progress::forget(&folder);
        }
        return;
    }
    mute(true);
    ravana_graphics::output::overlay::cover_for_recording();
    let _ = std::thread::Builder::new()
        .name(String::from("ravana recording driver"))
        .spawn(drive);
}

/// Gives the sound back as a recording ends; nothing for another run.
pub(crate) fn end() {
    if book::recording() {
        mute(false);
    }
}

/// Mutes this process's sound when `on`, or gives it back, with the mark
/// beside the book written or taken away to match.
fn mute(on: bool) {
    let mark = book::folder().map(|folder| folder.join(MUTED));
    match ravana_sys::audio::mute_own_sound(on) {
        Ok(()) => {
            if let Some(mark) = &mark {
                let _ = if on {
                    std::fs::write(mark, "muted\n")
                } else {
                    std::fs::remove_file(mark)
                };
            }
            tracing::info!(target: "audio", muted = on, "the recording's sound");
        }
        Err(error) => {
            tracing::warn!(target: "audio", %error, muted = on, "the recording's sound could not be set");
        }
    }
}

/// Gives back the sound a recording muted and never gave back, as its
/// mark beside the book says; nothing without the mark.
fn unmute_left() {
    let Some(mark) = book::folder().map(|folder| folder.join(MUTED)) else {
        return;
    };
    if !mark.is_file() {
        return;
    }
    if ravana_sys::audio::mute_own_sound(false).is_ok() {
        let _ = std::fs::remove_file(&mark);
        tracing::info!(target: "audio", "the sound a recording left muted is given back");
    }
}

/// Brings the game's window to the front and presses `control`.
fn press(control: Control) {
    if !ravana_input::bring_to_front() {
        tracing::debug!(target: "input", "the recording's game window is not in front");
    }
    press_now(control);
}

/// Sleeps in steps until `done` holds or `longest` passes; whether it held.
fn wait_for(done: impl Fn() -> bool, longest: Duration) -> bool {
    let mut waited = Duration::ZERO;
    while !done() {
        if waited >= longest {
            return false;
        }
        std::thread::sleep(LOOK_EVERY);
        waited += LOOK_EVERY;
    }
    true
}

/// The time since the game opened its input; zero before.
fn opened_for() -> Duration {
    since_opened().unwrap_or_default()
}

/// Drives the game as the module says, each step logged and said to the
/// book's progress as it starts: the first A at the start screen starts
/// the story, the rest wait for the render phases.
fn drive() {
    progress::step(Step::Starting, None);
    if !wait_for(|| since_opened().is_some(), OPEN_LATEST) {
        tracing::warn!(target: "input", "the recording's game never opened its input; nothing is pressed");
        return;
    }
    let _ = ravana_input::bring_to_front();
    let seen = wait_for(
        || start_screen_seen() || opened_for() >= FIRST_SCREEN_LATEST,
        LAST_PRESS,
    ) && start_screen_seen();
    tracing::info!(target: "input", seen, seconds = opened_for().as_secs(), "the recording presses past the first screens");
    if !seen {
        progress::unseen();
    }
    progress::step(Step::FirstScreen, Some(SETTLE));
    std::thread::sleep(SETTLE);
    progress::step(Step::Notices, Some(NOTICE_READ + NEXT_SCREEN));
    press(Control::Down);
    std::thread::sleep(NOTICE_READ);
    press(Control::A);
    std::thread::sleep(NEXT_SCREEN);
    let boxes = u32::try_from(BOXES.len()).unwrap_or(u32::MAX);
    progress::step(Step::Boxes, Some(BETWEEN * boxes + NEXT_SCREEN));
    for control in BOXES {
        press(control);
        std::thread::sleep(BETWEEN);
    }
    std::thread::sleep(NEXT_SCREEN);
    let mut step = (Step::Story, Some(A_EVERY));
    while opened_for() < LAST_PRESS {
        progress::step(step.0, step.1);
        press(Control::A);
        std::thread::sleep(A_EVERY);
        step = (Step::Phases, None);
    }
    tracing::info!(target: "input", phases = book::phases_seen(), "the recording's presses end");
}
