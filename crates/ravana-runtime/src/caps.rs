//! Caps that hold the game as a PC with less memory would, for test runs
//! that stand in for a 16 GB PC on a larger one: a hard most for the
//! working set, `RAVANA_WS_CAP_MB`, which Windows keeps by taking the
//! oldest pages out as a smaller PC's memory would; and a most for the
//! process's commit, `RAVANA_COMMIT_CAP_MB`, past which an allocation
//! fails as it would there. Neither is set unless asked, and both are put
//! in place at the start, before the game's memory is made; under the
//! compatibility layer they are left to Linux, which is said.

use ravana_core::switches::Number;

/// The working set's hard most in MiB, none unless set.
static WS_CAP_MB: Number = Number::new("RAVANA_WS_CAP_MB");

/// The process's commit's most in MiB, none unless set.
static COMMIT_CAP_MB: Number = Number::new("RAVANA_COMMIT_CAP_MB");

/// Puts in place the caps the switches ask for, each said with its
/// mebibytes, or with why it is not.
pub(crate) fn apply() {
    let mib_of = |switch: &Number| {
        switch
            .get()
            .and_then(|mib| u64::try_from(mib).ok())
            .filter(|&mib| mib > 0)
    };
    if let Some(mib) = mib_of(&WS_CAP_MB) {
        match ravana_sys::process::cap_working_set(mib << 20) {
            Ok(()) => {
                tracing::info!(target: "host", mib, "the working set is held as on a PC with less memory");
            }
            Err(error) => {
                tracing::warn!(target: "host", mib, %error, "the working set is not held");
            }
        }
    }
    if let Some(mib) = mib_of(&COMMIT_CAP_MB) {
        match ravana_sys::process::cap_commit(mib << 20) {
            Ok(()) => {
                tracing::info!(target: "host", mib, "the commit is held as on a PC with less memory and page file");
            }
            Err(error) => {
                tracing::warn!(target: "host", mib, %error, "the commit is not held");
            }
        }
    }
}
