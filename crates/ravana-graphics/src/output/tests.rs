//! The output's tests: the spec's placement, frame meter and caption
//! cases, each with values of its own.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::caption::{self, caption};
use super::costs::{self, Cost, Part, Taken};
use super::fit::{Place, fit, whole, within};
use super::formats::{self, Plane, swap_family, swap_format, view_format};
use super::hold::{Hold, LONGEST};
use super::meter::{Figures, Handed, Meter, Second, Times, WAITING_MOST, start};
use super::places::{Checked, Drawn};
use super::plan::{CANNOT_PRESENT, Composer, Given, Overlay, Path, plan};
use crate::queue::present::Placement;

/// Spec 04 3.11.5: a picture is scaled to the largest size of its shape
/// the screen holds, rounded, centred with integer halves; a picture with
/// a side of 0 takes the whole screen; a side never falls below 1; only a
/// picture of the screen's size at the corner is shown whole.
#[test]
fn fits_pictures_into_screens() {
    let wider = fit((1600, 900), (2560, 1600));
    assert_eq!(
        wider,
        Place {
            left: 0,
            top: 80,
            width: 2560,
            height: 1440
        }
    );
    assert!(!whole((1600, 900), (2560, 1600), wider));
    let taller = fit((600, 800), (1000, 500));
    assert_eq!(
        taller,
        Place {
            left: 312,
            top: 0,
            width: 375,
            height: 500
        }
    );
    let thin = fit((900, 270), (90, 90));
    assert_eq!((thin.width, thin.height, thin.top), (90, 27, 31));
    let sliver = fit((5000, 1), (50, 50));
    assert_eq!((sliver.width, sliver.height), (50, 1));
    let empty = fit((0, 720), (1280, 720));
    assert_eq!(
        empty,
        Place {
            left: 0,
            top: 0,
            width: 1280,
            height: 720
        }
    );
    let same = fit((1280, 720), (1280, 720));
    assert!(whole((1280, 720), (1280, 720), same));
}

/// A plane of another shape than the picture's goes over it at its own,
/// the largest the picture's place holds, centred in it: a 16:9 interface
/// over a 21:9 scene between bars of the scene at its sides, over a 16:10
/// scene between bars above and below, a 21:9 one over a 16:9 scene the
/// other way, and over a picture placed apart from the screen's corner
/// from that place's corner. A plane of the picture's shape at any size,
/// one within one per cent of it and one with a side of 0 take the
/// picture's place itself.
#[test]
fn places_planes_of_another_shape_at_their_own() {
    let at = |left, top, width, height| Place {
        left,
        top,
        width,
        height,
    };
    let wide = at(0, 0, 3440, 1440);
    assert_eq!(within((3840, 2160), wide), at(440, 0, 2560, 1440));
    let tall = at(0, 0, 2560, 1600);
    assert_eq!(within((2560, 1440), tall), at(0, 80, 2560, 1440));
    let sixteen_nine = at(0, 0, 1920, 1080);
    assert_eq!(within((2520, 1080), sixteen_nine), at(0, 128, 1920, 823));
    let apart = fit((2560, 1080), (2560, 1600));
    assert_eq!(apart, at(0, 260, 2560, 1080));
    assert_eq!(within((1920, 1080), apart), at(320, 260, 1920, 1080));
    let shown = fit((2560, 1440), (2560, 1600));
    for plane in [(3840, 2160), (2560, 1440), (1920, 1080), (1280, 720)] {
        assert_eq!(within(plane, shown), shown, "{plane:?}");
    }
    let rounded = fit((2538, 1427), (2560, 1600));
    assert_eq!((rounded.width, rounded.height), (2560, 1439));
    assert_eq!(within((3840, 2160), rounded), rounded);
    assert_eq!(within((0, 1080), wide), wide);
}

