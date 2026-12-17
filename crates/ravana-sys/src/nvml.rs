//! NVIDIA's management library, `nvml.dll`, loaded at run time from
//! System32 where NVIDIA's driver installs it beside its driver interface:
//! a card's graphics and memory clocks, its heat, the power it draws
//! against the limit the driver holds it to, what the driver says holds
//! its clocks down, and the performance state it runs the card in. The
//! driver interface's published header has the clocks and the heat but no
//! power in watts, which this library gives.
//! Nothing is fetched or shipped; where the library is missing or does
//! not start, or knows no card of the PCI ids asked, there is no reading.
//! Each call takes a moment, so readings belong on a thread of their own.

use std::ffi::c_void;
use std::sync::OnceLock;

use crate::library;

/// The status of a call that worked, `NVML_SUCCESS`.
const OK: u32 = 0;

/// `NVML_CLOCK_GRAPHICS`.
const GRAPHICS_CLOCK: u32 = 0;

/// `NVML_CLOCK_MEM`.
const MEMORY_CLOCK: u32 = 2;

/// `NVML_TEMPERATURE_GPU`.
const GPU_SENSOR: u32 = 0;

/// The slowest performance state, `NVML_PSTATE_15`; the fastest is 0.
const SLOWEST_STATE: u32 = 15;

/// The clocks held to the power limit the driver sets.
const SOFTWARE_POWER_CAP: u64 = 0x4;

/// The clocks cut in hardware to half or less, for heat or for power,
/// which the driver does not tell apart.
const HARDWARE_SLOWDOWN: u64 = 0x8;

/// The clocks held down for heat by the driver.
const SOFTWARE_THERMAL: u64 = 0x20;

/// The clocks held down for heat in hardware.
const HARDWARE_THERMAL: u64 = 0x40;

/// The clocks held down by the board's power brake.
const HARDWARE_POWER_BRAKE: u64 = 0x80;

/// A card as the library knows it.
type Device = *mut c_void;

/// `nvmlInit_v2`.
type Init = unsafe extern "C" fn() -> u32;

/// `nvmlDeviceGetCount_v2`: the cards the library knows.
type Count = unsafe extern "C" fn(*mut u32) -> u32;

/// `nvmlDeviceGetHandleByIndex_v2`: a card by its number.
type ByIndex = unsafe extern "C" fn(u32, *mut Device) -> u32;

/// `nvmlDeviceGetPciInfo_v3`: where a card sits on the bus and its ids.
type PciOf = unsafe extern "C" fn(Device, *mut PciInfo) -> u32;

/// `nvmlDeviceGetClockInfo` and `nvmlDeviceGetTemperature`: a kind in, a
/// figure out.
type Figure = unsafe extern "C" fn(Device, u32, *mut u32) -> u32;

/// `nvmlDeviceGetPowerUsage` and `nvmlDeviceGetEnforcedPowerLimit`: a
/// figure in milliwatts out.
type Milliwatts = unsafe extern "C" fn(Device, *mut u32) -> u32;

/// `nvmlDeviceGetCurrentClocksEventReasons`: the reasons' mask out.
type ReasonsOf = unsafe extern "C" fn(Device, *mut u64) -> u32;

/// `nvmlDeviceGetPerformanceState`: the performance state out, 0 the
/// fastest.
type StateOf = unsafe extern "C" fn(Device, *mut u32) -> u32;

/// `nvmlDeviceGetUtilizationRates`: the shares of the last sample period
/// the card ran work and read or wrote its memory, out.
type BusyOf = unsafe extern "C" fn(Device, *mut Utilization) -> u32;

/// `nvmlUtilization_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct Utilization {
    /// The percent of the period one or more kernels ran on the card.
    gpu: u32,
    /// The percent of the period its memory was read or written.
    memory: u32,
}

/// `nvmlPciInfo_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct PciInfo {
    /// The bus id in its older, shorter form.
    legacy: [u8; 16],
    /// The PCI domain.
    domain: u32,
    /// The bus.
    bus: u32,
    /// The device on the bus.
    device: u32,
    /// The device id over the vendor id, 16 bits each.
    ids: u32,
    /// The subsystem's ids.
    subsystem: u32,
    /// The bus id.
    bus_id: [u8; 32],
}

/// The functions found, once the library started.
#[derive(Debug, Clone, Copy)]
struct Api {
    /// The cards it knows.
    count: Count,
    /// A card by its number.
    by_index: ByIndex,
    /// A card's ids.
    pci: PciOf,
    /// A card's clock of a kind.
    clock: Option<Figure>,
    /// A card's temperature.
    temperature: Option<Figure>,
    /// The power a card draws.
    power: Option<Milliwatts>,
    /// The power limit the driver holds a card to.
    limit: Option<Milliwatts>,
    /// What holds a card's clocks down.
    reasons: Option<ReasonsOf>,
    /// The performance state a card runs in.
    state: Option<StateOf>,
    /// How busy a card was of late.
    busy: Option<BusyOf>,
}

