//! The controls: checked before the game starts, so a mistake in
//! `[controls]` is refused with its line rather than found in play, and
//! shown whole by `ravana controls` as a sheet: the settings of
//! `[controls]` in its header, then a block for each situation with every
//! action and the keys that press it.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use ravana_core::Config;
use ravana_core::panel::{self, Mark, Piece, Tone};
use ravana_core::sheet::{Row, Sheet};
use ravana_input::action::Kind;
use ravana_input::bindings::{Output, Table};
use ravana_input::key::Key;
use ravana_input::layer::{LAYERS, Layer, ViewButton};
use ravana_input::layout::Layout;
use ravana_input::settings::{Aim, MenuCursor, MouseIn, Prompts, Settings};

/// The columns an action's name is padded to; two more spaces come before
/// its keys.
const ACTION: usize = 16;

/// What the footer says of how the keys are changed.
const HINT: &str = "[controls] in ravana.toml changes them in play";

/// What the situation whose keys Ravana uses when it cannot tell the
/// game's says of itself, quietly under its row.
const UNSURE: &str = "the keys while Ravana cannot tell the situation";

/// The mistakes that refuse a settings file's `[controls]`: the file, and
/// each mistake with where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mistakes {
    /// The settings file.
    pub(crate) file: PathBuf,
    /// Each mistake in the file's order: its line and column, when it is
    /// anywhere in particular, and what is wrong, on one line.
    pub(crate) rows: Vec<(Option<(usize, usize)>, String)>,
}

impl std::fmt::Display for Mistakes {
    /// The file, then each mistake on a line of its own with its line and
    /// column, as the lines for scripts give them.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "[controls] in {} has mistakes:",
            self.file.display()
        )?;
        for (place, message) in &self.rows {
            match place {
                Some((line, column)) => {
                    write!(formatter, "\n  line {line}, column {column}: {message}")?;
                }
                None => write!(formatter, "\n  {message}")?,
            }
        }
        Ok(())
    }
}

impl std::error::Error for Mistakes {}

/// The table of the configuration file's `[controls]`, or of the defaults
/// when there is no file or `defaults` asks.
///
/// # Errors
///
/// Returns [`Mistakes`] with every mistake in the file, each with its line
/// and column, or the error of reading the file.
pub(crate) fn table(config: &Config, defaults: bool) -> Result<Table> {
    let text = match &config.source {
        Some(source) if !defaults => std::fs::read_to_string(source)
            .with_context(|| format!("reading {}", source.display()))?,
        _ => String::new(),
    };
    ravana_input::controls(&text).map_err(|problems| {
        let mut rows: Vec<(Option<(usize, usize)>, String)> = problems
            .iter()
            .map(|problem| {
                (
                    problem.place(&text),
                    problem.message.trim().replace('\n', "; "),
                )
            })
            .collect();
        rows.sort_by_key(|(place, _)| place.unwrap_or((usize::MAX, usize::MAX)));
        anyhow::Error::new(Mistakes {
            file: config.source.clone().unwrap_or_default(),
            rows,
        })
    })
}

/// The controls in a few words: the defaults, and how many actions
/// `[controls]` changed.
pub(crate) fn summary(table: &Table) -> String {
    match table.changes() {
        0 => String::from("defaults"),
        1 => String::from("defaults + 1 change"),
        changes => format!("defaults + {changes} changes"),
    }
}

/// What a key does on the pad, in words.
fn does(output: Output) -> String {
    match output {
        Output::Button(control) | Output::Axis(control) => control.name().to_owned(),
        Output::Tap(control) => format!("{} tap", control.name()),
        Output::HoldOnly(control) => format!("{} hold", control.name()),
        Output::Walk => String::from("slow left stick"),
        Output::Sticks => String::from("both sticks"),
        Output::FreeLook => String::from("mouse to the camera"),
        Output::Pointer => String::from("mouse on RS"),
        Output::Squeeze(control) => format!("{} partway", control.name()),
        Output::Trim(control, true) => format!("{} further", control.name()),
        Output::Trim(control, false) => format!("{} less", control.name()),
        Output::Native(native) => native.words().to_owned(),
        Output::Nothing => String::from("nothing"),
    }
}

