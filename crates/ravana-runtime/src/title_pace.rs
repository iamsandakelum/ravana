//! The opening's movie cards given the time their movies take, with
//! `RAVANA_TITLE_PACE` (on unless 0): a silent card's movie moves one frame a game
//! frame, but the timeline clip that shows it ends by the wall clock, so
//! below 30 frames a second the clip closed before the movie reached the
//! game's name. Code put in front of the movie thread's slot update notes
//! the game's frame whenever a card the game's scenes show plays: a movie
//! the scenes made or a timeline clip's movie (any but the world's screens
//! and textures kept in time by their own clock), not stood at one frame,
//! its last or any other, for more than 90 game frames. The movies the movie system plays by
//! itself in free play never count, so free play keeps its pace. Code put in
//! the place of the timelines' clock picker holds every timeline's step to
//! a thirtieth of a second while such a card has played within the last two
//! frames, so the card's clip waits for its movie; a step of nothing, a
//! paused timeline, stays nothing. A session paces 4,000 frames at most,
//! then the pacing stops, said. Each second it paces, a line tells the
//! frames paced, the largest step asked and the card with its frame; a
//! card that stops is told with the frame it reached of its frames. With
//! `RAVANA_HOLD=seconds,length` the picker gives every timeline a step of
//! nothing for that length from that many seconds after the game opens its
//! input, so a cutscene stands still while its frames are drawn, for
//! measuring how the picture changes when nothing moves; its start and end
//! are said.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule, Text};
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{
    CARD_PLAYING as PLAYING, CARD_STATE as PLAYER_STATE, MovieCards, NOT_CARDS, PLAYER_FRAME,
    PLAYER_FRAMES, SLOT_HASH, SLOT_PLAYER, SLOT_TYPE,
};

/// `RAVANA_TITLE_PACE`, on unless 0: timelines wait for the movie cards.
static TITLE_PACE: Flag = Flag::new("RAVANA_TITLE_PACE", Rule::OnUnlessZero);

/// `RAVANA_STEP_CAP`, a diagnostic on only at 1: every timeline's step held
/// to a thirtieth of a second, a card playing or not, for measuring what
/// the hold does to a frame's cost and to the game's pace.
static STEP_CAP: Flag = Flag::new("RAVANA_STEP_CAP", Rule::OnlyIfOne);

/// `RAVANA_HOLD`: from when, in seconds after the game opens its input,
/// and for how long every timeline stands still.
static HOLD: Text = Text::new("RAVANA_HOLD");

/// Whether the timelines stood still at the last step.
static HOLDING: AtomicBool = AtomicBool::new(false);

/// The start and the length, in seconds, `text` asks a hold for, as
/// `seconds,length`; none for anything else or for no length.
pub(crate) fn hold_of(text: &str) -> Option<(f64, f64)> {
    let (from, length) = text.split_once(',')?;
    let from = from.trim().parse::<f64>().ok()?;
    let length = length.trim().parse::<f64>().ok()?;
    (from.is_finite() && from >= 0.0 && length.is_finite() && length > 0.0)
        .then_some((from, length))
}

/// The hold `RAVANA_HOLD` asks for.
fn hold_asked() -> Option<(f64, f64)> {
    static ASKED: std::sync::OnceLock<Option<(f64, f64)>> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| HOLD.get().and_then(hold_of))
}

/// Whether `since`, in seconds after the game opened its input, lies in
/// the hold of `from` and `length`.
fn within(since: f64, (from, length): (f64, f64)) -> bool {
    since >= from && since < from + length
}

/// Whether every timeline stands still now, its start and end said.
fn held() -> bool {
    let Some(hold) = hold_asked() else {
        return false;
    };
    let now =
        ravana_input::press::since_opened().is_some_and(|since| within(since.as_secs_f64(), hold));
    if HOLDING.swap(now, Ordering::Relaxed) != now {
        if now {
            tracing::info!(target: "host", from = hold.0, seconds = hold.1, "every timeline stands still (RAVANA_HOLD)");
        } else {
            tracing::info!(target: "host", "the timelines move again (RAVANA_HOLD)");
        }
    }
    now
}