/// What the driver says holds a card's clocks down: its mask of reasons.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reasons(pub u64);

impl Reasons {
    /// Its power limit holds them, the driver's or the board's brake.
    pub const fn power(self) -> bool {
        self.0 & (SOFTWARE_POWER_CAP | HARDWARE_POWER_BRAKE) != 0
    }

    /// Its heat holds them, in the driver or in hardware.
    pub const fn heat(self) -> bool {
        self.0 & (SOFTWARE_THERMAL | HARDWARE_THERMAL) != 0
    }

    /// The hardware cut them to half or less, for heat or power.
    pub const fn slowdown(self) -> bool {
        self.0 & HARDWARE_SLOWDOWN != 0
    }
}

/// What the driver says of a card at one look; each figure it does not
/// give is none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reading {
    /// The graphics clock, in megahertz.
    pub clock: Option<u32>,
    /// The memory clock, in megahertz.
    pub memory_clock: Option<u32>,
    /// The GPU's temperature, in degrees Celsius.
    pub celsius: Option<u32>,
    /// The power it draws, in milliwatts.
    pub milliwatts: Option<u32>,
    /// The power limit the driver holds it to, in milliwatts.
    pub limit_milliwatts: Option<u32>,
    /// What holds its clocks down.
    pub reasons: Option<Reasons>,
    /// The performance state the driver runs it in, 0 the fastest up to
    /// 15 the slowest; none where the driver does not know it.
    pub performance_state: Option<u32>,
    /// The percent of the driver's last sample period, a sixth of a second
    /// to a second, in which the card ran any work: near 100 where the
    /// card is what limits the frame rate, lower where it waits for work.
    pub busy: Option<u32>,
}

/// The library's functions, found and started once; none where the
/// library is missing, does not start or lacks what finds a card.
fn api() -> Option<Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    *API.get_or_init(|| {
        let module = library::load_system32("nvml.dll")?;
        let found = |name: &str| library::procedure(module, name);
        let init: Init = unsafe { std::mem::transmute::<usize, Init>(found("nvmlInit_v2")?) };
        if unsafe { init() } != OK {
            return None;
        }
        let pci = found("nvmlDeviceGetPciInfo_v3").or_else(|| found("nvmlDeviceGetPciInfo_v2"))?;
        let reasons = found("nvmlDeviceGetCurrentClocksEventReasons")
            .or_else(|| found("nvmlDeviceGetCurrentClocksThrottleReasons"));
        Some(Api {
            count: unsafe { std::mem::transmute::<usize, Count>(found("nvmlDeviceGetCount_v2")?) },
            by_index: unsafe {
                std::mem::transmute::<usize, ByIndex>(found("nvmlDeviceGetHandleByIndex_v2")?)
            },
            pci: unsafe { std::mem::transmute::<usize, PciOf>(pci) },
            clock: found("nvmlDeviceGetClockInfo")
                .map(|function| unsafe { std::mem::transmute::<usize, Figure>(function) }),
            temperature: found("nvmlDeviceGetTemperature")
                .map(|function| unsafe { std::mem::transmute::<usize, Figure>(function) }),
            power: found("nvmlDeviceGetPowerUsage")
                .map(|function| unsafe { std::mem::transmute::<usize, Milliwatts>(function) }),
            limit: found("nvmlDeviceGetEnforcedPowerLimit")
                .map(|function| unsafe { std::mem::transmute::<usize, Milliwatts>(function) }),
            reasons: reasons
                .map(|function| unsafe { std::mem::transmute::<usize, ReasonsOf>(function) }),
            state: found("nvmlDeviceGetPerformanceState")
                .map(|function| unsafe { std::mem::transmute::<usize, StateOf>(function) }),
            busy: found("nvmlDeviceGetUtilizationRates")
                .map(|function| unsafe { std::mem::transmute::<usize, BusyOf>(function) }),
        })
    })
}

/// The card the library knows by the PCI ids `ids`, the device id over
/// the vendor id, and `subsystem`, the first of equals; none where it
/// knows none.
fn device(api: Api, ids: u32, subsystem: u32) -> Option<Device> {
    let mut count = 0_u32;
    if unsafe { (api.count)(&raw mut count) } != OK {
        return None;
    }
    (0..count).find_map(|index| {
        let mut device: Device = std::ptr::null_mut();
        if unsafe { (api.by_index)(index, &raw mut device) } != OK {
            return None;
        }
        let mut info = PciInfo::default();
        let read = unsafe { (api.pci)(device, &raw mut info) };
        (read == OK && info.ids == ids && info.subsystem == subsystem).then_some(device)
    })
}

