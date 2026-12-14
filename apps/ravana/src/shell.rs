//! The shell that started Ravana under the compatibility layer that runs
//! Windows programs on Linux. The layer's launcher may start a program in
//! a folder of its own choosing, and the layer does not pass the shell's
//! `PWD` on, so the shell's folder, as `RAVANA_SHELL_DIR` names it (set
//! by Ravana's Linux script) or else a `PWD` a layer passes, is made
//! Ravana's current folder, as a shell's is on Windows, and a file named
//! `./file` is found where the shell is. Linux paths
//! from the root, on the command line or in the switches that name
//! folders and files, are taken as the layer's Windows paths for them,
//! so the processes Ravana starts are handed Windows paths, and the paths
//! Ravana shows are Linux paths. On Windows nothing changes.

use std::path::{Path, PathBuf};

use ravana_core::config::ConfigOverrides;
use ravana_core::switches::{Flag, Rule};

/// `RAVANA_LAYER_PATHS`: `0` leaves the current folder where the layer's
/// launcher started Ravana and takes paths as Windows does.
static LAYER_PATHS: Flag = Flag::new("RAVANA_LAYER_PATHS", Rule::OnUnlessZero);

/// The Linux folder of the shell that started Ravana, as Ravana's Linux
/// script names it.
const SHELL_DIR: &str = "RAVANA_SHELL_DIR";

/// The switches that name a folder or a file.
const PATH_SWITCHES: [&str; 9] = [
    "RAVANA_HOME",
    "RAVANA_GAME_DIR",
    "RAVANA_CONFIG",
    "RAVANA_SAVES",
    "RAVANA_MODS_DIR",
    "RAVANA_STREAMLINE_DIR",
    "RAVANA_AFTERMATH_PATH",
    "RAVANA_PANEL_COPY",
    "RAVANA_RELAY_COPY",
];

/// Whether the shell's folder and Linux paths are followed: under the
/// layer, unless `RAVANA_LAYER_PATHS` is `0`.
fn followed() -> bool {
    ravana_sys::layer::layered() && LAYER_PATHS.on()
}

/// Under the layer: makes the shell's folder Ravana's current folder and
/// the switches that name folders and files Windows paths. Run first, as
/// nothing else reads them yet.
pub(crate) fn follow() {
    if !followed() {
        return;
    }
    let named = [SHELL_DIR, "PWD"]
        .into_iter()
        .find_map(|name| shell_folder(std::env::var(name).ok().as_deref()));
    if let Some(folder) = named {
        let _ = std::env::set_current_dir(folder);
    }
    for name in PATH_SWITCHES {
        let Some(value) = std::env::var_os(name) else {
            continue;
        };
        let converted = ravana_sys::layer::windows_path(Path::new(&value));
        if converted.as_os_str() != value {
            let _ = ravana_sys::process::set_variable(name, converted.as_os_str());
        }
    }
}

/// The Windows path of the shell's folder `pwd`, a Linux path from the
/// root that the layer reaches; none for another, or none at all.
fn shell_folder(pwd: Option<&str>) -> Option<PathBuf> {
    let pwd = pwd.filter(|text| ravana_sys::layer::linux_rooted(text))?;
    let folder = ravana_sys::layer::dos_path(pwd)?;
    folder.is_dir().then_some(folder)
}

/// `path` as Ravana opens it: under the layer a Linux path from the root
/// becomes the layer's Windows path for it; any other kept.
pub(crate) fn path(path: &Path) -> PathBuf {
    if followed() {
        ravana_sys::layer::windows_path(path)
    } else {
        path.to_path_buf()
    }
}

/// `path` as a Linux user knows it, under the layer: its Linux path; none
/// on Windows, with `RAVANA_LAYER_PATHS` at `0`, or where the layer has
/// none for it.
pub(crate) fn linux_path(path: &Path) -> Option<String> {
    if !followed() {
        return None;
    }
    ravana_sys::layer::unix_path(&std::path::absolute(path).ok()?)
}

/// The command line's folders and file in `overrides`, each as [`path`]
/// takes it.
pub(crate) fn overrides(mut overrides: ConfigOverrides) -> ConfigOverrides {
    overrides.game_dir = overrides.game_dir.as_deref().map(path);
    overrides.home = overrides.home.as_deref().map(path);
    overrides.config_file = overrides.config_file.as_deref().map(path);
    overrides
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{path, shell_folder};

    /// A shell's folder is followed only where it is a Linux path from the
    /// root the layer reaches: under the layer a real one is a Windows
    /// folder, on Windows none is; a relative one never is.
    #[test]
    fn follows_the_shells_folder() {
        assert_eq!(shell_folder(None), None);
        assert_eq!(shell_folder(Some("relative/folder")), None);
        assert_eq!(shell_folder(Some("C:\\Games")), None);
        let proc = shell_folder(Some("/proc"));
        assert_eq!(proc.is_some(), ravana_sys::layer::layered(), "{proc:?}");
        if let Some(folder) = proc {
            assert!(folder.join("self").join("status").is_file());
        }
    }

    /// A relative path, `./` and forward slashes included, is kept to be
    /// found from the current folder; a Linux path from the root is a
    /// Windows path to the same file under the layer, kept on Windows.
    #[test]
    fn takes_linux_paths() {
        let relative = Path::new("./bcpack-tables.bin");
        assert_eq!(path(relative), relative);
        let rooted = Path::new("/proc/self/status");
        let taken = path(rooted);
        if ravana_sys::layer::layered() {
            assert!(taken.is_file(), "{}", taken.display());
        } else {
            assert_eq!(taken, rooted);
        }
    }
}
