//! The opening's movie cards kept whole, `RAVANA_TITLE_SYNC` (on unless 0),
//! on the build Ravana knows. A card is a movie a timeline clip shows: the
//! clip's window runs on its timeline's clock, while the movie, silent,
//! moves one frame each time the movie thread runs, so when frames come
//! slower than the movie's rate the window closes before the movie's last
//! frame, the game's name at the end of the opening's name card among them.
//! Code put after the clip update gives each clip's movie a time source
//! through the game's own call, as the game's other systems give theirs:
//! the movie system then asks it each frame for the time the movie should be
//! at, the time since the clip's window opened, and the player decodes
//! forward to that frame, dropping the frames it is late for, so its last
//! frame lands within the window at any frame rate. A clip that steps a
//! player it took from the movie cache, with no slot, has that player's sync
//! turned on and its target set to the same time each frame, through the
//! game's own calls. The movies the movie system plays for the game's
//! scenes, the opening's name card among them, come through the game's
//! movie create with no time source: code put in its place writes Ravana's
//! into the request for the call, so the game's create stores it, and the
//! time it answers is the time since the movie first played. The movie
//! thread's updates follow every card's movie, told as it ends with the
//! frame it reached, its states and a mark each second. Each clip's movie is told
//! as its window opens and closes: its hash, type, frames and rate, the
//! states its player went through, the frames it showed at each second of
//! the window and the frame it reached; with the switch at 0 only that is
//! done. The movies the game's scenes make through their one call of the
//! movie create are noted, switch or not, so `RAVANA_TITLE_PACE` paces the
//! timelines for those and the timeline clips' movies only, never for the
//! movies the movie system plays by itself in free play.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{
    CARD_PLAYING, CARD_STATE, CLIP_HANDLE, CLIP_HASH, CLIP_PLAYER, MAKE_HASH, MAKE_KIND,
    MAKE_SOURCE, MovieClips, NOT_CARDS, PLAYER_FRAME, PLAYER_FRAMES, PLAYER_RATE, PLAYER_SYNC,
    SLOT_FLAGS, SLOT_HASH, SLOT_PLAYER, SLOT_SOURCE, SLOT_TYPE, SLOT_USERS,
};

/// `RAVANA_TITLE_SYNC`, on unless 0: the clips' movies keep time.
static TITLE_SYNC: Flag = Flag::new("RAVANA_TITLE_SYNC", Rule::OnUnlessZero);

/// `RAVANA_TITLE_SYNC_TRACE`, only with 1: each card's passes of its first
/// [`TRACE_MS`] and a line a second while it plays.
static TITLE_SYNC_TRACE: Flag = Flag::new("RAVANA_TITLE_SYNC_TRACE", Rule::OnlyIfOne);

/// How long into a card each of its passes is told while tracing.
const TRACE_MS: u32 = 6_000;

/// The clip update, the clip end and the movie create as they were.
static ORIGINALS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// Where [`ORIGINALS`] keeps the clip update.
const UPDATE: usize = 0;

/// Where it keeps the clip end.
const END: usize = 1;

/// Where it keeps the movie create.
const MAKE: usize = 2;

/// The image's base, set before any code is put in.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// The movie types made with a time source of Ravana's when they come with
/// none: the movies the movie system plays for the game's scenes, the
/// opening's name card among them. The timeline clips' movies are given
/// theirs by their clip, which knows when its window opened.
const SOURCED_KINDS: [u16; 1] = [43];

/// How long a card's slot may go without an update before its movie is
/// told ended.
const GONE_MS: u32 = 2_000;

/// The most movies made with a time source that are told, and the most
/// handles whose first frame asked is kept.
const KEPT: usize = 64;

/// The movies made with a time source of Ravana's that were told, by hash.
static MADE: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// The return address of the scenes' call of the movie create, set before
/// any code is put in; 0 until then.
static SCENE_RETURN: AtomicUsize = AtomicUsize::new(0);

/// The movies the game's scenes made, by hash, newest last; at most
/// [`KEPT`].
static SCENE_MOVIES: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// The most return addresses looked at for a movie's maker.
const CALLERS: usize = 6;

/// The span of the image's code a return address is looked for in.
const CODE_SPAN: usize = 0x600_0000;

/// Each handle with a time source of Ravana's whose clip is unknown, with
/// when its movie first asked for a frame.
static STARTS: Mutex<Vec<(u32, Instant)>> = Mutex::new(Vec::new());

/// A card's movie as the movie thread updates its slot.
#[derive(Debug, Clone)]
struct Tracked {
    /// The slot.
    slot: usize,
    /// When the slot was first seen with this movie.
    first: Instant,
    /// When it was last updated.
    last: Instant,
    /// The milliseconds since `first` its movie first played.
    played: Option<u32>,
    /// The player states seen, each with the milliseconds since `first`.
    states: Vec<(u8, u32)>,
    /// The frames shown at each second since `first`.
    marks: Vec<(u32, u32)>,
    /// The movie as last seen.
    movie: Movie,
    /// This second's passes.
    second: Second,
}

