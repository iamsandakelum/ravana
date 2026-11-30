//! The events of note the run's panel tells of, by their target and the
//! text their message starts with; every other event goes to the log only,
//! and warnings and errors among them are counted by area.

use ravana_core::relay::{Event, Level};

use super::model::Mark;

/// What an event of note means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Meaning {
    /// The game's imports are bound.
    Bound,
    /// Ravana could not start the game.
    BootstrapFailed,
    /// The graphics card the game runs on.
    Adapter,
    /// The graphics device is ready.
    DeviceReady,
    /// The route frames take to the display.
    Route,
    /// Variable refresh paces every frame.
    VrrOn,
    /// Frames stay for an uneven number of refreshes.
    VrrOff,
    /// The card refused frames shown at once.
    VrrRefused,
    /// The game set its frame interval.
    FrameInterval,
    /// The game's first frame.
    FirstFrame,
    /// The game's window can't be seen, so it shows no frames.
    Hidden,
    /// The game's window can be seen again.
    Visible,
    /// The game signed its user in.
    SignedIn,
    /// The game's saves are open.
    SavesOpened,
    /// The game saved.
    Saved,
    /// The game loads its story's streamed textures.
    BcpackLoaded,
    /// The game's streamed textures cannot be decoded.
    BcpackMissing,
    /// The game's window got its title.
    Titled,
    /// The game saves before it closes.
    Suspending,
    /// The game closed.
    Ended,
    /// There is no folder for saves.
    NoSaveFolder,
    /// A save was damaged.
    SaveDamaged,
    /// A save could not be read.
    SaveUnreadable,
    /// A save could not be written.
    SaveFailed,
    /// The game's suspend routines took too long.
    SuspendLate,
    /// A save was cut short as the game ended.
    SaveCutShort,
    /// The graphics device was lost.
    DeviceLost,
    /// Frames cannot be shown.
    NoFrames,
}

/// How a key matches a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Match {
    /// The whole message.
    Whole,
    /// Its start; the rest is filled in.
    Start,
}

/// The events of note: target, the message or the text it starts with up
/// to its first filled-in part, how it matches, and what it means.
pub(crate) const KEYS: [(&str, &str, Match, Meaning); 28] = [
    (
        "ravana_rt",
        "imports bound; running TLS callbacks",
        Match::Whole,
        Meaning::Bound,
    ),
    (
        "ravana_rt",
        "bootstrap failed: ",
        Match::Start,
        Meaning::BootstrapFailed,
    ),
    (
        "d3d12",
        "the PC's graphics device",
        Match::Whole,
        Meaning::Adapter,
    ),
    (
        "d3d12",
        "the PC's graphics device is ready",
        Match::Whole,
        Meaning::DeviceReady,
    ),
    ("d3d12", "presented through: ", Match::Start, Meaning::Route),
    ("d3d12", "vrr: on (range ", Match::Start, Meaning::VrrOn),
    ("d3d12", "vrr: off; ", Match::Start, Meaning::VrrOff),
    (
        "d3d12",
        "vrr: off, the card refused a frame shown at once",
        Match::Start,
        Meaning::VrrRefused,
    ),
    (
        "d3d12",
        "the game set its frame interval",
        Match::Whole,
        Meaning::FrameInterval,
    ),
    (
        "d3d12",
        "the game presented its first frame",
        Match::Whole,
        Meaning::FirstFrame,
    ),
    (
        "d3d12",
        "the window can't be seen: frames keep the game's pace without the display",
        Match::Whole,
        Meaning::Hidden,
    ),
    (
        "d3d12",
        "the window is visible again",
        Match::Whole,
        Meaning::Visible,
    ),
    (
        "runtime",
        "the game signed in its user, offline",
        Match::Whole,
        Meaning::SignedIn,
    ),
    (
        "saves",
        "game saves opened",
        Match::Whole,
        Meaning::SavesOpened,
    ),
    ("saves", "the game saved", Match::Whole, Meaning::Saved),
    (
        "storage",
        "BCPack tables loaded",
        Match::Whole,
        Meaning::BcpackLoaded,
    ),
    (
        "storage",
        "BCPack requests will fail: ",
        Match::Start,
        Meaning::BcpackMissing,
    ),
    (
        "window",
        "the game's window is titled",
        Match::Whole,
        Meaning::Titled,
    ),
    (
        "system",
        "the game is suspended so it can save before it ends",
        Match::Whole,
        Meaning::Suspending,
    ),
    ("system", "the game ended", Match::Whole, Meaning::Ended),
    (
        "saves",
        "no folder for game saves",
        Match::Whole,
        Meaning::NoSaveFolder,
    ),
    (
        "saves",
        "a save is damaged; an earlier version is read instead",
        Match::Whole,
        Meaning::SaveDamaged,
    ),
    (
        "saves",
        "a save could not be read; an earlier version is read instead",
        Match::Whole,
        Meaning::SaveUnreadable,
    ),
    (
        "saves",
        "a save operation failed",
        Match::Whole,
        Meaning::SaveFailed,
    ),
    (
        "system",
        "the game's suspend routines had not returned in time",
        Match::Whole,
        Meaning::SuspendLate,
    ),
    (
        "system",
        "a save was still being written when the game ended",
        Match::Whole,
        Meaning::SaveCutShort,
    ),
    (
        "d3d12",
        "the graphics device was lost",
        Match::Whole,
        Meaning::DeviceLost,
    ),
    (
        "d3d12",
        "frames cannot be shown in the game's window",
        Match::Whole,
        Meaning::NoFrames,
    ),
];

