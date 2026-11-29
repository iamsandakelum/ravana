//! Values read from the dump's `MicrosoftGame.Config`.

use std::path::Path;

/// The manifest's file name inside the dump.
pub const FILE_NAME: &str = "MicrosoftGame.Config";

/// What the manifest states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// The title id, such as `7952987A`.
    pub title_id: String,
    /// The package version from the `Identity` element.
    pub version: String,
    /// The first executable's file name.
    pub executable: String,
    /// The display name from `ShellVisuals`.
    pub display_name: String,
}

/// Why a manifest could not be read.
#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    /// The file could not be read.
    #[error("cannot read {FILE_NAME}: {0}")]
    Io(#[from] std::io::Error),
    /// A required value is missing.
    #[error("{FILE_NAME} has no {0}")]
    Missing(&'static str),
}

/// Reads the manifest in `game_dir`. Nothing is written.
///
/// # Errors
///
/// Returns [`ManifestError::Io`] when the file cannot be read and
/// [`ManifestError::Missing`] when a required value is absent.
pub fn read(game_dir: &Path) -> Result<Manifest, ManifestError> {
    let text = std::fs::read_to_string(game_dir.join(FILE_NAME))?;
    parse(&text)
}

/// Extracts the manifest's values from its text.
///
/// # Errors
///
/// Returns [`ManifestError::Missing`] when a required value is absent.
pub fn parse(text: &str) -> Result<Manifest, ManifestError> {
    Ok(Manifest {
        title_id: element_text(text, "TitleId").ok_or(ManifestError::Missing("TitleId"))?,
        version: attribute(text, "Identity", "Version")
            .ok_or(ManifestError::Missing("Identity Version"))?,
        executable: attribute(text, "Executable", "Name")
            .ok_or(ManifestError::Missing("Executable Name"))?,
        display_name: attribute(text, "ShellVisuals", "DefaultDisplayName").unwrap_or_default(),
    })
}

/// The trimmed text of the first `<name>...</name>` element.
fn element_text(text: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = text.find(&open)? + open.len();
    let length = text.get(start..)?.find(&close)?;
    Some(text.get(start..start + length)?.trim().to_owned())
}

/// The value of attribute `attribute` on the first `<element ...>` tag.
fn attribute(text: &str, element: &str, attribute: &str) -> Option<String> {
    let open = format!("<{element} ");
    let tag_start = text.find(&open)?;
    let tag_length = text.get(tag_start..)?.find('>')?;
    let tag = text.get(tag_start..tag_start + tag_length)?;
    let key = format!(" {attribute}=\"");
    let value_start = tag.find(&key)? + key.len();
    let value_length = tag.get(value_start..)?.find('"')?;
    Some(tag.get(value_start..value_start + value_length)?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::parse;

    /// A manifest in the shape GDK titles ship.
    const SAMPLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Game configVersion="1">
  <TitleId>0000ABCD</TitleId>
  <Identity Name="Example.Title" Publisher="CN=Example" Version="1.2.3.4" />
  <ShellVisuals DefaultDisplayName="Example Title" PublisherDisplayName="Example" />
  <ExecutableList>
    <Executable Name="example_master.exe" Id="Game" TargetDeviceFamily="Scarlett" />
  </ExecutableList>
</Game>"#;

    /// Every value is found.
    #[test]
    fn parses_values() {
        let manifest = parse(SAMPLE).unwrap();
        assert_eq!(manifest.title_id, "0000ABCD");
        assert_eq!(manifest.version, "1.2.3.4");
        assert_eq!(manifest.executable, "example_master.exe");
        assert_eq!(manifest.display_name, "Example Title");
    }

    /// A missing required value is an error, not an empty string.
    #[test]
    fn missing_values_are_errors() {
        assert!(parse("<Game></Game>").is_err());
    }
}