/// A card's passes of the movie thread over a second.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Second {
    /// The passes.
    passes: u32,
    /// Their nanoseconds in all.
    nanos: u64,
    /// The longest's nanoseconds.
    longest: u64,
    /// The frames they moved the movie on, in all.
    advanced: u32,
    /// The most one moved it on.
    most: u32,
    /// The passes that moved it on by none while it played.
    idle: u32,
}

/// The cards' movies the movie thread updates, by slot.
static TRACKED: Mutex<Vec<Tracked>> = Mutex::new(Vec::new());

/// The game's handle lookup, set before any code is put in.
static SLOT_OF: AtomicUsize = AtomicUsize::new(0);

/// The game's time source setter, set before any code is put in.
static SET_SOURCE: AtomicUsize = AtomicUsize::new(0);

/// The game's call that turns a player's sync on, set before any code is
/// put in.
static ENABLE_SYNC: AtomicUsize = AtomicUsize::new(0);

/// The game's call that sets a player's target to a time, set before any
/// code is put in.
static SYNC_TO_TIME: AtomicUsize = AtomicUsize::new(0);

/// The player state of a movie playing.
const PLAYING: u8 = 9;

/// The window's milliseconds between two of a clip's marks.
const MARK_MS: u32 = 1_000;

/// The most marks a clip keeps.
const MARKS: usize = 32;

/// The most clips kept open at once; older ones are let go.
const OPEN_KEPT: usize = 32;

/// A time source as the movie system keeps it: an object, none here, and a
/// function it calls with the movie's handle and whether it asks for a
/// frame.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Source {
    /// The object the function is called on; none.
    object: usize,
    /// The function.
    function: usize,
}

/// What a clip's movie is seen as.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Movie {
    /// Its name hash.
    hash: u32,
    /// Its type.
    kind: u16,
    /// Its player's state.
    state: u8,
    /// The frame it shows.
    frame: u32,
    /// Its frames.
    frames: u32,
    /// Its frames a second.
    rate: f32,
    /// Its slot's flags.
    flags: u32,
    /// Its slot's users.
    users: u32,
    /// Its player's sync byte, 1 while it follows a time source.
    sync: u8,
    /// Whether its slot has a time source.
    sourced: bool,
    /// Whether it has a player.
    player: bool,
    /// Whether it is held in a slot of the movie system, rather than a
    /// player the clip took from the movie cache and steps itself.
    slotted: bool,
}

/// A clip whose window is open.
#[derive(Debug, Clone)]
struct Open {
    /// The clip.
    clip: usize,
    /// Its movie's hash.
    hash: u32,
    /// When its window opened: its first update.
    opened: Instant,
    /// Its movie's handle, 0 before the clip has found it.
    handle: u32,
    /// Its movie as last seen.
    movie: Option<Movie>,
    /// The player states seen, each with the window's milliseconds.
    states: Vec<(u8, u32)>,
    /// The window's milliseconds at the movie's first frame playing.
    played: Option<u32>,
    /// The frames shown at each mark of the window.
    marks: Vec<(u32, u32)>,
    /// The frames the time source was asked for.
    asked: u32,
    /// Whether its movie was given a time source.
    given: bool,
}

/// The clips whose windows are open.
static OPEN: Mutex<Vec<Open>> = Mutex::new(Vec::new());

/// The clips whose windows are open, locked.
fn open() -> std::sync::MutexGuard<'static, Vec<Open>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The `N` bytes at `address`, none where they cannot be read.
fn bytes<const N: usize>(address: usize) -> Option<[u8; N]> {
    let mut out = [0_u8; N];
    (address != 0 && ravana_sys::safe::read(address, &mut out)).then_some(out)
}

/// The four-byte word at `address`.
fn word(address: usize) -> Option<u32> {
    bytes::<4>(address).map(u32::from_le_bytes)
}

/// The address kept at `address`.
fn pointer(address: usize) -> Option<usize> {
    bytes::<8>(address).and_then(|raw| usize::try_from(u64::from_le_bytes(raw)).ok())
}

/// Milliseconds from `since` to `now`, at most `u32::MAX`.
fn millis(since: Instant, now: Instant) -> u32 {
    u32::try_from(now.saturating_duration_since(since).as_millis()).unwrap_or(u32::MAX)
}

/// The movie slot `handle` names, through the game's lookup; 0 for none.
fn slot_of(handle: u32) -> usize {
    let at = SLOT_OF.load(Ordering::Acquire);
    if at == 0 || handle == 0 {
        return 0;
    }
    let lookup = unsafe { std::mem::transmute::<usize, extern "system" fn(u32) -> usize>(at) };
    lookup(handle)
}