/// Errors that mean frames cannot be shown, besides the key of
/// [`Meaning::NoFrames`].
const NO_FRAMES: [&str; 1] = ["no thread to show frames"];

/// What `event` means, when it is an event of note.
pub(crate) fn meaning(event: &Event) -> Option<Meaning> {
    let found = KEYS.iter().find(|&&(target, key, how, _)| {
        event.target == target
            && match how {
                Match::Whole => event.message == key,
                Match::Start => event.message.starts_with(key),
            }
    });
    if let Some(&(_, _, _, meaning)) = found {
        return Some(meaning);
    }
    (event.target == "d3d12"
        && event.level == Level::ERROR
        && NO_FRAMES.contains(&event.message.as_str()))
    .then_some(Meaning::NoFrames)
}

/// The feed's row for an event of note that adds just one: its mark and
/// its words.
pub(crate) const fn row(meaning: Meaning) -> Option<(Mark, &'static str)> {
    Some(match meaning {
        Meaning::BootstrapFailed => (Mark::Failed, "Ravana could not start the game"),
        Meaning::VrrOn => (Mark::Info, "variable refresh paces every frame"),
        Meaning::VrrOff => (
            Mark::Warning,
            "frames judder at this rate: use 60 or 120 Hz, or G-SYNC",
        ),
        Meaning::VrrRefused => (
            Mark::Warning,
            "the card refused variable refresh: frames wait for each refresh",
        ),
        Meaning::FirstFrame => (Mark::Done, "the game's first frame is on screen"),
        Meaning::SignedIn => (Mark::Done, "signed in, offline"),
        Meaning::SavesOpened => (Mark::Done, "saves ready"),
        Meaning::BcpackLoaded => (Mark::Info, "the game is loading the story"),
        Meaning::BcpackMissing => (
            Mark::Warning,
            "streamed textures need the BCPack tables: ravana get bcpack",
        ),
        Meaning::Suspending => (Mark::Info, "the game is saving before it closes"),
        Meaning::Ended => (Mark::Done, "the game closed"),
        Meaning::NoSaveFolder => (
            Mark::Warning,
            "saves cannot be kept: there is no folder for them",
        ),
        Meaning::SaveDamaged => (
            Mark::Warning,
            "a save was damaged: an earlier copy was read",
        ),
        Meaning::SaveUnreadable => (
            Mark::Warning,
            "a save could not be read: an earlier copy was read",
        ),
        Meaning::SaveFailed => (Mark::Warning, "a save could not be written"),
        Meaning::SuspendLate => (Mark::Warning, "the game took too long to save"),
        Meaning::SaveCutShort => (
            Mark::Warning,
            "a save was still being written when the game closed",
        ),
        Meaning::DeviceLost => (Mark::Failed, "the graphics device was lost"),
        Meaning::NoFrames => (Mark::Failed, "frames cannot be shown"),
        Meaning::Bound
        | Meaning::Adapter
        | Meaning::DeviceReady
        | Meaning::Route
        | Meaning::FrameInterval
        | Meaning::Hidden
        | Meaning::Visible
        | Meaning::Saved
        | Meaning::Titled => return None,
    })
}

