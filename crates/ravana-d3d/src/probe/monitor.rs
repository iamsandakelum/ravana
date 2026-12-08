//! The displays on the desktop as a start can choose among them: one record
//! for each, joining what DXGI tells of the output (its part of the desktop,
//! how it is turned and the card driving it now) with what Windows' display
//! configuration and the display's EDID tell (its name, maker, model and
//! serial number, the exact refresh it runs at, its variable refresh) and
//! the modes Windows' display settings list for it. A display is known
//! across starts by its [`Identity`], never by Windows' `\\.\DISPLAYn`
//! name, which may change, the hand-over of a laptop's panel between its
//! cards among others; [`resolve`] finds the saved one among those here,
//! else takes the main display at its desktop mode, and says why.

use ravana_sys::display::{Mode, Target};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180,
    DXGI_MODE_ROTATION_ROTATE270,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory6,
};

use super::{Vendor, wide_text};

/// The card driving a display now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Driver {
    /// The card's name, such as `NVIDIA GeForce RTX 5070 Laptop GPU`.
    pub name: String,
    /// Its maker.
    pub vendor: Vendor,
    /// Its locally unique id, which DXGI and Windows' display configuration
    /// share, for as long as the PC runs.
    pub luid: u64,
}

/// Who a display is across starts and the hand-over of a laptop's panel
/// between its cards: its maker and model as its EDID codes them, its
/// serial number, and, to tell apart displays of one model without serial
/// numbers, the name Windows gives it and its monitor device path. Never
/// Windows' `\\.\DISPLAYn` name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Identity {
    /// The maker's three-letter PNP id, such as `ACR`; empty when its EDID
    /// gives none.
    pub maker: String,
    /// The maker's code for the model; zero when its EDID gives none.
    pub product: u16,
    /// Its serial number from its EDID; empty when it gives none.
    pub serial: String,
    /// The name Windows gives it, from its EDID.
    pub name: String,
    /// Its monitor device path.
    pub path: String,
}

impl Identity {
    /// The identity of the display Windows' display configuration
    /// describes as `target`; an empty one without it.
    pub fn of(target: Option<&Target>) -> Self {
        let Some(target) = target else {
            return Self::default();
        };
        Self {
            maker: target
                .product
                .as_ref()
                .map_or_else(String::new, |product| product.maker.clone()),
            product: target.product.as_ref().map_or(0, |product| product.code),
            serial: target
                .edid
                .as_ref()
                .map_or_else(String::new, |edid| edid.serial.clone()),
            name: target.name.clone(),
            path: target.path.clone(),
        }
    }

    /// How closely the display `other` is this one: none when their makers
    /// or models differ, or both have serial numbers and these differ; 3
    /// when both serial numbers match; else one for matching names and one
    /// for matching device paths.
    pub fn closeness(&self, other: &Self) -> Option<u8> {
        if self.maker != other.maker || self.product != other.product {
            return None;
        }
        if !self.serial.is_empty() && !other.serial.is_empty() {
            return (self.serial == other.serial).then_some(3);
        }
        Some(u8::from(self.name == other.name) + u8::from(self.path == other.path))
    }
}

/// A display on the desktop: its part of the desktop and how it is turned,
/// the card driving it now, what Windows' display configuration and its
/// EDID tell of it, who it is across starts, and the modes it can show.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    /// Windows' name for it in this run, such as `\\.\DISPLAY1`: for this
    /// run's calls only, never kept.
    pub device_name: String,
    /// Its part of the desktop: left, top, right and bottom, in the calling
    /// process's pixels, the display's own in a process aware of each
    /// display's DPI, as Ravana's are, else scaled by Windows.
    pub desktop: (i32, i32, i32, i32),
    /// How far it is turned clockwise, in degrees: 0, 90, 180 or 270.
    pub rotation: u16,
    /// The card driving it now.
    pub driver: Driver,
    /// What Windows' display configuration and its EDID tell of it: the
    /// exact refresh it runs at, internal or external, its name, maker,
    /// model and variable refresh; none when Windows does not say.
    pub target: Option<Target>,
    /// Who it is across starts.
    pub identity: Identity,
    /// The modes it can show, the largest first, the desktop's marked.
    pub modes: Vec<Mode>,
}

impl Monitor {
    /// Whether it is the main display, the one whose part of the desktop
    /// starts at the desktop's origin.
    pub const fn main(&self) -> bool {
        self.desktop.0 == 0 && self.desktop.1 == 0
    }