/// Spec 04 3.11.7 and spec 03 3.16: each present after the first keeps
/// the milliseconds since the one before; a second after it began the
/// meter gives the count, median, 95th and 99th percentiles at index
/// round((n - 1) q) of the sorted intervals, the longest, and the frames
/// over 50 and 100 ms, those slow frames' holds, with the frames a second
/// and the milliseconds a frame, then starts again.
#[test]
fn meters_a_second_of_presents() {
    let start = Instant::now();
    let mut meter = Meter::new(start);
    let gaps = [
        40_u64, 40, 40, 40, 40, 40, 40, 40, 40, 40, 60, 40, 40, 140, 40, 40, 40, 40, 40, 40, 40, 40,
    ];
    let mut at = start;
    assert!(meter.present(at).is_none());
    let mut second = None;
    for gap in gaps {
        at += Duration::from_millis(gap);
        if let Some(spoken) = meter.present(at) {
            second = Some(spoken);
        }
    }
    let second = second.unwrap();
    let times = second.times;
    assert_eq!(times.frames, 22);
    assert!((times.median - 40.0).abs() < 1e-9);
    assert!((times.p95 - 60.0).abs() < 1e-9);
    assert!((times.p99 - 140.0).abs() < 1e-9);
    assert!((times.longest - 140.0).abs() < 1e-9);
    assert_eq!((times.over_50, times.over_100), (2, 1));
    let slow = second.slow.unwrap();
    assert_eq!(slow.frames, 2);
    assert!((slow.longest_ms - 140.0).abs() < 1e-9);
    assert_eq!(second.presents, 23);
    assert!((second.fps() - 23.0 / 1.0).abs() < 1e-9);
    assert!((second.milliseconds() - 1000.0 / 23.0).abs() < 1e-9);
    at += Duration::from_millis(50);
    assert!(meter.present(at).is_none());
}

/// Every sixtieth second carries the lows of play of its minute and since
/// the start; frames presented while `play` is off are left out of them.
#[test]
fn meters_the_lows_each_minute() {
    let start = Instant::now();
    let mut meter = Meter::new(start);
    let mut at = start;
    assert!(meter.present(at).is_none());
    let mut seconds = Vec::new();
    for frame in 0..(60 * 30 + 5) {
        meter.play = frame >= 30;
        at += Duration::from_micros(if frame % 50 == 49 { 80_000 } else { 33_000 });
        if let Some(second) = meter.present(at) {
            seconds.push(second);
        }
    }
    let minute = seconds
        .iter()
        .find_map(|second| second.lows.map(|lows| (second.number, lows)));
    let (number, lows) = minute.unwrap();
    assert_eq!(number, 60);
    assert_eq!(
        seconds
            .iter()
            .filter(|second| second.lows.is_some())
            .count(),
        1
    );
    assert_eq!(lows.left_out, 30);
    let told = lows.last.unwrap();
    assert_eq!(told, lows.session.unwrap());
    assert!(told.frames > 1500);
    assert!((told.low_1 - 1e6 / 80_000.0).abs() < 1e-9, "{}", told.low_1);
    assert!(told.fps > 28.0 && told.fps < 30.3, "{}", told.fps);
}

/// What the test's caption setter was given.
static SET: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());

/// Woken as the test's caption setter is given a caption.
static SET_MOVED: std::sync::Condvar = std::sync::Condvar::new();

/// Records a caption as set, waking a test waiting for one.
fn record(window: usize, text: &str) -> bool {
    SET.lock().unwrap().push((window, text.to_owned()));
    SET_MOVED.notify_all();
    true
}

