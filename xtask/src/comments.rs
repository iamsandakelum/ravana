//! Rejects comments inside function bodies.

use std::path::Path;

use crate::TaskResult;
use crate::lexer::{Lexeme, Token, lex};
use crate::workspace;

/// Checks every Rust file the repository holds or would hold.
///
/// # Errors
///
/// Returns a message listing each `file:line` with a comment inside a
/// function body, or a message when the files cannot be listed or read.
pub(crate) fn run(root: &Path) -> TaskResult {
    let files = workspace::candidate_files(root)?;
    let mut problems = Vec::new();
    let mut checked = 0_usize;
    for path in files.iter().filter(|path| is_rust_source(path)) {
        let source = std::fs::read_to_string(root.join(path))
            .map_err(|error| format!("cannot read {path}: {error}"))?;
        checked += 1;
        problems.extend(
            violations(&source)
                .into_iter()
                .map(|line| format!("{path}:{line}")),
        );
    }
    if problems.is_empty() {
        println!("comment policy: {checked} Rust files ok");
        return Ok(());
    }
    Err(format!(
        "comment policy: {} comment(s) inside function bodies (move the intent into the \
         docblock or split the function):\n  {}",
        problems.len(),
        problems.join("\n  ")
    ))
}

/// Whether `path` names a Rust source file, by its extension in any case.
fn is_rust_source(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("rs"))
}

/// The 1-based lines of `source` where a comment starts inside a function body.
pub(crate) fn violations(source: &str) -> Vec<usize> {
    let lexemes = lex(source);
    let mut scan = Scan::default();
    for (index, lexeme) in lexemes.iter().enumerate() {
        scan.step(lexeme, lexemes.get(index + 1));
    }
    scan.found
}

/// What an open brace belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Frame {
    /// The body of a function.
    Body,
    /// Any other braced block (modules, impls, types, nested blocks).
    Other,
}

/// The scanner's state while walking the lexemes of one file.
#[derive(Debug, Default)]
struct Scan {
    /// The open braces, innermost last.
    stack: Vec<Frame>,
    /// Bracket depth inside the signature of a function whose body has not
    /// started yet, or `None` when no signature is being read.
    signature: Option<usize>,
    /// Lines of comments found inside bodies.
    found: Vec<usize>,
}

impl Scan {
    /// Advances over `lexeme`, given the lexeme that follows it.
    fn step(&mut self, lexeme: &Lexeme<'_>, next: Option<&Lexeme<'_>>) {
        match lexeme.token {
            Token::Comment { .. } if self.in_body() => self.found.push(lexeme.line),
            Token::Ident("fn") if self.signature.is_none() && Self::names_a_function(next) => {
                self.signature = Some(0);
            }
            Token::Punct(character) => self.punct(character),
            Token::Comment { .. } | Token::Ident(_) | Token::Text(_) => {}
        }
    }

    /// Whether the lexeme after `fn` is a name (an identifier or a macro
    /// metavariable), which makes this a definition rather than a type.
    fn names_a_function(next: Option<&Lexeme<'_>>) -> bool {
        matches!(
            next.map(|lexeme| lexeme.token),
            Some(Token::Ident(_) | Token::Punct('$'))
        )
    }

    /// Updates the brace stack and the signature state for `character`.
    fn punct(&mut self, character: char) {
        match (character, self.signature) {
            ('(' | '[', Some(depth)) => self.signature = Some(depth + 1),
            (')' | ']', Some(depth)) => self.signature = Some(depth.saturating_sub(1)),
            (';', Some(0)) => self.signature = None,
            ('{', Some(0)) => {
                self.signature = None;
                self.stack.push(Frame::Body);
            }
            ('{', _) => self.stack.push(Frame::Other),
            ('}', _) => {
                self.stack.pop();
            }
            _ => {}
        }
    }

    /// Whether the read position is inside at least one function body.
    fn in_body(&self) -> bool {
        self.stack.contains(&Frame::Body)
    }
}

#[cfg(test)]
mod tests {
    use super::violations;

    /// A comment inside a body is reported with its line.
    #[test]
    fn comment_in_body_is_reported() {
        let source = "/// Doc.\nfn f() {\n    // inside\n    let x = 1;\n}\n";
        assert_eq!(violations(source), vec![3]);
    }

    /// Docblocks and comments outside bodies are fine.
    #[test]
    fn comments_outside_bodies_are_fine() {
        let source =
            "//! Module.\n// header\n/// Doc.\nstruct S { /// field\n a: u8 }\nfn f() {}\n";
        assert_eq!(violations(source), Vec::<usize>::new());
    }

    /// Methods in impl and trait blocks are bodies; trait declarations
    /// without a body are not.
    #[test]
    fn methods_and_declarations() {
        let source = "trait T {\n fn a(&self);\n // between\n fn b(&self) {\n  /* in b */\n }\n}\n";
        assert_eq!(violations(source), vec![5]);
    }

    /// A function pointer type in a signature does not open a body, and a
    /// nested block or closure inside a body is still inside it.
    #[test]
    fn fn_pointer_types_and_nested_blocks() {
        let source = "fn apply(f: fn(u32) -> u32) -> u32 {\n let g = |x| { x // c\n };\n f(1)\n}\n";
        assert_eq!(violations(source), vec![2]);
    }

    /// Bodiless foreign declarations do not swallow the rest of the file.
    #[test]
    fn foreign_declarations() {
        let source = "unsafe extern \"system\" {\n fn GetTickCount() -> u32;\n}\n// after\n";
        assert_eq!(violations(source), Vec::<usize>::new());
    }
}
