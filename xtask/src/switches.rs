//! The switches check of `cargo xtask ci`: FLAGS.md must give every
//! `RAVANA_` switch the code quotes outside its tests a row of its own, a
//! table row whose first cell names it, and every name the file holds must
//! still be quoted, so it neither misses a switch nor keeps one that is
//! gone. A name counts where a string literal holds
//! it in a file a crate root reaches through `mod` declarations, or where
//! the Linux script in `linux/` uses it. Tests are
//! left out: the roots in `tests` and `benches`, modules declared under
//! `#[cfg(test)]`, and every item marked `#[cfg(test)]` or `#[test]`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::TaskResult;
use crate::lexer::{Lexeme, Token, lex_all};
use crate::stale::{members, orphans, relative};

/// The file listing the switches, relative to the workspace root.
const FLAGS: &str = "FLAGS.md";

/// What every switch's name starts with.
const PREFIX: &str = "RAVANA_";

/// The folder of the Linux script, whose switches count beside the code's.
const LINUX: &str = "linux";

/// The folders of a member whose crate roots are tests.
const TEST_FOLDERS: [&str; 2] = ["tests", "benches"];

/// Checks the file against the code.
///
/// # Errors
///
/// Returns each name quoted without a row, with the first place that
/// quotes it, and each name the file holds that is no longer quoted; or a
/// message when FLAGS.md cannot be read.
pub(crate) fn run(root: &Path) -> TaskResult {
    let flags = std::fs::read_to_string(root.join(FLAGS))
        .map_err(|error| format!("switches: cannot read {FLAGS}: {error}"))?;
    let listed = listed(&flags);
    let quoted = quoted(root);
    let problems = problems(&quoted, &listed);
    if problems.is_empty() {
        println!(
            "switches: the {} quoted outside tests all have a row in {FLAGS}",
            quoted.len()
        );
        return Ok(());
    }
    Err(format!(
        "switches: {} problem(s):\n  {}",
        problems.len(),
        problems.join("\n  ")
    ))
}

/// The problems of `quoted` against `listed`: each quoted name without a
/// row, then each name the file holds that nothing quotes.
fn problems(quoted: &BTreeMap<String, String>, listed: &Listed) -> Vec<String> {
    let missing = quoted
        .iter()
        .filter(|(name, _)| !listed.rows.contains(*name))
        .map(|(name, place)| format!("{name}, quoted at {place}, has no row in {FLAGS}"));
    let gone = listed
        .named
        .iter()
        .filter(|name| !quoted.contains_key(*name))
        .map(|name| format!("{name} is in {FLAGS}, but nothing outside tests quotes it"));
    missing.chain(gone).collect()
}

/// The names the file holds.
#[derive(Debug, Default, PartialEq, Eq)]
struct Listed {
    /// Those the first cell of a table row names.
    rows: BTreeSet<String>,
    /// Every one, rows, prose and code blocks alike.
    named: BTreeSet<String>,
}

/// The names `flags` holds, the whole file: a line outside a code block
/// that starts with `|` is a table row, whose first cell names its
/// switches; every line names.
fn listed(flags: &str) -> Listed {
    let mut fenced = false;
    let mut found = Listed::default();
    for line in flags.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            fenced = !fenced;
        } else if !fenced && let Some(cells) = trimmed.strip_prefix('|') {
            let first = cells.split('|').next().unwrap_or_default();
            found.rows.extend(names(first).map(str::to_owned));
        }
        found.named.extend(names(line).map(str::to_owned));
    }
    found
}

/// Every switch name in `text`: `RAVANA_` and the capitals, digits and
/// underscores after it, not part of a longer word; a bare prefix, or a
/// name ending in `_`, is a prefix and left out.
fn names(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices(PREFIX).filter_map(move |(at, _)| {
        let joined = at
            .checked_sub(1)
            .and_then(|before| text.as_bytes().get(before))
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_');
        let rest = text.get(at..)?;
        let length = rest
            .bytes()
            .take_while(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || *byte == b'_')
            .count();
        let name = rest.get(..length)?;
        (!joined && name.len() > PREFIX.len() && !name.ends_with('_')).then_some(name)
    })
}

