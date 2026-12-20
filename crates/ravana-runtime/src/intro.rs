//! The game's intro movie skipped at start with `RAVANA_SKIP_INTRO=1`:
//! the movie of 3840x2160 and 450 frames that plays once before the start
//! screen. The game plays its movies through the movie library it ships,
//! whose exports Ravana binds to the game's imports; on the build Ravana
//! knows, the exports that wait for, decode, step and close a movie are
//! bound to wrappers of Ravana's. The first call of a wrapper on a movie
//! decides, once, whether it is skipped, by its width, height and frames
//! and whether it loops, and tells the movie's shape. A movie skipped
//! stands at its last frame with no wait and no decode, so the game ends
//! it at once; every other movie goes to the library as it was. The
//! library's code that reads a movie's frames and sets whether it loops is
//! checked before anything is bound.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch;

/// Whether the game's intro movie is skipped: `RAVANA_SKIP_INTRO`, only at
/// 1; the intro plays by default, as on the console.
static SKIP_INTRO: Flag = Flag::new("RAVANA_SKIP_INTRO", Rule::OnlyIfOne);

/// The movie library's file, as the binder names it.
const LIBRARY: &str = "bink2scarlett.dll";

/// The intro's shape.
const INTRO: Shape = Shape {
    width: 3840,
    height: 2160,
    frames: 450,
};

/// A movie's open flag that it loops.
const LOOPS: u32 = 0x80;

/// The library's export that says whether a frame may be skipped.
const SHOULD_SKIP: &str = "BinkShouldSkip";

/// Its first bytes, which read a movie's frame shown 12 bytes in and its
/// frames 8 bytes in: `mov eax, [rcx+0xc]`, `add eax, 2` and
/// `cmp eax, [rcx+8]` at their end.
const SHOULD_SKIP_START: [u8; 44] = [
    0x48, 0x85, 0xC9, 0x74, 0x3D, 0x83, 0x79, 0x1C, 0x00, 0x75, 0x37, 0x83, 0xB9, 0x1C, 0x01, 0x00,
    0x00, 0x00, 0x75, 0x2E, 0x83, 0xB9, 0x2C, 0x01, 0x00, 0x00, 0x00, 0x74, 0x25, 0x83, 0x79, 0x40,
    0x00, 0x74, 0x1F, 0x8B, 0x41, 0x0C, 0x83, 0xC0, 0x02, 0x3B, 0x41, 0x08,
];

/// The library's export that sets whether a movie loops.
const SET_LOOPING: &str = "BinkSetWillLoop";

/// Its code: `mov eax, [rcx+0x20]`, the movie's open flags, and
/// `bts eax, 7` on the way to storing them back.
const SET_LOOPING_START: [u8; 20] = [
    0x48, 0x85, 0xC9, 0x74, 0x16, 0x8B, 0x41, 0x20, 0x85, 0xD2, 0x74, 0x08, 0x0F, 0xBA, 0xE8, 0x07,
    0x89, 0x41, 0x20, 0xC3,
];

/// The library's exports wrapped, in the order of [`WRAPPERS`].
const NAMES: [&str; 8] = [
    "BinkClose",
    "BinkWait",
    "BinkShouldSkip",
    "BinkDoFrame",
    "BinkDoFrameAsyncMulti",
    "BinkDoFrameAsyncWait",
    "BinkNextFrame",
    "BinkGoto",
];

/// Where [`NAMES`] holds the close.
const CLOSE: usize = 0;

/// Where it holds the wait.
const WAIT: usize = 1;

/// Where it holds the check of a frame to skip.
const SKIP_CHECK: usize = 2;

/// Where it holds the decode.
const DECODE: usize = 3;

/// Where it holds the decode on several threads.
const DECODE_MANY: usize = 4;

/// Where it holds the wait for that decode.
const DECODE_WAIT: usize = 5;

/// Where it holds the step to the next frame.
const NEXT_FRAME: usize = 6;

/// Where it holds the step to a frame.
const GO_TO: usize = 7;

/// A wrapped export: the movie and three registers more, passed on; its
/// answer.
type Export = extern "system" fn(*mut Movie, usize, usize, usize) -> usize;

/// The wrappers, in the order of [`NAMES`].
const WRAPPERS: [Export; 8] = [
    close,
    wait,
    skip_check,
    decode,
    decode_many,
    decode_wait,
    next_frame,
    go_to,
];