    /// The mode the desktop shows on it: the one its list marks, else its
    /// part of the desktop's size at its whole refresh now, 60 when that is
    /// not known.
    pub fn desktop_mode(&self) -> Mode {
        self.modes
            .iter()
            .find(|mode| mode.desktop)
            .copied()
            .unwrap_or_else(|| {
                let (left, top, right, bottom) = self.desktop;
                Mode {
                    width: u32::try_from(right - left).unwrap_or(0),
                    height: u32::try_from(bottom - top).unwrap_or(0),
                    hertz: self
                        .target
                        .as_ref()
                        .and_then(Target::hertz)
                        .map_or(60, whole_hertz),
                    desktop: true,
                }
            })
    }
}

/// `hertz` to the nearest whole hertz, as display settings count it; zero
/// when it is not a rate.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a rate rounded and held within a u32's range fits one"
)]
fn whole_hertz(hertz: f64) -> u32 {
    let rounded = hertz.round();
    if rounded.is_finite() && (0.0..=f64::from(u32::MAX)).contains(&rounded) {
        rounded as u32
    } else {
        0
    }
}

/// Every display on the desktop, with the card driving it now, what
/// Windows' display configuration and its EDID tell of it and the modes it
/// can show, in DXGI's order of cards and their outputs; none when DXGI
/// does not answer.
#[must_use]
pub fn monitors() -> Vec<Monitor> {
    let Ok(factory) =
        (unsafe { CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) })
    else {
        return Vec::new();
    };
    (0_u32..)
        .map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok())
        .flat_map(|adapter| driven_by(&adapter))
        .collect()
}

/// The displays on the desktop `adapter` drives now.
fn driven_by(adapter: &IDXGIAdapter1) -> Vec<Monitor> {
    let Ok(description) = (unsafe { adapter.GetDesc1() }) else {
        return Vec::new();
    };
    let luid = description.AdapterLuid;
    let driver = Driver {
        name: wide_text(&description.Description),
        vendor: Vendor::from_pci_id(description.VendorId),
        luid: (u64::from(luid.HighPart.cast_unsigned()) << 32) | u64::from(luid.LowPart),
    };
    (0_u32..)
        .map_while(|index| unsafe { adapter.EnumOutputs(index) }.ok())
        .filter_map(|output| unsafe { output.GetDesc() }.ok())
        .filter(|output| output.AttachedToDesktop.as_bool())
        .map(|output| {
            let device_name = wide_text(&output.DeviceName);
            let target = ravana_sys::display::target(&device_name, "");
            let area = output.DesktopCoordinates;
            Monitor {
                desktop: (area.left, area.top, area.right, area.bottom),
                rotation: degrees(output.Rotation),
                driver: driver.clone(),
                identity: Identity::of(target.as_ref()),
                modes: ravana_sys::display::modes(&device_name),
                target,
                device_name,
            }
        })
        .collect()
}

/// How far DXGI's `rotation` turns a display clockwise, in degrees.
fn degrees(rotation: DXGI_MODE_ROTATION) -> u16 {
    match rotation {
        DXGI_MODE_ROTATION_ROTATE90 => 90,
        DXGI_MODE_ROTATION_ROTATE180 => 180,
        DXGI_MODE_ROTATION_ROTATE270 => 270,
        _ => 0,
    }
}

/// Why a start uses the display and the mode it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The saved display is here, at the saved mode or, with none saved,
    /// its desktop mode.
    Saved,
    /// The saved display is here but no longer lists the saved mode: its
    /// desktop mode.
    ModeGone,
    /// The saved display is not here: the main display at its desktop
    /// mode.
    Gone,
    /// None was saved: the main display at its desktop mode.
    Main,
}

impl Reason {
    /// The reason as a word for the launch screen.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Saved => "saved",
            Self::ModeGone => "mode gone",
            Self::Gone => "gone",
            Self::Main => "main",
        }
    }
}

/// The display and the mode a start uses, and why.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Resolved<'a> {
    /// The display.
    pub monitor: &'a Monitor,
    /// The mode it shows.
    pub mode: Mode,
    /// Why.
    pub reason: Reason,
}

