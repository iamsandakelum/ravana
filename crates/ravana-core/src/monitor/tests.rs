use super::{Mode, Monitor, MonitorId, Wanted, resolve};

/// The mode `width` by `height` at `hertz`.
const fn mode(width: u32, height: u32, hertz: u32) -> Mode {
    Mode {
        width,
        height,
        hertz,
    }
}

/// A made-up monitor with the identity `id`, called `device` in this start,
/// driven by the card `adapter`, its part of the desktop at `place`.
fn monitor(id: MonitorId, device: &str, adapter: u64, place: (i32, i32)) -> Monitor {
    Monitor {
        id,
        device: String::from(device),
        adapter,
        place,
        size: (2560, 1440),
        primary: place == (0, 0),
        refresh: (144_000, 1000),
        modes: vec![mode(2560, 1440, 144), mode(2560, 1440, 60)],
        native: Some(mode(2560, 1440, 144)),
        vrr: Some((48, 144)),
    }
}

/// The identity `text` names.
fn id(text: &str) -> MonitorId {
    text.parse().unwrap()
}

/// The monitor among `monitors` that the identity `text` resolves to, by
/// its device.
fn resolved<'a>(text: &str, monitors: &'a [Monitor]) -> Option<&'a str> {
    resolve(&Wanted::Id(id(text)), monitors).map(|monitor| monitor.device.as_str())
}

/// An identity writes as `Name (PRODUCT#SERIAL)`, with the port in place
/// of a serial number it lacks or cannot pair with a maker and model, and
/// `built-in` on the PC's own panel, the serial descriptor's text before
/// the base block's number; each reads back as written, with or without
/// its name, and `main` and GDI names read as such. Text that is none of
/// these is refused.
#[test]
fn identities_round_trip_through_their_text() {
    let written = [
        (
            MonitorId::new(
                "Studio 27",
                "abc1234",
                "A1B2-C3D4",
                Some(9),
                "1&aa&0&UID1",
                false,
            ),
            "Studio 27 (ABC1234#A1B2-C3D4)",
        ),
        (
            MonitorId::new("Studio 27", "ABC1234", "", Some(0x1234_ABCD), "", false),
            "Studio 27 (ABC1234#1234ABCD)",
        ),
        (
            MonitorId::new("Desk 24", "DEF5678", " ", None, "1&aa&0&UID1", false),
            "Desk 24 (DEF5678@1&aa&0&UID1)",
        ),
        (
            MonitorId::new("Panel 16", "XYZ0F00", "", None, "1&bb&0&UID2", true),
            "Panel 16 (XYZ0F00, built-in)",
        ),
        (
            MonitorId::new("Wide (34)", "ABC1234", "SN 1/2", None, "", false),
            "Wide (34) (ABC1234#SN12)",
        ),
        (
            MonitorId::new("", "ABC1234", "A1B2", None, "", true),
            "ABC1234#A1B2, built-in",
        ),
        (
            MonitorId::new("Virtual", "", "SN1", Some(5), "2&cc&0&UID3", false),
            "Virtual (@2&cc&0&UID3)",
        ),
    ];
    for (identity, text) in written {
        assert_eq!(identity.to_string(), text);
        assert_eq!(id(text), identity, "{text}");
        assert_eq!(
            text.parse::<Wanted>(),
            Ok(Wanted::Id(identity.clone())),
            "{text}"
        );
    }
    assert_eq!(
        id("abc1234#A1B2"),
        MonitorId::new("", "ABC1234", "A1B2", None, "", false)
    );
    assert_eq!("main".parse::<Wanted>(), Ok(Wanted::Main));
    assert_eq!(" Main ".parse::<Wanted>(), Ok(Wanted::Main));
    for device in ["DISPLAY2", r"\\.\display2"] {
        assert_eq!(
            device.parse::<Wanted>(),
            Ok(Wanted::Device(String::from(r"\\.\DISPLAY2")))
        );
    }
    assert_eq!(
        Wanted::Device(String::from(r"\\.\DISPLAY2")).to_string(),
        "DISPLAY2"
    );
    assert_eq!(Wanted::Main.to_string(), "main");
    for wrong in [
        "",
        "Studio 27",
        "Studio 27 (old)",
        "ABC1234#",
        "ABC1234@",
        "Studio 27 (ABC1234#A1B2, spare)",
        "Odd (#SN1)",
        "DISPLAY",
    ] {
        assert!(wrong.parse::<Wanted>().is_err(), "{wrong}");
    }
}

/// A monitor is matched by its maker, model and serial number whatever
/// name either side gives it, beside another of its model.
#[test]
fn a_name_does_not_change_the_match() {
    let monitors = [
        monitor(id("Studio 27 (ABC1234#ZZZZ)"), r"\\.\DISPLAY1", 7, (0, 0)),
        monitor(id("Renamed (ABC1234#A1B2)"), r"\\.\DISPLAY2", 7, (2560, 0)),
    ];
    assert_eq!(
        resolved("Studio 27 (ABC1234#A1B2)", &monitors),
        Some(r"\\.\DISPLAY2")
    );
    assert_eq!(resolved("ABC1234#A1B2", &monitors), Some(r"\\.\DISPLAY2"));
    assert_eq!(
        resolved("Anything (abc1234#a1b2)", &monitors),
        Some(r"\\.\DISPLAY2")
    );
}