/// A figure of `device` of `kind` by `call`; none where it gives none.
fn figure(call: Option<Figure>, device: Device, kind: u32) -> Option<u32> {
    let call = call?;
    let mut value = 0_u32;
    (unsafe { call(device, kind, &raw mut value) } == OK).then_some(value)
}

/// A figure of `device` in milliwatts by `call`; none where it gives none.
fn milliwatts(call: Option<Milliwatts>, device: Device) -> Option<u32> {
    let call = call?;
    let mut value = 0_u32;
    (unsafe { call(device, &raw mut value) } == OK).then_some(value)
}

/// The performance state of `device` by `call`; none where it gives none,
/// or one past the slowest, as it gives for a state it does not know.
fn performance_state(call: Option<StateOf>, device: Device) -> Option<u32> {
    let call = call?;
    let mut value = 0_u32;
    (unsafe { call(device, &raw mut value) } == OK)
        .then_some(value)
        .filter(|&state| state <= SLOWEST_STATE)
}

/// The percent of the last sample period `device` ran work, by `call`;
/// none where it gives none or more than a whole period.
fn busy(call: Option<BusyOf>, device: Device) -> Option<u32> {
    let call = call?;
    let mut value = Utilization::default();
    (unsafe { call(device, &raw mut value) } == OK)
        .then_some(value.gpu)
        .filter(|&percent| percent <= 100)
}

/// What the driver says now of the card of PCI ids `ids`, the device id
/// over the vendor id as DXGI gives them, and `subsystem`; none where the
/// library is missing or does not start, or knows no such card.
pub fn read(ids: u32, subsystem: u32) -> Option<Reading> {
    let api = api()?;
    let device = device(api, ids, subsystem)?;
    let reasons = api.reasons.and_then(|call| {
        let mut mask = 0_u64;
        (unsafe { call(device, &raw mut mask) } == OK).then_some(Reasons(mask))
    });
    Some(Reading {
        clock: figure(api.clock, device, GRAPHICS_CLOCK),
        memory_clock: figure(api.clock, device, MEMORY_CLOCK),
        celsius: figure(api.temperature, device, GPU_SENSOR),
        milliwatts: milliwatts(api.power, device),
        limit_milliwatts: milliwatts(api.limit, device),
        reasons,
        performance_state: performance_state(api.state, device),
        busy: busy(api.busy, device),
    })
}

#[cfg(test)]
mod tests {
    use super::{Device, OK, PciInfo, Reasons, performance_state, read};

    /// A driver's answer of the third performance state.
    unsafe extern "C" fn third(_: Device, state: *mut u32) -> u32 {
        unsafe { state.write(2) };
        OK
    }

    /// A driver's answer of a performance state it does not know.
    unsafe extern "C" fn unknown(_: Device, state: *mut u32) -> u32 {
        unsafe { state.write(32) };
        OK
    }

    /// A driver refusing the call.
    unsafe extern "C" fn refused(_: Device, _: *mut u32) -> u32 {
        3
    }

    /// The performance state reads as the driver gives it; a refused call,
    /// a state the driver does not know and a library without the call
    /// read as none.
    #[test]
    fn performance_states_read_known_states_only() {
        let device: Device = std::ptr::null_mut();
        assert_eq!(performance_state(Some(third), device), Some(2));
        assert_eq!(performance_state(Some(unknown), device), None);
        assert_eq!(performance_state(Some(refused), device), None);
        assert_eq!(performance_state(None, device), None);
    }

    /// `nvmlPciInfo_t` is 68 bytes: two bus ids around five words.
    #[test]
    fn the_pci_block() {
        assert_eq!(size_of::<PciInfo>(), 68);
    }

    /// The reasons read bit by bit: the power cap and the power brake are
    /// power, the driver's and the hardware's thermal slowdowns are heat,
    /// the hardware's slowdown is its own, and idling or the clocks the
    /// applications set are none of them.
    #[test]
    fn reasons_read_by_bit() {
        assert!(Reasons(0x4).power() && Reasons(0x80).power());
        assert!(Reasons(0x20).heat() && Reasons(0x40).heat());
        assert!(Reasons(0x8).slowdown());
        let none = Reasons(0x1 | 0x2 | 0x100);
        assert!(!none.power() && !none.heat() && !none.slowdown());
        assert!(!Reasons(0x4).heat() && !Reasons(0x20).power());
    }

    /// A card no driver knows has no reading, with or without the library.
    #[test]
    fn unknown_cards_have_no_reading() {
        assert_eq!(read(0, 0), None);
    }
}
