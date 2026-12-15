//! Reading the game's state for the keys: the front end and pause flags,
//! the screens it shows and the player's seat, from the globals of the
//! known build. Every read goes through a probe and every pointer is
//! checked, so a read the game races with comes back empty rather than
//! wrong, and the last context stays.

use ravana_sys::probe;
use std::sync::atomic::{AtomicU32, Ordering};

use ravana_title::sites::{
    self, HUD_COUNT, HUD_ENTRIES, HUD_STATE_SLOT, InputSites, MODAL_COUNT, REGISTRY_STRIDE,
    VEHICLE_TAG_BITS_AT, VEHICLE_TAG_COMPONENT,
};

use crate::context::{Seat, Signals, Vehicle};

mod bridge;
mod buttons;
mod stick;

pub use bridge::Engine;
pub use stick::Readers;

/// A reading of the game that holds for a while against readings without
/// it: the game turns a script's disabled inputs on again as each frame's
/// input starts, and the script turns them off later in the frame, so a
/// reading taken between the two misses what the script asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Steady<T> {
    /// The value held, and when a reading last gave it.
    held: Option<(T, u64)>,
}

impl<T: Copy> Steady<T> {
    /// Nothing held.
    pub(crate) const fn new() -> Self {
        Self { held: None }
    }

    /// The value at `now` given the reading `read`, holding a value for
    /// `hold` microseconds after the last reading that gave it: a reading
    /// with a value takes it at once.
    pub(crate) fn step(&mut self, read: Option<T>, now: u64, hold: u64) -> Option<T> {
        if let Some(value) = read {
            self.held = Some((value, now));
            return read;
        }
        match self.held {
            Some((value, at)) if now.saturating_sub(at) < hold => Some(value),
            _ => {
                self.held = None;
                None
            }
        }
    }
}

/// What the keys need of the game, read at once.
pub trait GameView {
    /// The signals now; `None` when they cannot be read.
    fn signals(&self) -> Option<Signals>;
}

/// The game itself, read through its build's globals.
#[derive(Debug, Clone, Copy)]
pub struct Live {
    /// The image's base.
    base: usize,
    /// The build's globals.
    sites: &'static InputSites,
}

/// An entity's type byte for a ped.
const PED: u8 = 3;

/// An entity's type byte for a vehicle.
const VEHICLE: u8 = 2;

/// The index part of a handle, all ones for none.
const INDEX: u32 = 0x1_FFFF;

/// The type part of a handle.
const HANDLE_TYPE: u32 = 0x3E_0000;

/// The ped component that holds the weapon in hand.
const WEAPON: usize = 0x4B;

/// Where that component holds the hash of the weapon in hand.
const WEAPON_HASH_AT: usize = 0x1714;

/// The hash of the fists: no weapon in hand.
const UNARMED: u32 = 0xA271_9263;

/// The hash of the name of a wheelchair's tag: the game keeps its
/// on-foot aim and fire in one, though the player sits in it.
const WHEELCHAIR: u32 = 0xB9C8_D333;

/// The most tags the tag table is read for.
const MOST_TAGS: u32 = 8192;

/// The most bits a vehicle's tags are read for.
const MOST_TAG_BITS: u32 = 4096;

/// The wheelchair tag's bit, once found, plus one; 0 before.
static WHEELCHAIR_BIT: AtomicU32 = AtomicU32::new(0);

/// A whole pointer that can point at the game's heap: canonical, past the
/// first 64 KiB, aligned to `align`.
const fn pointer(at: u64, align: u64) -> bool {
    at >= 0x1_0000 && at >> 47 == 0 && at.is_multiple_of(align)
}

/// `at` as an address.
fn address(at: u64) -> Option<usize> {
    usize::try_from(at).ok()
}

impl Live {
    /// The game at `base`, with `sites` its globals.
    #[must_use]
    pub const fn new(base: usize, sites: &'static InputSites) -> Self {
        Self { base, sites }
    }