/// The movie the slot at `slot` holds.
fn movie_of(slot: usize) -> Option<Movie> {
    let kind = u16::from_le_bytes(bytes::<2>(slot + SLOT_TYPE)?);
    let hash = word(slot + SLOT_HASH)?;
    let flags = word(slot + SLOT_FLAGS)?;
    let users = word(slot + SLOT_USERS)?;
    let sourced = pointer(slot + SLOT_SOURCE + 8)? != 0;
    let player = pointer(slot + SLOT_PLAYER)?;
    let read = |offset: usize| word(player + offset).unwrap_or(0);
    let [state] = bytes::<1>(player + CARD_STATE).unwrap_or([0]);
    let [sync] = bytes::<1>(player + PLAYER_SYNC).unwrap_or([0]);
    Some(Movie {
        hash,
        kind,
        state,
        frame: read(PLAYER_FRAME),
        frames: read(PLAYER_FRAMES),
        rate: f32::from_bits(read(PLAYER_RATE)),
        flags,
        users,
        sync,
        sourced,
        player: player != 0,
        slotted: true,
    })
}

/// The movie `hash` a clip steps through the player at `player` it took
/// from the movie cache, with no slot.
fn player_movie(hash: u32, player: usize) -> Movie {
    let read = |offset: usize| word(player + offset).unwrap_or(0);
    let [state] = bytes::<1>(player + CARD_STATE).unwrap_or([0]);
    let [sync] = bytes::<1>(player + PLAYER_SYNC).unwrap_or([0]);
    Movie {
        hash,
        kind: 0,
        state,
        frame: read(PLAYER_FRAME),
        frames: read(PLAYER_FRAMES),
        rate: f32::from_bits(read(PLAYER_RATE)),
        flags: 0,
        users: 0,
        sync,
        sourced: false,
        player: true,
        slotted: false,
    }
}

/// The states seen as `state@ms` words, comma-separated.
fn states_text(states: &[(u8, u32)]) -> String {
    let mut text = String::new();
    for (index, (state, ms)) in states.iter().enumerate() {
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(text, "{comma}{state}@{ms}");
    }
    text
}

/// The marks as `ms:frame` words, comma-separated.
fn marks_text(marks: &[(u32, u32)]) -> String {
    let mut text = String::new();
    for (index, (ms, frame)) in marks.iter().enumerate() {
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(text, "{comma}{ms}:{frame}");
    }
    text
}

/// What one look at a clip found to do once its lock is let go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Nothing.
    Nothing,
    /// Give the movie of `handle` a time source.
    Give(u32),
    /// Turn the sync of the player the clip steps itself on.
    Follow,
    /// Set that player's target to this many milliseconds into its movie.
    Steer(u32),
}

/// Notes the clip at `clip` after its update: its window opens at its first
/// update; once it has found its movie, in a slot or as a player it steps
/// itself, the movie's states and frames are noted and the window's opening
/// told, and with the switch on the movie is made to keep the window's time.
fn observe(clip: usize) {
    let (Some(hash), Some(handle)) = (word(clip + CLIP_HASH), word(clip + CLIP_HANDLE)) else {
        return;
    };
    let now = Instant::now();
    let known = {
        let mut open = open();
        let at = open.iter().position(|entry| entry.clip == clip);
        let at = match at {
            Some(at) if open[at].hash == hash => at,
            Some(at) => {
                open[at] = fresh(clip, hash, now);
                at
            }
            None => {
                if open.len() >= OPEN_KEPT {
                    open.remove(0);
                }
                open.push(fresh(clip, hash, now));
                open.len() - 1
            }
        };
        if handle != 0 {
            open[at].handle = handle;
        }
        open[at].handle
    };
    let slot = slot_of(known);
    let taken = pointer(clip + CLIP_PLAYER).unwrap_or(0);
    let movie = if slot != 0 {
        movie_of(slot)
    } else {
        (taken != 0).then(|| player_movie(hash, taken))
    };
    let Some(movie) = movie else {
        return;
    };
    let next = {
        let mut open = open();
        let Some(entry) = open.iter_mut().find(|entry| entry.clip == clip) else {
            return;
        };
        note(entry, movie, millis(entry.opened, now))
    };
    match next {
        Next::Give(handle) => give(handle),
        Next::Follow => follow(taken),
        Next::Steer(ms) => steer(taken, ms),
        Next::Nothing => {}
    }
}

/// A clip at `clip` whose window opens `now` on the movie `hash`.
fn fresh(clip: usize, hash: u32, now: Instant) -> Open {
    Open {
        clip,
        hash,
        opened: now,
        handle: 0,
        movie: None,
        states: Vec::new(),
        played: None,
        marks: Vec::new(),
        asked: 0,
        given: false,
    }
}

