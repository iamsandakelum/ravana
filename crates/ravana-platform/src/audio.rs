//! The audio modules of Ravana's table: the console's audio coprocessor
//! and its memory (`acphal.dll`), its Opus decoder and sample-rate
//! converter (`xapu.dll`) and its DSP (`chad.dll`), served by main's
//! audio crate as main serves them, each by the names the game imports.

/// The coprocessor's functions.
const ACPHAL: [&str; 9] = [
    "ApuCreateHeap",
    "ApuAlloc",
    "ApuFree",
    "ApuMapVirtualAddress",
    "ApuMapApuAddress",
    "ApuIsVirtualAddressValid",
    "AcpHalAllocateShapeContexts",
    "AcpHalReleaseShapeContexts",
    "AcpHalCreate",
];

/// The decoder's functions.
const XAPU: [&str; 5] = [
    "XApuConnect",
    "XApuDisconnect",
    "XApuEnqueueCommand",
    "XApuDequeueResult",
    "XApuGetResultCount",
];

/// The DSP's functions.
const CHAD: [&str; 5] = [
    "XDspConnectWithMaximumStreamLimit",
    "XDspDisconnect",
    "XDspActivate",
    "XDspDeactivate",
    "XDspSubmitCommand",
];

/// The exports of `dll` among `names` the audio crate serves.
fn served(dll: &str, names: &[&'static str]) -> Vec<(&'static str, usize)> {
    names
        .iter()
        .filter_map(|&name| Some((name, ravana_audio::find(dll, name)?)))
        .collect()
}

/// `acphal.dll`'s exports.
pub fn acphal() -> Vec<(&'static str, usize)> {
    served("acphal.dll", &ACPHAL)
}

/// `xapu.dll`'s exports.
pub fn xapu() -> Vec<(&'static str, usize)> {
    served("xapu.dll", &XAPU)
}

/// `chad.dll`'s exports.
pub fn chad() -> Vec<(&'static str, usize)> {
    served("chad.dll", &CHAD)
}

#[cfg(test)]
mod tests {
    use crate::imports::{self, PassThrough, Provenance};

    /// Every audio function the game imports binds to Ravana's, through the
    /// table, and an unknown one stays missing.
    #[test]
    fn audio_imports_bind_to_ravana() {
        for (dll, names) in [
            ("acphal.dll", &super::ACPHAL[..]),
            ("xapu.dll", &super::XAPU[..]),
            ("chad.dll", &super::CHAD[..]),
        ] {
            for name in names {
                assert_eq!(
                    imports::classify(dll, name, PassThrough::Default),
                    Provenance::Ravana,
                    "{dll}!{name}"
                );
            }
        }
        assert_eq!(
            imports::classify("acphal.dll", "ApuNothingLikeThis", PassThrough::Default),
            Provenance::Missing
        );
    }
}
