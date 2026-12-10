//! Sony's pads read straight from HID, unless `RAVANA_SONY_PADS=0`: the
//! DualShock 4, both revisions and its wireless adapter, and the DualSense
//! and DualSense Edge, over USB or Bluetooth. Windows lists them to no
//! XInput reader, so without a remapper they did nothing. A thread looks
//! for new pads every two seconds, and each pad found gets a thread that
//! reads its reports and keeps its latest state until it goes away. Over
//! Bluetooth a pad is first asked for its calibration, which switches it
//! from its short reports to its full ones. While an XInput pad is
//! connected these pads are left out, as a remapper may show the same pad
//! twice.

use std::sync::{Mutex, PoisonError};

use crate::pad::{self, Pad};

/// Sony's vendor id.
const SONY: u16 = 0x054C;

/// The DualShock 4's wireless adapter, which sends the USB reports of the
/// pad paired with it.
const ADAPTER: u16 = 0x0BA0;

/// A Sony pad Ravana reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Model {
    /// The PlayStation 4's pad.
    DualShock4,
    /// The PlayStation 5's pad, the Edge among them.
    DualSense,
}

/// The pad of USB vendor `vendor` and product `product`; none for another
/// device.
pub(crate) const fn model_of(vendor: u16, product: u16) -> Option<Model> {
    if vendor != SONY {
        return None;
    }
    match product {
        0x05C4 | 0x09CC | ADAPTER => Some(Model::DualShock4),
        0x0CE6 | 0x0DF2 => Some(Model::DualSense),
        _ => None,
    }
}

/// Where a report keeps the sticks, the triggers and the three button
/// bytes, as offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Places {
    /// The left stick's x, its y, the right stick's x and its y follow.
    sticks: usize,
    /// The left trigger, then the right.
    triggers: usize,
    /// The face buttons and the hat, then the shoulders and the middle
    /// buttons, then the PS button and the touchpad's click.
    buttons: usize,
}

/// The places of a report `id` of `model`, sent over Bluetooth when
/// `wireless`: the DualSense's full report is 0x31 over Bluetooth and its
/// short one 0x01, which keeps the buttons before the triggers as the
/// DualShock 4's 0x01 does on both; the DualShock 4's full Bluetooth report
/// is 0x11, two bytes further in. None for another report.
const fn places(model: Model, id: u8, wireless: bool) -> Option<Places> {
    let (sticks, triggers, buttons) = match (model, id, wireless) {
        (Model::DualSense, 0x01, false) => (1, 5, 8),
        (Model::DualSense, 0x31, true) => (2, 6, 9),
        (Model::DualSense, 0x01, true) | (Model::DualShock4, 0x01, _) => (1, 8, 5),
        (Model::DualShock4, 0x11, _) => (3, 10, 7),
        _ => return None,
    };
    Some(Places {
        sticks,
        triggers,
        buttons,
    })
}

/// The pad's buttons each bit of the three button bytes holds: the byte,
/// the bit and the pad's button. Share or Create and the touchpad's click
/// are View; the PS button has none.
const BUTTONS: [(usize, u8, u32); 11] = [
    (0, 0x10, pad::X),
    (0, 0x20, pad::A),
    (0, 0x40, pad::B),
    (0, 0x80, pad::Y),
    (1, 0x01, pad::LEFT_SHOULDER),
    (1, 0x02, pad::RIGHT_SHOULDER),
    (1, 0x10, pad::VIEW),
    (1, 0x20, pad::MENU),
    (1, 0x40, pad::LEFT_STICK),
    (1, 0x80, pad::RIGHT_STICK),
    (2, 0x02, pad::VIEW),
];

/// The D-pad the hat `value` points, its low four bits: 0 up and on round
/// clockwise by eighths, 8 or more none.
const fn dpad(value: u8) -> u32 {
    match value & 0x0F {
        0 => pad::UP,
        1 => pad::UP | pad::RIGHT,
        2 => pad::RIGHT,
        3 => pad::RIGHT | pad::DOWN,
        4 => pad::DOWN,
        5 => pad::DOWN | pad::LEFT,
        6 => pad::LEFT,
        7 => pad::LEFT | pad::UP,
        _ => 0,
    }
}

/// A stick's axis from its byte, 0 to 255 with the middle at rest: -1 to
/// 1.
fn axis(value: u8) -> f32 {
    ((f32::from(value) - 127.5) / 127.5).clamp(-1.0, 1.0)
}

