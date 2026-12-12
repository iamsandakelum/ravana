//! The sky watch, `RAVANA_SKY_WATCH`, on unless 0. Every frame the game
//! upscales has its sky read twice on the card, by one group of threads
//! each, never waited for: in the picture the game drew, at its upscale
//! call, from the depth, colour and motion vectors the upscaler reads
//! ([`crate::upscale::sky_probe`]), and in the picture shown, at its
//! present, by the frame watch's programs ([`super::frame_watch`]). The
//! sky is the points whose depth is the far plane's. A sky that turns dark
//! while it keeps its share of the view and the rest of the picture keeps
//! its light, against its light one to three seconds before with no
//! restart of the upscaler's history since, or one the game drew lit that
//! is dark in the picture shown, is told in one warning: where it turned
//! dark, before the upscaler or after it, each picture's sky and rest
//! before and now, the motion vectors and colours at the sky's points, the
//! exposure, the upscaler's restarts, the calls dropped by why since and
//! the texture slots showing nothing. A line follows when it comes back or
//! leaves the view, with how long it stayed dark. With
//! `RAVANA_FRAME_WATCH=1` the frame after next is kept whole besides, once
//! a minute at most. Once a minute a line tallies the frames read, those
//! whose pictures held a sky, and the sky darkest against the rest of its
//! picture on each side, so a session's log shows what the watch saw.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

#[cfg(test)]
mod tests;

/// Whether skies are watched: `RAVANA_SKY_WATCH`, on unless 0.
static SKY_WATCH: Flag = Flag::new("RAVANA_SKY_WATCH", Rule::OnUnlessZero);

/// Whether skies are watched.
pub fn on() -> bool {
    SKY_WATCH.on()
}

/// The calls dropped are told by these many whys.
const DROPS: usize = crate::draw::drops::SPOKEN.len();

/// The least share of the points a sky holds to be one.
const SKY_LEAST: f32 = 0.05;

/// The least light a lit sky has on average.
const SKY_LIT: f32 = 0.01;

/// The least light the rest of a lit picture has on average.
const GROUND_LIT: f32 = 0.005;

/// The share of its points before that a sky still in view keeps.
const SHARE_HOLDS: f32 = 0.75;

/// The share of its points before below which a dark sky left the view.
const SHARE_GONE: f32 = 0.5;

/// The most of its light before a sky that turned dark keeps.
const FALLEN: f32 = 0.2;

/// The least of its light before the rest of the picture keeps while its
/// sky turns dark.
const GROUND_HOLDS: f32 = 0.4;

/// The least share of the rest's light a sky the game drew holds to be lit
/// against it.
const DRAWN_AGAINST: f32 = 0.5;

/// The most share of the rest's light the sky shown holds to be dark
/// against it.
const SHOWN_AGAINST: f32 = 0.1;

/// The share of the light it was judged against that a dark sky regains
/// to be back.
const BACK: f32 = 0.5;

/// The frames in a row a sky is dark in before it is told.
const RECENT: usize = 3;

/// The readings the light before is taken from, at least.
const LEAST_BEFORE: usize = 5;

/// How long before a frame the readings the light before is taken from
/// end.
const BEFORE_NEAR: Duration = Duration::from_secs(1);

/// How long before a frame they begin; readings older than this are let
/// go.
const BEFORE_FAR: Duration = Duration::from_secs(3);

/// The least time between two warnings.
const SAY_GAP: Duration = Duration::from_secs(5);

/// The least time between two frames kept whole.
const CAPTURE_GAP: Duration = Duration::from_mins(1);

/// The most frames kept whole in a session.
const MOST_CAPTURES: u32 = 10;

/// How often what was read is tallied in a line.
const TALLY_EVERY: Duration = Duration::from_mins(1);

/// One picture's sky: the share of the points read that are sky, and the
/// light of the sky's points and of the others on average.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Side {
    /// The share of the points that are sky.
    pub(crate) share: f32,
    /// The sky's light on average.
    pub(crate) sky: f32,
    /// The rest's light on average.
    pub(crate) ground: f32,
}

