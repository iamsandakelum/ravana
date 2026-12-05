//! Spec 03's waits a list's own writes meet, with values of our own.

use super::ValueWait;
use crate::list::host::Deferred;
use crate::queue::values::Written;

/// A wait for the 64 bits at `address` to equal `reference`.
const fn equal(address: u64, reference: u64) -> ValueWait {
    ValueWait {
        address,
        compare: 3,
        reference,
        wide: true,
    }
}

/// A write of `bytes` bytes of `value` at `address`.
const fn write(address: usize, bytes: usize, value: u64) -> Deferred {
    Deferred {
        address,
        bytes,
        written: Written::Plain(value),
    }
}

/// The last write over a wait's place decides: exactly there, at least as
/// wide, with a value that meets it, met; another value, part of the
/// place, too narrow or a clock, not met; nothing over it, unknown. A
/// wait for 32 bits looks at the low half of a wider write.
#[test]
fn the_last_write_over_a_wait_decides() {
    let wait = equal(0x1000, 5);
    let five = write(0x1000, 8, 5);
    let six = write(0x1000, 8, 6);
    assert_eq!(wait.left_by(&[five]), Some(true));
    assert_eq!(wait.left_by(&[five, six]), Some(false));
    assert_eq!(wait.left_by(&[six, five]), Some(true));
    assert_eq!(wait.left_by(&[five, write(0x1004, 4, 0)]), Some(false));
    assert_eq!(wait.left_by(&[write(0x1000, 4, 5)]), Some(false));
    let clock = Deferred {
        address: 0x1000,
        bytes: 8,
        written: Written::GpuClock,
    };
    assert_eq!(wait.left_by(&[clock]), Some(false));
    assert_eq!(wait.left_by(&[write(0x2000, 8, 5)]), None);
    assert_eq!(wait.left_by(&[]), None);
    let narrow = ValueWait {
        wide: false,
        ..equal(0x1000, 5)
    };
    assert_eq!(
        narrow.left_by(&[write(0x1000, 8, 0x7_0000_0005)]),
        Some(true)
    );
}
