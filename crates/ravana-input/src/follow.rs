//! The game's own controller layouts followed. The button the game draws
//! a prompt for one of its inputs on tells which of its layouts it is in,
//! on foot and in vehicles apart; when the keys' layout for that half
//! places none of the input's actions there, the first layout that does is
//! put in for the rest of the run, the table is built again from the
//! controls last applied, and published. A change of layout in the game's
//! own menu redraws its prompts, so the keys follow it too.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, PoisonError};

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

/// The layout the game was seen in for `family`.
fn seen(family: Family) -> Option<Layout> {
    let at = SEEN[family.index()].load(Ordering::Acquire);
    Layout::ALL.get(usize::from(at).checked_sub(1)?).copied()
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

/// Has the keys follow the layout the game is in, told by the game drawing
/// a prompt for the input named by `hash` on the pad's `control`. Called
/// for every pad icon the game draws for one of its inputs: while the keys'
/// layout agrees it costs a lookup.
pub fn drawn(hash: u32, control: Control) {
    let Some((family, layouts)) = hint::drawn(hash, control) else {
        return;
    };
    if followed(bindings::current().settings().layout_of(family), layouts).is_none() {
        return;
    }
    let mut applied = APPLIED.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(layout) = followed(bindings::current().settings().layout_of(family), layouts) else {
        return;
    };
    let place = Layout::ALL
        .iter()
        .position(|known| *known == layout)
        .and_then(|place| u8::try_from(place + 1).ok())
        .unwrap_or(0);
    SEEN[family.index()].store(place, Ordering::Release);
    let controls = applied.clone().unwrap_or_default();
    match Table::build(&with_seen(controls.clone())) {
        Ok(table) => {
            let generation = bindings::publish(table);
            *applied = Some(controls);
            tracing::info!(
                target: "input",
                half = family.words(),
                layout = layout.name(),
                generation,
                "the game's prompts show its controller layout; the keys follow it"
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

#[cfg(test)]
mod tests {
    use super::followed;
    use crate::layout::Layout;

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
