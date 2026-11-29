//! Throughput formatting with integer arithmetic.

use std::time::Duration;

/// `bytes` moved in `elapsed`, as gigabytes per second with one decimal.
pub(crate) fn gigabytes_per_second(bytes: usize, elapsed: Duration) -> String {
    let micros = elapsed.as_micros().max(1);
    let tenths = u128::try_from(bytes).unwrap_or(0) * 10 / micros / 1000;
    format!("{}.{} GB/s", tenths / 10, tenths % 10)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::gigabytes_per_second;

    /// One gigabyte in a tenth of a second is ten gigabytes per second.
    #[test]
    fn formats_rates() {
        assert_eq!(
            gigabytes_per_second(1_000_000_000, Duration::from_millis(100)),
            "10.0 GB/s"
        );
        assert_eq!(gigabytes_per_second(0, Duration::ZERO), "0.0 GB/s");
    }
}
