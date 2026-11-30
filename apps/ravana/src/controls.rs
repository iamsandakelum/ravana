//! The controls: checked before the game starts, so a mistake in
//! `[controls]` is refused with its line rather than found in play, and
//! shown whole by `ravana controls`.

use std::fmt::Write as _;

use anyhow::{Result, bail};
use ravana_core::Config;
use ravana_input::action::Kind;
use ravana_input::bindings::{Output, Table};
use ravana_input::key::Key;
use ravana_input::layer::{LAYERS, Layer};

/// The table of the configuration file's `[controls]`, or of the defaults
/// when there is no file or `defaults` asks.
///
/// # Errors
///
/// Returns every mistake in the file, each with its line and column.
pub(crate) fn table(config: &Config, defaults: bool) -> Result<Table> {
    let text = match &config.source {
        Some(source) if !defaults => std::fs::read_to_string(source)?,
        _ => String::new(),
    };
    ravana_input::controls(&text).or_else(|problems| {
        let source = config
            .source
            .as_ref()
            .map_or_else(String::new, |source| source.display().to_string());
        let lines: Vec<String> = problems
            .iter()
            .map(|problem| format!("  {}", problem.describe(&text)))
            .collect();
        bail!("[controls] in {source} has mistakes:\n{}", lines.join("\n"))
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