/// The display and mode a start uses among `monitors`: the display that is
/// the saved one `saved` most closely, as [`Identity::closeness`] has it,
/// the first of equals, at the saved `mode`, its width, height and whole
/// hertz, when it still lists it, else at its desktop mode; when none is,
/// or none was saved, the main display, else the first, at its desktop
/// mode. None when there is no display.
pub fn resolve<'a>(
    monitors: &'a [Monitor],
    saved: Option<&Identity>,
    mode: Option<(u32, u32, u32)>,
) -> Option<Resolved<'a>> {
    let found = saved.and_then(|saved| {
        monitors
            .iter()
            .filter_map(|monitor| {
                saved
                    .closeness(&monitor.identity)
                    .map(|closeness| (closeness, monitor))
            })
            .fold(
                None,
                |best: Option<(u8, &Monitor)>, (closeness, monitor)| match best {
                    Some((most, _)) if most >= closeness => best,
                    _ => Some((closeness, monitor)),
                },
            )
            .map(|(_, monitor)| monitor)
    });
    if let Some(monitor) = found {
        let listed = mode.and_then(|(width, height, hertz)| {
            monitor
                .modes
                .iter()
                .find(|listed| {
                    (listed.width, listed.height, listed.hertz) == (width, height, hertz)
                })
                .copied()
        });
        return Some(match (listed, mode) {
            (Some(listed), _) => Resolved {
                monitor,
                mode: listed,
                reason: Reason::Saved,
            },
            (None, Some(_)) => Resolved {
                monitor,
                mode: monitor.desktop_mode(),
                reason: Reason::ModeGone,
            },
            (None, None) => Resolved {
                monitor,
                mode: monitor.desktop_mode(),
                reason: Reason::Saved,
            },
        });
    }
    let main = monitors
        .iter()
        .find(|monitor| monitor.main())
        .or_else(|| monitors.first())?;
    Some(Resolved {
        monitor: main,
        mode: main.desktop_mode(),
        reason: if saved.is_some() {
            Reason::Gone
        } else {
            Reason::Main
        },
    })
}

#[cfg(test)]
mod tests {
    use ravana_sys::display::Mode;

    use super::{Driver, Identity, Monitor, Reason, Vendor, resolve, whole_hertz};

    /// A display named `device` at `desktop`, known as `identity`, listing
    /// `modes`, the desktop's first, driven by an NVIDIA card.
    fn monitor(
        device: &str,
        desktop: (i32, i32, i32, i32),
        identity: Identity,
        modes: &[(u32, u32, u32)],
    ) -> Monitor {
        Monitor {
            device_name: device.to_owned(),
            desktop,
            rotation: 0,
            driver: Driver {
                name: String::from("a card"),
                vendor: Vendor::Nvidia,
                luid: 7,
            },
            target: None,
            identity,
            modes: modes
                .iter()
                .enumerate()
                .map(|(place, &(width, height, hertz))| Mode {
                    width,
                    height,
                    hertz,
                    desktop: place == 0,
                })
                .collect(),
        }
    }

    /// The identity of a display of maker `maker`, model `product`, serial
    /// `serial`, named `name` at device path `path`.
    fn identity(maker: &str, product: u16, serial: &str, name: &str, path: &str) -> Identity {
        Identity {
            maker: maker.to_owned(),
            product,
            serial: serial.to_owned(),
            name: name.to_owned(),
            path: path.to_owned(),
        }
    }

    /// Displays are one when maker, model and both serial numbers match;
    /// two of one model without serial numbers are told apart by name and
    /// device path; another maker, model or serial is another display.
    #[test]
    fn tells_displays_apart() {
        let panel = identity("BOE", 0x0CFB, "", "NE160QDM-NZC", "path-a");
        let monitor = identity("ACR", 0x091B, "1234", "XZ342CU P", "path-b");
        assert_eq!(monitor.closeness(&monitor), Some(3));
        assert_eq!(panel.closeness(&panel), Some(2));
        assert_eq!(panel.closeness(&monitor), None);
        let moved = identity("ACR", 0x091B, "1234", "XZ342CU P", "path-c");
        assert_eq!(monitor.closeness(&moved), Some(3));
        let twin = identity("ACR", 0x091B, "5678", "XZ342CU P", "path-b");
        assert_eq!(monitor.closeness(&twin), None);
        let unread = identity("ACR", 0x091B, "", "XZ342CU P", "path-d");
        assert_eq!(monitor.closeness(&unread), Some(1));
    }

