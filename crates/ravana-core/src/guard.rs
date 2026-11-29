//! Refuses writes into a Ravana source tree or into the game directory.

use std::path::{Component, Path, PathBuf};

use crate::{CoreError, CoreResult};

/// The marker file at the root of every Ravana source tree.
pub const ROOT_MARKER: &str = ".ravana-root";

/// Checks that `path` is outside every Ravana source tree and outside
/// `game_dir`. The path does not have to exist yet.
///
/// # Errors
///
/// Returns [`CoreError::InsideSourceTree`] or
/// [`CoreError::InsideGameDirectory`] for a refused path, and
/// [`CoreError::Io`] when the path cannot be resolved.
pub fn ensure_writable(path: &Path, game_dir: Option<&Path>) -> CoreResult<()> {
    let resolved = resolve(path)?;
    if let Some(root) = source_tree_containing(&resolved) {
        return Err(CoreError::InsideSourceTree {
            path: path.to_path_buf(),
            root,
        });
    }
    if let Some(game_dir) = game_dir {
        let game = resolve(game_dir)?;
        if resolved.starts_with(&game) {
            return Err(CoreError::InsideGameDirectory {
                path: path.to_path_buf(),
                game_dir: game,
            });
        }
    }
    Ok(())
}

/// Checks `dir` with [`ensure_writable`] and then creates it with its parents.
///
/// # Errors
///
/// Returns the guard's error for a refused path, or [`CoreError::Io`] when
/// the directory cannot be created.
pub fn create_dir_guarded(dir: &Path, game_dir: Option<&Path>) -> CoreResult<()> {
    ensure_writable(dir, game_dir)?;
    std::fs::create_dir_all(dir).map_err(|source| CoreError::Io {
        action: "create",
        path: dir.to_path_buf(),
        source,
    })
}

/// Whether `path` is `root` or lies below it, comparing whole components
/// after resolving both, so `cache-old` is not inside `cache`.
///
/// # Errors
///
/// Returns [`CoreError::Io`] when either path cannot be resolved.
pub fn is_within(path: &Path, root: &Path) -> CoreResult<bool> {
    Ok(resolve(path)?.starts_with(resolve(root)?))
}

/// The root of a Ravana source tree that contains `resolved`, if any: the
/// tree this crate was compiled from, or any ancestor holding the marker.
fn source_tree_containing(resolved: &Path) -> Option<PathBuf> {
    let compiled = std::fs::canonicalize(compiled_workspace_root())
        .ok()
        .filter(|root| root.join(ROOT_MARKER).is_file() && resolved.starts_with(root));
    compiled.or_else(|| {
        resolved
            .ancestors()
            .find(|ancestor| ancestor.join(ROOT_MARKER).is_file())
            .map(Path::to_path_buf)
    })
}

/// The workspace root of the source tree this crate was compiled from.
fn compiled_workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

/// Canonicalizes the longest existing prefix of `path` and appends the rest,
/// resolving `.` and `..` in the part that does not exist yet.
///
/// # Errors
///
/// Returns [`CoreError::Io`] when no prefix of the path exists or the
/// working directory is unavailable for a relative path.
fn resolve(path: &Path) -> CoreResult<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|source| CoreError::Io {
                action: "resolve",
                path: path.to_path_buf(),
                source,
            })?
            .join(path)
    };
    let mut existing = absolute.as_path();
    let mut missing = Vec::new();
    loop {
        match std::fs::canonicalize(existing) {
            Ok(mut found) => {
                found.extend(missing.iter().rev());
                return Ok(normalize(&found));
            }
            Err(source) => match (existing.parent(), existing.file_name()) {
                (Some(parent), Some(name)) => {
                    missing.push(name.to_os_string());
                    existing = parent;
                }
                (Some(parent), None) if existing.ends_with("..") => {
                    missing.push("..".into());
                    existing = parent;
                }
                _ => {
                    return Err(CoreError::Io {
                        action: "resolve",
                        path: path.to_path_buf(),
                        source,
                    });
                }
            },
        }
    }
}

/// Drops `.` components and resolves `..` lexically.
fn normalize(path: &Path) -> PathBuf {
    path.components()
        .fold(PathBuf::new(), |mut out, component| {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    out.pop();
                }
                other => out.push(other),
            }
            out
        })
}

#[cfg(test)]
mod tests {
    use super::{ROOT_MARKER, compiled_workspace_root, ensure_writable, is_within};

    /// A path inside the source tree this crate was built from is refused.
    #[test]
    fn source_tree_is_refused() {
        let inside = compiled_workspace_root().join("cache").join("shaders");
        assert!(ensure_writable(&inside, None).is_err());
    }

    /// A `..` that climbs back into the source tree is still refused.
    #[test]
    fn dot_dot_back_into_the_tree_is_refused() {
        let sneaky = compiled_workspace_root()
            .join("crates")
            .join("..")
            .join("new")
            .join("out");
        assert!(ensure_writable(&sneaky, None).is_err());
    }

    /// Another copy of the tree is recognised by its marker file.
    #[test]
    fn marker_identifies_other_copies() {
        let copy = tempfile::tempdir().unwrap();
        std::fs::write(copy.path().join(ROOT_MARKER), "").unwrap();
        assert!(ensure_writable(&copy.path().join("cache"), None).is_err());
    }

    /// The game directory and everything below it are refused.
    #[test]
    fn game_directory_is_refused() {
        let game = tempfile::tempdir().unwrap();
        assert!(ensure_writable(game.path(), Some(game.path())).is_err());
        assert!(ensure_writable(&game.path().join("Saves").join("x"), Some(game.path())).is_err());
    }

    /// An unrelated directory that does not exist yet is accepted.
    #[test]
    fn unrelated_directories_are_accepted() {
        let home = tempfile::tempdir().unwrap();
        let game = tempfile::tempdir().unwrap();
        let target = home.path().join("does").join("not").join("exist");
        assert!(ensure_writable(&target, Some(game.path())).is_ok());
    }

    /// Containment compares whole components.
    #[test]
    fn similar_prefixes_are_not_containment() {
        let base = tempfile::tempdir().unwrap();
        let cache = base.path().join("cache");
        assert!(!is_within(&base.path().join("cache-old"), &cache).unwrap());
        assert!(is_within(&cache.join("a"), &cache).unwrap());
    }
}