impl Side {
    /// Whether it holds a sky: at least [`SKY_LEAST`] of the points.
    fn holds(&self) -> bool {
        self.share >= SKY_LEAST
    }

    /// Whether it shows a lit sky: one it holds at [`SKY_LIT`] or more.
    fn lit(&self) -> bool {
        self.holds() && self.sky >= SKY_LIT
    }

    /// Whether, against `before`, a lit sky, it shows that sky dark: as
    /// much of the view at least as [`SHARE_HOLDS`] of before's, at most
    /// [`FALLEN`] of its light, the rest of the picture still lit at
    /// [`GROUND_HOLDS`] of its light or more.
    fn fell_from(&self, before: &Self) -> bool {
        before.lit()
            && self.holds()
            && self.share >= SHARE_HOLDS * before.share
            && self.sky <= FALLEN * before.sky
            && self.ground >= GROUND_LIT
            && self.ground >= GROUND_HOLDS * before.ground
    }

    /// The mean of `sides`; none for none.
    #[expect(clippy::cast_precision_loss, reason = "a few seconds of frames")]
    fn mean(sides: &[Self]) -> Option<Self> {
        if sides.is_empty() {
            return None;
        }
        let count = sides.len() as f32;
        let sum = sides.iter().fold(Self::default(), |sum, side| Self {
            share: sum.share + side.share,
            sky: sum.sky + side.sky,
            ground: sum.ground + side.ground,
        });
        Some(Self {
            share: sum.share / count,
            sky: sum.sky / count,
            ground: sum.ground / count,
        })
    }
}

/// The picture the game drew, read at its upscale call: its sky, at the
/// sky's points the motion vectors that are not finite, the longest of the
/// others in render pixels and the colours that are not finite, and
/// whether the upscaler started its history again with it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Drawn {
    /// Its sky.
    pub(crate) side: Side,
    /// The sky's points whose motion vector is not finite.
    pub(crate) motion_bad: u32,
    /// The longest finite motion vector at the sky's points, in render
    /// pixels.
    pub(crate) motion_most: f32,
    /// The sky's points whose colour is not finite.
    pub(crate) colour_bad: u32,
    /// Whether the upscaler started its history again.
    pub(crate) reset: bool,
}

/// A frame as the watch sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Seen {
    /// The title's frame.
    pub(crate) frame: u64,
    /// The sky of the picture shown, where the game's depth was read with
    /// it.
    pub(crate) shown: Option<Side>,
    /// The picture the game drew, where it was read at its upscale call.
    pub(crate) drawn: Option<Drawn>,
    /// The exposure the game drew its picture with, when known.
    pub(crate) exposure: Option<f32>,
    /// The calls dropped by why since the run began, as of its present.
    pub(crate) dropped: [u64; DROPS],
    /// The texture slots showing nothing, as of its present.
    pub(crate) blank: u64,
}

impl Seen {
    /// Whether the game drew its sky lit, against the rest of its picture
    /// too, and the picture shown holds that sky dark against its rest.
    fn lost_after(&self) -> bool {
        let drawn = self.drawn.is_some_and(|drawn| {
            drawn.side.lit() && drawn.side.sky >= DRAWN_AGAINST * drawn.side.ground
        });
        let shown = self.shown.is_some_and(|shown| {
            shown.holds() && shown.ground >= GROUND_LIT && shown.sky <= SHOWN_AGAINST * shown.ground
        });
        drawn && shown
    }
}

/// Where a sky turned dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// In the picture the game drew, before the upscaler.
    Drawn,
    /// After the upscaler: the game drew it lit.
    Upscaled,
    /// In the picture shown, the picture the game drew not read.
    Shown,
    /// In the picture the game drew, the one shown keeping it lit.
    DrawnOnly,
}

