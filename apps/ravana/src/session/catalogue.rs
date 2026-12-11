//! The events of note the run's panel tells of, by their target and the
//! text their message starts or ends with; every other event goes to the
//! log only, and warnings and errors among them are counted by area.

use ravana_core::relay::Event;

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
    /// The upscaler asked for could not run, and the game's own upscales.
    UpscalingRefused,
    /// What upscales, as asked.
    Upscaling,
    /// The frame generation asked for runs off.
    FramesOff,
    /// The route frames take to the display.
    Route,
    /// The card refused frames shown between refreshes.
    VrrRefused,
    /// Frames wait for whole refreshes: no variable refresh is needed.
    VrrNotNeeded,
    /// The variable refresh paces frames.
    VrrOn,
    /// Frames wait for an uneven number of refreshes.
    VrrOff,
    /// The display's variable refresh is off in the card's own settings.
    VrrNotInUse,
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
    /// The game loads its story's streamed textures.
    BcpackLoaded,
    /// The game's streamed textures cannot be decoded.
    BcpackMissing,
    /// The game saves before it closes.
    Suspending,
    /// The game's suspend routines took too long, and it was ended.
    SuspendLate,
    /// The game closed.
    Ended,
    /// A save could not be written.
    SaveFailed,
}

/// How a key matches a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Match {
    /// The whole message.
    Whole,
    /// Its start; the rest is filled in.
    Start,
    /// Its end; what comes before is filled in.
    End,
}

/// The events of note: target, the message or the text it starts or ends
/// with past its filled-in part, how it matches, and what it means; the
/// first that matches counts.
pub(crate) const KEYS: [(&str, &str, Match, Meaning); 24] = [
    (
        "imports",
        "the executable's imports are bound",
        Match::Whole,
        Meaning::Bound,
    ),
    (
        "host",
        "the title cannot start: ",
        Match::Start,
        Meaning::BootstrapFailed,
    ),
    (
        "d3d12",
        "the title's work runs on this card",
        Match::Whole,
        Meaning::Adapter,
    ),
    (
        "d3d12",
        "the card's device is ready",
        Match::Whole,
        Meaning::DeviceReady,
    ),
    (
        "d3d12",
        "upscaling: refused",
        Match::Start,
        Meaning::UpscalingRefused,
    ),
    ("d3d12", "upscaling: ", Match::Start, Meaning::Upscaling),
    (
        "d3d12",
        "frame generation: runs off",
        Match::Start,
        Meaning::FramesOff,
    ),
    ("d3d12", "presented through: ", Match::Start, Meaning::Route),
    (
        "d3d12",
        "vrr: tearing refused; ",
        Match::Start,
        Meaning::VrrRefused,
    ),
    (
        "d3d12",
        "vrr: not needed; ",
        Match::Start,
        Meaning::VrrNotNeeded,
    ),
    ("d3d12", "vrr: on (range ", Match::Start, Meaning::VrrOn),
    ("d3d12", "vrr: off; ", Match::Start, Meaning::VrrOff),
    (
        "d3d12",
        "vrr: not in use; ",
        Match::Start,
        Meaning::VrrNotInUse,
    ),
    (
        "pace",
        "the title set its frame interval",
        Match::Whole,
        Meaning::FrameInterval,
    ),
    (
        "host",
        "the swap chain is made",
        Match::Whole,
        Meaning::FirstFrame,
    ),
    (
        "host",
        "the window is minimised: nothing is shown until it is restored",
        Match::Whole,
        Meaning::Hidden,
    ),
    (
        "host",
        "the window is restored; frames are shown again",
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
        "dstorage",
        "BCPack tables loaded",
        Match::Whole,
        Meaning::BcpackLoaded,
    ),
    (
        "dstorage",
        "BCPack requests fail: ",
        Match::Start,
        Meaning::BcpackMissing,
    ),
    (
        "system",
        ": suspending the title",
        Match::End,
        Meaning::Suspending,
    ),
    (
        "system",
        "title did not finish suspending in time",
        Match::Start,
        Meaning::SuspendLate,
    ),
    ("system", "; ending the title", Match::End, Meaning::Ended),
    (
        "runtime",
        "a game save failed on disk",
        Match::Whole,
        Meaning::SaveFailed,
    ),
];