/// The sheet of `ravana controls` for `table`: the settings of
/// `[controls]` in the header, with the settings file `file`, none, or the
/// file left out when `defaults` asks; a block for each situation that has
/// keys, naming its table in `ravana.toml`, with a line for each action,
/// its keys and what each presses on the pad, those `[controls]` changed
/// marked; and a footer counting the situations.
pub(crate) fn sheet(table: &Table, file: Option<&Path>, defaults: bool) -> Sheet {
    let summary = summary(table);
    let mut sheet = Sheet::new("controls").context(&summary);
    for (label, value) in header(table.settings()) {
        sheet = sheet.label(label, value);
    }
    sheet = sheet.label("settings", settings(table, file, defaults));
    let mut situations = 0_u64;
    for layer in LAYERS {
        if !table.actions(layer).is_empty() {
            situations += 1;
            sheet = sheet.block(vec![situation(table, layer)]);
        }
    }
    sheet.footer(
        vec![
            plain(panel::counted(situations, "situation", "situations")),
            dot(),
            plain(summary),
        ],
        HINT,
    )
}

/// `text`, plain.
fn plain(text: impl Into<String>) -> Piece {
    (Tone::Plain, text.into())
}

/// `text`, quiet.
fn quiet(text: impl Into<String>) -> Piece {
    (Tone::Quiet, text.into())
}

/// The quiet dot between facts on one line.
fn dot() -> Piece {
    quiet(" · ")
}