    /// The saved display is found among those here by its identity, even
    /// with another `\\.\DISPLAYn` name and away from the desktop's origin,
    /// at the saved mode when it lists it, else at its desktop mode; when
    /// it is gone, or none was saved, the main display at its desktop mode
    /// is taken; with no display there is none.
    #[test]
    fn resolves_the_saved_display() {
        let panel = identity("BOE", 0x0CFB, "", "NE160QDM-NZC", "panel");
        let acer = identity("ACR", 0x091B, "1234", "XZ342CU P", "acer");
        let monitors = [
            monitor(
                r"\\.\DISPLAY1",
                (0, 0, 2560, 1600),
                panel.clone(),
                &[(2560, 1600, 240), (2560, 1600, 60)],
            ),
            monitor(
                r"\\.\DISPLAY3",
                (2560, 0, 6000, 1440),
                acer.clone(),
                &[(3440, 1440, 100), (2560, 1440, 60)],
            ),
        ];
        let chosen = resolve(&monitors, Some(&acer), Some((2560, 1440, 60))).unwrap();
        assert_eq!(chosen.monitor.device_name, r"\\.\DISPLAY3");
        assert_eq!(
            (chosen.mode.width, chosen.mode.height, chosen.mode.hertz),
            (2560, 1440, 60)
        );
        assert_eq!(chosen.reason, Reason::Saved);
        let unlisted = resolve(&monitors, Some(&acer), Some((1024, 768, 75))).unwrap();
        assert_eq!((unlisted.mode.width, unlisted.mode.hertz), (3440, 100));
        assert_eq!(unlisted.reason.word(), "mode gone");
        let no_mode = resolve(&monitors, Some(&acer), None).unwrap();
        assert_eq!((no_mode.mode.width, no_mode.reason), (3440, Reason::Saved));
        let other = identity("DEL", 0x4321, "9", "U2720Q", "dell");
        let gone = resolve(&monitors, Some(&other), Some((3840, 2160, 60))).unwrap();
        assert_eq!(gone.monitor.device_name, r"\\.\DISPLAY1");
        assert_eq!(
            (gone.mode.width, gone.mode.height, gone.mode.hertz),
            (2560, 1600, 240)
        );
        assert_eq!(gone.reason.word(), "gone");
        let first = resolve(&monitors, None, None).unwrap();
        assert_eq!(
            (first.monitor.device_name.as_str(), first.reason.word()),
            (r"\\.\DISPLAY1", "main")
        );
        assert!(resolve(&[], Some(&acer), None).is_none());
    }

    /// The displays read here include the main display DXGI tells of, at
    /// the desktop's origin and of its size, and each marks one desktop
    /// mode at most; a PC without a display reads none.
    #[test]
    fn reads_the_displays_here() {
        let here = super::monitors();
        if let Some(main) = crate::probe::main_output() {
            let found = here
                .iter()
                .find(|monitor| monitor.device_name == main.device_name)
                .unwrap();
            assert!(found.main());
            let (left, top, right, bottom) = found.desktop;
            assert_eq!(
                (right - left, bottom - top),
                (
                    i32::try_from(main.width).unwrap(),
                    i32::try_from(main.height).unwrap()
                )
            );
        }
        for monitor in &here {
            assert!(monitor.modes.iter().filter(|mode| mode.desktop).count() <= 1);
        }
    }

    /// Of two displays of one model without serial numbers, the saved one
    /// is told by its device path; a display whose modes are not listed
    /// shows its part of the desktop at 60 hertz.
    #[test]
    fn tells_twins_by_their_paths() {
        let left = identity("ACR", 0x091B, "", "XZ342CU P", "left");
        let right = identity("ACR", 0x091B, "", "XZ342CU P", "right");
        let monitors = [
            monitor(
                r"\\.\DISPLAY1",
                (0, 0, 3440, 1440),
                left,
                &[(3440, 1440, 100)],
            ),
            monitor(r"\\.\DISPLAY2", (3440, 0, 6880, 1440), right.clone(), &[]),
        ];
        let chosen = resolve(&monitors, Some(&right), None).unwrap();
        assert_eq!(chosen.monitor.device_name, r"\\.\DISPLAY2");
        assert_eq!(
            (chosen.mode.width, chosen.mode.height, chosen.mode.hertz),
            (3440, 1440, 60)
        );
        assert_eq!(whole_hertz(239.757), 240);
        assert_eq!(whole_hertz(59.94), 60);
    }
}
