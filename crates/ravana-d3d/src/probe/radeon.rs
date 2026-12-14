//! AMD's Radeon chips by the PCI device ids their cards report: each
//! chip's Navi number, its graphics version as AMD's open-source drivers
//! number it, and its RDNA generation. Under the compatibility layer the
//! card's name, as its Vulkan driver gives it, names the chip too, which
//! serves for an id the table lacks. Processors' own graphics are not
//! among them. And which driver runs an AMD card's Direct3D 12 work.

use std::fmt;

/// A Radeon chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chip {
    /// Its Navi number, as 23 for Navi 23.
    pub navi: u8,
    /// Its graphics version, as 1032 for gfx1032.
    pub gfx: u16,
    /// Its RDNA generation, 1 to 4.
    pub rdna: u8,
}

/// Navi `navi`, graphics version `gfx`, of RDNA generation `rdna`.
const fn chip(navi: u8, gfx: u16, rdna: u8) -> Chip {
    Chip { navi, gfx, rdna }
}

/// The chips by the first and last device id each answers to. The first
/// range that holds an id names its chip, so Navi 33's laptop part, whose
/// id lies among Navi 23's, comes before them.
const CHIPS: [(u32, u32, Chip); 13] = [
    (0x7310, 0x731F, chip(10, 1010, 1)),
    (0x7340, 0x734F, chip(14, 1012, 1)),
    (0x7360, 0x736F, chip(12, 1011, 1)),
    (0x73A0, 0x73BF, chip(21, 1030, 2)),
    (0x73C0, 0x73DF, chip(22, 1031, 2)),
    (0x73F0, 0x73F0, chip(33, 1102, 3)),
    (0x73E0, 0x73FF, chip(23, 1032, 2)),
    (0x7420, 0x743F, chip(24, 1034, 2)),
    (0x7440, 0x745F, chip(31, 1100, 3)),
    (0x7460, 0x747F, chip(32, 1101, 3)),
    (0x7480, 0x749F, chip(33, 1102, 3)),
    (0x7550, 0x755F, chip(48, 1201, 4)),
    (0x7590, 0x759F, chip(44, 1200, 4)),
];

impl Chip {
    /// The chip whose cards report the PCI device id `id`; none for an id
    /// the table lacks.
    pub fn of_id(id: u32) -> Option<Self> {
        CHIPS
            .iter()
            .find(|&&(first, last, _)| (first..=last).contains(&id))
            .map(|&(_, _, chip)| chip)
    }

    /// The chip a card's name `name` names, as a Vulkan driver names it:
    /// `NAVI` and its number, or `GFX` and its graphics version, in any
    /// case; none where it names no chip the table holds.
    pub fn of_name(name: &str) -> Option<Self> {
        let upper = name.to_ascii_uppercase();
        let by = |word: &str, matches: fn(&Self, u32) -> bool| {
            number_after(&upper, word).and_then(|number| {
                CHIPS
                    .iter()
                    .map(|&(_, _, chip)| chip)
                    .find(|chip| matches(chip, number))
            })
        };
        by("NAVI", |chip, number| u32::from(chip.navi) == number)
            .or_else(|| by("GFX", |chip, number| u32::from(chip.gfx) == number))
    }

    /// The chip of a card whose PCI device id is `id` and whose name is
    /// `name`: by the id, else by the name.
    pub fn of(id: u32, name: &str) -> Option<Self> {
        Self::of_id(id).or_else(|| Self::of_name(name))
    }
}

impl fmt::Display for Chip {
    /// Writes its generation and name, as `RDNA 2, Navi 23`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "RDNA {}, Navi {}", self.rdna, self.navi)
    }
}

/// The number written right after an instance of `word` in `text`, the
/// first that has one; none where no instance does.
fn number_after(text: &str, word: &str) -> Option<u32> {
    text.match_indices(word).find_map(|(at, _)| {
        let rest = text.get(at + word.len()..)?;
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        rest.get(..digits)?.parse().ok()
    })
}

/// The driver that runs an AMD card's Direct3D 12 work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Driver {
    /// AMD's own driver for Windows, which compiles programs with a
    /// compiler of its own.
    Own,
    /// The D3D12-to-Vulkan layer, under the compatibility layer that runs
    /// Windows programs on Linux, on the card's Vulkan driver.
    Layer,
}

impl Driver {
    /// The driver in a process under the compatibility layer when
    /// `layered`, else on Windows.
    pub const fn of(layered: bool) -> Self {
        if layered { Self::Layer } else { Self::Own }
    }