/// The step a paced timeline moves, a thirtieth of a second.
const STEP: f32 = 1.0 / 30.0;

/// The frames a card's note keeps the pacing on for.
const ARMED_FRAMES: u64 = 2;

/// The most frames a session paces.
const BUDGET: u64 = 4_000;

/// No frame: no card has played yet.
const NEVER: u64 = u64::MAX;

/// The slot update as it was, then the clock picker as it was.
static ORIGINALS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Where [`ORIGINALS`] keeps the slot update.
const SLOT: usize = 0;

/// Where it keeps the clock picker.
const CLOCK: usize = 1;

/// The address of the game's frame count, set before any code is put in.
static FRAME_COUNT_AT: AtomicUsize = AtomicUsize::new(0);

/// The game's frame when a card last played, [`NEVER`] before one has.
static CARD: AtomicU64 = AtomicU64::new(NEVER);

/// The frames paced this session.
static PACED: AtomicU64 = AtomicU64::new(0);

/// The game's frame last counted as paced.
static LAST_PACED: AtomicU64 = AtomicU64::new(NEVER);

/// Whether the session's frames are spent.
static SPENT: AtomicBool = AtomicBool::new(false);

/// The frames paced since the last line.
static SECOND_PACED: AtomicU64 = AtomicU64::new(0);

/// The largest step asked since the last line, an `f32`'s bits.
static LARGEST: AtomicU32 = AtomicU32::new(0);

/// A movie card as its slot holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Card {
    /// The movie's name hash.
    hash: u32,
    /// The movie's type.
    kind: u16,
    /// The frame it shows.
    frame: u32,
    /// Its movie's frames.
    frames: u32,
}

/// A card playing in a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Playing {
    /// The slot's address.
    slot: usize,
    /// The card.
    card: Card,
    /// The game frame since which it has shown the same frame, [`NEVER`]
    /// while it moves.
    still_since: u64,
}

/// The cards playing, by slot, the cards told once, by type and hash, and
/// the card that last kept the pacing on.
#[derive(Debug, Default)]
struct Cards {
    /// The cards playing.
    playing: Vec<Playing>,
    /// The cards told, by type and hash.
    told: Vec<(u16, u32)>,
    /// The card that last kept the pacing on.
    pacing: Option<Card>,
}

/// The cards, as the movie thread sees them.
static CARDS: Mutex<Cards> = Mutex::new(Cards {
    playing: Vec::new(),
    told: Vec::new(),
    pacing: None,
});

/// The game frames a scene's card may stand at one frame, its last or any
/// other, and still keep the pacing on: three seconds at 30 frames a
/// second, longer than any of the opening's cards stands at its last frame
/// before its scene lets it go; a card standing that long at its start
/// plays nothing the timelines could wait for.
const STUCK_FRAMES: u64 = 90;

/// The slots the movie thread updated, by address, and the movies told as
/// updated, by hash; at most [`SEEN_KEPT`] of each.
static SEEN: Mutex<(Vec<usize>, Vec<u32>)> = Mutex::new((Vec::new(), Vec::new()));

/// The most slots and hashes [`SEEN`] keeps.
const SEEN_KEPT: usize = 256;

/// Whether the movie thread updated the slot at `slot`.
pub(crate) fn updated(slot: usize) -> bool {
    SEEN.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .0
        .contains(&slot)
}

/// Notes the slot at `slot` as one the movie thread updates, and tells its
/// movie the first time it is seen: hash, type, its player's state and
/// whether it counts as a card.
fn seen(slot: usize) {
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    if !seen.0.contains(&slot) && seen.0.len() < SEEN_KEPT {
        seen.0.push(slot);
    }
    let Some(hash) = slot.checked_add(SLOT_HASH).and_then(word) else {
        return;
    };
    if seen.1.contains(&hash) || seen.1.len() >= SEEN_KEPT {
        return;
    }
    seen.1.push(hash);
    drop(seen);
    let kind = slot
        .checked_add(SLOT_TYPE)
        .and_then(bytes::<2>)
        .map_or(0, u16::from_le_bytes);
    let player = slot
        .checked_add(SLOT_PLAYER)
        .and_then(bytes::<8>)
        .and_then(|raw| usize::try_from(u64::from_le_bytes(raw)).ok())
        .unwrap_or(0);
    let state = player
        .checked_add(PLAYER_STATE)
        .filter(|_| player != 0)
        .and_then(bytes::<1>)
        .map_or(0, |[state]| state);
    let scene = crate::title_sync::scene_card(hash);
    tracing::info!(target: "host", hash = format_args!("{hash:#010x}"), kind, state, card = is_card(kind, state), scene, "the movie thread updates a movie slot (RAVANA_TITLE_PACE)");
}

