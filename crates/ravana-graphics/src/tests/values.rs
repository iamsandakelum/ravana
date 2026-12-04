//! Spec 08 cases 8.14 and 8.15: GPU times written in pairs with the load
//! knob, and the values written when lists have run, with values of their
//! own.

use std::time::Duration;

use crate::queue::values::{Written, gpu_time, value_now, write};

/// Case 8.14: the end of a pair (bit 3 of its address clear) minus its
/// start (bit 3 set) is the load; with no load the start is the clock;
/// a load past the clock leaves the start at 1.
#[test]
fn gpu_time_pairs() {
    let (clock, load) = (7_000_000, 2_500_000);
    let end = gpu_time(0x4000, clock, load);
    let start = gpu_time(0x4008, clock, load);
    assert_eq!(end - start, load);
    assert_eq!(gpu_time(0x4008, clock, 0), clock);
    assert_eq!(gpu_time(0x18, 3, 50), 1);
}

/// Case 8.15: a plain value written in four bytes keeps its low ones and
/// leaves the rest of the word; written in eight it is whole; a GPU-clock
/// value written 3 ms after another is larger; a write to address 0 is
/// left out; the flags choose what a 64-bit write stores.
#[test]
fn values_written() {
    let mut word = [0xAAAA_AAAA_AAAA_AAAA_u64];
    let address = word.as_mut_ptr().expose_provenance();
    unsafe { write(address, 4, Written::Plain(0x0000_0007_0000_0009)) };
    assert_eq!(word[0], 0xAAAA_AAAA_0000_0009);
    unsafe { write(address, 8, Written::Plain(0x0123_4567_89AB_CDEF)) };
    assert_eq!(word[0], 0x0123_4567_89AB_CDEF);
    let first = value_now(Written::GpuClock, 0x1000);
    std::thread::sleep(Duration::from_millis(3));
    assert!(value_now(Written::GpuClock, 0x1000) > first);
    unsafe { write(0, 8, Written::Plain(1)) };
    assert_eq!(Written::from_flags(1, 5), Written::GpuClock);
    assert_eq!(Written::from_flags(2, 5), Written::Counter);
    assert_eq!(Written::from_flags(6, 5), Written::Plain(5));
    assert!(value_now(Written::Counter, 0) > 0);
}
