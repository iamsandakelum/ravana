//! What Ravana knows of this PC when it shows the settings: the graphics
//! card the game runs on, its memory and driver, whether it has
//! hardware-accelerated GPU scheduling on, the main display with its
//! refresh rate, and every monitor on the desktop as a start chooses among
//! them. What a setting at `auto` comes to on this PC is read from them, as
//! the game's process reads it.

use std::path::Path;

use ravana_core::graphics::{CardFacts, RtxSeries, amd_card};
use ravana_core::monitor::Monitor;
use ravana_core::routes::{self, Routes};
use ravana_d3d::probe;
use ravana_sys::scheduling::{Scheduling, Standing};

use crate::get::Extra;

/// What keeps DLSS's frames from being made on a card that makes them for
/// want of hardware-accelerated GPU scheduling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SchedulingOff {
    /// It is off.
    Off,
    /// It is turned on, and takes effect once the PC restarts.
    UntilRestart,
    /// It was turned on before the PC started, and Windows kept it off.
    Unheeded,
}

/// This PC, as the settings see it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Pc {
    /// The graphics card's name, cleaned for a panel.
    pub(crate) card: Option<String>,
    /// Its own memory, in bytes; zero when not known.
    pub(crate) card_memory: u64,
    /// Its locally unique id, which the monitors it drives carry, when
    /// known.
    pub(crate) card_luid: Option<u64>,
    /// Its driver's version, as its maker numbers it.
    pub(crate) driver: Option<String>,
    /// Whether that driver is older than the oldest Ravana is known to
    /// work with.
    pub(crate) driver_old: bool,
    /// Hardware-accelerated GPU scheduling on the card, as its driver and
    /// Windows' switch say; none where no card is known.
    pub(crate) scheduling: Option<Scheduling>,
    /// The main display's size in pixels.
    pub(crate) display: Option<(u32, u32)>,
    /// The main display's refresh rate in hertz.
    pub(crate) refresh: Option<f64>,
    /// Every monitor on the desktop, the main one first.
    pub(crate) monitors: Vec<Monitor>,
    /// The routes frames took to the monitors at their last full-screen
    /// starts, as the game's process keeps them; none until read.
    pub(crate) routes: Routes,
}

impl Pc {
    /// This PC, looked up: a moment, as no device is made.
    pub(crate) fn look() -> Self {
        let card = probe::preferred_card().ok();
        let output = probe::main_output();
        let refresh = output
            .as_ref()
            .and_then(|output| ravana_sys::display::target(&output.device_name, ""))
            .and_then(|target| target.hertz());
        Self {
            card: card
                .as_ref()
                .map(|card| ravana_core::panel::clean(&card.name)),
            card_memory: card.as_ref().map_or(0, |card| card.memory),
            card_luid: card.as_ref().map(|card| card.luid),
            driver: card.as_ref().and_then(|card| {
                card.driver
                    .map(|driver| crate::words::driver(&card.name, driver))
            }),
            driver_old: card.as_ref().is_some_and(|card| {
                card.driver
                    .is_some_and(|driver| crate::words::driver_too_old(&card.name, driver))
            }),
            scheduling: card.as_ref().map(|card| Scheduling::read(card.luid)),
            display: output.map(|output| (output.width, output.height)),
            refresh,
            monitors: probe::monitors(),
            routes: Routes::default(),
        }
    }

    /// This PC with the routes frames took to its monitors at their last
    /// full-screen starts, as the routes file in the cache folder `cache`
    /// keeps them; none where it holds none.
    #[must_use]
    pub(crate) fn with_routes(mut self, cache: &Path) -> Self {
        self.routes = Routes::read(&cache.join(routes::FILE));
        self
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

    /// Whether the card is an AMD card, which Ravana's choice of upscaling
    /// takes AMD FSR on: its name says so, as no other maker's does.
    pub(crate) fn amd(&self) -> bool {
        self.card.as_deref().is_some_and(amd_card)
    }

    /// What keeps DLSS's frames from being made on a card that makes them,
    /// an RTX 40 or 50, for want of hardware-accelerated GPU scheduling:
    /// off where the card supports it, or where its driver does not say and
    /// the switch is turned off; turned on, waiting for the PC to restart;
    /// or turned on before the PC started and kept off by Windows. None on
    /// any other card, which DLSS makes no frames on, and where scheduling
    /// is on, not supported or not known.
    pub(crate) fn scheduling_off(&self) -> Option<SchedulingOff> {
        let scheduling = self.scheduling?;
        if !self.series().makes_frames() || !scheduling.off() {
            return None;
        }
        Some(match scheduling {
            Scheduling::Supported {
                switch: Standing::Restart,
                ..
            } => SchedulingOff::UntilRestart,
            Scheduling::Supported {
                switch: Standing::Unheeded,
                ..
            } => SchedulingOff::Unheeded,
            Scheduling::Supported {
                switch: Standing::Agrees,
                ..
            }
            | Scheduling::Unsupported
            | Scheduling::Switch(_) => SchedulingOff::Off,
        })
    }

    /// What the upscaling left to Ravana is chosen by on this PC with the
    /// downloads `kept` here.
    pub(crate) fn facts(&self, kept: &[Extra]) -> CardFacts {
        CardFacts {
            series: self.series(),
            amd: self.amd(),
            memory: self.card_memory,
            dlss: kept.contains(&Extra::Dlss),
            fsr: kept.contains(&Extra::Fsr),
        }
    }
}

#[cfg(test)]
mod tests {
    use ravana_core::graphics::RtxSeries;
    use ravana_core::routes::{FILE, Route, Routes};
    use ravana_sys::scheduling::{Scheduling, Standing, Switch};

