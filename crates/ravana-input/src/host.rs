//! What the PC's devices say, read every 8 ms on a thread of the input
//! system's own: XInput's four controllers, merged, and while one of the
//! game's windows has the focus the keyboard and the mouse's motion, which
//! Raw Input reports to a window of the thread's own that only takes
//! messages. Presses `RAVANA_PRESS` asks for join them.

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::Input::XboxController::{
    XINPUT_STATE, XINPUT_VIBRATION, XInputGetState, XInputSetState,
};
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
    RIDEV_INPUTSINK, RIM_TYPEMOUSE, RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow,
    GetWindowThreadProcessId, HWND_MESSAGE, MSG, MsgWaitForMultipleObjects, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_INPUT, WNDCLASSW,
};
use windows::core::w;

use crate::keys::{self, DEFAULT_BINDINGS, MOUSE_SENSITIVITY};
use crate::pad::{self, Pad};
use crate::press;

/// How often the devices are read.
const POLL: Duration = Duration::from_millis(8);

/// How often an empty controller slot is asked again: asking one is slow.
const PROBE: Duration = Duration::from_secs(1);

/// XInput's controller slots.
const SLOTS: usize = 4;

/// The mouse's HID usage page and usage.
const MOUSE_USAGE: (u16, u16) = (1, 2);

/// `MOUSE_MOVE_ABSOLUTE`: a mouse report of where it is, not how far it
/// moved.
const ABSOLUTE: u16 = 1;

/// The controller slots in use, a bit each.
static CONNECTED: AtomicU8 = AtomicU8::new(0);

/// Starts the thread that reads the devices and hands `publish` the merged
/// pad after every read.
pub(crate) fn start(publish: impl Fn(Pad) + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana input"))
        .spawn(move || run(&publish));
    if let Err(error) = spawned {
        tracing::warn!(target: "input", %error, "the input thread did not start; the pad stays still");
    }
}

/// Reads the devices for as long as the process runs.
fn run(publish: &dyn Fn(Pad)) {
    let window = window();
    let presses = press::asked();
    let start = Instant::now();
    let mut slots = [Slot::default(); SLOTS];
    let mut holding = Pad::default();
    loop {
        let motion = window.map_or_else(
            || {
                std::thread::sleep(POLL);
                (0, 0)
            },
            |window| pump(window, POLL),
        );
        let keyboard = if focused() {
            keys::virtual_pad(&DEFAULT_BINDINGS, held, motion, MOUSE_SENSITIVITY)
        } else {
            Pad::default()
        };
        let asked = press::pad(&presses, start.elapsed());
        if asked != holding {
            tracing::info!(
                target: "input",
                buttons = format_args!("{:#x}", asked.buttons),
                left = format_args!("{:.2},{:.2}", asked.left_x, asked.left_y),
                right = format_args!("{:.2},{:.2}", asked.right_x, asked.right_y),
                triggers = format_args!("{:.2},{:.2}", asked.left_trigger, asked.right_trigger),
                "pressed as asked"
            );
            holding = asked;
        }
        publish(controllers(&mut slots).merged(keyboard).merged(asked));
    }
}

/// What the thread knows of a controller slot.
#[derive(Debug, Clone, Copy, Default)]
struct Slot {
    /// Whether a controller answered last time.
    connected: bool,
    /// When an empty slot may be asked again.
    next_probe: Option<Instant>,
}

/// The connected controllers' pads, merged; arrivals and departures are
/// logged.
fn controllers(slots: &mut [Slot; SLOTS]) -> Pad {
    let now = Instant::now();
    let mut merged = Pad::default();
    for (index, slot) in (0_u32..).zip(slots.iter_mut()) {
        if !slot.connected && slot.next_probe.is_some_and(|next| now < next) {
            continue;
        }
        let mut state = XINPUT_STATE::default();
        let found = unsafe { XInputGetState(index, &raw mut state) } == 0;
        if found != slot.connected {
            tracing::info!(target: "input", slot = index, connected = found, "a controller came or went");
            slot.connected = found;
            let bit = 1 << index;
            if found {
                CONNECTED.fetch_or(bit, Ordering::Relaxed);
            } else {
                CONNECTED.fetch_and(!bit, Ordering::Relaxed);
            }
        }
        if !found {
            slot.next_probe = Some(now + PROBE);
            continue;
        }
        let gamepad = state.Gamepad;
        merged = merged.merged(pad::from_xinput(
            gamepad.wButtons.0,
            [gamepad.bLeftTrigger, gamepad.bRightTrigger],
            [
                gamepad.sThumbLX,
                gamepad.sThumbLY,
                gamepad.sThumbRX,
                gamepad.sThumbRY,
            ],
        ));
    }
    merged
}

