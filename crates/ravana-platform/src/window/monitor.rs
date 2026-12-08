//! The monitor the game goes on, as `RAVANA_MONITOR` names it, and what
//! `RAVANA_RESOLUTION` and `RAVANA_REFRESH` ask of it: chosen once, when
//! the title makes its main window, among the displays on the desktop
//! then, each known by the identity ravana-core makes from the plain values
//! its record gives, as the launcher knows it. A monitor named and not
//! there is Windows' main display instead, said in one line, and what was
//! asked of the one named is not used. Also where each display's part of
//! the desktop lies now, with its work area and scale, by its GDI name.

use std::sync::OnceLock;

use ravana_core::monitor::{Mode, Monitor, MonitorId, Wanted, resolve};
use ravana_core::switches::Text;
use ravana_sys::display;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MONITORINFOEXW, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::core::BOOL;

/// The monitor the game goes on, as ravana doctor lists it, `main` or a
/// GDI name.
static MONITOR: Text = Text::new("RAVANA_MONITOR");

/// The size asked of that monitor, `WxH`.
static RESOLUTION: Text = Text::new("RAVANA_RESOLUTION");

/// The refresh rate asked of that monitor, in whole hertz.
static REFRESH: Text = Text::new("RAVANA_REFRESH");

/// The highest refresh rate asked for that is taken as one.
const FASTEST: u32 = 1000;

/// The scale of a display at 100 per cent, in dots an inch.
pub(crate) const PLAIN_DPI: u32 = 96;

/// What a start asks of the monitor it goes on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Asked {
    /// The size in pixels, when one is asked for.
    pub size: Option<(u32, u32)>,
    /// The refresh rate in whole hertz, when one is asked for.
    pub hertz: Option<u32>,
}

/// The monitor the game goes on and what is asked of it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chosen {
    /// The monitor.
    pub monitor: Monitor,
    /// What is asked of it: nothing for Windows' main display taken in
    /// place of a monitor that is not there.
    pub asked: Asked,
}

/// A display's part of the desktop as Windows places it now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Screen {
    /// All of it.
    pub whole: RECT,
    /// The part of it the taskbar and docked bars leave.
    pub work: RECT,
    /// Its scale, in dots an inch.
    pub dpi: u32,
}

/// The monitor the game goes on, chosen at the first call among the
/// displays on the desktop then; none when Windows lists none.
pub(crate) fn chosen() -> Option<&'static Chosen> {
    static CHOSEN: OnceLock<Option<Chosen>> = OnceLock::new();
    CHOSEN
        .get_or_init(|| {
            let wanted = named(MONITOR.get(), "RAVANA_MONITOR", str::parse::<Wanted>);
            let asked = Asked {
                size: named(RESOLUTION.get(), "RAVANA_RESOLUTION", size),
                hertz: named(REFRESH.get(), "RAVANA_REFRESH", hertz),
            };
            let (chosen, said) = choose(wanted, asked, &monitors());
            if let Some(said) = said {
                tracing::info!(target: "window", "{said}");
            }
            chosen
        })
        .as_ref()
}

/// What `text`, the value of the variable `variable`, says as `parse`
/// reads it; none when unset, and none with a line saying so when it
/// says nothing `parse` reads.
fn named<T, E>(
    text: Option<&str>,
    variable: &str,
    parse: impl Fn(&str) -> Result<T, E>,
) -> Option<T> {
    let text = text?.trim();
    if text.is_empty() {
        return None;
    }
    let read = parse(text).ok();
    if read.is_none() {
        tracing::warn!(target: "window", value = text, "{variable} says nothing Ravana reads; it is not used");
    }
    read
}

/// A size written `WxH`, each side from 1 to 16,384 pixels.
fn size(text: &str) -> Result<(u32, u32), ()> {
    let (width, height) = text.split_once(['x', 'X']).ok_or(())?;
    let side = |side: &str| {
        side.trim()
            .parse::<u32>()
            .ok()
            .filter(|&side| (1..=16_384).contains(&side))
            .ok_or(())
    };
    Ok((side(width)?, side(height)?))
}

/// A refresh rate in whole hertz, from 1 to [`FASTEST`].
fn hertz(text: &str) -> Result<u32, ()> {
    text.parse::<u32>()
        .ok()
        .filter(|&hertz| (1..=FASTEST).contains(&hertz))
        .ok_or(())
}