    /// The byte at the global `offset` from the base.
    fn global_u8(&self, offset: usize) -> Option<u8> {
        probe::read_u8(self.base + offset)
    }

    /// The pointer at the global `offset`, checked; `Some(0)` for null.
    fn global_pointer(&self, offset: usize) -> Option<u64> {
        let value = probe::read_u64(self.base + offset)?;
        (value == 0 || pointer(value, 8)).then_some(value)
    }

    /// The game's table of screens: where its entries are, and how many;
    /// none before the game makes any.
    fn screens(&self) -> Option<(usize, usize)> {
        let manager = self.global_pointer(self.sites.hud)?;
        if manager == 0 {
            return Some((0, 0));
        }
        let manager = address(manager)?;
        let count = usize::from(probe::read_u16(manager + HUD_COUNT)?);
        if count == 0 {
            return Some((0, 0));
        }
        let entries = probe::read_u64(manager + HUD_ENTRIES)?;
        if count > 4096 || !pointer(entries, 8) {
            return None;
        }
        Some((address(entries)?, count))
    }

    /// Whether the screen named by `hash` shows in the table of `count`
    /// screens at `entries`, by the game's rule: its state 2, not
    /// suppressed, and visible or never hidden.
    fn shows(&self, (entries, count): (usize, usize), hash: u32) -> Option<bool> {
        let (mut low, mut high) = (0, count);
        while low < high {
            let middle = low + (high - low) / 2;
            let entry = entries + middle * 16;
            match probe::read_u32(entry)?.cmp(&hash) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => {
                    return self.screen_shows(probe::read_u64(entry + 8)?);
                }
            }
        }
        Some(false)
    }

    /// Whether the screen at `screen` shows.
    fn screen_shows(&self, screen: u64) -> Option<bool> {
        if !pointer(screen, 8) {
            return Some(false);
        }
        let screen = address(screen)?;
        let table = probe::read_u64(screen)?;
        if !pointer(table, 8) {
            return Some(false);
        }
        let getter = probe::read_u64(address(table)? + HUD_STATE_SLOT)?;
        if getter != u64::try_from(self.base + self.sites.hud_state).ok()? {
            return Some(false);
        }
        let state = probe::read_u8(screen + 0x3A)?;
        let suppressed = probe::read_u16(screen + 0x38)?;
        let visibility = probe::read_u32(screen + 0x34)?;
        Some(state == 2 && suppressed == 0 && (visibility & 2 != 0 || visibility & 1 == 0))
    }

    /// The component `component` of the entity `index` in a table of
    /// `stride` components per entity, slot map `map` and pools `pools`,
    /// and the size of its pool's elements.
    fn component(
        index: usize,
        stride: usize,
        map: u64,
        pools: u64,
        component: usize,
    ) -> Option<(usize, u64)> {
        if !(1..=1024).contains(&stride)
            || component >= stride
            || !pointer(map, 2)
            || !pointer(pools, 8)
        {
            return None;
        }
        let slot = probe::read_u16(address(map)? + 2 * (index * stride + component))?;
        if slot == 0xFFFF {
            return None;
        }
        let pool = address(pools)? + component * 16;
        let base = probe::read_u64(pool)?;
        let size = probe::read_u64(pool + 8)?;
        if !pointer(base, 8) || !(1..=0x4_0000).contains(&size) {
            return None;
        }
        let at = base.checked_add(u64::from(slot).checked_mul(size)?)?;
        pointer(at, 4)
            .then(|| address(at))
            .flatten()
            .map(|at| (at, size))
    }

    /// The ped component `component` of the ped with `handle`.
    fn ped_component(&self, handle: u32, component: usize) -> Option<usize> {
        self.ped_component_sized(handle, component)
            .map(|(at, _)| at)
    }

    /// The ped component `component` of the ped with `handle`, and the
    /// size of its pool's elements.
    fn ped_component_sized(&self, handle: u32, component: usize) -> Option<(usize, u64)> {
        if handle & HANDLE_TYPE != 0x6_0000 || handle & INDEX == INDEX {
            return None;
        }
        let [stride, map, pools] = self.sites.ped_components;
        let stride = usize::try_from(probe::read_u32(self.base + stride)?).ok()?;
        let map = probe::read_u64(self.base + map)?;
        let pools = probe::read_u64(self.base + pools)?;
        let index = usize::try_from(handle & INDEX).ok()?;
        Self::component(index, stride, map, pools, component)
    }

    /// Whether `at` is an entity of `kind`.
    fn entity_is(at: u64, kind: u8) -> Option<bool> {
        if !pointer(at, 8) {
            return Some(false);
        }
        Some(probe::read_u8(address(at)? + 0x30)? == kind)
    }

    /// The vehicle the ped with `handle` sits in; `Some(0)` for none.
    fn vehicle_of(&self, handle: u32) -> Option<u64> {
        if let Some(seated) = self.ped_component(handle, 0x47) {
            let flags = probe::read_u32(seated + 0x10)?;
            let vehicle = probe::read_u64(seated + 0x898)?;
            if flags & 0x20 != 0 && Self::entity_is(vehicle, VEHICLE)? {
                return Some(vehicle);
            }
        }
        if let Some(seated) = self.ped_component(handle, 0x46)
            && probe::read_u8(seated + 0xDB2)? & 1 != 0
        {
            let vehicle = probe::read_u64(seated + 0xDA0)?;
            if Self::entity_is(vehicle, VEHICLE)? {
                return Some(vehicle);
            }
        }
        Some(0)
    }

    /// The ped a seat's reference `reference` names, through the ped
    /// pool.
    fn ped_of(&self, reference: u32) -> Option<u64> {
        let index = reference & INDEX;
        if index == INDEX {
            return None;
        }
        let [first, fallback] = self.sites.ped_pools;
        let pool = self
            .global_pointer(first)
            .filter(|pool| *pool != 0)
            .or_else(|| self.global_pointer(fallback))?;
        if pool == 0 {
            return None;
        }
        let pool = address(pool)?;
        let storage = probe::read_u64(pool)?;
        let size = u64::from(probe::read_u32(pool + 8)?);
        let flags = probe::read_u64(pool + 0x28)?;
        let occupied = probe::read_u32(pool + 0x30)?;
        if !pointer(storage, 8)
            || !pointer(flags, 4)
            || occupied == 0
            || !(1..=0x4_0000).contains(&size)
        {
            return None;
        }
        let flag = probe::read_u32(address(flags)? + 4 * usize::try_from(index).ok()?)?;
        if flag & occupied != occupied || flag & 0x07FE_0000 != reference & 0xFFFE_0000 {
            return None;
        }
        let ped = storage.checked_add(u64::from(index).checked_mul(size)?)?;
        Self::entity_is(ped, PED)?.then_some(ped)
    }

    /// Whether `player` drives `vehicle`.
    fn drives(&self, vehicle: u64, player: u64) -> Option<bool> {
        let handle = probe::read_u32(address(vehicle)? + 0x9C)?;
        if handle & HANDLE_TYPE != 0x4_0000 || handle & INDEX == INDEX {
            return Some(false);
        }
        let kind = usize::try_from((handle >> 17) & 0x1F).ok()?;
        let registry = self.base + self.sites.registry + kind * REGISTRY_STRIDE;
        let stride = usize::try_from(probe::read_u32(registry + 0x14)?).ok()?;
        let slot = probe::read_u8(registry + 0x77)?;
        if slot == 0xFF {
            return Some(false);
        }
        let map = probe::read_u64(registry + 0x20)?;
        let pools = probe::read_u64(registry + 0x30)?;
        let index = usize::try_from(handle & INDEX).ok()?;
        let Some((seats, _)) = Self::component(index, stride, map, pools, usize::from(slot)) else {
            return Some(false);
        };
        let manager = seats + 0x40;
        let driver_seat = usize::from(probe::read_u8(manager)?);
        if driver_seat > 0x0F {
            return Some(false);
        }
        let reference = probe::read_u32(manager + 0x44 + 4 * driver_seat)?;
        Some(self.ped_of(reference) == Some(player))
    }

    /// The bit of the tag named by `hash` among vehicles' tags, below the
    /// bits a vehicle keeps; `None` when the tags cannot be read or none
    /// has that name.
    fn tag_bit(&self, hash: u32) -> Option<u32> {
        let manager = address(self.global_pointer(self.sites.vehicle_tags)?)?;
        let table = probe::read_u64(manager + 0x10)?;
        let kept = probe::read_u32(manager + 0x3C)?;
        if !pointer(table, 8) || kept == 0 || kept > i32::MAX.unsigned_abs() {
            return None;
        }
        let table = address(table)?;
        let count = probe::read_u32(table + 0x14)?;
        let hashes = probe::read_u64(table + 0x18)?;
        if count == 0 || count > MOST_TAGS || !pointer(hashes, 4) {
            return None;
        }
        let hashes = address(hashes)?;
        let bit = (0..count).find(|at| {
            usize::try_from(*at)
                .ok()
                .and_then(|at| probe::read_u32(hashes + at * 4))
                == Some(hash)
        })?;
        (bit < kept.min(MOST_TAG_BITS)).then_some(bit)
    }

    /// Whether `vehicle` is a wheelchair, by its tags; `None` when they
    /// cannot be read.
    fn wheelchair(&self, vehicle: u64) -> Option<bool> {
        let bit = match WHEELCHAIR_BIT.load(Ordering::Acquire) {
            0 => {
                let bit = self.tag_bit(WHEELCHAIR)?;
                WHEELCHAIR_BIT.store(bit + 1, Ordering::Release);
                bit
            }
            known => known - 1,
        };
        let untagged = vehicle & !0xF;
        if !pointer(untagged, 8) {
            return Some(false);
        }
        let handle = probe::read_u32(address(untagged)? + 0x9C)?;
        if handle & HANDLE_TYPE != 0x4_0000 || handle & INDEX == INDEX {
            return Some(false);
        }
        let [stride, map, pools] = self.sites.vehicle_components;
        let stride = usize::try_from(probe::read_u32(self.base + stride)?).ok()?;
        let map = probe::read_u64(self.base + map)?;
        let pools = probe::read_u64(self.base + pools)?;
        let index = usize::try_from(handle & INDEX).ok()?;
        let Some((at, size)) = Self::component(index, stride, map, pools, VEHICLE_TAG_COMPONENT)
        else {
            return Some(false);
        };
        let word = VEHICLE_TAG_BITS_AT + usize::try_from(bit / 32).ok()? * 4;
        if u64::try_from(word + 4).ok()? > size {
            return Some(false);
        }
        Some(probe::read_u32(at + word)? >> (bit % 32) & 1 != 0)
    }

    /// The kind of `vehicle`, from its model.
    fn kind_of(vehicle: u64) -> Option<Vehicle> {
        let untagged = vehicle & !0xF;
        if !pointer(untagged, 8) {
            return None;
        }
        let model = probe::read_u64(address(untagged)? + 0x20)?;
        if !pointer(model, 8) {
            return None;
        }
        let model = address(model)?;
        if probe::read_u8(model + 0x99)? & 7 != 5 {
            return Some(Vehicle::Road);
        }
        let kind = probe::read_u32(model + 0x1DC)?;
        Some(match kind {
            1 | 5 | 6 => Vehicle::Aircraft,
            8 => Vehicle::Bicycle,
            9..=11 if boats() => Vehicle::Boat,
            _ => Vehicle::Road,
        })
    }

    /// The hashes of every screen shown, for the trace.
    pub(crate) fn screens_shown(&self) -> Option<Vec<u32>> {
        let (entries, count) = self.screens()?;
        let mut shown = Vec::new();
        for index in 0..count {
            let entry = entries + index * 16;
            if self.screen_shows(probe::read_u64(entry + 8)?)? {
                shown.push(probe::read_u32(entry)?);
            }
        }
        Some(shown)
    }

    /// The game's own value of its input number `input`, for the trace:
    /// its first source's reading, or nothing while the input is not
    /// live.
    pub(crate) fn input_value(&self, input: usize) -> Option<f32> {
        let slot = probe::read_u32(self.base + self.sites.input_slots + 4 * input)?;
        let index = usize::try_from(slot & 0xFFFF).ok()?;
        let owner = u8::try_from((slot >> 16) & 0xFF).ok()?;
        let live = probe::read_u8(self.base + self.sites.input_owner)?;
        if index == 0 || owner == 0 || owner != live {
            return None;
        }
        let values = self.global_pointer(self.sites.input_values)?;
        if values == 0 {
            return None;
        }
        let record = address(values)? + sites::INPUT_VALUE_SIZE * index;
        if probe::read_u8(record + 0x158)? & 2 == 0 {
            return Some(0.0);
        }
        let sources = probe::read_u32(record + 0xD4)?;
        if sources == 0 {
            return Some(0.0);
        }
        let first = probe::read_u64(record + 0xD8)?;
        if !pointer(first, 4) {
            return None;
        }
        probe::read_f32(address(first)? + 4)
    }

    /// Whether the weapon component at `at`, its elements `size` bytes,
    /// holds the fists; `None` when it is too small to hold the weapon's
    /// hash or cannot be read.
    fn empty_hands(at: usize, size: u64) -> Option<bool> {
        if size < u64::try_from(WEAPON_HASH_AT + 4).ok()? {
            return None;
        }
        Some(probe::read_u32(at + WEAPON_HASH_AT)? == UNARMED)
    }

    /// Whether the player at `player` has empty hands; `None` when its
    /// weapon cannot be read.
    fn unarmed(&self, player: u64) -> Option<bool> {
        if !Self::entity_is(player, PED)? {
            return None;
        }
        let handle = probe::read_u32(address(player)? + 0x9C)?;
        let (at, size) = self.ped_component_sized(handle, WEAPON)?;
        Self::empty_hands(at, size)
    }

    /// Where the player at `player` sits.
    fn seat(&self, player: u64) -> Option<Seat> {
        if !Self::entity_is(player, PED)? {
            return None;
        }
        let handle = probe::read_u32(address(player)? + 0x9C)?;
        let vehicle = self.vehicle_of(handle)?;
        if vehicle == 0 {
            return Some(Seat::None);
        }
        if !self.drives(vehicle, player)? {
            return Some(Seat::Passenger);
        }
        if wheelchairs() && self.wheelchair(vehicle).unwrap_or(false) {
            return Some(Seat::Passenger);
        }
        Some(Seat::Driver(Self::kind_of(vehicle)?))
    }
}

