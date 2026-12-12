//! The sky watch's judge: a sky turning dark against its light a second or
//! more before, at once or over several frames, told with where it turned
//! dark, followed until it comes back or leaves the view; what is not a
//! dark sky; and how often it is told and kept.

use std::time::{Duration, Instant};

use super::{DROPS, Drawn, Event, Place, Seen, Side, SkyJudge, Tally};

/// The time between two frames, a thirtieth of a second.
const FRAME: Duration = Duration::from_millis(33);

/// A sky of `share` of the view at `sky`, the rest at `ground`.
const fn side(share: f32, sky: f32, ground: f32) -> Side {
    Side { share, sky, ground }
}

/// A frame `frame` showing `shown` and drawn as `drawn`, the upscaler
/// keeping its history.
fn seen(frame: u64, shown: Option<Side>, drawn: Option<Side>) -> Seen {
    Seen {
        frame,
        shown,
        drawn: drawn.map(|side| Drawn {
            side,
            motion_bad: 0,
            motion_most: 4.0,
            colour_bad: 0,
            reset: false,
        }),
        exposure: Some(1.0),
        dropped: [0; DROPS],
        blank: 1,
    }
}

/// A lit afternoon: a third of the view sky at 0.6 shown and 4.0 drawn,
/// the street at 0.3 shown and 1.5 drawn.
fn afternoon(frame: u64) -> Seen {
    seen(
        frame,
        Some(side(0.33, 0.6, 0.3)),
        Some(side(0.33, 4.0, 1.5)),
    )
}

/// Feeds `frames` to `judge`, one every [`FRAME`] from `start`, the frame
/// numbers counting from `first`; every event told, with the frame it came
/// with.
fn fed(judge: &mut SkyJudge, start: Instant, first: u64, frames: &[Seen]) -> Vec<(u64, Event)> {
    let mut events = Vec::new();
    for (step, frame) in (0_u32..).zip(frames) {
        let numbered = Seen {
            frame: first + u64::from(step),
            ..*frame
        };
        if let Some(event) = judge.judge(numbered, start + FRAME * step, true) {
            events.push((numbered.frame, event));
        }
    }
    events
}

/// The place a fall among `events` was told at, and the frame; none for
/// none.
fn fell_at(events: &[(u64, Event)]) -> Option<(u64, Place)> {
    events.iter().find_map(|(frame, event)| match event {
        Event::Fell(fall) => Some((*frame, fall.place)),
        Event::Ended(_) => None,
    })
}

/// Ninety lit frames, three seconds of an afternoon.
fn lit_frames() -> Vec<Seen> {
    (0..90).map(afternoon).collect()
}

/// A sky fading to black over ten frames in the picture the game drew and
/// in the one shown, each frame seven tenths of the last, the street lit
/// all the while, is told as turning dark before the upscaler once three
/// frames in a row hold a fifth or less of its light a second before; the
/// three-frame test the frame watch made would never have told it, as no
/// frame is a fifth of the three before it. It comes back once its sky
/// regains half its light, told with the frames it stayed dark.
#[test]
fn a_sky_fading_to_black_is_told_where_it_turned_dark() {
    let start = Instant::now();
    let mut frames = lit_frames();
    frames.extend((1..=30).map(|step| {
        let kept = 0.7_f32.powi(step.min(10));
        seen(
            0,
            Some(side(0.33, 0.6 * kept, 0.3)),
            Some(side(0.33, 4.0 * kept, 1.5)),
        )
    }));
    frames.extend((0..10).map(afternoon));
    let mut judge = SkyJudge::default();
    let events = fed(&mut judge, start, 1, &frames);
    let (frame, place) = fell_at(&events).unwrap();
    assert_eq!(place, Place::Drawn);
    assert_eq!(frame, 90 + 7);
    let Event::Fell(fall) = &events[0].1 else {
        panic!("{events:?}");
    };
    assert!(fall.say && fall.capture);
    assert!((fall.shown_before.unwrap().sky - 0.6).abs() < 1e-4);
    assert!((fall.drawn_before.unwrap().sky - 4.0).abs() < 1e-4);
    assert_eq!(fall.resets, 0);
    let Some((back_at, Event::Ended(ended))) = events.get(1) else {
        panic!("{events:?}");
    };
    assert!(ended.back);
    assert_eq!(*back_at, 90 + 30 + 1);
    assert_eq!(ended.frames, 30 + 1 - 7);
    assert_eq!(events.len(), 2);
}

