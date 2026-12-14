//! Pipelines AMD's driver failed to compile, kept across runs: each run in
//! which the driver fails inside its own compiler making a pipeline strikes
//! it once, and a pipeline struck in two runs is left out of later runs and
//! warms until the driver or the translations change. The file holds what
//! the strikes were made under, the driver's version and the translations'
//! fingerprint, on its first line, then a line a pipeline: its key, its
//! strikes and the run that struck it last.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The file's name, in the folder of the pipeline library.
const FILE: &str = "struck.txt";

/// The folder of the pipeline library, in the home's cache.
const FOLDER: &str = "pipelines";

/// The file of strikes in the home's cache `cache`.
pub fn file_in(cache: &Path) -> PathBuf {
    cache.join(FOLDER).join(FILE)
}

/// The strikes that leave a pipeline out.
const LEFT_OUT_AT: u32 = 2;

/// What the first line starts with.
const UNDER: &str = "under ";

/// The pipelines struck, and what they were struck under.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Struck {
    /// What the strikes were made under: the driver's version and the
    /// translations' fingerprint, as one line.
    pub under: String,
    /// Each pipeline's strikes and the run that struck it last, by key.
    pub pipelines: BTreeMap<String, (u32, u64)>,
}

impl Struck {
    /// The pipelines `text`, a file's, holds; lines that do not read are
    /// passed over.
    pub fn parse(text: &str) -> Self {
        let mut lines = text.lines();
        let under = lines
            .next()
            .and_then(|line| line.strip_prefix(UNDER))
            .unwrap_or_default()
            .to_owned();
        let pipelines = lines
            .filter_map(|line| {
                let mut words = line.split_whitespace();
                let key = words.next()?;
                let strikes = words.next()?.parse().ok()?;
                let run = words.next()?.parse().ok()?;
                Some((key.to_owned(), (strikes, run)))
            })
            .collect();
        Self { under, pipelines }
    }

    /// The file's text.
    pub fn text(&self) -> String {
        let mut text = format!("{UNDER}{}\n", self.under);
        for (key, (strikes, run)) in &self.pipelines {
            let _ = writeln!(text, "{key} {strikes} {run}");
        }
        text
    }

    /// The same where it was struck under `under`, else none struck under
    /// it: a new driver or new translations try every pipeline again.
    #[must_use]
    pub fn under(self, under: &str) -> Self {
        if self.under == under {
            self
        } else {
            Self {
                under: under.to_owned(),
                pipelines: BTreeMap::new(),
            }
        }
    }

    /// Strikes the pipeline `key` in run `run`, once a run: whether this
    /// strike counted.
    pub fn strike(&mut self, key: &str, run: u64) -> bool {
        let entry = self.pipelines.entry(key.to_owned()).or_insert((0, 0));
        if entry.0 > 0 && entry.1 == run {
            return false;
        }
        *entry = (entry.0.saturating_add(1), run);
        true
    }

    /// Whether the pipeline `key` is left out: struck in two runs.
    pub fn left_out(&self, key: &str) -> bool {
        self.pipelines
            .get(key)
            .is_some_and(|&(strikes, _)| strikes >= LEFT_OUT_AT)
    }

    /// How many pipelines are left out.
    pub fn left_out_count(&self) -> usize {
        self.pipelines
            .values()
            .filter(|&&(strikes, _)| strikes >= LEFT_OUT_AT)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::Struck;

    /// A pipeline struck in one run is not left out; struck again in that
    /// run it still is not; struck in a second run it is. The file reads
    /// back as it was written, and under another driver or fingerprint
    /// holds nothing.
    #[test]
    fn two_runs_leave_a_pipeline_out() {
        let mut struck = Struck::default().under("32.0.21025.1 abcd");
        assert!(struck.strike("00ff", 7));
        assert!(!struck.strike("00ff", 7));
        assert!(!struck.left_out("00ff"));
        assert!(struck.strike("00ff", 8));
        assert!(struck.left_out("00ff"));
        assert_eq!(struck.left_out_count(), 1);
        let read = Struck::parse(&struck.text());
        assert_eq!(read, struck);
        assert!(read.clone().under("32.0.21025.1 abcd").left_out("00ff"));
        assert!(!read.clone().under("32.0.22000.1 abcd").left_out("00ff"));
        assert!(!read.under("32.0.21025.1 beef").left_out("00ff"));
        assert_eq!(Struck::parse("nonsense\nab cd\n"), Struck::default());
    }
}
