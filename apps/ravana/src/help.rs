//! The help of ravana.exe, ravana --help and ravana COMMAND --help, as
//! sheets in the run panel's look, built from the command line's own
//! definition: every command summed up and the options every command takes,
//! or one command said in full with its own options and the values its
//! arguments take. A command's doc comment sums it up in its first
//! paragraph and says it in full in the next; what an option takes, such as
//! FOLDER or COUNT, is quiet wherever the help names it.

use clap::builder::StyledStr;
use clap::{Arg, Command};
use ravana_core::panel::{self, Mark, Piece, Tone};
use ravana_core::sheet::{Row, Sheet};

/// What every help's title says it is.
const WORDS: &str = "help";

/// What the help of the whole line says of each command's own.
const EACH: &str = "ravana COMMAND --help shows its options";

/// What a command's help says of the options every command takes.
const SHARED: &str = "the options for every command work too";

/// The help of `line`, Ravana's command line: of its command `named` when
/// it has one by that name, else of the whole line.
pub(crate) fn sheet(line: &Command, named: Option<&str>) -> Sheet {
    let placeholders = placeholders(line);
    match named.and_then(|name| line.find_subcommand(name)) {
        Some(command) => one(line, command, &placeholders),
        None => all(line, &placeholders),
    }
}

/// The help of the whole `line`: each command summed up, then the options
/// every command takes, and how many commands there are; `placeholders`
/// are quiet.
fn all(line: &Command, placeholders: &[String]) -> Sheet {
    let commands: Vec<Row> = line
        .get_subcommands()
        .filter(|command| !command.is_hide_set())
        .map(|command| row(command.get_name(), &summary(command), placeholders))
        .collect();
    let count = commands.len() as u64;
    Sheet::new(WORDS)
        .context(&format!("{} [options] [command]", line.get_name()))
        .block(commands)
        .block(arguments(line, placeholders))
        .footer(
            vec![(Tone::Plain, panel::counted(count, "command", "commands"))],
            EACH,
        )
}

/// The help of `command`, one of `line`'s: the command said in full, then
/// its own options and the values its arguments take, and how many options
/// it has of its own; `placeholders` are quiet.
fn one(line: &Command, command: &Command, placeholders: &[String]) -> Sheet {
    let name = command.get_name();
    let own = command
        .get_arguments()
        .filter(|arg| !arg.is_hide_set() && !arg.is_positional())
        .count() as u64;
    let left = if own == 0 {
        String::from("no options of its own")
    } else {
        format!("{} of its own", panel::counted(own, "option", "options"))
    };
    Sheet::new(&format!("{WORDS} {name}"))
        .context(&usage(line, command))
        .block(vec![row(name, &full(command), placeholders)])
        .block(arguments(command, placeholders))
        .footer(vec![(Tone::Plain, left)], SHARED)
}

/// How `command`, one of `line`'s, is given: the line's name, the
/// command's, its options, then what its arguments stand for, those it may
/// go without in brackets.
fn usage(line: &Command, command: &Command) -> String {
    let mut words = vec![
        line.get_name().to_owned(),
        command.get_name().to_owned(),
        String::from("[options]"),
    ];
    words.extend(
        command
            .get_arguments()
            .filter(|arg| arg.is_positional() && !arg.is_hide_set())
            .map(|arg| {
                let name = value_name(arg);
                if arg.is_required_set() {
                    name
                } else {
                    format!("[{name}]")
                }
            }),
    );
    words.join(" ")
}

/// A row for each of `command`'s own arguments that are not hidden: an
/// option by its name, with what it takes first when it takes a value other
/// than one of a list, which its help names instead; for an argument of
/// listed values, a row for each value; none for any other argument, which
/// the usage names. `placeholders` are quiet.
fn arguments(command: &Command, placeholders: &[String]) -> Vec<Row> {
    let mut rows = Vec::new();
    for arg in command.get_arguments().filter(|arg| !arg.is_hide_set()) {
        let takes = arg.get_action().takes_values();
        let values = if takes {
            arg.get_possible_values()
        } else {
            Vec::new()
        };
        if arg.is_positional() {
            rows.extend(
                values
                    .iter()
                    .filter(|value| !value.is_hide_set())
                    .map(|value| row(value.get_name(), &text(value.get_help()), placeholders)),
            );
            continue;
        }
        let help = text(arg.get_help());
        let said = if takes && values.is_empty() {
            format!("{}: {help}", value_name(arg))
        } else {
            help
        };
        rows.push(row(&option_name(arg), &said, placeholders));
    }
    rows
}