/// Notes `movie`, seen `ms` into the window of `entry`: its opening told
/// the first time, a new state kept, a mark each second, and what is to be
/// done next: with the switch on, a slotted movie with no time source given
/// one once, and a player the clip steps itself made to follow its target
/// once, then steered to the window's time at each look while it plays.
fn note(entry: &mut Open, movie: Movie, ms: u32) -> Next {
    if entry.movie.is_none() {
        tracing::info!(target: "host", hash = format_args!("{:#010x}", movie.hash), kind = movie.kind, frames = movie.frames, rate = format_args!("{:.2}", movie.rate), state = movie.state, flags = format_args!("{:#x}", movie.flags), users = movie.users, sourced = movie.sourced, slotted = movie.slotted, at_ms = ms, "a timeline clip's movie opens (RAVANA_TITLE_SYNC)");
    }
    if entry
        .states
        .last()
        .is_none_or(|&(state, _)| state != movie.state)
    {
        entry.states.push((movie.state, ms));
    }
    if movie.state == PLAYING && entry.played.is_none() {
        entry.played = Some(ms);
    }
    let due = u32::try_from(entry.marks.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1)
        .saturating_mul(MARK_MS);
    if ms >= due && entry.marks.len() < MARKS {
        entry.marks.push((ms, movie.frame));
    }
    entry.movie = Some(movie);
    if !TITLE_SYNC.on() || !movie.player {
        return Next::Nothing;
    }
    if movie.slotted {
        if movie.sourced || entry.given {
            return Next::Nothing;
        }
        entry.given = true;
        return Next::Give(entry.handle);
    }
    if !entry.given {
        entry.given = true;
        return Next::Follow;
    }
    if movie.state == PLAYING {
        entry.asked = entry.asked.saturating_add(1);
        return Next::Steer(ms);
    }
    Next::Nothing
}

/// Gives the movie of `handle` a time source through the game's setter,
/// which calls the source once and turns the player's sync on.
fn give(handle: u32) {
    let at = SET_SOURCE.load(Ordering::Acquire);
    if at == 0 {
        return;
    }
    let setter =
        unsafe { std::mem::transmute::<usize, extern "system" fn(u32, *const Source, u32)>(at) };
    let source = Source {
        object: 0,
        function: movie_time as *const () as usize,
    };
    setter(handle, &raw const source, 0);
}

/// Turns on the sync of the player at `player` that a clip steps itself,
/// through the game's call.
fn follow(player: usize) {
    let at = ENABLE_SYNC.load(Ordering::Acquire);
    if at == 0 || player == 0 {
        return;
    }
    let enable = unsafe { std::mem::transmute::<usize, extern "system" fn(usize)>(at) };
    enable(player);
}

/// Sets the target of the player at `player` that a clip steps itself to
/// the frame its movie shows `ms` milliseconds in, through the game's call.
fn steer(player: usize, ms: u32) {
    let at = SYNC_TO_TIME.load(Ordering::Acquire);
    if at == 0 || player == 0 {
        return;
    }
    let sync = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, u32)>(at) };
    sync(player, ms);
}

/// The movie system's call for the time the movie of `handle` should be at,
/// `asks` holding in its low byte whether it asks for a frame now: the
/// milliseconds since the window of the clip showing it opened.
extern "system" fn movie_time(handle: u64, asks: u64) -> i32 {
    let [asked, ..] = asks.to_le_bytes();
    if asked == 0 {
        return 0;
    }
    let handle = u32::try_from(handle & u64::from(u32::MAX)).unwrap_or(0);
    let now = Instant::now();
    let opened = {
        let mut open = open();
        open.iter_mut()
            .find(|entry| entry.handle == handle)
            .map(|entry| {
                entry.asked = entry.asked.saturating_add(1);
                entry.opened
            })
    };
    let since = opened.unwrap_or_else(|| first_asked(handle, now));
    i32::try_from(millis(since, now)).unwrap_or(i32::MAX)
}

/// When the movie of `handle`, shown by no clip Ravana knows, first asked
/// for a frame: `now` the first time.
fn first_asked(handle: u32, now: Instant) -> Instant {
    let mut starts = STARTS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&(_, since)) = starts.iter().find(|&&(held, _)| held == handle) {
        return since;
    }
    if starts.len() >= KEPT {
        starts.remove(0);
    }
    starts.push((handle, now));
    now
}

