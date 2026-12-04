//! Minimal Rust lexer for the policy checks.

/// One lexical element the policy checks look at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    /// An identifier or keyword.
    Ident(&'a str),
    /// One of the punctuation characters `{ } ( ) [ ] ; $`.
    Punct(char),
    /// A comment; `doc` is true for `///`, `//!`, `/**` and `/*!` comments.
    Comment {
        /// Whether the comment is a documentation comment.
        doc: bool,
    },
    /// What a string literal holds between its quotes, plain, raw, byte
    /// or C, escapes left as written; only [`lex_all`] gives these.
    Text(&'a str),
}

/// A token and the 1-based line it starts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Lexeme<'a> {
    /// What was found.
    pub(crate) token: Token<'a>,
    /// The 1-based line the token starts on.
    pub(crate) line: usize,
}

/// Splits `source` into the lexemes the code checks need, string literals
/// left out.
pub(crate) fn lex(source: &str) -> Vec<Lexeme<'_>> {
    lex_all(source)
        .into_iter()
        .filter(|lexeme| !matches!(lexeme.token, Token::Text(_)))
        .collect()
}

/// Splits `source` into lexemes, what its string literals hold among them.
pub(crate) fn lex_all(source: &str) -> Vec<Lexeme<'_>> {
    let mut cursor = Cursor::new(source);
    std::iter::from_fn(|| cursor.next_lexeme()).collect()
}

/// A read position in the source text, with its line number.
struct Cursor<'a> {
    /// The whole source text.
    text: &'a str,
    /// The bytes of `text`.
    bytes: &'a [u8],
    /// Byte offset of the next unread byte.
    pos: usize,
    /// 1-based line number of `pos`.
    line: usize,
}

