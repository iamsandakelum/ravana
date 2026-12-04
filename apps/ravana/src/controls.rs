//! The controls: checked before the game starts, so a mistake in
//! `[controls]` is refused with its line rather than found in play, and
//! shown whole by `ravana controls`.

use std::fmt::Write as _;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use ravana_core::Config;
use ravana_input::action::Kind;
use ravana_input::bindings::{Output, Table};
use ravana_input::key::Key;
use ravana_input::layer::{LAYERS, Layer};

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

/// The banner's line about the controls.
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
        Output::Walk => String::from("half the left stick"),
        Output::Nothing => String::from("nothing"),
    }
}

/// Every layer's actions, their keys and what each key presses.
#[must_use]
pub(crate) fn render(table: &Table) -> String {
    let mut text = String::new();
    for layer in LAYERS {
        let actions = table.actions(layer);
        if actions.is_empty() {
            continue;
        }
        let _ = writeln!(text, "[controls.{}]", layer.name());
        for (index, action) in actions.iter().enumerate() {
            let keys = table.bound(layer, index);
            let names: Vec<String> = keys
                .iter()
                .map(|key| match table.output(layer, *key) {
                    Some(output) => format!("{} ({})", key.name(), does(output)),
                    None => key.name().to_owned(),
                })
                .collect();
            let shown = if names.is_empty() {
                String::from("-")
            } else {
                names.join(", ")
            };
            let _ = writeln!(text, "  {:<18} {shown}", action.name);
        }
        if layer_has_motion(table, layer) {
            let _ = writeln!(text, "  {:<18} the mouse", "look");
        }
        text.push('\n');
    }
    text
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
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use ravana_core::{Config, Console, Output};

    use super::{Mistakes, table};

    /// A configuration reading the settings file `source`.
    fn config(source: &Path) -> Config {
        Config {
            game_dir: None,
            game_from: None,
            home: PathBuf::from(r"C:\Users\you\AppData\Local\Ravana"),
            source: Some(source.to_path_buf()),
            console: Console::default(),
            output: Output::default(),
            graphics: ravana_core::graphics::Graphics::default(),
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
            "[controls.on_foot]\nsprint = [\"Space\"]\ncover = [\"F1\"]\n",
        )
        .unwrap();
        let error = table(&config(&file), false).unwrap_err();
        let mistakes = error.downcast_ref::<Mistakes>().unwrap();
        assert_eq!(mistakes.file, file);
        assert_eq!(
            mistakes.rows,
            vec![
                (
                    Some((2, 11)),
                    String::from("Space does two things in on_foot: jump and sprint")
                ),
                (
                    Some((3, 10)),
                    String::from("F1 is Ravana's own key and cannot be bound")
                ),
            ]
        );
        let lines = crate::stopped::sheet("run", &error, Duration::ZERO, false).lines();
        assert!(lines.contains(&String::from(
            "× line 2      column 11: Space does two things in on_foot: jump and sprint"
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
                "has mistakes:\n  line 2, column 11: Space does two things in on_foot: jump and \
                 sprint\n  line 3, column 10: F1 is Ravana's own key and cannot be bound"
            ),
            "{said}"
        );
        assert!(table(&config(&file), true).is_ok());
    }
}