impl Place {
    /// What the warning says.
    const fn words(self) -> &'static str {
        match self {
            Self::Drawn => "the sky turned dark in the picture the game drew, before the upscaler",
            Self::Upscaled => "the sky turned dark after the upscaler: the game drew it lit",
            Self::Shown => {
                "the sky turned dark in the picture shown; the picture the game drew was not read"
            }
            Self::DrawnOnly => {
                "the sky turned dark in the picture the game drew; the picture shown kept it lit"
            }
        }
    }

    /// Its name in the lines.
    const fn name(self) -> &'static str {
        match self {
            Self::Drawn => "before the upscaler",
            Self::Upscaled => "after the upscaler",
            Self::Shown => "shown, drawn not read",
            Self::DrawnOnly => "drawn only",
        }
    }
}

/// The picture a dark sky is followed in until it comes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Followed {
    /// The picture shown.
    Shown,
    /// The picture the game drew.
    Drawn,
}

/// A sky that turned dark, followed until it comes back or leaves the
/// view.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Dark {
    /// Where it turned dark.
    place: Place,
    /// The picture it is followed in.
    followed: Followed,
    /// The light it is back at [`BACK`] of.
    against: f32,
    /// Its share of the view as it turned dark.
    share: f32,
    /// When it turned dark.
    since: Instant,
    /// The frame it turned dark in.
    frame: u64,
    /// Whether that was told.
    told: bool,
}

/// A sky that turned dark, as told.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Fall {
    /// Where.
    pub(crate) place: Place,
    /// The frame it was told in.
    pub(crate) now: Seen,
    /// The sky shown on average one to three seconds before.
    pub(crate) shown_before: Option<Side>,
    /// The sky drawn on average then.
    pub(crate) drawn_before: Option<Side>,
    /// The longest motion vector at the sky's points then, in render
    /// pixels.
    pub(crate) motion_before: Option<f32>,
    /// The oldest frame read then, whose drops, slots and exposure the
    /// warning sets against now.
    pub(crate) first: Seen,
    /// The upscaler's restarts among the frames held.
    pub(crate) resets: u32,
    /// Whether it is told now.
    pub(crate) say: bool,
    /// Falls not told since the last told.
    pub(crate) unsaid: u32,
    /// Whether the frame after next is kept whole for it.
    pub(crate) capture: bool,
}

/// A dark sky that came back or left the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Ended {
    /// Where it had turned dark.
    pub(crate) place: Place,
    /// Whether it came back; else it left the view.
    pub(crate) back: bool,
    /// The frames it stayed dark.
    pub(crate) frames: u64,
    /// How long it stayed dark.
    pub(crate) lasted: Duration,
    /// The frame it ended in.
    pub(crate) now: Seen,
}

/// What the watch read over a while: the frames, those whose picture shown
/// held a sky and those whose picture drawn was read holding one, and of
/// each the sky darkest against the rest of its picture, its light over
/// the rest's, with its frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Tally {
    /// The frames read.
    pub(crate) frames: u64,
    /// Those whose picture shown held a sky.
    pub(crate) shown: u64,
    /// Those whose picture drawn was read holding a sky.
    pub(crate) drawn: u64,
    /// The sky shown darkest against its rest, and its frame.
    pub(crate) darkest_shown: Option<(f32, u64)>,
    /// The sky drawn darkest against its rest, and its frame.
    pub(crate) darkest_drawn: Option<(f32, u64)>,
}

impl Tally {
    /// `self` with `seen` added.
    fn with(self, seen: &Seen) -> Self {
        let darker = |darkest: Option<(f32, u64)>, side: Option<Side>| {
            let Some(side) = side.filter(|side| side.holds() && side.ground >= GROUND_LIT) else {
                return darkest;
            };
            let against = side.sky / side.ground;
            match darkest {
                Some((least, _)) if least <= against => darkest,
                _ => Some((against, seen.frame)),
            }
        };
        let drawn = seen.drawn.map(|drawn| drawn.side);
        Self {
            frames: self.frames + 1,
            shown: self.shown + u64::from(seen.shown.is_some_and(|side| side.holds())),
            drawn: self.drawn + u64::from(drawn.is_some_and(|side| side.holds())),
            darkest_shown: darker(self.darkest_shown, seen.shown),
            darkest_drawn: darker(self.darkest_drawn, drawn),
        }
    }
}

/// What the watch has to tell of a frame.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Event {
    /// A sky turned dark.
    Fell(Box<Fall>),
    /// A dark sky came back or left the view.
    Ended(Ended),
}

