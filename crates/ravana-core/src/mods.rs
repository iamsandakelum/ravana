//! Mods: the `.dll` and `.asi` files a player puts in the mods folders,
//! loaded into the game's process before the game starts. The folders are
//! searched in order, `RAVANA_MODS_DIR` when set, then `mods` beside
//! `ravana.exe`, then `mods` in Ravana's home; within a folder the files go
//! by name, and a name an earlier folder held is skipped. In a folder with
//! a plugin host Ravana knows ([`HOSTS`]), its `.asi` files are left to the
//! host once it loads, as it loads the files beside it itself; where it
//! does not load, they are loaded as without it. A script extender laid
//! beside `ravana.exe`, its core (`EXTENDER`) with the loader that starts
//! it (`EXTENDER_LOADER`), is started first through that loader, as
//! Windows would start it in a process whose program lay beside it. The
//! hosts and the extender are known by the length and the FNV-1a 64 of
//! their file names, so no name a mod tool takes from the game sits in the
//! source. Nothing is ever written to these folders.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The name of a mods folder.
pub const FOLDER: &str = "mods";

/// A file known by the length of its name and the FNV-1a 64 of the name
/// in lower case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    /// The length of the name.
    pub length: usize,
    /// The FNV-1a 64 of the name in lower case.
    pub hash: u64,
}

impl Known {
    /// Whether `name`, in lower case, is this file's.
    pub fn is(self, name: &str) -> bool {
        name.len() == self.length && fnv1a(name.as_bytes()) == self.hash
    }
}

/// The FNV-1a 64 of `bytes`.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The plugin hosts Ravana knows, which load the `.asi` files beside them
/// themselves.
pub const HOSTS: [Known; 1] = [Known {
    length: 12,
    hash: 0x1ea6_68f3_cbda_55d9,
}];

/// The core of the script extender Ravana knows, laid beside `ravana.exe`.
const EXTENDER: Known = Known {
    length: 13,
    hash: 0xbaae_7cec_3bab_e420,
};

/// The loader beside the extender's core that starts it.
const EXTENDER_LOADER: &str = "xinput1_4.dll";

/// What happened to a mod file as the folders were loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Loaded.
    Loaded(PathBuf),
    /// Not loaded: Windows refused it with this error.
    Failed(PathBuf, u32),
    /// An `.asi` file beside a plugin host that loaded, left to the host,
    /// which loads it itself.
    LeftToHost {
        /// The `.asi` file.
        file: PathBuf,
        /// The host.
        host: PathBuf,
    },
    /// Skipped: a file of the same name in an earlier folder came first.
    Skipped(PathBuf),
}

/// The folders searched for mods, in order: `extra` when given, `mods`
/// beside `ravana.exe` in `program` when known, and `mods` in `home`; a
/// folder named twice is searched once.
pub fn folders(extra: Option<PathBuf>, program: Option<&Path>, home: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let candidates = extra
        .into_iter()
        .chain(program.map(|folder| folder.join(FOLDER)))
        .chain(std::iter::once(home.join(FOLDER)));
    for folder in candidates {
        if !found.iter().any(|seen| same_folder(seen, &folder)) {
            found.push(folder);
        }
    }
    found
}

/// Whether `one` and `other` name the same folder, letters' case aside.
fn same_folder(one: &Path, other: &Path) -> bool {
    one.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&other.as_os_str().to_string_lossy())
}

/// The mod files of `folder`, its `.dll` and `.asi` files, sorted by name;
/// none where the folder is absent or cannot be read.
pub fn files(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .filter(|path| is_mod(path))
        .collect();
    files.sort_by_key(|path| lower_name(path));
    files
}

/// Whether `path` names a mod file, a `.dll` or `.asi` file.
fn is_mod(path: &Path) -> bool {
    has_extension(path, "dll") || has_extension(path, "asi")
}

/// Whether `path` ends in `extension`, letters' case aside.
fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|found| found.eq_ignore_ascii_case(extension))
}

/// The file name of `path` in lower case; empty for a path with none.
fn lower_name(path: &Path) -> String {
    path.file_name().map_or_else(String::new, |name| {
        name.to_string_lossy().to_ascii_lowercase()
    })
}

/// The loader of the script extender laid beside `ravana.exe` in
/// `program`: `EXTENDER_LOADER` where `EXTENDER` lies beside it; none
/// where either is absent.
pub fn extender(program: &Path) -> Option<PathBuf> {
    extender_with(program, EXTENDER)
}

/// The loader in `program` of a script extender whose core is `core`:
/// [`EXTENDER_LOADER`] where a file `core` names lies beside it.
fn extender_with(program: &Path, core: Known) -> Option<PathBuf> {
    let loader = program.join(EXTENDER_LOADER);
    if !loader.is_file() {
        return None;
    }
    let entries = std::fs::read_dir(program).ok()?;
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .any(|entry| core.is(&lower_name(&entry.path())))
        .then_some(loader)
}

/// Loads the mod files of `folders`, each folder's files in the order
/// given, with `load`, telling `event` what happened to each: a name an
/// earlier folder held is skipped; in a folder with a plugin host of
/// [`HOSTS`] the host goes before its `.asi` files, which are left to it
/// once it has loaded and loaded after it where it did not.
pub fn load_folders(
    folders: Vec<Vec<PathBuf>>,
    load: impl FnMut(&Path) -> Result<(), u32>,
    event: impl FnMut(Event),
) {
    load_with_hosts(folders, &HOSTS, load, event);
}

/// [`load_folders`], the plugin hosts being those `hosts` names.
fn load_with_hosts(
    folders: Vec<Vec<PathBuf>>,
    hosts: &[Known],
    mut load: impl FnMut(&Path) -> Result<(), u32>,
    mut event: impl FnMut(Event),
) {
    let mut seen: HashSet<String> = HashSet::new();
    let mut load_one = |path: PathBuf, event: &mut dyn FnMut(Event)| -> bool {
        match load(&path) {
            Ok(()) => {
                event(Event::Loaded(path));
                true
            }
            Err(code) => {
                event(Event::Failed(path, code));
                false
            }
        }
    };
    for files in folders {
        let host = files
            .iter()
            .find(|path| {
                let name = lower_name(path);
                hosts.iter().any(|host| host.is(&name)) && !seen.contains(&name)
            })
            .cloned();
        let mut waiting: Vec<PathBuf> = Vec::new();
        let mut host_loaded = false;
        if let Some(host) = &host {
            seen.insert(lower_name(host));
            host_loaded = load_one(host.clone(), &mut event);
        }
        for path in files {
            if host.as_ref() == Some(&path) {
                continue;
            }
            if !seen.insert(lower_name(&path)) {
                event(Event::Skipped(path));
                continue;
            }
            if host.is_some() && has_extension(&path, "asi") {
                waiting.push(path);
            } else {
                load_one(path, &mut event);
            }
        }
        for file in waiting {
            match &host {
                Some(host) if host_loaded => event(Event::LeftToHost {
                    file,
                    host: host.clone(),
                }),
                _ => {
                    load_one(file, &mut event);
                }
            }
        }
    }
}

/// What the mods of `folders` come to before a start, every file taken to
/// load as it would: the files to load and those left to a host, those
/// skipped as an earlier folder held their name, in the order they go.
pub fn planned(folders: &[PathBuf]) -> Vec<Event> {
    let mut events = Vec::new();
    load_folders(
        folders.iter().map(|folder| files(folder)).collect(),
        |_| Ok(()),
        |event| events.push(event),
    );
    events
}

/// The name a player knows `path` by: its file name.
pub fn name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests;