/// Every name the members' code quotes outside tests, with the first
/// place, `path:line`, found quoting it.
fn quoted(root: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for member in members(root) {
        let folder = root.join(&member.folder);
        let mut waiting: Vec<(PathBuf, bool)> = orphans::roots(&folder)
            .into_iter()
            .filter(|file| !is_test_root(&folder, file))
            .map(|file| (file, true))
            .collect();
        let mut reached = BTreeSet::new();
        while let Some((file, is_root)) = waiting.pop() {
            if !reached.insert(file.clone()) {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&file) else {
                continue;
            };
            let outside = outside_tests(&source);
            let lines: Vec<&str> = source.lines().collect();
            for (name, line) in &outside.modules {
                let child = orphans::module_file(&file, is_root, name, &lines, *line);
                waiting.push((child, false));
            }
            for (name, line) in outside.names {
                found
                    .entry(name)
                    .or_insert_with(|| format!("{}:{line}", relative(root, &file)));
            }
        }
    }
    linux_names(root, &mut found);
    found
}

/// Adds to `found` every name the Linux script in `linux/` uses, with the
/// first line using it, as the script reads switches the code does not.
fn linux_names(root: &Path, found: &mut BTreeMap<String, String>) {
    let folder = root.join(LINUX);
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return;
    };
    let mut scripts: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "sh"))
        .collect();
    scripts.sort();
    for script in scripts {
        let Ok(text) = std::fs::read_to_string(&script) else {
            continue;
        };
        for (index, line) in text.lines().enumerate() {
            for name in names(line) {
                found
                    .entry(name.to_owned())
                    .or_insert_with(|| format!("{}:{}", relative(root, &script), index + 1));
            }
        }
    }
}

/// Whether `file`, a crate root of the member in `folder`, sits directly
/// in one of its [`TEST_FOLDERS`].
fn is_test_root(folder: &Path, file: &Path) -> bool {
    file.parent()
        .and_then(|parent| parent.strip_prefix(folder).ok())
        .is_some_and(|inside| TEST_FOLDERS.iter().any(|test| inside == Path::new(test)))
}

/// What one source file holds outside its tests.
#[derive(Debug, Default, PartialEq, Eq)]
struct Outside {
    /// Each switch name a string literal quotes, with its line.
    names: Vec<(String, usize)>,
    /// Each module a `mod name;` declares, with the line of its `mod`.
    modules: Vec<(String, usize)>,
}

/// What `source` holds outside its tests.
fn outside_tests(source: &str) -> Outside {
    let lexemes = lex_all(source);
    let marks = test_marks(&lexemes);
    let mut outside = Outside::default();
    for (index, (lexeme, &test)) in lexemes.iter().zip(&marks).enumerate() {
        if test {
            continue;
        }
        match lexeme.token {
            Token::Text(text) => outside
                .names
                .extend(names(text).map(|name| (name.to_owned(), lexeme.line))),
            Token::Ident("mod") => {
                let after = |ahead: usize| lexemes.get(index + ahead).map(|next| next.token);
                if let (Some(Token::Ident(name)), Some(Token::Punct(';'))) = (after(1), after(2)) {
                    outside.modules.push((name.to_owned(), lexeme.line));
                }
            }
            _ => {}
        }
    }
    outside
}

/// Where the scan for test code stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Outside test code.
    Code,
    /// In a test item before its body.
    Head {
        /// The brackets open within it.
        open: usize,
        /// The braces open where it began.
        level: usize,
    },
    /// In a test item's body, which ends when the braces open fall back to
    /// this count.
    Body(usize),
}