/// The header's rows for `settings`: the device whose buttons prompts
/// show, the pointer in menus, the game's View button, its layout, how the
/// aim key aims, and the mouse.
fn header(settings: &Settings) -> [(&'static str, Vec<Piece>); 6] {
    let prompts = match settings.prompts {
        Prompts::Auto => "the device used last",
        Prompts::Keyboard => "always the keyboard and mouse",
        Prompts::Controller => "always the controller",
        Prompts::PlayStation => "always a PlayStation pad's buttons",
    };
    let pointer = match settings.menu_cursor {
        MenuCursor::Hidden if ravana_input::hover::wanted() => vec![
            plain("shown in menus and kept in the window"),
            dot(),
            plain("F9 lets it go"),
        ],
        MenuCursor::Hidden => vec![
            plain("hidden in menus and kept in the window"),
            dot(),
            plain("F9 lets it go"),
        ],
        MenuCursor::Free => vec![
            plain("free to leave the window in menus"),
            dot(),
            plain("F9 lets it go in play"),
        ],
    };
    let view = match settings.view_button {
        ViewButton::Camera => "the game's View button turns the camera",
        ViewButton::Map => "the game's View button opens the map",
    };
    let layout = match settings.layout {
        Layout::Standard => "standard, until the game shows another",
        Layout::Experimental => "experimental, the game's own, until the game shows another",
        Layout::LeftHanded => "experimental, left-handed, until the game shows another",
    };
    let aim = match settings.aim {
        Aim::Hold => "while the aim key is held",
        Aim::Toggle => "from one press of the aim key to the next",
    };
    let mouse = settings.mouse;
    let mut mouse_row = vec![
        plain(format!("sensitivity {:.1}", mouse.sensitivity)),
        dot(),
        plain(format!("aiming {:.1}", mouse.aiming)),
        dot(),
        plain(format!("vehicles {:.1}", mouse.vehicles)),
        dot(),
        plain(if mouse.invert_y {
            "inverted"
        } else {
            "not inverted"
        }),
    ];
    for (moves, words) in [(mouse.flight, "flies"), (mouse.steering, "steers")] {
        if moves == MouseIn::Stick {
            mouse_row.extend([dot(), plain(words)]);
        }
    }
    [
        ("prompts", vec![plain(prompts)]),
        ("pointer", pointer),
        ("view", vec![plain(view)]),
        ("layout", vec![plain(layout)]),
        ("aim", vec![plain(aim)]),
        ("mouse", mouse_row),
    ]
}

/// The settings row: the file whose `[controls]` `table` holds, with how
/// many actions it changed; that there is none; or that `defaults` left
/// it out.
fn settings(table: &Table, file: Option<&Path>, defaults: bool) -> Vec<Piece> {
    let Some(file) = file else {
        return vec![plain("none: the defaults apply")];
    };
    let said = match (defaults, table.changes()) {
        (true, _) => String::from("--defaults leaves it out"),
        (false, 0) => String::from("no keys changed"),
        (false, changes) => panel::counted(
            u64::try_from(changes).unwrap_or(u64::MAX),
            "change",
            "changes",
        ),
    };
    vec![plain(crate::words::shown_path(file)), dot(), plain(said)]
}

/// The row of the situation `layer`: √ with its defaults, or » with how
/// many actions `[controls]` changed, its actions counted and its table in
/// `ravana.toml`; under it what the situation is when Ravana cannot tell
/// the game's, then a line for each action, a changed one marked, and the
/// mouse where it looks around.
fn situation(table: &Table, layer: Layer) -> Row {
    let actions = table.actions(layer);
    let changed = (0..actions.len())
        .filter(|&index| table.changed(layer, index))
        .count();
    let (mark, state) = if changed == 0 {
        (Mark::Done, String::from("defaults"))
    } else {
        (
            Mark::Info,
            format!(
                "{} changed",
                panel::grouped(u64::try_from(changed).unwrap_or(u64::MAX))
            ),
        )
    };
    let mut row = Row::status(
        mark,
        layer.words(),
        vec![
            plain(panel::counted(
                u64::try_from(actions.len()).unwrap_or(u64::MAX),
                "action",
                "actions",
            )),
            dot(),
            plain(state),
            dot(),
            quiet(format!("[controls.{}]", layer.name())),
        ],
    );
    if layer == Layer::Unknown {
        row = row.under(vec![quiet(UNSURE)], "");
    }
    for (index, action) in actions.iter().enumerate() {
        let detail = if table.changed(layer, index) {
            "changed"
        } else {
            ""
        };
        row = row.under(keys(table, layer, action.name, index), detail);
    }
    if layer_has_motion(table, layer) {
        row = row.under(
            vec![plain(format!("{:<ACTION$}  ", "look")), plain("the mouse")],
            "",
        );
    }
    row
}

/// The line of `layer`'s action `name`, its number `index`: the name in
/// its column, then each key bound to it, plain, with what it presses on
/// the pad quietly after it; a quiet none when no key is.
fn keys(table: &Table, layer: Layer, name: &str, index: usize) -> Vec<Piece> {
    let mut pieces = vec![plain(format!("{name:<ACTION$}  "))];
    let bound = table.bound(layer, index);
    if bound.is_empty() {
        pieces.push(quiet("none"));
    }
    for (place, key) in bound.iter().enumerate() {
        if place > 0 {
            pieces.push(dot());
        }
        pieces.push(plain(key.name()));
        if let Some(output) = table.output(layer, *key) {
            pieces.push(quiet(format!(" ({})", does(output))));
        }
    }
    pieces
}

/// Whether the mouse looks around in `layer`.
fn layer_has_motion(table: &Table, layer: Layer) -> bool {
    let stack = ravana_input::layer::Stack::Base(layer, None);
    layer.kind() == ravana_input::layer::Kind::Base
        && table
            .keycaps(
                stack,
                ravana_input::action::Control::RightStickUp,
                Kind::Tap,
            )
            .iter()
            .any(|key| key == Key::MOTION)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use ravana_core::panel::{
        COLOURED, Glyphs, NARROWEST, PLAIN, square_glyph, stray_glyphs, visible_width,
    };
    use ravana_core::sheet::Sheet;
    use ravana_core::{Config, Console, Output};

    use super::{Mistakes, sheet, table};
    use crate::guard::WIDEST;

    /// The defaults' sheet from its top to the end of the on-foot block,
    /// as the mockup draws it: 80 columns wide, without colour, in the
    /// square set.
    const HEAD: &str = "\
┌──────────────────────────────────────────────────────────────────────────────┐
│ RAVANA 0.9.0-beta2 · controls                                       defaults │
├──────────────────────────────────────────────────────────────────────────────┤
│ prompts   the device used last                                               │
│ pointer   shown in menus and kept in the window · F9 lets it go              │
│ view      the game's View button turns the camera                            │
│ layout    experimental, the game's own, until the game shows another         │
│ aim       while the aim key is held                                          │
│ mouse     sensitivity 4.0 · aiming 1.0 · vehicles 1.0 · not inverted         │
│ settings  none: the defaults apply                                           │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ on foot     42 actions · defaults · [controls.on_foot]                     │
│               view              V (View)                                     │
│               holster           Tab (LB)                                     │
│               loadout           Tab (LB)                                     │
│               aim               Mouse2 (LT)                                  │
│               phone             Mouse3 (Up) · Up (Up)                        │
│               phone_scanner     Up (Up)                                      │
│               radio_toggle      Left (Left)                                  │
│               radio_menu        Left (Left)                                  │
│               hud               Z (Down) · Down (Down)                       │
│               hud_navigate      Down (Down)                                  │
│               detonate          G (Right) · Right (Right)                    │
│               switch_character  LAlt (Right hold) · Right (Right)            │
│               sprint            LShift (LS) · Enter (LS)                     │
│               move_forward      W (LS-Up)                                    │
│               move_back         S (LS-Down)                                  │
│               move_left         A (LS-Left)                                  │
│               move_right        D (LS-Right)                                 │
│               pause             Esc (Menu) · P (Menu)                        │
│               cover             Q (RB)                                       │
│               attack            Mouse1 (RT)                                  │
│               enter_interact    F (Y) · E (Y)                                │
│               melee             R (X)                                        │
│               duck              LCtrl (B)                                    │
│               rest              X (B hold)                                   │
│               jump              Space (A)                                    │
│               look_behind       C (RS)                                       │
│               look_up           I (RS-Up)                                    │
│               look_down         K (RS-Down)                                  │
│               look_left         J (RS-Left)                                  │
│               look_right        L (RS-Right)                                 │
│               map               M (Menu)                                     │
│               squeeze_lt        U (LT partway)                               │
│               squeeze_rt        O (RT partway)                               │
│               squeeze_lt_less   7 (LT less)                                  │
│               squeeze_lt_more   8 (LT further)                               │
│               squeeze_rt_less   9 (RT less)                                  │
│               squeeze_rt_more   0 (RT further)                               │
│               walk              B (slow left stick)                          │
│               special           CapsLock (both sticks)                       │
│               pointer           Mouse4 (mouse on RS) · RAlt (mouse on RS)    │
│               next_weapon       WheelDown (next weapon)                      │
│               previous_weapon   WheelUp (previous weapon)                    │
│               look              the mouse                                    │
├──────────────────────────────────────────────────────────────────────────────┤";

    /// The wheel's block, as the mockup draws it.
    const WHEEL: &str = "\
├──────────────────────────────────────────────────────────────────────────────┤
│ √ wheel       7 actions · defaults · [controls.wheel]                        │
│               next_item         WheelDown (RT)                               │
│               previous_item     WheelUp (LT)                                 │
│               next_panel        Mouse3 (RB) · E (RB) · WheelRight (RB)       │
│               previous_panel    Q (LB) · WheelLeft (LB)                      │
│               list_up           Up (RS-Up)                                   │
│               list_down         Down (RS-Down)                               │
│               ignore            Mouse1 (nothing) · Mouse2 (nothing)          │
├──────────────────────────────────────────────────────────────────────────────┤";

    /// The footer, as the mockup draws it.
    const FOOT: &str = "\
├──────────────────────────────────────────────────────────────────────────────┤
│ 15 situations · defaults      [controls] in ravana.toml changes them in play │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
└──────────────────────────────────────────────────────────────────────────────┘";

    /// The defaults give one block for each of the fifteen situations
    /// with keys, drawn as the mockup has them and exactly as wide as the
    /// frame at every width it takes, coloured or not, in glyphs of both
    /// sets; a change in `[controls]` marks its situation » with how many
    /// actions changed and its action's line changed, and the title, the
    /// settings row and the footer count it.
    #[test]
    fn controls_sheet() {
        let defaults = ravana_input::controls("").unwrap();
        let drawn = sheet(&defaults, None, false);
        let square: Vec<String> = drawn
            .framed(81, &PLAIN)
            .iter()
            .map(|line| Glyphs::Square.draw(line))
            .collect();
        let text = square.join("\n");
        for part in [HEAD, WHEEL, FOOT] {
            assert!(text.contains(part), "{text}");
        }
        assert!(text.starts_with(HEAD) && text.ends_with(FOOT));
        let lines = drawn.lines();
        let situations: Vec<&String> = lines.iter().filter(|line| line.starts_with('√')).collect();
        assert_eq!(situations.len(), 15, "{situations:#?}");
        let unsure = lines
            .iter()
            .position(|line| line.starts_with("√ unsure "))
            .unwrap();
        assert_eq!(
            lines[unsure + 1],
            "              the keys while Ravana cannot tell the situation"
        );
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains("cannot tell"))
                .count(),
            1
        );
        assert!(
            !lines
                .iter()
                .any(|line| line.contains("[controls.text_entry]"))
        );
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                for line in drawn.framed(width + 1, palette) {
                    assert_eq!(visible_width(&line), width, "{width}: {line}");
                }
            }
        }
        for line in &square {
            assert!(line.chars().all(square_glyph), "{line}");
        }
        assert_eq!(
            stray_glyphs(include_str!("controls.rs")),
            Vec::<char>::new()
        );
        let file = Path::new(r"D:\Games\MyDump\ravana.toml");
        let changed =
            ravana_input::controls("[controls.on_foot]\njump = [\"Space\", \"Mouse4\"]\n").unwrap();
        let drawn = sheet(&changed, Some(file), false);
        let lines = drawn.lines();
        assert_eq!(
            lines[0],
            "RAVANA 0.9.0-beta2 · controls · defaults + 1 change"
        );
        assert!(lines.contains(&String::from(
            r"settings  D:\Games\MyDump\ravana.toml · 1 change"
        )));
        assert!(lines.contains(&String::from(
            "» on foot     42 actions · 1 changed · [controls.on_foot]"
        )));
        assert!(lines.contains(&String::from(
            "              jump              Space (A) · Mouse4 (A)  changed"
        )));
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.ends_with("changed"))
                .count(),
            1
        );
        assert!(drawn.framed(81, &PLAIN).contains(&String::from(
            "│               jump              Space (A) · Mouse4 (A)               changed │"
        )));
        assert_eq!(
            lines.last().map(String::as_str),
            Some(
                "15 situations · defaults + 1 change  [controls] in ravana.toml changes them in \
                 play"
            )
        );
        assert!(
            sheet(&defaults, Some(file), true)
                .lines()
                .contains(&String::from(
                    r"settings  D:\Games\MyDump\ravana.toml · --defaults leaves it out"
                ))
        );
    }

    /// A configuration reading the settings file `source`.
    fn config(source: &Path) -> Config {
        Config {
            game_dir: None,
            game_from: None,
            home: PathBuf::from(r"C:\Users\you\AppData\Local\Ravana"),
            source: Some(source.to_path_buf()),
            console: Console::default(),
            output: Output::default(),
            hud: ravana_core::output::Hud::default(),
            graphics: ravana_core::graphics::Graphics::default(),
            display: ravana_core::display::DisplayMode::default(),
            monitor: None,
            resolution: None,
            refresh: None,
            frame_rate: ravana_core::display::FrameRate::default(),
            vrr: ravana_core::display::Vrr::default(),
            warm: true,
        }
    }

    /// Mistakes in `[controls]` refuse the file, each with its line and
    /// column, in the file's order; the stopped sheet draws a failure for
    /// each, named by its line, under the file and over a footer counting
    /// them, and the lines for scripts keep one line a mistake; the
    /// defaults asked for are no mistake.
    #[test]
    fn mistakes_are_rows() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ravana.toml");
        std::fs::write(
            &file,
            "[controls.on_foot]\nsprint = [\"Space\"]\ncover = [\"F1\"]\njump = [\"Space\"]\n",
        )
        .unwrap();
        let error = table(&config(&file), false).unwrap_err();
        let mistakes = error.downcast_ref::<Mistakes>().unwrap();
        assert_eq!(mistakes.file, file);
        assert_eq!(
            mistakes.rows,
            vec![
                (
                    Some((3, 10)),
                    String::from("F1 is Ravana's own key and cannot be bound")
                ),
                (
                    Some((4, 9)),
                    String::from("Space does two things in on_foot: sprint and jump")
                ),
            ]
        );
        let lines = crate::stopped::sheet("run", &error, Duration::ZERO, false).lines();
        assert!(lines.contains(&String::from(
            "× line 4      column 9: Space does two things in on_foot: sprint and jump"
        )));
        assert!(lines.contains(&String::from(
            "× line 3      column 10: F1 is Ravana's own key and cannot be bound"
        )));
        assert_eq!(
            lines.last().map(String::as_str),
            Some("0:00 elapsed · 2 mistakes in [controls]  nothing was started")
        );
        let said = format!("{error:#}");
        assert!(said.starts_with("[controls] in "), "{said}");
        assert!(
            said.ends_with(
                "has mistakes:\n  line 3, column 10: F1 is Ravana's own key and cannot be bound\n  \
                 line 4, column 9: Space does two things in on_foot: sprint and jump"
            ),
            "{said}"
        );
        assert!(table(&config(&file), true).is_ok());
    }

    /// The controls' sheets of the defaults and of one change, for the
    /// guard over every view.
    pub(crate) fn samples() -> Vec<Sheet> {
        let changed =
            ravana_input::controls("[controls.on_foot]\njump = [\"Space\", \"Mouse4\"]\n").unwrap();
        vec![
            sheet(&ravana_input::controls("").unwrap(), None, false),
            sheet(
                &changed,
                Some(Path::new(r"D:\Games\MyDump\ravana.toml")),
                false,
            ),
        ]
    }
}
