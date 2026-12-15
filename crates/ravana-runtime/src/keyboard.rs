//! The game's own keyboard device beside the pad, on the game's side, for
//! the wheel switching weapons on foot (`RAVANA_WHEEL_WEAPONS`) and the
//! right button aiming from a vehicle (`RAVANA_VEHICLE_AIM`). Ravana's code
//! before the game's input update has the control system read the device,
//! keeps the mappings Ravana gives the game's inputs on it, and feeds its
//! sources what the keys hold, through the system's own functions. The
//! update's start and every function called are checked first; on a build
//! Ravana does not know, or one whose control system differs, nothing is
//! changed. As the process ends every change is put back where the game
//! has not changed it since, with guarded writes and no call into the
//! game.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_input::game::Engine;
use ravana_input::native;
use ravana_sys::patch::{self, detour};
use ravana_sys::probe;
use ravana_title::hooks::{
    FOUND_GROUPS, FOUND_PLACE, KeyboardSites, RECORD_OUT, SUBSCRIPTION_DEVICE, SUBSCRIPTION_SIZE,
    SUBSCRIPTIONS,
};

/// The image's base, once the update is hooked.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// The control system's sites of the build.
static SITES: OnceLock<KeyboardSites> = OnceLock::new();

/// The table of sources, as an offset from the base.
static SOURCES: AtomicUsize = AtomicUsize::new(0);

/// The input update as it was.
static UPDATE: AtomicUsize = AtomicUsize::new(0);

/// A call of the game's of up to four registers, returning a register.
type Call4 = extern "system" fn(u64, u64, u64, u64) -> u64;

/// `set_source(device, state, source, flags, value)`.
type SetSource = extern "system" fn(u64, *mut f32, u32, *const u32, f32);

/// What the record function writes, on 16 bytes.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy)]
struct Found([u8; RECORD_OUT]);

/// `at` as a register.
fn register(at: usize) -> u64 {
    u64::try_from(at).unwrap_or(0)
}

/// Calls the game's function at `at` with `arguments`; what it returns in
/// its register.
///
/// # Safety
///
/// `at` is the input update as it was, or a function of the control
/// system of the build the sites are for, checked byte for byte when the
/// update was hooked, that takes no more than the four registers given,
/// each what it expects there.
unsafe fn call(at: usize, arguments: [u64; 4]) -> u64 {
    let function = unsafe { std::mem::transmute::<usize, Call4>(at) };
    let [first, second, third, fourth] = arguments;
    function(first, second, third, fourth)
}

/// Feeds `value` to `source` of the device at `device`, with `flags`,
/// through the function at `at`, `state` holding the source's value
/// before.
///
/// # Safety
///
/// `at` is the control system's source setter of the build the sites are
/// for, checked byte for byte when the update was hooked, and `device` its
/// keyboard device.
unsafe fn set_source(
    at: usize,
    device: usize,
    state: &mut f32,
    (source, flags, value): (u32, u32, f32),
) {
    let function = unsafe { std::mem::transmute::<usize, SetSource>(at) };
    function(register(device), state, source, &raw const flags, value);
}

/// The game's control system at `base`, through its build's sites.
#[derive(Debug, Clone, Copy)]
struct Game {
    /// The image's base.
    base: usize,
    /// The control system's sites.
    sites: &'static KeyboardSites,
    /// The table of sources, as an offset from the base.
    sources: usize,
}

impl Engine for Game {
    /// From the game's heap, on 8 bytes.
    fn allocate(&self, size: usize) -> usize {
        let at = self.base + self.sites.calls.allocate.offset;
        let address = unsafe { call(at, [8, register(size), 0, 0]) };
        usize::try_from(address).unwrap_or(0)
    }

    /// Through the table's own lookup, which makes a missing record.
    fn find(&self, source: u32) -> Option<(usize, u32)> {
        let mut found = Found([0; RECORD_OUT]);
        let at = self.base + self.sites.calls.record.offset;
        let table = register(self.base + self.sources);
        let out = register((&raw mut found.0).addr());
        let key = register((&raw const source).addr());
        let _ = unsafe { call(at, [table, out, key, 0]) };
        let groups = found.0.get(FOUND_GROUPS..FOUND_GROUPS + 8)?;
        let place = found.0.get(FOUND_PLACE..FOUND_PLACE + 4)?;
        let groups = u64::from_le_bytes(groups.try_into().ok()?);
        let place = u32::from_le_bytes(place.try_into().ok()?);
        let fits = groups >= 0x1_0000 && groups >> 47 == 0;
        fits.then(|| usize::try_from(groups).ok().map(|groups| (groups, place)))
            .flatten()
    }

    /// Through the system's own list append.
    fn append(&self, record: usize, list: usize, mapping: usize) {
        let at = self.base + self.sites.calls.append.offset;
        let arguments = [register(record), register(list), register(mapping), 0];
        let _ = unsafe { call(at, arguments) };
    }

