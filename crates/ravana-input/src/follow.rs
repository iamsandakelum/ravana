//! The game's own controller layouts followed, on foot and in vehicles
//! apart. The buttons the game's live mappings read its inputs on tell
//! which of its layouts it is in (`RAVANA_LIVE_LAYOUT`); until they tell a
//! half's, the button the game draws a prompt for one of its inputs on
//! does. When the keys' layout for that half places none of the input's
//! actions there, the first layout that does is put in for the rest of the
//! run, the table is built again from the controls last applied, and
//! published. A change of layout in the game's own menu changes its
//! mappings and redraws its prompts, so the keys follow it too. The
//! layouts seen are kept in Ravana's cache, and the next start begins with
//! them.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::action::Control;
use crate::bindings::{self, Table};
use crate::hint;
use crate::layout::{Family, Layout};
use crate::settings::{Controls, Problem};

/// The layouts the game was seen in, by [`Family::index`]: 1 and the
/// layout's place in [`Layout::ALL`], or 0 while none was seen.
static SEEN: [AtomicU8; 2] = [AtomicU8::new(0), AtomicU8::new(0)];

/// The controls the table in effect was built from, before the layouts
/// seen were put in: held while a table is built and published.
static APPLIED: Mutex<Option<Controls>> = Mutex::new(None);

/// The file the layouts seen are kept in, once known.
static RECORD: OnceLock<PathBuf> = OnceLock::new();

/// The layout the game was seen in for `family`.
fn seen(family: Family) -> Option<Layout> {
    let at = SEEN[family.index()].load(Ordering::Acquire);
    Layout::ALL.get(usize::from(at).checked_sub(1)?).copied()
}

/// Notes `layout` as the one the game was seen in for `family`.
fn see(family: Family, layout: Layout) {
    let place = Layout::ALL
        .iter()
        .position(|known| *known == layout)
        .and_then(|place| u8::try_from(place + 1).ok())
        .unwrap_or(0);
    SEEN[family.index()].store(place, Ordering::Release);
}

/// Where the layouts the game was seen in are kept: in Ravana's home's
/// cache.
#[must_use]
pub(crate) fn layout_record(home: &Path) -> PathBuf {
    home.join("cache").join("controls-layout.toml")
}

/// The record of the layouts `seen`, by [`Family::index`], one line each
/// for those seen.
fn record_text(seen: [Option<Layout>; 2]) -> String {
    Family::ALL
        .into_iter()
        .zip(seen)
        .filter_map(|(family, layout)| {
            layout.map(|layout| format!("{} = \"{}\"\n", record_key(family), layout.name()))
        })
        .collect()
}

/// The key of `family`'s line in the record.
const fn record_key(family: Family) -> &'static str {
    match family {
        Family::OnFoot => "on_foot",
        Family::Vehicle => "vehicles",
    }
}

/// The layouts a record's `text` names, by [`Family::index`]: lines of
/// another key or of no layout name none.
fn read_record(text: &str) -> [Option<Layout>; 2] {
    let mut found = [None; 2];
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        for family in Family::ALL {
            if key.trim() == record_key(family) {
                found[family.index()] = Layout::named(value);
            }
        }
    }
    found
}

/// Begins with the layouts the record at `path` keeps, and keeps the ones
/// seen there from now on; a record missing or unreadable keeps none.
pub(crate) fn restore(path: PathBuf) {
    if let Ok(text) = std::fs::read_to_string(&path) {
        let kept = read_record(&text);
        for (family, layout) in Family::ALL.into_iter().zip(kept) {
            if let Some(layout) = layout {
                see(family, layout);
                tracing::info!(
                    target: "input",
                    half = family.words(),
                    layout = layout.name(),
                    "controls: the keys start with the layout the game was last seen in"
                );
            }
        }
    }
    let _ = RECORD.set(path);
}

