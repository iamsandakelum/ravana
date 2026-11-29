//! Byte count formatting.

/// Bytes in one gibibyte.
const GIB: u128 = 1 << 30;

/// A byte count in gibibytes with one decimal, rounded to nearest, such as
/// "31.6 GiB".
pub(crate) fn gib(bytes: u64) -> String {
    let tenths = (u128::from(bytes) * 10 + GIB / 2) / GIB;
    format!("{}.{} GiB", tenths / 10, tenths % 10)
}

#[cfg(test)]
mod tests {
    use super::gib;

    /// Whole, fractional and zero quantities format as expected.
    #[test]
    fn formats_gibibytes() {
        assert_eq!(gib(0), "0.0 GiB");
        assert_eq!(gib(8 << 30), "8.0 GiB");
        assert_eq!(gib(33_929_000_000), "31.6 GiB");
    }
}
