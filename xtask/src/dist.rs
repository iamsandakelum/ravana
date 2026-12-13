//! Builds the release as one file: the runtime library first, then
//! `ravana.exe` with it built in, so a player gets a single program and
//! nothing beside it. No BCPack tables go in: each player imports a copy
//! of their own with `ravana get bcpack FILE`. With `--pgo-generate` the
//! build counts the paths its code runs, for a profile; with `--pgo-use
//! FILE` it is optimised with that profile.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{TaskResult, pgo};

/// The runtime library's package.
const RUNTIME_PACKAGE: &str = "ravana-runtime";

/// The runtime library's file.
const RUNTIME_FILE: &str = "ravana_runtime.dll";

/// The variable that hands the runtime library to `ravana.exe`'s build.
const RUNTIME_VARIABLE: &str = "RAVANA_EMBED_RUNTIME";

/// The target a profile-guided build names, so its flags reach the
/// release's code alone and never the build scripts and macros the build
/// runs.
const TARGET: &str = "x86_64-pc-windows-msvc";

/// What a release build is made as.
#[derive(Debug, PartialEq, Eq)]
enum Kind {
    /// The release as it always is.
    Plain,
    /// Instrumented: it counts the paths its code runs, the counts going to
    /// the folder named where a module does not name its own file.
    Instrumented(PathBuf),
    /// Optimised with the profile at the path.
    Guided(PathBuf),
}

/// Builds `ravana.exe` with the runtime library inside it, in the `dist`
/// folder of the build's target folder: `CARGO_TARGET_DIR` when set, else
/// `target` under `root`; a profile-guided build in the `dist` folder of
/// its target's folder there. `flags` may ask for `--pgo-generate` or
/// `--pgo-use FILE`.
///
/// # Errors
///
/// Returns a message when the flags are wrong or a build step fails.
pub(crate) fn run(root: &Path, flags: &[String]) -> TaskResult {
    let kind = kind(flags)?;
    let mut extra: Vec<String> = Vec::new();
    let mut built = target(root);
    let rustflags = match &kind {
        Kind::Plain => None,
        Kind::Instrumented(folder) => Some(pgo::generate_flags(folder)),
        Kind::Guided(profile) => Some(pgo::use_flags(profile)),
    };
    if let Some(rustflags) = rustflags {
        pgo::own_flags()?;
        extra.extend([
            String::from("--target"),
            String::from(TARGET),
            String::from("--config"),
            target_flags(&rustflags),
        ]);
        built.push(TARGET);
    }
    built.push("dist");
    let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
    let mut runtime = vec!["build", "--profile", "dist", "-p", RUNTIME_PACKAGE];
    runtime.extend(&extra);
    cargo(root, &runtime, &[])?;
    let library = built.join(RUNTIME_FILE);
    if !library.is_file() {
        return Err(format!("{} was not built", library.display()));
    }
    let mut program = vec![
        "build",
        "--profile",
        "dist",
        "-p",
        "ravana",
        "--bin",
        "ravana",
    ];
    program.extend(&extra);
    cargo(
        root,
        &program,
        &[(RUNTIME_VARIABLE, library.to_string_lossy().into_owned())],
    )?;
    let program = built.join("ravana.exe");
    let size = std::fs::metadata(&program)
        .map_err(|error| format!("{}: {error}", program.display()))?
        .len();
    let megabytes = f64::from(u32::try_from(size).unwrap_or(u32::MAX)) / 1_048_576.0;
    match &kind {
        Kind::Plain => println!(
            "single-file build: {} ({megabytes:.1} MB, runtime built in)",
            program.display()
        ),
        Kind::Instrumented(folder) => {
            println!(
                "instrumented single-file build, not for release: {} ({megabytes:.1} MB, runtime built in)",
                program.display()
            );
            println!(
                "its path counts go to the pgo folder of Ravana's home, {} here; merge them with cargo xtask pgo-merge",
                folder.display()
            );
        }
        Kind::Guided(profile) => println!(
            "single-file build optimised with {}: {} ({megabytes:.1} MB, runtime built in)",
            profile.display(),
            program.display()
        ),
    }
    Ok(())
}

/// What `flags` ask the build to be made as.
///
/// # Errors
///
/// Returns a message when they ask for both profile-guided kinds, name no
/// profile, a profile that is not a file, or a flag `dist` does not know.
fn kind(flags: &[String]) -> Result<Kind, String> {
    let known = ["--pgo-generate", "--pgo-use"];
    let profile = pgo::value(flags, "--pgo-use")?;
    if let Some(unknown) = flags
        .iter()
        .find(|flag| flag.starts_with("--") && !known.contains(&flag.as_str()))
    {
        return Err(format!("dist does not know {unknown}"));
    }
    let generate = flags.iter().any(|flag| flag == "--pgo-generate");
    match (generate, profile) {
        (true, Some(_)) => Err(String::from(
            "--pgo-generate and --pgo-use make two different builds: ask for one",
        )),
        (true, None) => Ok(Kind::Instrumented(pgo::counts_folder()?)),
        (false, Some(profile)) => {
            let profile =
                std::path::absolute(profile).map_err(|error| format!("{profile}: {error}"))?;
            if profile.is_file() {
                Ok(Kind::Guided(profile))
            } else {
                Err(format!(
                    "{} is not a profile file: merge one with cargo xtask pgo-merge",
                    profile.display()
                ))
            }
        }
        (false, None) => Ok(Kind::Plain),
    }
}

/// The `--config` value adding `rustflags` to the flags the repository's
/// own configuration gives [`TARGET`].
fn target_flags(rustflags: &[String]) -> String {
    let quoted: Vec<String> = rustflags
        .iter()
        .map(|flag| format!("\"{}\"", flag.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect();
    format!("target.{TARGET}.rustflags=[{}]", quoted.join(","))
}

/// The build's target folder: `CARGO_TARGET_DIR` when set, as cargo itself
/// reads it, else `target` under `root`.
fn target(root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from)
}

/// Runs cargo with `args` in `root`, with the variables of `embedded` set.
///
/// # Errors
///
/// Returns a message when cargo cannot start or fails.
fn cargo(root: &Path, args: &[&str], embedded: &[(&str, String)]) -> TaskResult {
    let mut command = Command::new("cargo");
    command.args(args).current_dir(root);
    for (variable, value) in embedded {
        command.env(variable, value);
    }
    let status = command
        .status()
        .map_err(|error| format!("cargo could not start: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("cargo {} failed", args.join(" ")))
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, kind, target_flags};

    /// The flags of a profile-guided build reach the target's own flags,
    /// quoted for the configuration.
    #[test]
    fn flags_reach_the_target() {
        assert_eq!(
            target_flags(&[
                String::from(r"-Cprofile-use=C:\p.profdata"),
                String::from("--cfg"),
            ]),
            r#"target.x86_64-pc-windows-msvc.rustflags=["-Cprofile-use=C:\\p.profdata","--cfg"]"#
        );
    }

    /// No flag is the plain release; both kinds at once, a profile that is
    /// not there, a missing profile and an unknown flag are refused.
    #[test]
    fn kinds_follow_the_flags() {
        assert_eq!(kind(&[]), Ok(Kind::Plain));
        let flag = String::from;
        assert!(kind(&[flag("--pgo-generate"), flag("--pgo-use"), flag("p")]).is_err());
        assert!(kind(&[flag("--pgo-use"), flag("no such profile.profdata")]).is_err());
        assert!(kind(&[flag("--pgo-use")]).is_err());
        assert!(kind(&[flag("--pgo")]).is_err());
    }
}
