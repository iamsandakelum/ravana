//! What Ravana knows of this PC when it shows the settings: the graphics
//! card the game runs on, its memory and driver, the main display with its
//! refresh rate, and every display on the desktop as a start chooses among
//! them. What a setting at `auto` comes to on this PC is read from them, as
//! the game's process reads it.

use ravana_core::graphics::RtxSeries;
use ravana_core::monitor::{Mode, Monitor, MonitorId};
use ravana_d3d::probe;
use ravana_sys::display;

/// This PC, as the settings see it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Pc {
    /// The graphics card's name, cleaned for a panel.
    pub(crate) card: Option<String>,
    /// Its own memory, in bytes; zero when not known.
    pub(crate) card_memory: u64,
    /// Its driver's version, as its maker numbers it.
    pub(crate) driver: Option<String>,
    /// Whether that driver is older than the oldest Ravana is known to
    /// work with.
    pub(crate) driver_old: bool,
    /// The main display's size in pixels.
    pub(crate) display: Option<(u32, u32)>,
    /// The main display's refresh rate in hertz.
    pub(crate) refresh: Option<f64>,
}

impl Pc {
    /// This PC, looked up: a moment, as no device is made.
    pub(crate) fn look() -> Self {
        let card = probe::preferred_card().ok();
        let output = probe::main_output();
        let refresh = output
            .as_ref()
            .and_then(|output| display::target(&output.device_name, ""))
            .and_then(|target| target.hertz());
        Self {
            card: card
                .as_ref()
                .map(|card| ravana_core::panel::clean(&card.name)),
            card_memory: card.as_ref().map_or(0, |card| card.memory),
            driver: card.as_ref().and_then(|card| {
                card.driver
                    .map(|driver| crate::words::driver(&card.name, driver))
            }),
            driver_old: card.as_ref().is_some_and(|card| {
                card.driver
                    .is_some_and(|driver| crate::words::driver_too_old(&card.name, driver))
            }),
            display: output.map(|output| (output.width, output.height)),
            refresh,
        }
    }

    /// The card's memory in whole gigabytes, as cards are sold; `None`
    /// when not known.
    pub(crate) fn card_gigabytes(&self) -> Option<u64> {
        ravana_core::choices::card_gigabytes(self.card_memory)
    }

    /// The card's RTX series, as its name tells it; none when no card is
    /// known.
    pub(crate) fn series(&self) -> RtxSeries {
        self.card
            .as_deref()
            .map_or(RtxSeries::None, RtxSeries::of_name)
    }

    /// Whether the card is an NVIDIA RTX card, which DLSS needs: its name
    /// says RTX, as no other maker's does.
    pub(crate) fn rtx(&self) -> bool {
        self.series().rtx()
    }
}

/// Every display on the desktop now, the main one first, as a start
/// chooses among them: who each is across starts, the card that drives it,
/// its modes, and its variable refresh on a card of PCI vendor `vendor`,
/// the one the game draws on.
pub(crate) fn monitors(vendor: u32) -> Vec<Monitor> {
    display::monitors()
        .iter()
        .map(|seen| monitor(seen, vendor))
        .collect()
}

/// The display `seen`, its variable refresh judged for a card of PCI
/// vendor `vendor`, its identity made by ravana-core's one constructor
/// from the plain values its record gives, as the game's process makes it.
fn monitor(seen: &display::Monitor, vendor: u32) -> Monitor {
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
        vrr: target.verdict(vendor).variable.map(|found| found.range),
    }
}

#[cfg(test)]
mod tests {
    use ravana_core::graphics::RtxSeries;
    use ravana_core::monitor::MonitorId;
    use ravana_sys::display::edid::{Edid, NVIDIA};
    use ravana_sys::display::{self, Link, Modes, Product, Target};

    use super::{Pc, monitor, monitors};

    /// A made-up display's record: `Studio 27` to Windows and its EDID, of
    /// maker and model `ABC1234`, connected from outside on a made-up port,
    /// its EDID giving no serial number.
    fn record() -> display::Monitor {
        display::Monitor {
            device: String::from(r"\\.\DISPLAY2"),
            place: (0, 0),
            rotation: 0,
            adapter: 0xA001,
            primary: true,
            target: Target {
                size: (2560, 1440),
                refresh: (144, 1),
                link: Link::External,
                name: String::from("Studio 27"),
                product: Some(Product {
                    maker: String::from("ABC"),
                    code: 0x1234,
                }),
                technology: 10,
                edid: Some(Edid {
                    name: String::from("Studio 27"),
                    ..Edid::default()
                }),
                path: String::from(
                    r"\\?\DISPLAY#ABC1234#5&20b&0&UID7#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}",
                ),
            },
            modes: Modes::default(),
        }
    }