/// Runs the connected controllers' motors: `low` and `high` frequency from
/// 0 to 1.
pub(crate) fn rumble(low: f32, high: f32) {
    let connected = CONNECTED.load(Ordering::Relaxed);
    let vibration = XINPUT_VIBRATION {
        wLeftMotorSpeed: speed(low),
        wRightMotorSpeed: speed(high),
    };
    for slot in (0_u32..4).filter(|slot| connected & (1 << slot) != 0) {
        let _ = unsafe { XInputSetState(slot, &raw const vibration) };
    }
}

/// A motor's speed for `level`, 0 to 1.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a level clamped to 0 to 1, scaled into 16 bits"
)]
fn speed(level: f32) -> u16 {
    (level.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16
}

/// Whether the key with virtual-key code `key` is down.
fn held(key: u16) -> bool {
    let state = unsafe { GetAsyncKeyState(i32::from(key)) };
    state < 0
}

/// Whether the window with the focus is one of the game's process.
fn focused() -> bool {
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() {
        return false;
    }
    let mut process = 0;
    let _ = unsafe { GetWindowThreadProcessId(window, Some(&raw mut process)) };
    process == unsafe { GetCurrentProcessId() }
}

/// The thread's window that takes messages only, with the mouse's raw
/// input sent to it wherever the focus is; `None`, logged, when it cannot
/// be made.
fn window() -> Option<HWND> {
    let made = make_window();
    if let Err(error) = &made {
        tracing::warn!(target: "input", %error, "no raw mouse input; the mouse does not move the right stick");
    }
    made.ok()
}

/// Makes the window [`window`] describes.
///
/// # Errors
///
/// Returns the error of the step that failed.
fn make_window() -> windows::core::Result<HWND> {
    let instance = unsafe { GetModuleHandleW(None) }?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(procedure),
        hInstance: instance.into(),
        lpszClassName: w!("RavanaInput"),
        ..WNDCLASSW::default()
    };
    if unsafe { RegisterClassW(&raw const class) } == 0 {
        return Err(windows::core::Error::from_thread());
    }
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("RavanaInput"),
            None,
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
    }?;
    let device = RAWINPUTDEVICE {
        usUsagePage: MOUSE_USAGE.0,
        usUsage: MOUSE_USAGE.1,
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: window,
    };
    let size = u32::try_from(size_of::<RAWINPUTDEVICE>()).unwrap_or(0);
    unsafe { RegisterRawInputDevices(&[device], size) }?;
    Ok(window)
}

/// The window's procedure: what Windows does for any window.
unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Handles the thread's messages for `wait`; the mouse's motion in that
/// time, right and down.
fn pump(window: HWND, wait: Duration) -> (i32, i32) {
    let deadline = Instant::now() + wait;
    let mut motion = (0, 0);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return motion;
        }
        let milliseconds = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).max(1);
        let _ = unsafe { MsgWaitForMultipleObjects(None, false, milliseconds, QS_ALLINPUT) };
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&raw mut message, Some(window), 0, 0, PM_REMOVE) }.as_bool() {
            if message.message == WM_INPUT {
                let (x, y) = moved(message.lParam);
                motion = (motion.0.saturating_add(x), motion.1.saturating_add(y));
            }
            let _ = unsafe { DispatchMessageW(&raw const message) };
        }
    }
}

/// How far the mouse report `input` says the mouse moved; nothing for
/// other reports.
fn moved(input: LPARAM) -> (i32, i32) {
    let handle = HRAWINPUT(std::ptr::with_exposed_provenance_mut(
        input.0.cast_unsigned(),
    ));
    let mut raw = RAWINPUT::default();
    let mut size = u32::try_from(size_of::<RAWINPUT>()).unwrap_or(0);
    let header = u32::try_from(size_of::<RAWINPUTHEADER>()).unwrap_or(0);
    let read = unsafe {
        GetRawInputData(
            handle,
            RID_INPUT,
            Some((&raw mut raw).cast()),
            &raw mut size,
            header,
        )
    };
    if read == u32::MAX || raw.header.dwType != RIM_TYPEMOUSE.0 {
        return (0, 0);
    }
    let mouse = unsafe { raw.data.mouse };
    if mouse.usFlags.0 & ABSOLUTE != 0 {
        return (0, 0);
    }
    (mouse.lLastX, mouse.lLastY)
}
