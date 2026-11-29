//! Build identification by the BLAKE3 hash of the executable.

use std::fs::File;
use std::io;
use std::path::Path;

/// A build of the title that Ravana knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownBuild {
    /// Our label for the build.
    pub label: &'static str,
    /// The package version its manifest states.
    pub version: &'static str,
    /// The executable's file name.
    pub executable: &'static str,
    /// The BLAKE3 hash of the executable, lowercase hexadecimal.
    pub blake3: &'static str,
}

/// The builds Ravana supports.
pub const KNOWN_BUILDS: &[KnownBuild] = &[KnownBuild {
    label: "Xbox Series retail (master)",
    version: "1.0.2.1",
    executable: "game_scarlett_master.exe",
    blake3: "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
}];

/// The known build with BLAKE3 hash `hash_hex`, compared case-insensitively.
pub fn identify(hash_hex: &str) -> Option<&'static KnownBuild> {
    KNOWN_BUILDS
        .iter()
        .find(|build| build.blake3.eq_ignore_ascii_case(hash_hex))
}

/// The BLAKE3 hash of the file at `path`, as lowercase hexadecimal. The file
/// is only read.
///
/// # Errors
///
/// Returns the I/O error when the file cannot be opened or read.
pub fn hash_file(path: &Path) -> io::Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(File::open(path)?)?;
    Ok(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::{KNOWN_BUILDS, hash_file, identify};

    /// Every entry is well formed and can be found again in any letter case.
    #[test]
    fn known_builds_are_well_formed() {
        for build in KNOWN_BUILDS {
            assert_eq!(build.blake3.len(), 64);
            assert!(build.blake3.bytes().all(|byte| byte.is_ascii_hexdigit()));
            assert_eq!(identify(&build.blake3.to_uppercase()), Some(build));
        }
        assert!(identify("00").is_none());
    }

    /// Hashing a file gives the BLAKE3 of its bytes.
    #[test]
    fn hashes_files() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(b"ravana").unwrap();
        assert_eq!(
            hash_file(file.path()).unwrap(),
            blake3::hash(b"ravana").to_hex().to_string()
        );
    }
}
