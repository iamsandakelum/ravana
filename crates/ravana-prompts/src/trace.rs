//! What prompts show, in the log. `RAVANA_PROMPT_TRACE=1` logs each
//! prompt icon the game draws or hands a widget while the keyboard and
//! mouse are in use, once for each path, input, icon, situation and
//! picture: the game's own input the prompt names when it names one, the
//! button the game drew, the situation the keys follow, the key shown, and
//! whether that key is the input's action's or the button's. Whatever the
//! switch, the first few prompts the game draws for an action of the world
//! while the keys follow a menu are logged, as that tells of a situation
//! read wrong.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_input::context;
use ravana_input::hint;
use ravana_input::icon;
use ravana_input::layer::{Kind, Layer, Stack};

use crate::remap::{How, Shown};

/// How a prompt's icon reached Ravana.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Path {
    /// Drawn from a prompt's text.
    Text,
    /// Handed to a widget.
    Widget,
}

/// One prompt logged: its path, input, icon, situation and picture.
type Seen = (Path, Option<u32>, i32, usize, i32);

/// The most prompts remembered as logged.
const REMEMBERED: usize = 512;

/// The most prompts of the world logged while the keys follow a menu,
/// without the switch.
const ODD_MOST: u32 = 3;

/// Prompts of the world logged while the keys follow a menu.
static ODD: AtomicU32 = AtomicU32::new(0);

/// The prompts logged so far.
static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

/// Whether `RAVANA_PROMPT_TRACE=1` asks for every prompt.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_PROMPT_TRACE").is_some_and(|value| value == "1"))
}

/// The situation the stack of index `index` is in, in words: its base and
/// any overlay.
fn situation(index: usize) -> String {
    let stack = Stack::all().get(index).copied();
    match stack {
        Some(Stack::Base(base, Some(overlay))) => {
            format!("{} with the {}", base.words(), overlay.words())
        }
        Some(stack) => stack.base().words().to_owned(),
        None => String::from("unknown"),
    }
}

/// The key a picture shows, by its catalogue number, in words.
fn key_words(number: i32) -> String {
    crate::remap::keys_of(number).unwrap_or_else(|| format!("picture {number}"))
}

/// The game's input of `hash`, in words: its name when prompts know it.
fn input_words(hash: Option<u32>) -> String {
    match hash {
        Some(hash) => {
            hint::named(hash).map_or_else(|| format!("{hash:#010x}"), |input| input.name.to_owned())
        }
        None => String::from("none"),
    }
}

/// Whether `layer` is a situation of the world rather than a menu.
const fn of_the_world(layer: Layer) -> bool {
    matches!(layer.kind(), Kind::Base)
}

/// Logs the prompt icon `number` of `path`, for the input `input` when
/// the game named one, shown as `shown`: always when the switch asks and
/// it was not logged before, and the first few times an action of the
/// world is shown while the keys follow a menu.
pub(crate) fn prompt(path: Path, input: Option<u32>, number: i32, shown: Shown) {
    if shown.how == How::Game || icon::controls(number).is_none() {
        return;
    }
    let stack = context::stack_index();
    let odd = match (shown.how, context::current().0.stack) {
        (How::Input(layer), Stack::Exclusive(menu @ (Layer::Menu | Layer::Map)))
            if of_the_world(layer) =>
        {
            Some((layer, menu))
        }
        _ => None,
    };
    if let Some((layer, menu)) = odd
        && ODD.fetch_add(1, Ordering::Relaxed) < ODD_MOST
    {
        tracing::info!(
            target: "prompts",
            input = %input_words(input),
            action = layer.words(),
            keys = menu.words(),
            "a prompt of the world is drawn while the keys follow a menu"
        );
    }
    if !on() {
        return;
    }
    let seen: Seen = (path, input, number, stack, shown.number);
    {
        let mut logged = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        if logged.contains(&seen) {
            return;
        }
        if logged.len() >= REMEMBERED {
            logged.remove(0);
        }
        logged.push(seen);
    }
    let from = match shown.how {
        How::Input(layer) => format!("the input's action, {}", layer.words()),
        How::Button | How::Game => String::from("the button"),
    };
    let drawn = icon::controls(number).map_or_else(String::new, |controls| {
        controls
            .iter()
            .map(|control| control.name())
            .collect::<Vec<_>>()
            .join("+")
    });
    tracing::info!(
        target: "prompts",
        path = ?path,
        input = %input_words(input),
        icon = number,
        control = %drawn,
        situation = %situation(stack),
        key = %key_words(shown.number),
        from = %from,
        "a prompt shows a key"
    );
}
