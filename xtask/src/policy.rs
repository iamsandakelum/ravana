//! Asset policy: only small text files are allowed in the repository.

use std::path::Path;

use crate::TaskResult;
use crate::workspace;

/// The largest file the repository accepts.
const MAX_FILE_BYTES: usize = 640 * 1024;

/// The longest run of hexadecimal digits a text file may contain.
const MAX_HEX_RUN: usize = 128;

/// The longest run of base64 characters a text file may contain.
const MAX_BASE64_RUN: usize = 400;

/// File extensions the repository accepts.
const ALLOWED_EXTENSIONS: &[&str] = &[
    "rs", "toml", "md", "txt", "lock", "yml", "yaml", "json", "hlsl", "hlsli", "ps1", "cmd", "sh",
    "manifest",
];

/// Extensionless or dotted file names the repository accepts.
const ALLOWED_NAMES: &[&str] = &[
    ".gitignore",
    ".gitattributes",
    ".editorconfig",
    ".ravana-root",
    "pre-commit",
    "commit-msg",
    "LICENSE",
    "NOTICE",
];

/// Binary files the repository carries on purpose, by path: the program's
/// icon, the logo shown on the game's start screen and its dark-ink copy
/// for light pages, all Ravana's own. They still keep to the size limit and
/// the forbidden signatures.
const ALLOWED_BINARIES: &[&str] = &[
    "apps/ravana/ravana.ico",
    "crates/ravana-graphics/src/output/logo/logo.png",
    ".github/logo-ink.png",
];

/// Leading signatures of formats that must never be committed.
const FORBIDDEN_MAGIC: &[(&[u8], &str)] = &[
    (b"MZ", "PE executable"),
    (b"DXBC", "shader container"),
    (b"DDS ", "DDS texture"),
    (b"RIFF", "RIFF audio or video"),
    (b"BC\xC0\xDE", "LLVM bitcode"),
    (b"Microsoft C/C++ MSF", "PDB"),
    (b"!<arch>", "library archive"),
    (b"PK\x03\x04", "zip archive"),
    (b"7z\xBC\xAF", "7-zip archive"),
    (b"MSCF", "cabinet"),
    (b"RPF", "game archive"),
    (b"SGD5", "game shader database"),
];

/// Checks the working tree, or only the staged files with `staged`.
///
/// # Errors
///
/// Returns a message listing every violation, or a message when the file
/// list cannot be obtained.
pub(crate) fn run(root: &Path, staged: bool) -> TaskResult {
    let files = if staged {
        workspace::staged_files(root)?
    } else {
        workspace::candidate_files(root)?
    };
    let mut problems = Vec::new();
    for path in &files {
        let Ok(content) = read_content(root, path, staged) else {
            continue;
        };
        problems.extend(
            check(path, &content)
                .into_iter()
                .map(|problem| format!("{path}: {problem}")),
        );
    }
    if problems.is_empty() {
        println!("asset policy: {} files ok", files.len());
        return Ok(());
    }
    Err(format!(
        "asset policy: {} problem(s):\n  {}",
        problems.len(),
        problems.join("\n  ")
    ))
}

/// The bytes of `path`: from the index when `staged`, else from disk.
///
/// # Errors
///
/// Returns a message when the file is gone or unreadable (a deletion, which
/// the caller skips).
fn read_content(root: &Path, path: &str, staged: bool) -> Result<Vec<u8>, String> {
    if staged {
        return workspace::git(root, &["show", &format!(":{path}")]).map(String::into_bytes);
    }
    std::fs::read(root.join(path)).map_err(|error| error.to_string())
}

/// Every policy problem of one file.
fn check(path: &str, content: &[u8]) -> Vec<String> {
    let mut problems = Vec::new();
    let binary = ALLOWED_BINARIES.contains(&path);
    if !binary && !is_allowed_name(path) {
        problems.push(String::from("file type is not on the allowlist"));
    }
    if content.len() > MAX_FILE_BYTES {
        problems.push(format!(
            "{} bytes exceeds the {MAX_FILE_BYTES}-byte limit",
            content.len()
        ));
    }
    if let Some((_, what)) = FORBIDDEN_MAGIC
        .iter()
        .find(|(magic, _)| content.starts_with(magic))
    {
        problems.push(format!("starts with the signature of a {what}"));
    }
    if binary {
        return problems;
    }
    match std::str::from_utf8(content) {
        Ok(text) if text.contains('\0') => problems.push(String::from("contains NUL bytes")),
        Ok(text) => problems.extend(encoded_runs(text)),
        Err(_) => problems.push(String::from("is not UTF-8 text")),
    }
    problems
}

