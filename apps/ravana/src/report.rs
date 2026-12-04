//! The doctor's report: its rows in blocks, and the sheet they make, with
//! a footer that counts the checks, warnings and failures and says what
//! they mean for running Ravana.

use ravana_core::panel::{Mark, Piece, Tone, counted};
use ravana_core::sheet::{Row, Sheet};

/// The doctor's rows, in blocks.
#[derive(Debug, Clone, Default)]
pub(crate) struct Report {
    /// The blocks, in the order added.
    blocks: Vec<Vec<Row>>,
}

impl Report {
    /// Adds a block of `rows`; an empty one is left out.
    pub(crate) fn block(&mut self, rows: Vec<Row>) {
        if !rows.is_empty() {
            self.blocks.push(rows);
        }
    }

    /// The worst mark of any row; the waiting mark when there is none.
    pub(crate) fn worst(&self) -> Mark {
        self.blocks
            .iter()
            .flatten()
            .filter_map(Row::mark)
            .max()
            .unwrap_or(Mark::Waiting)
    }

    /// The rows marked `mark`, or every row when `mark` is `None`.
    fn count(&self, mark: Option<Mark>) -> u64 {
        let rows = self
            .blocks
            .iter()
            .flatten()
            .filter(|row| mark.is_none() || row.mark() == mark)
            .count();
        u64::try_from(rows).unwrap_or(u64::MAX)
    }

    /// The sheet: the rows in their blocks under the title "doctor" and
    /// `context`, and a footer counting the checks, the warnings and the
    /// failures, with what they mean on its right.
    pub(crate) fn sheet(&self, context: &str) -> Sheet {
        let checks = self.count(None);
        let mut left: Vec<Piece> = vec![(Tone::Plain, counted(checks, "check", "checks"))];
        let warnings = self.count(Some(Mark::Warning));
        if warnings > 0 {
            left.push((
                Tone::Warning,
                format!(" · {}", counted(warnings, "warning", "warnings")),
            ));
        }
        let failures = self.count(Some(Mark::Failed));
        if failures > 0 {
            left.push((
                Tone::Failed,
                format!(" · {}", counted(failures, "failure", "failures")),
            ));
        }
        let verdict = match self.worst() {
            Mark::Failed => "the failures keep Ravana from running",
            Mark::Warning => "Ravana runs; the warnings cost speed or features",
            Mark::Waiting | Mark::Done | Mark::Busy | Mark::Info => {
                "everything Ravana checks is in order"
            }
        };
        let mut sheet = Sheet::new("doctor").context(context);
        for block in &self.blocks {
            sheet = sheet.block(block.clone());
        }
        sheet.footer(left, verdict)
    }
}

#[cfg(test)]
mod tests {
    use ravana_core::panel::{BRAND, Mark, Tone};
    use ravana_core::sheet::Row;

    use super::Report;

    /// A row named `name` marked `mark`.
    fn row(mark: Mark, name: &str) -> Row {
        Row::status(mark, name, vec![(Tone::Plain, String::from("text"))])
    }

    /// The worst mark wins, the footer counts the checks, warnings and
    /// failures, each agreeing with its count, and says what they mean.
    #[test]
    fn marks_and_counts() {
        let mut fine = Report::default();
        fine.block(vec![row(Mark::Done, "first"), row(Mark::Info, "second")]);
        fine.block(Vec::new());
        assert_eq!(fine.worst(), Mark::Info);
        let lines = fine.sheet("Xbox Series X").lines();
        assert_eq!(lines[0], format!("{BRAND} · doctor · Xbox Series X"));
        assert_eq!(
            lines.last().map(String::as_str),
            Some("2 checks  everything Ravana checks is in order")
        );
        let mut warned = fine.clone();
        warned.block(vec![row(Mark::Warning, "third")]);
        assert_eq!(warned.worst(), Mark::Warning);
        assert_eq!(
            warned.sheet("").lines().last().map(String::as_str),
            Some("3 checks · 1 warning  Ravana runs; the warnings cost speed or features")
        );
        let mut failed = warned.clone();
        failed.block(vec![
            row(Mark::Failed, "fourth"),
            row(Mark::Failed, "fifth"),
            row(Mark::Warning, "sixth"),
        ]);
        assert_eq!(failed.worst(), Mark::Failed);
        let sheet = failed.sheet("");
        assert_eq!(sheet.worst(), Mark::Failed);
        assert_eq!(
            sheet.lines().last().map(String::as_str),
            Some("6 checks · 2 warnings · 2 failures  the failures keep Ravana from running")
        );
    }
}