/// A sky the game drew lit that turns black in the picture shown is told
/// as turning dark after the upscaler: against its light a second before,
/// and, right after a restart of the upscaler's history, where there is
/// nothing before to set it against, against the street in the same
/// frames, the game's own sky lit against its street.
#[test]
fn a_sky_drawn_lit_and_shown_dark_is_the_upscalers() {
    let start = Instant::now();
    let mut frames = lit_frames();
    frames.extend((0..5).map(|_| seen(0, Some(side(0.33, 0.01, 0.3)), Some(side(0.33, 4.0, 1.5)))));
    let events = fed(&mut SkyJudge::default(), start, 1, &frames);
    assert_eq!(fell_at(&events), Some((90 + 3, Place::Upscaled)));
    let mut restarted: Vec<Seen> = (0..5)
        .map(|_| seen(0, Some(side(0.33, 0.01, 0.3)), Some(side(0.33, 4.0, 1.5))))
        .collect();
    if let Some(drawn) = restarted[0].drawn.as_mut() {
        drawn.reset = true;
    }
    let events = fed(&mut SkyJudge::default(), start, 1, &restarted);
    assert_eq!(fell_at(&events), Some((3, Place::Upscaled)));
}

/// Where the picture the game drew was not read, as under FSR, a sky
/// turning black in the picture shown is told as such; and a sky the game
/// drew dark that the picture shown keeps lit is told as the drawn one's
/// alone.
#[test]
fn a_sky_read_on_one_side_only_says_so() {
    let start = Instant::now();
    let mut frames: Vec<Seen> = (0..90)
        .map(|frame| seen(frame, Some(side(0.33, 0.6, 0.3)), None))
        .collect();
    frames.extend((0..4).map(|_| seen(0, Some(side(0.33, 0.02, 0.3)), None)));
    let events = fed(&mut SkyJudge::default(), start, 1, &frames);
    assert_eq!(fell_at(&events), Some((90 + 3, Place::Shown)));
    let mut frames = lit_frames();
    frames.extend((0..4).map(|_| seen(0, Some(side(0.33, 0.6, 0.3)), Some(side(0.33, 0.1, 1.5)))));
    let events = fed(&mut SkyJudge::default(), start, 1, &frames);
    assert_eq!(fell_at(&events), Some((90 + 3, Place::DrawnOnly)));
}

/// Not a dark sky: one keeping more than a fifth of its light; one leaving
/// the view, as when the camera looks down or drives into a tunnel; the
/// whole picture fading to black, the street with it; a night sky never
/// lit; two dark frames alone; a sky with too little of the view; and a
/// sky dark against frames before a restart of the upscaler's history,
/// where the game drew it dark too.
#[test]
fn what_is_not_a_dark_sky() {
    let start = Instant::now();
    let after = |frames: &[Seen]| {
        let mut all = lit_frames();
        all.extend_from_slice(frames);
        fell_at(&fed(&mut SkyJudge::default(), start, 1, &all))
    };
    let dim = seen(0, Some(side(0.33, 0.15, 0.3)), Some(side(0.33, 1.0, 1.5)));
    assert_eq!(after(&[dim; 6]), None);
    let looked_down = seen(0, Some(side(0.2, 0.0, 0.3)), Some(side(0.2, 0.0, 1.5)));
    assert_eq!(after(&[looked_down; 6]), None);
    let faded = seen(0, Some(side(0.33, 0.0, 0.01)), Some(side(0.33, 0.0, 0.05)));
    assert_eq!(after(&[faded; 6]), None);
    let dark = seen(0, Some(side(0.33, 0.0, 0.3)), Some(side(0.33, 0.0, 1.5)));
    assert_eq!(after(&[dark, dark]), None);
    let night: Vec<Seen> = (0..96)
        .map(|frame| {
            seen(
                frame,
                Some(side(0.33, 0.005, 0.2)),
                Some(side(0.33, 0.02, 1.0)),
            )
        })
        .collect();
    assert_eq!(
        fell_at(&fed(&mut SkyJudge::default(), start, 1, &night)),
        None
    );
    let small: Vec<Seen> = (0..96)
        .map(|frame| {
            let sky = if frame < 90 { 0.6 } else { 0.0 };
            seen(
                frame,
                Some(side(0.03, sky, 0.3)),
                Some(side(0.03, sky, 1.5)),
            )
        })
        .collect();
    assert_eq!(
        fell_at(&fed(&mut SkyJudge::default(), start, 1, &small)),
        None
    );
    let mut cut = vec![dark; 6];
    if let Some(drawn) = cut[0].drawn.as_mut() {
        drawn.reset = true;
    }
    assert_eq!(after(&cut), None);
}