/// The part of the PC or the game a target's warnings and errors are
/// about, in words.
pub(crate) fn area(target: &str) -> &'static str {
    let component = target.rsplit("::").next().unwrap_or(target);
    match component {
        "d3d12" | "xg" | "textures" | "display" => "graphics",
        "pipelines" => "pipeline",
        "storage" | "files" => "storage",
        "xmem" | "stacks" | "memory" => "memory",
        "runtime" | "system" | "com" | "net" | "library" => "system",
        "saves" => "saves",
        "input" => "controls",
        "audio" => "sound",
        "window" => "window",
        "cpu" => "processor",
        "game" => "the game's own",
        _ => "Ravana",
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ravana_core::relay::{Event, Level};

    use super::{KEYS, Match, Meaning, NO_FRAMES, area, meaning};

    /// An event as relayed.
    fn event(target: &str, level: Level, message: &str) -> Event {
        Event {
            ms: 0,
            level,
            target: String::from(target),
            message: String::from(message),
            fields: Vec::new(),
        }
    }

    /// The text of every Rust source under `folder`.
    fn sources(folder: &Path, out: &mut String) {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                out.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
            }
        }
    }

    /// Every key is a message the sources log: rewording a log line breaks
    /// this test instead of dropping a milestone from the panel.
    #[test]
    fn catalogue_keys_exist() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates");
        let mut text = String::new();
        sources(&root, &mut text);
        assert!(text.len() > 100_000, "no sources under {}", root.display());
        for (target, key, how, _) in KEYS {
            let literal = match how {
                Match::Whole => format!("\"{key}\""),
                Match::Start => format!("\"{key}"),
            };
            assert!(text.contains(&literal), "no message {literal} for {target}");
            assert!(
                text.contains(&format!("target: \"{target}\"")) || target == "ravana_rt",
                "no target {target}"
            );
        }
        for message in NO_FRAMES {
            assert!(text.contains(&format!("\"{message}\"")), "{message}");
        }
    }

    /// Messages match whole or by their start, under their own target.
    #[test]
    fn matches_messages() {
        assert_eq!(
            meaning(&event("d3d12", Level::INFO, "presented through: composed")),
            Some(Meaning::Route)
        );
        assert_eq!(
            meaning(&event("d3d12", Level::INFO, "the PC's graphics device")),
            Some(Meaning::Adapter)
        );
        assert_eq!(
            meaning(&event(
                "d3d12",
                Level::INFO,
                "the PC's graphics device is ready"
            )),
            Some(Meaning::DeviceReady)
        );
        assert_eq!(
            meaning(&event("saves", Level::INFO, "the game saved twice")),
            None
        );
        assert_eq!(
            meaning(&event("storage", Level::INFO, "the game saved")),
            None
        );
        assert_eq!(
            meaning(&event("d3d12", Level::ERROR, "no thread to show frames")),
            Some(Meaning::NoFrames)
        );
    }

    /// Every row the catalogue adds fits the feed at 80 columns.
    #[test]
    fn rows_fit() {
        for (_, _, _, meaning) in KEYS {
            if let Some((_, text)) = super::row(meaning) {
                assert!(text.chars().count() <= 67, "{text}");
            }
        }
    }

    /// Targets fall into areas people know.
    #[test]
    fn areas() {
        assert_eq!(area("d3d12"), "graphics");
        assert_eq!(area("ravana_rt::bind"), "Ravana");
        assert_eq!(area("game"), "the game's own");
        assert_eq!(area("saves"), "saves");
    }
}
