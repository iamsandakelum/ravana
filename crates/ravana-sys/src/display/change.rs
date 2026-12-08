//! The mode a display shows while the game fills it, and the desktop's
//! mode given back: Windows' display settings asked first whether a mode
//! would take, then set for the calling process alone, as a full-screen
//! program's, so that Windows gives the desktop its own mode back when the
//! process ends, however it ends.

use windows::Win32::Graphics::Gdi::{
    CDS_FULLSCREEN, CDS_TEST, CDS_TYPE, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
    DM_DISPLAYFREQUENCY, DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_DISPLAY_SETTINGS_FLAGS,
    ENUM_REGISTRY_SETTINGS, EnumDisplaySettingsExW,
};
use windows::core::HSTRING;

use super::Mode;

/// The settings record asking for `mode`: its size and its rate.
fn asked(mode: Mode) -> Option<DEVMODEW> {
    Some(DEVMODEW {
        dmSize: u16::try_from(size_of::<DEVMODEW>()).ok()?,
        dmFields: DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
        dmPelsWidth: mode.width,
        dmPelsHeight: mode.height,
        dmDisplayFrequency: mode.hertz,
        ..Default::default()
    })
}

/// Windows' answer to `mode` asked of the display `device` with `flags`:
/// 0 when it took, else its refusal; -1 for a mode no record can ask.
fn ask(device: &str, mode: Mode, flags: CDS_TYPE) -> i32 {
    let Some(record) = asked(mode) else {
        return -1;
    };
    let name = HSTRING::from(device);
    unsafe { ChangeDisplaySettingsExW(&name, Some(&raw const record), None, flags, None) }.0
}

/// Whether the display Windows calls `device` would show `mode`: Windows'
/// test of it, nothing changed.
pub fn takes(device: &str, mode: Mode) -> bool {
    ask(device, mode, CDS_TEST) == DISP_CHANGE_SUCCESSFUL.0
}

/// Shows `mode` on the display Windows calls `device` for this process
/// alone, until [`restore`] or the process ends.
///
/// # Errors
///
/// Windows' refusal, a `DISP_CHANGE` code.
pub fn show(device: &str, mode: Mode) -> Result<(), i32> {
    match ask(device, mode, CDS_FULLSCREEN) {
        0 => Ok(()),
        refused => Err(refused),
    }
}

/// Gives the display Windows calls `device` the mode its desktop keeps;
/// whether Windows took it.
pub fn restore(device: &str) -> bool {
    let name = HSTRING::from(device);
    let answer = unsafe { ChangeDisplaySettingsExW(&name, None, None, CDS_TYPE(0), None) };
    answer == DISP_CHANGE_SUCCESSFUL
}

/// The mode the desktop keeps for the display Windows calls `device`, as
/// the registry holds it, whatever a full-screen program shows on it now;
/// none when Windows does not say.
pub fn desktop_mode(device: &str) -> Option<Mode> {
    let name = HSTRING::from(device);
    let mut record = DEVMODEW {
        dmSize: u16::try_from(size_of::<DEVMODEW>()).ok()?,
        ..Default::default()
    };
    let found = unsafe {
        EnumDisplaySettingsExW(
            &name,
            ENUM_REGISTRY_SETTINGS,
            &raw mut record,
            ENUM_DISPLAY_SETTINGS_FLAGS(0),
        )
    };
    (found.as_bool() && record.dmPelsWidth > 0 && record.dmPelsHeight > 0).then_some(Mode {
        width: record.dmPelsWidth,
        height: record.dmPelsHeight,
        hertz: record.dmDisplayFrequency,
    })
}

#[cfg(test)]
mod tests {
    use super::{Mode, asked, desktop_mode, takes};
    use crate::display::monitors;

    /// A mode asks for its size and its rate, and for nothing else.
    #[test]
    fn modes_ask_for_their_size_and_rate() {
        let record = asked(Mode {
            width: 1920,
            height: 1200,
            hertz: 60,
        })
        .unwrap();
        assert_eq!(
            (
                record.dmPelsWidth,
                record.dmPelsHeight,
                record.dmDisplayFrequency
            ),
            (1920, 1200, 60)
        );
        assert_eq!(record.dmFields.0.count_ones(), 3);
    }

    /// Each display on this PC's desktop has a desktop mode of a size, and
    /// Windows' test says it would show it; nothing is changed.
    #[test]
    fn this_pcs_displays_take_their_desktop_mode() {
        for monitor in monitors() {
            let Some(mode) = desktop_mode(&monitor.device) else {
                continue;
            };
            assert!(mode.width > 0 && mode.height > 0, "{monitor:?}");
            assert!(takes(&monitor.device, mode), "{monitor:?} {mode:?}");
        }
        assert_eq!(desktop_mode(r"\\.\DISPLAY999"), None);
    }
}