impl<'a> Cursor<'a> {
    /// Starts reading at the beginning of `text`.
    fn new(text: &'a str) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            pos: 0,
            line: 1,
        }
    }

    /// The byte `ahead` bytes past the read position, if there is one.
    fn peek(&self, ahead: usize) -> Option<u8> {
        self.bytes.get(self.pos + ahead).copied()
    }

    /// Consumes one byte, counting newlines.
    fn bump(&mut self) {
        if self.peek(0) == Some(b'\n') {
            self.line += 1;
        }
        self.pos += 1;
    }

    /// Consumes `count` bytes.
    fn bump_n(&mut self, count: usize) {
        for _ in 0..count {
            self.bump();
        }
    }

    /// Produces the next lexeme, skipping whitespace, character literals and
    /// anything else the checks do not need.
    fn next_lexeme(&mut self) -> Option<Lexeme<'a>> {
        loop {
            let byte = self.peek(0)?;
            let line = self.line;
            match byte {
                b'/' if self.peek(1) == Some(b'/') => return Some(self.line_comment(line)),
                b'/' if self.peek(1) == Some(b'*') => return Some(self.block_comment(line)),
                b'"' => {
                    let (start, end) = self.skip_quoted(b'"');
                    return Some(self.text_lexeme(start, end, line));
                }
                b'\'' => self.skip_char_or_lifetime(),
                b'r' | b'b' | b'c' if self.literal_prefix_len().is_some() => {
                    if let Some((start, end)) = self.skip_prefixed_literal() {
                        return Some(self.text_lexeme(start, end, line));
                    }
                }
                b'{' | b'}' | b'(' | b')' | b'[' | b']' | b';' | b'$' => {
                    self.bump();
                    return Some(Lexeme {
                        token: Token::Punct(char::from(byte)),
                        line,
                    });
                }
                _ if byte == b'_' || byte.is_ascii_alphabetic() || byte >= 0x80 => {
                    return Some(self.ident(line));
                }
                _ => self.bump(),
            }
        }
    }

    /// Reads an identifier or keyword starting at the read position.
    fn ident(&mut self, line: usize) -> Lexeme<'a> {
        let start = self.pos;
        while self
            .peek(0)
            .is_some_and(|byte| byte == b'_' || byte.is_ascii_alphanumeric() || byte >= 0x80)
        {
            self.bump();
        }
        let word = self.text.get(start..self.pos).unwrap_or_default();
        Lexeme {
            token: Token::Ident(word),
            line,
        }
    }

    /// Reads a `//` comment up to (not including) the end of its line.
    fn line_comment(&mut self, line: usize) -> Lexeme<'a> {
        let doc = matches!(self.peek(2), Some(b'!'))
            || (self.peek(2) == Some(b'/') && self.peek(3) != Some(b'/'));
        while self.peek(0).is_some_and(|byte| byte != b'\n') {
            self.bump();
        }
        Lexeme {
            token: Token::Comment { doc },
            line,
        }
    }

    /// Reads a `/* */` comment, honouring nesting.
    fn block_comment(&mut self, line: usize) -> Lexeme<'a> {
        let doc = self.peek(2) == Some(b'!')
            || (self.peek(2) == Some(b'*') && !matches!(self.peek(3), Some(b'*' | b'/')));
        self.bump_n(2);
        let mut depth = 1_usize;
        while depth > 0 {
            match (self.peek(0), self.peek(1)) {
                (None, _) => break,
                (Some(b'/'), Some(b'*')) => {
                    depth += 1;
                    self.bump_n(2);
                }
                (Some(b'*'), Some(b'/')) => {
                    depth -= 1;
                    self.bump_n(2);
                }
                _ => self.bump(),
            }
        }
        Lexeme {
            token: Token::Comment { doc },
            line,
        }
    }

    /// A text lexeme of the bytes from `start` to `end`, on `line`.
    fn text_lexeme(&self, start: usize, end: usize, line: usize) -> Lexeme<'a> {
        Lexeme {
            token: Token::Text(self.text.get(start..end).unwrap_or_default()),
            line,
        }
    }

    /// Skips a quoted literal whose closing quote is `quote`, honouring
    /// backslash escapes, and gives the byte range between its quotes. The
    /// read position is on the opening quote.
    fn skip_quoted(&mut self, quote: u8) -> (usize, usize) {
        self.bump();
        let start = self.pos;
        while let Some(byte) = self.peek(0) {
            match byte {
                b'\\' => self.bump_n(2),
                _ if byte == quote => {
                    let end = self.pos;
                    self.bump();
                    return (start, end);
                }
                _ => self.bump(),
            }
        }
        (start, self.pos)
    }

    /// Skips a character literal, or only the quote of a lifetime or label
    /// (whose name is then read as an identifier, which is harmless).
    fn skip_char_or_lifetime(&mut self) {
        if self.peek(1) == Some(b'\\') {
            self.skip_quoted(b'\'');
            return;
        }
        let next = self
            .text
            .get(self.pos + 1..)
            .and_then(|rest| rest.chars().next());
        match next {
            Some(character) if self.peek(1 + character.len_utf8()) == Some(b'\'') => {
                self.bump_n(2 + character.len_utf8());
            }
            _ => self.bump(),
        }
    }

    /// The length of a string or character literal prefix at the read
    /// position (`r`, `b`, `br`, `c`, `cr`), if a literal follows it.
    fn literal_prefix_len(&self) -> Option<usize> {
        let prefix = match (self.peek(0), self.peek(1)) {
            (Some(b'b' | b'c'), Some(b'r')) => 2,
            (Some(b'r' | b'b' | b'c'), _) => 1,
            _ => return None,
        };
        let raw = self.peek(prefix - 1) == Some(b'r');
        match self.peek(prefix) {
            Some(b'"') => Some(prefix),
            Some(b'\'') if self.peek(0) == Some(b'b') && prefix == 1 => Some(prefix),
            Some(b'#') if raw => {
                let mut ahead = prefix;
                while self.peek(ahead) == Some(b'#') {
                    ahead += 1;
                }
                (self.peek(ahead) == Some(b'"')).then_some(prefix)
            }
            _ => None,
        }
    }

    /// Skips a prefixed literal: raw strings with any number of `#`, byte
    /// strings, C strings and byte characters. Gives the byte range between
    /// a string's quotes, and none for a byte character.
    fn skip_prefixed_literal(&mut self) -> Option<(usize, usize)> {
        let Some(prefix) = self.literal_prefix_len() else {
            self.bump();
            return None;
        };
        let raw = self.peek(prefix - 1) == Some(b'r');
        self.bump_n(prefix);
        if !raw {
            let quote = self.peek(0).unwrap_or(b'"');
            let range = self.skip_quoted(quote);
            return (quote == b'"').then_some(range);
        }
        let mut hashes = 0_usize;
        while self.peek(0) == Some(b'#') {
            hashes += 1;
            self.bump();
        }
        self.bump();
        let start = self.pos;
        while self.peek(0).is_some() {
            if self.peek(0) == Some(b'"') && (1..=hashes).all(|i| self.peek(i) == Some(b'#')) {
                let end = self.pos;
                self.bump_n(1 + hashes);
                return Some((start, end));
            }
            self.bump();
        }
        Some((start, self.pos))
    }
}

