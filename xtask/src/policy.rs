//! Asset policy: only small text files are allowed in the repository, and
//! none names a person's own folders, a machine's scratch files or the
//! folders beside the checkout.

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

/// Third-party sources the repository carries unchanged under their own
/// licence, by path, whatever their extension: NVIDIA's NIS SDK 1.0.3
/// shader and header, with its MIT licence beside them. They still keep to
/// every text check.
const THIRD_PARTY: &[&str] = &[
    "crates/ravana-graphics/src/upscale/nis/LICENSE.txt",
    "crates/ravana-graphics/src/upscale/nis/NIS_Main.hlsl",
    "crates/ravana-graphics/src/upscale/nis/NIS_Scaler.h",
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

/// The names a Windows user's folder may carry in the repository,
/// lowercase: the placeholders that stand for whoever runs Ravana.
const USER_PLACEHOLDERS: &[&str] = &["you", "someone"];

/// The folders, lowercase and in order, that lead into a user profile's
/// temporary files.
const PROFILE_TEMP: &[&str] = &["appdata", "local", "temp"];

/// The folder of a session's scratch files.
const SCRATCH: &str = "scratchpad";

/// What ends a user folder's name once every separator reads `/`: the
/// quotes, brackets and punctuation code and prose put after a path.
const NAME_ENDS: &[char] = &[
    '/', '"', '\'', '`', ')', ']', '}', '>', ',', ';', '|', '*', '?', ':',
];

/// What opens a variable, or a placeholder in angle brackets, where a user
/// folder's name would be.
const NAME_STAND_INS: &[char] = &['%', '$', '{', '<'];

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
    let folders = checkout_folders(root);
    let mut problems = Vec::new();
    for path in &files {
        let Ok(content) = read_content(root, path, staged) else {
            continue;
        };
        let beside = std::str::from_utf8(&content)
            .map_or_else(|_| Vec::new(), |text| machine_paths(text, &folders));
        problems.extend(
            check(path, &content)
                .into_iter()
                .chain(beside)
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
    if !binary && !THIRD_PARTY.contains(&path) && !is_allowed_name(path) {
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
        Ok(text) => {
            problems.extend(encoded_runs(text));
            problems.extend(personal_paths(text));
        }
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

/// Problems for paths that tie a file to one person or one machine: a
/// Windows user's folder named other than the placeholders, a path into a
/// user profile's temporary files, or one through a scratch folder; each
/// with its line, never what it found there.
fn personal_paths(text: &str) -> Vec<String> {
    let path = path_form(text);
    let temp = PROFILE_TEMP.join("/");
    let mut found: Vec<(usize, &str)> = user_folders(&path)
        .filter(|&(_, name)| !placeholder(name))
        .map(|(at, _)| {
            (
                at,
                "names a Windows user's folder; write you or Someone there",
            )
        })
        .chain(
            whole(&path, &temp)
                .map(|(at, _, _)| (at, "points into a user profile's temporary files")),
        )
        .chain(
            whole(&path, SCRATCH)
                .filter(|&(_, before, after)| before == Some('/') || after == Some('/'))
                .map(|(at, _, _)| (at, "points into a scratch folder")),
        )
        .collect();
    found.sort_unstable();
    found
        .into_iter()
        .map(|(at, what)| format!("line {} {what}", path[..at].matches('\n').count() + 1))
        .collect()
}

/// Problems for paths into the folder the checkout sits in, written as any
/// of `folders` from [`checkout_folders`]: such a path names this machine's
/// own layout and the files kept beside the checkout, never Ravana's; each
/// with its line, never what it found there.
fn machine_paths(text: &str, folders: &[String]) -> Vec<String> {
    let path = path_form(text);
    let mut lines: Vec<usize> = folders
        .iter()
        .flat_map(|folder| whole(&path, folder).map(|(at, _, _)| at))
        .map(|at| path[..at].matches('\n').count() + 1)
        .collect();
    lines.sort_unstable();
    lines.dedup();
    lines
        .into_iter()
        .map(|line| format!("line {line} points into the folder this checkout sits in"))
        .collect()
}

/// The folder holding the checkout at `root`, in [`path_form`]: as written
/// and, under a drive, as a shell's `/d/` path too; none when the checkout
/// sits at the top of a drive or a file system, whose name says nothing of
/// the machine.
fn checkout_folders(root: &Path) -> Vec<String> {
    let Some(parent) = root.parent() else {
        return Vec::new();
    };
    let named = parent.components().any(|part| {
        matches!(part, std::path::Component::Normal(name) if !name.to_string_lossy().ends_with(':'))
    });
    if !named {
        return Vec::new();
    }
    let form = path_form(&parent.to_string_lossy());
    let form = form
        .trim_start_matches("/?/")
        .trim_end_matches('/')
        .to_owned();
    let mut forms = vec![form.clone()];
    let mut characters = form.chars();
    if let (Some(letter), Some(':'), Some('/')) =
        (characters.next(), characters.next(), characters.next())
        && letter.is_ascii_alphabetic()
    {
        forms.push(format!("/{letter}/{}", &form[3..]));
    }
    forms
}

/// `text` in lower case with every run of slashes and backslashes one `/`,
/// so a path reads alike however it is written or escaped; its lines stay
/// as they were.
fn path_form(text: &str) -> String {
    let mut form = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '/' | '\\') {
            if !form.ends_with('/') {
                form.push('/');
            }
        } else {
            form.extend(character.to_lowercase());
        }
    }
    form
}

/// Every place in `path`, in [`path_form`], where `word` stands whole, no
/// letter or digit touching it, with the characters on either side.
fn whole<'a>(
    path: &'a str,
    word: &'a str,
) -> impl Iterator<Item = (usize, Option<char>, Option<char>)> + 'a {
    path.match_indices(word).filter_map(move |(at, _)| {
        let before = path[..at].chars().next_back();
        let after = path[at + word.len()..].chars().next();
        let touching = |side: Option<char>| side.is_some_and(char::is_alphanumeric);
        (!touching(before) && !touching(after)).then_some((at, before, after))
    })
}

