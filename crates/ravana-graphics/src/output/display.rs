//! The PC's displays and what each can show: every output of every adapter,
//! the adapter it hangs off, its size and refresh rate now, how it is
//! wired, and the variable refresh range that counts for it, spec 15
//! 3.8.1: the ranges its EDID gives, judged by its connector and the maker
//! of the adapter it hangs off, as `ravana_sys::display` reads and judges
//! them for the doctor too. On a laptop with a display switch the built-in
//! panel moves between the two adapters, so the list shows which one scans
//! the panel out.

use ravana_sys::display::edid::{Connector, Found, Verdict};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ADAPTER_DESC1, DXGI_OUTPUT_DESC, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput,
};
use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
use windows::core::HSTRING;

/// Who the display at the end of `target` is across starts: made by
/// ravana-core's one constructor of a monitor's identity from the plain
/// values the display's record gives, as the launcher makes it.
pub fn identity_of(target: &ravana_sys::display::Target) -> ravana_core::monitor::MonitorId {
    let said = target.identity();
    ravana_core::monitor::MonitorId::new(
        said.name,
        &said.product,
        said.serial,
        said.number,
        said.connector,
        said.built_in,
    )
}

/// One output of an adapter, as the PC shows it now.
#[derive(Debug, Clone)]
pub struct Display {
    /// The adapter it hangs off.
    pub adapter: String,
    /// The PCI vendor id of that adapter.
    pub vendor: u32,
    /// Windows' name for it, such as `\\.\DISPLAY1`.
    pub device: String,
    /// The display's own name, from its EDID.
    pub name: String,
    /// Width and height on the desktop, in pixels.
    pub size: (u32, u32),
    /// The refresh rate now, in hertz.
    pub refresh: u32,
    /// How it is wired.
    pub connector: Connector,
    /// Every refresh range its EDID gives, strongest evidence first.
    pub evidence: Vec<Found>,
    /// What variable refresh it has over its connector on its adapter.
    pub verdict: Verdict,
    /// The lowest and highest refresh rates of the variable refresh that
    /// counts for it, in hertz; none when none does.
    pub range: Option<(u32, u32)>,
}

impl Default for Display {
    /// A display nothing is known of.
    fn default() -> Self {
        Self {
            adapter: String::new(),
            vendor: 0,
            device: String::new(),
            name: String::new(),
            size: (0, 0),
            refresh: 0,
            connector: Connector::Other,
            evidence: Vec::new(),
            verdict: Verdict::of(&[], Connector::Other, 0),
            range: None,
        }
    }
}

/// The text of a NUL-terminated UTF-16 buffer.
pub fn text(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// The current refresh rate of display device `device`, in hertz.
pub fn refresh(device: &str) -> u32 {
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

/// The display on output `output` of adapter `adapter`: what Windows'
/// display configuration and the display's EDID tell of it, judged for
/// that adapter's maker.
fn display(adapter: &DXGI_ADAPTER_DESC1, output: &IDXGIOutput) -> Option<Display> {
    let desc: DXGI_OUTPUT_DESC = unsafe { output.GetDesc() }.ok()?;
    let device = text(&desc.DeviceName);
    let area = desc.DesktopCoordinates;
    let target = ravana_sys::display::target(&device, "");
    let vendor = adapter.VendorId;
    let evidence = target
        .as_ref()
        .map_or_else(Vec::new, ravana_sys::display::Target::evidence);
    let connector = target
        .as_ref()
        .map_or(Connector::Other, ravana_sys::display::Target::connector);
    let verdict = Verdict::of(&evidence, connector, vendor);
    let name = target.map_or_else(String::new, |target| {
        target
            .edid
            .map(|edid| edid.name)
            .filter(|name| !name.is_empty())
            .unwrap_or(target.name)
    });
    Some(Display {
        adapter: text(&adapter.Description),
        vendor,
        refresh: refresh(&device),
        device,
        name,
        size: (
            u32::try_from(area.right - area.left).unwrap_or(0),
            u32::try_from(area.bottom - area.top).unwrap_or(0),
        ),
        connector,
        range: verdict.variable.map(|found| found.range),
        evidence,
        verdict,
    })
}

/// Every display on every adapter of `factory`.
pub fn displays(factory: &IDXGIFactory1) -> Vec<Display> {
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

/// The words of a range and its evidence, such as `48-240 Adaptive-Sync`.
pub fn said(found: &Found) -> String {
    format!(
        "{}-{} {}",
        found.range.0,
        found.range.1,
        found.evidence.words()
    )
}

/// Logs every display `factory` sees, with what its EDID gives and what
/// counts over its connector on its adapter.
pub fn log(factory: &IDXGIFactory1) {
    for screen in displays(factory) {
        let evidence: Vec<String> = screen.evidence.iter().map(said).collect();
        tracing::info!(
            target: "d3d12",
            adapter = screen.adapter,
            vendor = format_args!("{:#06x}", screen.vendor),
            device = screen.device,
            name = screen.name,
            width = screen.size.0,
            height = screen.size.1,
            refresh_hz = screen.refresh,
            connector = screen.connector.words(),
            edid = evidence.join(", "),
            variable = ?screen.verdict.variable.as_ref().map(said),
            advice = screen.verdict.words().unwrap_or_default(),
            "a display"
        );
    }
}

/// The display named `device`, if `factory` sees it.
pub fn named(factory: &IDXGIFactory1, device: &str) -> Option<Display> {
    displays(factory)
        .into_iter()
        .find(|display| display.device == device)
}

#[cfg(test)]
mod tests {
    use ravana_sys::display::edid::{Evidence, Found};

    use super::said;

    /// A range is said with its evidence.
    #[test]
    fn says_ranges() {
        let found = Found {
            evidence: Evidence::AdaptiveSync,
            range: (48, 240),
        };
        assert_eq!(said(&found), "48-240 Adaptive-Sync");
    }
}
