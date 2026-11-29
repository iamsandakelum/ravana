//! Windows version from the registry.

use crate::registry::{read_dword, read_string};

/// The registry key that describes the installed Windows.
const CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

/// The first build number of Windows 11.
const WINDOWS_11_FIRST_BUILD: u32 = 22_000;

/// The installed Windows version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsVersion {
    /// The product name, corrected to "Windows 11" on Windows 11 builds
    /// (whose registry still says "Windows 10").
    pub product: String,
    /// The feature update name, such as "25H2".
    pub display_version: String,
    /// The build number.
    pub build: u32,
    /// The update build revision.
    pub revision: u32,
}

/// The installed Windows version; fields the registry lacks are empty or 0.
pub fn version() -> OsVersion {
    let build = read_string(CURRENT_VERSION, "CurrentBuildNumber")
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0);
    let product = read_string(CURRENT_VERSION, "ProductName").unwrap_or_default();
    OsVersion {
        product: corrected_product(&product, build),
        display_version: read_string(CURRENT_VERSION, "DisplayVersion").unwrap_or_default(),
        build,
        revision: read_dword(CURRENT_VERSION, "UBR").unwrap_or(0),
    }
}

/// The product name with "Windows 10" replaced on Windows 11 builds.
fn corrected_product(product: &str, build: u32) -> String {
    if build >= WINDOWS_11_FIRST_BUILD {
        product.replacen("Windows 10", "Windows 11", 1)
    } else {
        product.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::{corrected_product, version};

    /// Windows 11 builds are named correctly; older builds are left alone.
    #[test]
    fn product_name_is_corrected() {
        assert_eq!(
            corrected_product("Windows 10 Pro", 26_300),
            "Windows 11 Pro"
        );
        assert_eq!(
            corrected_product("Windows 10 Pro", 19_045),
            "Windows 10 Pro"
        );
    }

    /// This machine reports a build number.
    #[test]
    fn this_machine_has_a_build() {
        assert!(version().build > 0);
    }
}
