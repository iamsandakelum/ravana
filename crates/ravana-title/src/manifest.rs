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
    /// The publisher's display name from `ShellVisuals`.
    pub publisher: String,
    /// The description from `ShellVisuals`.
    pub description: String,
    /// The store id, if any.
    pub store_id: String,
    /// The languages the game ships, as BCP-47 tags.
    pub languages: Vec<String>,
    /// The persistent local storage the game asks for, in MiB, if any.
    pub local_storage_mib: Option<u64>,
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
        publisher: attribute(text, "ShellVisuals", "PublisherDisplayName").unwrap_or_default(),
        description: attribute(text, "ShellVisuals", "Description").unwrap_or_default(),
        store_id: element_text(text, "StoreId").unwrap_or_default(),
        languages: attributes(text, "Resource", "Language"),
        local_storage_mib: element_text(text, "SizeMB").and_then(|size| size.parse().ok()),
    })
}

/// The value of attribute `attribute` on every `<element ...>` tag.
fn attributes(text: &str, element: &str, attribute: &str) -> Vec<String> {
    let open = format!("<{element} ");
    let key = format!(" {attribute}=\"");
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(&open) {
        let Some(tail) = rest.get(start..) else {
            break;
        };
        let length = tail.find('>').unwrap_or(tail.len());
        let tag = tail.get(..length).unwrap_or_default();
        if let Some(value) = tag
            .find(&key)
            .and_then(|at| tag.get(at + key.len()..))
            .and_then(|value| value.get(..value.find('"')?))
        {
            found.push(value.to_owned());
        }
        rest = tail.get(length..).unwrap_or_default();
    }
    found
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
  <StoreId>9ABCDEFGHIJK</StoreId>
  <ShellVisuals DefaultDisplayName="Example Title" PublisherDisplayName="Example" Description="A game" />
  <ExecutableList>
    <Executable Name="example_master.exe" Id="Game" TargetDeviceFamily="Scarlett" />
  </ExecutableList>
  <PersistentLocalStorage>
    <SizeMB>512</SizeMB>
  </PersistentLocalStorage>
  <Resources>
    <Resource Language="en-US" />
    <Resource Language="fr-FR" />
  </Resources>
</Game>"#;

    /// Every value is found.
    #[test]
    fn parses_values() {
        let manifest = parse(SAMPLE).unwrap();
        assert_eq!(manifest.title_id, "0000ABCD");
        assert_eq!(manifest.version, "1.2.3.4");
        assert_eq!(manifest.executable, "example_master.exe");
        assert_eq!(manifest.display_name, "Example Title");
        assert_eq!(
            (manifest.publisher.as_str(), manifest.description.as_str()),
            ("Example", "A game")
        );
        assert_eq!(manifest.store_id, "9ABCDEFGHIJK");
        assert_eq!(manifest.languages, ["en-US", "fr-FR"]);
        assert_eq!(manifest.local_storage_mib, Some(512));
    }

    /// A missing required value is an error, not an empty string.
    #[test]
    fn missing_values_are_errors() {
        assert!(parse("<Game></Game>").is_err());
    }
}