/// In place of the movie create: a card's movie made by the scenes' call is
/// noted as a scene's; a request for a card's movie that names no time
/// source is made with Ravana's, written into the request for the call and
/// taken out after, so the game's own create stores it and turns the
/// player's sync on; the first of each hash is told with the game's code
/// that asked for it.
extern "system" fn make(out: u64, request: u64, r8: u64, r9: u64) -> u64 {
    let at = usize::try_from(request).unwrap_or(0);
    let kind = bytes::<2>(at.wrapping_add(MAKE_KIND)).map_or(0, u16::from_le_bytes);
    let named = pointer(at.wrapping_add(MAKE_SOURCE)).unwrap_or(1);
    let hash = word(at.wrapping_add(MAKE_HASH)).unwrap_or(0);
    let callers = if at != 0 && !NOT_CARDS.contains(&kind) {
        ravana_sys::process::return_addresses(0, CALLERS)
    } else {
        Vec::new()
    };
    let base = BASE.load(Ordering::Relaxed);
    let scene = made_by_scene(&callers, base, SCENE_RETURN.load(Ordering::Relaxed));
    if scene {
        note_scene_movie(hash);
    }
    let source = Source {
        object: 0,
        function: movie_time as *const () as usize,
    };
    let given = at != 0 && TITLE_SYNC.on() && SOURCED_KINDS.contains(&kind) && named == 0;
    if given {
        let address = std::ptr::from_ref(&source).addr();
        let _ = ravana_sys::safe::write(at + MAKE_SOURCE, &address.to_le_bytes());
    }
    let original = ORIGINALS[MAKE].load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, Four>(original) };
    let result = original(out, request, r8, r9);
    if given {
        let _ = ravana_sys::safe::write(at + MAKE_SOURCE, &0_usize.to_le_bytes());
        tell_made(hash, kind, &callers, scene);
    }
    result
}

/// The offsets from `base` of the return addresses in `callers` that lie in
/// the image's code, nearest first.
fn code_offsets(callers: &[usize], base: usize) -> impl Iterator<Item = usize> + '_ {
    callers.iter().filter_map(move |&address| {
        address
            .checked_sub(base)
            .filter(|&offset| offset < CODE_SPAN)
    })
}

/// Whether the movie whose create returns through `callers` was made by the
/// scenes' call, whose return address lies at `scene_return` from `base`:
/// the nearest return address in the image's code is that one. Nothing is
/// a scene's before the call is known.
fn made_by_scene(callers: &[usize], base: usize, scene_return: usize) -> bool {
    scene_return != 0 && code_offsets(callers, base).next() == Some(scene_return)
}

/// Notes `hash` as a movie the game's scenes made, the oldest let go past
/// [`KEPT`].
fn note_scene_movie(hash: u32) {
    if hash == 0 {
        return;
    }
    let mut movies = SCENE_MOVIES.lock().unwrap_or_else(PoisonError::into_inner);
    if movies.contains(&hash) {
        return;
    }
    if movies.len() >= KEPT {
        movies.remove(0);
    }
    movies.push(hash);
}

/// Whether the movie `hash` is one the timelines are paced for: a movie the
/// game's scenes made, or the movie of a timeline clip whose window is open.
pub(crate) fn scene_card(hash: u32) -> bool {
    if hash == 0 {
        return false;
    }
    let made = SCENE_MOVIES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&hash);
    made || open().iter().any(|entry| entry.hash == hash)
}

/// Tells the first movie of `hash`, of type `kind`, made with Ravana's time
/// source, with the offsets of the game's code that asked for it, `callers`
/// its return addresses, and whether a scene made it.
fn tell_made(hash: u32, kind: u16, callers: &[usize], scene: bool) {
    {
        let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
        if made.contains(&hash) || made.len() >= KEPT {
            return;
        }
        made.push(hash);
    }
    let base = BASE.load(Ordering::Relaxed);
    let mut text = String::new();
    for offset in code_offsets(callers, base) {
        let comma = if text.is_empty() { "" } else { "," };
        let _ = write!(text, "{comma}{offset:#x}");
    }
    tracing::info!(target: "host", hash = format_args!("{hash:#010x}"), kind, callers = %text, scene, "a movie card is made with a time source of Ravana's (RAVANA_TITLE_SYNC)");
}

/// Notes the slot at `slot` as the movie thread updates it: a card's movie
/// is followed from its first update, its states and a mark each second
/// kept, and told ended once its slot takes another movie or its player
/// leaves the states from asked for through playing.
pub(crate) fn slot_seen(slot: usize, took: Duration) {
    let Some(movie) = movie_of(slot) else {
        return;
    };
    if NOT_CARDS.contains(&movie.kind) {
        return;
    }
    let now = Instant::now();
    let live = CARD_PLAYING.contains(&movie.state);
    let mut tracked = TRACKED.lock().unwrap_or_else(PoisonError::into_inner);
    let at = tracked.iter().position(|card| card.slot == slot);
    match at {
        Some(at) if tracked[at].movie.hash == movie.hash => {
            follow_card(&mut tracked[at], movie, now, took);
            if !live {
                let card = tracked.swap_remove(at);
                drop(tracked);
                tell_ended(&card, "its player left playing");
            }
        }
        Some(at) => {
            let card = tracked.swap_remove(at);
            if live {
                tracked.push(card_from(slot, movie, now, took));
            }
            drop(tracked);
            tell_ended(&card, "its slot took another movie");
        }
        None if live => tracked.push(card_from(slot, movie, now, took)),
        None => {}
    }
}

