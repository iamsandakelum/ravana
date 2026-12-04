//! Whether a folder holds the user's dump of the game: its manifest is the
//! supported title's and names an executable that is in the folder. One
//! small file is read and one name looked up; nothing is written.

use std::io::ErrorKind;
use std::path::Path;

use crate::manifest::{self, FILE_NAME, Manifest, ManifestError};

/// The title id of the supported title, as its manifest states it.
pub const TITLE_ID: &str = "7952987A";

/// Why a folder does not hold the game.
#[derive(Debug, thiserror::Error)]
pub enum NotTheGame {
    /// The folder is not there.
    #[error("it does not exist")]
    NoFolder,
    /// The folder has no manifest.
    #[error("it has no {FILE_NAME}")]
    NoManifest,
    /// The manifest cannot be read or lacks a value every manifest has.
    #[error(transparent)]
    Manifest(ManifestError),
    /// The manifest is another game's, with this title id.
    #[error("its {FILE_NAME} is another game's ({0})")]
    OtherTitle(String),
    /// The executable the manifest names is not a file in the folder.
    #[error("{0}, which its {FILE_NAME} names, is not in it")]
    NoExecutable(String),
}

/// The manifest of the game in `folder`, when the folder holds it.
///
/// # Errors
///
/// Returns why the folder does not hold the game.
pub fn check(folder: &Path) -> Result<Manifest, NotTheGame> {
    if !folder.is_dir() {
        return Err(NotTheGame::NoFolder);
    }
    let found = manifest::read(folder).map_err(|error| match error {
        ManifestError::Io(io) if io.kind() == ErrorKind::NotFound => NotTheGame::NoManifest,
        other => NotTheGame::Manifest(other),
    })?;
    if !found.title_id.eq_ignore_ascii_case(TITLE_ID) {
        return Err(NotTheGame::OtherTitle(found.title_id));
    }
    let named = Path::new(&found.executable);
    let bare = named
        .file_name()
        .is_some_and(|name| name == named.as_os_str());
    if !bare || !folder.join(named).is_file() {
        return Err(NotTheGame::NoExecutable(found.executable));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::{NotTheGame, TITLE_ID, check};
    use crate::manifest::FILE_NAME;

    /// A manifest with only what every manifest has, for `title` and its
    /// executable `executable`.
    fn manifest(title: &str, executable: &str) -> String {
        format!(
            "<Game><Identity Name=\"T\" Version=\"1.0.0.0\" /><TitleId>{title}</TitleId>\
             <ExecutableList><Executable Name=\"{executable}\" /></ExecutableList></Game>"
        )
    }

    /// A folder holding `manifest` and an empty `executable`, either left
    /// out when `None`.
    fn folder(manifest: Option<&str>, executable: Option<&str>) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        if let Some(text) = manifest {
            std::fs::write(folder.path().join(FILE_NAME), text).unwrap();
        }
        if let Some(name) = executable {
            std::fs::write(folder.path().join(name), b"").unwrap();
        }
        folder
    }

    /// A minimal manifest and an empty executable are the game.
    #[test]
    fn manifest_and_executable_are_the_game() {
        let game = folder(Some(&manifest(TITLE_ID, "game.exe")), Some("game.exe"));
        assert_eq!(check(game.path()).unwrap().executable, "game.exe");
        let lower = folder(Some(&manifest("7952987a", "game.exe")), Some("game.exe"));
        assert!(check(lower.path()).is_ok());
    }

    /// A folder missing either one is not.
    #[test]
    fn either_missing_is_not_the_game() {
        let bare = folder(None, Some("game.exe"));
        assert!(matches!(check(bare.path()), Err(NotTheGame::NoManifest)));
        let named = folder(Some(&manifest(TITLE_ID, "game.exe")), None);
        assert!(matches!(
            check(named.path()),
            Err(NotTheGame::NoExecutable(_))
        ));
        let gone = named.path().join("gone");
        assert!(matches!(check(&gone), Err(NotTheGame::NoFolder)));
    }

    /// Another title, a manifest without an executable, and an executable
    /// named outside the folder are refused.
    #[test]
    fn others_are_refused() {
        let other = folder(Some(&manifest("0000ABCD", "game.exe")), Some("game.exe"));
        assert!(matches!(check(other.path()), Err(NotTheGame::OtherTitle(id)) if id == "0000ABCD"));
        let empty = folder(Some("<Game></Game>"), None);
        assert!(matches!(check(empty.path()), Err(NotTheGame::Manifest(_))));
        let outer = folder(None, None);
        let inner = outer.path().join("dump");
        std::fs::create_dir(&inner).unwrap();
        std::fs::write(outer.path().join("game.exe"), b"").unwrap();
        std::fs::write(inner.join(FILE_NAME), manifest(TITLE_ID, "..\\game.exe")).unwrap();
        assert!(matches!(check(&inner), Err(NotTheGame::NoExecutable(_))));
    }

    /// The reasons read as plain words.
    #[test]
    fn reasons_read_plainly() {
        let named = folder(Some(&manifest(TITLE_ID, "game.exe")), None);
        let why = check(named.path()).unwrap_err().to_string();
        assert_eq!(
            why,
            format!("game.exe, which its {FILE_NAME} names, is not in it")
        );
        assert_eq!(
            NotTheGame::NoManifest.to_string(),
            format!("it has no {FILE_NAME}")
        );
    }
}
