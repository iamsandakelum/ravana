//! The doctor report and its text output.

use std::fmt::Write as _;

/// How a finding bears on running Ravana, from harmless to blocking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Status {
    /// Information only.
    Info,
    /// Meets what Ravana needs.
    Pass,
    /// Works, but not as well as it could.
    Warn,
    /// Blocks Ravana from running well or at all.
    Fail,
}

impl Status {
    /// The tag printed in front of the finding.
    fn tag(self) -> &'static str {
        match self {
            Self::Info => "[info]",
            Self::Pass => "[ ok ]",
            Self::Warn => "[warn]",
            Self::Fail => "[FAIL]",
        }
    }
}

/// One finding.
#[derive(Debug, Clone)]
struct Finding {
    /// How it bears on running Ravana.
    status: Status,
    /// What was checked.
    label: String,
    /// What was found.
    detail: String,
}

/// A titled group of findings.
#[derive(Debug, Clone)]
pub(crate) struct Section {
    /// The section's heading.
    title: &'static str,
    /// Its findings, in the order added.
    findings: Vec<Finding>,
}

impl Section {
    /// Adds a finding.
    pub(crate) fn add(
        &mut self,
        status: Status,
        label: impl Into<String>,
        detail: impl Into<String>,
    ) {
        self.findings.push(Finding {
            status,
            label: label.into(),
            detail: detail.into(),
        });
    }
}

/// The whole report.
#[derive(Debug, Clone, Default)]
pub(crate) struct Report {
    /// The sections, in the order opened.
    sections: Vec<Section>,
}

impl Report {
    /// Opens a new section and returns it for adding findings.
    pub(crate) fn section(&mut self, title: &'static str) -> &mut Section {
        self.sections.push(Section {
            title,
            findings: Vec::new(),
        });
        let last = self.sections.len() - 1;
        &mut self.sections[last]
    }

    /// The most serious status of any finding.
    pub(crate) fn worst(&self) -> Status {
        self.sections
            .iter()
            .flat_map(|section| section.findings.iter().map(|finding| finding.status))
            .max()
            .unwrap_or(Status::Info)
    }

    /// The report as aligned text, followed by a one-line verdict.
    pub(crate) fn render(&self) -> String {
        let width = self
            .sections
            .iter()
            .flat_map(|section| section.findings.iter().map(|finding| finding.label.len()))
            .max()
            .unwrap_or(0);
        let mut out = String::new();
        for section in &self.sections {
            let _ = writeln!(out, "\n{}", section.title);
            for finding in &section.findings {
                let _ = writeln!(
                    out,
                    "  {} {:<width$}  {}",
                    finding.status.tag(),
                    finding.label,
                    finding.detail
                );
            }
        }
        let _ = writeln!(out, "\n{}", verdict(self.worst()));
        out
    }
}

/// The closing line for a report whose worst status is `worst`.
fn verdict(worst: Status) -> &'static str {
    match worst {
        Status::Info | Status::Pass => "Everything Ravana checks is in order.",
        Status::Warn => "Ravana can run; the warnings above cost performance or features.",
        Status::Fail => "Ravana cannot run well until the failures above are fixed.",
    }
}

#[cfg(test)]
mod tests {
    use super::{Report, Status};

    /// The worst status wins and the text carries labels and the verdict.
    #[test]
    fn renders_and_ranks() {
        let mut report = Report::default();
        report.section("A").add(Status::Pass, "first", "fine");
        report.section("B").add(Status::Warn, "second", "meh");
        assert_eq!(report.worst(), Status::Warn);
        let text = report.render();
        assert!(text.contains("[ ok ] first"));
        assert!(text.contains("[warn] second"));
        assert!(text.contains("Ravana can run"));
    }
}
