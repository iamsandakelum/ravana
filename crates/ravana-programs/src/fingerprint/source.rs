//! What of a source file the translator's fingerprint keeps: its code with
//! the comments left out and each run of whitespace made one space, and
//! nothing of a file that holds tests only nor of the test module a file
//! ends with. A change to a comment, a test or the layout so keeps the
//! fingerprint, and the translations and pipelines kept under it, while
//! any change to the code moves it. The build reads its sources through
//! these, and the crate's tests check them.

/// Whether the source file at `name`, relative to `src`, holds tests only:
/// a `tests.rs`, a file whose name ends in `_tests.rs`, or a file under a
/// `tests` folder.
pub(crate) fn is_tests_file(name: &str) -> bool {
    let file = name.rsplit('/').next().unwrap_or(name);
    file == "tests.rs"
        || file.ends_with("_tests.rs")
        || name.starts_with("tests/")
        || name.contains("/tests/")
}

/// The part of `text` before its test module: up to a `#[cfg(test)]` line
/// whose next line opens a module's body, which the crate's sources keep
/// last in a file; all of it without one.
pub(crate) fn outside_tests(text: &str) -> &str {
    let mut offset = 0;
    let mut lines = text.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        if line.trim() == "#[cfg(test)]"
            && lines.peek().is_some_and(|next| {
                let item = next.trim();
                item.ends_with('{')
                    && (item.starts_with("mod ")
                        || item.starts_with("pub mod ")
                        || item.starts_with("pub(crate) mod "))
            })
        {
            return &text[..offset];
        }
        offset += line.len();
    }
    text
}

/// Whether `c` may stand in an identifier.
fn naming(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where the string opened by the quote at `at` in `chars` ends, past its
/// closing quote, an escaped quote no end.
fn string_end(chars: &[char], at: usize) -> usize {
    let mut index = at + 1;
    while let Some(&c) = chars.get(index) {
        index += if c == '\\' { 2 } else { 1 };
        if c == '"' {
            break;
        }
    }
    index.min(chars.len())
}

/// The hashes of the raw string whose `r` is at `at` in `chars`, when one
/// opens there: an `r`, any number of hashes and a quote, after no
/// identifier but a lone `b`.
fn raw_hashes(chars: &[char], at: usize) -> Option<usize> {
    let before = at
        .checked_sub(1)
        .and_then(|index| chars.get(index))
        .copied();
    let opens = match before {
        None => true,
        Some('b') => at
            .checked_sub(2)
            .and_then(|index| chars.get(index))
            .is_none_or(|&c| !naming(c)),
        Some(c) => !naming(c),
    };
    if !opens {
        return None;
    }
    let hashes = chars[at + 1..].iter().take_while(|&&c| c == '#').count();
    (chars.get(at + 1 + hashes) == Some(&'"')).then_some(hashes)
}

/// Where the raw string with `hashes` hashes whose `r` is at `at` in
/// `chars` ends, past its last hash.
fn raw_end(chars: &[char], at: usize, hashes: usize) -> usize {
    let mut index = at + hashes + 2;
    while index < chars.len() {
        let closes = chars[index] == '"'
            && chars[index + 1..]
                .iter()
                .take(hashes)
                .filter(|&&c| c == '#')
                .count()
                == hashes;
        if closes {
            return (index + 1 + hashes).min(chars.len());
        }
        index += 1;
    }
    chars.len()
}

/// Where the character literal opened at `at` in `chars` ends, past its
/// closing quote; none for a lifetime or a label, which the quote only
/// begins.
fn character_end(chars: &[char], at: usize) -> Option<usize> {
    match chars.get(at + 1) {
        Some('\\') => {
            let mut index = at + 3;
            while let Some(&c) = chars.get(index) {
                index += 1;
                if c == '\'' {
                    return Some(index);
                }
            }
            Some(chars.len())
        }
        Some(_) if chars.get(at + 2) == Some(&'\'') => Some(at + 3),
        _ => None,
    }
}

/// Where the block comment opened at `at` in `chars` ends, past its close,
/// the comments inside it closed first.
fn block_end(chars: &[char], at: usize) -> usize {
    let mut depth = 0_usize;
    let mut index = at;
    while index < chars.len() {
        match (chars[index], chars.get(index + 1)) {
            ('/', Some('*')) => {
                depth += 1;
                index += 2;
            }
            ('*', Some('/')) => {
                depth -= 1;
                index += 2;
                if depth == 0 {
                    return index;
                }
            }
            _ => index += 1,
        }
    }
    chars.len()
}

/// `text`'s code as the fingerprint keeps it: line and block comments,
/// doc comments among them, left out; each run of whitespace or comments
/// between tokens made one space; strings, raw strings and characters as
/// they are.
pub(crate) fn code_of(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut code = String::with_capacity(text.len());
    let mut gap = false;
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        let next = chars.get(at + 1).copied();
        let skipped = match (c, next) {
            ('/', Some('/')) => Some(
                chars[at..]
                    .iter()
                    .position(|&c| c == '\n')
                    .map_or(chars.len(), |end| at + end),
            ),
            ('/', Some('*')) => Some(block_end(&chars, at)),
            (c, _) if c.is_whitespace() => Some(at + 1),
            _ => None,
        };
        if let Some(end) = skipped {
            gap = true;
            at = end;
            continue;
        }
        if gap && !code.is_empty() {
            code.push(' ');
        }
        gap = false;
        let end = match c {
            '"' => string_end(&chars, at),
            'r' => raw_hashes(&chars, at).map_or(at + 1, |hashes| raw_end(&chars, at, hashes)),
            '\'' => character_end(&chars, at).unwrap_or(at + 1),
            _ => at + 1,
        };
        code.extend(&chars[at..end]);
        at = end;
    }
    code
}