/// The monitor `wanted` names among `monitors`, asked `asked`: Windows'
/// main display when none is named; Windows' main display asked nothing
/// when the one named is not there, with the line that says so; none
/// without any monitor.
pub(crate) fn choose(
    wanted: Option<Wanted>,
    asked: Asked,
    monitors: &[Monitor],
) -> (Option<Chosen>, Option<String>) {
    let main = resolve(&Wanted::Main, monitors);
    let Some(wanted) = wanted else {
        let chosen = main.map(|monitor| Chosen {
            monitor: monitor.clone(),
            asked,
        });
        return (chosen, None);
    };
    if let Some(found) = resolve(&wanted, monitors) {
        let said = format!(
            "the game goes on {}, Windows' {}",
            told(&found.id),
            found.device.trim_start_matches(r"\\.\")
        );
        let chosen = Chosen {
            monitor: found.clone(),
            asked,
        };
        return (Some(chosen), Some(said));
    }
    let gone = match &wanted {
        Wanted::Id(id) => told(id),
        other => other.to_string(),
    };
    let dropped = if asked == Asked::default() {
        ""
    } else {
        "; the resolution and refresh rate asked for it are not used"
    };
    let said =
        format!("the saved display {gone} is not connected: the main display is used{dropped}");
    let chosen = main.map(|monitor| Chosen {
        monitor: monitor.clone(),
        asked: Asked::default(),
    });
    (chosen, Some(said))
}

/// A monitor's identity as a log tells it: its name and its maker and
/// model, never its serial number or port.
pub(crate) fn told(id: &MonitorId) -> String {
    match (id.name.is_empty(), id.product.is_empty()) {
        (false, false) => format!("{} ({})", id.name, id.product),
        (false, true) => id.name.clone(),
        (true, false) => id.product.clone(),
        (true, true) => String::from("a display without a name"),
    }
}

/// Every display on the desktop now, the main one first, its identity
/// made by ravana-core's one constructor from the plain values its record
/// gives, as the launcher makes it. Its variable refresh is not read here.
pub(crate) fn monitors() -> Vec<Monitor> {
    display::monitors().iter().map(monitor).collect()
}

/// The display `seen` as ravana-core knows a monitor.
fn monitor(seen: &display::Monitor) -> Monitor {
    let target = &seen.target;
    let said = target.identity();
    let mode = |mode: display::Mode| Mode {
        width: mode.width,
        height: mode.height,
        hertz: mode.hertz,
    };
    Monitor {
        id: MonitorId::new(
            said.name,
            &said.product,
            said.serial,
            said.number,
            said.port,
            said.built_in,
        ),
        device: seen.device.clone(),
        adapter: seen.adapter,
        place: seen.place,
        size: target.size,
        primary: seen.primary,
        refresh: target.refresh,
        modes: seen.modes.list.iter().copied().map(mode).collect(),
        native: seen.modes.native.map(mode),
        vrr: None,
    }
}

/// Adds the display `monitor` to the list `data` points at; on.
unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let found = unsafe {
        &mut *std::ptr::with_exposed_provenance_mut::<Vec<HMONITOR>>(data.0.cast_unsigned())
    };
    found.push(monitor);
    TRUE
}

/// What Windows says of the display `monitor`: its GDI name and its part
/// of the desktop.
fn described(monitor: HMONITOR) -> Option<(String, MONITORINFO)> {
    let mut info = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFOEXW>()).ok()?,
            ..MONITORINFO::default()
        },
        ..MONITORINFOEXW::default()
    };
    let found = unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) };
    found
        .as_bool()
        .then(|| (until_nul(&info.szDevice), info.monitorInfo))
}

/// The text of the wide characters `units` before their first nul.
fn until_nul(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// The display Windows calls `device`'s part of the desktop now, its work
/// area and its scale; none when it is not on the desktop.
pub(crate) fn screen(device: &str) -> Option<Screen> {
    let mut found: Vec<HMONITOR> = Vec::new();
    let data = LPARAM((&raw mut found).expose_provenance().cast_signed());
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), data) };
    found.into_iter().find_map(|monitor| {
        let (name, info) = described(monitor)?;
        name.eq_ignore_ascii_case(device).then(|| Screen {
            whole: info.rcMonitor,
            work: info.rcWork,
            dpi: dpi(monitor),
        })
    })
}

/// The scale of the display `monitor`, in dots an inch; 100 per cent when
/// Windows does not say.
fn dpi(monitor: HMONITOR) -> u32 {
    let (mut across, mut down) = (0_u32, 0_u32);
    let found =
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut across, &raw mut down) };
    if found.is_ok() && across > 0 {
        across
    } else {
        PLAIN_DPI
    }
}

/// The GDI name of the display `window` is on, or of the nearest one.
pub(crate) fn device_of(window: HWND) -> Option<String> {
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    described(monitor).map(|(name, _)| name)
}

#[cfg(test)]
mod tests {
    use ravana_core::monitor::{Mode, Monitor, MonitorId, Wanted};

    use super::{Asked, choose, hertz, size, told};

