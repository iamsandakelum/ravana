//! What the front end makes of one native program before it is lowered, in
//! the translation's order: the program form of its patched code, a
//! compute program's user-table loads replaced, then its lane form, its
//! resource trace through the lane form and its stage I/O. A failed lane
//! form does not stop the trace, which then refuses descriptors chosen in
//! each lane and skips the waterfall proofs; the error reported is the
//! trace's, then the stage I/O's, then the lane form's. Another form of
//! the program, or the same with branches taken by whole waves, is made
//! again the same way.

use std::collections::BTreeSet;

use crate::front::ir::Program;
use crate::front::{FrontError, build, user_table};
use crate::lanes::form::LaneForm;
use crate::native;
use crate::stage_io::{self, Io};
use crate::trace::{self, Trace};

/// A native program the front end has taken.
#[derive(Debug)]
pub struct Prepared {
    /// Its program form.
    pub program: Program,
    /// The program seen from one lane.
    pub lanes: LaneForm,
    /// Where its resources come from.
    pub trace: Trace,
    /// What its input registers, interpolations and exports mean.
    pub io: Io,
}

/// The program form, lane form, trace and stage I/O of `native`.
///
/// # Errors
///
/// Returns the build's error, else the trace's, the stage I/O's or the
/// lane form's, in that order.
pub fn prepare(native: &native::Program) -> Result<Prepared, FrontError> {
    let mut program = build(&native.patched_code(), native.wave64, native.vgprs)?;
    user_table::replace_loads(&mut program, native);
    prepare_form(native, program, &BTreeSet::new(), &BTreeSet::new())
}

/// The lane form, trace and stage I/O of `program`, a program form of
/// `native`, its blocks in `wide` branching as the whole console wave and
/// those in `host` as each host wave.
///
/// # Errors
///
/// Returns the trace's error, else the stage I/O's or the lane form's, in
/// that order.
pub fn prepare_form(
    native: &native::Program,
    program: Program,
    wide: &BTreeSet<usize>,
    host: &BTreeSet<usize>,
) -> Result<Prepared, FrontError> {
    let (lanes, trace, io) = ordered(
        LaneForm::of(&program, wide, host),
        |lanes| trace::trace(&program, &native.layout, native.stage, lanes),
        || stage_io::raise(&program, native),
    )?;
    Ok(Prepared {
        program,
        lanes,
        trace,
        io,
    })
}

/// The lane form `lanes`, the trace `trace` makes through it when there is
/// one, and the stage I/O `io` raises once the trace is made; a failed
/// lane form is reported last.
fn ordered<L, T, I>(
    lanes: Result<L, FrontError>,
    trace: impl FnOnce(Option<&L>) -> Result<T, FrontError>,
    io: impl FnOnce() -> Result<I, FrontError>,
) -> Result<(L, T, I), FrontError> {
    let trace = trace(lanes.as_ref().ok())?;
    let io = io()?;
    Ok((lanes?, trace, io))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{ordered, prepare};
    use crate::encode::{LITERAL, code, smem, sop1, sop2, sopp};
    use crate::front::FrontError;
    use crate::native::{self, Dispatch, RootKind, RootParameter, Stage, StageIo};

    /// The refusal `what` at byte 0.
    const fn refused(what: &'static str) -> FrontError {
        FrontError::Refusal { offset: 0, what }
    }

    /// A failed trace is reported before the stage I/O is raised, a failed
    /// stage I/O before a failed lane form, and the trace goes without a
    /// lane form that failed.
    #[test]
    fn reports_errors_in_order() {
        let raised = Cell::new(0);
        let raise = |result: Result<(), FrontError>| {
            raised.set(raised.get() + 1);
            result
        };
        let failed = || Err::<u8, _>(refused("lane form"));
        let without = |lanes: Option<&u8>| {
            assert_eq!(lanes, None);
            Ok(())
        };
        let all = ordered(
            failed(),
            |_| Err::<(), _>(refused("trace")),
            || raise(Err(refused("I/O"))),
        );
        assert_eq!(all, Err(refused("trace")));
        assert_eq!(raised.get(), 0);
        let two = ordered(failed(), without, || raise(Err(refused("I/O"))));
        assert_eq!(two, Err(refused("I/O")));
        let one = ordered(failed(), without, || raise(Ok(())));
        assert_eq!(one, Err(refused("lane form")));
        let none = ordered(Ok(7), |lanes| Ok(lanes.copied()), || raise(Ok(())));
        assert_eq!(none, Ok((7, Some(7), ())));
        assert_eq!(raised.get(), 3);
    }

    /// A compute program's user-table loads are gone before the trace runs,
    /// and its stage I/O counts the SGPRs the hardware sets.
    #[test]
    fn replaces_table_loads_first() {
        let words = [
            &[
                sop2("s_and_b32", 3, 1, LITERAL),
                0xFF,
                sop1("s_mov_b32", 2, 0),
            ][..],
            &smem("s_load_dword", 5, 2, 0x10),
            &smem("s_load_dwordx2", 0, 2, 0),
            &[sopp("s_endpgm", 0)],
        ]
        .concat();
        let layout = [
            (RootKind::Descriptor, 16, 2),
            (RootKind::Descriptor, 18, 2),
            (RootKind::Constants, 20, 16),
        ];
        let native = native::Program {
            stage: Stage::Cs,
            wave64: false,
            vgprs: 4,
            sgprs: 106,
            lds_bytes: 0,
            layout: layout
                .iter()
                .zip(0..)
                .map(|(&(kind, user_data, dwords), slot)| RootParameter {
                    kind,
                    table_offset: 0,
                    dwords,
                    base_register: 0,
                    user_data,
                    slot,
                })
                .collect(),
            bindings: Vec::new(),
            io: StageIo::Compute(Dispatch {
                rsrc2: 0x88,
                threads: [64, 1, 1],
            }),
            code: code(&words),
        };
        let prepared = prepare(&native).unwrap();
        let ops: usize = prepared.program.blocks.iter().map(|b| b.ops.len()).sum();
        assert_eq!(ops, 1);
        assert!(prepared.trace.accesses.is_empty());
        assert_eq!(prepared.io.initialized_sgprs, Some(5));
    }
}
