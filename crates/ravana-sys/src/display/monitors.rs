//! Every display on the desktop, as a start chooses among them: for each
//! part of the desktop Windows' display configuration shows, its GDI name,
//! where it starts and how it is turned, the LUID of the card that drives
//! it, whether it is the main display, the display showing it, and the
//! modes Windows' display settings list for it with its native one. Sizes
//! are the displays' own pixels in a process aware of each display's DPI,
//! as Ravana's are; Windows scales them for any other.

use std::cmp::Reverse;

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_ROTATION,
    DISPLAYCONFIG_ROTATION_ROTATE90, DISPLAYCONFIG_ROTATION_ROTATE180,
    DISPLAYCONFIG_ROTATION_ROTATE270, DISPLAYCONFIG_TARGET_PREFERRED_MODE,
    DisplayConfigGetDeviceInfo,
};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_FLAGS, ENUM_DISPLAY_SETTINGS_MODE,
    EnumDisplaySettingsExW,
};
use windows::core::HSTRING;

use super::{Target, active, describe, header, mode, pick_at, source_name};

/// The bit of a mode's display flags set when it is interlaced,
/// `DM_INTERLACED` of a `DEVMODE`'s `dmDisplayFlags`.
const INTERLACED: u32 = 2;

/// The longer and shorter side of the least mode a start offers.
const LEAST: (u32, u32) = (1280, 720);

/// A display on the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// Windows' GDI name for its part of the desktop, such as
    /// `\\.\DISPLAY1`: for this start's calls only, as Windows may number
    /// its displays anew.
    pub device: String,
    /// Where its part of the desktop starts, in pixels.
    pub place: (i32, i32),
    /// How far it is turned clockwise, in degrees: 0, 90, 180 or 270.
    pub rotation: u32,
    /// The LUID of the card that drives it, the `AdapterLuid` DXGI gives
    /// that card, for as long as the PC runs.
    pub adapter: u64,
    /// Whether it is the main display, its part of the desktop starting at
    /// the origin.
    pub primary: bool,
    /// The display showing it, of displays duplicating it the one
    /// [`super::target`] takes: its size, refresh, connection, name, maker,
    /// model, EDID and monitor device path.
    pub target: Target,
    /// The modes it can show and its native one.
    pub modes: Modes,
}

/// A mode a display can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mode {
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// Its refresh rate in whole hertz, as Windows' display settings list
    /// it.
    pub hertz: u32,
}

/// The modes a display can show, as a start offers them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Modes {
    /// Each size and whole rate once, the largest first, then the fastest.
    pub list: Vec<Mode>,
    /// Its native mode among them: at the size it prefers, the rate nearest
    /// the one it prefers; none when it lists that size at no rate.
    pub native: Option<Mode>,
}

/// A mode as Windows' display settings list it, before [`tidy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Listed {
    /// Its width in pixels.
    width: u32,
    /// Its height in pixels.
    height: u32,
    /// Its refresh rate in whole hertz.
    hertz: u32,
    /// Its colour depth in bits a pixel.
    bits: u32,
    /// Whether it is interlaced.
    interlaced: bool,
    /// How it is turned, as `DEVMODE`'s `dmDisplayOrientation` gives it.
    orientation: u32,
}

/// Every display on the desktop, the main one first, the rest in the order
/// Windows' display configuration gives them; none when it cannot be read.
pub fn monitors() -> Vec<Monitor> {
    let Some((paths, modes)) = active() else {
        return Vec::new();
    };
    let mut sources: Vec<(String, Vec<&DISPLAYCONFIG_PATH_INFO>)> = Vec::new();
    for path in &paths {
        let Some(device) = source_name(path) else {
            continue;
        };
        match sources
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case(&device))
        {
            Some((_, showing)) => showing.push(path),
            None => sources.push((device, vec![path])),
        }
    }
    let mut found: Vec<Monitor> = sources
        .into_iter()
        .filter_map(|(device, showing)| monitor(device, &showing, &modes))
        .collect();
    found.sort_by_key(|monitor| !monitor.primary);
    found
}