/// What `event` means, when it is an event of note.
pub(crate) fn meaning(event: &Event) -> Option<Meaning> {
    KEYS.iter()
        .find(|&&(target, key, how, _)| {
            event.target == target
                && match how {
                    Match::Whole => event.message == key,
                    Match::Start => event.message.starts_with(key),
                    Match::End => event.message.ends_with(key),
                }
        })
        .map(|&(_, _, _, meaning)| meaning)
}

/// The feed's row for an event of note that adds just one: its mark and
/// its words.
pub(crate) const fn row(meaning: Meaning) -> Option<(Mark, &'static str)> {
    Some(match meaning {
        Meaning::BootstrapFailed => (Mark::Failed, "Ravana could not start the game"),
        Meaning::VrrRefused => (
            Mark::Warning,
            "presents between refreshes refused: frames wait for each refresh",
        ),
        Meaning::FirstFrame => (Mark::Done, "the game's first frame is on screen"),
        Meaning::SignedIn => (Mark::Done, "signed in, offline"),
        Meaning::BcpackLoaded => (Mark::Info, "the game is loading the story"),
        Meaning::BcpackMissing => (
            Mark::Warning,
            "streamed textures need the BCPack tables: ravana get bcpack FILE",
        ),
        Meaning::Suspending => (Mark::Info, "the game is saving before it closes"),
        Meaning::SuspendLate => (Mark::Warning, "the game took too long to save"),
        Meaning::Ended => (Mark::Done, "the game closed"),
        Meaning::SaveFailed => (Mark::Warning, "a save could not be written"),
        Meaning::Bound
        | Meaning::Adapter
        | Meaning::DeviceReady
        | Meaning::UpscalingRefused
        | Meaning::Upscaling
        | Meaning::FramesOff
        | Meaning::VrrNotNeeded
        | Meaning::VrrOn
        | Meaning::VrrOff
        | Meaning::VrrNotInUse
        | Meaning::Route
        | Meaning::FrameInterval
        | Meaning::Hidden
        | Meaning::Visible => return None,
    })
}