/// A card's movie `movie` first seen in the slot at `slot` `now`, after a
/// pass that took `took`.
fn card_from(slot: usize, movie: Movie, now: Instant, took: Duration) -> Tracked {
    let mut card = Tracked {
        slot,
        first: now,
        last: now,
        played: None,
        states: Vec::new(),
        marks: Vec::new(),
        movie,
        second: Second::default(),
    };
    follow_card(&mut card, movie, now, took);
    card
}

/// Notes `movie`, seen `now` after a pass that took `took`, on `card`: a new
/// state kept, its first play, a mark each second, and the pass counted in
/// the second's figures, told while tracing within [`TRACE_MS`].
fn follow_card(card: &mut Tracked, movie: Movie, now: Instant, took: Duration) {
    let ms = millis(card.first, now);
    let advanced = movie.frame.saturating_sub(card.movie.frame);
    let nanos = u64::try_from(took.as_nanos()).unwrap_or(u64::MAX);
    let second = &mut card.second;
    second.passes = second.passes.saturating_add(1);
    second.nanos = second.nanos.saturating_add(nanos);
    second.longest = second.longest.max(nanos);
    second.advanced = second.advanced.saturating_add(advanced);
    second.most = second.most.max(advanced);
    if advanced == 0 && movie.state == PLAYING {
        second.idle = second.idle.saturating_add(1);
    }
    if TITLE_SYNC_TRACE.on() && ms <= TRACE_MS {
        tracing::info!(target: "host", hash = format_args!("{:#010x}", movie.hash), at_ms = ms, state = movie.state, frame = movie.frame, advanced, took_ms = format_args!("{:.2}", took.as_secs_f64() * 1_000.0), sync = movie.sync, sourced = movie.sourced, flags = format_args!("{:#x}", movie.flags), users = movie.users, "a movie card's pass (RAVANA_TITLE_SYNC_TRACE)");
    }
    if card
        .states
        .last()
        .is_none_or(|&(state, _)| state != movie.state)
    {
        card.states.push((movie.state, ms));
    }
    if movie.state == PLAYING && card.played.is_none() {
        card.played = Some(ms);
    }
    let due = u32::try_from(card.marks.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1)
        .saturating_mul(MARK_MS);
    if ms >= due && card.marks.len() < MARKS {
        card.marks.push((ms, movie.frame));
    }
    card.last = now;
    card.movie = movie;
}

/// Tells `card`'s movie ended, for `why`: the frame it reached against its
/// frames, how long it was followed, when it first played, its states and
/// marks, and whether it kept time.
fn tell_ended(card: &Tracked, why: &str) {
    let movie = card.movie;
    let reached = movie.frames != 0 && movie.frame >= movie.frames;
    tracing::info!(target: "host", hash = format_args!("{:#010x}", movie.hash), kind = movie.kind, frame = movie.frame, frames = movie.frames, rate = format_args!("{:.2}", movie.rate), reached, followed_ms = millis(card.first, card.last), played_at_ms = card.played.unwrap_or(u32::MAX), states = %states_text(&card.states), marks = %marks_text(&card.marks), sync = movie.sync, sourced = movie.sourced, why, "a movie card's movie ends (RAVANA_TITLE_SYNC)");
}

/// Tells `second`, a second of `card`'s passes: the frame it stands at, the
/// passes, their average and longest milliseconds, the frames they moved it
/// on, the most in one pass, and the passes that moved it on by none.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's nanoseconds and passes are far below 2^52"
)]
fn tell_second(card: &Tracked, second: Second) {
    let average = second.nanos as f64 / f64::from(second.passes.max(1)) / 1e6;
    tracing::info!(target: "host", hash = format_args!("{:#010x}", card.movie.hash), frame = card.movie.frame, frames = card.movie.frames, state = card.movie.state, passes = second.passes, pass_ms = format_args!("{average:.2}"), longest_ms = format_args!("{:.2}", second.longest as f64 / 1e6), advanced = second.advanced, most = second.most, idle = second.idle, sync = card.movie.sync, "a movie card's second (RAVANA_TITLE_SYNC_TRACE)");
}

