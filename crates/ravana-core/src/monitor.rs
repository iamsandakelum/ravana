//! The monitors a start can put the game on, who each is across starts,
//! and the mode asked of it. A monitor is known by what its EDID says of
//! it, its maker, model and serial number, and between monitors of one
//! model whose serial numbers are missing or alike by the connector it is on;
//! never by Windows' `DISPLAYn` names, which change as displays come and
//! go, nor by the card driving it, which a laptop's MUX changes. Pure: the
//! monitors come from Windows' display configuration through the launcher
//! or the game's process, or from a test.

use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

/// What a built-in panel's identity says after its maker and model.
const BUILT_IN: &str = "built-in";

/// The start of a display's GDI name, before `DISPLAY` and its number.
const GDI_PREFIX: &str = r"\\.\";

/// The word of a display's GDI name, before its number.
const DISPLAY: &str = "DISPLAY";

/// A mode a monitor can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mode {
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// Its refresh rate in whole hertz.
    pub hertz: u32,
}

impl fmt::Display for Mode {
    /// Writes it as `2560x1600 @ 240 Hz`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}x{} @ {} Hz",
            self.width, self.height, self.hertz
        )
    }
}

/// Who a monitor is across starts: the name it goes by, which no match
/// reads, its maker and model, its serial number and the connector it is
/// on, and whether it is the PC's own panel. `ravana.toml` keeps it as
/// [`Monitor::kept`] writes it: `Name (PRODUCT#SERIAL)`, such as
/// `Studio 27 (ABC1234#A1B2C3D4)`, where no other monitor connected has its
/// serial number, else `Name (PRODUCT@CONNECTOR)`, and `, built-in` after
/// either on the PC's own panel. A monitor read now holds both its serial
/// number and its connector, written `PRODUCT#SERIAL@CONNECTOR`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct MonitorId {
    /// The name it goes by, such as `Studio 27`; empty when not known.
    pub name: String,
    /// Its maker's PNP id and its model's code, such as `ABC1234`; empty
    /// when its EDID gives none.
    pub product: String,
    /// Its serial number from its EDID; empty without one.
    pub serial: String,
    /// The instance of its monitor device path, such as
    /// `5&20b&0&UID7`; empty when not known or not kept.
    pub connector: String,
    /// Whether it is the PC's own panel.
    pub built_in: bool,
}

impl MonitorId {
    /// The identity of a monitor named `name`, of maker and model
    /// `product`, whose EDID gives the serial descriptor `serial` and the
    /// serial number `number`, on the connector `connector`, the PC's own
    /// panel when `built_in`. Its serial is the descriptor's letters,
    /// digits, dots, dashes and underscores, else the number in eight hex
    /// digits, and none without a maker and model to go with it; its
    /// connector keeps what can stand in its text. The one way a display's
    /// identity is made: the launcher and the game's process both give it
    /// the plain values the display's record gives, so both make one
    /// identity of a display.
    pub fn new(
        name: &str,
        product: &str,
        serial: &str,
        number: Option<u32>,
        connector: &str,
        built_in: bool,
    ) -> Self {
        let product = product.trim().to_ascii_uppercase();
        let mut serial: String = serial
            .chars()
            .filter(|glyph| glyph.is_ascii_alphanumeric() || "-._".contains(*glyph))
            .collect();
        if serial.is_empty()
            && let Some(number) = number
        {
            serial = format!("{number:08X}");
        }
        if product.is_empty() {
            serial.clear();
        }
        Self {
            name: name.trim().to_owned(),
            product,
            serial,
            connector: connector
                .chars()
                .filter(|&glyph| fits_connector(glyph))
                .collect(),
            built_in,
        }
    }

    /// Its maker and model with its serial number and connector, as written
    /// inside the parentheses before any `built-in`.
    fn key(&self) -> String {
        let mut key = self.product.clone();
        if !self.serial.is_empty() {
            key.push('#');
            key.push_str(&self.serial);
        }
        if !self.connector.is_empty() {
            key.push('@');
            key.push_str(&self.connector);
        }
        key
    }
}

/// Whether `glyph` may stand in a connector as an identity writes it.
fn fits_connector(glyph: char) -> bool {
    glyph.is_ascii_graphic() && !"(),#@".contains(glyph)
}

/// Whether `product` is a maker's three-letter PNP id and four hex digits
/// of its model's code, such as `ABC1234`.
fn product_like(product: &str) -> bool {
    let bytes = product.as_bytes();
    bytes.len() == 7
        && bytes[..3].iter().all(u8::is_ascii_uppercase)
        && bytes[3..].iter().all(u8::is_ascii_hexdigit)
}

impl fmt::Display for MonitorId {
    /// Writes it as [`MonitorId`] says; without a name, the part inside the
    /// parentheses alone.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let key = self.key();
        let inner = match (self.built_in, key.is_empty()) {
            (true, true) => String::from(BUILT_IN),
            (true, false) => format!("{key}, {BUILT_IN}"),
            (false, _) => key,
        };
        if self.name.is_empty() {
            formatter.write_str(&inner)
        } else {
            write!(formatter, "{} ({inner})", self.name)
        }
    }
}

