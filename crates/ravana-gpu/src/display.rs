//! The PC's displays and what each can show: every output of every adapter,
//! the adapter it hangs off, its size and refresh rate now, and the refresh
//! range its EDID gives, which is what variable refresh works within. On a
//! laptop with a display switch the built-in panel moves between the two
//! adapters, so the list shows which one scans the panel out.

use windows::Win32::Graphics::Dxgi::{
    DXGI_ADAPTER_DESC1, DXGI_OUTPUT_DESC, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput,
};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, DISPLAY_DEVICEW, ENUM_CURRENT_SETTINGS, EnumDisplayDevicesW, EnumDisplaySettingsW,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RegGetValueW};
use windows::core::HSTRING;

/// `EnumDisplayDevicesW`'s flag for the device interface name.
const INTERFACE_NAME: u32 = 1;

/// Bytes of a base EDID block.
const EDID_BLOCK: usize = 128;

/// The tag of an EDID display descriptor giving the range limits.
const RANGE_LIMITS: u8 = 0xFD;

/// The tag of an EDID display descriptor giving the display's name.
const NAME: u8 = 0xFC;

/// One output of an adapter, as the PC shows it now.
#[derive(Debug, Clone, Default)]
pub(crate) struct Display {
    /// The adapter it hangs off.
    pub(crate) adapter: String,
    /// Windows' name for it, such as `\\.\DISPLAY1`.
    pub(crate) device: String,
    /// The display's own name, from its EDID.
    pub(crate) name: String,
    /// Width and height on the desktop, in pixels.
    pub(crate) size: (u32, u32),
    /// The refresh rate now, in hertz.
    pub(crate) refresh: u32,
    /// The lowest and highest refresh rates its EDID gives, in hertz.
    pub(crate) range: Option<(u32, u32)>,
}

/// The text of a NUL-terminated UTF-16 buffer.
pub(crate) fn text(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// The current refresh rate of display device `device`, in hertz.
pub(crate) fn refresh(device: &str) -> u32 {
    let mut mode = DEVMODEW {
        dmSize: u16::try_from(size_of::<DEVMODEW>()).unwrap_or(0),
        ..Default::default()
    };
    let name = HSTRING::from(device);
    let found = unsafe { EnumDisplaySettingsW(&name, ENUM_CURRENT_SETTINGS, &raw mut mode) };
    if found.as_bool() {
        mode.dmDisplayFrequency
    } else {
        0
    }
}

/// The EDID of the monitor on display device `device`, from the registry.
fn edid(device: &str) -> Option<Vec<u8>> {
    let mut monitor = DISPLAY_DEVICEW {
        cb: u32::try_from(size_of::<DISPLAY_DEVICEW>()).unwrap_or(0),
        ..Default::default()
    };
    let name = HSTRING::from(device);
    let found = unsafe { EnumDisplayDevicesW(&name, 0, &raw mut monitor, INTERFACE_NAME) };
    if !found.as_bool() {
        return None;
    }
    let interface = text(&monitor.DeviceID);
    let mut parts = interface.split('#');
    let (_, model, instance) = (parts.next()?, parts.next()?, parts.next()?);
    let key = HSTRING::from(format!(
        "SYSTEM\\CurrentControlSet\\Enum\\DISPLAY\\{model}\\{instance}\\Device Parameters"
    ));
    let value = HSTRING::from("EDID");
    let mut bytes = vec![0_u8; 1024];
    let mut size = u32::try_from(bytes.len()).unwrap_or(0);
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &key,
            &value,
            RRF_RT_REG_BINARY,
            None,
            Some(bytes.as_mut_ptr().cast()),
            Some(&raw mut size),
        )
    };
    if read.is_err() {
        return None;
    }
    bytes.truncate(usize::try_from(size).unwrap_or(0));
    Some(bytes)
}

