//! Source files nothing compiles: every `.rs` file of a member must be
//! reached from one of its roots through `mod name;` declarations, with or
//! without a `#[path]` attribute. Rust never notices such a file.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::{Member, relative, rust_files};
use crate::lexer::{Token, lex};

/// The folders whose files are each a crate root of their own.
const ROOT_FOLDERS: [&str; 4] = ["src/bin", "examples", "tests", "benches"];

/// The findings: `orphans <path>` for each file no root reaches.
pub(super) fn check(root: &Path, members: &[Member]) -> Vec<String> {
    let mut found = Vec::new();
    for member in members.iter().filter(|member| !member.frozen) {
        let folder = root.join(&member.folder);
        let roots = roots(&folder);
        let mut reached: BTreeSet<PathBuf> = BTreeSet::new();
        let mut waiting: Vec<(PathBuf, bool)> =
            roots.iter().map(|file| (file.clone(), true)).collect();
        while let Some((file, is_root)) = waiting.pop() {
            if !reached.insert(file.clone()) {
                continue;
            }
            for child in children(&file, is_root) {
                waiting.push((child, false));
            }
        }
        for file in rust_files(&folder) {
            if !reached.contains(&file) {
                found.push(format!("orphans {}", relative(root, &file)));
            }
        }
    }
    found
}

/// The crate roots in `folder`: `src/lib.rs`, `src/main.rs`, `build.rs`, and
/// every file directly in `src/bin`, `examples`, `tests` and `benches`.
pub(crate) fn roots(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = ["src/lib.rs", "src/main.rs", "build.rs"]
        .iter()
        .map(|file| folder.join(file))
        .filter(|path| path.is_file())
        .collect();
    for root_folder in ROOT_FOLDERS {
        if let Ok(entries) = std::fs::read_dir(folder.join(root_folder)) {
            found.extend(
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|extension| extension == "rs")),
            );
        }
    }
    found
}

/// The files `file` declares as modules; `is_root` when it is a crate root,
/// whose modules sit beside it as those of `lib.rs` and `mod.rs` do.
fn children(file: &Path, is_root: bool) -> Vec<PathBuf> {
    let Ok(source) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    let lines: Vec<&str> = source.lines().collect();
    let lexemes = lex(&source);
    let mut found = Vec::new();
    for window in lexemes.windows(3) {
        let [first, second, third] = window else {
            continue;
        };
        let (Token::Ident("mod"), Token::Ident(name), Token::Punct(';')) =
            (first.token, second.token, third.token)
        else {
            continue;
        };
        found.push(module_file(file, is_root, name, &lines, first.line));
    }
    found
}

/// The file of module `name`, declared by `mod name;` on line `line`
/// (1-based) of `file`, whose `lines` are given; `is_root` when `file` is
/// a crate root.
pub(crate) fn module_file(
    file: &Path,
    is_root: bool,
    name: &str,
    lines: &[&str],
    line: usize,
) -> PathBuf {
    if let Some(path) = path_attribute(lines, line) {
        return file.parent().unwrap_or(file).join(path);
    }
    let base = folder_of(file, is_root);
    let flat = base.join(format!("{name}.rs"));
    let nested = base.join(name).join("mod.rs");
    if nested.is_file() && !flat.is_file() {
        nested
    } else {
        flat
    }
}

/// The folder `file`'s child modules live in: its own folder for a crate
/// root, `lib.rs`, `main.rs` or `mod.rs`, else the folder named after it.
fn folder_of(file: &Path, is_root: bool) -> PathBuf {
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if is_root || matches!(name, "lib.rs" | "main.rs" | "mod.rs") {
        file.parent().map_or_else(PathBuf::new, Path::to_path_buf)
    } else {
        file.with_extension("")
    }
}

/// The path a `#[path = "..."]` attribute gives the module declared on
/// line `line` (1-based): only the attributes and doc comments directly
/// above the declaration count.
fn path_attribute(lines: &[&str], line: usize) -> Option<String> {
    let above = lines.get(..line.saturating_sub(1))?;
    for text in above.iter().rev().map(|text| text.trim()) {
        if let Some(rest) = text.strip_prefix("#[path") {
            let quoted = rest
                .trim_start()
                .strip_prefix('=')?
                .trim()
                .strip_prefix('"')?;
            return quoted.split('"').next().map(str::to_owned);
        }
        if !(text.starts_with("#[") || text.starts_with("///")) {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::tests::{folder, write};
    use super::super::{Member, members};
    use super::check;

    /// A file no `mod` reaches is found; files reached through nested
    /// modules, `mod.rs`, `#[path]`, tests and build scripts are not.
    #[test]
    fn finds_files_nothing_compiles() {
        let root = folder("orphans");
        write(&root, "crates/a/Cargo.toml", "");
        write(&root, "crates/a/build.rs", "fn main() {}");
        write(
            &root,
            "crates/a/src/lib.rs",
            "//! A.\nmod one;\nmod two;\n#[path = \"odd_name.rs\"]\nmod three;\n",
        );
        write(&root, "crates/a/src/one.rs", "//! One.\nmod inner;\n");
        write(&root, "crates/a/src/one/inner.rs", "//! Inner.\n");
        write(&root, "crates/a/src/two/mod.rs", "//! Two.\n");
        write(&root, "crates/a/src/odd_name.rs", "//! Three.\n");
        write(&root, "crates/a/tests/whole.rs", "mod helpers;\n");
        write(&root, "crates/a/tests/helpers.rs", "");
        write(&root, "crates/a/src/forgotten.rs", "//! Never declared.\n");
        write(
            &root,
            "crates/a/src/one/lost.rs",
            "//! Never declared either.\n",
        );
        let all: Vec<Member> = members(&root)
            .into_iter()
            .filter(|member| member.folder == "crates/a")
            .collect();
        let found = check(&root, &all);
        assert_eq!(
            found,
            [
                "orphans crates/a/src/forgotten.rs",
                "orphans crates/a/src/one/lost.rs"
            ]
        );
    }
}
