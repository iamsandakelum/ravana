//! Ravana's own pages of the menu, after the book's: Stats, the panels F1
//! to F3 shown or hidden and how large the panels and the menu are drawn,
//! each change taking hold at once, the size saved in `ravana.toml`; and
//! About, what Ravana knows of itself, the game and the PC, facts to read.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use ravana_core::overlay::PanelSize;
use ravana_core::settings::{self, Change};

use super::super::figures::Machine;
use super::super::{COUNTER, EXTENDED, SHOWING, SIZE_SWITCH, STATUS};
use super::{Applies, Book, Outcome, Page, Row};

/// The size's row's name.
const SIZE_KEY: &str = "ravana.size";

/// Each panel's row: its name, its bit among the panels shown, its label
/// and what it shows.
const PANELS: [(&str, u32, &str, &str); 3] = [
    (
        "ravana.counter",
        COUNTER,
        "Frame counter (F1)",
        "A pill in the corner with the frames a second the game draws, and those frame generation shows while it makes frames.",
    ),
    (
        "ravana.full",
        STATUS,
        "Full panel (F2)",
        "The frames, the card's work and memory, the PC and their history, under the counter.",
    ),
    (
        "ravana.extended",
        EXTENDED,
        "Extended figures (F3)",
        "Where a frame's time goes: preparing's parts, the submission line, what goes to the card and back, what held a frame, and the draws.",
    ),
];

/// The size's name on the page.
const fn size_name(size: PanelSize) -> &'static str {
    match size {
        PanelSize::Small => "Small",
        PanelSize::Medium => "Medium",
        PanelSize::Large => "Large",
    }
}

/// The size after `size`, or before it when `back`; none past either end.
fn size_step(size: PanelSize, back: bool) -> Option<PanelSize> {
    let at = PanelSize::ALL.iter().position(|&known| known == size)?;
    let to = if back { at.checked_sub(1)? } else { at + 1 };
    PanelSize::ALL.get(to).copied()
}

/// The size's row: fixed while `RAVANA_OVERLAY_SIZE` sets it.
fn size_row() -> Row {
    let applies = if SIZE_SWITCH.get().is_some() {
        Applies::Fixed(String::from("RAVANA_OVERLAY_SIZE sets it"))
    } else {
        Applies::Now
    };
    Row {
        key: SIZE_KEY.to_owned(),
        label: String::from("Panel size"),
        value: size_name(super::super::panel_size()).to_owned(),
        note: String::from("medium follows the display's scale"),
        mark: String::new(),
        about: String::from(
            "How large the panels' and this menu's text is. Medium is the size of text at the display's own scale in Windows; small and large a little smaller and larger.",
        ),
        applies,
    }
}

/// The settings file the game's process was started with, or
/// `ravana.toml` in Ravana's home; none when neither is known.
fn settings_file() -> Option<PathBuf> {
    let named = |variable: &str| std::env::var_os(variable).filter(|value| !value.is_empty());
    named("RAVANA_CONFIG")
        .map(PathBuf::from)
        .or_else(|| named("RAVANA_HOME").map(|home| PathBuf::from(home).join("ravana.toml")))
}

/// Writes `size` into `[overlay]` of the settings file, the key taken out
/// at medium, never in the game's folder.
fn save_size(size: PanelSize) -> Result<(), String> {
    let file = settings_file().ok_or_else(|| String::from("no settings file is known"))?;
    let game = std::env::var_os("RAVANA_GAME_DIR").map(PathBuf::from);
    let change = if size == PanelSize::Medium {
        Change::clear("overlay", "size")
    } else {
        Change::set("overlay", "size", settings::quoted(size.key()))
    };
    settings::save(&file, &[change], game.as_deref()).map_err(|error| error.to_string())
}

/// Moves the panels' size one step on, or back when `back`, at once, and
/// saves it.
fn step_size(back: bool) -> Outcome {
    let Some(size) = size_step(super::super::panel_size(), back) else {
        return Outcome::Same;
    };
    super::super::set_size(size);
    super::super::worker::wake();
    tracing::info!(target: "host", size = size.key(), "the panels' size, from the menu");
    match save_size(size) {
        Ok(()) => Outcome::Changed(format!(
            "Panel size: {}, at once. Saved to ravana.toml.",
            size_name(size)
        )),
        Err(why) => Outcome::Refused(format!(
            "Panel size: {} for now, but not saved: {why}.",
            size_name(size)
        )),
    }
}

/// `bytes` in gibibytes.
#[expect(
    clippy::cast_precision_loss,
    reason = "memory sizes are far below 2^52 bytes"
)]
fn gib(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1_u32 << 30)
}

/// A fact's row: `label` reading `value`.
fn fact(key: &str, label: &str, value: String, about: &str) -> Row {
    Row {
        key: key.to_owned(),
        label: label.to_owned(),
        value,
        note: String::new(),
        mark: String::new(),
        about: about.to_owned(),
        applies: Applies::Fact,
    }
}