/// Whether a slot's movie of type `kind` whose player stands in `state` is
/// a card playing.
fn is_card(kind: u16, state: u8) -> bool {
    PLAYING.contains(&state) && !NOT_CARDS.contains(&kind)
}

/// The game frame since which `card`, seen at game frame `frame`, has
/// stood at one frame, `since` being the one noted before and `before` the
/// frame it showed then: kept while it shows the same frame, its last or
/// any other, a frame of none (every bit set) among them; `frame` when it
/// has just been seen standing; [`NEVER`] while it moves, when it is first
/// seen, or while the game's frame is unknown.
const fn still_since(since: u64, before: Option<u32>, card: Card, frame: Option<u64>) -> u64 {
    match before {
        Some(shown) if shown == card.frame => {
            if since != NEVER {
                return since;
            }
            match frame {
                Some(frame) => frame,
                None => NEVER,
            }
        }
        _ => NEVER,
    }
}

/// Whether a card seen at game frame `frame` keeps the pacing on: one the
/// game's scenes show (`scene`), and not stood at one frame for more than
/// [`STUCK_FRAMES`] since game frame `since`.
const fn paces(scene: bool, since: u64, frame: u64) -> bool {
    scene && (since == NEVER || frame.saturating_sub(since) <= STUCK_FRAMES)
}

/// Whether the pacing is on at game frame `frame`, a card last having
/// played at `card` and the session's frames `spent` or not.
const fn armed(frame: u64, card: u64, spent: bool) -> bool {
    !spent && card != NEVER && frame >= card && frame - card <= ARMED_FRAMES
}

/// The step a timeline moves when `asked` is the picker's own and the
/// pacing is `on`: at most [`STEP`], a step of nothing left as it is.
fn paced_step(asked: f32, on: bool) -> f32 {
    if on && asked > STEP { STEP } else { asked }
}

/// The `N` bytes at `address`, read through the guarded copy; `None` at no
/// address or when they cannot be read.
fn bytes<const N: usize>(address: usize) -> Option<[u8; N]> {
    let mut out = [0_u8; N];
    (address != 0 && ravana_sys::safe::read(address, &mut out)).then_some(out)
}

/// The four-byte word at `address`.
fn word(address: usize) -> Option<u32> {
    bytes::<4>(address).map(u32::from_le_bytes)
}

/// The game's frame count now.
fn frame_count() -> Option<u64> {
    word(FRAME_COUNT_AT.load(Ordering::Relaxed)).map(u64::from)
}

/// The card the slot at `slot` holds, when its movie is a card playing.
fn card_of(slot: usize) -> Option<Card> {
    let kind = u16::from_le_bytes(bytes::<2>(slot.checked_add(SLOT_TYPE)?)?);
    let player = usize::try_from(u64::from_le_bytes(bytes::<8>(
        slot.checked_add(SLOT_PLAYER)?,
    )?))
    .ok()?;
    let [state] = bytes::<1>(player.checked_add(PLAYER_STATE)?)?;
    if !is_card(kind, state) {
        return None;
    }
    let read = |base: usize, offset: usize| base.checked_add(offset).and_then(word).unwrap_or(0);
    Some(Card {
        hash: read(slot, SLOT_HASH),
        kind,
        frame: read(player, PLAYER_FRAME),
        frames: read(player, PLAYER_FRAMES),
    })
}

