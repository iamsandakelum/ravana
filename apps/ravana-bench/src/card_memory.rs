//! The card memory a process holds, read from outside it through the
//! performance counters Windows keeps per process and card (`GPU Process
//! Memory`): the card's own memory (`Dedicated Usage`) and the PC's memory
//! the card reaches for it (`Shared Usage`), each summed over every card the
//! process uses.

use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW,
};
use windows::core::{PCWSTR, w};

/// The counter of the card's own memory, every process and card.
const DEDICATED: PCWSTR = w!("\\GPU Process Memory(*)\\Dedicated Usage");

/// The counter of the PC's memory held for the card, every process and card.
const SHARED: PCWSTR = w!("\\GPU Process Memory(*)\\Shared Usage");

/// How many times a read is tried when processes come and go between asking
/// for its size and reading it.
const TRIES: usize = 3;

/// The highest status of a value that holds data.
const VALID: u32 = 1;

/// An open query of both counters.
pub(crate) struct CardMemory {
    /// The query.
    query: PDH_HQUERY,
    /// The card's own memory.
    dedicated: PDH_HCOUNTER,
    /// The PC's memory held for the card.
    shared: PDH_HCOUNTER,
}

impl CardMemory {
    /// Opens the query; none where Windows does not keep the counters.
    pub(crate) fn open() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &raw mut query) } != 0 {
            return None;
        }
        let mut opened = Self {
            query,
            dedicated: PDH_HCOUNTER::default(),
            shared: PDH_HCOUNTER::default(),
        };
        let dedicated =
            unsafe { PdhAddEnglishCounterW(query, DEDICATED, 0, &raw mut opened.dedicated) };
        let shared = unsafe { PdhAddEnglishCounterW(query, SHARED, 0, &raw mut opened.shared) };
        (dedicated == 0 && shared == 0).then_some(opened)
    }

    /// The bytes of the card's own memory and of the PC's memory held for the
    /// card by the process with Windows id `id`; zero where it holds none or
    /// the counters do not answer.
    pub(crate) fn of(&self, id: u32) -> [u64; 2] {
        if id == 0 || unsafe { PdhCollectQueryData(self.query) } != 0 {
            return [0, 0];
        }
        [self.dedicated, self.shared].map(|counter| owned(&values(counter), id))
    }
}

impl Drop for CardMemory {
    /// Closes the query and its counters.
    fn drop(&mut self) {
        let _ = unsafe { PdhCloseQuery(self.query) };
    }
}

/// Every instance of `counter` at the last collection, as its name and
/// value; empty where the counter does not answer.
fn values(counter: PDH_HCOUNTER) -> Vec<(String, u64)> {
    for _ in 0..TRIES {
        let (mut size, mut count) = (0_u32, 0_u32);
        let asked = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_LARGE,
                &raw mut size,
                &raw mut count,
                None,
            )
        };
        if asked != PDH_MORE_DATA {
            return Vec::new();
        }
        let items = usize::try_from(size)
            .unwrap_or(0)
            .div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>());
        let mut buffer = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); items];
        let read = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_LARGE,
                &raw mut size,
                &raw mut count,
                Some(buffer.as_mut_ptr()),
            )
        };
        if read == PDH_MORE_DATA {
            continue;
        }
        if read != 0 {
            return Vec::new();
        }
        return buffer
            .iter()
            .take(usize::try_from(count).unwrap_or(0))
            .filter(|item| item.FmtValue.CStatus <= VALID)
            .map(|item| {
                let name = unsafe { item.szName.to_string() }.unwrap_or_default();
                let value = unsafe { item.FmtValue.Anonymous.largeValue };
                (name, u64::try_from(value).unwrap_or(0))
            })
            .collect();
    }
    Vec::new()
}

/// The sum of `values` over the instances of the process with Windows id
/// `id`, named `pid_<id>_luid_<card>_phys_<n>`.
fn owned(values: &[(String, u64)], id: u32) -> u64 {
    let prefix = format!("pid_{id}_");
    values
        .iter()
        .filter(|(name, _)| name.starts_with(&prefix))
        .map(|&(_, value)| value)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::{CardMemory, owned};

    /// A process's figure sums its instances on every card and takes none of
    /// a process whose id only starts with the same digits; the counters open
    /// on Windows, and a process id of 0 reads as nothing.
    #[test]
    fn sums_the_instances_of_one_process() {
        let values = [
            (
                String::from("pid_12_luid_0x00000000_0x00014F2A_phys_0"),
                3 << 20,
            ),
            (
                String::from("pid_12_luid_0x00000000_0x00014B2F_phys_0"),
                1 << 20,
            ),
            (
                String::from("pid_123_luid_0x00000000_0x00014F2A_phys_0"),
                7 << 20,
            ),
        ];
        assert_eq!(owned(&values, 12), 4 << 20);
        assert_eq!(owned(&values, 123), 7 << 20);
        assert_eq!(owned(&values, 1), 0);
        let card = CardMemory::open();
        assert!(card.is_some());
        assert_eq!(card.map(|card| card.of(0)), Some([0, 0]));
    }
}