/// Each meter second: while tracing, each card's second of passes told;
/// the cards' movies whose slots went unupdated for [`GONE_MS`] told ended.
fn speak(_frames: u64, _long: bool) {
    let now = Instant::now();
    let gone: Vec<Tracked> = {
        let mut tracked = TRACKED.lock().unwrap_or_else(PoisonError::into_inner);
        if TITLE_SYNC_TRACE.on() {
            for card in tracked.iter_mut() {
                let second = std::mem::take(&mut card.second);
                if second.passes > 0 {
                    tell_second(card, second);
                }
            }
        }
        let (gone, kept): (Vec<Tracked>, Vec<Tracked>) = tracked
            .drain(..)
            .partition(|card| millis(card.last, now) >= GONE_MS);
        *tracked = kept;
        gone
    };
    for card in &gone {
        tell_ended(card, "its slot is no longer updated");
    }
}

/// The clip at `clip` closes its window: its movie told with the window's
/// length, the states its player went through, its marks and the frame it
/// reached.
fn close(clip: usize) {
    let entry = {
        let mut open = open();
        let Some(at) = open.iter().position(|entry| entry.clip == clip) else {
            return;
        };
        open.swap_remove(at)
    };
    let now = Instant::now();
    let slot = slot_of(entry.handle);
    let last = (slot != 0)
        .then(|| movie_of(slot))
        .flatten()
        .or(entry.movie);
    let Some(movie) = last else {
        tracing::info!(target: "host", hash = format_args!("{:#010x}", entry.hash), window_ms = millis(entry.opened, now), "a timeline clip closes before its movie was found (RAVANA_TITLE_SYNC)");
        return;
    };
    let window = millis(entry.opened, now);
    let reached = movie.frames != 0 && movie.frame >= movie.frames;
    tracing::info!(target: "host", hash = format_args!("{:#010x}", movie.hash), kind = movie.kind, frame = movie.frame, frames = movie.frames, rate = format_args!("{:.2}", movie.rate), reached, window_ms = window, played_at_ms = entry.played.unwrap_or(u32::MAX), states = %states_text(&entry.states), marks = %marks_text(&entry.marks), given = entry.given, asked = entry.asked, sync = movie.sync, flags = format_args!("{:#x}", movie.flags), users = movie.users, slot_updated = crate::title_pace::updated(slot), "a timeline clip's movie closes (RAVANA_TITLE_SYNC)");
}

/// A function of the game's that takes at most four arguments, all in
/// registers.
type Four = extern "system" fn(u64, u64, u64, u64) -> u64;

/// After a movie clip's update: the update as it was, then the clip noted.
extern "system" fn clip_update(clip: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    let at = ORIGINALS[UPDATE].load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, Four>(at) };
    let result = original(clip, rdx, r8, r9);
    observe(usize::try_from(clip).unwrap_or(0));
    result
}

/// In front of a movie clip's end: the clip's window told closed, then the
/// end as it was.
extern "system" fn clip_end(clip: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    close(usize::try_from(clip).unwrap_or(0));
    let at = ORIGINALS[END].load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, Four>(at) };
    original(clip, rdx, r8, r9)
}

/// Puts `hook` in the place of `site`, named `name`, in the image at
/// `base`, the function as it was kept at `place` of [`ORIGINALS`];
/// whether it went in.
fn place_hook(
    base: usize,
    name: &str,
    site: ravana_title::hooks::Function,
    hook: usize,
    place: usize,
) -> bool {
    match unsafe {
        detour::detour(
            base + site.offset,
            site.start,
            site.moved,
            hook,
            &ORIGINALS[place],
        )
    } {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(target: "host", name, %error, "could not be taken over; the timeline clips' movies are not kept in time");
            false
        }
    }
}

