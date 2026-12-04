//! The game's saves as the launch screen shows them, and their backups.
//! The runtime a start uses keeps the game's saves, and the settings and
//! caches the game keeps beside them, in folders of Ravana's data folder; a
//! backup is a dated copy of those folders in `save-backups` there. One is
//! made on its own before each start when the saves changed, and bringing
//! one back first backs up what is there, so nothing is lost. A backup is
//! filled under a name no listing takes for a backup and named once whole;
//! a backup brought back is copied beside the folders it replaces and put
//! in their place only once every copy is whole, so a failure leaves the
//! game's folders as they were.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use ravana_loader::Runtime;
use ravana_sys::clock::Local;

/// The folder backups go to, in the data folder.
const BACKUPS: &str = "save-backups";

/// What a save of the old runtime's layout starts with.
const SAVE_MAGIC: [u8; 8] = *b"RVSAVE\0\x01";

/// The extensions of the earlier versions the old runtime keeps of a save,
/// newest first.
const EARLIER: [&str; 3] = ["bak", "bak2", "bak3"];

/// The ending of the name of a backup made on its own before a start.
pub(crate) const AUTOMATIC: &str = "auto";

/// The ending of the name of the backup made before another is brought
/// back.
pub(crate) const BEFORE: &str = "before bringing one back";

/// The ending of the name of a backup asked for on the saves page.
pub(crate) const ASKED: &str = "asked";

/// Backups made on their own that are kept; older ones are removed.
const AUTOMATIC_KEPT: usize = 10;

/// The start of the name of a backup being made, which no listing takes
/// for a backup.
const UNFINISHED: &str = "unfinished ";

/// The ending of the name of a backup's copy of a folder, made beside the
/// folder it is to replace.
const INCOMING: &str = "incoming";

/// The ending of the name a folder is set aside under while a copy takes
/// its place.
const SET_ASIDE: &str = "before";

/// A folder of the game's data a backup holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Part {
    /// Its name in a backup: `saves`, or `storage` for the settings and
    /// caches the game keeps beside them.
    pub(crate) name: &'static str,
    /// Where the runtime keeps it.
    pub(crate) folder: PathBuf,
}

/// Where the game's saves and storage are, and where their backups go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Places {
    /// The folders a backup holds, the saves first.
    pub(crate) parts: Vec<Part>,
    /// The folder backups go to.
    pub(crate) backups: PathBuf,
}

impl Places {
    /// Where a start on `runtime` keeps the data of the game whose id is
    /// `title`, as the runtime itself does: under `switch`, the folder
    /// `RAVANA_SAVES` names, when it names one, else under Ravana's data
    /// folder `data`. The fresh runtime keeps `<title>\saves` and
    /// `<title>\storage` there; the other keeps `saves\<title>` and
    /// `storage\<title>` in the data folder, its saves alone going to
    /// `<switch>\<title>`. Backups go to `save-backups` beside them.
    pub(crate) fn of(runtime: Runtime, data: &Path, switch: Option<&OsStr>, title: &str) -> Self {
        let switch = switch
            .filter(|folder| !folder.is_empty())
            .map(PathBuf::from);
        let root = switch.clone().unwrap_or_else(|| data.to_path_buf());
        let (saves, storage) = match runtime {
            Runtime::Fresh => (
                root.join(title).join("saves"),
                root.join(title).join("storage"),
            ),
            Runtime::Old => (
                switch.unwrap_or_else(|| data.join("saves")).join(title),
                data.join("storage").join(title),
            ),
        };
        Self {
            parts: vec![
                Part {
                    name: "saves",
                    folder: saves,
                },
                Part {
                    name: "storage",
                    folder: storage,
                },
            ],
            backups: root.join(BACKUPS),
        }
    }

    /// The folder of the saves; `None` without the game.
    pub(crate) fn saves(&self) -> Option<&Path> {
        self.parts
            .iter()
            .find(|part| part.name == "saves")
            .map(|part| part.folder.as_path())
    }
}

