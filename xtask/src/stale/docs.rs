//! What the documents name that does not exist: every repository path they
//! give in backticks, and every `ravana` command their code shows.

use std::collections::BTreeSet;
use std::path::Path;

use super::{documents, relative};
use crate::lexer::{Token, lex};

/// The folders a repository path starts with.
const TOP: [&str; 6] = ["crates/", "apps/", "xtask/", "docs/", "tools/", "tests/"];

/// The file that defines the launcher's commands.
const CLI: &str = "apps/ravana/src/cli.rs";

/// The findings: `docs path <document>: <path>` and `docs command
/// <document>: ravana <command>`.
pub(super) fn check(root: &Path) -> Vec<String> {
    let commands = commands(root);
    let mut found = Vec::new();
    for document in documents(root) {
        let text = std::fs::read_to_string(&document).unwrap_or_default();
        let name = relative(root, &document);
        for span in code(&text) {
            if let Some(path) = repository_path(span)
                && !root.join(&path).exists()
            {
                found.push(format!("docs path {name}: {path}"));
            }
            for command in shown_commands(span) {
                if !commands.is_empty() && !commands.contains(&command) {
                    found.push(format!("docs command {name}: ravana {command}"));
                }
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// The code in a Markdown text: its backtick spans and the lines of its
/// fenced blocks.
fn code(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            found.push(line);
            continue;
        }
        let mut parts = line.split('`');
        let _ = parts.next();
        while let Some(span) = parts.next() {
            found.push(span);
            let _ = parts.next();
        }
    }
    found
}

/// `span` as a repository path, when it is one: no spaces or wildcards,
/// and it starts with one of the repository's top folders.
fn repository_path(span: &str) -> Option<String> {
    let path = span.trim().trim_end_matches(['.', ',', ':', ';']);
    let plain = !path.contains([' ', '*', '<', '>', '{', '\\', '$', '%']);
    (plain && TOP.iter().any(|top| path.starts_with(top))).then(|| path.to_owned())
}

/// The command `span` runs when it is a command line that starts with
/// `ravana` or `ravana.exe`: its first word after the program that is not
/// an option or an option's value.
fn shown_commands(span: &str) -> Vec<String> {
    let words: Vec<&str> = span.split_whitespace().collect();
    let program = words.first().map_or("", |word| {
        word.trim_start_matches(".\\").trim_start_matches("./")
    });
    if program != "ravana" && program != "ravana.exe" {
        return Vec::new();
    }
    let mut next = 1;
    while words.get(next).is_some_and(|word| word.starts_with('-')) {
        next += 2;
    }
    words
        .get(next)
        .map(|command| command.trim_end_matches(['.', ',', ':', ';', '`']))
        .filter(|command| {
            !command.is_empty() && command.chars().all(|c| c.is_ascii_lowercase() || c == '-')
        })
        .map(str::to_owned)
        .into_iter()
        .collect()
}

/// The launcher's commands, from its command enum, in the kebab case the
/// command line takes; empty when the file is missing.
fn commands(root: &Path) -> BTreeSet<String> {
    let source = std::fs::read_to_string(root.join(CLI)).unwrap_or_default();
    let lexemes = lex(&source);
    let mut found = BTreeSet::new();
    let Some(start) = lexemes.windows(2).position(|pair| {
        pair[0].token == Token::Ident("enum") && pair[1].token == Token::Ident("Command")
    }) else {
        return found;
    };
    let mut depth = 0_i32;
    for lexeme in lexemes.iter().skip(start + 2) {
        match lexeme.token {
            Token::Punct('{' | '(' | '[') => depth += 1,
            Token::Punct('}' | ')' | ']') => {
                depth -= 1;
                if depth <= 0 {
                    break;
                }
            }
            Token::Ident(name)
                if depth == 1 && name.starts_with(|c: char| c.is_ascii_uppercase()) =>
            {
                found.insert(kebab(name));
            }
            _ => {}
        }
    }
    found
}

/// `name` in kebab case: `ShowShaders` becomes `show-shaders`.
fn kebab(name: &str) -> String {
    let mut out = String::new();
    for (index, character) in name.chars().enumerate() {
        if character.is_ascii_uppercase() {
            if index > 0 {
                out.push('-');
            }
            out.push(character.to_ascii_lowercase());
        } else {
            out.push(character);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::tests::{folder, write};
    use super::{check, kebab};

    /// Paths that do not exist and commands the launcher does not have are
    /// found; existing ones, options and prose are not.
    #[test]
    fn finds_what_does_not_exist() {
        let root = folder("docs");
        write(
            &root,
            "apps/ravana/src/cli.rs",
            "enum Command {\n    Run { no_warm: bool },\n    Doctor,\n    ShowAll(Thing),\n}\n",
        );
        write(
            &root,
            "docs/dev/notes.md",
            "See `crates/a/src/lib.rs` and `crates/a/src/gone.rs`, `%LOCALAPPDATA%\\Ravana`.\n\n```powershell\n.\\ravana.exe --game-dir \"D:\\x\" run\nravana doctor\nravana census\n```\nThe ravana command explains itself.\n",
        );
        write(&root, "crates/a/src/lib.rs", "");
        let found = check(&root);
        assert_eq!(
            found,
            [
                "docs command docs/dev/notes.md: ravana census",
                "docs path docs/dev/notes.md: crates/a/src/gone.rs"
            ]
        );
        assert_eq!(kebab("ShowAll"), "show-all");
    }
}
