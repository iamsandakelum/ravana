//! UTF-16 conversions for Windows APIs.

/// `text` as a NUL-terminated UTF-16 string.
pub(crate) fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The UTF-16 text in `units` up to its first NUL (or its end), as a String.
pub(crate) fn from_wide(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(units.get(..end).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::{from_wide, to_wide};

    /// A round trip keeps the text and stops at the terminator.
    #[test]
    fn round_trip() {
        let wide = to_wide("Ravana");
        assert_eq!(wide.last(), Some(&0));
        assert_eq!(from_wide(&wide), "Ravana");
        assert_eq!(from_wide(&[0x52, 0x61]), "Ra");
    }
}
