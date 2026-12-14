//! The pipelines AMD's own driver failed to compile in two runs, left out
//! (`RAVANA_AMD_BAD_PIPELINES`, on; `0` builds them every run): the
//! compiler guard strikes a pipeline each run the driver fails inside its
//! compiler making it, and the strikes are kept in the folder of the
//! pipeline library under the driver's version and the translations'
//! fingerprint, so a new driver or new translations try every pipeline
//! again. A left-out pipeline is never made, by a run or a warm, and its
//! draws are dropped; the log says how many are left out at the first
//! look, and `ravana doctor` asks for a driver update where any are.

use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use ravana_core::struck::{Struck, file_in};
use ravana_core::switches::{Flag, Rule};
use ravana_d3d::probe::{Driver, driver_of};

/// Whether pipelines struck in two runs are left out on AMD's own driver:
/// on unless `0`.
static BAD_PIPELINES: Flag = Flag::new("RAVANA_AMD_BAD_PIPELINES", Rule::OnUnlessZero);

/// The run's strikes, read the first time they are asked for: none where
/// they are not kept.
static STRUCK: OnceLock<Option<Mutex<Struck>>> = OnceLock::new();

/// This run, as the strikes name it: the seconds since 1970 it started at
/// and its process.
fn run() -> u64 {
    static RUN: OnceLock<u64> = OnceLock::new();
    *RUN.get_or_init(|| {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        (seconds << 20) ^ u64::from(std::process::id())
    })
}

/// What the strikes are made under: the driver's version and the
/// translations' fingerprint; none without either.
fn under() -> Option<String> {
    let host = crate::host::made()?;
    let version = driver_of(host.adapter()?)?;
    let fingerprint = super::translation::translator()?.fingerprint().to_owned();
    Some(format!("{version} {fingerprint}"))
}

/// The file of strikes.
fn file() -> Option<std::path::PathBuf> {
    Some(file_in(&super::translation::cache_root()?))
}

/// The run's strikes: kept on an AMD card with AMD's own driver unless
/// `RAVANA_AMD_BAD_PIPELINES` is `0`, read once and told.
fn struck() -> Option<&'static Mutex<Struck>> {
    STRUCK
        .get_or_init(|| {
            if !BAD_PIPELINES.on() || !crate::host::amd_card() || Driver::running() != Driver::Own
            {
                return None;
            }
            let under = under()?;
            let text = std::fs::read_to_string(file()?).unwrap_or_default();
            let read = Struck::parse(&text).under(&under);
            let left_out = read.left_out_count();
            if left_out > 0 {
                tracing::warn!(target: "pipelines", left_out, "pipelines AMD's driver failed to compile in two runs are left out until the driver or the translations change: update the driver (RAVANA_AMD_BAD_PIPELINES)");
            }
            Some(Mutex::new(read))
        })
        .as_ref()
}

/// Whether the pipeline `key` is left out: struck in two runs.
pub(crate) fn left_out(key: &str) -> bool {
    struck().is_some_and(|struck| {
        struck
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .left_out(key)
    })
}

/// Strikes the pipeline `key`, whose making the driver failed inside its
/// compiler, once this run, and keeps the strikes.
pub(crate) fn strike(key: &str) {
    let (Some(struck), Some(file)) = (struck(), file()) else {
        return;
    };
    let mut held = struck.lock().unwrap_or_else(PoisonError::into_inner);
    if held.strike(key, run()) {
        let written = std::fs::write(&file, held.text());
        if let Err(error) = written {
            tracing::warn!(target: "pipelines", %error, "the pipelines AMD's driver failed on could not be kept");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{left_out, run, strike};

    /// On a card that is not AMD's a strike keeps nothing and no pipeline is
    /// left out; a run's number stays the same through it.
    #[test]
    fn other_cards_keep_no_strikes() {
        let key = "0123456789abcdef0123456789abcdef";
        let first = run();
        if !crate::host::amd_card() {
            strike(key);
            assert!(!left_out(key));
        }
        assert_eq!(run(), first);
    }
}
