//! A command stopped by an error, told on standard error as a sheet in the
//! run panel's look: the command's words in the title, failed, a failure
//! row saying what went wrong, and the time taken, with a hint that a key
//! closes the window when Ravana has its console to itself. Mistakes in
//! `[controls]` are a row each, named by their line, and a command line
//! clap refused says whose help lists what it may say.

use std::time::Duration;

use ravana_core::panel::{self, Mark, Piece, Tone};
use ravana_core::sheet::{Row, Sheet};

use crate::cli::Mistyped;
use crate::controls::Mistakes;

/// The hint of a failure on a console of Ravana's own, which stays open
/// until a key is pressed.
pub(crate) const KEY: &str = "any key here closes this window";

/// The title words of the command that starts the game, whose mistakes in
/// `[controls]` keep it from starting.
const RUN: &str = "run";

/// The error a kept panel has already shown, so that nothing more is
/// printed of it.
#[derive(Debug)]
pub(crate) struct Shown(pub(crate) anyhow::Error);

impl std::fmt::Display for Shown {
    /// The error shown, with its causes.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:#}", self.0)
    }
}

impl std::error::Error for Shown {}

/// The sheet of `error`, which stopped the command titled `command` after
/// `elapsed`: a failure row with the error and its causes, or, for
/// [`Mistakes`], the settings file and a failure row for each mistake; a
/// key closes the window when `alone`.
pub(crate) fn sheet(command: &str, error: &anyhow::Error, elapsed: Duration, alone: bool) -> Sheet {
    let mut left = vec![taken(elapsed)];
    let Some(mistakes) = error.downcast_ref::<Mistakes>() else {
        return Sheet::new(command)
            .block(vec![row(&format!("{error:#}"))])
            .footer(left, if alone { KEY } else { "" });
    };
    let count = u64::try_from(mistakes.rows.len()).unwrap_or(u64::MAX);
    left.push((
        Tone::Failed,
        format!(
            " · {}",
            panel::counted(count, "mistake in [controls]", "mistakes in [controls]")
        ),
    ));
    let hint = if alone {
        KEY
    } else if command == RUN {
        "nothing was started"
    } else {
        ""
    };
    Sheet::new(command)
        .label(
            "settings",
            vec![(Tone::Plain, crate::words::shown_path(&mistakes.file))],
        )
        .block(
            mistakes
                .rows
                .iter()
                .map(|(place, message)| mistake(*place, message))
                .collect(),
        )
        .footer(left, hint)
}

/// The sheet of a command line clap refused, `mistyped`, after `elapsed`:
/// a failure row saying what is wrong, and whose help lists what the line
/// may say, or that a key closes the window when `alone`.
pub(crate) fn argument(mistyped: &Mistyped, elapsed: Duration, alone: bool) -> Sheet {
    let hint = if alone {
        String::from(KEY)
    } else {
        format!("{} lists them", mistyped.help)
    };
    Sheet::new(&mistyped.command)
        .block(vec![row(&mistyped.text)])
        .footer(vec![taken(elapsed)], &hint)
}

/// The time `elapsed`, as a footer tells it.
fn taken(elapsed: Duration) -> Piece {
    (
        Tone::Plain,
        format!("{} elapsed", panel::clock(elapsed, false)),
    )
}

/// The failure row of what stopped a command, `text`, on one line and
/// cleaned to one column a character.
pub(crate) fn row(text: &str) -> Row {
    Row::status(
        Mark::Failed,
        "stopped",
        vec![(Tone::Plain, panel::clean(&text.replace('\n', " ")))],
    )
}