/// The pad `report` of `model` says, sent over Bluetooth when `wireless`;
/// none for another report or one too short.
pub(crate) fn pad_of(model: Model, report: &[u8], wireless: bool) -> Option<Pad> {
    let at = places(model, *report.first()?, wireless)?;
    let sticks = report.get(at.sticks..at.sticks + 4)?;
    let triggers = report.get(at.triggers..at.triggers + 2)?;
    let bytes = report.get(at.buttons..at.buttons + 3)?;
    let buttons = BUTTONS
        .iter()
        .filter(|&&(byte, bit, _)| bytes[byte] & bit != 0)
        .fold(dpad(bytes[0]), |held, &(_, _, button)| held | button);
    Some(Pad {
        buttons,
        left_trigger: f32::from(triggers[0]) / 255.0,
        right_trigger: f32::from(triggers[1]) / 255.0,
        left_x: axis(sticks[0]),
        left_y: -axis(sticks[1]),
        right_x: axis(sticks[2]),
        right_y: -axis(sticks[3]),
    })
}

/// Whether `report` is the DualShock 4 adapter's with no pad paired: bit 2
/// of byte 31 of its 64-byte report, which a pad leaves clear.
fn adapter_empty(report: &[u8]) -> bool {
    report.len() >= 64 && report.first() == Some(&0x01) && report[31] & 0x04 != 0
}

/// The feature report a pad of `model` is asked for over Bluetooth, its
/// calibration, which switches it to its full reports: the id and the
/// report's length.
const fn full_reports(model: Model) -> (u8, usize) {
    match model {
        Model::DualShock4 => (0x02, 37),
        Model::DualSense => (0x05, 41),
    }
}

/// Whether a HID device path is a Bluetooth device's: its path names the
/// Bluetooth enumerator or the HID service over Bluetooth.
fn wireless_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    path.contains("bthenum") || path.contains("00001124-0000-1000-8000-00805f9b34fb")
}

/// Each pad read, by its device path, with its latest state.
static PADS: Mutex<Vec<(String, Pad)>> = Mutex::new(Vec::new());

/// Notes `state` for the pad at `path`, or none to forget it.
fn note(path: &str, state: Option<Pad>) {
    let mut pads = PADS.lock().unwrap_or_else(PoisonError::into_inner);
    let at = pads.iter().position(|(known, _)| known == path);
    match (at, state) {
        (Some(at), Some(state)) => pads[at].1 = state,
        (None, Some(state)) => pads.push((path.to_owned(), state)),
        (Some(at), None) => {
            pads.swap_remove(at);
        }
        (None, None) => {}
    }
}

/// Whether the pad at `path` is read already.
fn reading(path: &str) -> bool {
    PADS.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|(known, _)| known == path)
}

/// Every Sony pad read, as one: a button held on any is held, and each
/// axis is the one pushed furthest.
pub(crate) fn pad() -> Pad {
    PADS.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .fold(Pad::default(), |all, &(_, state)| all.merged(state))
}

/// Starts looking for Sony's pads, once, unless `RAVANA_SONY_PADS=0`.
#[cfg(not(test))]
pub(crate) fn start() {
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if std::env::var_os("RAVANA_SONY_PADS").is_some_and(|value| value == "0") {
        return;
    }
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new()
            .name("ravana-sony-pads".into())
            .spawn(hid::scan);
        if let Err(error) = spawned {
            tracing::warn!(target: "input", %error, "Sony's pads are not looked for");
        }
    });
}