/// Every Windows user's folder in `path`, in [`path_form`], under a drive
/// written `C:` or as a shell's `/c`: where it starts and the name it
/// carries, which ends at a separator, a space or [`NAME_ENDS`], less any
/// dots it ends with.
fn user_folders(path: &str) -> impl Iterator<Item = (usize, &str)> {
    whole(path, "users").filter_map(move |(at, _, after)| {
        if after != Some('/') || !ends_in_drive(&path[..at]) {
            return None;
        }
        let name = path[at + "users/".len()..]
            .split(|character: char| character.is_whitespace() || NAME_ENDS.contains(&character))
            .next()
            .unwrap_or_default()
            .trim_end_matches(['.', '\u{2026}']);
        Some((at, name))
    })
}

/// Whether `before`, the text up to a `users` folder, ends in a drive and
/// its separator: a letter and a colon, or a slash and a letter, standing
/// apart from any name written before it.
fn ends_in_drive(before: &str) -> bool {
    let Some(rest) = before.strip_suffix('/') else {
        return false;
    };
    let mut back = rest.chars().rev();
    let (letter, ahead) = match (back.next(), back.next()) {
        (Some(':'), Some(letter)) | (Some(letter), Some('/')) => (letter, back.next()),
        _ => return false,
    };
    letter.is_ascii_alphabetic()
        && !ahead.is_some_and(|character| character.is_alphanumeric() || ".-_~".contains(character))
}

