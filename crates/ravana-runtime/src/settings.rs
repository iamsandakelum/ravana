//! The game's settings block, written as the game applies it: every block
//! of graphics settings reaches the game through its settings manager's
//! apply, and code put at that function's start writes Ravana's values into
//! the block before the game copies and applies it, so whatever reads a
//! setting reads Ravana's. Two writers share the place, in this order: the
//! game's own settings `RAVANA_GAME_SETTINGS` names, as `key=value` pairs
//! apart by commas, each value one of the setting's choices, which the
//! launcher gives from `ravana.toml`'s `[game]` unless the variable is set,
//! and ray tracing off (`crate::rays`). Unset, no setting is written. At the
//! first apply every setting Ravana offers is logged as the game holds it,
//! then the values put in beside the game's own.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_core::switches::Text;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{BLOCK_SIZE, Choice, GameSetting};

/// `RAVANA_GAME_SETTINGS`: the game's settings to write, `key=value` pairs
/// apart by commas.
static GAME_SETTINGS: Text = Text::new("RAVANA_GAME_SETTINGS");

/// Code that writes into a block the game is about to apply.
pub(crate) type Writer = fn(&mut [u8]);

/// The writers after the game's settings, in the order they asked.
static WRITERS: Mutex<Vec<Writer>> = Mutex::new(Vec::new());

/// Settings to write, each with its choice.
pub(crate) type Picked = Vec<(GameSetting, Choice)>;

/// The settings the build offers, and those of them to write, set before
/// the apply is taken over.
static CHOSEN: OnceLock<(&'static [GameSetting], Picked)> = OnceLock::new();

/// The settings manager's apply as it was.
static APPLY: AtomicUsize = AtomicUsize::new(0);

/// Whether the first block's settings were logged.
static TOLD: AtomicBool = AtomicBool::new(false);

/// Has `writer` write into every block the game applies, after the game's
/// settings; called before [`install`].
pub(crate) fn write_also(writer: Writer) {
    WRITERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(writer);
}

/// The settings of `offered` that `text` names with their choices, a key
/// named twice taking its last value, and each pair refused, with why.
pub(crate) fn chosen(text: &str, offered: &[GameSetting]) -> (Picked, Vec<String>) {
    let mut chosen: Picked = Vec::new();
    let mut refused = Vec::new();
    for pair in text
        .split(',')
        .map(str::trim)
        .filter(|pair| !pair.is_empty())
    {
        let Some((key, value)) = pair.split_once('=') else {
            refused.push(format!("{pair}: not key=value"));
            continue;
        };
        let key = key.trim();
        let Some(setting) = offered
            .iter()
            .find(|setting| setting.key.eq_ignore_ascii_case(key))
        else {
            refused.push(format!("{key}: no such setting"));
            continue;
        };
        let Some(choice) = setting.choice(value) else {
            let choices: Vec<&str> = setting.choices.iter().map(|choice| choice.text).collect();
            refused.push(format!(
                "{key}={}: not one of {}",
                value.trim(),
                choices.join(", ")
            ));
            continue;
        };
        chosen.retain(|(earlier, _)| earlier.key != setting.key);
        chosen.push((*setting, choice));
    }
    (chosen, refused)
}

/// The bits `block` holds for `setting`; 0 where the block is too short.
fn bits(block: &[u8], setting: &GameSetting) -> u32 {
    let width = setting.storage.width();
    let mut word = [0_u8; 4];
    if let (Some(from), Some(to)) = (
        block.get(setting.at..setting.at + width),
        word.get_mut(..width),
    ) {
        to.copy_from_slice(from);
    }
    u32::from_le_bytes(word)
}

/// Writes each of `chosen` into `block`: what each held before, as its
/// text, beside what it holds now.
pub(crate) fn put(block: &mut [u8], chosen: &[(GameSetting, Choice)]) -> Vec<String> {
    chosen
        .iter()
        .map(|(setting, choice)| {
            let was = setting.text(bits(block, setting));
            let width = setting.storage.width();
            if let Some(to) = block.get_mut(setting.at..setting.at + width) {
                to.copy_from_slice(&choice.bits.to_le_bytes()[..width]);
            }
            format!("{} {} (the game's {was})", setting.key, choice.text)
        })
        .collect()
}

/// Every one of `offered` as `block` holds it, `key=text`, with the value
/// the game gives it on its own as a Series X beside where that is known
/// and differs.
pub(crate) fn held(block: &[u8], offered: &[GameSetting]) -> Vec<String> {
    offered
        .iter()
        .map(|setting| {
            let text = setting.text(bits(block, setting));
            match setting.default_choice() {
                Some(series_x) if series_x.text != text => {
                    format!("{}={text} (Series X {})", setting.key, series_x.text)
                }
                _ => format!("{}={text}", setting.key),
            }
        })
        .collect()
}

/// Writes into `block` the game's settings chosen, then every other
/// writer's; the first time, every offered setting as the game holds it is
/// logged first, then what went in.
fn write(block: &mut [u8]) {
    if let Some((offered, chosen)) = CHOSEN.get() {
        let first = !TOLD.swap(true, Ordering::Relaxed);
        if first {
            tracing::info!(target: "d3d12", settings = %held(block, offered).join(", "), "the game's own settings in its first block, before any of Ravana's");
        }
        if !chosen.is_empty() {
            let put = put(block, chosen);
            if first {
                tracing::info!(target: "d3d12", settings = %put.join(", "), "the game's first settings block carries Ravana's settings (RAVANA_GAME_SETTINGS)");
            }
        }
    }
    let writers = WRITERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    for writer in writers {
        writer(block);
    }
}

/// In the place of the settings manager's `apply(manager, block, flag)`:
/// Ravana's values written into the block the game is about to make
/// current, then the function as it was.
///
/// # Safety
///
/// `block` is the game's settings block of [`BLOCK_SIZE`] bytes, writable
/// and read whole by the function on this thread.
unsafe extern "system" fn apply(manager: usize, block: usize, flag: u32) -> u64 {
    if block != 0 {
        let bytes = std::ptr::with_exposed_provenance_mut::<u8>(block);
        write(unsafe { std::slice::from_raw_parts_mut(bytes, BLOCK_SIZE) });
    }
    let original = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize, usize, u32) -> u64>(
            APPLY.load(Ordering::Acquire),
        )
    };
    unsafe { original(manager, block, flag) }
}

