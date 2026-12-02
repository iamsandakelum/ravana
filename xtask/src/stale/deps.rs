//! Dependencies nothing uses: every dependency a member names in its
//! manifest must be named in its Rust sources, and every entry of
//! `[workspace.dependencies]` must be named by some member's manifest.

use std::collections::BTreeSet;
use std::path::Path;

use super::{Member, rust_files};
use crate::lexer::{Token, lex};

/// The findings: `deps <member> <dependency>` and `deps workspace
/// <dependency>`.
pub(super) fn check(root: &Path, members: &[Member]) -> Vec<String> {
    let mut found = Vec::new();
    let mut named: BTreeSet<String> = BTreeSet::new();
    for member in members {
        let folder = root.join(&member.folder);
        let manifest = std::fs::read_to_string(folder.join("Cargo.toml")).unwrap_or_default();
        let dependencies = dependencies(&manifest);
        named.extend(dependencies.iter().cloned());
        if member.frozen {
            continue;
        }
        let used = identifiers(&folder);
        for dependency in dependencies {
            if !used.contains(&dependency.replace('-', "_")) {
                found.push(format!("deps {} {dependency}", member.folder));
            }
        }
    }
    let workspace = std::fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default();
    for dependency in section_keys(&workspace, |section| section == "workspace.dependencies") {
        if !named.contains(&dependency) {
            found.push(format!("deps workspace {dependency}"));
        }
    }
    found
}

/// The dependencies `manifest` names, normal, dev, build and target
/// specific alike.
fn dependencies(manifest: &str) -> Vec<String> {
    let mut found = section_keys(manifest, |section| {
        section.ends_with("dependencies") && !section.starts_with("workspace")
    });
    for line in manifest.lines().map(str::trim) {
        let Some(section) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        else {
            continue;
        };
        for kind in ["dependencies.", "dev-dependencies.", "build-dependencies."] {
            if let Some(name) = section.trim().strip_prefix(kind) {
                found.push(name.trim().to_owned());
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// The keys of the TOML sections of `text` that `wanted` picks, such as the
/// `name` of `name = "1"` and of `name.workspace = true`.
fn section_keys(text: &str, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let mut found = Vec::new();
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            inside = wanted(section.trim());
            continue;
        }
        if !inside || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, _)) = line.split_once('=') {
            let name = key
                .trim()
                .split('.')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"');
            if !name.is_empty() {
                found.push(name.to_owned());
            }
        }
    }
    found
}

/// Every identifier in the Rust sources below `folder`.
fn identifiers(folder: &Path) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for file in rust_files(folder) {
        let Ok(source) = std::fs::read_to_string(&file) else {
            continue;
        };
        for lexeme in lex(&source) {
            if let Token::Ident(name) = lexeme.token {
                found.insert(name.to_owned());
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::members;
    use super::super::tests::{folder, write};
    use super::check;

    /// A dependency no source names, and a workspace entry no member names,
    /// are found; used ones, with dashes and in build scripts, are not.
    #[test]
    fn finds_unused_dependencies() {
        let root = folder("deps");
        write(
            &root,
            "Cargo.toml",
            "[workspace]\nmembers = []\n\n[workspace.dependencies]\nserde = \"1\"\nwalkdir = \"2\"\nzlib-rs = \"1\"\n",
        );
        write(
            &root,
            "crates/a/Cargo.toml",
            "[package]\nname = \"a\"\n\n[dependencies]\nserde.workspace = true\nzlib-rs.workspace = true\nunused-thing = \"1\"\n\n[build-dependencies]\ncc = \"1\"\n",
        );
        write(
            &root,
            "crates/a/src/lib.rs",
            "//! A.\nuse serde::Deserialize;\nfn f() { zlib_rs::x(); }\n",
        );
        write(
            &root,
            "crates/a/build.rs",
            "fn main() { cc::Build::new(); }\n",
        );
        let found = check(&root, &members(&root));
        assert_eq!(
            found,
            ["deps crates/a unused-thing", "deps workspace walkdir"]
        );
    }
}