/// One of the game's saves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Save {
    /// Its name, as the game shows it.
    pub(crate) name: String,
    /// Its size in bytes.
    pub(crate) size: u64,
    /// When it was last written.
    pub(crate) written: Option<SystemTime>,
}

/// A backup of the game's saves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Backup {
    /// Its folder.
    pub(crate) folder: PathBuf,
    /// When it was made, on the PC's clock.
    pub(crate) made: Local,
    /// How it was made: [`AUTOMATIC`], [`BEFORE`] or [`ASKED`].
    pub(crate) how: String,
    /// How many saves it holds.
    pub(crate) saves: usize,
}

/// The game's saves and their backups.
#[derive(Debug, Clone, Default)]
pub(crate) struct Shelf {
    /// Where they are.
    pub(crate) places: Places,
    /// The saves now, newest first.
    pub(crate) saves: Vec<Save>,
    /// The backups, newest first.
    pub(crate) copies: Vec<Backup>,
}

impl Shelf {
    /// The saves and backups at `places`.
    pub(crate) fn read(places: Places) -> Self {
        let mut saves = places.saves().map_or_default(saves_in);
        saves.sort_by(|a, b| b.written.cmp(&a.written).then_with(|| a.name.cmp(&b.name)));
        Self {
            copies: backups_in(&places.backups),
            places,
            saves,
        }
    }

    /// Backs the game's saves and storage up into a folder named for now
    /// and `how`: the backup's folder, or `None` when they hold no file
    /// yet. The copy is made under an unfinished name and takes the
    /// backup's name once whole; a copy that fails is removed. Folders are
    /// made with the write guard, never in the game's folder `game_dir`.
    ///
    /// # Errors
    ///
    /// Returns an error when a folder cannot be made, a file copied or the
    /// finished copy named.
    pub(crate) fn back_up(&self, how: &str, game_dir: Option<&Path>) -> Result<Option<PathBuf>> {
        let held: Vec<&Part> = self
            .places
            .parts
            .iter()
            .filter(|part| !fingerprint(&part.folder).is_empty())
            .collect();
        if held.is_empty() {
            return Ok(None);
        }
        let stamp = ravana_sys::clock::local(SystemTime::now())
            .map_or_else(|| String::from("0000-00-00 00-00-00"), stamp_of);
        let backups = &self.places.backups;
        let filling = free(backups, &format!("{UNFINISHED}{stamp} {how}"));
        let copied = held
            .iter()
            .try_for_each(|part| copy_tree(&part.folder, &filling.join(part.name), game_dir));
        let named = copied.and_then(|()| {
            let folder = free(backups, &format!("{stamp} {how}"));
            std::fs::rename(&filling, &folder)
                .with_context(|| format!("naming the backup {}", folder.display()))
                .map(|()| folder)
        });
        if named.is_err() {
            let _ = std::fs::remove_dir_all(&filling);
        }
        named.map(Some)
    }