/// Takes over the settings manager's apply in the image at `base`, whose
/// executable hashes to `build`, when the game's settings are asked for or
/// another module writes into its blocks, the manager's functions checked
/// first; left as it was, and logged, when the build is unknown or a start
/// differs. Called after every writer has asked, before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let asked = GAME_SETTINGS.get().filter(|text| !text.trim().is_empty());
    let writers = WRITERS.lock().unwrap_or_else(PoisonError::into_inner).len();
    if asked.is_none() && writers == 0 {
        return;
    }
    let Some(settings) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.settings)
    else {
        tracing::info!(target: "d3d12", "this build is unknown to Ravana; RAVANA_GAME_SETTINGS is not written");
        return;
    };
    let (picked, refused) =
        asked.map_or_else(Default::default, |text| chosen(text, settings.offered));
    for why in &refused {
        tracing::warn!(target: "d3d12", why = %why, "RAVANA_GAME_SETTINGS names what the game's settings do not take; it is left out");
    }
    if picked.is_empty() && writers == 0 {
        return;
    }
    if let Some(offset) = settings.verify(base, patch::holds) {
        tracing::warn!(target: "d3d12", function = format_args!("{offset:#x}"), "a function of the game's settings manager differs from the known build's; its settings stay its own");
        return;
    }
    let count = picked.len();
    let _ = CHOSEN.set((settings.offered, picked));
    let site = settings.apply;
    let hook = apply as *const () as usize;
    match unsafe { detour::detour(base + site.offset, site.start, site.moved, hook, &APPLY) } {
        Ok(()) => {
            tracing::info!(target: "d3d12", settings = count, writers, "the game's settings apply is taken over: Ravana's values go into every block it applies");
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the game's settings apply could not be taken over; its settings stay its own");
        }
    }
}

#[cfg(test)]
mod tests;