/// Tells `card` playing the first time it is seen: the timelines wait for a
/// card a scene shows (`scene`) and keep their pace for any other movie.
fn tell_plays(cards: &mut Cards, card: Card, scene: bool) {
    if cards.told.contains(&(card.kind, card.hash)) {
        return;
    }
    cards.told.push((card.kind, card.hash));
    if scene {
        tracing::info!(target: "host", hash = format_args!("{:#010x}", card.hash), kind = card.kind, frames = card.frames, "a movie card plays; timelines wait for it (RAVANA_TITLE_PACE)");
    } else {
        tracing::info!(target: "host", hash = format_args!("{:#010x}", card.hash), kind = card.kind, frames = card.frames, "a movie plays outside the game's scenes; timelines keep their pace (RAVANA_TITLE_PACE)");
    }
}

/// Notes the slot at `slot` as the movie thread updates it: a card playing
/// is told the first time, and keeps the pacing on when a scene shows it
/// and it has not stood at one frame for more than [`STUCK_FRAMES`]; a
/// card that stopped is told with the frame it reached.
fn note(slot: usize) {
    let card = card_of(slot);
    let scene = card.is_some_and(|card| crate::title_sync::scene_card(card.hash));
    let frame = frame_count();
    let mut cards = CARDS.lock().unwrap_or_else(PoisonError::into_inner);
    let at = cards
        .playing
        .iter()
        .position(|playing| playing.slot == slot);
    let since = match (card, at) {
        (Some(card), Some(at)) if cards.playing[at].card.hash == card.hash => {
            let entry = &mut cards.playing[at];
            let before = entry.card.frame;
            entry.card = card;
            entry.still_since = still_since(entry.still_since, Some(before), card, frame);
            entry.still_since
        }
        (Some(card), Some(at)) => {
            let entry = Playing {
                slot,
                card,
                still_since: NEVER,
            };
            let last = std::mem::replace(&mut cards.playing[at], entry).card;
            tracing::info!(target: "host", hash = format_args!("{:#010x}", last.hash), kind = last.kind, frame = last.frame, frames = last.frames, "a movie card stopped, its slot taken by the next (RAVANA_TITLE_PACE)");
            tell_plays(&mut cards, card, scene);
            entry.still_since
        }
        (Some(card), None) => {
            let entry = Playing {
                slot,
                card,
                still_since: NEVER,
            };
            tell_plays(&mut cards, card, scene);
            cards.playing.push(entry);
            entry.still_since
        }
        (None, Some(at)) => {
            let last = cards.playing.swap_remove(at).card;
            tracing::info!(target: "host", hash = format_args!("{:#010x}", last.hash), kind = last.kind, frame = last.frame, frames = last.frames, "a movie card stopped (RAVANA_TITLE_PACE)");
            NEVER
        }
        (None, None) => NEVER,
    };
    if let (Some(card), Some(frame)) = (card, frame)
        && paces(scene, since, frame)
    {
        cards.pacing = Some(card);
        CARD.store(frame, Ordering::Relaxed);
    }
}

/// A function of the game's that takes at most four arguments, all in
/// registers.
type Four = extern "system" fn(u64, u64, u64, u64) -> u64;

/// The clock picker: its clock's kind, the caller's own step, and two
/// registers more.
type Clock = extern "system" fn(u64, f32, u64, u64) -> f32;

/// Around the movie thread's slot update: the slot noted, the update as it
/// was, then the slot handed to the cards' tracker with the update's time.
extern "system" fn slot_update(slot: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    let held = usize::try_from(slot).unwrap_or(0);
    seen(held);
    note(held);
    let at = ORIGINALS[SLOT].load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, Four>(at) };
    let began = std::time::Instant::now();
    let result = original(slot, rdx, r8, r9);
    crate::title_sync::slot_seen(held, began.elapsed());
    result
}

/// Counts a frame paced at game frame `frame`, whose step asked was
/// `asked`: once a frame, the session's frames spent at [`BUDGET`].
fn count(frame: u64, asked: f32) {
    LARGEST.fetch_max(asked.to_bits(), Ordering::Relaxed);
    if LAST_PACED.swap(frame, Ordering::Relaxed) == frame {
        return;
    }
    SECOND_PACED.fetch_add(1, Ordering::Relaxed);
    if PACED.fetch_add(1, Ordering::Relaxed) + 1 >= BUDGET && !SPENT.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "host", frames = BUDGET, "the movie cards' pacing spent its frames for the session and stops (RAVANA_TITLE_PACE)");
    }
}