/// Judges each frame read against the frames before it, and follows a sky
/// that turned dark until it comes back.
#[derive(Debug, Default)]
pub(crate) struct SkyJudge {
    /// The frames read in the last [`BEFORE_FAR`], oldest first, with when
    /// each was read.
    seen: VecDeque<(Instant, Seen)>,
    /// The sky followed while it is dark.
    dark: Option<Dark>,
    /// When a fall was last told.
    said_at: Option<Instant>,
    /// Falls not told since.
    unsaid: u32,
    /// Frames kept whole so far.
    captures: u32,
    /// When a frame was last kept whole.
    captured_at: Option<Instant>,
    /// What was read since the last tally.
    tally: Tally,
    /// When that tally began.
    tally_since: Option<Instant>,
}

impl SkyJudge {
    /// What was read since the last tally, taken once [`TALLY_EVERY`] has
    /// passed since it began at `now`.
    pub(crate) fn tally(&mut self, now: Instant) -> Option<Tally> {
        let since = *self.tally_since.get_or_insert(now);
        if now.saturating_duration_since(since) < TALLY_EVERY {
            return None;
        }
        self.tally_since = Some(now);
        Some(std::mem::take(&mut self.tally))
    }

    /// What `seen`, read at `now`, tells, if anything: a dark sky coming
    /// back or leaving the view, else a sky turning dark, told at most once
    /// every [`SAY_GAP`] and kept whole where `may_keep`, once a minute and
    /// ten times a session at most.
    pub(crate) fn judge(&mut self, seen: Seen, now: Instant, may_keep: bool) -> Option<Event> {
        self.tally = self.tally.with(&seen);
        self.seen.push_back((now, seen));
        while self
            .seen
            .front()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) > BEFORE_FAR)
        {
            self.seen.pop_front();
        }
        if let Some(dark) = self.dark {
            return self.follow(dark, &seen, now).map(Event::Ended);
        }
        let (place, followed, against, share) = self.fell(now)?;
        let fall = self.fall((place, seen), now, may_keep);
        self.dark = Some(Dark {
            place,
            followed,
            against,
            share,
            since: now,
            frame: seen.frame,
            told: fall.say,
        });
        Some(Event::Fell(Box::new(fall)))
    }

    /// The frames read one to three seconds before `now`.
    fn before(&self, now: Instant) -> Vec<&Seen> {
        self.seen
            .iter()
            .filter(|(at, _)| {
                let ago = now.saturating_duration_since(*at);
                (BEFORE_NEAR..=BEFORE_FAR).contains(&ago)
            })
            .map(|(_, seen)| seen)
            .collect()
    }

    /// The last [`RECENT`] frames read, oldest first; none until there are
    /// that many.
    fn recent(&self) -> Option<Vec<&Seen>> {
        let skip = self.seen.len().checked_sub(RECENT)?;
        Some(self.seen.iter().skip(skip).map(|(_, seen)| seen).collect())
    }

    /// Whether the side `side` takes of each frame turned dark in every
    /// one of `recent`, against its mean over `before`, of at least
    /// [`LEAST_BEFORE`] frames; that mean when it did.
    fn side_fell(
        before: &[&Seen],
        recent: &[&Seen],
        side: impl Fn(&Seen) -> Option<Side>,
    ) -> Option<Side> {
        let sides: Vec<Side> = before.iter().filter_map(|seen| side(seen)).collect();
        if sides.len() < LEAST_BEFORE {
            return None;
        }
        let mean = Side::mean(&sides)?;
        recent
            .iter()
            .all(|seen| side(seen).is_some_and(|now| now.fell_from(&mean)))
            .then_some(mean)
    }

    /// Whether the sky turned dark in the last [`RECENT`] frames read by
    /// `now`: where, the picture it is followed in, the light it is back
    /// at [`BACK`] of and its share of the view before. Against the frames
    /// one to three seconds before only where the upscaler kept its
    /// history all that time; a sky the game drew lit and the picture shown
    /// holds dark is judged whatever came before.
    fn fell(&self, now: Instant) -> Option<(Place, Followed, f32, f32)> {
        let recent = self.recent()?;
        let before = self.before(now);
        let calm = !self
            .seen
            .iter()
            .any(|(_, seen)| seen.drawn.is_some_and(|drawn| drawn.reset));
        let shown_side = |seen: &Seen| seen.shown;
        let drawn_side = |seen: &Seen| seen.drawn.map(|drawn| drawn.side);
        let shown = calm
            .then(|| Self::side_fell(&before, &recent, shown_side))
            .flatten();
        let drawn = calm
            .then(|| Self::side_fell(&before, &recent, drawn_side))
            .flatten();
        let lost = recent.iter().all(|seen| seen.lost_after());
        let drawn_lit = recent
            .iter()
            .all(|seen| seen.drawn.is_some_and(|drawn| drawn.side.lit()));
        let shown_now = recent.last().and_then(|seen| seen.shown);
        match (drawn, shown) {
            (Some(_), Some(shown)) => Some((Place::Drawn, Followed::Shown, shown.sky, shown.share)),
            (Some(drawn), None) if shown_now.is_some_and(|side| side.lit()) => {
                Some((Place::DrawnOnly, Followed::Drawn, drawn.sky, drawn.share))
            }
            (Some(drawn), None) => Some((Place::Drawn, Followed::Drawn, drawn.sky, drawn.share)),
            (None, Some(shown)) if drawn_lit => {
                Some((Place::Upscaled, Followed::Shown, shown.sky, shown.share))
            }
            (None, Some(shown)) => Some((Place::Shown, Followed::Shown, shown.sky, shown.share)),
            (None, None) if lost => {
                let now = shown_now?;
                Some((Place::Upscaled, Followed::Shown, now.ground, now.share))
            }
            (None, None) => None,
        }
    }

    /// The fall at `now` in `place`, told with `last`, the frame just read,
    /// as it is told: the frames before set against it, told unless one was
    /// told within [`SAY_GAP`], and kept whole where `may_keep` and the
    /// budget allows.
    fn fall(&mut self, (place, last): (Place, Seen), now: Instant, may_keep: bool) -> Fall {
        let before = self.before(now);
        let shown: Vec<Side> = before.iter().filter_map(|seen| seen.shown).collect();
        let drawn: Vec<Drawn> = before.iter().filter_map(|seen| seen.drawn).collect();
        let sides: Vec<Side> = drawn.iter().map(|drawn| drawn.side).collect();
        let motion_before = drawn.iter().map(|drawn| drawn.motion_most).reduce(f32::max);
        let resets = self
            .seen
            .iter()
            .filter(|(_, seen)| seen.drawn.is_some_and(|drawn| drawn.reset))
            .count();
        let first = self.seen.front().map_or(last, |(_, first)| *first);
        let say = self
            .said_at
            .is_none_or(|at| now.saturating_duration_since(at) >= SAY_GAP);
        let unsaid = if say {
            self.said_at = Some(now);
            std::mem::take(&mut self.unsaid)
        } else {
            self.unsaid += 1;
            0
        };
        let capture = say
            && may_keep
            && self.captures < MOST_CAPTURES
            && self
                .captured_at
                .is_none_or(|at| now.saturating_duration_since(at) >= CAPTURE_GAP);
        if capture {
            self.captures += 1;
            self.captured_at = Some(now);
        }
        Fall {
            place,
            now: last,
            shown_before: Side::mean(&shown),
            drawn_before: Side::mean(&sides),
            motion_before,
            first,
            resets: u32::try_from(resets).unwrap_or(u32::MAX),
            say,
            unsaid,
            capture,
        }
    }

    /// Follows `dark` into `seen`, read at `now`: ended when the picture it
    /// is followed in holds less than [`SHARE_GONE`] of its share or no sky,
    /// or its sky regained [`BACK`] of the light it is judged against;
    /// told when its fall was.
    fn follow(&mut self, dark: Dark, seen: &Seen, now: Instant) -> Option<Ended> {
        let side = match dark.followed {
            Followed::Shown => seen.shown,
            Followed::Drawn => seen.drawn.map(|drawn| drawn.side),
        }?;
        let gone = !side.holds() || side.share < SHARE_GONE * dark.share;
        let back = side.sky >= BACK * dark.against;
        if !(gone || back) {
            return None;
        }
        self.dark = None;
        dark.told.then(|| Ended {
            place: dark.place,
            back: back && !gone,
            frames: seen.frame.saturating_sub(dark.frame),
            lasted: now.saturating_duration_since(dark.since),
            now: *seen,
        })
    }
}