/// For each of `lexemes`, whether it lies in test code: from a test
/// attribute to the end of the item it marks, the brace that closes the
/// item's body or the `;` that ends an item without one; a field or an
/// arm, which has neither, ends with the block holding it at the latest.
fn test_marks(lexemes: &[Lexeme<'_>]) -> Vec<bool> {
    let mut marks = Vec::with_capacity(lexemes.len());
    let mut place = Place::Code;
    let mut braces = 0_usize;
    for (index, lexeme) in lexemes.iter().enumerate() {
        if place == Place::Code && marks_tests(lexemes.get(index..).unwrap_or_default()) {
            place = Place::Head {
                open: 0,
                level: braces,
            };
        }
        marks.push(place != Place::Code);
        let Token::Punct(character) = lexeme.token else {
            continue;
        };
        let before = braces;
        match character {
            '{' => braces += 1,
            '}' => braces = braces.saturating_sub(1),
            _ => {}
        }
        place = match (place, character) {
            (Place::Head { open: 0, .. }, ';') => Place::Code,
            (Place::Head { open: 0, .. }, '{') => Place::Body(before),
            (Place::Head { open, level }, '(' | '[') => Place::Head {
                open: open + 1,
                level,
            },
            (Place::Head { open, level }, ')' | ']') => Place::Head {
                open: open.saturating_sub(1),
                level,
            },
            (Place::Head { level, .. }, '}') if braces < level => Place::Code,
            (Place::Body(level), '}') if braces == level => Place::Code,
            (other, _) => other,
        };
    }
    marks
}

/// Whether `rest` starts with an attribute that marks test code: `[test]`,
/// or `[cfg(...)]` naming `test` without `not` or `any`.
fn marks_tests(rest: &[Lexeme<'_>]) -> bool {
    let token = |at: usize| rest.get(at).map(|lexeme| lexeme.token);
    if token(0) != Some(Token::Punct('[')) {
        return false;
    }
    match (token(1), token(2)) {
        (Some(Token::Ident("test")), Some(Token::Punct(']'))) => true,
        (Some(Token::Ident("cfg")), Some(Token::Punct('('))) => {
            let mut open = 0_usize;
            let mut words = Vec::new();
            for lexeme in rest.get(2..).unwrap_or_default() {
                match lexeme.token {
                    Token::Punct('(' | '[') => open += 1,
                    Token::Punct(')' | ']') => {
                        open = open.saturating_sub(1);
                        if open == 0 {
                            break;
                        }
                    }
                    Token::Ident(word) => words.push(word),
                    _ => {}
                }
            }
            words.contains(&"test") && !words.iter().any(|word| matches!(*word, "not" | "any"))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{Listed, listed, outside_tests, problems, quoted};
    use crate::stale::tests::{folder, write};

    /// The names of `names` as a set.
    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    /// Strings outside tests count, raw and in arrays too; comments, a bare
    /// prefix, test functions, test statements and test modules do not,
    /// `not(test)` is no test, a test field ends with its struct at the
    /// latest, and a module declared under `#[cfg(test)]` is not followed.
    #[test]
    fn reads_names_outside_tests() {
        let source = "//! Reads `RAVANA_DOC`.\n\
            const PREFIX: &str = \"RAVANA_\";\n\
            fn a() -> bool { std::env::var_os(\"RAVANA_ONE\").is_some() }\n\
            #[cfg(not(test))]\n\
            fn b() -> &'static str { r#\"RAVANA_TWO=1\"# }\n\
            #[test]\n\
            fn c() { let _ = \"RAVANA_IN_TEST\"; }\n\
            #[cfg(test)]\n\
            mod tests;\n\
            mod inner;\n\
            #[cfg(test)]\n\
            #[expect(clippy::all, reason = \"RAVANA_REASON\")]\n\
            mod more {\n    fn d() { let _ = [\"RAVANA_NESTED\"]; }\n}\n\
            const LAST: [&str; 2] = [\"RAVANA_THREE\", \"XRAVANA_PART\"];\n\
            struct S {\n    #[cfg(test)]\n    a: u8,\n}\n\
            fn e() -> &'static str {\n    #[cfg(test)]\n    let _ = \"RAVANA_STATEMENT\";\n    \"RAVANA_FOUR\"\n}\n";
        let outside = outside_tests(source);
        let names: Vec<(&str, usize)> = outside
            .names
            .iter()
            .map(|(name, line)| (name.as_str(), *line))
            .collect();
        assert_eq!(
            names,
            [
                ("RAVANA_ONE", 3),
                ("RAVANA_TWO", 5),
                ("RAVANA_THREE", 16),
                ("RAVANA_FOUR", 24)
            ]
        );
        assert_eq!(outside.modules, [(String::from("inner"), 10)]);
    }

    /// The whole file counts, under every heading; a row is a table row's
    /// first cell, outside code blocks, while prose, later cells and code
    /// blocks only name.
    #[test]
    fn reads_every_row() {
        let flags = "# Title\n| `RAVANA_BEFORE` |\n## Group\n\
            `RAVANA_A` and `RAVANA_B=1`, never `RAVANA_*`\n\
            ```text\n## RAVANA_C in a code block\n| `RAVANA_FENCED` |\n```\n\
            ### Inside\n| Switch | What it does |\n|---|---|\n\
            | `RAVANA_D` | as `RAVANA_E=0` does |\n  | `RAVANA_F`, `RAVANA_G` | |\n\
            ## Next\n| `RAVANA_AFTER` |\n";
        let expected = Listed {
            rows: set(&[
                "RAVANA_AFTER",
                "RAVANA_BEFORE",
                "RAVANA_D",
                "RAVANA_F",
                "RAVANA_G",
            ]),
            named: set(&[
                "RAVANA_A",
                "RAVANA_AFTER",
                "RAVANA_B",
                "RAVANA_BEFORE",
                "RAVANA_C",
                "RAVANA_D",
                "RAVANA_E",
                "RAVANA_F",
                "RAVANA_FENCED",
                "RAVANA_G",
            ]),
        };
        assert_eq!(listed(flags), expected);
        assert_eq!(listed("# Title\n"), Listed::default());
    }

    /// A quoted name without a row, one named only in prose among them, and
    /// a name the section holds that nothing quotes are found; names only
    /// tests quote, in a tests file, a test module or an integration test,
    /// are not.
    #[test]
    fn finds_missing_and_gone_names() {
        let root = folder("switches");
        write(&root, "crates/a/Cargo.toml", "");
        write(
            &root,
            "crates/a/src/lib.rs",
            "//! A.\nmod read;\n#[cfg(test)]\nmod tests;\n",
        );
        write(
            &root,
            "crates/a/src/read.rs",
            "//! Read.\nconst LISTED: &str = \"RAVANA_LISTED\";\nconst MISSING: &str = \"RAVANA_MISSING\";\n#[cfg(test)]\nmod tests {\n    const ONLY: &str = \"RAVANA_TEST_ONLY\";\n}\n",
        );
        write(
            &root,
            "crates/a/src/tests.rs",
            "const TESTS: &str = \"RAVANA_TESTS_FILE\";\n",
        );
        write(
            &root,
            "crates/a/tests/whole.rs",
            "const WHOLE: &str = \"RAVANA_WHOLE\";\n",
        );
        let quoted = quoted(&root);
        assert_eq!(
            quoted.keys().map(String::as_str).collect::<Vec<_>>(),
            ["RAVANA_LISTED", "RAVANA_MISSING"]
        );
        let listed = Listed {
            rows: set(&["RAVANA_LISTED", "RAVANA_GONE"]),
            named: set(&["RAVANA_LISTED", "RAVANA_GONE", "RAVANA_MISSING"]),
        };
        assert_eq!(
            problems(&quoted, &listed),
            [
                "RAVANA_MISSING, quoted at crates/a/src/read.rs:3, has no row in FLAGS.md",
                "RAVANA_GONE is in FLAGS.md, but nothing outside tests quotes it"
            ]
        );
    }
}
