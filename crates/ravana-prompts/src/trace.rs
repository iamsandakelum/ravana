//! What prompts show, in the log. `RAVANA_PROMPT_TRACE=1` logs each
//! prompt icon the game draws or hands a widget while the keyboard and
//! mouse are in use, once for each path, input, icon, situation and
//! picture: the game's own input the prompt names when it names one, the
//! button the game drew, the situation the keys follow, the key shown, and
//! whether that key is the input's action's or the button's. Whatever the
//! switch, the first few prompts the game draws for an action of the world
//! while the keys follow a menu are logged, as that tells of a situation
//! read wrong, and so is the first prompt of each input Ravana does not
//! know, as its keys stand for its buttons and may not do its action.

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

/// The inputs Ravana does not know whose first prompt was logged.
static UNKNOWN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// The prompts that kept the pad's button while the keys were in use,
/// each logged once.
static KEPT: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

/// The most prompts logged as keeping the pad's button.
const KEPT_MOST: usize = 24;

/// The most inputs Ravana does not know logged.
const UNKNOWN_MOST: usize = 64;

/// Logs the first prompt the game draws for an input Ravana does not know,
/// `input`, whatever the switch: the icons it drew, `drawn`, the buttons
/// they show, the pictures shown instead, `shown`, and the situation the
/// keys follow.
pub(crate) fn unknown(path: Path, input: Option<u32>, drawn: &[i32], shown: &[i32]) {
    let Some(hash) = input.filter(|hash| hint::named(*hash).is_none()) else {
        return;
    };
    {
        let mut logged = UNKNOWN.lock().unwrap_or_else(PoisonError::into_inner);
        if logged.contains(&hash) || logged.len() >= UNKNOWN_MOST {
            return;
        }
        logged.push(hash);
    }
    let buttons: Vec<String> = drawn
        .iter()
        .map(|number| {
            icon::controls(*number).map_or_else(
                || format!("icon {number}"),
                |controls| {
                    controls
                        .iter()
                        .map(|control| control.name())
                        .collect::<Vec<_>>()
                        .join("+")
                },
            )
        })
        .collect();
    let keys: Vec<String> = shown.iter().map(|number| key_words(*number)).collect();
    tracing::info!(
        target: "prompts",
        path = ?path,
        input = %input_words(input),
        icons = ?drawn,
        buttons = %buttons.join(", "),
        keys = %keys.join(", "),
        situation = %situation(context::stack_index()),
        "a prompt names an input Ravana does not know; its keys stand for its buttons"
    );
}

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

/// The styles prompts' tokens asked for, each logged once, and the tokens
/// of those naming no input, each logged once.
static STYLES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The most styles and tokens logged.
const STYLES_TOLD: usize = 32;

/// Logs the first prompt token of each style `style`, for the input
/// `input`, its text `token` with it, whatever the switch: which styles ask
/// for a long press is not known yet, nor what a token naming no input
/// asks for, and a run that shows them tells it.
pub(crate) fn style(style: &str, input: Option<u32>, token: &[u8]) {
    let token = String::from_utf8_lossy(token.get(..token.len().min(96)).unwrap_or_default());
    let told = match input {
        Some(_) => style.to_owned(),
        None => format!("{style} {token}"),
    };
    let mut seen = STYLES.lock().unwrap_or_else(PoisonError::into_inner);
    if seen.len() >= STYLES_TOLD || seen.contains(&told) {
        return;
    }
    seen.push(told);
    drop(seen);
    tracing::info!(
        target: "prompts",
        style,
        input = %input_words(input),
        %token,
        "a prompt's token names its style"
    );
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

/// Logs, once each and whatever the switch, a prompt drawn by `path` for
/// the input `input` that keeps the pad's icon `number` while the keyboard
/// and mouse are in use: no key is bound to its button where the keys are.
fn kept(path: Path, input: Option<u32>, number: i32) {
    if ravana_input::device::current() != ravana_input::device::Device::Keyboard {
        return;
    }
    let stack = context::stack_index();
    let seen: Seen = (path, input, number, stack, number);
    let mut logged = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if logged.len() >= KEPT_MOST || logged.contains(&seen) {
        return;
    }
    logged.push(seen);
    drop(logged);
    tracing::info!(
        target: "prompts",
        path = ?path,
        input = %input_words(input),
        icon = number,
        situation = %situation(stack),
        "a prompt keeps the pad's button while the keys are in use"
    );
}

/// Whether `layer` is a situation of the world rather than a menu.
const fn of_the_world(layer: Layer) -> bool {
    matches!(layer.kind(), Kind::Base)
}

/// Logs the prompt icon `number` of `path` shown as a picture of keys, for
/// the input `input` when the game named one, shown as `shown`: always
/// when the switch asks and it was not logged before, and the first few
/// times an action of the world is shown while the keys follow a menu.
pub(crate) fn prompt(path: Path, input: Option<u32>, number: i32, shown: Shown) {
    if icon::controls(number).is_none() {
        return;
    }
    if shown.how == How::Game {
        kept(path, input, number);
        return;
    }
    if shown.how == How::PlayStation {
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
        How::Button | How::Game | How::PlayStation => String::from("the button"),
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
