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
//!
//! The game's settings also change while it runs (`RAVANA_LIVE_SETTINGS`,
//! on unless 0): [`change`] keeps the new value among Ravana's and queues
//! it, and code put at the start of the manager's check, which the game
//! asks every frame on the thread that runs the manager's update, hands
//! what is queued to the manager's own set in a copy of its current block,
//! as the game's menu pages do, unless a block of the game's own waits.
//! The update then commits it through the apply in the same frame; a
//! setting the game makes its renderer again for waits instead for the
//! frame reset the game asks for itself, and is committed there. Nothing
//! of the manager is called from any other thread.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule, Text};
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{BLOCK_SIZE, Choice, GameSetting, LiveChanges, SettingsManager, Takes};

/// `RAVANA_GAME_SETTINGS`: the game's settings to write, `key=value` pairs
/// apart by commas.
static GAME_SETTINGS: Text = Text::new("RAVANA_GAME_SETTINGS");

/// Whether the game's settings change while it runs:
/// `RAVANA_LIVE_SETTINGS`, on unless 0.
static LIVE_SETTINGS: Flag = Flag::new("RAVANA_LIVE_SETTINGS", Rule::OnUnlessZero);

/// Whether the game's own async compute is set off, unless
/// `RAVANA_GAME_SETTINGS` names it, while Ravana's second queue is off:
/// `RAVANA_GAME_ASYNC_OFF`, on unless 0.
static GAME_ASYNC_OFF: Flag = Flag::new("RAVANA_GAME_ASYNC_OFF", Rule::OnUnlessZero);

/// Ravana's second queue for the game's compute, as the graphics layer
/// reads it: `RAVANA_ASYNC_COMPUTE`, off unless 1.
static SECOND_QUEUE: Flag = Flag::new("RAVANA_ASYNC_COMPUTE", Rule::OnlyIfOne);

/// Code that writes into a block the game is about to apply.
pub(crate) type Writer = fn(&mut [u8]);

/// The writers after the game's settings, in the order they asked.
static WRITERS: Mutex<Vec<Writer>> = Mutex::new(Vec::new());

/// Settings to write, each with its choice.
pub(crate) type Picked = Vec<(GameSetting, Choice)>;

/// The settings the build offers, set before the apply is taken over.
static OFFERED: OnceLock<&'static [GameSetting]> = OnceLock::new();

/// The game's settings Ravana writes, each with its choice: those
/// `RAVANA_GAME_SETTINGS` names, as changed since.
static CHOSEN: Mutex<Picked> = Mutex::new(Vec::new());

/// The bits the game's first block held for each offered setting, in
/// their order, before any of Ravana's.
static OWN: OnceLock<Vec<u32>> = OnceLock::new();

/// Changes waiting to be handed to the manager: each setting with the bits
/// it takes.
static QUEUED: Mutex<Vec<(GameSetting, u32)>> = Mutex::new(Vec::new());

/// Whether [`QUEUED`] holds any, asked first at every check.
static WAITING: AtomicBool = AtomicBool::new(false);

/// Checks that held the queued changes back, a block of the game's own
/// waiting, since they were last handed over.
static HELD: AtomicU64 = AtomicU64::new(0);

/// How the manager takes a change, once its check is taken over.
static LIVE: OnceLock<Live> = OnceLock::new();

/// The settings manager the apply last ran on.
static MANAGER: AtomicUsize = AtomicUsize::new(0);

/// The settings manager's apply as it was.
static APPLY: AtomicUsize = AtomicUsize::new(0);

/// The settings manager's check as it was.
static CHECK: AtomicUsize = AtomicUsize::new(0);

/// Whether the first block's settings were logged.
static TOLD: AtomicBool = AtomicBool::new(false);

/// How the manager takes a change while the game runs, placed in the image.
#[derive(Debug, Clone, Copy)]
struct Live {
    /// The current block's offset in the manager.
    current: usize,
    /// The flags' offsets and the set's slot.
    changes: LiveChanges,
    /// The build's set, as an address.
    set: usize,
}

/// What came of changes handed to the manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handed {
    /// A block of the game's own waited: the changes stay queued.
    Held,
    /// The manager could not be read, or its set is not the build's: the
    /// changes are dropped.
    Refused,
    /// Given to the set; whether it took a change.
    Given(bool),
}

/// `mutex` locked, as a poisoned one stands.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Has `writer` write into every block the game applies, after the game's
/// settings; called before [`install`].
pub(crate) fn write_also(writer: Writer) {
    lock(&WRITERS).push(writer);
}

