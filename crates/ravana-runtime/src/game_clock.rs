//! The game's time of day set for test runs (`RAVANA_CLOCK`), so a scene
//! is seen at an hour asked for: `HH:MM@seconds`, such as `11:00@200`,
//! sets the game's clock to that hour and minute, its second to 0, that
//! many seconds after the game opens its input, the clock `RAVANA_PRESS`
//! counts from, so the time a save brings at its load is set over; several,
//! comma-separated, each once, in order of time. The game moves its clock
//! on from there as ever. The clock is the 32 bytes of day, month, year,
//! hour, minute and second the weather's update reads whole, its address
//! checked in that read before anything is written. Build 1.0.2.1 only.

use std::time::Duration;

use ravana_core::switches::Text;
use ravana_sys::patch;

/// `RAVANA_CLOCK`: the times of day to set and when.
static CLOCK: Text = Text::new("RAVANA_CLOCK");

/// The game's clock: from its fifth byte the day, the month from 0, the
/// year, the hour, the minute and the second, four bytes each.
const CLOCK_AT: usize = 0xAB5_CDC0;

/// The weather update's read of the whole clock.
const READ_AT: usize = 0x237_1038;

/// The code at [`READ_AT`]: `vmovups ymm0, [rip + 0x87ebd80]`, which
/// names [`CLOCK_AT`].
const READ_CODE: [u8; 8] = [0xC5, 0xFC, 0x10, 0x05, 0x80, 0xBD, 0x7E, 0x08];

/// The hour's place in the clock, the minute and the second after it.
const HOUR_AT: usize = 0x10;

/// How often the setter looks at the input's clock.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// How long after setting the clock the setter reads it again.
const CHECKED_AFTER: Duration = Duration::from_secs(5);

/// A time of day to set and when.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Setting {
    /// The hour, 0 to 23.
    hour: i32,
    /// The minute, 0 to 59.
    minute: i32,
    /// When, in seconds after the game opens its input.
    at: f64,
}

/// The settings `text` asks for, in order of time; the first item that is
/// not `HH:MM@seconds` with an hour under 24 and a minute under 60 as the
/// error.
fn settings_of(text: &str) -> Result<Vec<Setting>, String> {
    let mut settings = Vec::new();
    for item in text
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        let parsed = item.split_once('@').and_then(|(time, at)| {
            let (hour, minute) = time.trim().split_once(':')?;
            let hour = hour
                .trim()
                .parse::<i32>()
                .ok()
                .filter(|hour| (0..24).contains(hour))?;
            let minute = minute
                .trim()
                .parse::<i32>()
                .ok()
                .filter(|minute| (0..60).contains(minute))?;
            let at = at
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|at| at.is_finite() && *at >= 0.0)?;
            Some(Setting { hour, minute, at })
        });
        settings.push(parsed.ok_or_else(|| item.to_owned())?);
    }
    settings.sort_by(|a, b| a.at.total_cmp(&b.at));
    Ok(settings)
}

/// Starts the setter of the times `RAVANA_CLOCK` asks for in the image at
/// `base` whose executable hashes to `build`, where the build is the known
/// one and its read of the clock is where it was found. Called before the
/// game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let Some(text) = CLOCK.get() else {
        return;
    };
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        tracing::warn!(target: "host", "the game's clock is known only in build 1.0.2.1; nothing is set (RAVANA_CLOCK)");
        return;
    }
    let settings = match settings_of(text) {
        Ok(settings) if !settings.is_empty() => settings,
        Ok(_) => return,
        Err(item) => {
            tracing::warn!(target: "host", item, "a time of day to set is not HH:MM@seconds; nothing is set (RAVANA_CLOCK)");
            return;
        }
    };
    if !patch::holds(base + READ_AT, &READ_CODE) {
        tracing::warn!(target: "host", "the game's read of its clock differs from the known build's; nothing is set (RAVANA_CLOCK)");
        return;
    }
    let clock = base + CLOCK_AT;
    let started = std::thread::Builder::new()
        .name("ravana clock".to_owned())
        .spawn(move || set_each(clock, &settings));
    if let Err(error) = started {
        tracing::warn!(target: "host", %error, "the setter of the game's clock could not start (RAVANA_CLOCK)");
    }
}