impl FromStr for MonitorId {
    type Err = String;

    /// Parses an identity in any of the forms [`MonitorId`] writes, with or
    /// without its name; the maker and model in any case.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        let wrong = || format!("{text:?} is not a monitor as ravana doctor lists it");
        let (name, inner) = text
            .strip_suffix(')')
            .and_then(|head| head.rsplit_once(" ("))
            .map_or(("", text), |(name, inner)| (name.trim(), inner));
        let (key, built_in) = match inner.rsplit_once(", ") {
            Some((key, BUILT_IN)) => (key, true),
            Some(_) => return Err(wrong()),
            None if inner == BUILT_IN => ("", true),
            None => (inner, false),
        };
        let (head, connector) = key.split_once('@').unwrap_or((key, ""));
        let (product, serial) = head.split_once('#').unwrap_or((head, ""));
        let product = product.to_ascii_uppercase();
        let serial_fits = serial
            .chars()
            .all(|glyph| glyph.is_ascii_alphanumeric() || "-._".contains(glyph));
        let fits = (product.is_empty() || product_like(&product))
            && serial_fits
            && connector.chars().all(fits_connector)
            && key.contains('#') != serial.is_empty()
            && key.contains('@') != connector.is_empty()
            && (serial.is_empty() || !product.is_empty())
            && (!product.is_empty() || !connector.is_empty() || built_in);
        if !fits {
            return Err(wrong());
        }
        Ok(Self {
            name: name.to_owned(),
            product,
            serial: serial.to_owned(),
            connector: connector.to_owned(),
            built_in,
        })
    }
}

/// The monitor a setting names, as `[game] monitor` and `RAVANA_MONITOR`
/// write it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum Wanted {
    /// Windows' main display, written `main`.
    Main,
    /// The display Windows calls `\\.\DISPLAYn` in this start, written
    /// `DISPLAYn`: for a Command Prompt only and never kept, as Windows may
    /// number its displays anew.
    Device(String),
    /// A monitor by who it is.
    Id(MonitorId),
}

impl FromStr for Wanted {
    type Err = String;

    /// Parses `main` or `auto`, a GDI name with or without its `\\.\`, or
    /// an identity, in any case.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("main") || text.eq_ignore_ascii_case("auto") {
            return Ok(Self::Main);
        }
        let bare = text.strip_prefix(GDI_PREFIX).unwrap_or(text);
        let number = bare
            .get(..DISPLAY.len())
            .filter(|word| word.eq_ignore_ascii_case(DISPLAY))
            .and_then(|_| bare.get(DISPLAY.len()..))
            .filter(|number| {
                !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit())
            });
        match number {
            Some(number) => Ok(Self::Device(format!("{GDI_PREFIX}{DISPLAY}{number}"))),
            None => text.parse().map(Self::Id),
        }
    }
}

impl TryFrom<String> for Wanted {
    type Error = String;

    /// Parses `text` as [`Wanted::from_str`] does, for `ravana.toml`.
    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for Wanted {
    /// Writes it as it parses: `main`, `DISPLAYn` or the identity.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Main => formatter.write_str("main"),
            Self::Device(device) => {
                formatter.write_str(device.strip_prefix(GDI_PREFIX).unwrap_or(device))
            }
            Self::Id(id) => id.fmt(formatter),
        }
    }
}

/// A mode's size a monitor is asked for, written `WxH`, as
/// `[game] resolution` and `RAVANA_RESOLUTION` hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct Resolution {
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
}

impl Resolution {
    /// The size of `mode`.
    pub const fn of(mode: Mode) -> Self {
        Self {
            width: mode.width,
            height: mode.height,
        }
    }

    /// Whether `mode` is of this size.
    pub const fn holds(self, mode: Mode) -> bool {
        self.width == mode.width && self.height == mode.height
    }
}

impl FromStr for Resolution {
    type Err = String;

    /// Parses `WxH`, such as `1920x1080`, both sides more than none.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let wrong = || format!("{text:?} is not a resolution such as 1920x1080");
        let (width, height) = text.trim().split_once(['x', 'X']).ok_or_else(wrong)?;
        let side = |side: &str| side.trim().parse::<u32>().ok().filter(|side| *side > 0);
        match (side(width), side(height)) {
            (Some(width), Some(height)) => Ok(Self { width, height }),
            _ => Err(wrong()),
        }
    }
}

impl TryFrom<String> for Resolution {
    type Error = String;

    /// Parses `text` as [`Resolution::from_str`] does, for `ravana.toml`.
    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for Resolution {
    /// Writes it as `1920x1080`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}x{}", self.width, self.height)
    }
}