/// Whether `name`, a user folder's name in lower case, names no one: one of
/// [`USER_PLACEHOLDERS`], a variable or a placeholder in angle brackets, or
/// nothing, as an elided or cut path leaves it.
fn placeholder(name: &str) -> bool {
    name.is_empty() || name.starts_with(NAME_STAND_INS) || USER_PLACEHOLDERS.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::{SCRATCH, check, checkout_folders, is_allowed_name, machine_paths};
    use std::path::Path;

    /// A path into the folder the checkout sits in is refused however it
    /// is written, as a drive path, a shell's or escaped; one under a
    /// longer name, on another drive or in a web address is not, and a
    /// checkout at the top of a drive refuses none. The paths are put
    /// together here, so this file holds none whole.
    #[test]
    fn paths_beside_the_checkout_are_refused() {
        let root = ["Q:", "Lab", "Desk", "Ravana"].join("\\");
        let folders = checkout_folders(Path::new(&root));
        let line_two = vec![String::from(
            "line 2 points into the folder this checkout sits in",
        )];
        let refused = [
            ["Q:", "Lab", "Desk", "notes", "a.md"].join("\\"),
            ["q:", "LAB", "desk"].join("/"),
            ["", "q", "Lab", "Desk", "Ravana", "src"].join("/"),
            format!("\"{}\"", ["Q:", "Lab", "Desk", "x"].join("\\\\")),
        ];
        for text in &refused {
            assert_eq!(
                machine_paths(&format!("one\n{text}\n"), &folders),
                line_two,
                "{text}"
            );
        }
        let kept = [
            ["Q:", "Lab", "Desktop"].join("\\"),
            ["D:", "Lab", "Desk"].join("\\"),
            String::from("https://example.com/lab/desk"),
        ];
        for text in &kept {
            assert_eq!(
                machine_paths(text, &folders),
                Vec::<String>::new(),
                "{text}"
            );
        }
        assert_eq!(
            checkout_folders(Path::new(&["Q:", "Ravana"].join("\\"))),
            Vec::<String>::new()
        );
    }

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

    /// NVIDIA's NIS header is allowed by its path alone, still held to the
    /// text checks; a header anywhere else is not.
    #[test]
    fn third_party_sources_are_allowed_by_path() {
        let none: Vec<String> = Vec::new();
        let header = "crates/ravana-graphics/src/upscale/nis/NIS_Scaler.h";
        assert_eq!(check(header, b"#define NIS_SCALER 1\n"), none);
        assert_ne!(
            check("crates/ravana-graphics/src/other.h", b"int a;\n"),
            none
        );
        assert_ne!(check(header, b"MZ\x90\x00"), none);
        assert_ne!(check(header, &[0xFF, 0xFE, 0x00]), none);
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

    /// A Windows user's folder is refused unless its name is a placeholder,
    /// a variable, or elided, however its separators are written or
    /// escaped; a path into a user profile's temporary files or through a
    /// scratch folder is refused, the word alone and a web address are
    /// not. The paths are put together here, so this file holds none whole.
    #[test]
    fn personal_paths_are_refused() {
        let none: Vec<String> = Vec::new();
        let user = |name: &str, separator: &str| {
            ["C:", "Users", name, "AppData", "Local", "Ravana"].join(separator)
        };
        let kept = [
            user("you", "\\"),
            user("Someone", "/"),
            user("YOU", "\\\\"),
            user("%USERNAME%", "\\"),
            user("<name>", "\\"),
            format!("under {}.", ["C:", "Users", "you"].join("\\")),
            format!("`{}...`", ["C:", "Users", ""].join("\\")),
            format!("starts_with(r\"{}\")", ["C:", "Users", ""].join("\\")),
            String::from("https://example.com/c/users/jdoe"),
            format!("the {SCRATCH} idea"),
        ];
        for text in &kept {
            assert_eq!(check("notes.md", text.as_bytes()), none, "{text}");
        }
        let named = vec![String::from(
            "line 1 names a Windows user's folder; write you or Someone there",
        )];
        let refused = [
            user("jdoe", "\\"),
            user("jdoe", "/"),
            user("jdoe", "\\\\"),
            user("JDoe~1", "\\"),
            format!("PATH=$PATH:{}", ["", "c", "Users", "jdoe", "bin"].join("/")),
            format!("file:///{}", user("jdoe", "/")),
        ];
        for text in &refused {
            assert_eq!(check("notes.md", text.as_bytes()), named, "{text}");
        }
        let temp = ["C:", "Users", "you", "AppData", "Local", "Temp", "run.txt"].join("\\");
        assert_eq!(
            check("run.sh", format!("one\ntwo {temp}\n").as_bytes()),
            vec![String::from(
                "line 2 points into a user profile's temporary files"
            )]
        );
        let scratch = ["", "tmp", SCRATCH, "out.txt"].join("/");
        assert_eq!(
            check("run.sh", scratch.as_bytes()),
            vec![String::from("line 1 points into a scratch folder")]
        );
    }
}
