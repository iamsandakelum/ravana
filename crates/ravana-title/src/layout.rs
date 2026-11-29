//! The package layout in the dump (`layout_<content id>_xs.xml`): the
//! package's chunks, the files each one installs, and which chunk
//! completes what the game needs to start.

use std::path::{Path, PathBuf};

/// One chunk of the package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    /// The chunk's id.
    pub id: u32,
    /// The files it installs, as paths below the package's root with
    /// backslashes.
    pub files: Vec<String>,
    /// Whether the chunk carries the launch marker: the game can start
    /// once it and every chunk before it are installed.
    pub launch: bool,
}

/// The package layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The package's content id, from the layout's file name, without
    /// dashes.
    pub content_id: String,
    /// The chunks, in the layout's order.
    pub chunks: Vec<Chunk>,
}

/// Why a layout could not be read.
#[derive(Debug, thiserror::Error)]
pub enum LayoutError {
    /// No layout file is in the folder.
    #[error("the game folder has no package layout")]
    Missing,
    /// The file could not be read.
    #[error("cannot read the package layout: {0}")]
    Io(#[from] std::io::Error),
    /// A chunk has no numeric id.
    #[error("a chunk of the package layout has no id")]
    Malformed,
}

/// The layout file in `game_dir`: the Xbox Series one, else any. Nothing is
/// written.
pub fn find(game_dir: &Path) -> Option<PathBuf> {
    let mut layouts: Vec<PathBuf> = std::fs::read_dir(game_dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let named = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().starts_with("layout_"));
            named
                && path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("xml"))
        })
        .collect();
    layouts.sort_by_key(|path| {
        !path
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with("_xs.xml")
    });
    layouts.into_iter().next()
}

/// Reads the layout in `game_dir`. Nothing is written.
///
/// # Errors
///
/// Returns [`LayoutError::Missing`] without a layout file,
/// [`LayoutError::Io`] when it cannot be read and
/// [`LayoutError::Malformed`] when a chunk has no id.
pub fn read(game_dir: &Path) -> Result<Layout, LayoutError> {
    let path = find(game_dir).ok_or(LayoutError::Missing)?;
    let text = std::fs::read_to_string(&path)?;
    let name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    parse(&content_id(name), &text)
}

/// The content id in a layout's file stem, `layout_<id>_<device>`, without
/// dashes and in capitals.
fn content_id(stem: &str) -> String {
    let id = stem.strip_prefix("layout_").unwrap_or(stem);
    let id = id.rsplit_once('_').map_or(id, |(id, _)| id);
    id.chars()
        .filter(|&c| c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// The chunks in a layout's text.
///
/// # Errors
///
/// Returns [`LayoutError::Malformed`] when a chunk has no numeric id.
pub fn parse(content_id: &str, text: &str) -> Result<Layout, LayoutError> {
    let mut chunks = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<Chunk ") {
        let tail = rest.get(start..).unwrap_or_default();
        let tag_length = tail.find('>').unwrap_or(tail.len());
        let tag = tail.get(..tag_length).unwrap_or_default();
        let body_length = if tag.ends_with('/') {
            tag_length
        } else {
            tail.find("</Chunk>").unwrap_or(tail.len())
        };
        let body = tail.get(tag_length..body_length).unwrap_or_default();
        let id = attribute(tag, "Id")
            .and_then(|id| id.parse().ok())
            .ok_or(LayoutError::Malformed)?;
        let launch =
            attribute(tag, "Marker").is_some_and(|marker| marker.eq_ignore_ascii_case("Launch"));
        chunks.push(Chunk {
            id,
            files: files(body),
            launch,
        });
        rest = tail.get(body_length..).unwrap_or_default();
    }
    Ok(Layout {
        content_id: content_id.to_owned(),
        chunks,
    })
}

/// The files the file groups in `body` install.
fn files(body: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("<FileGroup ") {
        let tail = rest.get(start..).unwrap_or_default();
        let length = tail.find('>').unwrap_or(tail.len());
        let tag = tail.get(..length).unwrap_or_default();
        if let Some(include) = attribute(tag, "Include") {
            let folder = attribute(tag, "DestinationPath").unwrap_or_default();
            let folder = folder.trim_matches('\\');
            found.push(if folder.is_empty() {
                include.to_owned()
            } else {
                format!("{folder}\\{include}")
            });
        }
        rest = tail.get(length..).unwrap_or_default();
    }
    found
}

/// The value of `name` in the start tag `tag`.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let start = tag.find(&key)? + key.len();
    let value = tag.get(start..)?;
    value.get(..value.find('"')?)
}

#[cfg(test)]
mod tests {
    use super::{content_id, parse};

    /// A layout in the shape packages ship.
    const SAMPLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package>
  <Chunk Id="1000">
    <FileGroup SourcePath=".\" DestinationPath="\" Include="MicrosoftGame.Config" />
    <FileGroup SourcePath=".\" DestinationPath="\data\maps\" Include="maps.pak" />
  </Chunk>
  <Chunk Id="1001" Marker="Launch">
    <FileGroup SourcePath=".\" DestinationPath="\" Include="game.exe" />
  </Chunk>
  <Chunk Id="2000" />
</Package>"#;

    /// Chunks, their files and the launch marker are found.
    #[test]
    fn parses_chunks() {
        let layout = parse("ABC", SAMPLE).unwrap();
        assert_eq!(layout.chunks.len(), 3);
        assert_eq!(
            layout.chunks[0].files,
            ["MicrosoftGame.Config", "data\\maps\\maps.pak"]
        );
        assert!(!layout.chunks[0].launch && layout.chunks[1].launch);
        assert_eq!(
            (layout.chunks[2].id, layout.chunks[2].files.len()),
            (2000, 0)
        );
        assert!(parse("", "<Chunk Id=\"x\"></Chunk>").is_err());
    }

    /// The content id comes from the file's name.
    #[test]
    fn content_ids() {
        assert_eq!(
            content_id("layout_0123abcd-0000-4000-8000-00000000beef_xs"),
            "0123ABCD00004000800000000000BEEF"
        );
    }
}
