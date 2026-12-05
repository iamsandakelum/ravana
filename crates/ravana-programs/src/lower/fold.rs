//! Dispatches folded past the card's groups along an axis. The console runs
//! more than 65,535 groups along X, the most a PC card takes, so the host
//! dispatches such a one as rows along X, as many as hold the groups at
//! 65,535 a row, each the groups over the rows rounded up, the rows of each
//! Y one after another, and gives the program the groups asked for along X
//! in a host word, 0 for a dispatch it did not fold. A compute program that
//! reads its group's id works the console's id out of the host's, in the
//! entry block, and the few groups of the last row past the groups asked
//! for leave at once, whole groups, so no barrier waits for them.

use super::attempt::Attempt;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Predicate};
use crate::emit::binding::HostWord;
use crate::native::Stage;

/// The most groups a PC card runs along an axis.
pub(super) const ROW: u32 = 65_535;

/// The console's group id worked out of a folded dispatch, and whether the
/// group runs.
#[derive(Debug, Clone, Copy)]
pub(super) struct Folded {
    /// The console's id along X, Y and Z.
    ids: [dxil::Value; 3],
    /// Whether the group lies within the groups asked for.
    runs: dxil::Value,
}

impl Attempt<'_> {
    /// The id of the group along `component`, made in the entry block: the
    /// console's, worked out of a folded dispatch where the switch asks and
    /// the program is a compute program, else the host's.
    pub(super) fn group_id(&mut self, component: u8) -> dxil::Value {
        if !(self.switches.fold_groups && self.native.stage == Stage::Cs) {
            return self.host_group(component);
        }
        let folded = if let Some(folded) = self.folded {
            folded
        } else {
            let made = self.fold();
            self.folded = Some(made);
            made
        };
        folded.ids[usize::from(component.min(2))]
    }

    /// Whether the group runs at a folded dispatch, for the entry block's
    /// branch; none where the program never reads its group's id.
    pub(super) fn fold_runs(&self) -> Option<dxil::Value> {
        self.folded.map(|folded| folded.runs)
    }

    /// The host's id of the group along `component`, in the entry block.
    fn host_group(&mut self, component: u8) -> dxil::Value {
        let int = self.out.types.int;
        let function = self
            .out
            .module
            .operation(Operation::GroupId, int, int, &[int]);
        let component = self.int(u32::from(component));
        let entry = self.out.entry;
        self.out
            .module
            .call_operation(entry, function, Operation::GroupId, &[component])
    }

    /// The console's group id out of the host's and the host word `asked`,
    /// the groups along X asked for: with `rows` the rows of at most 65,535
    /// that hold them and `length` the groups over the rows rounded up, X
    /// is the row within its Y times `length` plus the host's X, Y the
    /// host's Y over the rows, and Z the host's; a group runs where nothing
    /// was folded or its X lies below the groups asked for.
    fn fold(&mut self) -> Folded {
        let asked = self.host_word(HostWord::DispatchFold, 0, 0);
        let [x, y, z] = [0, 1, 2].map(|component| self.host_group(component));
        let entry = self.out.entry;
        let last = self.int(ROW - 1);
        let row = self.int(ROW);
        let zero = self.int(0);
        let one = self.int(1);
        let reach = self.out.module.binary(entry, Binary::Add, asked, last);
        let rows = self.out.module.binary(entry, Binary::UDiv, reach, row);
        let none = self.out.module.compare(entry, Predicate::Eq, asked, zero);
        let rows = self.out.module.select(entry, none, one, rows);
        let spread = self.out.module.binary(entry, Binary::Add, asked, rows);
        let spread = self.out.module.binary(entry, Binary::Sub, spread, one);
        let length = self.out.module.binary(entry, Binary::UDiv, spread, rows);
        let within = self.out.module.binary(entry, Binary::URem, y, rows);
        let before = self.out.module.binary(entry, Binary::Mul, within, length);
        let console_x = self.out.module.binary(entry, Binary::Add, before, x);
        let console_y = self.out.module.binary(entry, Binary::UDiv, y, rows);
        let ids = [
            self.out.module.select(entry, none, x, console_x),
            self.out.module.select(entry, none, y, console_y),
            z,
        ];
        let inside = self
            .out
            .module
            .compare(entry, Predicate::ULt, console_x, asked);
        let runs = self.out.module.binary(entry, Binary::Or, none, inside);
        Folded { ids, runs }
    }
}