/// The failure row of a mistake in `[controls]`, `message`: named by its
/// line, its column first in its text, when it has a `place`.
fn mistake(place: Option<(usize, usize)>, message: &str) -> Row {
    let message = panel::clean(message);
    match place {
        Some((line, column)) => Row::status(
            Mark::Failed,
            &format!("line {line}"),
            vec![(Tone::Plain, format!("column {column}: {message}"))],
        ),
        None => Row::status(Mark::Failed, "controls", vec![(Tone::Plain, message)]),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use ravana_core::panel::{
        COLOURED, Glyphs, Mark, NARROWEST, PLAIN, square_glyph, stray_glyphs, visible_width,
    };
    use ravana_core::sheet::Sheet;

    use super::{KEY, Shown, argument, sheet};
    use crate::cli::Mistyped;
    use crate::controls::Mistakes;
    use crate::guard::WIDEST;
    use crate::words::FIX;

    /// The census stopped for want of a game, as the reference PC's
    /// console shows it: 80 columns wide and without colour.
    const NO_GAME: &str = "\
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.1.0-beta1 · census                                                        │
├──────────────────────────────────────────────────────────────────────────────┤
│ × stopped     no game found: C:\\Users\\you\\Downloads, the folder ravana.exe   │
│               is in, has no MicrosoftGame.Config · put ravana.exe in the     │
│               game's folder, the one with MicrosoftGame.Config, or name the  │
│               folder with --game-dir or in ravana.toml                       │
├──────────────────────────────────────────────────────────────────────────────┤
│ 0:00 elapsed                                                                 │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯";

    /// A command line with an option doctor does not have, as the same
    /// console shows it.
    const BOGUS: &str = "\
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.1.0-beta1 · doctor                                                        │
├──────────────────────────────────────────────────────────────────────────────┤
│ × stopped     --bogus is not an option of doctor                             │
├──────────────────────────────────────────────────────────────────────────────┤
│ 0:00 elapsed                                 ravana doctor --help lists them │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯";

    /// The error of a double click outside the game's folder.
    fn no_game() -> anyhow::Error {
        anyhow::anyhow!(
            "no game found: C:\\Users\\you\\Downloads, the folder ravana.exe is in, has no \
             MicrosoftGame.Config · {FIX}"
        )
    }

    /// No game found stops a command with a failure row holding the whole
    /// error, wrapped and never cut, the title failed and the time taken
    /// below; started by a double click, the hint says a key closes the
    /// window; every line is the frame's width at every width a frame
    /// takes, coloured or not.
    #[test]
    fn sheet_for_no_game() {
        let error = no_game();
        let drawn = sheet("census", &error, Duration::ZERO, false);
        assert_eq!(drawn.worst(), Mark::Failed);
        assert_eq!(drawn.framed(81, &PLAIN).join("\n"), NO_GAME);
        assert!(drawn.framed(81, &COLOURED)[1].contains("\x1b[31mcensus"));
        assert_eq!(
            drawn.lines()[2],
            format!("× stopped     {error:#}"),
            "the lines keep the error on one line"
        );
        let alone = sheet("census", &error, Duration::from_secs(75), true);
        assert_eq!(
            alone.lines().last().map(String::as_str),
            Some(format!("1:15 elapsed  {KEY}").as_str())
        );
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                for line in alone.framed(width + 1, palette) {
                    assert_eq!(visible_width(&line), width, "{width}: {line}");
                }
            }
        }
        let shown = anyhow::Error::new(Shown(no_game()));
        assert!(shown.downcast_ref::<Shown>().is_some());
        assert_eq!(shown.to_string(), format!("{error:#}"));
    }

    /// A command line clap refused names the command in the title, says
    /// what is wrong, and whose help lists what it may say; started by a
    /// double click, that a key closes the window.
    #[test]
    fn sheet_for_a_mistyped_line() {
        let mistyped = Mistyped {
            command: String::from("doctor"),
            text: String::from("--bogus is not an option of doctor"),
            help: String::from("ravana doctor --help"),
        };
        assert_eq!(
            argument(&mistyped, Duration::ZERO, false)
                .framed(81, &PLAIN)
                .join("\n"),
            BOGUS
        );
        assert_eq!(
            argument(&mistyped, Duration::ZERO, true)
                .lines()
                .last()
                .map(String::as_str),
            Some(format!("0:00 elapsed  {KEY}").as_str())
        );
    }

    /// A mistake nowhere in particular is a row of its own, and mistakes
    /// in a command other than run do not say nothing was started.
    #[test]
    fn mistakes_without_a_place() {
        let error = anyhow::Error::new(Mistakes {
            file: PathBuf::from(r"D:\Games\MyDump\ravana.toml"),
            rows: vec![(None, String::from("Esc always does back in menu"))],
        });
        let lines = sheet("controls", &error, Duration::ZERO, false).lines();
        assert_eq!(lines[2], r"settings  D:\Games\MyDump\ravana.toml");
        assert_eq!(lines[4], "× controls    Esc always does back in menu");
        assert_eq!(
            lines.last().map(String::as_str),
            Some("0:00 elapsed · 1 mistake in [controls]")
        );
    }

    /// The sheets draw only glyphs of the rounded set, and of the square
    /// set once drawn in it; so does this source.
    #[test]
    fn draws_only_safe_glyphs() {
        assert_eq!(stray_glyphs(include_str!("stopped.rs")), Vec::<char>::new());
        for line in sheet("census", &no_game(), Duration::ZERO, true).framed(81, &PLAIN) {
            assert_eq!(stray_glyphs(&line), Vec::<char>::new(), "{line}");
            let square = Glyphs::Square.draw(&line);
            assert!(square.chars().all(square_glyph), "{square}");
        }
    }

    /// The census stopped for want of a game, a mistyped line and mistakes
    /// in the controls, for the guard over every view.
    pub(crate) fn samples() -> Vec<Sheet> {
        let mistyped = Mistyped {
            command: String::from("doctor"),
            text: String::from("--bogus is not an option of doctor"),
            help: String::from("ravana doctor --help"),
        };
        let mistakes = anyhow::Error::new(Mistakes {
            file: PathBuf::from(r"D:\Games\MyDump\ravana.toml"),
            rows: vec![
                (
                    Some((12, 9)),
                    String::from("Space does two things in on_foot: jump and sprint"),
                ),
                (None, String::from("Esc always does back in menu")),
            ],
        });
        vec![
            sheet("census", &no_game(), Duration::ZERO, true),
            argument(&mistyped, Duration::ZERO, false),
            sheet("run", &mistakes, Duration::ZERO, false),
        ]
    }
}