/// Sets the clock at `clock` to each of `settings` at its time, telling
/// the time it held and the time set, and the time it holds
/// [`CHECKED_AFTER`] later, so a game that puts its own time back shows.
fn set_each(clock: usize, settings: &[Setting]) {
    for setting in settings {
        while ravana_input::press::since_opened()
            .is_none_or(|since| since.as_secs_f64() < setting.at)
        {
            std::thread::sleep(LOOK_EVERY);
        }
        let held = unsafe { time_at(clock) };
        unsafe { set_time(clock, [setting.hour, setting.minute, 0]) };
        let now = unsafe { time_at(clock) };
        tracing::info!(target: "host", held = %shown(held), set = %shown(now), at_s = setting.at, "the game's clock set (RAVANA_CLOCK)");
        std::thread::sleep(CHECKED_AFTER);
        let later = unsafe { time_at(clock) };
        tracing::info!(target: "host", clock = %shown(later), after_s = CHECKED_AFTER.as_secs(), "the game's clock after it was set (RAVANA_CLOCK)");
    }
}

/// `time`, an hour, minute and second, as `HH:MM:SS`.
fn shown(time: [i32; 3]) -> String {
    format!("{:02}:{:02}:{:02}", time[0], time[1], time[2])
}

/// The hour, minute and second of the clock at `clock`.
///
/// # Safety
///
/// `clock` is the game's clock, in its image's data, which lives while the
/// game runs.
unsafe fn time_at(clock: usize) -> [i32; 3] {
    let at = std::ptr::with_exposed_provenance::<[i32; 3]>(clock + HOUR_AT);
    unsafe { at.read_volatile() }
}

/// Puts `time`, the hour, minute and second, into the clock at `clock`.
///
/// # Safety
///
/// As [`time_at`]; the clock's words are the game's to change too, and a
/// word written whole is read whole.
unsafe fn set_time(clock: usize, time: [i32; 3]) {
    for (offset, value) in time.into_iter().enumerate() {
        let at = std::ptr::with_exposed_provenance_mut::<i32>(clock + HOUR_AT + 4 * offset);
        unsafe { at.write_volatile(value) };
    }
}

#[cfg(test)]
mod tests {
    use super::{CLOCK_AT, READ_AT, READ_CODE, Setting, settings_of};

    /// Times are read as `HH:MM@seconds`, comma-separated, in order of
    /// time; an hour past 23, a minute past 59, a missing part or a
    /// negative time makes the whole switch an error naming that item.
    #[test]
    fn times_read_as_hours_minutes_and_seconds() {
        assert_eq!(
            settings_of("11:00@200, 6:30@40.5").unwrap(),
            vec![
                Setting {
                    hour: 6,
                    minute: 30,
                    at: 40.5
                },
                Setting {
                    hour: 11,
                    minute: 0,
                    at: 200.0
                }
            ]
        );
        assert_eq!(settings_of("").unwrap(), Vec::new());
        assert_eq!(settings_of("24:00@10").unwrap_err(), "24:00@10");
        assert_eq!(settings_of("11:60@10").unwrap_err(), "11:60@10");
        assert_eq!(settings_of("11:00").unwrap_err(), "11:00");
        assert_eq!(settings_of("11@10").unwrap_err(), "11@10");
        assert_eq!(settings_of("11:00@-1").unwrap_err(), "11:00@-1");
    }

    /// The read's displacement names the clock: it ends 8 bytes after
    /// the read starts.
    #[test]
    fn the_read_names_the_clock() {
        let displacement = i32::from_le_bytes(READ_CODE[4..8].try_into().unwrap());
        let named =
            (READ_AT + READ_CODE.len()).checked_add_signed(isize::try_from(displacement).unwrap());
        assert_eq!(named, Some(CLOCK_AT));
    }

    /// Where `RAVANA_GAME_DIR` names the game's folder, its executable
    /// holds the weather's read of the clock.
    #[test]
    fn the_games_executable_reads_the_clock_there() {
        let Some(game) = crate::tests::game_executable() else {
            return;
        };
        assert_eq!(
            crate::tests::image_bytes(&game, u32::try_from(READ_AT).unwrap(), READ_CODE.len()),
            Some(READ_CODE.to_vec())
        );
    }
}
