//! The PC itself as its firmware names it: maker, family, model and the kind
//! of case, as Windows copies them from the SMBIOS tables.

use crate::registry::{read_dword, read_string};

/// Where Windows keeps the firmware's description of the PC.
const FIRMWARE: &str = r"HARDWARE\DESCRIPTION\System\BIOS";

/// SMBIOS chassis types of cases with a display of their own: portable,
/// laptop, notebook, hand-held, all-in-one, sub-notebook, tablet,
/// convertible and detachable.
const WITH_PANEL: [u32; 9] = [8, 9, 10, 11, 13, 14, 30, 31, 32];

/// The PC as its firmware names it; what the firmware leaves out is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Machine {
    /// The maker, such as `ASUSTeK COMPUTER INC.`.
    pub maker: String,
    /// The product family, such as `ROG Strix G16`.
    pub family: String,
    /// The product name, such as `ROG Strix G16 G615JPR_G615JPR`.
    pub product: String,
    /// The SMBIOS chassis type, such as 10 for a notebook.
    pub chassis: Option<u32>,
}

impl Machine {
    /// Whether its case has a display of its own.
    pub fn has_panel(&self) -> bool {
        self.chassis
            .is_some_and(|chassis| WITH_PANEL.contains(&chassis))
    }
}

/// This PC.
pub fn machine() -> Machine {
    let text = |name| read_string(FIRMWARE, name).map_or_default(|value| value.trim().to_owned());
    Machine {
        maker: text("SystemManufacturer"),
        family: text("SystemFamily"),
        product: text("SystemProductName"),
        chassis: read_dword(FIRMWARE, "EnclosureType"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Machine, machine};

    /// Laptops, tablets and all-in-ones have a panel; towers and unknown
    /// cases do not.
    #[test]
    fn tells_cases_with_panels() {
        let case = |chassis| Machine {
            chassis,
            ..Machine::default()
        };
        assert!(case(Some(10)).has_panel());
        assert!(case(Some(13)).has_panel());
        assert!(!case(Some(3)).has_panel());
        assert!(!case(None).has_panel());
    }

    /// This PC's firmware names its maker.
    #[test]
    fn names_this_pc() {
        let this = machine();
        assert_ne!(this.maker, "");
        assert_eq!(this.maker, this.maker.trim());
    }
}