/// The About page's rows for `machine`.
fn about(machine: &Machine) -> Vec<Row> {
    let version = crate::build().unwrap_or(env!("CARGO_PKG_VERSION"));
    let mut rows = vec![
        fact(
            "ravana.version",
            "Ravana",
            version.to_owned(),
            "Ravana's version. Released under the GPL-3.0 license.",
        ),
        fact(
            "ravana.console",
            "Console",
            machine.console.to_owned(),
            "The console the game believes it runs on.",
        ),
        fact(
            "ravana.build",
            "Game build",
            machine.build.unwrap_or("not known").to_owned(),
            "The build of the game Ravana runs, when it knows it.",
        ),
    ];
    if !machine.card.is_empty() {
        rows.push(fact(
            "ravana.card",
            "Graphics card",
            format!("{} · {:.0} GB", machine.card, gib(machine.card_memory)),
            "The card the game draws on, and its own memory.",
        ));
    }
    if !machine.processor.is_empty() {
        let cores = if machine.cores > 0 {
            format!(" · {} cores", machine.cores)
        } else {
            String::new()
        };
        rows.push(fact(
            "ravana.processor",
            "Processor",
            format!("{}{cores}", machine.processor),
            "The PC's processor and its physical cores.",
        ));
    }
    rows.push(fact(
        "ravana.memory",
        "Memory",
        format!("{:.1} GB", gib(machine.memory)),
        "The PC's memory as Windows sees it.",
    ));
    rows
}

/// Ravana's own pages: the panels shown, and the facts read once.
#[derive(Debug)]
pub(in super::super) struct Own {
    /// The About page's rows.
    about: Vec<Row>,
}

impl Own {
    /// Ravana's own pages for `machine`.
    pub(in super::super) fn new(machine: &Machine) -> Self {
        Self {
            about: about(machine),
        }
    }
}

impl Book for Own {
    fn pages(&mut self) -> Vec<Page> {
        let showing = SHOWING.load(Ordering::Acquire);
        let mut panels: Vec<Row> = PANELS
            .iter()
            .map(|&(key, bit, label, about)| Row {
                key: key.to_owned(),
                label: label.to_owned(),
                value: String::from(if showing & bit != 0 {
                    "Shown"
                } else {
                    "Hidden"
                }),
                note: String::new(),
                mark: String::new(),
                about: about.to_owned(),
                applies: Applies::Now,
            })
            .collect();
        panels.push(size_row());
        vec![
            Page {
                title: String::from("Stats"),
                rows: panels,
            },
            Page {
                title: String::from("About"),
                rows: self.about.clone(),
            },
        ]
    }

    fn step(&mut self, key: &str, back: bool) -> Outcome {
        if key == SIZE_KEY {
            return step_size(back);
        }
        let Some(&(_, bit, label, _)) = PANELS.iter().find(|(known, ..)| *known == key) else {
            return Outcome::Same;
        };
        let before = SHOWING.fetch_xor(bit, Ordering::AcqRel);
        super::super::worker::wake();
        let now = if before & bit == 0 { "shown" } else { "hidden" };
        tracing::info!(target: "host", now, "{label}, from the menu");
        Outcome::Changed(format!("{label}: {now}, at once."))
    }
}

#[cfg(test)]
mod tests {
    use ravana_core::overlay::PanelSize;

    use super::{Own, about, size_step};
    use crate::output::overlay::figures::Machine;
    use crate::output::overlay::menu::{Applies, Book};

    /// A machine as the overlay describes it.
    fn machine() -> Machine {
        Machine {
            console: "Xbox Series X",
            build: None,
            processor: String::from("Core i9-14900HX"),
            cores: 24,
            megahertz: Some(2_200),
            threads: 32,
            memory: 34_000_000_000,
            modules: None,
            card: String::from("RTX 5070 Laptop GPU"),
            card_memory: 8 << 30,
        }
    }

    /// Ravana's own pages are Stats, its three panels and their size each
    /// a row that changes at once, the size stepping from small to large,
    /// and About, facts of Ravana, the game and the PC.
    #[test]
    fn lists_its_own_pages() {
        let mut own = Own::new(&machine());
        let pages = own.pages();
        let titles: Vec<&str> = pages.iter().map(|page| page.title.as_str()).collect();
        assert_eq!(titles, ["Stats", "About"]);
        assert_eq!(pages[0].rows.len(), 4);
        assert_eq!(pages[0].rows[3].label, "Panel size");
        assert!(pages[0].rows.iter().all(|row| row.applies == Applies::Now));
        assert!(pages[1].rows.iter().all(|row| row.applies == Applies::Fact));
        let rows = about(&machine());
        let card = rows.iter().find(|row| row.key == "ravana.card").unwrap();
        assert_eq!(card.value, "RTX 5070 Laptop GPU · 8 GB");
        let build = rows.iter().find(|row| row.key == "ravana.build").unwrap();
        assert_eq!(build.value, "not known");
        assert_eq!(
            own.step("nothing.like.it", false),
            crate::output::overlay::menu::Outcome::Same
        );
        assert_eq!(size_step(PanelSize::Medium, false), Some(PanelSize::Large));
        assert_eq!(size_step(PanelSize::Medium, true), Some(PanelSize::Small));
        assert_eq!(size_step(PanelSize::Large, false), None);
        assert_eq!(size_step(PanelSize::Small, true), None);
    }
}