/// A sky in words: its share of the points, its light and the rest's on
/// average; `-` for none.
fn side_words(side: Option<Side>) -> String {
    side.map_or_else(
        || String::from("-"),
        |side| {
            format!(
                "{:.0}% sky {:.3} rest {:.3}",
                side.share * 100.0,
                side.sky,
                side.ground
            )
        },
    )
}

/// The motion vectors at the sky's points in words: the longest before and
/// now in render pixels, and those not finite now.
fn motion_words(before: Option<f32>, now: Option<Drawn>) -> String {
    now.map_or_else(
        || String::from("-"),
        |drawn| {
            format!(
                "longest {:.1} px (before {}), {} not finite",
                drawn.motion_most,
                before.map_or_else(|| String::from("-"), |most| format!("{most:.1}")),
                drawn.motion_bad
            )
        },
    )
}

/// The darkest sky of a tally in words: its light over the rest's and its
/// frame; `-` for none.
fn darkest_words(darkest: Option<(f32, u64)>) -> String {
    darkest.map_or_else(
        || String::from("-"),
        |(against, frame)| format!("{against:.3} at frame {frame}"),
    )
}

/// Tells `tally` in one line.
pub(crate) fn tell_tally(tally: &Tally) {
    tracing::info!(
        target: "host",
        frames = tally.frames,
        shown = tally.shown,
        drawn = tally.drawn,
        darkest_shown = %darkest_words(tally.darkest_shown),
        darkest_drawn = %darkest_words(tally.darkest_drawn),
        "skies read in the last minute: frames, those with a sky shown and with the sky the game drew read, and the darkest of each against the rest of its picture (RAVANA_SKY_WATCH)"
    );
}

