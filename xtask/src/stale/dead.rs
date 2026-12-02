//! Public functions, constants and statics nothing outside their crate
//! uses: each one a library member declares plainly `pub` must be named in
//! another member's sources. Rust warns about private items nothing uses,
//! never about public ones. Types are left out, as other crates use them
//! through the functions that return them without naming them; an item
//! exported to other programs (`no_mangle`) is not counted.

use std::collections::BTreeSet;
use std::path::Path;

use super::{Member, rust_files};
use crate::lexer::{Lexeme, Token, lex};

/// The kinds of item the check follows.
const KINDS: [&str; 3] = ["fn", "const", "static"];

/// The fresh runtime's crates while they are written: their public items
/// wait for the crates that will use them, so this check leaves them be
/// until the fresh runtime takes over and the list is emptied.
pub(crate) const UNDER_CONSTRUCTION: [&str; 5] = [
    "crates/ravana-watch",
    "crates/ravana-programs",
    "crates/ravana-graphics",
    "crates/ravana-platform",
    "crates/ravana-runtime",
];

/// Words that may stand between `pub` and an item's kind.
const QUALIFIERS: [&str; 4] = ["unsafe", "async", "extern", "const"];

/// The findings: `dead <member> <name>` for each public item of a library
/// member no other member names.
pub(super) fn check(root: &Path, members: &[Member]) -> Vec<String> {
    let mut items: Vec<(&Member, BTreeSet<String>)> = Vec::new();
    let mut uses: Vec<BTreeSet<String>> = Vec::new();
    for member in members {
        let folder = root.join(&member.folder);
        let mut declared = BTreeSet::new();
        let mut named = BTreeSet::new();
        for file in rust_files(&folder) {
            let Ok(source) = std::fs::read_to_string(&file) else {
                continue;
            };
            let lexemes = lex(&source);
            let building = UNDER_CONSTRUCTION.contains(&member.folder.as_str());
            if !member.frozen && !building && folder.join("src").join("lib.rs").is_file() {
                declared.extend(public_items(&source, &lexemes));
            }
            named.extend(lexemes.iter().filter_map(|lexeme| match lexeme.token {
                Token::Ident(name) => Some(name.to_owned()),
                _ => None,
            }));
        }
        items.push((member, declared));
        uses.push(named);
    }
    let mut found = Vec::new();
    for (index, (member, declared)) in items.iter().enumerate() {
        for name in declared {
            let elsewhere = uses
                .iter()
                .enumerate()
                .any(|(other, named)| other != index && named.contains(name));
            if !elsewhere {
                found.push(format!("dead {} {name}", member.folder));
            }
        }
    }
    found
}

/// The names of the items `source` declares plainly `pub` (not
/// `pub(crate)` or narrower), those exported with `no_mangle` left out.
fn public_items(source: &str, lexemes: &[Lexeme<'_>]) -> Vec<String> {
    let lines: Vec<&str> = source.lines().collect();
    let mut found = Vec::new();
    for (index, lexeme) in lexemes.iter().enumerate() {
        if lexeme.token != Token::Ident("pub") {
            continue;
        }
        let mut at = index + 1;
        while let Some(Token::Ident(word)) = lexemes.get(at).map(|next| next.token) {
            let fn_follows = lexemes
                .get(at + 1)
                .is_some_and(|next| next.token == Token::Ident("fn"));
            if QUALIFIERS.contains(&word) && (word != "const" || fn_follows) {
                at += 1;
            } else {
                break;
            }
        }
        let (Some(Token::Ident(kind)), Some(Token::Ident(name))) = (
            lexemes.get(at).map(|next| next.token),
            lexemes.get(at + 1).map(|next| next.token),
        ) else {
            continue;
        };
        if KINDS.contains(&kind) && !exported(&lines, lexeme.line) {
            found.push(name.to_owned());
        }
    }
    found
}

/// Whether one of the attribute lines directly above line `line` (1-based)
/// exports the item with `no_mangle`.
fn exported(lines: &[&str], line: usize) -> bool {
    let Some(above) = lines.get(..line.saturating_sub(1)) else {
        return false;
    };
    for text in above.iter().rev().map(|text| text.trim()) {
        if text.contains("no_mangle") {
            return true;
        }
        if !(text.starts_with("#[") || text.starts_with("///")) {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::super::members;
    use super::super::tests::{folder, write};
    use super::check;

    /// A public item no other member names is found; one another member
    /// uses, a crate-wide one and an exported one are not.
    #[test]
    fn finds_public_items_nothing_uses() {
        let root = folder("dead");
        write(&root, "crates/a/Cargo.toml", "");
        write(
            &root,
            "crates/a/src/lib.rs",
            "//! A.\npub fn used() {}\npub fn unused() {}\npub(crate) fn inner() {}\npub const fn also_unused() {}\npub const LIMIT: u32 = 1;\n#[unsafe(no_mangle)]\npub extern \"C\" fn entry() {}\n",
        );
        write(&root, "apps/b/Cargo.toml", "");
        write(
            &root,
            "apps/b/src/main.rs",
            "fn main() { a::used(); let _ = a::LIMIT; }\n",
        );
        let found = check(&root, &members(&root));
        assert_eq!(found, ["dead crates/a also_unused", "dead crates/a unused"]);
    }
}