    /// Brings `backup` back in place of the game's saves and storage, the
    /// parts it holds, after backing up what is there. Each part is copied
    /// beside the folder it replaces first; only once every copy is whole
    /// do the copies take the folders' places, and a part that cannot take
    /// its place puts back those that did, so the game's folders are either
    /// all the backup's or all as they were.
    ///
    /// # Errors
    ///
    /// Returns an error when a folder is one Ravana may not write, the
    /// backup of what is there fails, or a part cannot be copied or put in
    /// place.
    pub(crate) fn bring_back(&self, backup: &Backup, game_dir: Option<&Path>) -> Result<()> {
        let parts: Vec<(&Path, PathBuf)> = self
            .places
            .parts
            .iter()
            .map(|part| (part.folder.as_path(), backup.folder.join(part.name)))
            .filter(|(_, from)| from.is_dir())
            .collect();
        for (folder, _) in &parts {
            ravana_core::guard::ensure_writable(folder, game_dir)?;
        }
        self.back_up(BEFORE, game_dir)?;
        let mut staged: Vec<(&Path, PathBuf)> = Vec::new();
        for &(folder, ref from) in &parts {
            let incoming = beside(folder, INCOMING);
            staged.push((folder, incoming.clone()));
            if let Err(error) = copy_tree(from, &incoming, game_dir) {
                discard(&staged);
                return Err(error);
            }
        }
        let mut placed: Vec<(&Path, Option<PathBuf>)> = Vec::new();
        for (index, &(folder, ref incoming)) in staged.iter().enumerate() {
            match put_in_place(folder, incoming) {
                Ok(aside) => placed.push((folder, aside)),
                Err(error) => {
                    put_back(&placed);
                    discard(staged.get(index..).unwrap_or_default());
                    return Err(error);
                }
            }
        }
        for aside in placed.into_iter().filter_map(|(_, aside)| aside) {
            let _ = std::fs::remove_dir_all(aside);
        }
        Ok(())
    }

    /// Backs the saves up on their own before a start, when there are any
    /// and they changed since the newest backup, and keeps the newest
    /// [`AUTOMATIC_KEPT`] backups made that way.
    ///
    /// # Errors
    ///
    /// Returns an error when the backup cannot be made.
    pub(crate) fn before_start(&self, game_dir: Option<&Path>) -> Result<()> {
        let Some(saves) = self.places.saves() else {
            return Ok(());
        };
        let now = fingerprint(saves);
        if now.is_empty() {
            return Ok(());
        }
        let newest = self
            .copies
            .first()
            .map(|backup| fingerprint(&backup.folder.join("saves")));
        if newest.as_ref() == Some(&now) {
            return Ok(());
        }
        self.back_up(AUTOMATIC, game_dir)?;
        for old in backups_in(&self.places.backups)
            .iter()
            .filter(|backup| backup.how == AUTOMATIC)
            .skip(AUTOMATIC_KEPT)
        {
            let _ = std::fs::remove_dir_all(&old.folder);
        }
        Ok(())
    }
}

/// `at` as a backup's name begins: `2026-12-02 14-37-05`.
fn stamp_of(at: Local) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        at.year, at.month, at.day, at.hour, at.minute, at.second
    )
}

/// The moment a backup's name `name` begins with; `None` when it begins
/// with none.
fn stamp(name: &str) -> Option<Local> {
    let number = |range: std::ops::Range<usize>| {
        let digits = name.get(range)?;
        digits
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| digits.parse::<u16>().ok())?
    };
    let made = Local {
        year: number(0..4)?,
        month: number(5..7)?,
        day: number(8..10)?,
        hour: number(11..13)?,
        minute: number(14..16)?,
        second: number(17..19)?,
    };
    (stamp_of(made) == name.get(..19)?).then_some(made)
}

/// `name` in `folder` when nothing there has it, else the first of `name 2`,
/// `name 3` and on that is free.
fn free(folder: &Path, name: &str) -> PathBuf {
    let mut path = folder.join(name);
    let mut again = 2;
    while path.exists() {
        path = folder.join(format!("{name} {again}"));
        again += 1;
    }
    path
}

/// A free name beside `folder` for a folder that stands in for it: its
/// name, a dot and `ending`, numbered when that is taken.
fn beside(folder: &Path, ending: &str) -> PathBuf {
    let name = folder
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    free(
        folder.parent().unwrap_or_else(|| Path::new("")),
        &format!("{name}.{ending}"),
    )
}

/// Removes the copies of `staged`, each a folder and the copy made beside
/// it, that never took their folders' places.
fn discard(staged: &[(&Path, PathBuf)]) {
    for (_, incoming) in staged {
        let _ = std::fs::remove_dir_all(incoming);
    }
}

