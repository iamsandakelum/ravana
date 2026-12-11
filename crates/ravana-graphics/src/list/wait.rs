//! Waits a list records for a value in memory: on the console the queue
//! runs the list up to the wait, stands there until memory holds a value
//! that meets it, and runs on. A wait is met at address 0, at memory that
//! cannot be read, or when the value there compares with the reference
//! as asked (a 32-bit wait compares the low halves); an unknown
//! comparison counts as met. With `RAVANA_WAIT_ASK=1`, memory the game
//! has not mapped meets it too: none that book views show, nor any that
//! Windows has readable.

use ravana_core::switches::{Flag, Rule};

/// Whether memory the game has not mapped meets a wait.
static WAIT_ASK: Flag = Flag::new("RAVANA_WAIT_ASK", Rule::OnlyIfOne);

/// A wait for a value in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValueWait {
    /// Where the value lies.
    pub address: u64,
    /// How it compares with the reference: 1 never, 2 less, 3 equal, 4 less
    /// or equal, 5 greater, 6 not equal, 7 greater or equal, any other
    /// always.
    pub compare: u32,
    /// The reference.
    pub reference: u64,
    /// Whether the value has 64 bits, else 32.
    pub wide: bool,
}

/// Whether `value` compares with `reference` as `compare` asks.
pub const fn compares(value: u64, compare: u32, reference: u64) -> bool {
    match compare {
        1 => false,
        2 => value < reference,
        3 => value == reference,
        4 => value <= reference,
        5 => value > reference,
        6 => value != reference,
        7 => value >= reference,
        _ => true,
    }
}

impl ValueWait {
    /// Whether the writes `values`, done in order once their lists have
    /// run, leave the wait's place holding a value that meets it, as the
    /// last of them over the place decides: true when it writes the place
    /// exactly, at least as wide, a value that meets the wait; false when
    /// it writes anything else there; none when none writes there.
    pub fn left_by(&self, values: &[crate::list::host::Deferred]) -> Option<bool> {
        let width = if self.wide { 8 } else { 4 };
        let place = (self.address, self.address.saturating_add(width));
        let span = |write: &crate::list::host::Deferred| {
            let from = u64::try_from(write.address).unwrap_or(u64::MAX);
            (
                from,
                from.saturating_add(u64::try_from(write.bytes).unwrap_or(0)),
            )
        };
        let last = values.iter().rev().find(|write| {
            let (from, to) = span(write);
            from < place.1 && place.0 < to
        })?;
        let (from, to) = span(last);
        let low = |value: u64| {
            if self.wide {
                value
            } else {
                value & u64::from(u32::MAX)
            }
        };
        let exact = from == place.0 && to >= place.1;
        Some(matches!(
            last.written,
            crate::queue::values::Written::Plain(value)
                if exact && compares(low(value), self.compare, low(self.reference))
        ))
    }

    /// Whether memory meets the wait now, or the flights in the air will
    /// once they have landed, spec 03 3.9: a queue standing at it then goes
    /// on, its work going to the card behind the flight that meets it.
    pub fn met_or_ahead(&self) -> bool {
        self.met() || super::flights::meets(self) == Some(true)
    }

    /// Whether memory meets the wait now.
    pub fn met(&self) -> bool {
        let Ok(address) = usize::try_from(self.address) else {
            return true;
        };
        if address == 0 {
            return true;
        }
        if WAIT_ASK.on() && !ravana_watch::hooks::mapped(address, if self.wide { 8 } else { 4 }) {
            return true;
        }
        let reference = if self.wide {
            self.reference
        } else {
            self.reference & u64::from(u32::MAX)
        };
        self.value_now()
            .is_none_or(|value| compares(value, self.compare, reference))
    }

    /// The value at the wait's place now, as wide as the wait; none at
    /// address 0 or where it cannot be read.
    pub fn value_now(&self) -> Option<u64> {
        let address = usize::try_from(self.address)
            .ok()
            .filter(|&address| address != 0)?;
        if self.wide {
            ravana_sys::probe::read_u64(address)
        } else {
            ravana_sys::probe::read_u32(address).map(u64::from)
        }
    }
}

#[cfg(test)]
mod tests;