impl GameView for Live {
    /// Reads every signal; `None` when any read fails.
    fn signals(&self) -> Option<Signals> {
        let s = self.sites;
        let player = self.global_pointer(s.local_player)?;
        let paused = s
            .pauses
            .iter()
            .map(|offset| self.global_u8(*offset).map(|byte| byte != 0))
            .try_fold(false, |any, paused| paused.map(|paused| any || paused))?;
        let modal = match self.global_pointer(s.modal)? {
            0 => false,
            manager => probe::read_u32(address(manager)? + MODAL_COUNT)? != 0,
        };
        let screens = sites::SCREENS;
        let table = self.screens()?;
        let seat = if player == 0 {
            Seat::None
        } else {
            self.seat(player)?
        };
        Some(Signals {
            frontend: self.global_u8(s.frontend)? != 0,
            player: player != 0,
            paused,
            extra_pause: probe::read_u32(self.base + s.extra_pause)? != 0,
            modal,
            pause_menu: self.shows(table, screens.pause_menu)?,
            shop_menu: self.shows(table, screens.shop_menu)?,
            map: self.shows(table, screens.map)?,
            quick_select: self.shows(table, screens.quick_select)?,
            cellphone: self.shows(table, screens.cellphone)?,
            home_menu: self.shows(table, screens.home_menu)?,
            credits: self.shows(table, screens.credits)?,
            seat,
            unarmed: if player == 0 {
                None
            } else {
                self.unarmed(player)
            },
        })
    }
}