/// Puts `incoming` in place of `folder`, which is first set aside beside it
/// when it exists: where it was set aside. When `incoming` cannot take its
/// place, `folder` is put back.
///
/// # Errors
///
/// Returns an error when `folder` cannot be set aside or `incoming` cannot
/// take its place.
fn put_in_place(folder: &Path, incoming: &Path) -> Result<Option<PathBuf>> {
    let aside = folder.exists().then(|| beside(folder, SET_ASIDE));
    if let Some(aside) = &aside {
        std::fs::rename(folder, aside)
            .with_context(|| format!("setting {} aside", folder.display()))?;
    }
    if let Err(error) = std::fs::rename(incoming, folder) {
        if let Some(aside) = &aside {
            let _ = std::fs::rename(aside, folder);
        }
        return Err(error).with_context(|| format!("putting the backup in {}", folder.display()));
    }
    Ok(aside)
}

/// Undoes `placed`, each a folder a copy took the place of and where the
/// folder was set aside, the last first: the copy is removed and the folder
/// put back.
fn put_back(placed: &[(&Path, Option<PathBuf>)]) {
    for (folder, aside) in placed.iter().rev() {
        let _ = std::fs::remove_dir_all(folder);
        if let Some(aside) = aside {
            let _ = std::fs::rename(aside, folder);
        }
    }
}

/// Every file below `root` with its size and when it was written, by its
/// path below `root`, sorted; empty when there is none.
fn fingerprint(root: &Path) -> Vec<(PathBuf, u64, Option<SystemTime>)> {
    let mut files = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                folders.push(path);
            } else if let Ok(inside) = path.strip_prefix(root) {
                files.push((inside.to_path_buf(), meta.len(), meta.modified().ok()));
            }
        }
    }
    files.sort();
    files
}

/// Copies the folder `from` to `to`, made with the write guard, file by
/// file; copies keep the time their file was written.
///
/// # Errors
///
/// Returns an error when a folder cannot be made or a file copied.
fn copy_tree(from: &Path, to: &Path, game_dir: Option<&Path>) -> Result<()> {
    ravana_core::guard::create_dir_guarded(to, game_dir)?;
    for entry in std::fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
        let entry = entry.with_context(|| format!("reading {}", from.display()))?;
        let source = entry.path();
        let target = to.join(entry.file_name());
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            copy_tree(&source, &target, game_dir)?;
        } else {
            std::fs::copy(&source, &target)
                .with_context(|| format!("copying {}", source.display()))?;
        }
    }
    Ok(())
}

/// The backups in `folder`, newest first: its folders whose names begin
/// with when they were made.
fn backups_in(folder: &Path) -> Vec<Backup> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut backups: Vec<Backup> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let made = stamp(&name)?;
            let how = name
                .get(20..)
                .unwrap_or_default()
                .trim_end_matches(|c: char| c.is_ascii_digit())
                .trim_end()
                .to_owned();
            Some(Backup {
                saves: saves_in(&entry.path().join("saves")).len(),
                folder: entry.path(),
                made,
                how,
            })
        })
        .collect();
    backups.sort_by(|a, b| b.folder.cmp(&a.folder));
    backups
}

/// The saves below `folder`, in either runtime's layout: a container file
/// `.save` of the old runtime's, or a folder of the fresh runtime's
/// holding versions `v1`, `v2` and on, read at its newest.
fn saves_in(folder: &Path) -> Vec<Save> {
    let mut saves = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        let mut inside = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                inside.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "save")
            {
                saves.push(read_container(&path));
            }
        }
        let newest = inside
            .iter()
            .filter_map(|path| Some((version(path)?, path)))
            .max_by_key(|&(number, _)| number);
        match newest {
            Some((_, path)) => saves.push(read_version(&folder, path)),
            None => folders.extend(inside),
        }
    }
    saves
}

