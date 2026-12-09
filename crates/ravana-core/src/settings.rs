//! Settings written back into `ravana.toml` in place: a key of a table set
//! or taken out, every other line kept as it was, comments included. The
//! new text must read back as Ravana's settings with each change in it, or
//! nothing is written; the file is then replaced whole, the new text on the
//! disk before it takes the old one's place.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::config::{Config, FileConfig};
use crate::{CoreError, CoreResult, guard};

/// The name of the settings file.
const FILE: &str = "ravana.toml";

/// One change to the settings file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The table the key is in, such as `graphics`.
    pub table: &'static str,
    /// The key, such as `vram_limit`.
    pub key: &'static str,
    /// The value as TOML writes it, such as `"on-demand"` or `30`; `None`
    /// takes the key out, so its default applies.
    pub value: Option<String>,
}

impl Change {
    /// Sets `key` of `table` to `value`, written as TOML.
    pub fn set(table: &'static str, key: &'static str, value: impl Into<String>) -> Self {
        Self {
            table,
            key,
            value: Some(value.into()),
        }
    }

    /// Takes `key` of `table` out, so its default applies.
    pub const fn clear(table: &'static str, key: &'static str) -> Self {
        Self {
            table,
            key,
            value: None,
        }
    }
}

/// `text` as a TOML string.
pub fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// The file changes are written to: the one `config` was read from, or
/// `ravana.toml` in Ravana's home when none was read; `None` when the file
/// read is one Ravana may not write, as one in the game's folder, which is
/// read before any other.
pub fn file_for(config: &Config) -> Option<PathBuf> {
    match &config.source {
        Some(source) => guard::ensure_writable(source, config.game_dir.as_deref())
            .is_ok()
            .then(|| source.clone()),
        None => Some(config.home.join(FILE)),
    }
}

/// Where the lines of a table and one of its keys are in a file.
#[derive(Debug, Default)]
struct Found {
    /// The key's line.
    key: Option<usize>,
    /// The table's last line holding something: its header when it holds
    /// nothing else.
    last: Option<usize>,
}

/// The table a header line names; `[[name]]`, an array of tables, names
/// none of Ravana's.
fn header(line: &str) -> Option<String> {
    if line.starts_with("[[") {
        return Some(String::from("[["));
    }
    let inner = line.strip_prefix('[')?;
    let end = inner.find(']')?;
    inner
        .get(..end)
        .map(|name| name.trim().trim_matches('"').to_owned())
}

/// The key a `key = value` line sets.
fn key_of(line: &str) -> Option<String> {
    let (key, _) = line.split_once('=')?;
    Some(key.trim().trim_matches('"').to_owned())
}

/// Where `table` and its `key` are among `lines`.
fn find(lines: &[String], table: &str, key: &str) -> Found {
    let mut current: Option<String> = None;
    let mut found = Found::default();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if let Some(name) = header(trimmed) {
            if name == table && found.last.is_none() {
                found.last = Some(index);
            }
            current = Some(name);
            continue;
        }
        if current.as_deref() != Some(table) || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        found.last = Some(index);
        if found.key.is_none() && key_of(trimmed).as_deref() == Some(key) {
            found.key = Some(index);
        }
    }
    found
}

/// The comment at the end of `rest`, the text after a key's `=`, from its
/// `#`; empty when there is none.
fn comment_of(rest: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (at, character) in rest.char_indices() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if character == '\\' => escaped = true,
            Some(open) if character == open => quote = None,
            None if character == '"' || character == '\'' => quote = Some(character),
            None if character == '#' => return rest.get(at..).unwrap_or_default().trim_end(),
            Some(_) | None => {}
        }
    }
    ""
}

/// `line`, a `key = value` line, with `value` in place of its value; its
/// indent and any comment after the value kept.
fn replaced(line: &str, key: &str, value: &str) -> String {
    let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
    let comment = line
        .split_once('=')
        .map_or("", |(_, rest)| comment_of(rest));
    if comment.is_empty() {
        format!("{indent}{key} = {value}")
    } else {
        format!("{indent}{key} = {value} {comment}")
    }
}

/// `text` with `change` made.
fn apply(text: &str, change: &Change) -> String {
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let found = find(&lines, change.table, change.key);
    match (&change.value, found.key, found.last) {
        (Some(value), Some(at), _) => {
            if let Some(line) = lines.get_mut(at) {
                *line = replaced(line, change.key, value);
            }
        }
        (Some(value), None, Some(last)) => {
            lines.insert(last + 1, format!("{} = {value}", change.key));
        }
        (Some(value), None, None) => {
            if lines.last().is_some_and(|line| !line.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!("[{}]", change.table));
            lines.push(format!("{} = {value}", change.key));
        }
        (None, Some(at), _) => {
            lines.remove(at);
        }
        (None, None, _) => {}
    }
    if lines.is_empty() {
        return String::new();
    }
    let mut out = lines.join(ending);
    out.push_str(ending);
    out
}