/// The settings of `offered` that `text` names with their choices, as the
/// game's settings check each pair, a key named twice taking its last
/// value, and each pair refused, with why.
pub(crate) fn chosen(text: &str, offered: &[GameSetting]) -> (Picked, Vec<String>) {
    let mut chosen: Picked = Vec::new();
    let mut refused = Vec::new();
    for pair in text
        .split(',')
        .map(str::trim)
        .filter(|pair| !pair.is_empty())
    {
        let Some((key, value)) = pair.split_once('=') else {
            refused.push(format!("`{pair}` is not key=value"));
            continue;
        };
        match ravana_title::hooks::checked(offered, key, value) {
            Ok((setting, choice)) => {
                chosen.retain(|(earlier, _)| earlier.key != setting.key);
                chosen.push((setting, choice));
            }
            Err(why) => refused.push(why),
        }
    }
    (chosen, refused)
}

/// Adds the game's own async compute set off to `picked` when `wanted` and
/// `picked` does not name it already: the game then records its compute
/// beside its drawing instead of in lists of its own that wait on each
/// other, which one host queue runs one after another anyway.
pub(crate) fn with_async_off(picked: &mut Picked, offered: &[GameSetting], wanted: bool) {
    if !wanted
        || picked
            .iter()
            .any(|(setting, _)| setting.key == "async_compute")
    {
        return;
    }
    if let Ok(pair) = ravana_title::hooks::checked(offered, "async_compute", "off") {
        picked.push(pair);
    }
}

