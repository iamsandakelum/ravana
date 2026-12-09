//! AMD Radeon Anti-Lag 2 on an AMD card: once a frame, just before the
//! game reads its controller, the card's driver is asked to hold the
//! frame's start back as far as the card's queue allows, so the frame is
//! made from the newest input, as AMD's own sample asks for it: the
//! driver's interface found through `amdxc64.dll`, which the driver has
//! loaded and Ravana never loads, its mode set once and again only when it
//! changes, and the delay asked for each frame by an update with no state.
//! It stays off while frames are generated, as their pacing is the swap
//! chain's, and on a card whose driver does not offer it, said once.
//! `RAVANA_ANTI_LAG=0` keeps it off.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::core::{GUID, Interface};

/// Whether Anti-Lag 2 runs on an AMD card: on unless `0`.
static ANTI_LAG: Flag = Flag::new("RAVANA_ANTI_LAG", Rule::OnUnlessZero);

/// The driver's library its interfaces come from.
const DRIVER: &str = "amdxc64.dll";

/// The driver's export that makes an interface for a device.
const CREATE: &str = "AmdExtD3DCreateInterface";

/// `IAmdExtAntiLagApi`'s interface id.
const ANTI_LAG_API: GUID = GUID::from_u128(0x4408_5fbe_e839_40c5_bf38_0ebc_5ab4_d0a6);

/// The place of `UpdateAntiLagState` in the interface's table, after
/// `IUnknown`'s three.
const UPDATE: usize = 3;

/// The version of the interface's state Ravana sets.
const VERSION: u32 = 1;

/// The state's mode that turns Anti-Lag 2 on.
const MODE_ON: u32 = 1;

/// The state's mode that turns it off.
const MODE_OFF: u32 = 2;

/// The answer of an update that asked for the delay and found none due.
const S_FALSE: i32 = 1;

/// `AmdExtD3DCreateInterface`: a device in, the interface asked for out.
type Create = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;

/// `UpdateAntiLagState`: the interface, and a state to set or none to ask
/// for the frame's delay.
type Update = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;

/// The interface's state, its first version.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct State {
    /// The bytes of this state.
    size: u32,
    /// [`VERSION`].
    version: u32,
    /// [`MODE_ON`] or [`MODE_OFF`].
    mode: u32,
    /// Text for the driver's own controls: none.
    control: *const u8,
    /// The text's bytes: none.
    control_length: u32,
    /// A cap on the frame rate the driver keeps: none.
    max_fps: u32,
}

/// The driver's interface and the mode last set on it.
#[derive(Debug, Clone, Copy)]
struct Lag {
    /// The interface, its address.
    api: usize,
    /// Its `UpdateAntiLagState`.
    update: Update,
    /// Whether the mode last set was on.
    on: bool,
}

impl Lag {
    /// The interface made for `device` by the driver loaded in the
    /// process, its mode set off; none where the driver is not AMD's or
    /// does not offer Anti-Lag 2.
    fn made(device: &ID3D12Device) -> Option<Self> {
        let module = ravana_sys::library::loaded(DRIVER)?;
        let create: Create = unsafe { function(ravana_sys::library::procedure(module, CREATE)?) };
        let mut api: *mut c_void = std::ptr::null_mut();
        let interface = ANTI_LAG_API;
        let made = unsafe { create(device.as_raw(), &raw const interface, &raw mut api) };
        if made < 0 || api.is_null() {
            return None;
        }
        let table = unsafe { api.cast::<*const usize>().read() };
        let slot = table.wrapping_add(UPDATE);
        let entry = unsafe { slot.read() };
        let update: Update = unsafe { function(entry) };
        let mut lag = Self {
            api: api.expose_provenance(),
            update,
            on: true,
        };
        lag.set(false).then_some(lag)
    }

    /// Sets the mode on where `on`, else off; whether the driver took it.
    fn set(&mut self, on: bool) -> bool {
        let mut state = State {
            size: u32::try_from(size_of::<State>()).unwrap_or(0),
            version: VERSION,
            mode: if on { MODE_ON } else { MODE_OFF },
            control: std::ptr::null(),
            control_length: 0,
            max_fps: 0,
        };
        let api = std::ptr::with_exposed_provenance_mut::<c_void>(self.api);
        let answer = unsafe { (self.update)(api, (&raw mut state).cast()) };
        let taken = answer >= 0;
        if taken {
            self.on = on;
        }
        taken
    }

