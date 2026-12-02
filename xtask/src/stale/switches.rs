//! `RAVANA_*` switches the code and the documents disagree on: every
//! switch a member's sources name must be named in the README or under
//! `docs/`, and every switch the documents name must be named in some
//! member's sources, frozen ones included. Xtask's own names are its test
//! fixtures and are not read.

use std::collections::BTreeSet;
use std::path::Path;

use super::{Member, documents, rust_files};

/// The findings: `switches undocumented <NAME>` and `switches unread
/// <NAME>`.
pub(super) fn check(root: &Path, members: &[Member]) -> Vec<String> {
    let mut read_live = BTreeSet::new();
    let mut read_all = BTreeSet::new();
    for member in members.iter().filter(|member| member.folder != "xtask") {
        for file in rust_files(&root.join(&member.folder)) {
            let names = names(&std::fs::read_to_string(&file).unwrap_or_default());
            if !member.frozen {
                read_live.extend(names.iter().cloned());
            }
            read_all.extend(names);
        }
    }
    let mut documented = BTreeSet::new();
    for document in documents(root) {
        documented.extend(names(
            &std::fs::read_to_string(&document).unwrap_or_default(),
        ));
    }
    let mut found: Vec<String> = read_live
        .difference(&documented)
        .map(|name| format!("switches undocumented {name}"))
        .collect();
    found.extend(
        documented
            .difference(&read_all)
            .map(|name| format!("switches unread {name}")),
    );
    found
}

/// Every whole `RAVANA_` name in `text`; a bare prefix such as `RAVANA_`
/// or `RAVANA_*` is no name.
fn names(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let bytes = text.as_bytes();
    let mut at = 0;
    while let Some(offset) = text.get(at..).and_then(|rest| rest.find("RAVANA_")) {
        let start = at + offset;
        let mut end = start + "RAVANA_".len();
        while bytes
            .get(end)
            .is_some_and(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || *byte == b'_')
        {
            end += 1;
        }
        let before = start.checked_sub(1).and_then(|index| bytes.get(index));
        let standalone = before.is_none_or(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_'));
        if let Some(name) = text.get(start..end)
            && standalone
            && !name.ends_with('_')
        {
            found.insert(name.to_owned());
        }
        at = end;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::members;
    use super::super::tests::{folder, write};
    use super::{check, names};

    /// Names are whole and prefixes are not names.
    #[test]
    fn reads_names() {
        let found = names("RAVANA_HOME, `RAVANA_*`, MY_RAVANA_X and RAVANA_LOG=info");
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            ["RAVANA_HOME", "RAVANA_LOG"]
        );
    }

    /// A switch read but not documented, and one documented but read
    /// nowhere, are found; one only a frozen crate reads may be documented.
    #[test]
    fn finds_switches_out_of_step() {
        let root = folder("switches");
        write(&root, "crates/a/Cargo.toml", "");
        write(
            &root,
            "crates/a/src/lib.rs",
            "//! A.\nconst X: &str = \"RAVANA_HOME\";\nconst Y: &str = \"RAVANA_SECRET\";\n",
        );
        write(&root, "crates/ravana-gpu/Cargo.toml", "");
        write(
            &root,
            "crates/ravana-gpu/src/lib.rs",
            "const Z: &str = \"RAVANA_OLD\";\n",
        );
        write(
            &root,
            "README.md",
            "Set `RAVANA_HOME`, or `RAVANA_OLD`, or `RAVANA_GONE`.\n",
        );
        let found = check(&root, &members(&root));
        assert_eq!(
            found,
            [
                "switches undocumented RAVANA_SECRET",
                "switches unread RAVANA_GONE"
            ]
        );
    }
}
