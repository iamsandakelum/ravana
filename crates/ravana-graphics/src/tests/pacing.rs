//! Spec 03's frame pacing: the clock on the title's interval, frame
//! tokens, a slow frame not made slower, time-outs, and the other frame
//! methods, with values of their own.

use std::time::{Duration, Instant};

use crate::object::{S_FALSE, S_OK};
use crate::pacing::{schedule, set_interval, statistics, wait};

/// Waits for event kind `kind` with `timeout_ms` and `flags`: the result
/// and the token written, 0 when none was.
fn wait_for(kind: u32, timeout_ms: u32, flags: u32) -> (i32, u64) {
    let mut token = 0_u64;
    let result = unsafe {
        wait(
            std::ptr::null_mut(),
            kind,
            timeout_ms,
            std::ptr::null(),
            flags,
            &raw mut token,
        )
    };
    (result, token)
}

/// Each rate of the frame-rate ladder end to end, from the interval the
/// launcher gives the game to how its frames go to the 240 Hz panel this
/// build is tuned on, whose variable refresh runs from 48 to 240: the
/// clock's interval, the rate frames are shown at and the choice, 30 being
/// the game's own 33,333 us. 120 lands on every second refresh, 90 and
/// unlimited go out at once at a variable refresh, and 30, 40 and 60 stay
/// whole refreshes; where the display has no variable refresh, 90 waits
/// for the refresh and unlimited goes out at once, tearing, held to
/// nothing.
#[test]
fn the_frame_rate_ladder_on_the_panel() {
    use ravana_core::display::{FrameRate, Vrr};
    use ravana_core::refresh::{Choice, Screen, choose};
    let panel = Screen {
        refresh: 240,
        range: Some((48, 240)),
        possible: true,
    };
    let fixed = Screen {
        range: None,
        ..panel
    };
    let expected = [
        (
            FrameRate::Thirty,
            33_333_000,
            Choice::Whole(8),
            Choice::Whole(8),
        ),
        (
            FrameRate::Forty,
            25_000_000,
            Choice::Whole(6),
            Choice::Whole(6),
        ),
        (
            FrameRate::Sixty,
            16_667_000,
            Choice::Whole(4),
            Choice::Whole(4),
        ),
        (
            FrameRate::Ninety,
            11_111_000,
            Choice::Variable(1),
            Choice::Uneven,
        ),
        (
            FrameRate::HundredTwenty,
            8_333_000,
            Choice::Whole(2),
            Choice::Whole(2),
        ),
        (FrameRate::Unlimited, 0, Choice::Variable(1), Choice::Free),
    ];
    for (rate, nanos, on_panel, without) in expected {
        let interval = rate
            .interval_ms()
            .map_or(
                Some(Duration::from_micros(33_333)),
                crate::pacing::interval_asked,
            )
            .unwrap();
        assert_eq!(interval.as_nanos(), nanos, "{rate}");
        let shown = (!interval.is_zero()).then(|| 1.0 / interval.as_secs_f64());
        assert_eq!(choose(Vrr::Auto, shown, panel), on_panel, "{rate}");
        assert_eq!(choose(Vrr::Auto, shown, fixed), without, "{rate}");
    }
    assert_eq!(Choice::Whole(2).sync_interval(), 1);
    assert!(Choice::Variable(1).tears());
    assert_eq!(Choice::Variable(1).sync_interval(), 0);
    assert!(Choice::Free.tears());
    assert_eq!(Choice::Free.sync_interval(), 0);
}

/// On an interval of 8 ms, three frame-origin waits take two intervals at
/// the least and give rising tokens; after a frame slower than two
/// intervals the next wait ends at once; a vertical-blank wait that cannot
/// end within its time-out of 0 times out, and a frame-origin one gives a
/// token on its time-out only when asked; scheduling is accepted and no
/// statistics are kept.
#[test]
fn frames_keep_the_interval() {
    if std::env::var_os("RAVANA_FRAME_INTERVAL_MS").is_some()
        || std::env::var_os("RAVANA_FRAME_INTERVAL_US").is_some()
    {
        return;
    }
    let interval = set_interval(std::ptr::null_mut(), std::ptr::null_mut(), 8_000, 2, 0);
    assert_eq!(interval, S_OK);
    let started = Instant::now();
    let tokens: Vec<u64> = (0..3)
        .map(|_| {
            let (result, token) = wait_for(0, 1000, 0);
            assert_eq!(result, S_OK);
            token
        })
        .collect();
    assert!(started.elapsed() >= Duration::from_millis(16));
    assert!(tokens[0] < tokens[1] && tokens[1] < tokens[2]);
    std::thread::sleep(Duration::from_millis(30));
    let late = Instant::now();
    assert_eq!(wait_for(0, 1000, 0).0, S_OK);
    assert!(late.elapsed() < Duration::from_millis(4));
    assert_eq!(wait_for(1, 1000, 0).0, S_OK);
    assert_eq!(wait_for(1, 0, 0).0, S_FALSE);
    let (result, token) = wait_for(0, 0, 0);
    if result == S_FALSE {
        assert_eq!(token, 0);
    }
    let (result, token) = wait_for(0, 0, 2);
    if result == S_FALSE {
        assert!(token > tokens[2]);
    }
    let scheduled = schedule(std::ptr::null_mut(), 2, 500, std::ptr::null(), 0);
    assert_eq!(scheduled, S_OK);
    let mut count = 7_u32;
    let none = unsafe {
        statistics(
            std::ptr::null_mut(),
            1,
            1,
            &raw mut count,
            std::ptr::null_mut(),
        )
    };
    assert_eq!((none, count), (S_OK, 0));
}