/// Writes the layouts seen to the record, when one is known.
fn keep() {
    let Some(path) = RECORD.get() else {
        return;
    };
    let text = record_text(Family::ALL.map(seen));
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, text));
    if let Err(error) = written {
        tracing::warn!(target: "input", path = %path.display(), %error, "controls: the layout seen cannot be kept for the next start");
    }
}

/// `controls` with the layouts the game was seen in put in.
fn with_seen(mut controls: Controls) -> Controls {
    for family in Family::ALL {
        if let Some(layout) = seen(family) {
            controls.settings.set_layout(family, layout);
        }
    }
    controls
}

/// Builds the table of `controls`, with the layouts the game was seen in
/// put in, and publishes it, keeping `controls` as those applied: its
/// generation and how many actions `controls` changed.
///
/// # Errors
///
/// Returns every mistake [`Table::build`] finds; the table in effect stays.
pub(crate) fn apply(controls: Controls) -> Result<(u64, usize), Vec<Problem>> {
    let mut applied = APPLIED.lock().unwrap_or_else(PoisonError::into_inner);
    let table = Table::build(&with_seen(controls.clone()))?;
    for taken in table.taken() {
        tracing::info!(target: "input", "{taken}");
    }
    let changes = table.changes();
    let generation = bindings::publish(table);
    *applied = Some(controls);
    Ok((generation, changes))
}

/// The layout the keys take for a half whose layout is `now` when the game
/// draws an input on a button that the layouts of `layouts`, bits of
/// [`Layout::bit`], place one of its actions on: none while `now` is among
/// them or none does, else the first of [`Layout::ALL`] among them.
#[must_use]
fn followed(now: Layout, layouts: u8) -> Option<Layout> {
    if layouts == 0 || layouts & now.bit() != 0 {
        return None;
    }
    Layout::ALL
        .into_iter()
        .find(|layout| layouts & layout.bit() != 0)
}

/// Whether the game's live mappings have told each half's layout this run,
/// by [`Family::index`]: from then on they alone move that half's keys.
static TOLD_LIVE: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

/// Where the keys learnt the game's layout from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Told {
    /// A prompt the game drew.
    Prompt,
    /// The game's live mappings.
    Live,
}

/// Has the keys of `family` take the layout of `layouts`, bits of
/// [`Layout::bit`], told by `told`, when the keys' layout is not among
/// them: the layout is noted and kept for the next start, and the table is
/// built again from the controls last applied and published.
fn follow(family: Family, layouts: u8, told: Told) {
    if followed(bindings::current().settings().layout_of(family), layouts).is_none() {
        return;
    }
    let mut applied = APPLIED.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(layout) = followed(bindings::current().settings().layout_of(family), layouts) else {
        return;
    };
    see(family, layout);
    keep();
    let controls = applied.clone().unwrap_or_default();
    match Table::build(&with_seen(controls.clone())) {
        Ok(table) => {
            let generation = bindings::publish(table);
            *applied = Some(controls);
            let shown = match told {
                Told::Prompt => "the game's prompts show its controller layout; the keys follow it",
                Told::Live => {
                    "the game's live mappings show its controller layout; the keys follow it (RAVANA_LIVE_LAYOUT)"
                }
            };
            tracing::info!(
                target: "input",
                half = family.words(),
                layout = layout.name(),
                generation,
                "{shown}"
            );
        }
        Err(problems) => {
            tracing::warn!(
                target: "input",
                half = family.words(),
                layout = layout.name(),
                ?problems,
                "the keys cannot follow the game's controller layout"
            );
        }
    }
}

/// Has the keys follow the layout the game is in, told by the game drawing
/// a prompt for the input named by `hash` on the pad's `control`, unless
/// its live mappings told that half's layout already. Called for every pad
/// icon the game draws for one of its inputs: while the keys' layout agrees
/// it costs a lookup.
pub fn drawn(hash: u32, control: Control) {
    let Some((family, layouts)) = hint::drawn(hash, control) else {
        return;
    };
    if TOLD_LIVE[family.index()].load(Ordering::Acquire) {
        return;
    }
    follow(family, layouts, Told::Prompt);
}