/// The display's name and refresh range in base EDID block `edid`.
fn read_edid(edid: &[u8]) -> (String, Option<(u32, u32)>) {
    let mut name = String::new();
    let mut range = None;
    let Some(block) = edid.get(..EDID_BLOCK) else {
        return (name, range);
    };
    for descriptor in block[54..126].as_chunks::<18>().0 {
        if descriptor[..3] != [0, 0, 0] {
            continue;
        }
        match descriptor[3] {
            NAME => {
                let raw: String = descriptor[5..]
                    .iter()
                    .take_while(|&&byte| byte != b'\n')
                    .map(|&byte| char::from(byte))
                    .collect();
                raw.trim().clone_into(&mut name);
            }
            RANGE_LIMITS => {
                let flags = descriptor[4];
                let lowest = u32::from(descriptor[5]) + if flags & 3 == 3 { 255 } else { 0 };
                let highest = u32::from(descriptor[6]) + if flags & 2 == 2 { 255 } else { 0 };
                range = Some((lowest, highest));
            }
            _ => {}
        }
    }
    (name, range)
}

/// The display on output `output` of adapter `adapter`.
fn display(adapter: &DXGI_ADAPTER_DESC1, output: &IDXGIOutput) -> Option<Display> {
    let desc: DXGI_OUTPUT_DESC = unsafe { output.GetDesc() }.ok()?;
    let device = text(&desc.DeviceName);
    let area = desc.DesktopCoordinates;
    let (name, range) = edid(&device).map_or((String::new(), None), |bytes| read_edid(&bytes));
    Some(Display {
        adapter: text(&adapter.Description),
        refresh: refresh(&device),
        device,
        name,
        size: (
            u32::try_from(area.right - area.left).unwrap_or(0),
            u32::try_from(area.bottom - area.top).unwrap_or(0),
        ),
        range,
    })
}

/// Every display on every adapter of `factory`.
pub(crate) fn displays(factory: &IDXGIFactory1) -> Vec<Display> {
    let mut found = Vec::new();
    for index in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        found.extend(
            outputs(&adapter)
                .iter()
                .filter_map(|output| display(&desc, output)),
        );
    }
    found
}

/// The outputs of `adapter`.
fn outputs(adapter: &IDXGIAdapter1) -> Vec<IDXGIOutput> {
    (0..)
        .map_while(|index| unsafe { adapter.EnumOutputs(index) }.ok())
        .collect()
}

/// Logs every display `factory` sees.
pub(crate) fn log(factory: &IDXGIFactory1) {
    for screen in displays(factory) {
        tracing::info!(
            target: "d3d12",
            adapter = screen.adapter,
            device = screen.device,
            name = screen.name,
            width = screen.size.0,
            height = screen.size.1,
            refresh_hz = screen.refresh,
            variable_hz = ?screen.range.map(|(lowest, highest)| format!("{lowest}-{highest}")),
            "a display"
        );
    }
}

/// The display named `device`, if `factory` sees it.
pub(crate) fn named(factory: &IDXGIFactory1, device: &str) -> Option<Display> {
    displays(factory)
        .into_iter()
        .find(|display| display.device == device)
}

#[cfg(test)]
mod tests {
    use super::read_edid;

    /// A panel's name and its refresh range come out of its EDID, the range
    /// past 255 Hz too.
    #[test]
    fn reads_edids() {
        let mut edid = vec![0_u8; 128];
        edid[72..90].copy_from_slice(&[
            0, 0, 0, 0xFD, 0x0C, 0x30, 0xF0, 0xB1, 0xB1, 0x76, 1, 10, 32, 32, 32, 32, 32, 32,
        ]);
        edid[90..108].copy_from_slice(&[
            0, 0, 0, 0xFC, 0, b'N', b'E', b'1', b'6', b'0', b'\n', 32, 32, 32, 32, 32, 32, 32,
        ]);
        assert_eq!(read_edid(&edid), (String::from("NE160"), Some((48, 240))));
        edid[72 + 4] = 2;
        edid[72 + 6] = 0x2D;
        assert_eq!(read_edid(&edid).1, Some((48, 300)));
    }
}