    /// Asks the driver for the frame's delay; whether it answered as
    /// AMD's interface does, done or nothing due.
    fn delay(&self) -> bool {
        let api = std::ptr::with_exposed_provenance_mut::<c_void>(self.api);
        let answer = unsafe { (self.update)(api, std::ptr::null_mut()) };
        answer == 0 || answer == S_FALSE
    }
}

/// The function at `address` as the function pointer type `F`.
///
/// # Safety
///
/// `address` is a function of `F`'s signature and calling convention.
unsafe fn function<F: Copy>(address: usize) -> F {
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    unsafe { std::mem::transmute_copy(&address) }
}

/// The interface once asked for: none where it could not be made.
static LAG: OnceLock<Option<Mutex<Lag>>> = OnceLock::new();

/// The frame the last delay was asked for in.
static ASKED_IN: AtomicU64 = AtomicU64::new(u64::MAX);

/// Frames a delay was asked for since the start.
static DELAYS: AtomicU64 = AtomicU64::new(0);

/// What Anti-Lag 2 comes to on this card, for the panels and the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It runs: the driver is asked for each frame's delay.
    On,
    /// It is off while frames are generated.
    Generating,
    /// The switch keeps it off.
    Off,
    /// The card's driver does not offer it, or the card is not AMD's.
    Absent,
}

/// What Anti-Lag 2 comes to now.
pub fn standing() -> Standing {
    if !ANTI_LAG.on() {
        return Standing::Off;
    }
    match LAG.get() {
        Some(None) => Standing::Absent,
        _ if !crate::host::amd_card() => Standing::Absent,
        _ if crate::upscale::generating().is_ok() => Standing::Generating,
        _ => Standing::On,
    }
}

/// The frames a delay was asked for since the start.
pub fn delays() -> u64 {
    DELAYS.load(Ordering::Relaxed)
}

/// Called just before the game reads its controller: once a frame, on an
/// AMD card that offers Anti-Lag 2 and while no frames are generated,
/// asks the driver for the frame's delay, its mode set on first; where it
/// must not run, its mode set off once.
pub fn before_input() {
    if !ANTI_LAG.on() || !crate::host::amd_card() {
        return;
    }
    let frame = crate::frames_begun();
    if ASKED_IN.swap(frame, Ordering::AcqRel) == frame {
        return;
    }
    let Some(host) = crate::host::made() else {
        return;
    };
    let made = LAG.get_or_init(|| {
        let made = Lag::made(host.device());
        tracing::info!(target: "d3d12", offered = made.is_some(), "AMD Radeon Anti-Lag 2 asked of the card's driver");
        made.map(Mutex::new)
    });
    let Some(lag) = made else {
        return;
    };
    let mut lag = lag.lock().unwrap_or_else(PoisonError::into_inner);
    let wanted = crate::upscale::generating().is_err();
    if lag.on != wanted && !lag.set(wanted) {
        return;
    }
    if wanted && lag.delay() {
        DELAYS.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::{Standing, State, before_input, delays, standing};

    /// The state is laid out as the driver reads its first version: 32
    /// bytes, the text's pointer at byte 16.
    #[test]
    fn the_state_is_the_drivers_layout() {
        assert_eq!(size_of::<State>(), 32);
        assert_eq!(std::mem::offset_of!(State, control), 16);
        assert_eq!(std::mem::offset_of!(State, max_fps), 28);
    }

    /// On a card that is not AMD's, as this machine's, Anti-Lag 2 is not
    /// offered, and the hook before the game's reading asks the driver for
    /// nothing.
    #[test]
    fn not_offered_on_another_card() {
        if crate::host::amd_card() || std::env::var_os("RAVANA_ANTI_LAG").is_some() {
            return;
        }
        before_input();
        assert_eq!(standing(), Standing::Absent);
        assert_eq!(delays(), 0);
    }
}