/// Whether the file's extension or name is on the allowlist.
fn is_allowed_name(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    ALLOWED_NAMES.contains(&name)
        || Path::new(name)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| ALLOWED_EXTENSIONS.contains(&extension))
}

/// Problems for hexadecimal or base64 runs long enough to carry data.
fn encoded_runs(text: &str) -> Vec<String> {
    let hex = longest_run(text, |byte| byte.is_ascii_hexdigit());
    let base64 = longest_run(text, |byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')
    });
    let mut problems = Vec::new();
    if hex > MAX_HEX_RUN {
        problems.push(format!(
            "a {hex}-character hexadecimal run looks like embedded data"
        ));
    }
    if base64 > MAX_BASE64_RUN {
        problems.push(format!(
            "a {base64}-character base64 run looks like embedded data"
        ));
    }
    problems
}

/// The length of the longest run of bytes of `text` that satisfy `accept`.
fn longest_run(text: &str, accept: impl Fn(u8) -> bool) -> usize {
    text.bytes()
        .fold((0_usize, 0_usize), |(best, current), byte| {
            let current = if accept(byte) { current + 1 } else { 0 };
            (best.max(current), current)
        })
        .0
}

#[cfg(test)]
mod tests {
    use super::{check, is_allowed_name};

    /// Source and documentation files are allowed; binaries and archives are not.
    #[test]
    fn allowlist_by_name() {
        assert!(is_allowed_name("crates/ravana-core/src/lib.rs"));
        assert!(is_allowed_name("LICENSE"));
        assert!(is_allowed_name(".githooks/pre-commit"));
        assert!(is_allowed_name(".githooks/commit-msg"));
        assert!(!is_allowed_name("dump/game_scarlett_master.exe"));
        assert!(!is_allowed_name("assets/shaders.rpf"));
    }

    /// The program's icon is the one binary file allowed, by its path.
    #[test]
    fn icon_is_allowed_by_path() {
        let icon = [0_u8, 0, 1, 0, 1, 0, 0, 0];
        let none: Vec<String> = Vec::new();
        assert_eq!(check("apps/ravana/ravana.ico", &icon), none);
        assert_ne!(check("assets/other.ico", &icon), none);
        assert_ne!(check("apps/ravana/ravana.ico", b"MZ\x90\x00"), none);
    }

    /// The logo is allowed by its path alone, and still refused when it
    /// carries a forbidden signature.
    #[test]
    fn logo_is_allowed_by_path() {
        let logo = [0x89_u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let none: Vec<String> = Vec::new();
        assert_eq!(
            check("crates/ravana-graphics/src/output/logo/logo.png", &logo),
            none
        );
        assert_eq!(check(".github/logo-ink.png", &logo), none);
        assert_ne!(
            check("crates/ravana-graphics/src/output/logo/other.png", &logo),
            none
        );
        assert_ne!(
            check(
                "crates/ravana-graphics/src/output/logo/logo.png",
                b"MZ\x90\x00"
            ),
            none
        );
    }

    /// A binary signature is refused even under an allowed extension.
    #[test]
    fn magic_is_refused() {
        assert_ne!(check("notes.txt", b"MZ\x90\x00"), Vec::<String>::new());
    }

    /// A long hexadecimal run is refused; a checksum-sized one is fine.
    #[test]
    fn hex_runs() {
        let checksum = "a".repeat(64);
        assert_eq!(
            check("Cargo.lock", checksum.as_bytes()),
            Vec::<String>::new()
        );
        let blob = "0123456789abcdef".repeat(20);
        assert_ne!(check("data.txt", blob.as_bytes()), Vec::<String>::new());
    }
}