/// Spec 04 3.11.7: the caption is the title's
/// name and Ravana's, then the frame rate without decimals, the
/// milliseconds a frame with one and the draws a frame, 0 while nothing
/// gives them; parked captions are set by the caption thread, the newest
/// replacing one not yet set: the two captions are parked while the
/// caption thread is held from setting any, so only the newer is set
/// however the threads are scheduled. Only the test's own window is
/// looked at, as another test's meter may park a caption of its own window
/// meanwhile, which then replaces the test's: parked again, at each half
/// second with none of the test's set, until one is.
#[test]
fn sets_the_caption_from_its_thread() {
    assert_eq!(
        caption(30.0, 33.3, 3408.0),
        "Americas | Ravana (30 fps, 33.3 ms/frame 3408 draws/frame)"
    );
    assert_eq!(
        caption(24.4, 41.0, 1234.4),
        "Americas | Ravana (24 fps, 41.0 ms/frame 1234 draws/frame)"
    );
    assert_eq!(
        caption(30.0, 33.3, 0.0),
        "Americas | Ravana (30 fps, 33.3 ms/frame 0 draws/frame)"
    );
    let window = 0x5A0;
    let ours = |set: &[(usize, String)]| -> Vec<String> {
        set.iter()
            .filter(|(at, _)| *at == window)
            .map(|(_, text)| text.clone())
            .collect()
    };
    caption::set_setter(record);
    let parking = caption::PARKING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    caption::park(window, 12.0, 83.3, 10.0);
    caption::park(window, 25.0, 40.0, 20.0);
    drop(parking);
    let waited = Instant::now();
    let mut held = SET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    while ours(&held).is_empty() && waited.elapsed() < Duration::from_secs(5) {
        let (back, timeout) = SET_MOVED
            .wait_timeout(held, Duration::from_millis(500))
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        held = back;
        if timeout.timed_out() && ours(&held).is_empty() {
            drop(held);
            caption::park(window, 25.0, 40.0, 20.0);
            held = SET
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
    let set = ours(&held);
    drop(held);
    let newest = "Americas | Ravana (25 fps, 40.0 ms/frame 20 draws/frame)";
    assert_eq!(set.last().map(String::as_str), Some(newest));
    assert!(set.iter().all(|text| text == newest));
}

/// A meter second numbered `number`, of 30 presents in a second.
fn second(number: u64) -> Second {
    Second {
        times: Times::default(),
        presents: 30,
        length: Duration::from_secs(1),
        number,
        lows: None,
        slow: None,
    }
}

/// Seconds handed with none spoken keep their order, the four newest
/// waiting: each handed past four leaves the oldest unspoken, counted.
#[test]
fn hands_the_newest_seconds_in_order() {
    let handed = Handed::new();
    for number in 1..=6 {
        handed.hand(&second(number), 0x60);
    }
    assert_eq!(handed.dropped(), 2);
    let taken: Vec<(u64, usize)> = (0..WAITING_MOST)
        .map(|_| {
            let (second, window) = handed.next();
            (second.number, window)
        })
        .collect();
    assert_eq!(taken, [(3, 0x60), (4, 0x60), (5, 0x60), (6, 0x60)]);
}

/// The seconds the test hands its meter's thread.
static TEST_HANDED: Handed = Handed::new();

/// What the test's speaker was given: the speaking thread's name, the
/// second's number and its window.
static SPOKEN: Mutex<Vec<(String, u64, usize)>> = Mutex::new(Vec::new());

/// Woken as the test's speaker speaks.
static SPOKEN_MOVED: std::sync::Condvar = std::sync::Condvar::new();

/// Whether the test's speaker may speak, set by the test once it has
/// handed every second.
static SPEAK_GATE: Mutex<bool> = Mutex::new(false);

/// Woken as the test opens its speaker's gate.
static SPEAK_GATE_MOVED: std::sync::Condvar = std::sync::Condvar::new();

/// The test's speaker: waits for its gate, then notes what it was given.
fn speak_noted(second: &Second, window: usize) {
    let mut open = SPEAK_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    while !*open {
        open = SPEAK_GATE_MOVED
            .wait(open)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    }
    drop(open);
    let name = std::thread::current().name().unwrap_or("").to_owned();
    SPOKEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((name, second.number, window));
    SPOKEN_MOVED.notify_all();
}

/// Serves the test's seconds with the test's speaker.
fn serve_noted() {
    TEST_HANDED.serve(speak_noted);
}

/// The meter's thread speaks each second handed to it, in order, on a
/// thread of its name, and handing waits for no speaking: the seconds are
/// all handed while the speaker is held back, and spoken once it is let
/// go.
#[test]
fn speaks_seconds_on_its_own_thread() {
    assert!(start("ravana-meter", serve_noted));
    for number in 1..=3 {
        TEST_HANDED.hand(&second(number), 0x70);
    }
    *SPEAK_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
    SPEAK_GATE_MOVED.notify_all();
    let waited = Instant::now();
    let mut spoken = SPOKEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    while spoken.len() < 3 && waited.elapsed() < Duration::from_secs(10) {
        spoken = SPOKEN_MOVED
            .wait_timeout(spoken, Duration::from_millis(100))
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0;
    }
    let expected: Vec<(String, u64, usize)> = (1..=3)
        .map(|number| (String::from("ravana-meter"), number, 0x70))
        .collect();
    assert_eq!(*spoken, expected);
    assert_eq!(TEST_HANDED.dropped(), 0);
}

/// A plane of `format`: two-dimensional, one slice, one sample, readable.
fn plane(format: u32) -> Plane {
    Plane {
        dimension: 3,
        slices: 1,
        samples: 1,
        flags: 0,
        format,
    }
}

/// Spec 04 3.11.4: the four back-buffer formats show the families of
/// bytes, reversed bytes, ten-bit and half-float textures, two planes
/// always bytes; a plane is drawn through its display type, typeless ones
/// mapped, and only a single-slice, single-sample texture shaders may read.
#[test]
fn picks_the_formats_shown() {
    assert_eq!(swap_family(29), Some(formats::BYTES));
    assert_eq!(swap_family(91), Some(formats::BYTES_REVERSED));
    assert_eq!(swap_family(25), Some(formats::TEN_BITS));
    assert_eq!(swap_family(12), Some(formats::HALF_FLOATS));
    assert_eq!(swap_family(2), None);
    assert_eq!(swap_format(24, true), Some(formats::BYTES));
    assert_eq!(swap_format(24, false), Some(formats::TEN_BITS));
    assert_eq!(view_format(&plane(27)), Some(formats::BYTES));
    assert_eq!(view_format(&plane(90)), Some(formats::BYTES_REVERSED));
    assert_eq!(view_format(&plane(67)), Some(67));
    assert_eq!(view_format(&plane(30)), None);
    assert_eq!(
        view_format(&Plane {
            slices: 6,
            ..plane(28)
        }),
        None
    );
    assert_eq!(
        view_format(&Plane {
            samples: 4,
            ..plane(28)
        }),
        None
    );
    assert_eq!(
        view_format(&Plane {
            flags: 0x8,
            ..plane(28)
        }),
        None
    );
    assert_eq!(
        view_format(&Plane {
            dimension: 4,
            ..plane(28)
        }),
        None
    );
}

/// What a single 1600x900 bytes picture on a 2560x1600 client is given.
fn given() -> Given {
    Given {
        picture: (1600, 900),
        format: 28,
        base_view: Some(28),
        overlay: Overlay::Absent,
        composer: Composer::Ready,
        chain: Some((2560, 1600, 28)),
        client: Some((2560, 1600)),
    }
}

/// Spec 04 3.11.3: a picture the screen's size is copied whole; a smaller
/// one is drawn scaled when the composer is there and can read it, else
/// copied at its own size; two drawable planes are composed, else the base
/// alone is shown; a new size or format resizes the swap chain; a format
/// with no family shows nothing.
#[test]
fn plans_each_present() {
    let scaled = plan(&given()).unwrap();
    assert_eq!(
        (scaled.path, scaled.resize, scaled.place.top),
        (Path::Scaled, false, 80)
    );
    let own = plan(&Given {
        composer: Composer::BeingMade,
        ..given()
    })
    .unwrap();
    assert_eq!(own.path, Path::AtOwnSize);
    let unreadable = plan(&Given {
        base_view: None,
        ..given()
    })
    .unwrap();
    assert_eq!(unreadable.path, Path::AtOwnSize);
    let whole = plan(&Given {
        picture: (2560, 1600),
        ..given()
    })
    .unwrap();
    assert_eq!(whole.path, Path::Whole);
    let composed = plan(&Given {
        overlay: Overlay::Drawable(87),
        format: 24,
        ..given()
    })
    .unwrap();
    assert_eq!(
        (composed.path, composed.format, composed.overlay_dropped),
        (Path::Composed, 28, false)
    );
    let pending = plan(&Given {
        overlay: Overlay::Drawable(87),
        composer: Composer::BeingMade,
        ..given()
    })
    .unwrap();
    assert_eq!(
        (pending.path, pending.overlay_dropped),
        (Path::AtOwnSize, true)
    );
    let blind = plan(&Given {
        overlay: Overlay::Undrawable,
        ..given()
    })
    .unwrap();
    assert_eq!((blind.path, blind.overlay_dropped), (Path::Scaled, true));
    let resized = plan(&Given {
        client: Some((1920, 1200)),
        ..given()
    })
    .unwrap();
    assert!(resized.resize);
    let minimised = plan(&Given {
        client: None,
        chain: None,
        ..given()
    })
    .unwrap();
    assert_eq!(
        (minimised.screen, minimised.path, minimised.resize),
        ((1600, 900), Path::Whole, true)
    );
    assert_eq!(
        plan(&Given {
            format: 2,
            ..given()
        }),
        Err(CANNOT_PRESENT)
    );
}

/// Spec 04 3.11.6: frames are held from the first present with at least
/// 64 host pipelines waiting, while that many wait and for at most 120 s,
/// and once frames show again the hold does not come back; with no count,
/// as on later starts, or fewer waiting, nothing is held.
#[test]
fn holds_frames_on_a_first_start() {
    let start = Instant::now();
    let mut hold = Hold::default();
    assert!(!hold.keeps(None, start));
    assert!(!hold.keeps(Some(63), start));
    assert!(hold.keeps(Some(1200), start));
    assert!(hold.keeps(Some(64), start + Duration::from_secs(60)));
    assert!(!hold.keeps(Some(10), start + Duration::from_secs(61)));
    assert!(!hold.keeps(Some(1200), start + Duration::from_secs(62)));
    let mut long = Hold::default();
    assert!(long.keeps(Some(500), start));
    assert!(long.keeps(Some(500), start + Duration::from_secs(119)));
    assert!(!long.keeps(Some(500), start + LONGEST));
    assert!(!long.keeps(Some(500), start + LONGEST + Duration::from_secs(1)));
}

/// Preparing's parts come out a frame each, in the order of [`Part`];
/// what none of them holds is told apart, never below nothing, and over
/// no frames every part is nothing.
#[test]
fn preparing_comes_out_in_parts() {
    let mut parts = [0; costs::PARTS];
    parts[Part::Sweep as usize] = 3_000;
    parts[Part::Refresh as usize] = 1_500;
    parts[Part::RoundWait as usize] = 6_000;
    parts[Part::FlightWaits as usize] = 750;
    let taken = Taken {
        micros: [12_000, 0, 0, 0, 0, 0, 0],
        parts,
        ..Taken::default()
    };
    let mut figures = Figures::default();
    taken.fill(&mut figures, 3);
    let mut expected = [0.0; costs::PARTS];
    expected[Part::Sweep as usize] = 1.0;
    expected[Part::Refresh as usize] = 0.5;
    expected[Part::RoundWait as usize] = 2.0;
    expected[Part::FlightWaits as usize] = 0.25;
    assert_eq!(figures.parts, expected);
    assert_eq!(
        (
            figures.preparing,
            figures.part(Part::RoundWait),
            figures.unparted()
        ),
        (4.0, 2.0, 0.25)
    );
    taken.fill(&mut figures, 0);
    assert_eq!(figures.parts, [0.0; costs::PARTS]);
    let over = Figures {
        preparing: 1.0,
        parts: [1.0; costs::PARTS],
        ..Figures::default()
    };
    assert!(over.unparted().abs() < f64::EPSILON);
}

/// A part timed around others counts only its own time: the parts counted
/// within it on its thread are left out of it, and the part around it
/// leaves out both, as the three add up to no more than the whole while
/// the two within took six milliseconds. What the thread counted is read
/// apart from what other threads count meanwhile, whatever runs beside it.
#[test]
fn parts_around_others_count_their_own() {
    let _ = costs::take_own();
    let started = Instant::now();
    let given = costs::timed_outer(Part::Queueing, || {
        costs::timed_outer(Part::Ahead, || {
            costs::timed(Part::Send, || {
                std::thread::sleep(Duration::from_millis(4));
            });
            std::thread::sleep(Duration::from_millis(2));
        });
        5
    });
    let whole = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let own = costs::take_own().parts;
    let send = own[Part::Send as usize];
    let ahead = own[Part::Ahead as usize];
    let queueing = own[Part::Queueing as usize];
    assert_eq!(given, 5);
    assert!(send >= 4_000 && ahead >= 2_000, "{send} {ahead}");
    assert!(
        send + ahead + queueing <= whole,
        "{send} {ahead} {queueing} {whole}"
    );
}

/// What submissions cost comes out a frame: microseconds as milliseconds
/// and bytes as megabytes over the second's frames, nothing over none,
/// filling the frame line's preparing, copies, textures, card and copying
/// back, and what held its frames: uploads by their staging, signals and
/// pipelines; what this thread counted is taken once, a part of preparing
/// too, apart from what other threads count and take meanwhile, and a
/// timed part counts the time of its work and gives its result.
#[test]
fn costs_come_out_a_frame() {
    let taken = Taken {
        micros: [6_000, 1_500, 750, 27_000, 3_000, 12_000, 1_500],
        bytes: [0, 3 << 20, 1 << 20, 0, 6 << 20, 0, 0],
        parts: [0; costs::PARTS],
        indirect: 6,
    };
    assert_eq!(taken.per_frame(Cost::Copies, 3), (0.5, 1.0));
    assert_eq!(taken.per_frame(Cost::Card, 0), (0.0, 0.0));
    let mut figures = Figures {
        draws: 40.0,
        ..Figures::default()
    };
    taken.fill(&mut figures, 3);
    assert_eq!(
        figures,
        Figures {
            preparing: 2.0,
            copies: (0.5, 1.0),
            textures: (0.25, 1.0 / 3.0),
            card: 9.0,
            copying_back: (1.0, 2.0),
            draws: 40.0,
            indirect: 2.0,
            held: (0.25, 4.0, 0.5),
            ..Figures::default()
        }
    );
    let _ = costs::take_own();
    costs::add(Cost::Textures, Duration::from_micros(250), 4_096);
    costs::add_part(Part::LeadIns, Duration::from_micros(250));
    let given = costs::timed(Part::Snapshots, || {
        std::thread::sleep(Duration::from_millis(2));
        7
    });
    assert_eq!(given, 7);
    let first = costs::take_own();
    let textures = Cost::Textures as usize;
    assert_eq!(
        (first.micros[textures], first.bytes[textures]),
        (250, 4_096)
    );
    assert_eq!(first.parts[Part::LeadIns as usize], 250);
    assert!(first.parts[Part::Snapshots as usize] >= 2_000);
    assert_eq!(costs::take_own(), Taken::default());
}

/// The part of `place` from `left`, `top` over `width` by `height`.
const fn part(left: u32, top: u32, width: u32, height: u32) -> Place {
    Place {
        left,
        top,
        width,
        height,
    }
}

/// Where a plane entry shows its plane: `source` in texels and `place`
/// as shares of the screen.
const fn rects(source: Option<[i32; 4]>, place: Option<[f32; 4]>) -> Placement {
    Placement { source, place }
}

/// Each plane is drawn from its source rectangle into its destination:
/// the part of its texture a source names, as shares of the texture, into
/// the part of the picture's place a destination names; a rectangle that
/// is empty, reaches past its texture or the screen, is not a number or
/// is the whole reads as the whole, which draws as before.
#[test]
fn planes_are_drawn_from_their_source_into_their_place() {
    let place = part(0, 80, 2560, 1440);
    let whole = Checked::of(Placement::NONE, (2560, 1440));
    assert!(whole.whole());
    assert_eq!(
        whole.drawn((2560, 1440), place),
        Drawn {
            from: [0.0, 0.0, 1.0, 1.0],
            to: place
        }
    );
    let given = Checked::of(
        rects(Some([0, 0, 1280, 720]), Some([0.125, 0.0, 0.875, 1.0])),
        (2560, 1440),
    );
    assert!(!given.whole());
    assert_eq!(
        given.drawn((2560, 1440), place),
        Drawn {
            from: [0.0, 0.0, 0.5, 0.5],
            to: part(320, 80, 1920, 1440)
        }
    );
    for unread in [
        rects(Some([0, 0, 2561, 1440]), None),
        rects(Some([100, 0, 100, 1440]), None),
        rects(Some([-1, 0, 2560, 1440]), None),
        rects(Some([0, 0, 2560, 1440]), None),
        rects(None, Some([0.5, 0.0, 0.25, 1.0])),
        rects(None, Some([0.0, 0.0, 1.5, 1.0])),
        rects(None, Some([f32::NAN, 0.0, 1.0, 1.0])),
        rects(None, Some([0.0, 0.0, 1.0, 1.0])),
    ] {
        assert!(Checked::of(unread, (2560, 1440)).whole(), "{unread:?}");
    }
    let sliver = Checked::of(rects(None, Some([0.5, 0.5, 0.5001, 0.5001])), (2560, 1440));
    let drawn = sliver.drawn((2560, 1440), place);
    assert_eq!((drawn.to.width, drawn.to.height), (1, 1));
}