/// The display on the desktop Windows calls `device`, shown at the ends of
/// `showing`, whose modes are among `modes`; none without its part of the
/// desktop.
fn monitor(
    device: String,
    showing: &[&DISPLAYCONFIG_PATH_INFO],
    modes: &[DISPLAYCONFIG_MODE_INFO],
) -> Option<Monitor> {
    let mut targets: Vec<Target> = showing.iter().map(|path| describe(path, modes)).collect();
    let chosen = pick_at(&targets, "");
    let path = *showing.get(chosen)?;
    let target = targets.swap_remove(chosen);
    let source = unsafe { path.sourceInfo.Anonymous.modeInfoIdx };
    let source = mode(modes, source, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
        .map(|mode| unsafe { mode.Anonymous.sourceMode })?;
    let place = (source.position.x, source.position.y);
    let preferred = preferred(path).or_else(|| {
        let timing = target.edid.as_ref()?.preferred?;
        Some((timing.width, timing.height, timing.hertz()))
    });
    Some(Monitor {
        modes: listed(&device, preferred),
        device,
        place,
        rotation: degrees(path.targetInfo.rotation),
        adapter: luid(path.sourceInfo.adapterId),
        primary: place == (0, 0),
        target,
    })
}

/// How far `rotation` turns a display clockwise, in degrees.
fn degrees(rotation: DISPLAYCONFIG_ROTATION) -> u32 {
    match rotation {
        DISPLAYCONFIG_ROTATION_ROTATE90 => 90,
        DISPLAYCONFIG_ROTATION_ROTATE180 => 180,
        DISPLAYCONFIG_ROTATION_ROTATE270 => 270,
        _ => 0,
    }
}

/// `luid` as one number, its high part over its low part, as DXGI's
/// `AdapterLuid` reads the same way.
fn luid(luid: LUID) -> u64 {
    (u64::from(luid.HighPart.cast_unsigned()) << 32) | u64::from(luid.LowPart)
}

/// The mode Windows prefers for the display at the end of `path`, its
/// native one: its width, height and refresh rate in hertz.
fn preferred(path: &DISPLAYCONFIG_PATH_INFO) -> Option<(u32, u32, f64)> {
    let mut asked = DISPLAYCONFIG_TARGET_PREFERRED_MODE {
        header: header::<DISPLAYCONFIG_TARGET_PREFERRED_MODE>(
            DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE,
            path.targetInfo.adapterId,
            path.targetInfo.id,
        )?,
        ..Default::default()
    };
    let status = unsafe { DisplayConfigGetDeviceInfo((&raw mut asked).cast()) };
    let rate = asked.targetMode.targetVideoSignalInfo.vSyncFreq;
    (status == 0 && asked.width > 0 && asked.height > 0 && rate.Denominator != 0).then(|| {
        (
            asked.width,
            asked.height,
            f64::from(rate.Numerator) / f64::from(rate.Denominator),
        )
    })
}

/// The modes Windows' display settings list for the display `device`, as
/// [`tidy`] keeps them, at the orientation its desktop has now, its native
/// one nearest `preferred`.
fn listed(device: &str, preferred: Option<(u32, u32, f64)>) -> Modes {
    let name = HSTRING::from(device);
    let orientation = setting(&name, ENUM_CURRENT_SETTINGS).map_or(0, |mode| mode.orientation);
    let listed = (0_u32..).map_while(|index| setting(&name, ENUM_DISPLAY_SETTINGS_MODE(index)));
    tidy(listed, orientation, preferred)
}

/// The mode Windows' display settings list for the display `name` at
/// `index`, or its desktop's at `ENUM_CURRENT_SETTINGS`; none past the
/// last.
fn setting(name: &HSTRING, index: ENUM_DISPLAY_SETTINGS_MODE) -> Option<Listed> {
    let mut mode = DEVMODEW {
        dmSize: u16::try_from(size_of::<DEVMODEW>()).ok()?,
        ..Default::default()
    };
    let found = unsafe {
        EnumDisplaySettingsExW(name, index, &raw mut mode, ENUM_DISPLAY_SETTINGS_FLAGS(0))
    };
    found.as_bool().then_some(Listed {
        width: mode.dmPelsWidth,
        height: mode.dmPelsHeight,
        hertz: mode.dmDisplayFrequency,
        bits: mode.dmBitsPerPel,
        interlaced: unsafe { mode.Anonymous2.dmDisplayFlags } & INTERLACED != 0,
        orientation: unsafe { mode.Anonymous1.Anonymous2.dmDisplayOrientation }.0,
    })
}

/// Of the modes `listed`, those a start offers: in 32-bit colour, not
/// interlaced, turned as the desktop is by `orientation`, and 1280 by 720
/// or larger either way round; each size and whole rate once, the largest
/// first, then the fastest. The native one is at the size of `preferred`,
/// at the rate nearest its rate, the faster of two as near.
fn tidy(
    listed: impl IntoIterator<Item = Listed>,
    orientation: u32,
    preferred: Option<(u32, u32, f64)>,
) -> Modes {
    let mut list: Vec<Mode> = listed
        .into_iter()
        .filter(|mode| {
            let (long, short) = (mode.width.max(mode.height), mode.width.min(mode.height));
            mode.bits == 32
                && !mode.interlaced
                && mode.orientation == orientation
                && long >= LEAST.0
                && short >= LEAST.1
        })
        .map(|mode| Mode {
            width: mode.width,
            height: mode.height,
            hertz: mode.hertz,
        })
        .collect();
    list.sort_by_key(|mode| {
        Reverse((
            u64::from(mode.width) * u64::from(mode.height),
            mode.width,
            mode.hertz,
        ))
    });
    list.dedup();
    let native = preferred.and_then(|(width, height, hertz)| {
        list.iter()
            .filter(|mode| (mode.width, mode.height) == (width, height))
            .min_by(|one, other| {
                (f64::from(one.hertz) - hertz)
                    .abs()
                    .total_cmp(&(f64::from(other.hertz) - hertz).abs())
            })
            .copied()
    });
    Modes { list, native }
}

#[cfg(test)]
mod tests {
    use super::{Listed, Mode, Modes, monitors, tidy};

    /// A mode listed at `width` by `height` and `hertz`, in `bits`-bit
    /// colour, interlaced when `interlaced`, turned by `orientation`.
    const fn listed(
        (width, height, hertz): (u32, u32, u32),
        bits: u32,
        interlaced: bool,
        orientation: u32,
    ) -> Listed {
        Listed {
            width,
            height,
            hertz,
            bits,
            interlaced,
            orientation,
        }
    }

    /// The mode `width` by `height` at `hertz`.
    const fn mode(width: u32, height: u32, hertz: u32) -> Mode {
        Mode {
            width,
            height,
            hertz,
        }
    }

    /// A display's modes keep progressive 32-bit ones turned as the desktop
    /// is, from 1280 by 720 up, each size and rate once, the largest first,
    /// then the fastest; the native one is the preferred size at the rate
    /// nearest the preferred one, the faster of two as near, and none when
    /// that size is not listed.
    #[test]
    fn modes_keep_what_a_start_offers() {
        let modes = [
            listed((1920, 1080, 60), 32, false, 0),
            listed((2560, 1600, 60), 32, false, 0),
            listed((2560, 1600, 240), 32, false, 0),
            listed((2560, 1600, 240), 32, false, 0),
            listed((2560, 1600, 165), 32, false, 0),
            listed((1920, 1080, 60), 16, false, 0),
            listed((1920, 1080, 120), 32, true, 0),
            listed((1600, 2560, 240), 32, false, 1),
            listed((1024, 768, 60), 32, false, 0),
            listed((1920, 1200, 60), 32, false, 0),
        ];
        let tidied = tidy(modes, 0, Some((2560, 1600, 239.76)));
        assert_eq!(
            tidied,
            Modes {
                list: vec![
                    mode(2560, 1600, 240),
                    mode(2560, 1600, 165),
                    mode(2560, 1600, 60),
                    mode(1920, 1200, 60),
                    mode(1920, 1080, 60),
                ],
                native: Some(mode(2560, 1600, 240)),
            }
        );
        assert_eq!(
            tidy(modes, 0, Some((2560, 1600, 112.5))).native,
            Some(mode(2560, 1600, 165))
        );
        assert_eq!(tidy(modes, 0, Some((3840, 2160, 60.0))).native, None);
        assert_eq!(tidy(modes, 0, None).native, None);
        let portrait = tidy(modes, 1, Some((1600, 2560, 240.0)));
        assert_eq!(portrait.list, [mode(1600, 2560, 240)]);
        assert_eq!(portrait.native, Some(mode(1600, 2560, 240)));
        assert_eq!(tidy([], 0, None), Modes::default());
    }

    /// Every display on this PC's desktop is read with its GDI name, a
    /// size, the card that drives it, how it is turned and a native mode
    /// among those it lists; the main one comes first, and at most one is.
    #[test]
    fn reads_this_pcs_monitors() {
        let found = monitors();
        assert!(found.iter().filter(|monitor| monitor.primary).count() <= 1);
        if found.iter().any(|monitor| monitor.primary) {
            assert!(found[0].primary);
        }
        for monitor in &found {
            let (width, height) = monitor.target.size;
            assert!(monitor.device.starts_with(r"\\.\"), "{monitor:?}");
            assert!(width > 0 && height > 0, "{monitor:?}");
            assert_ne!(monitor.adapter, 0, "{monitor:?}");
            assert!([0, 90, 180, 270].contains(&monitor.rotation));
            if let Some(native) = monitor.modes.native {
                assert!(monitor.modes.list.contains(&native), "{monitor:?}");
            }
        }
    }
}