/// The value `text`, written as TOML, reads as.
fn value_of(text: &str) -> Result<toml::Value, String> {
    let table: toml::Table = format!("value = {text}")
        .parse()
        .map_err(|error: toml::de::Error| error.message().to_owned())?;
    table
        .get("value")
        .cloned()
        .ok_or_else(|| String::from("no value"))
}

/// The settings `text` reads as, when they are Ravana's with every one of
/// `changes` in them; why not, when they are not.
fn check(text: &str, changes: &[Change]) -> Result<FileConfig, String> {
    let parsed = toml::from_str::<FileConfig>(text).map_err(|error| error.message().to_owned())?;
    let table: toml::Table = text
        .parse()
        .map_err(|error: toml::de::Error| error.message().to_owned())?;
    for change in changes {
        let read = table
            .get(change.table)
            .and_then(|values| values.get(change.key));
        let wanted = change.value.as_deref().map(value_of).transpose()?;
        if read != wanted.as_ref() {
            return Err(format!(
                "{}.{} does not read back as written",
                change.table, change.key
            ));
        }
    }
    Ok(parsed)
}

/// Writes `bytes` to a new file at `path` and waits until they are on the
/// disk.
fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Makes `changes` to the settings file at `path`, made when missing,
/// never in the game's folder `game_dir`: the new text is written beside
/// the file and then takes its place, so the file is either as it was or
/// changed whole. Text the changes leave as it was is not written again,
/// and no file is made for changes that leave it empty.
///
/// # Errors
///
/// Returns the guard's error for a refused path, [`CoreError::Settings`]
/// when the changed text would not read back as Ravana's settings with the
/// changes in it, and [`CoreError::Io`] when the file cannot be read or
/// written.
pub fn save(path: &Path, changes: &[Change], game_dir: Option<&Path>) -> CoreResult<()> {
    save_checked(path, changes, game_dir, |_| Ok(()))
}