/// A dark sky followed until it leaves the view is told as having left it,
/// not as back; no other fall is judged while it is followed.
#[test]
fn a_dark_sky_leaving_the_view_ends_it() {
    let start = Instant::now();
    let mut frames = lit_frames();
    let dark = seen(0, Some(side(0.33, 0.0, 0.3)), Some(side(0.33, 0.0, 1.5)));
    frames.extend([dark; 10]);
    frames.push(seen(
        0,
        Some(side(0.1, 0.0, 0.3)),
        Some(side(0.1, 0.0, 1.5)),
    ));
    let events = fed(&mut SkyJudge::default(), start, 1, &frames);
    assert_eq!(events.len(), 2);
    let Some((frame, Event::Ended(ended))) = events.get(1) else {
        panic!("{events:?}");
    };
    assert!(!ended.back);
    assert_eq!(*frame, 90 + 11);
    assert_eq!(ended.place, Place::Drawn);
}

/// Falls are told at most once every five seconds, those between counted
/// with the next told; with keeping allowed, a frame is kept whole for a
/// fall told at most once a minute and ten times a session, and none
/// without it.
#[test]
fn falls_are_told_and_kept_sparingly() {
    let start = Instant::now();
    let mut judge = SkyJudge::default();
    let dark = seen(0, Some(side(0.33, 0.0, 0.3)), Some(side(0.33, 0.0, 1.5)));
    let mut cycle = lit_frames();
    cycle.extend([dark; 3]);
    cycle.extend((0..3).map(afternoon));
    let mut told = Vec::new();
    for round in 0..30_u32 {
        let at = start + Duration::from_secs(4 * u64::from(round));
        let events = fed(&mut judge, at, u64::from(round) * 200, &cycle);
        for (_, event) in events {
            if let Event::Fell(fall) = event {
                told.push((round, fall.say, fall.unsaid, fall.capture));
            }
        }
    }
    assert_eq!(told.len(), 30);
    assert!(told[0].1 && told[0].3);
    assert!(!told[1].1);
    assert_eq!(told[2], (2, true, 1, false));
    let kept = told.iter().filter(|(_, _, _, kept)| *kept).count();
    assert_eq!(kept, 2);
    let mut unkept = SkyJudge::default();
    let mut frames = lit_frames();
    frames.extend([dark; 3]);
    let mut events = Vec::new();
    for (step, frame) in (0_u32..).zip(&frames) {
        events.extend(unkept.judge(*frame, start + FRAME * step, false));
    }
    let [Event::Fell(fall)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert!(fall.say && !fall.capture);
}

/// Once a minute the judge hands over what it read since: the frames,
/// those with a sky shown and drawn, and the sky darkest against the rest
/// of its picture on each side with its frame, a picture holding too little
/// sky or an unlit rest left out; then it starts again.
#[test]
fn what_was_read_is_tallied_once_a_minute() {
    let start = Instant::now();
    let mut judge = SkyJudge::default();
    assert_eq!(judge.tally(start), None);
    let frames = [
        afternoon(1),
        seen(2, Some(side(0.33, 0.3, 0.3)), None),
        seen(3, Some(side(0.02, 0.0, 0.3)), Some(side(0.33, 1.0, 2.0))),
        seen(4, Some(side(0.33, 0.0, 0.001)), Some(side(0.33, 8.0, 2.0))),
    ];
    for frame in frames {
        judge.judge(frame, start, false);
    }
    assert_eq!(judge.tally(start + Duration::from_secs(30)), None);
    let tally = judge.tally(start + Duration::from_secs(61)).unwrap();
    assert_eq!(
        tally,
        Tally {
            frames: 4,
            shown: 3,
            drawn: 3,
            darkest_shown: Some((1.0, 2)),
            darkest_drawn: Some((0.5, 3)),
        }
    );
    assert_eq!(judge.tally(start + Duration::from_secs(62)), None);
    assert_eq!(
        judge.tally(start + Duration::from_secs(122)),
        Some(Tally::default())
    );
}