/// An option as the command line gives it: `--` and its long name, else
/// `-` and its short one.
fn option_name(arg: &Arg) -> String {
    arg.get_long().map_or_else(
        || format!("-{}", arg.get_short().unwrap_or('?')),
        |long| format!("--{long}"),
    )
}

/// What `arg` takes, as the usage names it: its value's name, else its own
/// in capitals.
fn value_name(arg: &Arg) -> String {
    arg.get_value_names()
        .and_then(|names| names.first())
        .map_or_else(|| arg.get_id().as_str().to_uppercase(), ToString::to_string)
}

/// The names of what the arguments of `line` and its commands take, which
/// the help says quietly.
fn placeholders(line: &Command) -> Vec<String> {
    let mut names: Vec<String> = std::iter::once(line)
        .chain(line.get_subcommands())
        .flat_map(Command::get_arguments)
        .filter(|arg| arg.get_action().takes_values())
        .map(value_name)
        .collect();
    names.sort();
    names.dedup();
    names
}

/// What `command` does, summed up: its doc comment's first paragraph.
fn summary(command: &Command) -> String {
    text(command.get_about())
}

/// What `command` does, said in full: its doc comment after the first
/// paragraph, without its last full stop; its summary when it has nothing
/// more.
fn full(command: &Command) -> String {
    let long = text(command.get_long_about());
    let rest: Vec<&str> = long
        .split("\n\n")
        .skip(1)
        .map(|paragraph| paragraph.strip_suffix('.').unwrap_or(paragraph))
        .collect();
    if rest.is_empty() {
        summary(command)
    } else {
        rest.join(" ")
    }
}

/// The text of `styled`, empty when there is none.
fn text(styled: Option<&StyledStr>) -> String {
    styled.map_or_default(ToString::to_string)
}

/// A row of the help: the information mark, `name` and `text`, the
/// `placeholders` it names quiet.
fn row(name: &str, text: &str, placeholders: &[String]) -> Row {
    Row::status(Mark::Info, name, worded(text, placeholders))
}

/// `text` as pieces: plain, but for the `placeholders` it names, which are
/// quiet.
fn worded(text: &str, placeholders: &[String]) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    for (index, word) in text.split(' ').enumerate() {
        if index > 0 {
            join(&mut pieces, Tone::Plain, " ");
        }
        let name = word.trim_end_matches([':', ',', ';']);
        if placeholders.iter().any(|placeholder| placeholder == name) {
            join(&mut pieces, Tone::Quiet, name);
            join(
                &mut pieces,
                Tone::Plain,
                word.get(name.len()..).unwrap_or_default(),
            );
        } else {
            join(&mut pieces, Tone::Plain, word);
        }
    }
    pieces
}