    /// A made-up monitor `name` of maker and model `product` with serial
    /// `serial`, Windows' `device`, the main display when `primary`.
    fn made_up(name: &str, product: &str, serial: &str, device: &str, primary: bool) -> Monitor {
        Monitor {
            id: MonitorId::new(name, product, serial, None, "", false),
            device: device.to_owned(),
            adapter: 0xA001,
            place: if primary { (0, 0) } else { (-1920, 0) },
            size: (1920, 1080),
            primary,
            refresh: (60, 1),
            modes: vec![Mode {
                width: 1920,
                height: 1080,
                hertz: 60,
            }],
            native: None,
            vrr: None,
        }
    }

    /// Two made-up monitors, the main one second in the list.
    fn desk() -> Vec<Monitor> {
        vec![
            made_up("Side 24", "ABC0001", "S1", r"\\.\DISPLAY2", false),
            made_up("Main 27", "ABC0002", "M2", r"\\.\DISPLAY1", true),
        ]
    }

    /// Sizes read as `WxH` with sides of one pixel and up, rates as whole
    /// hertz from 1 to 1000; anything else reads as nothing.
    #[test]
    fn reads_what_is_asked() {
        assert_eq!(size("1920x1200"), Ok((1920, 1200)));
        assert_eq!(size(" 3440 X 1440 "), Ok((3440, 1440)));
        for wrong in ["1920", "0x1080", "1920x", "x1080", "abc", "99999x10"] {
            assert_eq!(size(wrong), Err(()), "{wrong}");
        }
        assert_eq!(hertz("144"), Ok(144));
        for wrong in ["0", "1001", "59.94", "fast"] {
            assert_eq!(hertz(wrong), Err(()), "{wrong}");
        }
    }

    /// Nothing named is Windows' main display, asked what was asked; a
    /// monitor named and there is that one, asked what was asked, with a
    /// line naming it by its name and model alone.
    #[test]
    fn a_named_monitor_is_chosen_with_what_is_asked() {
        let asked = Asked {
            size: Some((1920, 1080)),
            hertz: Some(60),
        };
        let (main, said) = choose(None, asked, &desk());
        let main = main.unwrap();
        assert_eq!(
            (main.monitor.device.as_str(), main.asked),
            (r"\\.\DISPLAY1", asked)
        );
        assert_eq!(said, None);
        let wanted: Wanted = "Side 24 (ABC0001#S1)".parse().unwrap();
        let (side, said) = choose(Some(wanted), asked, &desk());
        let side = side.unwrap();
        assert_eq!(
            (side.monitor.device.as_str(), side.asked),
            (r"\\.\DISPLAY2", asked)
        );
        let said = said.unwrap();
        assert_eq!(
            said,
            "the game goes on Side 24 (ABC0001), Windows' DISPLAY2"
        );
        assert!(!said.contains("S1"));
        let by_device = choose(Some("display2".parse().unwrap()), asked, &desk()).0;
        assert_eq!(by_device.unwrap().monitor.device, r"\\.\DISPLAY2");
    }

    /// A monitor named and not connected is Windows' main display, asked
    /// nothing, even where the main display lists the mode asked for it, with
    /// one line saying so and no error; a desk without monitors chooses none.
    #[test]
    fn a_missing_monitor_falls_back_to_the_main_display() {
        let asked = Asked {
            size: Some((1920, 1080)),
            hertz: Some(60),
        };
        let wanted: Wanted = "Gone 34 (XYZ0003#G3)".parse().unwrap();
        let (chosen, said) = choose(Some(wanted.clone()), asked, &desk());
        let chosen = chosen.unwrap();
        assert_eq!(chosen.monitor.device, r"\\.\DISPLAY1");
        assert_eq!(chosen.asked, Asked::default());
        assert!(
            chosen
                .monitor
                .modes
                .iter()
                .any(|mode| (mode.width, mode.height, mode.hertz) == (1920, 1080, 60))
        );
        assert_eq!(
            said.as_deref(),
            Some(
                "the saved display Gone 34 (XYZ0003) is not connected: the main display is used; the resolution and refresh rate asked for it are not used"
            )
        );
        let quiet = choose(Some(wanted.clone()), Asked::default(), &desk()).1;
        assert_eq!(
            quiet.as_deref(),
            Some("the saved display Gone 34 (XYZ0003) is not connected: the main display is used")
        );
        assert_eq!(choose(Some(wanted), asked, &[]).0, None);
        let gone_device = choose(Some("DISPLAY9".parse().unwrap()), asked, &desk()).0;
        assert_eq!(gone_device.unwrap().asked, Asked::default());
    }

    /// A log names a monitor by its name and model, without its serial.
    #[test]
    fn logs_name_monitors_without_their_serials() {
        let id = MonitorId::new("Studio 27", "ABC1234", "A1B2C3D4", None, "", false);
        assert_eq!(told(&id), "Studio 27 (ABC1234)");
        let bare = MonitorId::new("", "", "", None, "5&20b&0&UID7", false);
        assert_eq!(told(&bare), "a display without a name");
    }
}
