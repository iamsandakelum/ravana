//! The stale-code checks of `cargo xtask ci`: source files nothing
//! compiles, dependencies nothing uses, public items nothing outside their
//! crate uses, `RAVANA_*` switches the code and the documents disagree on,
//! and paths and commands the documents name that do not exist. Findings
//! listed in `xtask/stale-allow.txt` are tolerated, and a listed finding
//! that no longer occurs is itself a failure, so the list only shrinks. The
//! old runtime's crates are frozen until they are deleted and are not
//! checked.

mod dead;
mod deps;
mod docs;
mod orphans;
mod switches;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::TaskResult;

/// The old runtime's crates: frozen, deleted at the switch-over, and not
/// checked until then.
pub(crate) const FROZEN: [&str; 4] = [
    "crates/ravana-rt",
    "crates/ravana-gpu",
    "crates/ravana-shader",
    "crates/ravana-hle",
];

/// The file of tolerated findings, relative to the workspace root.
const ALLOW: &str = "xtask/stale-allow.txt";

/// A member of the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Member {
    /// Its folder relative to the root, with forward slashes.
    pub(crate) folder: String,
    /// Whether it is one of the [`FROZEN`] crates.
    pub(crate) frozen: bool,
}

/// The workspace's members: every folder under `crates/` and `apps/` that
/// holds a manifest, and `xtask`.
pub(crate) fn members(root: &Path) -> Vec<Member> {
    let mut found = Vec::new();
    for group in ["crates", "apps"] {
        let Ok(entries) = std::fs::read_dir(root.join(group)) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.path().join("Cargo.toml").is_file() {
                let folder = format!("{group}/{}", entry.file_name().to_string_lossy());
                found.push(Member {
                    frozen: FROZEN.contains(&folder.as_str()),
                    folder,
                });
            }
        }
    }
    found.push(Member {
        folder: String::from("xtask"),
        frozen: false,
    });
    found.sort_by(|a, b| a.folder.cmp(&b.folder));
    found
}

/// Every `.rs` file below `folder`, its `target` folders left out, sorted.
pub(crate) fn rust_files(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(next) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if entry.file_name() != "target" {
                    folders.push(path);
                }
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// `path` relative to `root`, with forward slashes.
pub(crate) fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The Markdown files the checks read: the README and everything under
/// `docs/`.
pub(crate) fn documents(root: &Path) -> Vec<PathBuf> {
    let mut found = vec![root.join("README.md")];
    let mut folders = vec![root.join("docs")];
    while let Some(next) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension == "md") {
                found.push(path);
            }
        }
    }
    found.retain(|path| path.is_file());
    found.sort();
    found
}

/// Every finding of the five checks, and of a frozen crate that is gone.
fn findings(root: &Path) -> BTreeSet<String> {
    let members = members(root);
    let mut found = BTreeSet::new();
    found.extend(orphans::check(root, &members));
    found.extend(deps::check(root, &members));
    found.extend(dead::check(root, &members));
    found.extend(switches::check(root, &members));
    found.extend(docs::check(root));
    for frozen in FROZEN {
        if !root.join(frozen).is_dir() {
            found.insert(format!("frozen {frozen} is gone: take it out of FROZEN"));
        }
    }
    found
}

/// The tolerated findings: the lines of [`ALLOW`] that are neither blank
/// nor `#` notes.
fn allowed(root: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(root.join(ALLOW))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// Runs the five checks: fails on any finding not tolerated, and on any
/// tolerated finding that no longer occurs.
///
/// # Errors
///
/// Returns the findings to fix, one a line.
pub(crate) fn run(root: &Path) -> TaskResult {
    let found = findings(root);
    let allowed = allowed(root);
    let new: Vec<&String> = found.difference(&allowed).collect();
    let gone: Vec<&String> = allowed.difference(&found).collect();
    if new.is_empty() && gone.is_empty() {
        println!(
            "stale code: none new ({} tolerated in {ALLOW})",
            allowed.len()
        );
        return Ok(());
    }
    let mut message = String::from("stale code:");
    for finding in new {
        let _ = write!(message, "\n  {finding}");
    }
    for finding in gone {
        let _ = write!(
            message,
            "\n  {finding}: no longer found, take it out of {ALLOW}"
        );
    }
    Err(message)
}

/// Prints every finding, tolerated or not, for filling [`ALLOW`].
pub(crate) fn list(root: &Path) {
    for finding in findings(root) {
        println!("{finding}");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::{Path, PathBuf};

    /// A fresh, empty folder for one test, named `name`.
    pub(crate) fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("ravana-xtask-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    /// Writes `text` to `root/relative`, making its folders.
    pub(crate) fn write(root: &Path, relative: &str, text: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Members are found under crates/ and apps/, with xtask, frozen ones
    /// marked.
    #[test]
    fn finds_members() {
        let root = folder("members");
        write(&root, "crates/ravana-core/Cargo.toml", "");
        write(&root, "crates/ravana-gpu/Cargo.toml", "");
        write(&root, "apps/ravana/Cargo.toml", "");
        write(&root, "crates/notes/readme.txt", "");
        let members = super::members(&root);
        let folders: Vec<&str> = members
            .iter()
            .map(|member| member.folder.as_str())
            .collect();
        assert_eq!(
            folders,
            [
                "apps/ravana",
                "crates/ravana-core",
                "crates/ravana-gpu",
                "xtask"
            ]
        );
        assert!(members[2].frozen && !members[1].frozen);
    }
}