/// Adds `text` in `tone` to `pieces`: to the last of them when it has the
/// same tone, else as a piece of its own unless it is empty.
fn join(pieces: &mut Vec<Piece>, tone: Tone, text: &str) {
    match pieces.last_mut() {
        Some((last, joined)) if *last == tone => joined.push_str(text),
        _ if text.is_empty() => {}
        _ => pieces.push((tone, text.to_owned())),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use clap::CommandFactory as _;
    use ravana_core::panel::{
        COLOURED, Glyphs, NARROWEST, PLAIN, square_glyph, stray_glyphs, visible_width,
    };
    use ravana_core::sheet::Sheet;

    use super::sheet;
    use crate::cli::Cli;
    use crate::guard::WIDEST;

    /// The help of the whole line, as the mockup draws it: 80 columns wide,
    /// without colour, in the square set.
    const ALL: &str = "\
┌──────────────────────────────────────────────────────────────────────────────┐
│ RAVANA 0.4.0-beta1 · help                         ravana [options] [command] │
├──────────────────────────────────────────────────────────────────────────────┤
│ » run         starts the game with Ravana underneath, building first the     │
│               pipelines this PC lacks; ravana alone opens the launch screen  │
│ » warm        builds the game's pipelines ahead of play, going on where an   │
│               earlier warm stopped                                           │
│ » doctor      checks this PC and the game dump; changes nothing              │
│ » paths       shows where Ravana reads the game and keeps its own files      │
│ » controls    lists every key of every situation and what it presses         │
│ » get         downloads dlss, fsr, d3d12 or aftermath from its maker, or     │
│               imports bcpack FILE, a copy you have                           │
│ » census      lists what the game's program and libraries ask of the system  │
│ » shaders     decodes and translates every shader the game ships; changes    │
│               nothing in the game's folder                                   │
├──────────────────────────────────────────────────────────────────────────────┤
│ » --game-dir  FOLDER: your game dump; not needed when ravana.exe is in it or │
│               starts there; never written to                                 │
│ » --home      FOLDER: where Ravana keeps its cache, saves and logs;          │
│               %LOCALAPPDATA%\\Ravana unless set                               │
│ » --config    FILE: a settings file other than ravana.toml                   │
│ » --console   series-x, the default, or series-s: the console to imitate     │
│ » --plain     lines instead of panels, as when run from a script             │
├──────────────────────────────────────────────────────────────────────────────┤
│ 8 commands                           ravana COMMAND --help shows its options │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
└──────────────────────────────────────────────────────────────────────────────┘";

    /// The help of ravana warm, as the mockup draws it.
    const WARM: &str = "\
┌──────────────────────────────────────────────────────────────────────────────┐
│ RAVANA 0.4.0-beta1 · help warm                         ravana warm [options] │
├──────────────────────────────────────────────────────────────────────────────┤
│ » warm        builds the game's pipelines on this PC ahead of play, so the   │
│               driver has them when the game asks; a warm stopped before goes │
│               on where it stopped                                            │
├──────────────────────────────────────────────────────────────────────────────┤
│ » --all       builds every pipeline the books hold, as every warm does; kept │
│               for older scripts                                              │
│ » --jobs      COUNT: builds at once; three quarters of the processor's       │
│               threads, a quarter on battery, unless set                      │
│ » --for       SECONDS: stops giving out pipelines after this long, and says  │
│               how it went                                                    │
│ » --most      COUNT: stops after giving out this many, and says how it went  │
│ » --again     builds every pipeline again, those built before and those set  │
│               aside too                                                      │
├──────────────────────────────────────────────────────────────────────────────┤
│ 5 options of its own                  the options for every command work too │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
└──────────────────────────────────────────────────────────────────────────────┘";

    /// Every help: the whole line's, then each command's.
    pub(crate) fn samples() -> Vec<Sheet> {
        let line = Cli::command();
        std::iter::once(None)
            .chain(
                line.get_subcommands()
                    .map(|command| Some(command.get_name())),
            )
            .map(|named| sheet(&line, named))
            .collect()
    }

    /// `sheet` drawn 80 columns wide without colour, in the square set.
    fn square(sheet: &Sheet) -> String {
        sheet
            .framed(81, &PLAIN)
            .iter()
            .map(|line| Glyphs::Square.draw(line))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The help of the whole line and of ravana warm are drawn as their
    /// mockups have them; every help's lines are as wide as the frame at
    /// every width it takes, coloured or not, in glyphs of both sets, each
    /// name fits its column and the lines for scripts keep a row a line.
    #[test]
    fn help_sheets() {
        let line = Cli::command();
        assert_eq!(square(&sheet(&line, None)), ALL);
        assert_eq!(square(&sheet(&line, Some("warm"))), WARM);
        assert_eq!(square(&sheet(&line, Some("bogus"))), ALL);
        let helps = samples();
        assert_eq!(helps.len(), 9);
        for help in &helps {
            for width in NARROWEST..=WIDEST {
                for palette in [&COLOURED, &PLAIN] {
                    for drawn in help.framed(width + 1, palette) {
                        assert_eq!(visible_width(&drawn), width, "{width}: {drawn}");
                    }
                }
            }
            for drawn in help.framed(81, &PLAIN) {
                assert!(
                    Glyphs::Square.draw(&drawn).chars().all(square_glyph),
                    "{drawn}"
                );
            }
            for said in help.lines().iter().filter(|said| said.starts_with('»')) {
                let name: String = said.chars().skip(2).take(12).collect();
                assert!(name.ends_with(' '), "{said}");
            }
        }
        let lines = sheet(&line, None).lines();
        assert_eq!(
            lines[0],
            "RAVANA 0.4.0-beta1 · help · ravana [options] [command]"
        );
        assert_eq!(
            lines[2],
            "» run         starts the game with Ravana underneath, building first the pipelines \
             this PC lacks; ravana alone opens the launch screen"
        );
        assert_eq!(
            lines.last().map(String::as_str),
            Some("8 commands  ravana COMMAND --help shows its options")
        );
        assert_eq!(stray_glyphs(include_str!("help.rs")), Vec::<char>::new());
    }

    /// A command's help says it in full and lists its own options, or the
    /// values its argument takes: get names what it gets, bcpack with the
    /// file of one's own it takes, as Ravana ships and downloads no tables,
    /// and has no options of its own; doctor has neither.
    #[test]
    fn commands_in_full() {
        let line = Cli::command();
        let get = sheet(&line, Some("get")).lines();
        assert_eq!(
            get[0],
            "RAVANA 0.4.0-beta1 · help get · ravana get [options] WHAT [FILE]"
        );
        for said in [
            "» dlss        NVIDIA DLSS Super Resolution and Frame Generation, through Streamline",
            "» d3d12       Microsoft's Direct3D 12 Agility runtime, for older Windows builds",
            "» aftermath   NVIDIA's Nsight Aftermath library, for the graphics driver's dumps of \
             a lost card",
            "» bcpack      Microsoft's BCPack decoder tables, which the game's streamed \
             textures need, from a FILE you have, checked by its size and SHA-256 hash; \
             Ravana ships and downloads none",
        ] {
            assert!(get.contains(&String::from(said)), "{said}: {get:#?}");
        }
        assert!(
            get[2].ends_with(
                "bcpack FILE imports the BCPack tables from a copy you have into Ravana's data \
                 folder, and bcpack alone says where that copy goes; Ravana ships and downloads \
                 none"
            ),
            "{get:#?}"
        );
        assert_eq!(
            get.last().map(String::as_str),
            Some("no options of its own  the options for every command work too")
        );
        let doctor = sheet(&line, Some("doctor")).lines();
        assert_eq!(doctor.len(), 5, "{doctor:#?}");
        assert!(doctor[2].starts_with("» doctor      checks this PC, its graphics card"));
        let shaders = sheet(&line, Some("shaders")).lines();
        assert!(
            shaders
                .iter()
                .any(|said| said.starts_with("» --show      NAME: "))
        );
        assert!(!shaders.iter().any(|said| said.contains("--build")));
    }

    /// What options take is quiet wherever the help names it, the names
    /// bold and the rest plain.
    #[test]
    fn placeholders_are_quiet() {
        let line = Cli::command();
        let warm = sheet(&line, Some("warm")).framed(81, &COLOURED).join("\n");
        assert!(
            warm.contains("\x1b[90mCOUNT\x1b[0m: builds at once"),
            "{warm}"
        );
        assert!(warm.contains("\x1b[1m--jobs     \x1b[0m"), "{warm}");
        let all = sheet(&line, None).framed(81, &COLOURED).join("\n");
        assert!(all.contains("imports bcpack"), "{all}");
        assert!(all.contains("\x1b[90mFILE\x1b[0m"), "{all}");
        assert!(
            all.contains("\x1b[90mFOLDER\x1b[0m: your game dump"),
            "{all}"
        );
    }
}