    /// The launcher's monitor and the identity ravana-core's one
    /// constructor makes from the plain values a display's record gives, as
    /// the game's process makes it, are one and read back from their text:
    /// for a serial descriptor, a serial number alone, a port without
    /// either, the PC's own panel, a display Windows gives no name, which
    /// goes by its EDID's, and one without an EDID.
    #[test]
    fn the_launcher_and_the_game_make_one_id_of_a_display() {
        let with = |change: fn(&mut display::Monitor)| {
            let mut seen = record();
            change(&mut seen);
            seen
        };
        let cases = [
            (
                with(|seen| {
                    seen.target.edid.as_mut().unwrap().serial = String::from("A1B2C3D4");
                }),
                "Studio 27 (ABC1234#A1B2C3D4@5&20b&0&UID7)",
            ),
            (
                with(|seen| seen.target.edid.as_mut().unwrap().number = Some(42)),
                "Studio 27 (ABC1234#0000002A@5&20b&0&UID7)",
            ),
            (record(), "Studio 27 (ABC1234@5&20b&0&UID7)"),
            (
                with(|seen| seen.target.link = Link::Internal),
                "Studio 27 (ABC1234@5&20b&0&UID7, built-in)",
            ),
            (
                with(|seen| {
                    seen.target.name.clear();
                    seen.target.edid.as_mut().unwrap().name = String::from("Panel EDID");
                }),
                "Panel EDID (ABC1234@5&20b&0&UID7)",
            ),
            (
                with(|seen| {
                    seen.target.name.clear();
                    seen.target.product = None;
                    seen.target.edid = None;
                }),
                "@5&20b&0&UID7",
            ),
        ];
        for (seen, text) in cases {
            let said = seen.target.identity();
            let game = MonitorId::new(
                said.name,
                &said.product,
                said.serial,
                said.number,
                said.port,
                said.built_in,
            );
            let launcher = monitor(&seen, NVIDIA).id;
            assert_eq!(launcher, game, "{text}");
            assert_eq!(launcher.to_string(), text);
            assert_eq!(text.parse::<MonitorId>(), Ok(game), "{text}");
        }
    }

    /// A PC with a card of `gigabytes`.
    fn pc(gigabytes: u64) -> Pc {
        Pc {
            card: Some(String::from("NVIDIA GeForce RTX 5070 Laptop GPU")),
            card_memory: gigabytes << 30,
            ..Pc::default()
        }
    }

    /// A card's memory reads in whole gigabytes, rounded up as cards are
    /// sold, and a card of unknown memory reads none.
    #[test]
    fn memory_reads_in_gigabytes() {
        assert_eq!(pc(8).card_gigabytes(), Some(8));
        assert_eq!(
            Pc {
                card_memory: (8 << 30) - (100 << 20),
                ..Pc::default()
            }
            .card_gigabytes(),
            Some(8)
        );
        assert_eq!(pc(0).card_gigabytes(), None);
    }

    /// An NVIDIA RTX card is told by its name, in any case, and its series
    /// with it, the laptop's an RTX 50; other cards, and a PC whose card is
    /// not known, are not RTX cards.
    #[test]
    fn rtx_cards_by_name() {
        assert!(pc(8).rtx());
        assert_eq!(pc(8).series(), RtxSeries::Fifty);
        assert_eq!(Pc::default().series(), RtxSeries::None);
        let named = |name: &str| Pc {
            card: Some(String::from(name)),
            ..Pc::default()
        };
        assert!(named("NVIDIA RTX A2000").rtx());
        assert!(named("quadro rtx 4000").rtx());
        assert!(!named("NVIDIA GeForce GTX 1660 SUPER").rtx());
        assert!(!named("AMD Radeon RX 7900 XTX").rtx());
        assert!(!named("Intel(R) Arc(TM) A770 Graphics").rtx());
        assert!(!Pc::default().rtx());
    }

    /// This PC is looked up without a device, and what it finds has a
    /// size and a name where it is found at all.
    #[test]
    fn looks_at_this_pc() {
        let here = Pc::look();
        if let Some((width, height)) = here.display {
            assert!(width > 0 && height > 0);
        }
        assert!(here.card.as_ref().is_none_or(|name| !name.is_empty()));
    }

    /// Each display on this PC's desktop reads as a monitor whose identity
    /// reads back from its text, at a desktop mode of its own size, with
    /// its native mode among its modes.
    #[test]
    fn reads_this_pcs_monitors() {
        for monitor in monitors(NVIDIA) {
            let text = monitor.id.to_string();
            assert_eq!(text.parse().ok(), Some(monitor.id.clone()), "{text}");
            assert_eq!(
                (monitor.desktop().width, monitor.desktop().height),
                monitor.size
            );
            assert!(
                monitor
                    .native
                    .is_none_or(|native| monitor.modes.contains(&native)),
                "{monitor:?}"
            );
        }
    }
}