/// A laptop's panel is found again after its MUX moves it to the other
/// card, with another device path, card and GDI name: as the only monitor
/// of its model, and as the built-in panel beside a monitor of its model.
#[test]
fn the_built_in_panel_survives_the_adapter_switch() {
    let saved = MonitorId::new("Panel 16", "XYZ0F00", "", None, "4&10a&0&UID1", true);
    let saved = id(&saved.to_string());
    let moved = monitor(
        MonitorId::new("Panel 16", "XYZ0F00", "", None, "4&20b&0&UID9", true),
        r"\\.\DISPLAY3",
        9,
        (0, 0),
    );
    let twin = monitor(
        MonitorId::new("Panel 16", "XYZ0F00", "", None, "5&30c&0&UID2", false),
        r"\\.\DISPLAY4",
        7,
        (2560, 0),
    );
    let wanted = Wanted::Id(saved);
    assert_eq!(
        resolve(&wanted, std::slice::from_ref(&moved)).map(|found| found.adapter),
        Some(9)
    );
    assert_eq!(
        resolve(&wanted, &[twin, moved]).map(|found| found.device.as_str()),
        Some(r"\\.\DISPLAY3")
    );
}

/// Two monitors of one model without serial numbers are told apart by
/// their ports; a port neither is on finds neither, and with one of them
/// alone connected that one is found.
#[test]
fn two_identical_monitors_part_by_port() {
    let desk = |port: &str| MonitorId::new("Desk 24", "DEF5678", "", None, port, false);
    let monitors = [
        monitor(desk("3&ab&0&UID1"), r"\\.\DISPLAY1", 7, (0, 0)),
        monitor(desk("3&ab&0&UID2"), r"\\.\DISPLAY2", 7, (1920, 0)),
    ];
    let saved = |port: &str| desk(port).to_string();
    assert_eq!(
        resolved(&saved("3&ab&0&UID2"), &monitors),
        Some(r"\\.\DISPLAY2")
    );
    assert_eq!(
        resolved(&saved("3&ab&0&UID1"), &monitors),
        Some(r"\\.\DISPLAY1")
    );
    assert_eq!(resolved(&saved("3&ab&0&UID3"), &monitors), None);
    assert_eq!(
        resolved(&saved("3&ab&0&UID2"), &monitors[..1]),
        Some(r"\\.\DISPLAY1")
    );
}

/// A monitor that is not connected resolves to none, as does a GDI name
/// Windows does not give now; `main` is Windows' main display, the first
/// without one, and none without monitors.
#[test]
fn a_missing_monitor_resolves_to_none() {
    let monitors = [
        monitor(
            id("Desk 24 (DEF5678@3&ab&0&UID1)"),
            r"\\.\DISPLAY2",
            7,
            (-1920, 0),
        ),
        monitor(
            id("Panel 16 (XYZ0F00, built-in)"),
            r"\\.\DISPLAY1",
            9,
            (0, 0),
        ),
    ];
    assert_eq!(resolved("Studio 27 (ABC1234#A1B2)", &monitors), None);
    assert_eq!(resolved("Studio 27 (ABC1234@3&ab&0&UID1)", &monitors), None);
    let device = |text: &str| {
        resolve(&text.parse().unwrap(), &monitors).map(|monitor| monitor.device.as_str())
    };
    assert_eq!(device("DISPLAY9"), None);
    assert_eq!(device("display2"), Some(r"\\.\DISPLAY2"));
    assert_eq!(device("main"), Some(r"\\.\DISPLAY1"));
    let mut away = monitors.clone();
    away[1].primary = false;
    assert_eq!(
        resolve(&Wanted::Main, &away).map(|monitor| monitor.device.as_str()),
        Some(r"\\.\DISPLAY2")
    );
    assert_eq!(resolve(&Wanted::Main, &[]), None);
}

/// The desktop's mode is its size at the listed rate nearest its refresh,
/// and its refresh rounded when that size is not listed.
#[test]
fn the_desktop_mode_reads_the_listed_rate() {
    let mut panel = monitor(
        id("Panel 16 (XYZ0F00, built-in)"),
        r"\\.\DISPLAY1",
        9,
        (0, 0),
    );
    assert_eq!(panel.desktop(), mode(2560, 1440, 144));
    panel.refresh = (60_000, 1001);
    assert_eq!(panel.desktop(), mode(2560, 1440, 60));
    assert!((panel.hertz().unwrap() - 59.94).abs() < 0.001);
    panel.size = (1920, 1080);
    assert_eq!(panel.desktop(), mode(1920, 1080, 60));
    panel.refresh = (0, 0);
    assert_eq!(panel.hertz(), None);
    assert_eq!(panel.desktop(), mode(1920, 1080, 0));
    assert_eq!(mode(2560, 1440, 144).to_string(), "2560x1440 @ 144 Hz");
}
