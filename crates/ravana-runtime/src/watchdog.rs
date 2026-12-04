//! The game's hang watchdog, told to quit. A thread of the game ends the
//! process when its main loop has not ticked for 30 one-second ticks, by
//! writing to address 0 (`+0x23cf683`). On a PC a stall that ends by
//! itself, a long pipeline build or a scene streaming in while frames are
//! slow, is not a hang, and the game ending there leaves the player at a
//! crash. Bit 0 of the byte at `+0x71b6340` is the watchdog's quit flag:
//! set, its thread leaves before it counts. It is set only in the build the
//! trap was found in, checked by the trap's own bytes, and set again every
//! half second, as the game may clear it while it starts.
//! `RAVANA_TITLE_WATCHDOG=1` leaves the watchdog alone.

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use ravana_core::switches::{Flag, Rule};

use crate::image::LoadedImage;

/// Where the watchdog writes to address 0.
const TRAP: u32 = 0x23C_F683;

/// The trap's bytes in the known build: `mov dword [0], 0x4d8bd421`.
const TRAP_BYTES: [u8; 11] = [
    0xC7, 0x04, 0x25, 0x00, 0x00, 0x00, 0x00, 0x21, 0xD4, 0x8B, 0x4D,
];

/// The byte whose bit 0 tells the watchdog's thread to quit.
const QUIT: u32 = 0x71B_6340;

/// Leaves the title's hang watchdog alone when `1`.
static TITLE_WATCHDOG: Flag = Flag::new("RAVANA_TITLE_WATCHDOG", Rule::OnlyIfOne);

/// How often the quit flag is set again.
const EVERY: Duration = Duration::from_millis(500);

/// Tells the watchdog of the game in `image` to quit, when the image is the
/// build it was found in and the launcher has not asked to keep it.
pub(crate) fn quiet(image: LoadedImage) {
    if TITLE_WATCHDOG.on() {
        return;
    }
    let span = image.span();
    let trap = image.address(TRAP);
    if !span.contains(&(trap + TRAP_BYTES.len() - 1)) || !span.contains(&image.address(QUIT)) {
        tracing::info!(target: "runtime", "the game's image is smaller than the known build's; its hang watchdog is left alone");
        return;
    }
    let found = unsafe {
        std::slice::from_raw_parts(
            std::ptr::with_exposed_provenance::<u8>(trap),
            TRAP_BYTES.len(),
        )
    };
    if found != TRAP_BYTES {
        tracing::info!(target: "runtime", "the game's hang watchdog is not where the known build has it; it is left alone");
        return;
    }
    let flag = image.address(QUIT);
    let started = std::thread::Builder::new()
        .name(String::from("ravana watchdog quiet"))
        .spawn(move || {
            let byte = unsafe { &*std::ptr::with_exposed_provenance::<AtomicU8>(flag) };
            loop {
                byte.fetch_or(1, Ordering::SeqCst);
                std::thread::sleep(EVERY);
            }
        });
    match started {
        Ok(_) => {
            tracing::info!(target: "runtime", "the game's 30-second hang watchdog is told to quit, so a long stall is not ended as a crash (RAVANA_TITLE_WATCHDOG=1 keeps it)");
        }
        Err(error) => {
            tracing::warn!(target: "runtime", %error, "the game's hang watchdog could not be told to quit");
        }
    }
}