/// Puts the cards' code in place in the image at `base` whose executable
/// hashes to `build`: the clip update and end and the movie create, with
/// the scenes' call of the create, the handle lookup, the time source
/// setter and the player's sync calls, all checked first and nothing put in
/// when one differs; and the line
/// each meter second that tells the cards whose slots went quiet. Called
/// before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let Some(clips): Option<MovieClips> = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.movie_clips)
    else {
        tracing::info!(target: "host", "this build is unknown to Ravana; its timeline clips' movies keep the game's own pace (RAVANA_TITLE_SYNC)");
        return;
    };
    if let Some(offset) = clips.verify(base, patch::holds) {
        tracing::warn!(target: "host", offset = format_args!("{offset:#x}"), "the game's movie clips differ from the known build's; their movies keep the game's own pace");
        return;
    }
    BASE.store(base, Ordering::Release);
    SCENE_RETURN.store(clips.scene_return(), Ordering::Release);
    SLOT_OF.store(base + clips.slot_of, Ordering::Release);
    SET_SOURCE.store(base + clips.set_time_source, Ordering::Release);
    ENABLE_SYNC.store(base + clips.enable_sync, Ordering::Release);
    SYNC_TO_TIME.store(base + clips.sync_to_time, Ordering::Release);
    let placed = place_hook(
        base,
        "the movie clip update",
        clips.update,
        clip_update as *const () as usize,
        UPDATE,
    ) && place_hook(
        base,
        "the movie clip end",
        clips.end,
        clip_end as *const () as usize,
        END,
    ) && place_hook(
        base,
        "the movie create",
        clips.make,
        make as *const () as usize,
        MAKE,
    );
    ravana_graphics::output::meter::add_speaker(speak);
    if placed {
        let sync = TITLE_SYNC.on();
        tracing::info!(target: "host", sync, "timeline clips' movies are told as their windows open and close, and keep time from their window's opening while RAVANA_TITLE_SYNC is on");
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Movie, Next, PLAYING, fresh, made_by_scene, marks_text, note, states_text};

    /// A movie is a scene's when the nearest return address in the image's
    /// code is the scenes' call's, Ravana's own frames above it skipped; the
    /// movie system's own calls, a deeper frame of the scenes' path and an
    /// unknown call are not.
    #[test]
    fn scene_movies_are_known_by_their_nearest_caller() {
        let base = 0x1_4000_0000;
        let ours = 0x7FF8_1234_0000;
        let scene = 0x184_FDD0;
        assert!(made_by_scene(
            &[ours, base + scene, base + 0x184_F1D6],
            base,
            scene
        ));
        assert!(!made_by_scene(
            &[ours, base + 0x3A1_6040, base + 0x3A1_5E1B],
            base,
            scene
        ));
        assert!(!made_by_scene(
            &[ours, base + 0x3A1_616C, base + scene],
            base,
            scene
        ));
        assert!(!made_by_scene(&[ours, base + scene], base, 0));
        assert!(!made_by_scene(&[], base, scene));
    }

    /// A movie of 255 frames at 30 a second in state `state` at `frame`,
    /// with a player and no time source.
    const fn movie(state: u8, frame: u32) -> Movie {
        Movie {
            hash: 0x1234_5678,
            kind: 44,
            state,
            frame,
            frames: 255,
            rate: 30.0,
            flags: 2,
            users: 1,
            sync: 0,
            sourced: false,
            player: true,
            slotted: true,
        }
    }

    /// A clip's window keeps each new state with its time, the time the
    /// movie first played, a mark each second, and asks once for a time
    /// source while the switch is on and the movie has a player and none.
    #[test]
    fn clips_keep_their_movies_states_and_marks() {
        let opened = Instant::now();
        let mut entry = fresh(0x1000, 0x1234_5678, opened);
        entry.handle = 7;
        assert_eq!(note(&mut entry, movie(3, 0), 40), Next::Give(7));
        assert_eq!(note(&mut entry, movie(3, 0), 80), Next::Nothing);
        assert_eq!(note(&mut entry, movie(PLAYING, 1), 600), Next::Nothing);
        assert_eq!(note(&mut entry, movie(PLAYING, 13), 1_010), Next::Nothing);
        assert_eq!(note(&mut entry, movie(PLAYING, 14), 1_050), Next::Nothing);
        assert_eq!(note(&mut entry, movie(PLAYING, 44), 2_020), Next::Nothing);
        assert_eq!(entry.states, vec![(3, 40), (PLAYING, 600)]);
        assert_eq!(entry.played, Some(600));
        assert_eq!(entry.marks, vec![(1_010, 13), (2_020, 44)]);
        assert_eq!(states_text(&entry.states), "3@40,9@600");
        assert_eq!(marks_text(&entry.marks), "1010:13,2020:44");
        let sourced = Movie {
            sourced: true,
            ..movie(PLAYING, 50)
        };
        let mut other = fresh(0x2000, 0x1234_5678, opened + Duration::from_secs(1));
        other.handle = 9;
        assert_eq!(note(&mut other, sourced, 10), Next::Nothing);
        let playerless = Movie {
            player: false,
            ..movie(1, 0)
        };
        let mut third = fresh(0x3000, 0x1234_5678, opened);
        third.handle = 11;
        assert_eq!(note(&mut third, playerless, 10), Next::Nothing);
    }

    /// A movie a clip steps through a player of its own, with no slot, has
    /// its player's sync turned on at the first look and its target set to
    /// the window's time at each look while it plays.
    #[test]
    fn clips_steer_the_players_they_step_themselves() {
        let taken = |state: u8, frame: u32| Movie {
            kind: 0,
            flags: 0,
            users: 0,
            slotted: false,
            ..movie(state, frame)
        };
        let mut entry = fresh(0x4000, 0x1234_5678, Instant::now());
        assert_eq!(note(&mut entry, taken(3, 0), 20), Next::Follow);
        assert_eq!(note(&mut entry, taken(3, 0), 60), Next::Nothing);
        assert_eq!(note(&mut entry, taken(PLAYING, 1), 700), Next::Steer(700));
        assert_eq!(note(&mut entry, taken(PLAYING, 20), 740), Next::Steer(740));
        assert_eq!(entry.asked, 2);
        assert_eq!(entry.played, Some(700));
    }
}
