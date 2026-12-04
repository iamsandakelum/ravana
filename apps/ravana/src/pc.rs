//! What Ravana knows of this PC when it shows the settings: the graphics
//! card the game runs on, its memory and driver, and the main display with
//! its refresh rate. What a setting at `auto` comes to on this PC is read
//! from them, as the game's process reads it.

use ravana_core::graphics::TextureDetail;
use ravana_d3d::probe;

/// This PC, as the settings see it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Pc {
    /// The graphics card's name, cleaned for a panel.
    pub(crate) card: Option<String>,
    /// Its own memory, in bytes; zero when not known.
    pub(crate) card_memory: u64,
    /// Its driver's version, as its maker numbers it.
    pub(crate) driver: Option<String>,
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
            .and_then(|output| ravana_sys::display::target(&output.device_name, ""))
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
            display: output.map(|output| (output.width, output.height)),
            refresh,
        }
    }

    /// The card's memory in whole gigabytes, as cards are sold; `None`
    /// when not known.
    pub(crate) fn card_gigabytes(&self) -> Option<u64> {
        (self.card_memory > 0).then(|| self.card_memory.div_ceil(1 << 30))
    }

    /// Whether textures come on demand with `setting` on this card.
    pub(crate) fn textures_on_demand(&self, setting: TextureDetail) -> bool {
        self.card_memory > 0 && setting.on_demand(self.card_memory)
    }
}

#[cfg(test)]
mod tests {
    use ravana_core::graphics::TextureDetail;

    use super::Pc;

    /// A PC with a card of `gigabytes`.
    fn pc(gigabytes: u64) -> Pc {
        Pc {
            card: Some(String::from("NVIDIA GeForce RTX 5070 Laptop GPU")),
            card_memory: gigabytes << 30,
            ..Pc::default()
        }
    }

    /// Auto keeps every texture whole on a card of 12 GB or more, and on
    /// demand on a smaller one; a card of unknown memory says neither.
    #[test]
    fn textures_follow_the_card() {
        assert!(pc(8).textures_on_demand(TextureDetail::Auto));
        assert!(!pc(16).textures_on_demand(TextureDetail::Auto));
        assert!(!pc(8).textures_on_demand(TextureDetail::All));
        assert!(!pc(0).textures_on_demand(TextureDetail::OnDemand));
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
}