#[cfg(test)]
mod tests {
    use super::{code_of, is_tests_file, outside_tests};

    /// Files of tests are known by their names: `tests.rs`, `*_tests.rs`
    /// and anything under a `tests` folder; others are code.
    #[test]
    fn knows_test_files() {
        for name in [
            "tests.rs",
            "lower/tests.rs",
            "lower/float_tests.rs",
            "tests/a.rs",
            "emit/tests/b.rs",
        ] {
            assert!(is_tests_file(name), "{name}");
        }
        for name in [
            "lower/float.rs",
            "fingerprint.rs",
            "lower/tested.rs",
            "testsuite.rs",
        ] {
            assert!(!is_tests_file(name), "{name}");
        }
    }

    /// A file's trailing test module is left out, and a file without one
    /// is kept whole.
    #[test]
    fn leaves_out_the_test_module() {
        let text = "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn b() {}\n}\n";
        assert_eq!(outside_tests(text), "fn a() {}\n");
        assert_eq!(outside_tests("fn a() {}\n"), "fn a() {}\n");
    }

    /// Changes to comments, doc comments and layout keep the code as the
    /// fingerprint reads it, and a change to the code moves it; strings,
    /// raw strings, characters and lifetimes stay as they are, comment
    /// marks inside them included.
    #[test]
    fn keeps_code_and_drops_comments() {
        let plain = "fn add(a: u32) -> u32 {\n    a + 1\n}\n";
        let commented = "/// Adds one.\nfn add(a: u32) -> u32 { // the sum\n    /* one */ a + 1 /* nested /* twice */ */\n}\n";
        let laid_out = "fn add(a: u32)\n    -> u32\n{\n        a + 1\n}";
        assert_eq!(code_of(plain), "fn add(a: u32) -> u32 { a + 1 }");
        assert_eq!(code_of(commented), code_of(plain));
        assert_eq!(code_of(laid_out), "fn add(a: u32) -> u32 { a + 1 }");
        assert_ne!(code_of("fn add(a: u32) -> u32 { a + 2 }"), code_of(plain));
        let quoted = "let s = \"a  // b \\\" /* c */\"; let r = r#\"x  // \"y\"#; let c = '\"'; fn f<'a>(x: &'a u8) {}";
        assert_eq!(code_of(quoted), quoted);
        assert_eq!(code_of("let e = '\\''; // gone"), "let e = '\\'';");
        assert_eq!(code_of("let b = br\"// kept\";"), "let b = br\"// kept\";");
        assert_eq!(code_of("bar(\"x\")"), "bar(\"x\")");
    }
}