/// The number of a version folder named `v1`, `v2` and on.
fn version(path: &Path) -> Option<u32> {
    path.file_name()?.to_str()?.strip_prefix('v')?.parse().ok()
}

/// 64-bit FNV-1a of `bytes`, as the old runtime checks its saves.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The next `length` bytes of `bytes` from `at`, which moves past them.
fn take<'a>(bytes: &'a [u8], at: &mut usize, length: usize) -> Option<&'a [u8]> {
    let taken = bytes.get(*at..at.checked_add(length)?)?;
    *at += length;
    Some(taken)
}

/// The next length-prefixed text of `bytes` from `at`.
fn text(bytes: &[u8], at: &mut usize) -> Option<String> {
    let length = u32::from_le_bytes(take(bytes, at, 4)?.try_into().ok()?);
    let length = usize::try_from(length).ok()?;
    Some(String::from_utf8_lossy(take(bytes, at, length)?).into_owned())
}

/// A container file of the old runtime's, `bytes`: its name, else its
/// display name, and the size of its blobs; `None` when it is damaged. The
/// file is the magic, both names, the blob count, each blob's name and
/// size, the blobs, then a checksum of it all.
fn container(bytes: &[u8]) -> Option<(String, u64)> {
    let (body, check) = bytes.split_last_chunk::<8>()?;
    if fnv(body) != u64::from_le_bytes(*check) {
        return None;
    }
    let mut at = 0;
    if take(body, &mut at, SAVE_MAGIC.len())? != SAVE_MAGIC {
        return None;
    }
    let name = text(body, &mut at)?;
    let display = text(body, &mut at)?;
    let count = u32::from_le_bytes(take(body, &mut at, 4)?.try_into().ok()?);
    let mut size = 0_u64;
    for _ in 0..count {
        text(body, &mut at)?;
        size = size.saturating_add(u64::from_le_bytes(take(body, &mut at, 8)?.try_into().ok()?));
    }
    let shown = if display.trim().is_empty() {
        name
    } else {
        display
    };
    Some((shown, size))
}

/// The save in the old runtime's container file at `path`, or in its
/// newest earlier version that reads when it is damaged, as the runtime
/// reads it; its file's name and size when none reads.
fn read_container(path: &Path) -> Save {
    let written = std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok();
    let read = std::iter::once(path.to_path_buf())
        .chain(
            EARLIER
                .iter()
                .map(|extension| path.with_extension(extension)),
        )
        .find_map(|file| container(&std::fs::read(file).ok()?));
    let (name, size) = read.unwrap_or_else(|| {
        let stem = path
            .file_stem()
            .map_or_default(|stem| stem.to_string_lossy().into_owned());
        let named = stem.split('~').next().unwrap_or_default().to_owned();
        (named, std::fs::metadata(path).map_or(0, |meta| meta.len()))
    });
    Save {
        name: ravana_core::panel::clean(&name),
        size,
        written,
    }
}

/// The save in `container`, a folder of the fresh runtime's, at its version
/// folder `newest`: its name from its manifest, else from its folder; the
/// size and newest time of its files.
fn read_version(container: &Path, newest: &Path) -> Save {
    let mut size = 0;
    let mut written: Option<SystemTime> = None;
    if let Ok(entries) = std::fs::read_dir(newest) {
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if entry.file_name() != "manifest" {
                size += meta.len();
            }
            if let Ok(modified) = meta.modified() {
                written = Some(written.map_or(modified, |seen| seen.max(modified)));
            }
        }
    }
    let folder_name = container
        .file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned());
    let name = std::fs::read(newest.join("manifest"))
        .ok()
        .and_then(|bytes| manifest_name(&bytes))
        .unwrap_or_else(|| folder_name.split('~').next().unwrap_or_default().to_owned());
    Save {
        name: ravana_core::panel::clean(&name),
        size,
        written,
    }
}