/// One frame of the game's input update for the game at `live`, through
/// `engine`: the bridge to its keyboard device steps.
pub(crate) fn keyboard_frame(live: &Live, engine: &impl Engine) {
    bridge::frame(live, engine);
}

/// Puts back every change the bridge to the keyboard device made, through
/// `engine`.
pub(crate) fn keyboard_undo(engine: &impl Engine) {
    bridge::undo(engine);
}

/// Whether a boat is a vehicle kind of its own, `RAVANA_BOAT_KEYS`, on
/// unless 0: its jump stays on the key of the jump on foot, and its own
/// accelerate, brake and attack tell the game's layout.
pub(crate) fn boats() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_BOAT_KEYS").is_none_or(|value| value != "0"))
}

/// Whether a wheelchair counts as a seat someone else drives, so its keys
/// stay on foot: the game keeps its on-foot aim and fire there, where the
/// keys at the wheel pressed the triggers for the throttle and the brake.
/// `RAVANA_WHEELCHAIR`, on unless 0.
fn wheelchairs() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_WHEELCHAIR").is_none_or(|value| value != "0"))
}

/// A game for tests: whatever signals it is given.
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Fake {
    /// The signals, or `None` for a game that cannot be read.
    pub signals: Option<Signals>,
}

#[cfg(test)]
impl GameView for Fake {
    /// The signals given.
    fn signals(&self) -> Option<Signals> {
        self.signals
    }
}