/// [`save`], the game's own settings `[game]` would hold after the changes
/// first given to `check`, which says why they cannot stand, as when a key
/// names none of the game's settings or a value is not its setting's;
/// nothing is written then.
///
/// # Errors
///
/// As [`save`], and [`CoreError::Settings`] with what `check` says.
pub fn save_checked(
    path: &Path,
    changes: &[Change],
    game_dir: Option<&Path>,
    game_check: impl Fn(&BTreeMap<String, String>) -> Result<(), String>,
) -> CoreResult<()> {
    guard::ensure_writable(path, game_dir)?;
    let before = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(source) => {
            return Err(CoreError::Io {
                action: "read",
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let after = changes
        .iter()
        .fold(before.clone(), |text, change| apply(&text, change));
    let refused = |reason| CoreError::Settings {
        path: path.to_path_buf(),
        reason,
    };
    let parsed = check(&after, changes).map_err(refused)?;
    game_check(&crate::config::game_settings_of(&parsed)).map_err(refused)?;
    if after == before {
        return Ok(());
    }
    if let Some(folder) = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
    {
        guard::create_dir_guarded(folder, game_dir)?;
    }
    let mut fresh = OsString::from(path.as_os_str());
    fresh.push(".new");
    let fresh = PathBuf::from(fresh);
    let failed = |action: &'static str, at: &Path, source: std::io::Error| {
        let _ = std::fs::remove_file(&fresh);
        CoreError::Io {
            action,
            path: at.to_path_buf(),
            source,
        }
    };
    write_synced(&fresh, after.as_bytes()).map_err(|source| failed("write", &fresh, source))?;
    std::fs::rename(&fresh, path).map_err(|source| failed("replace", path, source))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Change, apply, check, comment_of, file_for, quoted, save, save_checked};
    use crate::config::Config;

    /// A file a person wrote, with comments and a table Ravana does not
    /// change.
    const WRITTEN: &str = "# my settings\n\n[game]\nconsole = \"series-x\" # the X\n\n[controls]\nprompts = \"auto\"\n";

    /// A key set where it is keeps its comment; a key set where none is
    /// joins its table; a table missing is made at the end; a key taken
    /// out leaves the rest as it was.
    #[test]
    fn edits_in_place() {
        let set = apply(WRITTEN, &Change::set("game", "console", "\"series-s\""));
        assert_eq!(
            set,
            "# my settings\n\n[game]\nconsole = \"series-s\" # the X\n\n[controls]\nprompts = \"auto\"\n"
        );
        let added = apply(WRITTEN, &Change::set("game", "frame_rate", "60"));
        assert!(added.contains("console = \"series-x\" # the X\nframe_rate = 60\n\n[controls]"));
        let made = apply(WRITTEN, &Change::set("graphics", "vram_limit", "8"));
        assert!(made.ends_with("prompts = \"auto\"\n\n[graphics]\nvram_limit = 8\n"));
        let cleared = apply(&set, &Change::clear("game", "console"));
        assert_eq!(
            cleared,
            "# my settings\n\n[game]\n\n[controls]\nprompts = \"auto\"\n"
        );
        assert_eq!(
            apply(WRITTEN, &Change::clear("graphics", "vram_limit")),
            WRITTEN
        );
        let empty = apply("", &Change::set("play", "warm", "false"));
        assert_eq!(empty, "[play]\nwarm = false\n");
    }

    /// Windows line endings stay Windows line endings.
    #[test]
    fn keeps_line_endings() {
        let text = WRITTEN.replace('\n', "\r\n");
        let set = apply(&text, &Change::set("game", "output", "\"1440p\""));
        assert!(set.contains("console = \"series-x\" # the X\r\noutput = \"1440p\"\r\n"));
        assert!(!set.replace("\r\n", "").contains('\n'));
    }

    /// A `#` inside a string is no comment.
    #[test]
    fn finds_comments() {
        assert_eq!(comment_of(" \"a#b\" # note"), "# note");
        assert_eq!(comment_of(" 'x#y'"), "");
        assert_eq!(comment_of(" \"q\\\"#\" #n "), "#n");
        assert_eq!(quoted("C:\\Games\\\"x\""), "\"C:\\\\Games\\\\\\\"x\\\"\"");
    }

    /// Text that would not read as Ravana's settings, or not with the
    /// change in it, is refused.
    #[test]
    fn checks_before_writing() {
        let change = Change::set("game", "console", "\"series-s\"");
        let good = apply(WRITTEN, &change);
        assert!(check(&good, std::slice::from_ref(&change)).is_ok());
        assert!(check(WRITTEN, &[change]).is_err());
        let unknown = Change::set("play", "colour", "\"red\"");
        assert!(check(&apply(WRITTEN, &unknown), &[unknown]).is_err());
    }

    /// The game's own settings `[game]` would hold after the changes go to
    /// the check first: one it refuses leaves the file as it was, with its
    /// reason in the error; one it takes is written.
    #[test]
    fn checks_the_game_settings_before_writing() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ravana.toml");
        std::fs::write(&file, WRITTEN).unwrap();
        let only_water = |settings: &std::collections::BTreeMap<String, String>| {
            settings
                .keys()
                .find(|key| key.as_str() != "water")
                .map_or(Ok(()), |key| {
                    Err(format!("`{key}` is none of the game's settings"))
                })
        };
        let refused = save_checked(
            &file,
            &[Change::set("game", "colour", "\"red\"")],
            None,
            only_water,
        );
        let said = refused.unwrap_err().to_string();
        assert!(
            said.contains("`colour` is none of the game's settings"),
            "{said}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), WRITTEN);
        save_checked(
            &file,
            &[Change::set("game", "water", "\"high\"")],
            None,
            only_water,
        )
        .unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("water = \"high\""));
    }

    /// Changes are written to a file made where none was, read back as
    /// written with its other lines kept, and a change that would not read
    /// as Ravana's settings leaves the file as it was.
    #[test]
    fn saves_or_leaves_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("home").join("ravana.toml");
        save(&file, &[Change::clear("game", "console")], None).unwrap();
        assert!(!folder.path().join("home").exists());
        save(&file, &[Change::set("play", "warm", "false")], None).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "[play]\nwarm = false\n"
        );
        std::fs::write(&file, WRITTEN).unwrap();
        let changes = [
            Change::set("game", "frame_rate", "60"),
            Change::set("graphics", "texture_detail", "\"all\""),
        ];
        save(&file, &changes, None).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# my settings\n\n[game]\nconsole = \"series-x\" # the X\n"));
        assert!(check(&text, &changes).is_ok());
        let refused = save(
            &file,
            &[Change::set("game", "console", "\"series-q\"")],
            None,
        );
        assert!(refused.is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        let game = folder.path().join("game");
        std::fs::create_dir_all(&game).unwrap();
        let inside = game.join("ravana.toml");
        assert!(save(&inside, &changes, Some(&game)).is_err());
        assert!(!inside.exists());
        assert!(!folder.path().join("home").join("ravana.toml.new").exists());
    }

    /// Changes go to the file read, or to the home's when none was read,
    /// and nowhere when the file read is in the game's folder.
    #[test]
    fn chooses_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let game = folder.path().join("game");
        std::fs::create_dir_all(&game).unwrap();
        let mut config = Config {
            game_dir: Some(game.clone()),
            game_from: None,
            home: folder.path().join("home"),
            source: None,
            console: crate::Console::default(),
            output: crate::Output::default(),
            hud: crate::output::Hud::default(),
            graphics: crate::graphics::Graphics::default(),
            display: crate::display::DisplayMode::default(),
            monitor: None,
            resolution: None,
            refresh: None,
            frame_rate: crate::display::FrameRate::default(),
            vrr: crate::display::Vrr::default(),
            warm: true,
        };
        assert_eq!(
            file_for(&config),
            Some(folder.path().join("home").join("ravana.toml"))
        );
        let named = folder.path().join("mine.toml");
        config.source = Some(named.clone());
        assert_eq!(file_for(&config), Some(named));
        config.source = Some(game.join("ravana.toml"));
        assert_eq!(file_for(&config), None::<PathBuf>);
    }
}
