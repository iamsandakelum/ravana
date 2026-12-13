//! Profile-guided optimisation of the release: the build flags of an
//! instrumented build and of one optimised with a profile, where an
//! instrumented build's path counts go, and their merge into one profile
//! with `llvm-profdata` from the toolchain's `llvm-tools` component.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::TaskResult;

/// The folder of Ravana's home an instrumented build writes its path
/// counts to, as the runtime names it.
const FOLDER: &str = "pgo";

/// The ending of a file of path counts.
const COUNTS: &str = "profraw";

/// The merged profile's name in the folder of counts when none is given.
const MERGED: &str = "ravana.profdata";

/// The cfg an instrumented build is compiled with, which turns on the
/// writing of its counts.
const INSTRUMENTED_CFG: &str = "ravana_instrumented";

/// The variables that would take the place of the build flags given here.
const FLAG_VARIABLES: &[&str] = &["RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"];

/// The folder an instrumented build writes its path counts to: `pgo` in
/// Ravana's home, `RAVANA_HOME` when set, else `Ravana` under
/// `%LOCALAPPDATA%`, as the runtime finds it.
///
/// # Errors
///
/// Returns a message when neither is set.
pub(crate) fn counts_folder() -> Result<PathBuf, String> {
    let named = |key: &str| {
        std::env::var_os(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    named("RAVANA_HOME")
        .or_else(|| named("LOCALAPPDATA").map(|base| base.join("Ravana")))
        .map(|home| home.join(FOLDER))
        .ok_or_else(|| String::from("neither RAVANA_HOME nor LOCALAPPDATA names Ravana's home"))
}

/// The build flags of an instrumented build whose counts go to `folder`
/// where the runtime does not name its own file.
pub(crate) fn generate_flags(folder: &Path) -> Vec<String> {
    vec![
        format!("-Cprofile-generate={}", folder.display()),
        String::from("--cfg"),
        String::from(INSTRUMENTED_CFG),
    ]
}

/// The build flags of a build optimised with the profile `profile`,
/// functions whose code changed since the profile was taken built without
/// a word.
pub(crate) fn use_flags(profile: &Path) -> Vec<String> {
    vec![
        format!("-Cprofile-use={}", profile.display()),
        String::from("-Cllvm-args=-no-pgo-warn-mismatch"),
    ]
}

/// Refuses a profile-guided build where a variable would take the place
/// of its build flags.
///
/// # Errors
///
/// Returns a message naming the variable.
pub(crate) fn own_flags() -> TaskResult {
    match FLAG_VARIABLES
        .iter()
        .find(|variable| std::env::var_os(variable).is_some_and(|value| !value.is_empty()))
    {
        Some(variable) => Err(format!(
            "{variable} is set and would take the place of the profile's build flags: unset it"
        )),
        None => Ok(()),
    }
}

/// `cargo xtask pgo-merge [--from FOLDER] [--to FILE]`: merges every file
/// of path counts in the folder, the home's `pgo` folder unless `--from`
/// names one, into the profile `--to` names, `ravana.profdata` in that
/// folder unless given, with the toolchain's `llvm-profdata`. A file cut
/// off as its process ended is left out with a warning.
///
/// # Errors
///
/// Returns a message when an argument is wrong, the profile would land in
/// the repository, `llvm-profdata` is missing, no file of counts is found
/// or the merge fails.
pub(crate) fn merge(root: &Path, flags: &[String]) -> TaskResult {
    let from = match value(flags, "--from")? {
        Some(folder) => PathBuf::from(folder),
        None => counts_folder()?,
    };
    let to = value(flags, "--to")?.map_or_else(|| from.join(MERGED), PathBuf::from);
    let to = std::path::absolute(&to).map_err(|error| format!("{}: {error}", to.display()))?;
    if inside(root, &to) {
        return Err(format!(
            "{} is in the repository: keep profiles out of it",
            to.display()
        ));
    }
    let tool = profdata(root)?;
    let files = counts_in(&from)?;
    if files.is_empty() {
        return Err(format!(
            "{} holds no .{COUNTS} file: play a build from cargo xtask dist --pgo-generate first",
            from.display()
        ));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    let status = Command::new(&tool)
        .arg("merge")
        .arg("--failure-mode=all")
        .arg("-o")
        .arg(&to)
        .args(&files)
        .status()
        .map_err(|error| format!("{} could not start: {error}", tool.display()))?;
    if !status.success() {
        return Err(format!("llvm-profdata merge failed ({status})"));
    }
    let size = std::fs::metadata(&to)
        .map_err(|error| format!("{}: {error}", to.display()))?
        .len();
    println!(
        "pgo-merge: {} file(s) of counts in {} merged into {} ({:.1} MB)",
        files.len(),
        from.display(),
        to.display(),
        f64::from(u32::try_from(size).unwrap_or(u32::MAX)) / 1_048_576.0
    );
    println!(
        "pgo-merge: build the release with cargo xtask dist --pgo-use {}",
        to.display()
    );
    Ok(())
}

/// The value given after `name` in `flags`, if `name` is there.
///
/// # Errors
///
/// Returns a message when `name` ends the line.
pub(crate) fn value<'a>(flags: &'a [String], name: &str) -> Result<Option<&'a str>, String> {
    match flags.iter().position(|flag| flag == name) {
        Some(at) => flags
            .get(at + 1)
            .map(|value| Some(value.as_str()))
            .ok_or_else(|| format!("{name} needs a value")),
        None => Ok(None),
    }
}

/// Whether `path`, absolute, lies in the repository at `root`, whatever
/// the case of its letters.
fn inside(root: &Path, path: &Path) -> bool {
    let plain = |path: &Path| path.to_string_lossy().replace('\\', "/").to_lowercase();
    let root = plain(root);
    plain(path).starts_with(&format!("{}/", root.trim_end_matches('/')))
}

/// The files of path counts in `folder`, sorted.
///
/// # Errors
///
/// Returns a message when the folder cannot be read.
fn counts_in(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let entries =
        std::fs::read_dir(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ending| ending.eq_ignore_ascii_case(COUNTS))
        })
        .collect();
    files.sort();
    Ok(files)
}