/// The library's exports, in the order of [`NAMES`], once bound.
static ORIGINALS: [AtomicUsize; 8] = [const { AtomicUsize::new(0) }; 8];

/// Each movie a wrapper was called with, by its address: whether it is
/// skipped.
static MOVIES: Mutex<Option<HashMap<usize, bool>>> = Mutex::new(None);

/// Whether the intro is skipped, decided at the library's first import.
static WANTED: OnceLock<bool> = OnceLock::new();

/// The head of a movie of the library's, as its own code reads it.
#[repr(C)]
struct Movie {
    /// Its width in pixels.
    width: u32,
    /// Its height in pixels.
    height: u32,
    /// Its frames.
    frames: u32,
    /// The frame shown, from 1.
    frame: u32,
    /// The frame shown last.
    last_frame: u32,
    /// Its rate, the rate's divisor and its read error, not read here.
    _between: [u32; 3],
    /// The flags it was opened with, [`LOOPS`] among them.
    flags: u32,
}

/// A movie's width, height and frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    /// Its width in pixels.
    width: u32,
    /// Its height in pixels.
    height: u32,
    /// Its frames.
    frames: u32,
}

/// How a call moves a movie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// It stays at its frame.
    Stay,
    /// To the next frame.
    Next,
    /// To this frame.
    To(u32),
}

/// Whether a movie of `shape` is skipped, `loops` saying whether it loops:
/// the intro, which plays once.
fn skips(shape: Shape, loops: bool) -> bool {
    !loops && shape == INTRO
}

/// The frame a movie skipped stands at after `step`, from `frame` of
/// `frames`: its last where it plays once; where it loops, the frame the
/// step names, round to the first after the last, as a loop pinned to its
/// end never reaches its start again.
fn frame_after(step: Step, frame: u32, frames: u32, loops: bool) -> u32 {
    let last = frames.max(1);
    if !loops {
        return frames;
    }
    match step {
        Step::Next if frame >= last => 1,
        Step::Next => frame + 1,
        Step::To(to) => to.clamp(1, last),
        Step::Stay => frame.clamp(1, last),
    }
}

/// The shape of the movie at `movie` and whether it loops.
///
/// # Safety
///
/// `movie` is a movie the library opened and has not closed.
unsafe fn read(movie: *const Movie) -> (Shape, bool) {
    let head = unsafe { &*movie };
    let shape = Shape {
        width: head.width,
        height: head.height,
        frames: head.frames,
    };
    (shape, head.flags & LOOPS != 0)
}

/// Stands the movie at `movie` at the frame `step` leads to, as shown and
/// last shown.
///
/// # Safety
///
/// `movie` is a movie the library opened and has not closed, which no
/// other thread steps meanwhile.
unsafe fn stand(movie: *mut Movie, step: Step) {
    let head = unsafe { &mut *movie };
    let frame = frame_after(step, head.frame, head.frames, head.flags & LOOPS != 0);
    head.frame = frame;
    head.last_frame = frame;
}

/// The movies seen, held.
fn movies() -> MutexGuard<'static, Option<HashMap<usize, bool>>> {
    MOVIES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the movie at `movie` is skipped, decided and told at the first
/// call that asks, and stood where `step` leads where it is.
fn skipped(movie: *mut Movie, step: Step) -> bool {
    if movie.is_null() {
        return false;
    }
    let mut held = movies();
    let seen = held.get_or_insert_with(HashMap::new);
    let skip = *seen.entry(movie.addr()).or_insert_with(|| {
        let (shape, loops) = unsafe { read(movie) };
        let skip = skips(shape, loops);
        tracing::info!(target: "host", width = shape.width, height = shape.height, frames = shape.frames, loops, skip, "a movie of the game's plays (RAVANA_SKIP_INTRO)");
        skip
    });
    if skip {
        unsafe { stand(movie, step) };
    }
    skip
}

/// The library's export at `export` of [`NAMES`], with the call's
/// arguments.
fn forward(export: usize, movie: *mut Movie, (a, b, c): (usize, usize, usize)) -> usize {
    let at = ORIGINALS
        .get(export)
        .map_or(0, |original| original.load(Ordering::Acquire));
    let original = unsafe { std::mem::transmute::<usize, Export>(at) };
    original(movie, a, b, c)
}

/// A wrapper's work: for a movie skipped, the movie stood where `step`
/// leads and `answer` given; for any other, the library's export at
/// `export` with the call's arguments.
fn wrapped(
    export: usize,
    movie: *mut Movie,
    arguments: (usize, usize, usize),
    (step, answer): (Step, usize),
) -> usize {
    if skipped(movie, step) {
        answer
    } else {
        forward(export, movie, arguments)
    }
}

