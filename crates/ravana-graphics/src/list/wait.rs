//! Waits a list records for a value in memory: on the console the queue
//! runs the list up to the wait, stands there until memory holds a value
//! that meets it, and runs on. A wait is met at address 0, at memory that
//! cannot be read, or when the value there compares with the reference
//! as asked (a 32-bit wait compares the low halves); an unknown
//! comparison counts as met. With `RAVANA_WAIT_ASK=1`, memory that is not
//! committed meets it too, asked of Windows first.

use ravana_core::switches::{Flag, Rule};

/// Whether memory that is not committed meets a wait.
static WAIT_ASK: Flag = Flag::new("RAVANA_WAIT_ASK", Rule::OnlyIfOne);

/// `MEM_COMMIT`, a region's state.
const COMMITTED: u32 = 0x1000;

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
        if WAIT_ASK.on()
            && ravana_sys::vm::query(address).is_ok_and(|region| region.state != COMMITTED)
        {
            return true;
        }
        let value = if self.wide {
            ravana_sys::probe::read_u64(address)
        } else {
            ravana_sys::probe::read_u32(address).map(u64::from)
        };
        let reference = if self.wide {
            self.reference
        } else {
            self.reference & u64::from(u32::MAX)
        };
        value.is_none_or(|value| compares(value, self.compare, reference))
    }
}
