//! The monitors on the desktop as a start chooses among them, read one way
//! for the launcher, `ravana doctor` and the game's process alike: each
//! display Windows' display configuration shows, as ravana-sys reads it,
//! made into ravana-core's monitor, its identity by ravana-core's one
//! constructor from the plain values the display's record gives, with its
//! modes, the card that drives it and its variable refresh on the card
//! Ravana draws on.

use ravana_core::monitor::{Mode, Monitor, MonitorId};
use ravana_sys::display;

/// Every monitor on the desktop now, the main one first: who each is, the
/// card that drives it, its modes, and its variable refresh on the card
/// DXGI ranks first for high performance, which Ravana draws on.
pub fn monitors() -> Vec<Monitor> {
    let vendor = super::preferred_card().map_or(0, |card| card.vendor.pci_id());
    display::monitors()
        .iter()
        .map(|seen| monitor(seen, vendor))
        .collect()
}

/// The display `seen` as a monitor, its variable refresh judged for a card
/// of PCI vendor `vendor`.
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
            said.connector,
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
    use ravana_core::monitor::MonitorId;
    use ravana_sys::display::edid::{Edid, NVIDIA};
    use ravana_sys::display::{self, Link, Modes, Product, Target};

    use super::{monitor, monitors};

    /// A made-up display's record: `Studio 27` to Windows and its EDID, of
    /// maker and model `ABC1234`, connected from outside on a made-up
    /// connector, its EDID giving no serial number.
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

    /// A display's monitor carries the identity ravana-core's one
    /// constructor makes from the plain values its record gives, as anything
    /// else making one from the record would, and it reads back from its
    /// text: for a serial descriptor, a serial number alone, a connector
    /// without either, the PC's own panel, a display Windows gives no name,
    /// which goes by its EDID's, and one without an EDID.
    #[test]
    fn a_display_makes_one_id() {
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
            let made = MonitorId::new(
                said.name,
                &said.product,
                said.serial,
                said.number,
                said.connector,
                said.built_in,
            );
            let read = monitor(&seen, NVIDIA).id;
            assert_eq!(read, made, "{text}");
            assert_eq!(read.to_string(), text);
            assert_eq!(text.parse::<MonitorId>(), Ok(made), "{text}");
        }
    }

    /// Each display on this PC's desktop reads as a monitor whose identity
    /// reads back from its text, at a desktop mode of its own size, with
    /// its native mode among its modes; the main one first.
    #[test]
    fn reads_this_pcs_monitors() {
        let found = monitors();
        if found.iter().any(|monitor| monitor.primary) {
            assert!(found[0].primary);
        }
        for monitor in &found {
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