/// The close: the movie forgotten, then closed.
extern "system" fn close(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    if let Some(seen) = movies().as_mut() {
        seen.remove(&movie.addr());
    }
    forward(CLOSE, movie, (a, b, c))
}

/// The wait: none for a movie skipped, its next frame due.
extern "system" fn wait(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    wrapped(WAIT, movie, (a, b, c), (Step::Stay, 0))
}

/// The check of a frame to skip: none for a movie skipped.
extern "system" fn skip_check(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    wrapped(SKIP_CHECK, movie, (a, b, c), (Step::Stay, 0))
}

/// The decode: nothing decoded for a movie skipped.
extern "system" fn decode(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    wrapped(DECODE, movie, (a, b, c), (Step::Stay, 0))
}

/// The decode on several threads: started at once for a movie skipped.
extern "system" fn decode_many(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    wrapped(DECODE_MANY, movie, (a, b, c), (Step::Stay, 1))
}

/// The wait for that decode: done at once for a movie skipped.
extern "system" fn decode_wait(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    wrapped(DECODE_WAIT, movie, (a, b, c), (Step::Stay, 1))
}

/// The step to the next frame: a movie skipped stands at its last.
extern "system" fn next_frame(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    wrapped(NEXT_FRAME, movie, (a, b, c), (Step::Next, 0))
}

/// The step to the frame in `a`'s low half: a movie skipped stands at its
/// last.
extern "system" fn go_to(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    let to = u32::try_from(a & 0xFFFF_FFFF).unwrap_or(u32::MAX);
    wrapped(GO_TO, movie, (a, b, c), (Step::To(to), 0))
}

/// The wrapper of export `index` of [`NAMES`], the library's own at
/// `theirs` kept for it; none where another library's was kept there
/// before.
fn wrap(index: usize, theirs: usize) -> Option<usize> {
    let kept =
        ORIGINALS
            .get(index)?
            .compare_exchange(0, theirs, Ordering::AcqRel, Ordering::Acquire);
    if kept.is_err_and(|before| before != theirs) {
        tracing::warn!(target: "host", export = NAMES.get(index).copied().unwrap_or("?"), "a second movie library: its movies are not skipped (RAVANA_SKIP_INTRO)");
        return None;
    }
    WRAPPERS
        .get(index)
        .map(|&wrapper| wrapper as *const () as usize)
}

/// Whether the intro is skipped: the switch on, the build the known one,
/// and the library's code at the exports `export` finds as expected; said
/// either way.
fn wanted(export: &dyn Fn(&str) -> Option<usize>) -> bool {
    if !SKIP_INTRO.on() {
        return false;
    }
    if crate::BUILD
        .get()
        .and_then(ravana_title::hooks::hooks)
        .is_none()
    {
        tracing::info!(target: "host", "this build is unknown to Ravana; its intro movie plays (RAVANA_SKIP_INTRO)");
        return false;
    }
    let holds = |name: &str, start: &[u8]| export(name).is_some_and(|at| patch::holds(at, start));
    if !holds(SHOULD_SKIP, &SHOULD_SKIP_START) || !holds(SET_LOOPING, &SET_LOOPING_START) {
        tracing::warn!(target: "host", "the game's movie library differs from the known build's; its intro movie plays (RAVANA_SKIP_INTRO)");
        return false;
    }
    tracing::info!(target: "host", "the game's intro movie is skipped (RAVANA_SKIP_INTRO)");
    true
}

/// Ravana's wrapper in place of the game's import `name` from `dll`, found
/// at `theirs`, where the intro is skipped: the movie library's exports
/// that wait for, decode, step and close a movie; none for every other
/// import, which keeps its own. `export` finds another export of the same
/// library, for the check of its code at the first import.
pub(crate) fn interposed(
    dll: &str,
    name: &str,
    theirs: usize,
    export: &dyn Fn(&str) -> Option<usize>,
) -> Option<usize> {
    if !dll.eq_ignore_ascii_case(LIBRARY) {
        return None;
    }
    let index = NAMES.iter().position(|&wrapped| wrapped == name)?;
    WANTED
        .get_or_init(|| wanted(export))
        .then(|| wrap(index, theirs))
        .flatten()
}

#[cfg(test)]
mod tests;