#[cfg(test)]
mod tests {
    use super::{Fake, GameView, Live, UNARMED, WEAPON_HASH_AT, pointer};
    use crate::context::{Seat, Signals};
    use ravana_title::sites::{HUD_COUNT, HUD_ENTRIES, HUD_STATE_SLOT, InputSites};

    /// A value read holds against readings without it for the hold, then
    /// goes; a new value is taken at once.
    #[test]
    fn a_steady_reading_holds_a_while() {
        let mut steady = super::Steady::new();
        assert_eq!(steady.step(Some(7_u32), 1_000, 200), Some(7));
        assert_eq!(steady.step(None, 1_100, 200), Some(7));
        assert_eq!(steady.step(Some(9), 1_150, 200), Some(9));
        assert_eq!(steady.step(None, 1_349, 200), Some(9));
        assert_eq!(steady.step(None, 1_350, 200), None);
        assert_eq!(steady.step(None, 1_360, 200), None);
        assert_eq!(steady.step(Some(3), 1_400, 0), Some(3));
        assert_eq!(steady.step(None, 1_400, 0), None, "no hold");
    }

    /// The fake game says what it is told, or nothing.
    #[test]
    fn fake_says_what_it_is_told() {
        let signals = Signals {
            player: true,
            seat: Seat::Passenger,
            ..Signals::default()
        };
        assert_eq!(
            Fake {
                signals: Some(signals)
            }
            .signals(),
            Some(signals)
        );
        assert_eq!(Fake::default().signals(), None);
    }