/// In place of the timelines' clock picker: its step, nothing while
/// `RAVANA_HOLD` holds every timeline still or `RAVANA_FREEZE` the whole
/// world, else held to a thirtieth of a second while a card plays, or
/// always with `RAVANA_STEP_CAP`.
extern "system" fn clock_step(kind: u64, custom: f32, r8: u64, r9: u64) -> f32 {
    let at = ORIGINALS[CLOCK].load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, Clock>(at) };
    let asked = original(kind, custom, r8, r9);
    if held() || crate::world_freeze::holding() {
        return 0.0;
    }
    let frame = frame_count().unwrap_or(0);
    let on = STEP_CAP.on()
        || armed(
            frame,
            CARD.load(Ordering::Relaxed),
            SPENT.load(Ordering::Relaxed),
        );
    let step = paced_step(asked, on);
    if step < asked {
        count(frame, asked);
    }
    step
}

/// The line each meter second it paced: the frames paced, the largest step
/// asked and the one given, in milliseconds, and the card that kept the
/// pacing on, with its frame.
fn speak(_frames: u64, _long: bool) {
    let paced = SECOND_PACED.swap(0, Ordering::Relaxed);
    let largest = f32::from_bits(LARGEST.swap(0, Ordering::Relaxed));
    if paced == 0 {
        return;
    }
    let card = CARDS.lock().unwrap_or_else(PoisonError::into_inner).pacing;
    let (hash, kind, frame, frames) = card.map_or((0, 0, 0, 0), |card| {
        (card.hash, card.kind, card.frame, card.frames)
    });
    tracing::info!(
        target: "host",
        paced,
        largest_ms = format_args!("{:.1}", largest * 1_000.0),
        given_ms = format_args!("{:.1}", STEP * 1_000.0),
        hash = format_args!("{hash:#010x}"),
        kind,
        frame,
        frames,
        "timelines held for a movie card, a second (RAVANA_TITLE_PACE)"
    );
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
            tracing::warn!(target: "host", name, %error, "could not be taken over; the movie cards are not paced");
            false
        }
    }
}