/// The name a version's manifest shows: its second text, the display
/// name, else its first. A manifest is texts one after another, each a
/// 32-bit length and UTF-8.
fn manifest_name(bytes: &[u8]) -> Option<String> {
    let mut at = 0;
    let name = text(bytes, &mut at)?;
    let display = text(bytes, &mut at)?;
    [display, name]
        .into_iter()
        .find(|text| !text.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    use ravana_loader::Runtime;

    use super::{
        ASKED, AUTOMATIC, BEFORE, INCOMING, Places, SAVE_MAGIC, SET_ASIDE, Shelf, UNFINISHED,
        beside, discard, fnv, manifest_name, put_back, put_in_place, stamp,
    };

    /// `texts`, each a 32-bit length and UTF-8, one after another.
    fn texts(texts: &[&str]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for text in texts {
            bytes.extend_from_slice(&u32::try_from(text.len()).unwrap().to_le_bytes());
            bytes.extend_from_slice(text.as_bytes());
        }
        bytes
    }

    /// A container file of the old runtime's named `name`, shown as
    /// `display`, holding one blob of `blob`.
    fn container(name: &str, display: &str, blob: &[u8]) -> Vec<u8> {
        let mut bytes = SAVE_MAGIC.to_vec();
        bytes.extend(texts(&[name, display]));
        bytes.extend_from_slice(&1_u32.to_le_bytes());
        bytes.extend(texts(&["data"]));
        bytes.extend_from_slice(&u64::try_from(blob.len()).unwrap().to_le_bytes());
        bytes.extend_from_slice(blob);
        let check = fnv(&bytes);
        bytes.extend_from_slice(&check.to_le_bytes());
        bytes
    }

    /// The old runtime's places for the game `7952987A` in `data`.
    fn places(data: &Path) -> Places {
        Places::of(Runtime::Old, data, None, "7952987A")
    }

    /// Writes the old runtime's save `name` with `blob` among the saves of
    /// `data`.
    fn save(data: &Path, name: &str, blob: &[u8]) {
        let folder = data
            .join("saves")
            .join("7952987A")
            .join("0009000052415641")
            .join("00000000-0000-0000-0000-00007952987a");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(format!("{name}~0123456789abcdef.save"));
        std::fs::write(file, container(name, name, blob)).unwrap();
    }

    /// Each runtime keeps the game's saves and storage where it does,
    /// under the folder `RAVANA_SAVES` names when it names one.
    #[test]
    fn finds_each_runtimes_places() {
        let data = Path::new(r"C:\Ravana\data");
        let old = Places::of(Runtime::Old, data, None, "7952987A");
        assert_eq!(
            old.saves(),
            Some(data.join("saves").join("7952987A").as_path())
        );
        assert_eq!(old.parts[1].folder, data.join("storage").join("7952987A"));
        assert_eq!(old.backups, data.join("save-backups"));
        let switch = OsStr::new(r"D:\Tests\saves");
        let tested = Places::of(Runtime::Old, data, Some(switch), "7952987A");
        assert_eq!(
            tested.saves(),
            Some(PathBuf::from(r"D:\Tests\saves\7952987A").as_path())
        );
        assert_eq!(
            tested.backups,
            PathBuf::from(r"D:\Tests\saves\save-backups")
        );
        let fresh = Places::of(Runtime::Fresh, data, Some(OsStr::new("")), "7952987A");
        assert_eq!(
            fresh.saves(),
            Some(data.join("7952987A").join("saves").as_path())
        );
        assert_eq!(fresh.parts[1].folder, data.join("7952987A").join("storage"));
        assert_eq!(Places::default().saves(), None);
    }

    /// Saves read in both layouts: a container's display name and the
    /// size of its blobs, its earlier version when it is damaged; a
    /// version folder at its newest, named by its manifest.
    #[test]
    fn reads_both_layouts() {
        let data = tempfile::tempdir().unwrap();
        save(data.path(), "Story", b"twelve bytes");
        let shelf = Shelf::read(places(data.path()));
        assert_eq!(shelf.saves.len(), 1);
        assert_eq!(shelf.saves[0].name, "Story");
        assert_eq!(shelf.saves[0].size, 12);
        assert!(shelf.saves[0].written.is_some());
        let file = std::fs::read_dir(shelf.places.saves().unwrap().join("0009000052415641"))
            .unwrap()
            .flatten()
            .next()
            .unwrap()
            .path();
        let file = std::fs::read_dir(file)
            .unwrap()
            .flatten()
            .next()
            .unwrap()
            .path();
        std::fs::copy(&file, file.with_extension("bak")).unwrap();
        std::fs::write(&file, b"damaged").unwrap();
        assert_eq!(Shelf::read(places(data.path())).saves[0].name, "Story");
        let fresh = Places::of(Runtime::Fresh, data.path(), None, "7952987A");
        for version in [1, 2] {
            let folder = fresh
                .saves()
                .unwrap()
                .join("0009000052415641")
                .join("default")
                .join("Settings~0123456789abcdef")
                .join(format!("v{version}"));
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("manifest"), texts(&["Settings", "", "0"])).unwrap();
            std::fs::write(folder.join("0"), vec![0; version]).unwrap();
        }
        let shelf = Shelf::read(fresh);
        assert_eq!(shelf.saves.len(), 1);
        assert_eq!(
            (shelf.saves[0].name.as_str(), shelf.saves[0].size),
            ("Settings", 2)
        );
        assert_eq!(
            manifest_name(&texts(&["Player", "Story", "Data"])).as_deref(),
            Some("Story")
        );
        assert_eq!(manifest_name(&[1, 0]), None);
        assert_eq!(
            stamp("2026-12-02 14-37-05 auto").map(|at| at.minute),
            Some(37)
        );
        assert_eq!(stamp("notes"), None);
        assert_eq!(stamp("2026-1x-02 14-37-05 auto"), None);
    }

    /// A backup copies the saves and storage; the one before a start only
    /// when the saves changed; nothing is backed up before there are
    /// saves; and bringing one back backs up what was there first, puts
    /// the backup's saves in place and leaves nothing aside.
    #[test]
    fn backs_up_and_brings_back() {
        let data = tempfile::tempdir().unwrap();
        let shelf = Shelf::read(places(data.path()));
        assert_eq!(shelf.back_up(ASKED, None).unwrap(), None);
        shelf.before_start(None).unwrap();
        assert!(!data.path().join("save-backups").exists());
        save(data.path(), "Story", b"old");
        save(data.path(), "Settings", b"s");
        let storage = data
            .path()
            .join("storage")
            .join("7952987A")
            .join("settings");
        std::fs::create_dir_all(&storage).unwrap();
        std::fs::write(storage.join("options"), b"first").unwrap();
        let shelf = Shelf::read(places(data.path()));
        assert_eq!(shelf.saves.len(), 2);
        shelf.before_start(None).unwrap();
        let shelf = Shelf::read(places(data.path()));
        assert_eq!(shelf.copies.len(), 1);
        assert_eq!(shelf.copies[0].how, AUTOMATIC);
        assert_eq!(shelf.copies[0].saves, 2);
        assert!(
            shelf.copies[0]
                .folder
                .join("storage")
                .join("settings")
                .join("options")
                .is_file()
        );
        shelf.before_start(None).unwrap();
        assert_eq!(Shelf::read(places(data.path())).copies.len(), 1);
        let asked = shelf.back_up(ASKED, None).unwrap().unwrap();
        assert!(asked.join("saves").is_dir());
        save(data.path(), "Story", b"newest!");
        std::fs::write(storage.join("options"), b"second").unwrap();
        let shelf = Shelf::read(places(data.path()));
        let story = shelf
            .saves
            .iter()
            .find(|save| save.name == "Story")
            .unwrap();
        assert_eq!(story.size, 7);
        let older = shelf
            .copies
            .iter()
            .find(|copy| copy.how == AUTOMATIC)
            .unwrap()
            .clone();
        shelf.bring_back(&older, None).unwrap();
        let after = Shelf::read(places(data.path()));
        let story = after
            .saves
            .iter()
            .find(|save| save.name == "Story")
            .unwrap();
        assert_eq!(story.size, 3);
        assert_eq!(std::fs::read(storage.join("options")).unwrap(), b"first");
        assert_eq!(after.copies.len(), 3);
        let before = after.copies.iter().find(|copy| copy.how == BEFORE).unwrap();
        let kept = Shelf::read(Places {
            parts: vec![super::Part {
                name: "saves",
                folder: before.folder.join("saves"),
            }],
            backups: PathBuf::new(),
        });
        let story = kept.saves.iter().find(|save| save.name == "Story").unwrap();
        assert_eq!(story.size, 7);
        for part in ["saves", "storage"] {
            let names: Vec<String> = std::fs::read_dir(data.path().join(part))
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(names, ["7952987A"], "{part}");
        }
        let backups: Vec<String> = std::fs::read_dir(data.path().join("save-backups"))
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(backups.len(), 3, "{backups:?}");
        assert!(!backups.iter().any(|name| name.starts_with(UNFINISHED)));
    }

    /// A copy that cannot take a folder's place leaves the folder as it
    /// was, and putting back undoes copies that did take their places,
    /// the folders set aside back where they were.
    #[test]
    fn a_failed_bring_back_changes_nothing() {
        let data = tempfile::tempdir().unwrap();
        let saves = data.path().join("saves");
        std::fs::create_dir_all(&saves).unwrap();
        std::fs::write(saves.join("x.save"), b"mine").unwrap();
        let missing = data.path().join("saves.incoming");
        assert!(put_in_place(&saves, &missing).is_err());
        assert_eq!(std::fs::read(saves.join("x.save")).unwrap(), b"mine");
        let incoming = beside(&saves, INCOMING);
        std::fs::create_dir_all(&incoming).unwrap();
        std::fs::write(incoming.join("x.save"), b"theirs").unwrap();
        let aside = put_in_place(&saves, &incoming).unwrap();
        assert_eq!(std::fs::read(saves.join("x.save")).unwrap(), b"theirs");
        assert!(!incoming.exists());
        put_back(&[(saves.as_path(), aside)]);
        assert_eq!(std::fs::read(saves.join("x.save")).unwrap(), b"mine");
        let left: Vec<_> = std::fs::read_dir(data.path()).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
        let staged = [(saves.as_path(), beside(&saves, INCOMING))];
        std::fs::create_dir_all(&staged[0].1).unwrap();
        discard(&staged);
        assert!(!staged[0].1.exists());
        assert_eq!(beside(&saves, SET_ASIDE), data.path().join("saves.before"));
    }

    /// Only the newest backups made before a start are kept; those asked
    /// for stay.
    #[test]
    fn keeps_the_newest_automatic_backups() {
        let data = tempfile::tempdir().unwrap();
        let backups = data.path().join("save-backups");
        for minute in 0..12 {
            std::fs::create_dir_all(backups.join(format!("2026-12-01 10-{minute:02}-00 auto")))
                .unwrap();
        }
        std::fs::create_dir_all(backups.join("2026-11-30 09-00-00 asked")).unwrap();
        save(data.path(), "Story", b"x");
        Shelf::read(places(data.path())).before_start(None).unwrap();
        let shelf = Shelf::read(places(data.path()));
        let automatic = shelf
            .copies
            .iter()
            .filter(|copy| copy.how == AUTOMATIC)
            .count();
        assert_eq!(automatic, 10);
        assert!(shelf.copies.iter().any(|copy| copy.how == ASKED));
        assert!(!backups.join("2026-12-01 10-00-00 auto").exists());
    }
}