    /// Pointers must be canonical, past the first page block and aligned.
    #[test]
    fn checks_pointers() {
        assert!(pointer(0x1_4000_0000, 8));
        assert!(!pointer(0x1_4000_0004, 8));
        assert!(pointer(0x1_4000_0004, 4));
        assert!(!pointer(0x8000, 8));
        assert!(!pointer(0xFFFF_8000_0000_0000, 8));
    }

    /// A made-up game in memory: its front end, player and screen table
    /// read as the game's own globals would.
    #[test]
    fn reads_a_made_up_game() {
        assert!(ravana_sys::probe::install());
        let mut memory = vec![0_u64; 0x1000];
        let base = memory.as_mut_ptr().addr();
        let global = |offset: usize| offset / 8;
        let sites: &'static InputSites = Box::leak(Box::new(InputSites {
            frontend: 0x10,
            local_player: 0x18,
            pauses: [0x20, 0x21, 0x22],
            extra_pause: 0x28,
            modal: 0x30,
            hud: 0x38,
            hud_state: 0x40,
            ped_components: [0x48, 0x50, 0x58],
            registry: 0x60,
            ped_pools: [0x68, 0x70],
            engine_clock: 0x78,
            input_clock: 0x80,
            input_slots: 0x88,
            input_values: 0x90,
            input_owner: 0x98,
            input_sources: 0xA0,
            mapping_classes: [0xA8, 0xB0, 0xB8],
            vehicle_components: [0xC0, 0xC8, 0xD0],
            vehicle_tags: 0xD8,
        }));
        memory[global(0x10)] = 1;
        let manager = 0x200;
        let entries = 0x300;
        let screen = 0x400;
        let table = 0x500;
        memory[global(0x38)] = u64::try_from(base + manager).unwrap();
        memory[global(manager + HUD_ENTRIES)] = u64::try_from(base + entries).unwrap();
        memory[global(manager + HUD_COUNT)] = 1;
        memory[global(entries)] = 0x01C4_6AD2;
        memory[global(entries + 8)] = u64::try_from(base + screen).unwrap();
        memory[global(screen)] = u64::try_from(base + table).unwrap();
        memory[global(table + HUD_STATE_SLOT)] = u64::try_from(base + 0x40).unwrap();
        memory[global(screen + 0x38)] = 0x0002_0000;
        let live = Live::new(base, sites);
        let signals = live.signals().unwrap();
        assert!(signals.frontend && !signals.player && signals.pause_menu);
        assert!(!signals.map && !signals.quick_select && !signals.modal);
        memory[global(manager + HUD_COUNT)] = 0;
        let empty = live.signals().unwrap();
        assert!(empty.frontend && !empty.pause_menu);
        memory[global(manager + HUD_COUNT)] = 5000;
        assert_eq!(live.signals(), None);
        memory[global(0x38)] = 0x10;
        assert_eq!(Live::new(base, sites).signals(), None);
    }

    /// A vehicle whose tags hold the wheelchair's bit is a wheelchair, the
    /// bit found by its name's hash among the tags and kept; one without
    /// the bit, or of another type, is not.
    #[test]
    fn reads_a_wheelchair() {
        use super::{WHEELCHAIR, WHEELCHAIR_BIT};
        use ravana_title::sites::{VEHICLE_TAG_BITS_AT, VEHICLE_TAG_COMPONENT};
        assert!(ravana_sys::probe::install());
        let mut memory = vec![0_u64; 0x800];
        let base = memory.as_mut_ptr().addr();
        let at = |offset: usize| u64::try_from(base + offset).unwrap();
        let global = |offset: usize| offset / 8;
        let sites: &'static InputSites = Box::leak(Box::new(InputSites {
            frontend: 0x10,
            local_player: 0x18,
            pauses: [0x20, 0x21, 0x22],
            extra_pause: 0x28,
            modal: 0x30,
            hud: 0x38,
            hud_state: 0x40,
            ped_components: [0x48, 0x50, 0x58],
            registry: 0x60,
            ped_pools: [0x68, 0x70],
            engine_clock: 0x78,
            input_clock: 0x80,
            input_slots: 0x88,
            input_values: 0x90,
            input_owner: 0x98,
            input_sources: 0xA0,
            mapping_classes: [0xA8, 0xB0, 0xB8],
            vehicle_components: [0xC0, 0xC8, 0xD0],
            vehicle_tags: 0xD8,
        }));
        let (manager, table, hashes, map, pools, component, vehicle) =
            (0x100, 0x140, 0x180, 0x200, 0x400, 0x1000, 0x780);
        memory[global(0xD8)] = at(manager);
        memory[global(manager + 0x10)] = at(table);
        memory[global(manager + 0x38)] = 64 << 32;
        memory[global(table + 0x10)] = 3 << 32;
        memory[global(table + 0x18)] = at(hashes);
        memory[global(hashes)] = 0x1111_1111 | (u64::from(0x2222_2222_u32) << 32);
        memory[global(hashes + 8)] = u64::from(WHEELCHAIR);
        memory[global(0xC0)] = 16;
        memory[global(0xC8)] = at(map);
        memory[global(0xD0)] = at(pools);
        memory[global(pools + VEHICLE_TAG_COMPONENT * 16)] = at(component);
        memory[global(pools + VEHICLE_TAG_COMPONENT * 16 + 8)] = 0x700;
        memory[global(component + VEHICLE_TAG_BITS_AT)] = 1 << 2;
        memory[global(vehicle + 0x98)] = u64::from(0x4_0005_u32) << 32;
        let live = Live::new(base, sites);
        WHEELCHAIR_BIT.store(0, std::sync::atomic::Ordering::Release);
        assert_eq!(live.wheelchair(at(vehicle)), Some(true));
        memory[global(component + VEHICLE_TAG_BITS_AT)] = 1 << 1;
        assert_eq!(live.wheelchair(at(vehicle)), Some(false), "another tag");
        memory[global(component + VEHICLE_TAG_BITS_AT)] = 1 << 2;
        memory[global(vehicle + 0x98)] = u64::from(0x6_0005_u32) << 32;
        assert_eq!(
            live.wheelchair(at(vehicle)),
            Some(false),
            "not a vehicle's handle"
        );
    }

    /// A vehicle's kind comes from its model: kinds 9 to 11 are boats, 8 a
    /// bicycle, 1, 5 and 6 aircraft and the rest driven on land; a model
    /// of another type is driven on land, and one that cannot be read
    /// says nothing.
    #[test]
    fn boats_are_a_kind_of_their_own() {
        use crate::context::Vehicle;
        assert!(ravana_sys::probe::install());
        let mut memory = vec![0_u64; 0x100];
        let base = memory.as_mut_ptr().addr();
        let at = |offset: usize| u64::try_from(base + offset).unwrap();
        let (vehicle, model) = (0x40, 0x200);
        memory[(vehicle + 0x20) / 8] = at(model);
        memory[(model + 0x98) / 8] = 5 << 8;
        let mut kind_of = |kind: u64| {
            memory[(model + 0x1D8) / 8] = kind << 32;
            Live::kind_of(at(vehicle))
        };
        for (kind, wanted) in [
            (9, Vehicle::Boat),
            (10, Vehicle::Boat),
            (11, Vehicle::Boat),
            (8, Vehicle::Bicycle),
            (5, Vehicle::Aircraft),
            (0, Vehicle::Road),
            (12, Vehicle::Road),
        ] {
            assert_eq!(kind_of(kind), Some(wanted), "{kind}");
        }
        memory[(model + 0x98) / 8] = 3 << 8;
        assert_eq!(Live::kind_of(at(vehicle)), Some(Vehicle::Road));
        assert_eq!(Live::kind_of(0x10), None);
    }

    /// The weapon component holds the fists when its hash is theirs, a
    /// weapon otherwise, and says nothing when too small to hold the hash.
    #[test]
    fn reads_empty_hands() {
        assert!(ravana_sys::probe::install());
        let mut component = vec![0_u8; 0x1800];
        component[WEAPON_HASH_AT..WEAPON_HASH_AT + 4].copy_from_slice(&UNARMED.to_le_bytes());
        let at = component.as_ptr().addr();
        assert_eq!(Live::empty_hands(at, 0x1800), Some(true));
        assert_eq!(Live::empty_hands(at, 0x100), None);
        component[WEAPON_HASH_AT] ^= 1;
        let at = component.as_ptr().addr();
        assert_eq!(Live::empty_hands(at, 0x1800), Some(false));
    }
}