    /// The driver in this process.
    pub fn running() -> Self {
        Self::of(ravana_sys::layer::layered())
    }

    /// The driver in words.
    pub const fn words(self) -> &'static str {
        match self {
            Self::Own => "AMD's own",
            Self::Layer => "the D3D12-to-Vulkan layer",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CHIPS, Chip, Driver, number_after};

    /// The generation of each id the plan names: RDNA 2 for the RX 6600
    /// and RX 6700 parts, 3 for the RX 7600M XT whose id lies among Navi
    /// 23's, the RX 7900 and RX 7600, 4 for the RX 9070 and RX 9060; none
    /// for an id the table lacks.
    #[test]
    fn generations_by_id() {
        let rdna = |id| Chip::of_id(id).map(|chip| chip.rdna);
        assert_eq!(rdna(0x73FF), Some(2));
        assert_eq!(rdna(0x73DF), Some(2));
        assert_eq!(rdna(0x73BF), Some(2));
        assert_eq!(rdna(0x743F), Some(2));
        assert_eq!(rdna(0x73F0), Some(3));
        assert_eq!(rdna(0x744C), Some(3));
        assert_eq!(rdna(0x747E), Some(3));
        assert_eq!(rdna(0x7480), Some(3));
        assert_eq!(rdna(0x7550), Some(4));
        assert_eq!(rdna(0x7590), Some(4));
        assert_eq!(rdna(0x731F), Some(1));
        assert_eq!(rdna(0x1234), None);
        assert_eq!(rdna(0x15BF), None);
        assert_eq!(Chip::of_id(0x73EF).map(|chip| chip.navi), Some(23));
        assert_eq!(Chip::of_id(0x73F0).map(|chip| chip.navi), Some(33));
        assert_eq!(Chip::of_id(0x73FF).map(|chip| chip.gfx), Some(1032));
    }

    /// No two ranges but Navi 33's laptop id overlap, each range runs
    /// forwards, and each Navi number keeps one graphics version and one
    /// generation.
    #[test]
    fn ranges_are_whole() {
        for (index, &(first, last, chip)) in CHIPS.iter().enumerate() {
            assert!(first <= last, "{chip}");
            for &(other_first, other_last, other) in &CHIPS[index + 1..] {
                let overlaps = first <= other_last && other_first <= last;
                let laptop = (first, last) == (0x73F0, 0x73F0);
                assert!(!overlaps || laptop, "{chip} and {other}");
                if chip.navi == other.navi {
                    assert_eq!((chip.gfx, chip.rdna), (other.gfx, other.rdna));
                }
            }
        }
    }

    /// A Vulkan driver's card name names the chip by its Navi number or its
    /// graphics version, in any case; a marketing name alone names none.
    #[test]
    fn chips_by_name() {
        let named = |name| Chip::of_name(name);
        assert_eq!(
            named("AMD Radeon RX 6600 XT (ABCD NAVI23)").map(|chip| chip.rdna),
            Some(2)
        );
        assert_eq!(
            named("AMD Radeon RX 9070 XT (ABCD GFX1201)").map(|chip| chip.navi),
            Some(48)
        );
        assert_eq!(
            named("amd radeon (navi31)").map(|chip| chip.gfx),
            Some(1100)
        );
        assert_eq!(named("AMD Radeon RX 6600 XT"), None);
        assert_eq!(named("NAVI99"), None);
        assert_eq!(named("GFX"), None);
        assert_eq!(
            Chip::of(0x1234, "AMD Radeon RX 7600 (NAVI33)").map(|chip| chip.rdna),
            Some(3)
        );
        assert_eq!(
            Chip::of(0x73FF, "AMD Radeon (NAVI31)").map(|chip| chip.navi),
            Some(23)
        );
        assert_eq!(number_after("NAVI NAVI23", "NAVI"), Some(23));
        assert_eq!(
            Chip::of_id(0x73FF).map(|chip| chip.to_string()).as_deref(),
            Some("RDNA 2, Navi 23")
        );
    }

    /// The driver is AMD's own on Windows and the D3D12-to-Vulkan layer
    /// under the compatibility layer.
    #[test]
    fn drivers() {
        assert_eq!(Driver::of(false), Driver::Own);
        assert_eq!(Driver::of(true), Driver::Layer);
        assert_eq!(Driver::running(), Driver::of(ravana_sys::layer::layered()));
        assert_ne!(Driver::Own.words(), Driver::Layer.words());
    }
}