/// Puts the pacing in place in the image at `base` whose executable hashes
/// to `build`, with `RAVANA_TITLE_PACE=1`: the slot update and the clock
/// picker, with the picker's one call, checked first, and neither taken
/// over when one differs. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !TITLE_PACE.on() {
        return;
    }
    let Some(cards): Option<MovieCards> = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.movie_cards)
    else {
        tracing::info!(target: "host", "this build is unknown to Ravana; its movie cards are not paced (RAVANA_TITLE_PACE)");
        return;
    };
    if let Some(offset) = cards.verify(base, patch::holds) {
        tracing::warn!(target: "host", offset = format_args!("{offset:#x}"), "the game's movie slots or timelines differ from the known build's; its movie cards are not paced");
        return;
    }
    FRAME_COUNT_AT.store(base + cards.frame_count, Ordering::Release);
    if place_hook(
        base,
        "the movie slot update",
        cards.slot_update,
        slot_update as *const () as usize,
        SLOT,
    ) && place_hook(
        base,
        "the timelines' clock picker",
        cards.clock_step,
        clock_step as *const () as usize,
        CLOCK,
    ) {
        ravana_graphics::output::meter::add_speaker(speak);
        tracing::info!(target: "host", step_ms = format_args!("{:.1}", STEP * 1_000.0), "timelines wait for the movie cards, at most a thirtieth of a second a frame while one plays (RAVANA_TITLE_PACE)");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Card, NEVER, STEP, STUCK_FRAMES, armed, hold_of, is_card, paced_step, paces, still_since,
        within,
    };

    /// A card of 300 frames showing `frame`.
    const fn card(frame: u32) -> Card {
        Card {
            hash: 0x45DF_4169,
            kind: 43,
            frame,
            frames: 300,
        }
    }

    /// The game frame a card was first seen standing is kept while it shows
    /// the same frame, its last, its start or none, and forgotten when it
    /// moves; a card first seen, or an unknown game frame, notes nothing.
    /// A scene's card that stood at its start, frame 2 of 1,088, held every
    /// timeline for the rest of a mission before this.
    #[test]
    fn a_card_standing_still_is_timed_from_its_first_sight() {
        assert_eq!(still_since(NEVER, Some(300), card(300), Some(1_000)), 1_000);
        assert_eq!(still_since(1_000, Some(300), card(300), Some(1_050)), 1_000);
        assert_eq!(still_since(NEVER, Some(2), card(2), Some(1_000)), 1_000);
        assert_eq!(
            still_since(NEVER, Some(u32::MAX), card(u32::MAX), Some(1_000)),
            1_000
        );
        assert_eq!(still_since(1_000, Some(120), card(121), Some(1_060)), NEVER);
        assert_eq!(still_since(NEVER, None, card(300), Some(1_000)), NEVER);
        assert_eq!(still_since(NEVER, Some(300), card(300), None), NEVER);
        assert!(!paces(
            true,
            still_since(1_000, Some(2), card(2), Some(1_091)),
            1_091
        ));
    }

    /// Only a card the game's scenes show keeps the pacing on, at its last
    /// frame for at most the frames allowed; a movie the movie system plays
    /// by itself never does, whether it moves or stands at its end.
    #[test]
    fn only_the_scenes_cards_keep_the_pacing_on() {
        assert!(paces(true, NEVER, 5_000));
        assert!(paces(true, 5_000, 5_000 + STUCK_FRAMES));
        assert!(!paces(true, 5_000, 5_000 + STUCK_FRAMES + 1));
        assert!(!paces(false, NEVER, 5_000));
        assert!(!paces(false, 5_000, 5_001));
    }

    /// A movie is a card while its player stands asked for through
    /// playing, unless it is a screen in the world or a texture kept in
    /// time.
    #[test]
    fn cards_are_movies_playing_but_screens_and_timed_textures() {
        assert!(is_card(44, 9));
        assert!(is_card(43, 1));
        assert!(!is_card(44, 0));
        assert!(!is_card(44, 10));
        assert!(!is_card(14, 9));
        assert!(!is_card(37, 9));
    }

    /// The pacing is on for two frames after a card was noted, never before
    /// one was, and not once the session's frames are spent.
    #[test]
    fn the_pacing_follows_a_card_for_two_frames() {
        assert!(armed(100, 100, false));
        assert!(armed(102, 100, false));
        assert!(!armed(103, 100, false));
        assert!(!armed(99, 100, false));
        assert!(!armed(100, NEVER, false));
        assert!(!armed(100, 100, true));
    }

    /// While on, a step longer than a thirtieth of a second becomes one; a
    /// shorter step and a step of nothing stay; off, every step stays.
    #[test]
    fn steps_are_held_to_a_thirtieth_while_on() {
        assert!((paced_step(0.1, true) - STEP).abs() < f32::EPSILON);
        assert!((paced_step(0.02, true) - 0.02).abs() < f32::EPSILON);
        assert!(paced_step(0.0, true).abs() < f32::EPSILON);
        assert!((paced_step(0.1, false) - 0.1).abs() < f32::EPSILON);
    }

    /// A hold reads as a start and a length in seconds, and holds from its
    /// start up to, not at, its end; nothing else reads.
    #[test]
    fn holds_read_and_hold_their_seconds() {
        let hold = hold_of("98,6").unwrap();
        assert_eq!(hold, (98.0, 6.0));
        assert_eq!(hold_of(" 98.5 , 2 "), Some((98.5, 2.0)));
        assert_eq!(hold_of("98"), None);
        assert_eq!(hold_of("98,0"), None);
        assert_eq!(hold_of("-1,3"), None);
        assert!(!within(97.9, hold));
        assert!(within(98.0, hold));
        assert!(within(103.9, hold));
        assert!(!within(104.0, hold));
    }
}