    use super::{Pc, SchedulingOff};
    use crate::get::Extra;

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

    /// The routes the game kept in the cache folder are read with this PC,
    /// and none where the folder holds no routes file.
    #[test]
    fn reads_the_routes_kept() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(
            Pc::default().with_routes(folder.path()).routes,
            Routes::default()
        );
        let routes = Routes::default().with(Route {
            monitor: String::from("Studio 27 (ABC1234) #0123abcd"),
            card: String::from("Card A"),
            direct: true,
            same_card: true,
            fills: true,
        });
        routes.write(&folder.path().join(FILE)).unwrap();
        assert_eq!(Pc::default().with_routes(folder.path()).routes, routes);
    }

    /// An AMD card is told by its name, desktop and laptop alike, and is no
    /// RTX card; the facts the upscaling is chosen by follow the card and
    /// the downloads here.
    #[test]
    fn amd_cards_by_name() {
        let named = |name: &str| Pc {
            card: Some(String::from(name)),
            card_memory: 16 << 30,
            ..Pc::default()
        };
        let amd = named("AMD Radeon RX 7900 XTX");
        assert!(amd.amd() && !amd.rtx());
        assert!(named("AMD Radeon RX 7600M XT").amd());
        assert!(!pc(8).amd() && !Pc::default().amd());
        let facts = amd.facts(&[Extra::Fsr]);
        assert!(facts.amd && facts.fsr && !facts.dlss);
        assert_eq!((facts.series, facts.memory), (RtxSeries::None, 16 << 30));
        let laptop = pc(8).facts(&[Extra::Dlss, Extra::D3d12]);
        assert!(laptop.dlss && !laptop.fsr && !laptop.amd);
        assert_eq!(laptop.series, RtxSeries::Fifty);
    }

    /// Scheduling keeps DLSS's frames from being made on an RTX 40 or 50
    /// alone: off where the card supports it, or where the switch alone
    /// says off; until a restart where the switch was turned on since the
    /// PC started; unheeded where it was turned on before; and nothing
    /// where it is on, whatever the switch says, not supported, not known,
    /// or the switch alone says on or nothing. On an RTX 30, an AMD or an
    /// Intel card, or with no card known, nothing keeps them, as none are
    /// made there.
    #[test]
    fn scheduling_keeps_dlss_frames_off() {
        let supported = |on, switch| {
            Some(Scheduling::Supported {
                on,
                by_default: false,
                switch,
            })
        };
        let with = |name: &str, scheduling| Pc {
            card: Some(String::from(name)),
            scheduling,
            ..Pc::default()
        };
        for card in [
            "NVIDIA GeForce RTX 5070 Laptop GPU",
            "NVIDIA GeForce RTX 4090",
        ] {
            assert_eq!(
                with(card, supported(false, Standing::Agrees)).scheduling_off(),
                Some(SchedulingOff::Off)
            );
            assert_eq!(
                with(card, Some(Scheduling::Switch(Switch::Off))).scheduling_off(),
                Some(SchedulingOff::Off)
            );
            assert_eq!(
                with(card, supported(false, Standing::Restart)).scheduling_off(),
                Some(SchedulingOff::UntilRestart)
            );
            assert_eq!(
                with(card, supported(false, Standing::Unheeded)).scheduling_off(),
                Some(SchedulingOff::Unheeded)
            );
            for scheduling in [
                supported(true, Standing::Agrees),
                supported(true, Standing::Restart),
                supported(true, Standing::Unheeded),
                Some(Scheduling::Unsupported),
                Some(Scheduling::Switch(Switch::On)),
                Some(Scheduling::Switch(Switch::Unset)),
                None,
            ] {
                assert_eq!(
                    with(card, scheduling).scheduling_off(),
                    None,
                    "{card} {scheduling:?}"
                );
            }
        }
        for card in [
            "NVIDIA GeForce RTX 3080",
            "AMD Radeon RX 7900 XTX",
            "Intel(R) Arc(TM) A770 Graphics",
        ] {
            assert_eq!(
                with(card, supported(false, Standing::Agrees)).scheduling_off(),
                None,
                "{card}"
            );
        }
        let unnamed = Pc {
            scheduling: supported(false, Standing::Agrees),
            ..Pc::default()
        };
        assert_eq!(unnamed.scheduling_off(), None);
    }

    /// This PC is looked up without a device, and what it finds has a
    /// size and a name where it is found at all, its scheduling read for
    /// the card found, and its monitors with it, the card that draws
    /// driving one of them or none.
    #[test]
    fn looks_at_this_pc() {
        let here = Pc::look();
        if let Some((width, height)) = here.display {
            assert!(width > 0 && height > 0);
        }
        assert!(here.card.as_ref().is_none_or(|name| !name.is_empty()));
        assert_eq!(here.scheduling.is_some(), here.card.is_some());
        assert!(here.card_luid.is_none_or(|luid| luid != 0));
        assert!(
            here.monitors
                .iter()
                .all(|monitor| monitor.size.0 > 0 && monitor.size.1 > 0)
        );
    }
}
