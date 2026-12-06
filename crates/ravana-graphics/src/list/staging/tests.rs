//! The cap on lead-ins' staging on the card: the switch's number read as
//! bytes, and when bytes held pass it.

use super::{bytes_of, passed};

/// The cap is 256 MiB unless the switch sets another whole number, off
/// at 0 or less, and its MiB saturate rather than wrap.
#[test]
fn the_cap_is_a_whole_number_of_mib_above_nothing() {
    assert_eq!(bytes_of(None), Some(256 << 20));
    assert_eq!(bytes_of(Some(0)), None);
    assert_eq!(bytes_of(Some(-256)), None);
    assert_eq!(bytes_of(Some(1)), Some(1 << 20));
    assert_eq!(bytes_of(Some(256)), Some(256 << 20));
    assert_eq!(bytes_of(Some(i64::MAX)), Some(u64::MAX));
}

/// Bytes held and those about to be staged pass the cap only above it,
/// never wrapping past the top.
#[test]
fn bytes_pass_the_cap_only_above_it() {
    let cap = 256 << 20;
    assert!(!passed(cap, 0, 0));
    assert!(!passed(cap, cap, 0));
    assert!(passed(cap, cap + 1, 0));
    assert!(!passed(cap, 200 << 20, 56 << 20));
    assert!(passed(cap, 200 << 20, (56 << 20) + 1));
    assert!(passed(cap, u64::MAX, u64::MAX));
}