    /// Through the system's own maker of plain mappings.
    fn make(&self, context: usize, sources: usize, id: [u8; 4]) -> usize {
        let at = self.base + self.sites.calls.make.offset;
        let named = register((&raw const id).addr());
        let made = unsafe { call(at, [register(context), register(sources), named, 0]) };
        usize::try_from(made).unwrap_or(0)
    }

    /// Through the system's own setter.
    fn set_live(&self, mapping: usize, live: bool) {
        let at = self.base + self.sites.calls.set_live.offset;
        let _ = unsafe { call(at, [register(mapping), u64::from(live), 0, 0]) };
    }

    /// Through the system's own source setter, on its keyboard device.
    fn feed(&self, state: &mut f32, source: u32, flags: u32, value: f32) {
        let at = self.base + self.sites.calls.set_source.offset;
        let device = self.base + self.sites.keyboard;
        unsafe { set_source(at, device, state, (source, flags, value)) };
    }

    /// Through the system's own subscriber, the keyboard device's number 0.
    fn subscribe(&self) {
        let at = self.base + self.sites.calls.subscribe.offset;
        let _ = unsafe { call(at, [0, 0, 0, 0]) };
    }

    /// Read from the subscriptions' table.
    fn subscribed(&self) -> Option<[u8; 8]> {
        let mut devices = [0_u8; SUBSCRIPTIONS];
        for (number, device) in devices.iter_mut().enumerate() {
            let at = self.base + self.sites.subscriptions + number * SUBSCRIPTION_SIZE;
            *device = probe::read_u8(at + SUBSCRIPTION_DEVICE)?;
        }
        Some(devices)
    }

    /// Through the system's own lock.
    fn lock(&self) {
        let at = self.base + self.sites.calls.lock.offset;
        let _ = unsafe { call(at, [register(self.base + self.sites.lock), 0, 0, 0]) };
    }

    /// Through the system's own unlock.
    fn unlock(&self) {
        let at = self.base + self.sites.calls.unlock.offset;
        let _ = unsafe { call(at, [register(self.base + self.sites.lock), 0, 0, 0]) };
    }
}

/// The control system, once the update is hooked.
fn game() -> Option<Game> {
    let base = BASE.load(Ordering::Acquire);
    let sites = SITES.get()?;
    (base != 0).then(|| Game {
        base,
        sites,
        sources: SOURCES.load(Ordering::Acquire),
    })
}

/// In place of the game's input update: the keyboard device's frame, then
/// the update as it was.
extern "system" fn update(rcx: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    if let Some(game) = game() {
        ravana_input::keyboard_frame(&game);
    }
    unsafe { call(UPDATE.load(Ordering::Acquire), [rcx, rdx, r8, r9]) }
}

/// Puts back every change made to the game's mappings, as the process
/// ends, without calling into the game.
pub(crate) fn undo() {
    if game().is_some() {
        ravana_input::keyboard_undo();
    }
}

/// Puts Ravana's code before the game's input update in the image at
/// `base` whose executable hashes to `build`, unless both
/// `RAVANA_WHEEL_WEAPONS` and `RAVANA_VEHICLE_AIM` are 0: the update and
/// every function called checked first, nothing changed when one differs.
/// Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if native::wanted() == 0 {
        return;
    }
    let (Some(sites), Some(input)) = (
        build
            .and_then(ravana_title::hooks::hooks)
            .map(|hooks| hooks.keyboard),
        build.and_then(ravana_title::sites::input),
    ) else {
        tracing::info!(target: "host", "this build is unknown to Ravana; the wheel and the vehicle's aim key do not reach the game's keyboard device (RAVANA_WHEEL_WEAPONS, RAVANA_VEHICLE_AIM)");
        return;
    };
    if let Some(offset) = sites.verify(base, patch::holds) {
        tracing::warn!(target: "host", offset = format_args!("{offset:#x}"), "the game's control system differs from the known build's; the wheel and the vehicle's aim key do not reach its keyboard device (RAVANA_WHEEL_WEAPONS, RAVANA_VEHICLE_AIM)");
        return;
    }
    let _ = SITES.set(sites);
    SOURCES.store(input.input_sources, Ordering::Release);
    BASE.store(base, Ordering::Release);
    let placed = unsafe {
        detour::detour(
            base + sites.update.offset,
            sites.update.start,
            sites.update.moved,
            update as *const () as usize,
            &UPDATE,
        )
    };
    match placed {
        Ok(()) => {
            tracing::info!(target: "host", "the game's keyboard device takes the wheel's weapon switch and the vehicle's aim key (RAVANA_WHEEL_WEAPONS, RAVANA_VEHICLE_AIM)");
        }
        Err(error) => {
            BASE.store(0, Ordering::Release);
            tracing::warn!(target: "host", %error, "the game's input update could not be reached; the wheel and the vehicle's aim key do not reach its keyboard device (RAVANA_WHEEL_WEAPONS, RAVANA_VEHICLE_AIM)");
        }
    }
}
