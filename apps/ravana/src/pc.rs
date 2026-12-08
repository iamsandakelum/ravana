//! What Ravana knows of this PC when it shows the settings: the graphics
//! card the game runs on, its memory and driver, the main display with its
//! refresh rate, and every display on the desktop as a start chooses among
//! them. What a setting at `auto` comes to on this PC is read from them, as
//! the game's process reads it.

use ravana_core::graphics::RtxSeries;
use ravana_core::monitor::{Mode, Monitor, MonitorId};
use ravana_d3d::probe;
use ravana_sys::display::{self, Link, Product};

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
/// vendor `vendor`: known by the name Windows gives it, else its EDID's.
fn monitor(seen: &display::Monitor, vendor: u32) -> Monitor {
    let target = &seen.target;
    let edid = target.edid.as_ref();
    let name = if target.name.is_empty() {
        edid.map_or("", |edid| edid.name.as_str())
    } else {
        target.name.as_str()
    };
    let mode = |mode: display::Mode| Mode {
        width: mode.width,
        height: mode.height,
        hertz: mode.hertz,
    };
    Monitor {
        id: MonitorId::new(
            name,
            &target
                .product
                .as_ref()
                .map_or_else(String::new, Product::id),
            edid.map_or("", |edid| edid.serial.as_str()),
            edid.and_then(|edid| edid.number),
            target.port(),
            target.link == Link::Internal,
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

    use super::{Pc, monitors};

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
        for monitor in monitors(ravana_sys::display::edid::NVIDIA) {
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