/// A monitor on the desktop now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// Who it is across starts.
    pub id: MonitorId,
    /// Windows' GDI name for it, such as `\\.\DISPLAY1`: for this start's
    /// calls only.
    pub device: String,
    /// The LUID of the card that drives it now, as DXGI's `AdapterLuid`
    /// gives it.
    pub adapter: u64,
    /// Where its part of the desktop starts, in pixels.
    pub place: (i32, i32),
    /// Its part of the desktop's width and height, in pixels.
    pub size: (u32, u32),
    /// Whether it is Windows' main display, its part of the desktop
    /// starting at the origin.
    pub primary: bool,
    /// Its refresh rate in hertz as a numerator and a denominator; zeros
    /// when not known.
    pub refresh: (u32, u32),
    /// The modes it can show, each size and whole rate once, the largest
    /// first, then the fastest.
    pub modes: Vec<Mode>,
    /// Its native mode, one of `modes`; none when not known.
    pub native: Option<Mode>,
    /// The lowest and highest refresh rates its variable refresh runs at,
    /// in hertz, on the card the game draws on; none without.
    pub vrr: Option<(u32, u32)>,
}

impl Monitor {
    /// Who it is as `ravana.toml` keeps it while `monitors` are connected:
    /// by its serial number where no other of them of its maker and model
    /// has the same, else by its connector; the PC's own panel marked as such.
    pub fn kept(&self, monitors: &[Self]) -> MonitorId {
        let same = |one: &str, other: &str| one.eq_ignore_ascii_case(other);
        let twins = monitors
            .iter()
            .filter(|other| {
                same(&other.id.product, &self.id.product) && same(&other.id.serial, &self.id.serial)
            })
            .count();
        let mut id = self.id.clone();
        if !id.serial.is_empty() && twins <= 1 {
            id.connector.clear();
        } else {
            id.serial.clear();
        }
        id
    }

    /// Its refresh rate in hertz, when known.
    pub fn hertz(&self) -> Option<f64> {
        let (numerator, denominator) = self.refresh;
        (numerator != 0 && denominator != 0).then(|| f64::from(numerator) / f64::from(denominator))
    }

    /// The mode its desktop shows: its size, at the whole rate its modes
    /// list at that size nearest its refresh, else its refresh rounded;
    /// 0 Hz when its refresh is not known.
    pub fn desktop(&self) -> Mode {
        let (width, height) = self.size;
        let hertz = self.hertz().map_or(0, |hertz| {
            self.modes
                .iter()
                .filter(|mode| (mode.width, mode.height) == self.size)
                .min_by(|one, other| {
                    (f64::from(one.hertz) - hertz)
                        .abs()
                        .total_cmp(&(f64::from(other.hertz) - hertz).abs())
                })
                .map_or_else(|| whole(hertz), |mode| mode.hertz)
        });
        Mode {
            width,
            height,
            hertz,
        }
    }
}

/// `hertz` to the nearest whole hertz; 0 for a rate below half a hertz or
/// not a number.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a display's refresh rate, clamped to the range of u32 first"
)]
fn whole(hertz: f64) -> u32 {
    hertz.round().clamp(0.0, f64::from(u32::MAX)) as u32
}

/// The monitor among `monitors` that `wanted` names; none when it is not
/// there, and the caller then takes Windows' main display at its desktop
/// mode. `main` names Windows' main display, else the first; a GDI name
/// the display Windows calls so now; an identity, in turn, the one monitor
/// of the same maker, model and serial number, two or more of them passed
/// over, the only one of that maker and model, the one of that maker and
/// model on the same connector, and, for a built-in panel, the built-in panel.
/// Names are never read.
pub fn resolve<'a>(wanted: &Wanted, monitors: &'a [Monitor]) -> Option<&'a Monitor> {
    match wanted {
        Wanted::Main => monitors
            .iter()
            .find(|monitor| monitor.primary)
            .or_else(|| monitors.first()),
        Wanted::Device(device) => monitors
            .iter()
            .find(|monitor| monitor.device.eq_ignore_ascii_case(device)),
        Wanted::Id(id) => find(id, monitors),
    }
}

/// The monitor among `monitors` that is `id`, as [`resolve`] finds it.
fn find<'a>(id: &MonitorId, monitors: &'a [Monitor]) -> Option<&'a Monitor> {
    let same = |one: &str, other: &str| !one.is_empty() && one.eq_ignore_ascii_case(other);
    let of_product = || {
        monitors
            .iter()
            .filter(|monitor| same(&id.product, &monitor.id.product))
    };
    only(of_product().filter(|monitor| same(&id.serial, &monitor.id.serial)))
        .or_else(|| only(of_product()))
        .or_else(|| {
            monitors.iter().find(|monitor| {
                monitor.id.product.eq_ignore_ascii_case(&id.product)
                    && same(&id.connector, &monitor.id.connector)
            })
        })
        .or_else(|| {
            monitors
                .iter()
                .find(|monitor| id.built_in && monitor.id.built_in)
        })
}

/// The one item `found` yields; none when it yields none or more than one.
fn only<T>(mut found: impl Iterator<Item = T>) -> Option<T> {
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests;