#[cfg(test)]
mod tests {
    use super::{Token, lex, lex_all};

    /// Collects only the comment lexemes of `source`, as `(line, doc)` pairs.
    fn comments(source: &str) -> Vec<(usize, bool)> {
        lex(source)
            .into_iter()
            .filter_map(|lexeme| match lexeme.token {
                Token::Comment { doc } => Some((lexeme.line, doc)),
                _ => None,
            })
            .collect()
    }

    /// Slashes inside ordinary, raw and byte strings are not comments.
    #[test]
    fn strings_hide_slashes() {
        let source = "let a = \"http://x\"; let b = r#\"// no\"#; let c = b\"/*\";";
        assert_eq!(comments(source), Vec::<(usize, bool)>::new());
    }

    /// Doc and plain comments are told apart, including the four-slash and
    /// empty-block edge cases.
    #[test]
    fn doc_comments_are_classified() {
        let source = "/// doc\n//! inner\n// plain\n//// plain\n/** doc */\n/**/\n/* plain */";
        assert_eq!(
            comments(source),
            vec![
                (1, true),
                (2, true),
                (3, false),
                (4, false),
                (5, true),
                (6, false),
                (7, false)
            ]
        );
    }

    /// Block comments nest, so the text after an inner `*/` is still comment.
    #[test]
    fn block_comments_nest() {
        let source = "/* a /* b */ c */ fn";
        let lexemes = lex(source);
        assert_eq!(lexemes.len(), 2);
        assert_eq!(lexemes[1].token, Token::Ident("fn"));
    }

    /// A lifetime is not a character literal, and a character literal can
    /// hold a quote, a brace or a multibyte character.
    #[test]
    fn lifetimes_and_chars() {
        let source = "fn f<'a>(x: &'a str) { let q = '\\''; let b = '{'; let e = '\u{e9}'; }";
        let braces = lex(source)
            .into_iter()
            .filter(|lexeme| matches!(lexeme.token, Token::Punct('{' | '}')))
            .count();
        assert_eq!(braces, 2);
    }

    /// A raw identifier such as `r#type` is not taken for a raw string.
    #[test]
    fn raw_identifiers_are_not_strings() {
        let lexemes = lex("let r#type = 1; // after");
        assert!(
            lexemes
                .iter()
                .any(|lexeme| lexeme.token == Token::Comment { doc: false })
        );
    }

    /// Every kind of string gives what it holds, with the line it starts
    /// on, escapes as written; byte characters give nothing, and `lex`
    /// leaves strings out.
    #[test]
    fn strings_give_their_text() {
        let source = "let a = \"one \\\" two\";\nlet b = r##\"raw \"# still\"##; let c = b\"bytes\";\nlet d = c\"c\"; let e = br\"\"; let f = b'x'; let g = \"open\nline\";";
        let texts: Vec<(&str, usize)> = lex_all(source)
            .into_iter()
            .filter_map(|lexeme| match lexeme.token {
                Token::Text(text) => Some((text, lexeme.line)),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            [
                ("one \\\" two", 1),
                ("raw \"# still", 2),
                ("bytes", 2),
                ("c", 3),
                ("", 3),
                ("open\nline", 3)
            ]
        );
        assert!(
            lex(source)
                .iter()
                .all(|lexeme| !matches!(lexeme.token, Token::Text(_)))
        );
    }
}