/// The part of the PC or the game a target's warnings and errors are
/// about, in words.
pub(crate) fn area(target: &str) -> &'static str {
    let component = target.rsplit("::").next().unwrap_or(target);
    match component {
        "d3d12" | "host" | "pace" | "dxgi" | "frame_times" | "xg" | "textures" | "display" => {
            "graphics"
        }
        "pipelines" => "pipeline",
        "dstorage" | "storage" | "files" => "storage",
        "xmem" | "stacks" | "memory" | "sites" => "memory",
        "runtime" | "system" | "imports" | "title" | "com" | "net" | "library" => "system",
        "saves" => "saves",
        "input" | "prompts" => "controls",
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

    use super::{KEYS, Match, Meaning, area, meaning};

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

    /// Every key is a message the sources log under its target: rewording
    /// a log line breaks this test instead of dropping a milestone from the
    /// panel.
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
                Match::End => format!("{key}\""),
            };
            assert!(text.contains(&literal), "no message {literal} for {target}");
            assert!(
                text.contains(&format!("target: \"{target}\"")),
                "no target {target}"
            );
        }
    }

    /// Messages match whole, by their start or by their end, under their
    /// own target; the first key that matches counts.
    #[test]
    fn matches_messages() {
        assert_eq!(
            meaning(&event("d3d12", Level::INFO, "presented through: composed")),
            Some(Meaning::Route)
        );
        assert_eq!(
            meaning(&event(
                "d3d12",
                Level::INFO,
                "the title's work runs on this card"
            )),
            Some(Meaning::Adapter)
        );
        assert_eq!(
            meaning(&event("d3d12", Level::INFO, "the card's device is ready")),
            Some(Meaning::DeviceReady)
        );
        assert_eq!(
            meaning(&event(
                "runtime",
                Level::INFO,
                "the game signed in its user, offline twice"
            )),
            None
        );
        assert_eq!(
            meaning(&event(
                "dstorage",
                Level::INFO,
                "the game signed in its user, offline"
            )),
            None
        );
        assert_eq!(
            meaning(&event(
                "system",
                Level::INFO,
                "window closed: suspending the title"
            )),
            Some(Meaning::Suspending)
        );
        assert_eq!(
            meaning(&event(
                "system",
                Level::INFO,
                "title did not finish suspending in time; ending the title"
            )),
            Some(Meaning::SuspendLate)
        );
        assert_eq!(
            meaning(&event(
                "system",
                Level::INFO,
                "title suspended; ending the title"
            )),
            Some(Meaning::Ended)
        );
    }

    /// Spec 15's lines under `d3d12` take their own rows: the start lines,
    /// the variable refresh lines and the route, which no longer counts
    /// under `host`.
    #[test]
    fn matches_the_spec_15_lines() {
        assert_eq!(
            meaning(&event(
                "d3d12",
                Level::WARN,
                "vrr: not in use; built-in panel has variable refresh but it is off: turn on G-SYNC"
            )),
            Some(Meaning::VrrNotInUse)
        );
        assert_eq!(
            meaning(&event(
                "d3d12",
                Level::INFO,
                "vrr: not needed; 8 refreshes a frame at 240 Hz and 30 frames a second"
            )),
            Some(Meaning::VrrNotNeeded)
        );
        assert_eq!(
            meaning(&event(
                "d3d12",
                Level::INFO,
                "vrr: on (range 48 to 100 Hz); 30 frames a second, each shown twice"
            )),
            Some(Meaning::VrrOn)
        );
        assert_eq!(
            meaning(&event(
                "d3d12",
                Level::WARN,
                "vrr: off; built-in panel has no variable refresh"
            )),
            Some(Meaning::VrrOff)
        );
        assert_eq!(
            meaning(&event(
                "d3d12",
                Level::WARN,
                "vrr: tearing refused; DXGI refused 3 presents between refreshes in a row, so frames wait for each refresh from now on"
            )),
            Some(Meaning::VrrRefused)
        );
        assert_eq!(
            meaning(&event("host", Level::INFO, "presented through: composed")),
            None
        );
        assert_eq!(
            meaning(&event(
                "d3d12",
                Level::WARN,
                "upscaling: refused; asked dlss-quality: not in this build yet"
            )),
            Some(Meaning::UpscalingRefused)
        );
        assert_eq!(
            meaning(&event(
                "d3d12",
                Level::INFO,
                "upscaling: the game's own upscaler, as the console"
            )),
            Some(Meaning::Upscaling)
        );
        assert_eq!(
            meaning(&event(
                "d3d12",
                Level::WARN,
                "frame generation: runs off; asked dlss-2x: not in this build yet"
            )),
            Some(Meaning::FramesOff)
        );
    }

    /// Case 79 of spec 15: no key stands behind an earlier one that takes
    /// its messages, so a key that begins with another, under the same
    /// target, comes before it.
    #[test]
    fn longer_keys_come_first() {
        for (place, &(target, key, _, _)) in KEYS.iter().enumerate() {
            for &(before, earlier, how, _) in &KEYS[..place] {
                let takes = before == target
                    && match how {
                        Match::Whole => key == earlier,
                        Match::Start => key.starts_with(earlier),
                        Match::End => key.ends_with(earlier),
                    };
                assert!(!takes, "`{earlier}` takes the messages of `{key}`");
            }
        }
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
        assert_eq!(area("host"), "graphics");
        assert_eq!(area("dstorage"), "storage");
        assert_eq!(area("imports"), "system");
        assert_eq!(area("ravana_runtime::bind"), "Ravana");
        assert_eq!(area("game"), "the game's own");
        assert_eq!(area("saves"), "saves");
    }
}