/// Has the keys of `family` follow the layouts of `layouts`, bits of
/// [`Layout::bit`], that the game's live mappings fit: none fitting, or
/// every layout, tells nothing; any other answer is the game's own, so its
/// prompts no longer move that half's keys.
pub(crate) fn live(family: Family, layouts: u8) {
    let every = Layout::ALL
        .iter()
        .fold(0, |bits, layout| bits | layout.bit());
    if layouts == 0 || layouts == every {
        return;
    }
    if !TOLD_LIVE[family.index()].swap(true, Ordering::AcqRel) {
        let fitting: Vec<&str> = Layout::ALL
            .iter()
            .filter(|layout| layouts & layout.bit() != 0)
            .map(|layout| layout.name())
            .collect();
        tracing::info!(target: "input", half = family.words(), ?fitting, "the game's live mappings tell its controller layout; its prompts no longer move these keys (RAVANA_LIVE_LAYOUT)");
    }
    follow(family, layouts, Told::Live);
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{followed, layout_record, read_record, record_text};
    use crate::layout::{Family, Layout};

    /// The record keeps the layouts seen, one line each, and reads them
    /// back; a half not seen has no line, and a line of another key or of
    /// no layout's name reads as none. It lies in the home's cache.
    #[test]
    fn keeps_the_layouts_seen() {
        let both = [Some(Layout::Standard), Some(Layout::LeftHanded)];
        let text = record_text(both);
        assert_eq!(
            text,
            "on_foot = \"standard\"\nvehicles = \"experimental-left\"\n"
        );
        assert_eq!(read_record(&text), both);
        let on_foot = [Some(Layout::Experimental), None];
        assert_eq!(record_text(on_foot), "on_foot = \"experimental\"\n");
        assert_eq!(read_record(&record_text(on_foot)), on_foot);
        assert_eq!(
            read_record("other = \"standard\"\nvehicles = \"sideways\"\nnothing\n"),
            [None, None]
        );
        assert_eq!(
            layout_record(Path::new("home")),
            Path::new("home").join("cache").join("controls-layout.toml")
        );
    }

    /// Live mappings that no layout fits, or that every layout fits, tell
    /// nothing, and the game's prompts still move the keys.
    #[test]
    fn live_mappings_that_tell_nothing_change_nothing() {
        let every = Layout::ALL
            .iter()
            .fold(0, |bits, layout| bits | layout.bit());
        for layouts in [0, every] {
            super::live(Family::Vehicle, layouts);
        }
        assert!(
            !super::TOLD_LIVE[Family::Vehicle.index()].load(std::sync::atomic::Ordering::Acquire)
        );
    }

    /// A layout among those that fit stays; else the first that fits of
    /// the game's own, the standard and the left-handed is taken, and a
    /// button no layout fits changes nothing.
    #[test]
    fn follows_the_layout_shown() {
        let all = Layout::Standard.bit() | Layout::Experimental.bit() | Layout::LeftHanded.bit();
        assert_eq!(followed(Layout::Standard, all), None);
        assert_eq!(followed(Layout::Standard, 0), None);
        assert_eq!(
            followed(Layout::Standard, Layout::Experimental.bit()),
            Some(Layout::Experimental)
        );
        assert_eq!(
            followed(
                Layout::Standard,
                Layout::LeftHanded.bit() | Layout::Experimental.bit()
            ),
            Some(Layout::Experimental)
        );
        assert_eq!(
            followed(Layout::Experimental, Layout::Standard.bit()),
            Some(Layout::Standard)
        );
        assert_eq!(
            followed(
                Layout::LeftHanded,
                Layout::LeftHanded.bit() | Layout::Experimental.bit()
            ),
            None
        );
    }
}
