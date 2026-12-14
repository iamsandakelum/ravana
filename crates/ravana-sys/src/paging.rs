//! How hard the PC pages: the pages Windows reads from disk a second for
//! every process, from the performance counter `\Memory\Pages Input/sec`,
//! whose query gives a rate once two samples stand. Under the
//! compatibility layer the counter is asked for only where the layer has
//! the calls.

use std::sync::{Mutex, PoisonError};

use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW,
    PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows::core::{HSTRING, PCWSTR};

/// The counter of the pages read from disk a second, by its English name.
const PAGES_INPUT: &str = r"\Memory\Pages Input/sec";

/// The functions the counter is read with.
const CALLS: [&str; 5] = [
    "PdhOpenQueryW",
    "PdhAddEnglishCounterW",
    "PdhCollectQueryData",
    "PdhGetFormattedCounterValue",
    "PdhCloseQuery",
];

/// The counter's query, as the first ask found it.
#[derive(Debug, Clone, Copy)]
enum Opened {
    /// Not asked for yet.
    Not,
    /// Refused.
    Refused,
    /// Open: the query's and its counter's handles.
    Open(usize, usize),
}

/// The counter's query, opened the first time asked.
static OPENED: Mutex<Opened> = Mutex::new(Opened::Not);

/// The pages Windows read from disk a second, for every process, since the
/// last ask, or since the query was opened at the first; none where the
/// counter cannot be read, under the layer where it leaves the calls
/// unimplemented, or where the performance counters are off.
pub fn pages_read_per_second() -> Option<f64> {
    let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    if matches!(*opened, Opened::Not) {
        *opened = open().map_or(Opened::Refused, |(query, counter)| {
            Opened::Open(query, counter)
        });
    }
    let Opened::Open(query, counter) = *opened else {
        return None;
    };
    let query = PDH_HQUERY(std::ptr::with_exposed_provenance_mut(query));
    let counter = PDH_HCOUNTER(std::ptr::with_exposed_provenance_mut(counter));
    if unsafe { PdhCollectQueryData(query) } != 0 {
        return None;
    }
    let mut value = PDH_FMT_COUNTERVALUE::default();
    let read =
        unsafe { PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE, None, &raw mut value) };
    (read == 0 && value.CStatus == 0).then_some(unsafe { value.Anonymous.doubleValue })
}

/// The counter's query, its first sample taken, as the query's and the
/// counter's handles; none where refused.
fn open() -> Option<(usize, usize)> {
    if !CALLS.iter().all(|&name| crate::layer::callable(name)) {
        return None;
    }
    let mut query = PDH_HQUERY(std::ptr::null_mut());
    if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &raw mut query) } != 0 {
        return None;
    }
    let mut counter = PDH_HCOUNTER(std::ptr::null_mut());
    let name = HSTRING::from(PAGES_INPUT);
    let added = unsafe { PdhAddEnglishCounterW(query, &name, 0, &raw mut counter) };
    if added != 0 || unsafe { PdhCollectQueryData(query) } != 0 {
        let _ = unsafe { PdhCloseQuery(query) };
        return None;
    }
    Some((query.0.expose_provenance(), counter.0.expose_provenance()))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::pages_read_per_second;

    /// The pages read from disk a second are read on Windows, never fewer
    /// than none; under the layer they may not be known.
    #[test]
    fn pages_read_are_read() {
        let first = pages_read_per_second();
        std::thread::sleep(Duration::from_millis(250));
        let second = pages_read_per_second();
        if crate::layer::layered() {
            return;
        }
        for read in [first, second] {
            assert!(read.is_some_and(|read| read >= 0.0), "{read:?}");
        }
    }
}