/// The bits `block` holds for `setting`; 0 where the block is too short.
pub(crate) fn bits(block: &[u8], setting: &GameSetting) -> u32 {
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

/// Writes `value` into `block` for `setting`, in its width.
pub(crate) fn put_bits(block: &mut [u8], setting: &GameSetting, value: u32) {
    let width = setting.storage.width();
    if let Some(to) = block.get_mut(setting.at..setting.at + width) {
        to.copy_from_slice(&value.to_le_bytes()[..width]);
    }
}

/// Writes each of `chosen` into `block`: what each held before, as its
/// text, beside what it holds now.
pub(crate) fn put(block: &mut [u8], chosen: &[(GameSetting, Choice)]) -> Vec<String> {
    chosen
        .iter()
        .map(|(setting, choice)| {
            let was = setting.text(bits(block, setting));
            put_bits(block, setting, choice.bits);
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
/// writer's; the first time, the bits of every offered setting are kept as
/// the game's own and logged as the game holds them, then what went in.
fn write(block: &mut [u8]) {
    if let Some(offered) = OFFERED.get() {
        let first = !TOLD.swap(true, Ordering::Relaxed);
        if first {
            let _ = OWN.set(offered.iter().map(|setting| bits(block, setting)).collect());
            tracing::info!(target: "d3d12", settings = %held(block, offered).join(", "), "the game's own settings in its first block, before any of Ravana's");
        }
        let chosen = lock(&CHOSEN).clone();
        if !chosen.is_empty() {
            let put = put(block, &chosen);
            if first {
                tracing::info!(target: "d3d12", settings = %put.join(", "), "the game's first settings block carries Ravana's settings (RAVANA_GAME_SETTINGS)");
            }
        }
    }
    let writers = lock(&WRITERS).clone();
    for writer in writers {
        writer(block);
    }
}

/// In the place of the settings manager's `apply(manager, block, flag)`:
/// the manager kept, Ravana's values written into the block the game is
/// about to make current, then the function as it was.
///
/// # Safety
///
/// `block` is the game's settings block of [`BLOCK_SIZE`] bytes, writable
/// and read whole by the function on this thread.
unsafe extern "system" fn apply(manager: usize, block: usize, flag: u32) -> u64 {
    MANAGER.store(manager, Ordering::Release);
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

/// Whether the game's settings take Ravana's changes while it runs.
pub(crate) fn live() -> bool {
    LIVE.get().is_some()
}

/// Changes the game's setting `key` to the choice `value` names, or with
/// none back to the game's own value, while the game runs: kept among
/// Ravana's and queued for the manager's next check. When it takes effect:
/// at once, or at the frame reset the game asks for; refused, with why,
/// for a key or value the setting does not take, or where the game takes
/// no change while it runs, when it waits for the next start.
pub(crate) fn change(key: &str, value: Option<&str>) -> Result<Takes, String> {
    let (Some(offered), true) = (OFFERED.get().copied(), live()) else {
        return Err(String::from(
            "the game's settings take no change while it runs: it waits for the next start",
        ));
    };
    let (setting, choice, value) = changed(offered, OWN.get().map(Vec::as_slice), key, value)?;
    {
        let mut chosen = lock(&CHOSEN);
        chosen.retain(|(known, _)| known.key != setting.key);
        chosen.extend(choice.map(|choice| (setting, choice)));
    }
    let mut queued = lock(&QUEUED);
    queued.retain(|(known, _)| known.key != setting.key);
    queued.push((setting, value));
    WAITING.store(true, Ordering::Release);
    Ok(setting.takes)
}

/// Queues `bits` for `setting` for the manager's next check, as a change
/// of Ravana's own made while the game runs, beside those of the menu.
pub(crate) fn queue(setting: GameSetting, bits: u32) {
    let mut queued = lock(&QUEUED);
    queued.retain(|(known, _)| known.key != setting.key);
    queued.push((setting, bits));
    WAITING.store(true, Ordering::Release);
}

/// The setting of `offered` that `key` names, any case, the choice `value`
/// names among its values, or none for the game's own value, and the bits
/// the setting takes: the choice's, or the game's own as `own` holds them
/// for each offered setting in order.
fn changed(
    offered: &[GameSetting],
    own: Option<&[u32]>,
    key: &str,
    value: Option<&str>,
) -> Result<(GameSetting, Option<Choice>, u32), String> {
    if let Some(value) = value {
        let (setting, choice) = ravana_title::hooks::checked(offered, key, value)?;
        return Ok((setting, Some(choice), choice.bits));
    }
    let key = key.trim();
    let index = offered
        .iter()
        .position(|setting| setting.key.eq_ignore_ascii_case(key))
        .ok_or_else(|| format!("`{key}` is none of the game's settings"))?;
    let own = own.and_then(|own| own.get(index)).copied().ok_or_else(|| {
        String::from("the game's own values are not known before its first settings block")
    })?;
    Ok((offered[index], None, own))
}

/// In the place of the settings manager's check `needs_update(manager)`,
/// which the game asks every frame on the thread that runs the manager's
/// update, before the update may run: motion blur's strength queued anew
/// where the frames frame generation shows changed (`crate::blur`), the
/// changes queued handed to the manager the apply ran on, then the
/// function as it was, which then finds the pending block for the update
/// to commit in the same frame.
///
/// # Safety
///
/// `manager` is the game's settings manager, at the start of its check.
unsafe extern "system" fn checking(manager: usize) -> u64 {
    crate::blur::check();
    if WAITING.load(Ordering::Acquire)
        && manager != 0
        && manager == MANAGER.load(Ordering::Acquire)
        && let Some(live) = LIVE.get()
    {
        give(manager, live);
    }
    let original = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> u64>(
            CHECK.load(Ordering::Acquire),
        )
    };
    unsafe { original(manager) }
}

/// Hands the changes queued to the manager at `manager` as `live` says,
/// those handed over leaving the queue and the log told what came of them.
fn give(manager: usize, live: &Live) {
    let queued = lock(&QUEUED).clone();
    let handed = hand_over(manager, live, &queued);
    if handed == Handed::Held {
        HELD.fetch_add(1, Ordering::Relaxed);
        return;
    }
    {
        let mut waiting = lock(&QUEUED);
        waiting.retain(|left| {
            !queued
                .iter()
                .any(|gone| gone.0.key == left.0.key && gone.1 == left.1)
        });
        WAITING.store(!waiting.is_empty(), Ordering::Release);
    }
    let held = HELD.swap(0, Ordering::Relaxed);
    let changes = queued
        .iter()
        .map(|(setting, value)| format!("{}={}", setting.key, setting.text(*value)))
        .collect::<Vec<_>>()
        .join(", ");
    match handed {
        Handed::Given(took) => {
            tracing::info!(target: "d3d12", changes = %changes, took, held, "the game's settings manager was handed Ravana's changes, as its own menu hands them; took=false: its block held them already");
        }
        Handed::Refused | Handed::Held => {
            tracing::warn!(target: "d3d12", changes = %changes, "the game's settings manager could not be read or its set is not the known build's; these changes wait for the next start");
        }
    }
}

/// Hands `queued` to the manager at `manager` as `live` says: unless its
/// pending or restart flag is up, a copy of its current block with each
/// change written in goes to its set, when its vtable leads where the
/// build's set lies.
fn hand_over(manager: usize, live: &Live, queued: &[(GameSetting, u32)]) -> Handed {
    let (Some(pending), Some(restart)) = (
        byte(manager + live.changes.pending_flag),
        byte(manager + live.changes.restart_flag),
    ) else {
        return Handed::Refused;
    };
    if pending != 0 || restart != 0 {
        return Handed::Held;
    }
    let Some(set) = set_of(manager, live) else {
        return Handed::Refused;
    };
    let mut copy = vec![0_u128; BLOCK_SIZE.div_ceil(16)];
    let block =
        unsafe { std::slice::from_raw_parts_mut(copy.as_mut_ptr().cast::<u8>(), BLOCK_SIZE) };
    if !ravana_sys::safe::read(manager + live.current, block) {
        return Handed::Refused;
    }
    for (setting, value) in queued {
        put_bits(block, setting, *value);
    }
    let set =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(usize, usize) -> u8>(set) };
    let took = unsafe { set(manager, block.as_ptr().addr()) };
    Handed::Given(took & 1 != 0)
}

/// The byte at `at`; none where it cannot be read.
fn byte(at: usize) -> Option<u8> {
    let mut byte = [0_u8];
    ravana_sys::safe::read(at, &mut byte).then_some(byte[0])
}

/// The eight bytes at `at` as an address; none where they cannot be read.
fn word(at: usize) -> Option<usize> {
    let mut bytes = [0_u8; 8];
    ravana_sys::safe::read(at, &mut bytes).then(|| usize::from_le_bytes(bytes))
}

/// Where code at `at` leads: through a jump of the form `E9 rel32` to its
/// target, else `at` itself.
fn through_jump(at: usize) -> usize {
    let mut bytes = [0_u8; 5];
    if !ravana_sys::safe::read(at, &mut bytes) || bytes[0] != 0xE9 {
        return at;
    }
    let step = i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    (at + 5).wrapping_add_signed(isize::try_from(step).unwrap_or(0))
}

/// The set the vtable of the manager at `manager` holds, when it leads
/// where the build's set lies.
fn set_of(manager: usize, live: &Live) -> Option<usize> {
    let slot = word(word(manager)? + live.changes.slot)?;
    (through_jump(slot) == through_jump(live.set)).then_some(slot)
}

/// Takes over the settings manager's apply in the image at `base`, whose
/// executable hashes to `build`, when the game's settings are asked for,
/// another module writes into its blocks or they change while the game
/// runs, the manager's functions checked first; with changes while it
/// runs, its check too, where the build's code for them is as known. Left
/// as it was, and logged, when the build is unknown or a start differs.
/// Called after every writer has asked, before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let asked = GAME_SETTINGS.get().filter(|text| !text.trim().is_empty());
    let writers = lock(&WRITERS).len();
    let changing = LIVE_SETTINGS.on();
    let async_off = GAME_ASYNC_OFF.on() && !SECOND_QUEUE.on();
    if asked.is_none() && writers == 0 && !changing && !async_off {
        return;
    }
    let Some(settings) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.settings)
    else {
        tracing::info!(target: "d3d12", "this build is unknown to Ravana; RAVANA_GAME_SETTINGS is not written");
        return;
    };
    let (mut picked, refused) =
        asked.map_or_else(Default::default, |text| chosen(text, settings.offered));
    let before = picked.len();
    with_async_off(&mut picked, settings.offered, async_off);
    if picked.len() > before {
        tracing::info!(target: "d3d12", "the game's own async compute is set off: its compute goes in line with its drawing on the one host queue (RAVANA_GAME_ASYNC_OFF)");
    }
    for why in &refused {
        tracing::warn!(target: "d3d12", why = %why, "RAVANA_GAME_SETTINGS names what the game's settings do not take; it is left out");
    }
    if picked.is_empty() && writers == 0 && !changing {
        return;
    }
    if let Some(offset) = settings.verify(base, patch::holds) {
        tracing::warn!(target: "d3d12", function = format_args!("{offset:#x}"), "a function of the game's settings manager differs from the known build's; its settings stay its own");
        return;
    }
    let count = picked.len();
    let _ = OFFERED.set(settings.offered);
    *lock(&CHOSEN) = picked;
    let site = settings.apply;
    let hook = apply as *const () as usize;
    if let Err(error) =
        unsafe { detour::detour(base + site.offset, site.start, site.moved, hook, &APPLY) }
    {
        tracing::warn!(target: "d3d12", %error, "the game's settings apply could not be taken over; its settings stay its own");
        return;
    }
    tracing::info!(target: "d3d12", settings = count, writers, "the game's settings apply is taken over: Ravana's values go into every block it applies");
    if changing {
        install_live(base, &settings);
    }
}

/// Takes over the settings manager's check in the image at `base`, so
/// changes reach the game while it runs, when the build's set and its code
/// for the pending block and flags are as known; logged either way.
fn install_live(base: usize, settings: &SettingsManager) {
    let changes = settings.live;
    if let Some(offset) = changes.verify(base, patch::holds) {
        tracing::warn!(target: "d3d12", code = format_args!("{offset:#x}"), "the game's settings manager differs from the known build's where it takes a change; changes wait for the next start");
        return;
    }
    let site = settings.needs_update;
    let hook = checking as *const () as usize;
    match unsafe { detour::detour(base + site.offset, site.start, site.moved, hook, &CHECK) } {
        Ok(()) => {
            let _ = LIVE.set(Live {
                current: settings.current,
                changes,
                set: base + changes.set.offset,
            });
            tracing::info!(target: "d3d12", "the game's settings take Ravana's changes while it runs, through its settings manager's own set (RAVANA_LIVE_SETTINGS)");
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the game's settings check could not be taken over; changes wait for the next start");
        }
    }
}

pub(crate) mod start;

#[cfg(test)]
mod tests;
