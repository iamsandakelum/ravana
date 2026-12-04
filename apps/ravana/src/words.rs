//! Wording more than one view shares, so that each says it one way:
//! paths as views show them, a graphics card and its driver, the game's
//! build, and how to show Ravana the game.

use std::path::Path;

use ravana_core::panel;
use ravana_d3d::probe::DriverVersion;

/// How to show Ravana the game, in one phrase.
pub(crate) const FIX: &str = "put ravana.exe in the game's folder, the one with \
                              MicrosoftGame.Config, or name the folder with --game-dir or in \
                              ravana.toml";

/// `path` as views show it, cleaned to one column a character: Ravana's
/// home under the local application data folder as `%LOCALAPPDATA%`.
pub(crate) fn shown_path(path: &Path) -> String {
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
    if name.to_ascii_lowercase().starts_with("nvidia") {
        version.nvidia_release()
    } else {
        version.to_string()
    }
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

    use super::{build, card, shown_path};

    /// NVIDIA cards show their driver's release, other makers' the four
    /// parts, and a card without a driver its name alone.
    #[test]
    fn words_cards() {
        assert_eq!(
            card(
                "NVIDIA GeForce RTX 5070 Laptop GPU",
                Some(DriverVersion([32, 0, 15, 9144]))
            ),
            "NVIDIA GeForce RTX 5070 Laptop GPU · driver 591.44"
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
            assert_eq!(shown_path(&home), r"%LOCALAPPDATA%\Ravana");
        }
        assert_eq!(
            shown_path(Path::new(r"D:\Games\MyDump")),
            r"D:\Games\MyDump"
        );
    }
}