/// `llvm-profdata` of the toolchain `root` builds with, from its
/// `llvm-tools` component.
///
/// # Errors
///
/// Returns a message when `rustc` cannot say where its toolchain is, or
/// when the component is not installed.
fn profdata(root: &Path) -> Result<PathBuf, String> {
    let sysroot = rustc(root, &["--print", "sysroot"])?;
    let about = rustc(root, &["-vV"])?;
    let host = about
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .ok_or("rustc -vV names no host")?;
    let tool = Path::new(sysroot.trim())
        .join("lib")
        .join("rustlib")
        .join(host.trim())
        .join("bin")
        .join("llvm-profdata.exe");
    if tool.is_file() {
        Ok(tool)
    } else {
        Err(format!(
            "the toolchain's llvm-tools component is missing ({} is not there): install it with rustup component add llvm-tools",
            tool.display()
        ))
    }
}

/// What `rustc` with `args` prints in `root`, where the repository's
/// toolchain applies.
///
/// # Errors
///
/// Returns a message when `rustc` cannot start or fails.
fn rustc(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("rustc")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|error| format!("rustc could not start: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "rustc {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{generate_flags, inside, use_flags, value};

    /// A value follows its flag; a flag at the end of the line has none.
    #[test]
    fn values_follow_their_flags() {
        let flags = [String::from("--to"), String::from(r"D:\p.profdata")];
        assert_eq!(value(&flags, "--to"), Ok(Some(r"D:\p.profdata")));
        assert_eq!(value(&flags, "--from"), Ok(None));
        assert!(value(&[String::from("--from")], "--from").is_err());
    }

    /// A profile in the repository is found there whatever the case of
    /// its letters and the way its separators lean; one beside it is not.
    #[test]
    fn profiles_in_the_repository_are_found() {
        let root = Path::new(r"D:\Src\Ravana");
        assert!(inside(root, Path::new(r"d:\src\ravana\target\p.profdata")));
        assert!(inside(root, Path::new("D:/Src/Ravana/p.profdata")));
        assert!(!inside(root, Path::new(r"D:\Src\Ravana-next\p.profdata")));
        assert!(!inside(root, Path::new(r"C:\Users\you\p.profdata")));
    }

    /// An instrumented build carries its cfg beside the counting flag; an
    /// optimised one takes the profile and builds changed code quietly.
    #[test]
    fn flags_of_each_build() {
        assert_eq!(
            generate_flags(Path::new(r"C:\home\pgo")),
            [
                r"-Cprofile-generate=C:\home\pgo",
                "--cfg",
                "ravana_instrumented"
            ]
        );
        assert_eq!(
            use_flags(Path::new(r"C:\p.profdata")),
            [
                r"-Cprofile-use=C:\p.profdata",
                "-Cllvm-args=-no-pgo-warn-mismatch"
            ]
        );
    }
}