/// The pads' devices through Windows' HID calls.
#[cfg(not(test))]
mod hid {
    use std::time::Duration;

    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA,
        SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
    };
    use windows::Win32::Devices::HumanInterfaceDevice::{
        HIDD_ATTRIBUTES, HidD_GetAttributes, HidD_GetFeature, HidD_GetHidGuid,
    };
    use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        ReadFile,
    };
    use windows::core::PCWSTR;

    use super::{
        Model, adapter_empty, full_reports, model_of, note, pad_of, reading, wireless_path,
    };

    /// How often new pads are looked for.
    const SCAN: Duration = Duration::from_secs(2);

    /// The thread's body: every [`SCAN`], a reader for each Sony pad not
    /// read yet.
    pub(super) fn scan() {
        loop {
            for path in paths() {
                if reading(&path) {
                    continue;
                }
                if let Some((handle, model)) = open(&path) {
                    let device = Device(handle);
                    note(&path, Some(crate::pad::Pad::default()));
                    let spawned = std::thread::Builder::new()
                        .name("ravana-sony-pad".into())
                        .spawn(move || read(&path, &device, model));
                    if let Err(error) = spawned {
                        tracing::warn!(target: "input", %error, "a Sony pad is not read");
                    }
                }
            }
            std::thread::sleep(SCAN);
        }
    }

    /// An open pad's handle, closed when dropped.
    struct Device(HANDLE);

    /// A file handle may be used from any thread.
    unsafe impl Send for Device {}

    impl Drop for Device {
        /// Closes the handle.
        fn drop(&mut self) {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// The device path of every HID device present.
    fn paths() -> Vec<String> {
        let guid = unsafe { HidD_GetHidGuid() };
        let Ok(set) = (unsafe {
            SetupDiGetClassDevsW(
                Some(&raw const guid),
                PCWSTR::null(),
                None,
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        }) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for index in 0.. {
            let mut interface = SP_DEVICE_INTERFACE_DATA {
                cbSize: u32::try_from(size_of::<SP_DEVICE_INTERFACE_DATA>()).unwrap_or(0),
                ..Default::default()
            };
            if unsafe {
                SetupDiEnumDeviceInterfaces(set, None, &raw const guid, index, &raw mut interface)
            }
            .is_err()
            {
                break;
            }
            let mut words = [0_u32; 256];
            let detail = words
                .as_mut_ptr()
                .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            unsafe { (*detail).cbSize = 8 };
            let room = u32::try_from(size_of_val(&words)).unwrap_or(0);
            if unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    set,
                    &raw const interface,
                    Some(detail),
                    room,
                    None,
                    None,
                )
            }
            .is_ok()
            {
                let text: Vec<u16> = words
                    .iter()
                    .skip(1)
                    .flat_map(|word| {
                        [*word & 0xFFFF, *word >> 16].map(|half| u16::try_from(half).unwrap_or(0))
                    })
                    .take_while(|unit| *unit != 0)
                    .collect();
                found.push(String::from_utf16_lossy(&text));
            }
        }
        let _ = unsafe { SetupDiDestroyDeviceInfoList(set) };
        found
    }

    /// The device at `path` opened, when it is a Sony pad Ravana reads,
    /// with its model; over Bluetooth it was asked for its full reports.
    fn open(path: &str) -> Option<(HANDLE, Model)> {
        let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .ok()?;
        let mut attributes = HIDD_ATTRIBUTES {
            Size: u32::try_from(size_of::<HIDD_ATTRIBUTES>()).unwrap_or(0),
            ..Default::default()
        };
        let model = unsafe { HidD_GetAttributes(handle, &raw mut attributes) }
            .then(|| model_of(attributes.VendorID, attributes.ProductID))
            .flatten();
        let Some(model) = model else {
            let _ = unsafe { CloseHandle(handle) };
            return None;
        };
        if wireless_path(path) {
            let (id, length) = full_reports(model);
            let mut feature = vec![0_u8; length];
            feature[0] = id;
            let size = u32::try_from(feature.len()).unwrap_or(0);
            let _ = unsafe { HidD_GetFeature(handle, feature.as_mut_ptr().cast(), size) };
        }
        tracing::info!(target: "input", model = ?model, wireless = wireless_path(path), "a Sony pad is read");
        Some((handle, model))
    }

    /// Reads the pad of `model` on `device` at `path` until it goes away,
    /// noting each state; then forgets it.
    fn read(path: &str, device: &Device, model: Model) {
        let wireless = wireless_path(path);
        let mut report = vec![0_u8; 1_024];
        loop {
            let mut length = 0_u32;
            if unsafe {
                ReadFile(
                    device.0,
                    Some(report.as_mut_slice()),
                    Some(&raw mut length),
                    None,
                )
            }
            .is_err()
            {
                break;
            }
            let length = usize::try_from(length).unwrap_or(0).min(report.len());
            let Some(read) = report.get(..length) else {
                continue;
            };
            if adapter_empty(read) {
                note(path, Some(crate::pad::Pad::default()));
                continue;
            }
            if let Some(state) = pad_of(model, read, wireless) {
                note(path, Some(state));
            }
        }
        note(path, None);
        tracing::info!(target: "input", model = ?model, "a Sony pad went away");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Model, adapter_empty, full_reports, model_of, note, pad, pad_of, reading, wireless_path,
    };
    use crate::pad::{self as buttons, Pad};

    /// A report of `length` bytes with id `id`, the sticks at rest, the
    /// hat centred.
    fn report(id: u8, length: usize, sticks: usize, buttons: usize) -> Vec<u8> {
        let mut bytes = vec![0_u8; length];
        bytes[0] = id;
        bytes[sticks..sticks + 4].fill(0x80);
        bytes[buttons] = 0x08;
        bytes
    }

    /// Sony's pads are known by their ids, other devices are not.
    #[test]
    fn knows_the_pads() {
        assert_eq!(model_of(0x054C, 0x0CE6), Some(Model::DualSense));
        assert_eq!(model_of(0x054C, 0x0DF2), Some(Model::DualSense));
        assert_eq!(model_of(0x054C, 0x09CC), Some(Model::DualShock4));
        assert_eq!(model_of(0x054C, 0x0BA0), Some(Model::DualShock4));
        assert_eq!(model_of(0x045E, 0x0B12), None);
    }

    /// A DualSense over USB: cross is A, the hat's right the D-pad's,
    /// Options Menu, the triggers and sticks read, up positive.
    #[test]
    fn reads_a_dualsense_over_usb() {
        let mut bytes = report(0x01, 64, 1, 8);
        bytes[1] = 0xFF;
        bytes[2] = 0x00;
        bytes[5] = 0xFF;
        bytes[8] = 0x22;
        bytes[9] = 0x20;
        let state = pad_of(Model::DualSense, &bytes, false).unwrap();
        assert_eq!(state.buttons, buttons::A | buttons::RIGHT | buttons::MENU);
        assert!((state.left_x - 1.0).abs() < 1e-6 && (state.left_y - 1.0).abs() < 1e-6);
        assert!((state.left_trigger - 1.0).abs() < 1e-6);
        assert!(state.right_trigger.abs() < 1e-6);
    }

    /// A DualSense's full Bluetooth report is one byte further in; a
    /// DualShock 4's two, and its short report keeps the buttons first.
    #[test]
    fn reads_the_bluetooth_reports() {
        let mut full = report(0x31, 78, 2, 9);
        full[9] = 0x44;
        let state = pad_of(Model::DualSense, &full, true).unwrap();
        assert_eq!(state.buttons, buttons::B | buttons::DOWN);
        let mut four = report(0x11, 78, 3, 7);
        four[8] = 0x03;
        let state = pad_of(Model::DualShock4, &four, true).unwrap();
        assert_eq!(
            state.buttons,
            buttons::LEFT_SHOULDER | buttons::RIGHT_SHOULDER
        );
        let mut short = report(0x01, 10, 1, 5);
        short[5] = 0x18;
        short[8] = 0xFF;
        let state = pad_of(Model::DualShock4, &short, true).unwrap();
        assert_eq!(state.buttons, buttons::X);
        assert!((state.left_trigger - 1.0).abs() < 1e-6);
        assert_eq!(pad_of(Model::DualSense, &[0x31; 4], true), None);
        assert_eq!(pad_of(Model::DualShock4, &[0x31; 78], true), None);
    }

    /// Pads read are merged and forgotten when they go; a pad over
    /// Bluetooth is asked for its full reports by its calibration.
    #[test]
    fn merges_and_forgets_pads() {
        let left = Pad {
            buttons: buttons::A,
            left_x: 0.5,
            ..Pad::default()
        };
        let right = Pad {
            buttons: buttons::B,
            left_x: -0.75,
            ..Pad::default()
        };
        note("one", Some(left));
        note("two", Some(right));
        assert!(reading("one") && reading("two"));
        let both = pad();
        assert_eq!(
            both.buttons & (buttons::A | buttons::B),
            buttons::A | buttons::B
        );
        assert!((both.left_x + 0.75).abs() < 1e-6);
        note("one", None);
        note("two", None);
        assert!(!reading("one"));
        assert_eq!(full_reports(Model::DualSense), (0x05, 41));
        assert_eq!(full_reports(Model::DualShock4), (0x02, 37));
    }

    /// The adapter with no pad says so; Bluetooth paths are told by name.
    #[test]
    fn tells_the_adapter_and_bluetooth() {
        let mut empty = vec![0_u8; 64];
        empty[0] = 0x01;
        empty[31] = 0x04;
        assert!(adapter_empty(&empty));
        empty[31] = 0;
        assert!(!adapter_empty(&empty));
        assert!(wireless_path(
            r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&0002054c_pid&0ce6#9&1"
        ));
        assert!(!wireless_path(r"\\?\hid#vid_054c&pid_0ce6&mi_03#8&2"));
    }
}
