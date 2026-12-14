//! Wording more than one view shares, so that each says it one way:
//! paths as views show them, a graphics card and its driver, whether that
//! driver is older than the oldest Ravana is known to work with, the
//! game's build, how to show Ravana the game, and how to turn
//! hardware-accelerated GPU scheduling on.

use std::path::Path;

use ravana_core::panel::{self, Piece, Tone};
use ravana_d3d::probe::DriverVersion;

/// The quiet dot between facts on one line.
const DOT: &str = " · ";

/// How to show Ravana the game, in one phrase.
pub(crate) const FIX: &str = "put ravana.exe in the game's folder, the one with \
                              MicrosoftGame.Config, or name the folder with --game-dir or in \
                              ravana.toml";

/// How to turn hardware-accelerated GPU scheduling on, in one phrase: the
/// page of Windows Settings that holds its switch on every Windows 11
/// build, and the restart it takes effect at.
pub(crate) const SCHEDULING_ON: &str =
    "turn it on in Windows Settings > System > Display > Graphics, then restart the PC";

/// `path` as views show it, cleaned to one column a character: Ravana's
/// home under the local application data folder as `%LOCALAPPDATA%`;
/// under the compatibility layer its Linux path.
pub(crate) fn shown_path(path: &Path) -> String {
    if let Some(linux) = crate::shell::linux_path(path) {
        return panel::clean(&linux);
    }
    let text = panel::clean(&path.display().to_string());
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    match text.get(..local.len()) {
        Some(head) if !local.is_empty() && head.eq_ignore_ascii_case(&local) => {
            format!(
                "%LOCALAPPDATA%{}",
                text.get(local.len()..).unwrap_or_default()
            )
        }
        _ => text,
    }
}

/// A graphics card and its driver in words: the card's name, cleaned,
/// and its driver's `version` as [`driver`] words it, when Windows gives
/// one.
pub(crate) fn card(name: &str, version: Option<DriverVersion>) -> String {
    let name = panel::clean(name);
    match version {
        Some(version) => format!("{name} · driver {}", driver(&name, version)),
        None => name,
    }
}

/// The driver `version` of the card `name`d: NVIDIA's release for an
/// NVIDIA card, as NVIDIA numbers its drivers, and the four parts Windows
/// gives for other makers' cards.
pub(crate) fn driver(name: &str, version: DriverVersion) -> String {
    if is_nvidia(name) {
        version.nvidia_release()
    } else {
        version.to_string()
    }
}

/// The oldest NVIDIA driver release Ravana is known to work with, as
/// NVIDIA numbers it; 617.14 stops while it builds one of the game's
/// shaders.
pub(crate) const NVIDIA_LEAST: &str = "621.47";

/// [`NVIDIA_LEAST`] as [`DriverVersion::nvidia_number`] gives it.
const NVIDIA_LEAST_NUMBER: u32 = 62_147;

/// Whether the card `name`d is an NVIDIA card, as its name says.
fn is_nvidia(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("nvidia")
}

/// Whether the driver `version` of the card `name`d is older than the
/// oldest Ravana is known to work with: an NVIDIA card's below
/// [`NVIDIA_LEAST`]; never another maker's, whose drivers are not tested.
pub(crate) fn driver_too_old(name: &str, version: DriverVersion) -> bool {
    is_nvidia(name) && version.nvidia_number() < NVIDIA_LEAST_NUMBER
}

/// `text`, facts joined by dots, as a view's value shows it: each fact
/// plain and each dot quiet.
pub(crate) fn facts(text: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for (index, fact) in text.split(DOT).enumerate() {
        if index > 0 {
            pieces.push((Tone::Quiet, DOT.to_owned()));
        }
        pieces.push((Tone::Plain, fact.to_owned()));
    }
    pieces
}

/// The game's `build` as views show it: the version of a build Ravana
/// knows, or that it is unknown.
pub(crate) fn build(build: &str) -> String {
    if build.starts_with("unknown build") {
        String::from("unknown build")
    } else {
        build.rsplit(' ').next().unwrap_or(build).to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ravana_d3d::probe::DriverVersion;

    use ravana_core::panel::Tone;

    use super::{NVIDIA_LEAST, build, card, driver_too_old, facts, shown_path};

    /// Facts joined by dots are plain, the dots between them quiet.
    #[test]
    fn tones_facts() {
        assert_eq!(
            facts("NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47"),
            vec![
                (
                    Tone::Plain,
                    String::from("NVIDIA GeForce RTX 5070 Laptop GPU")
                ),
                (Tone::Quiet, String::from(" · ")),
                (Tone::Plain, String::from("driver 621.47")),
            ]
        );
        assert_eq!(
            facts("defaults"),
            vec![(Tone::Plain, String::from("defaults"))]
        );
    }

    /// NVIDIA cards show their driver's release, other makers' the four
    /// parts, and a card without a driver its name alone.
    #[test]
    fn words_cards() {
        assert_eq!(
            card(
                "NVIDIA GeForce RTX 5070 Laptop GPU",
                Some(DriverVersion([32, 0, 16, 2147]))
            ),
            "NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47"
        );
        assert_eq!(
            card(
                "Intel(R) UHD Graphics",
                Some(DriverVersion([32, 0, 101, 7076]))
            ),
            "Intel(R) UHD Graphics · driver 32.0.101.7076"
        );
        assert_eq!(card("Some\tCard", None), "SomeCard");
    }

    /// An NVIDIA driver older than the oldest known to work is too old, the
    /// oldest itself and newer ones are not, and another maker's driver
    /// never is.
    #[test]
    fn finds_drivers_too_old() {
        let card = "NVIDIA GeForce RTX 5080";
        assert!(driver_too_old(card, DriverVersion([32, 0, 16, 1714])));
        assert!(driver_too_old(card, DriverVersion([32, 0, 16, 2146])));
        assert!(!driver_too_old(card, DriverVersion([32, 0, 16, 2147])));
        assert!(!driver_too_old(card, DriverVersion([32, 0, 16, 3010])));
        assert_eq!(
            DriverVersion([32, 0, 16, 2147]).nvidia_release(),
            NVIDIA_LEAST
        );
        assert!(!driver_too_old(
            "Intel(R) UHD Graphics",
            DriverVersion([32, 0, 101, 7076])
        ));
    }

    /// A known build shows its version, an unknown one says so.
    #[test]
    fn words_builds() {
        assert_eq!(build("Xbox Series retail (master) 1.0.2.1"), "1.0.2.1");
        assert_eq!(build("unknown build (BLAKE3 0123)"), "unknown build");
    }

    /// Ravana's home shows under `%LOCALAPPDATA%`; other paths whole.
    #[test]
    fn shows_paths() {
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        if !local.is_empty() {
            let home = Path::new(&local).join("Ravana");
            match crate::shell::linux_path(&home) {
                Some(linux) => {
                    assert!(linux.starts_with('/'), "{linux}");
                    assert_eq!(shown_path(&home), linux);
                }
                None => assert_eq!(shown_path(&home), r"%LOCALAPPDATA%\Ravana"),
            }
        }
        let dump = Path::new(r"D:\Games\MyDump");
        let expected =
            crate::shell::linux_path(dump).unwrap_or_else(|| String::from(r"D:\Games\MyDump"));
        assert_eq!(shown_path(dump), expected);
    }
}
