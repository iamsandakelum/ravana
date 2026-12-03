//! The process's pace: timers of one millisecond for the whole run, kept
//! while the window is hidden, full speed rather than efficiency mode, and
//! a priority above normal programs. The title paces itself with short
//! sleeps (its audio mixer sleeps about 4 ms per 5.3 ms block) and cannot
//! tune timers on the console, and its streaming thread does all loading
//! below normal priority: a busy program at normal priority starved it.

use ravana_core::switches::{Flag, Rule, Text};

/// Whether Windows may run the process in efficiency mode.
static EFFICIENCY_MODE: Flag = Flag::new("RAVANA_EFFICIENCY_MODE", Rule::OnlyIfOne);

/// `normal` or `0` keeps the process at normal priority.
static PROCESS_PRIORITY: Text = Text::new("RAVANA_PROCESS_PRIORITY");

/// What Windows granted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paced {
    /// Power throttling is off as asked.
    pub throttling_off: bool,
    /// Timers tick every millisecond.
    pub fine_timers: bool,
    /// The process runs above normal; `None` when it was not asked to.
    pub above_normal: Option<bool>,
}

/// Sets the process's pace, once, before the title runs.
pub fn pace() -> Paced {
    let efficiency = EFFICIENCY_MODE.on();
    let throttling_off = ravana_sys::process::keep_timers(efficiency).is_ok();
    let fine_timers = ravana_sys::process::fine_timers();
    let above_normal = (!keeps_normal(PROCESS_PRIORITY.get()))
        .then(|| ravana_sys::process::run_above_normal().is_ok());
    let paced = Paced {
        throttling_off,
        fine_timers,
        above_normal,
    };
    tracing::info!(
        throttling_off,
        efficiency_allowed = efficiency,
        one_ms_timers = fine_timers,
        above_normal = ?above_normal,
        "the process's pace"
    );
    paced
}

/// Whether `RAVANA_PROCESS_PRIORITY`'s text keeps normal priority.
fn keeps_normal(text: Option<&str>) -> bool {
    matches!(text.map(str::trim), Some("normal" | "0"))
}

#[cfg(test)]
mod tests {
    use super::keeps_normal;

    /// `normal` and `0` keep normal priority; anything else, or nothing,
    /// raises it.
    #[test]
    fn priority_switch() {
        assert!(keeps_normal(Some("normal")) && keeps_normal(Some("0")));
        assert!(!keeps_normal(None) && !keeps_normal(Some("above")));
    }
}
