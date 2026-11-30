//! Where the game's textures live on the PC. A thread of its own wakes when
//! Windows changes the card's budget, and at least once a second, to ask
//! the card's figures and sample what holds memory.

use std::sync::Once;
use std::time::Duration;

use windows::Win32::System::Threading::WaitForSingleObject;

/// Milliseconds the thread waits for word of the budget between samples.
const SAMPLE_MS: u32 = 1000;

/// Starts the residency thread, once.
pub(crate) fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana residency"))
            .spawn(run);
        if let Err(error) = spawned {
            tracing::warn!(target: "d3d12", %error, "no thread to follow the card's memory");
        }
    });
}

/// The residency thread: waits for word of the budget, or a second, then
/// asks the card's figures and samples what holds memory.
fn run() {
    let event = crate::budget::watch();
    loop {
        match event {
            Some(event) => {
                let _ = unsafe { WaitForSingleObject(event, SAMPLE_MS) };
            }
            None => std::thread::sleep(Duration::from_millis(u64::from(SAMPLE_MS))),
        }
        crate::budget::fresh();
        crate::ledger::sample();
    }
}