/// Tells `event`: a fall in one warning when it is told, with the frame
/// kept whole, `kept`, where there is one; its end in one line.
pub(crate) fn tell(event: &Event, kept: Option<u64>) {
    match event {
        Event::Fell(fall) if fall.say => {
            let dropped = crate::draw::drops::dropped_words(&fall.first.dropped, &fall.now.dropped);
            tracing::warn!(
                target: "host",
                frame = fall.now.frame,
                place = fall.place.name(),
                shown_before = %side_words(fall.shown_before),
                shown = %side_words(fall.now.shown),
                drawn_before = %side_words(fall.drawn_before),
                drawn = %side_words(fall.now.drawn.map(|drawn| drawn.side)),
                sky_motion = %motion_words(fall.motion_before, fall.now.drawn),
                sky_colour_not_finite = fall.now.drawn.map_or(0, |drawn| drawn.colour_bad),
                upscaler_restarts = fall.resets,
                exposure_before = ?fall.first.exposure,
                exposure = ?fall.now.exposure,
                dropped = %dropped,
                blank_slots_before = fall.first.blank,
                blank_slots = fall.now.blank,
                kept = ?kept,
                unsaid = fall.unsaid,
                "{} (RAVANA_SKY_WATCH)",
                fall.place.words()
            );
        }
        Event::Fell(_) => {}
        Event::Ended(ended) => {
            let how = if ended.back {
                "the dark sky came back"
            } else {
                "the dark sky left the view"
            };
            tracing::info!(
                target: "host",
                frame = ended.now.frame,
                place = ended.place.name(),
                frames = ended.frames,
                seconds = format_args!("{:.1}", ended.lasted.as_secs_f32()),
                shown = %side_words(ended.now.shown),
                drawn = %side_words(ended.now.drawn.map(|drawn| drawn.side)),
                "{how} (RAVANA_SKY_WATCH)"
            );
        }
    }
}
