//! Stepped walks on the card. Two walks of the probes' gather, their
//! registers as the lift lists them, are put around bodies of the tests'
//! own: one reading each candidate's class from a table by its primitive,
//! passing over two classes, committing a front face or a two-sided back
//! face and keeping the nearest single-sided back face and the nearest
//! face passed over; one keeping the nearest front face and committing a
//! back face. Each is lowered stepping through its candidates, as the card
//! walks candidates not opaque, and as one query taking every triangle as
//! opaque, and run over structures built on the card. Stepped, neither
//! calls a candidate's getter or commits a candidate, and every query and
//! trace takes every triangle as opaque. Inside a closed box of
//! single-sided faces no face commits and the nearest back face is kept; a
//! face of a class passed over lets the wall behind it commit; a two-sided
//! back face commits; the walk keeping front faces commits the back face
//! behind the nearest; two copies of a square at one distance facing apart
//! are shown the one facing the rays first, whichever the card reports;
//! past the cap the walk takes the nearest triangle, counted where the
//! program reports its events; and over random triangles the stepped walk
//! and the walk of candidates agree lane for lane wherever the order the
//! card shows candidates in cannot change what the walk leaves.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use ravana_d3d::probe::device_capabilities;
use ravana_d3d::{BufferView, Gpu, TopLevel};

use super::attempt::Attempt;
use super::card::{
    Around, DESCRIPTOR, HeapView, Held, LANES, MINUS_ONE, descriptor, table_program, traced_ran,
    traced_timed,
};
use super::options::{AmdForms, HostFacts, LowerModes, LowerSwitches};
use super::{LowerInput, LowerOutput, lower_program};
use crate::dxil::op::Operation;
use crate::dxil::tests::signed;
use crate::dxil::{Cast, Module, Op, Value};
use crate::emit::binding::{EVENT_BYTES, EVENTS, STEPS_CAPPED, events_slot};
use crate::emit::console_signature::ConsoleSignatures;
use crate::encode::{LITERAL, Random, int, mubuf, smem, sop1, sop2, sopp, vgpr, vop1, vop2, vop3};
use crate::encode::{vop3_three, vopc};
use crate::front::rebuild::rebuilt;
use crate::lift::query::{QueryOp, Step};
use crate::lift::{
    COMMITTED_FIELDS, Commit, Meaning, OPACITY, STEP_CAP, SeeThrough, back_flags, first_ordinal,
    front_flags, step_flags, walk,
};
use crate::native;
use crate::prepare::{Prepared, prepare, prepare_form};

/// The probes' gather, whose walks the tests take the registers of.
pub(super) const PROBES: u64 = 0x3592_426e_3e91_42d8;

/// The place among its walks of its first, whose body reads the
/// candidate's record.
pub(super) const RECORDED: usize = 0;

/// The place of its walk that keeps the nearest front face and commits a
/// back face.
const FACING: usize = 6;

/// The program's key in these tests.
pub(super) const KEY: u64 = 0x5EED_0000_0000_5735;

/// The first spare VGPR the tests give a walk, past every register the
/// programs name: the screen probes' walks decide in v65 and v68.
pub(super) const SPARE: u8 = 72;

/// The VGPRs the programs declare.
const VGPRS: u16 = 72;

/// The VGPR holding a lane's byte in the buffer.
const BYTE: u32 = 1;

/// The first of the eight VGPRs a lane's ray is loaded into and its
/// results stored from.
const STAGED: u32 = 2;

/// The bytes of a lane's ray: its extent, origin and direction, then a
/// dword left 0.
const RAY_BYTES: u32 = 32;

/// The byte the triangles' classes start at, past every lane's ray.
pub(super) const CLASSES: u32 = LANES * RAY_BYTES;

/// The classes a scene may give, one a triangle.
const CLASS_COUNT: u32 = 64;

/// The byte each lane's results start at, past the classes.
const RESULTS: u32 = CLASSES + 4 * CLASS_COUNT;

/// The dwords of a lane's results.
const RESULT_DWORDS: usize = 8;

/// The SGPR the structure view's table address is made in.
const TABLE: u32 = 12;

/// The SGPRs the structure view is loaded into.
const VIEWED: u32 = 16;

/// The first of the SGPRs that mark where the query steps go.
const MARKS: u32 = 90;

/// The classes the recorded body passes over, as the title's records name
/// them: never committed, their nearest distance kept.
const PASSED: u32 = 0x3_D800;

/// A class the body passes over.
pub(super) const PASSED_CLASS: u32 = 0x800;

/// The class of a face committed from either side.
const TWO_SIDED: u32 = 0x100;

/// The class of a face never committed, whose back is kept as a single
/// sided face's is.
const UNCOMMITTED: u32 = 0x200;

/// The distance the bodies' trackers start at, as the title's do.
pub(super) const FAR: f32 = 10_000.0;

/// The candidate's hit kind of a front face.
const FRONT_FACE: u32 = 0xFE;

/// The candidate's hit kind of a back face.
const BACK_FACE: u32 = 0xFF;

/// Where the query steps go, by the offsets of the instructions marking
/// them, and the structure view's load.
#[derive(Debug, Clone, Copy)]
pub(super) struct Marks {
    /// The load of the structure view, given the listed view's offset.
    view: u32,
    /// E: the trace.
    entry: u32,
    /// The loop's head: the proceed step.
    head: u32,
    /// The edge into the body: the candidate step.
    candidate: u32,
    /// J: the commit step.
    commit: u32,
    /// The edge out to X: the committed step.
    exit: u32,
}

/// A walk the tests put a body around, or with none run as one query: the
/// listed program it is of and its place there, the registers set before
/// it with their values, its body's words and the eight registers each
/// lane stores after it.
pub(super) struct Shape {
    /// The key of the listed program the walk is of.
    pub(super) program: u64,
    /// The walk's place.
    pub(super) place: usize,
    /// The registers set before E.
    pub(super) entries: Vec<(u32, u32)>,
    /// The body; none for a walk run as one query.
    pub(super) body: Option<Vec<u32>>,
    /// The registers stored after X.
    pub(super) results: [u32; RESULT_DWORDS],
}

impl Shape {
    /// The walk's ordinal through the lift's table.
    pub(super) fn ordinal(&self) -> u32 {
        first_ordinal(self.program) + u32::try_from(self.place).unwrap()
    }
}

/// The ordinal of the walk at `place` of the probes' gather.
fn ordinal(place: usize) -> u32 {
    first_ordinal(PROBES) + u32::try_from(place).unwrap()
}

/// The VGPR of the committed hit's primitive, among the committed field
/// registers a walk with a body writes from [`SPARE`].
const fn committed_primitive() -> u32 {
    SPARE as u32 + COMMITTED_FIELDS as u32 + 4
}

/// The VGPR of the candidate's primitive, among the candidate's field
/// registers.
const fn candidate_primitive() -> u32 {
    SPARE as u32 + 1 + 4
}

/// The walk reading each candidate's class: its body passes over the
/// classes of [`PASSED`], commits a front face or a face of
/// [`TWO_SIDED`] unless of [`UNCOMMITTED`], keeps in v51 the nearest
/// face facing away it does not commit and in v52 the nearest it passes
/// over; each lane stores whether it hit, the distance, the hit kind and
/// weights, the committed primitive and the two kept distances.
fn recorded() -> Shape {
    let walked = walk(ordinal(RECORDED)).unwrap();
    let body = walked.body.as_ref().unwrap();
    assert_eq!((body.decision, body.commit), (60, Commit::When(u32::MAX)));
    assert_eq!(
        body.candidates[..2],
        [(42, Meaning::CandidateDistance), (53, Meaning::HitKind)]
    );
    assert_eq!(
        walked.outputs[..6],
        [
            (22, Meaning::Hit),
            (21, Meaning::Instance),
            (20, Meaning::Distance),
            (12, Meaning::HitKind),
            (13, Meaning::WeightI),
            (14, Meaning::WeightJ),
        ]
    );
    let far = FAR.to_bits();
    let words = [
        vec![
            vop2("v_lshlrev_b32", 54, int(2), candidate_primitive()),
            vop2("v_add_nc_u32", 54, LITERAL, 54),
            CLASSES,
        ],
        mubuf("buffer_load_dword", 55, 54, DESCRIPTOR, int(0), 0).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop2("v_and_b32", 56, LITERAL, 55),
            PASSED,
        ],
        vop3("v_cmp_eq_u32", 40, int(0), vgpr(56)).to_vec(),
        vec![vop1("v_mov_b32", 57, LITERAL), FRONT_FACE],
        vop3("v_cmp_eq_u32", 41, vgpr(57), vgpr(53)).to_vec(),
        vec![vop2("v_and_b32", 58, LITERAL, 55), TWO_SIDED],
        vop3("v_cmp_ne_u32", 42, int(0), vgpr(58)).to_vec(),
        vec![vop2("v_and_b32", 59, LITERAL, 55), UNCOMMITTED],
        vop3("v_cmp_eq_u32", 47, int(0), vgpr(59)).to_vec(),
        vec![
            sop2("s_or_b32", 43, 41, 42),
            sop2("s_and_b32", 44, 40, 43),
            sop2("s_and_b32", 44, 44, 47),
        ],
        vop3_three("v_cndmask_b32", 60, int(0), MINUS_ONE, 44).to_vec(),
        vec![
            sop2("s_or_b32", 45, 41, 44),
            sop1("s_not_b32", 45, 45),
            vop2("v_min_f32", 61, vgpr(51), 42),
        ],
        vop3_three("v_cndmask_b32", 51, vgpr(51), vgpr(61), 45).to_vec(),
        vec![
            sop1("s_not_b32", 46, 40),
            vop2("v_min_f32", 62, vgpr(52), 42),
        ],
        vop3_three("v_cndmask_b32", 52, vgpr(52), vgpr(62), 46).to_vec(),
    ]
    .concat();
    Shape {
        program: PROBES,
        place: RECORDED,
        entries: vec![
            (12, 0x77),
            (13, 0x88),
            (14, 0x99),
            (44, 0),
            (51, far),
            (52, far),
        ],
        body: Some(words),
        results: [22, 20, 12, 13, 14, committed_primitive(), 51, 52],
    }
}

/// The walk keeping the nearest front face in v50 and committing a back
/// face; each lane stores whether it hit, the distance, the front face's
/// distance and the committed primitive.
fn facing() -> Shape {
    let walked = walk(ordinal(FACING)).unwrap();
    let body = walked.body.as_ref().unwrap();
    assert_eq!((body.decision, body.commit), (47, Commit::Unless(0xfe)));
    assert_eq!(
        body.candidates[..2],
        [(43, Meaning::CandidateDistance), (47, Meaning::HitKind)]
    );
    assert_eq!(
        walked.outputs[..2],
        [(19, Meaning::Hit), (14, Meaning::Distance)]
    );
    let words = [
        vec![vop1("v_mov_b32", 57, LITERAL), FRONT_FACE],
        vop3("v_cmp_eq_u32", 40, vgpr(57), vgpr(47)).to_vec(),
        vec![vop2("v_min_f32", 51, vgpr(50), 43)],
        vop3_three("v_cndmask_b32", 50, vgpr(50), vgpr(51), 40).to_vec(),
    ]
    .concat();
    Shape {
        program: PROBES,
        place: FACING,
        entries: vec![(46, 0), (50, FAR.to_bits())],
        body: Some(words),
        results: [19, 14, 50, committed_primitive(), 19, 19, 19, 19],
    }
}

/// The words marking a query step's place: a move of its marker into an
/// SGPR of its own.
fn mark(words: &mut Vec<u32>, which: u32) -> u32 {
    let at = u32::try_from(4 * words.len()).unwrap();
    words.extend([sop1("s_mov_b32", MARKS + which, LITERAL), which]);
    at
}

/// The words of the VGPR moves `pairs`, each a target and its source, as
/// one parallel move: each move goes before any that overwrites its
/// source.
fn moved(words: &mut Vec<u32>, pairs: &[(u32, u32)]) {
    let mut left: Vec<(u32, u32)> = pairs
        .iter()
        .copied()
        .filter(|(target, source)| target != source)
        .collect();
    while !left.is_empty() {
        let free = left
            .iter()
            .position(|&(target, _)| left.iter().all(|&(_, source)| source != target))
            .unwrap_or_else(|| panic!("a cycle of moves: {left:?}"));
        let (target, source) = left.remove(free);
        words.push(vop1("v_mov_b32", target, vgpr(source)));
    }
}

/// The branch offset, in dwords past the branch, from the branch at word
/// `from` to word `to`.
fn branch_to(from: usize, to: usize) -> i16 {
    i16::try_from(i64::try_from(to).unwrap() - i64::try_from(from).unwrap() - 1).unwrap()
}

/// A program of one wave whose lanes each load their ray, walk it around
/// `shape`'s body, or with none in one query, marked where the query steps
/// go, and store their results; and its marks, those of steps it has none
/// of past every word.
pub(super) fn walk_program(shape: &Shape) -> (native::Program, Marks) {
    let walked = walk(shape.ordinal()).unwrap();
    let mut words = descriptor(Around::Plain);
    words.push(vop2("v_lshlrev_b32", BYTE, int(5), 0));
    for half in 0..2 {
        words.extend(mubuf(
            "buffer_load_dwordx4",
            STAGED + 4 * half,
            BYTE,
            DESCRIPTOR,
            int(0),
            16 * half,
        ));
    }
    words.push(sopp("s_waitcnt", 0));
    let staged: Vec<(u32, u32)> = (STAGED..)
        .zip(&walked.ray)
        .map(|(at, &register)| (u32::from(register), at))
        .collect();
    moved(&mut words, &staged);
    for &(register, value) in &shape.entries {
        words.extend([vop1("v_mov_b32", register, LITERAL), value]);
    }
    words.extend([
        sop1("s_mov_b32", TABLE, 6),
        sop1("s_mov_b32", TABLE + 1, int(0)),
    ]);
    let view = u32::try_from(4 * words.len()).unwrap();
    words.extend(smem("s_load_dwordx4", VIEWED, TABLE, 0));
    words.push(sopp("s_waitcnt", 0));
    let entry = mark(&mut words, 0);
    let (head, candidate, commit, exit) = match &shape.body {
        Some(body) => {
            let head_word = words.len();
            let head = mark(&mut words, 1);
            words.push(vopc("v_cmp_ne_u32", int(0), u32::from(SPARE)));
            let leave = words.len();
            words.push(0);
            let candidate = mark(&mut words, 2);
            words.extend(body);
            let commit = mark(&mut words, 3);
            let back = words.len();
            words.push(sopp("s_branch", branch_to(back, head_word)));
            let exit_word = words.len();
            let exit = mark(&mut words, 4);
            words[leave] = sopp("s_cbranch_vccz", branch_to(leave, exit_word));
            (head, candidate, commit, exit)
        }
        None => (u32::MAX, u32::MAX, u32::MAX, u32::MAX),
    };
    let stored: Vec<(u32, u32)> = (STAGED..).zip(shape.results).collect();
    moved(&mut words, &stored);
    words.extend([vop2("v_add_nc_u32", BYTE, LITERAL, BYTE), RESULTS]);
    for half in 0..2 {
        words.extend(mubuf(
            "buffer_store_dwordx4",
            STAGED + 4 * half,
            BYTE,
            DESCRIPTOR,
            int(0),
            16 * half,
        ));
    }
    words.push(sopp("s_endpgm", 0));
    let mut native = table_program(&words, &[], false);
    native.vgprs = VGPRS;
    let marks = Marks {
        view,
        entry,
        head,
        candidate,
        commit,
        exit,
    };
    (native, marks)
}

/// `native`'s program form with its marks made the query steps of
/// `shape`'s walk as `way` lowers it, stepping through its candidates or
/// walking them capped, its mark at E the one query of a walk without a
/// body, and its structure view's load given the listed view's offset.
pub(super) fn walked_form(
    native: &native::Program,
    marks: Marks,
    shape: &Shape,
    way: Way,
) -> Prepared {
    let prepared = prepare(native).unwrap();
    let ordinal = shape.ordinal();
    let listed_view = walk(ordinal).unwrap().view;
    let query = |step| QueryOp {
        step,
        walk: ordinal,
        spare: SPARE,
        fields: SPARE + COMMITTED_FIELDS,
        target: 0,
        stepped: way.stepped(),
        capped: way == Way::Candidates,
    };
    let whole = shape.body.is_none();
    let steps = [
        (marks.entry, if whole { Step::Query } else { Step::Trace }),
        (marks.head, Step::Proceed),
        (marks.candidate, Step::Candidate),
        (marks.commit, Step::Commit),
        (marks.exit, Step::Committed),
    ];
    let form = rebuilt(&prepared.program, |blocks| {
        for op in blocks.iter_mut().flat_map(|block| block.ops.iter_mut()) {
            let at = op.machine.offset;
            if let Some(&(_, step)) = steps.iter().find(|(offset, _)| *offset == at) {
                *op = query(step).op(at, false);
            }
            if at == marks.view {
                op.machine.offset = listed_view;
            }
        }
        if !whole {
            let start = blocks.first().map_or(0, |block| block.offset);
            let first = blocks.first_mut().ok_or("no block")?;
            first.ops.insert(0, query(Step::Init).op(start, false));
        }
        Ok(())
    })
    .unwrap();
    prepare_form(native, form, &BTreeSet::new(), &BTreeSet::new()).unwrap()
}

/// How a test lowers a walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    /// Stepping through its candidates.
    Stepped,
    /// Stepping through its candidates, its body's first-lane reads giving
    /// the first lane's value as elsewhere.
    SteppedFirstLane,
    /// Walking candidates not opaque as the card shows them, with the
    /// switch of candidate walks: with the walk's own flags, counted and
    /// ended at the cap, the loop without a round counter.
    Candidates,
    /// Walking candidates not opaque as the card shows them without the
    /// switch of candidate walks, the opaque switch off: no cap, the
    /// loop's round counter cutting a lane off at the stage's limit.
    Uncapped,
    /// One query taking every triangle as opaque, no program held to skip
    /// the triangles not opaque.
    Opaque,
    /// As the see-through programs skipping: one query, culling the
    /// triangles not opaque where the walk of a program the see-through
    /// switch holds has a body.
    Skipping,
}

impl Way {
    /// Whether the walk steps through its candidates.
    fn stepped(self) -> bool {
        matches!(self, Self::Stepped | Self::SteppedFirstLane)
    }
}

/// The lowering's switches for a walk lowered `way`.
pub(super) fn switches_of(way: Way) -> LowerSwitches {
    LowerSwitches {
        candidates: way == Way::Candidates,
        opaque_rays: way != Way::Uncapped,
        see_through: if way == Way::Opaque {
            SeeThrough::NONE
        } else {
            SeeThrough::default()
        },
        see_through_steps: way != Way::Skipping,
        steps_own_lanes: way != Way::SteppedFirstLane,
        ..LowerSwitches::default()
    }
}

/// `shape`'s program lowered `way`, for a host of `host`, as the
/// validator takes it.
pub(super) fn lowered(shape: &Shape, way: Way, host: HostFacts) -> LowerOutput {
    let (native, marks) = walk_program(shape);
    let prepared = walked_form(&native, marks, shape, way);
    let output = lower_program(&LowerInput {
        native: &native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host,
        switches: switches_of(way),
        modes: LowerModes::default(),
        program: KEY,
    })
    .unwrap();
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    output
}

/// The integer constants `value` of `module` may hold: itself where it is
/// one, else those either side of a select may hold; none where a value it
/// may hold is no constant.
fn leaves(module: &Module, value: Value) -> Vec<i64> {
    if let Some(constant) = module.int_value(value) {
        return vec![constant];
    }
    let Value::Instruction(at) = value else {
        return Vec::new();
    };
    let Op::Select(_, chosen, other) = &module.instructions[at as usize].op else {
        return Vec::new();
    };
    let sides = [*chosen, *other].map(|side| leaves(module, side));
    if sides.iter().any(Vec::is_empty) {
        return Vec::new();
    }
    sides.concat()
}

/// The DXIL operations `shape`'s program lowered `way`, untidied, calls:
/// each by its code, with the integer constants each argument past the code
/// may hold, [`leaves`].
pub(super) fn operations(shape: &Shape, way: Way) -> Vec<(u32, Vec<Vec<i64>>)> {
    operations_with(shape, way, HostFacts::default(), AmdForms::ALL)
}

/// The DXIL operations `shape`'s program lowered `way` for a host of
/// `host`, the AMD forms as `amd` keeps them, untidied, calls, as
/// [`operations`] gives them.
fn operations_with(
    shape: &Shape,
    way: Way,
    host: HostFacts,
    amd: AmdForms,
) -> Vec<(u32, Vec<Vec<i64>>)> {
    let (native, marks) = walk_program(shape);
    let prepared = walked_form(&native, marks, shape, way);
    let input = LowerInput {
        native: &native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host,
        switches: LowerSwitches {
            amd,
            ..switches_of(way)
        },
        modes: LowerModes::default(),
        program: KEY,
    };
    let missing = BTreeMap::new();
    let mut attempt = Attempt::new(&input, &missing, false).unwrap();
    attempt.walk().unwrap();
    let module = &attempt.out.module;
    module
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .filter_map(|&at| {
            let Op::Call(Value::Function(function), arguments) =
                &module.instructions[at as usize].op
            else {
                return None;
            };
            module
                .functions
                .get(*function as usize)
                .filter(|function| function.name.starts_with("dx.op."))?;
            let (&code, rest) = arguments.split_first()?;
            let code = u32::try_from(module.int_value(code)?).ok()?;
            Some((
                code,
                rest.iter().map(|&value| leaves(module, value)).collect(),
            ))
        })
        .collect()
}

/// The ray-query operations that show the card a candidate or take one:
/// the candidate's getters and its commit.
pub(super) const CANDIDATE_OPERATIONS: [Operation; 9] = [
    Operation::RayQueryCandidateTriangleFrontFace,
    Operation::RayQueryCandidateTriangleBarycentrics,
    Operation::RayQueryCandidateTriangleRayT,
    Operation::RayQueryCandidateInstanceIndex,
    Operation::RayQueryCandidateInstanceId,
    Operation::RayQueryCandidateGeometryIndex,
    Operation::RayQueryCandidatePrimitiveIndex,
    Operation::RayQueryCandidateInstanceContribution,
    Operation::RayQueryCommitNonOpaqueTriangleHit,
];

/// Stepped, both walks call no candidate's getter and commit no candidate,
/// and both queries they make, the walk's with the walk's flags and the one
/// looking for a face facing the ray with those culling back faces, and
/// every trace take every triangle as opaque, so no triangle reaches the
/// card as a candidate. They hold three traces: E's with the walk's flags,
/// the head's loop's, whose flags are those, those culling front faces or
/// those culling back faces as its round says, and the looking query's,
/// culling back faces. Lowered as the card walks candidates, they call
/// those getters and the commit.
#[test]
fn stepped_walks_show_the_card_no_candidate() {
    let shown = CANDIDATE_OPERATIONS.map(|operation| operation as u32);
    let opaque = step_flags(0);
    for shape in [recorded(), facing()] {
        let flags = walk(shape.ordinal()).unwrap().flags;
        let stepped = operations(&shape, Way::Stepped);
        assert!(stepped.iter().all(|(code, _)| !shown.contains(code)));
        let argument = |operation: Operation, place: usize| -> Vec<Vec<i64>> {
            stepped
                .iter()
                .filter(|(code, _)| *code == operation as u32)
                .map(|(_, arguments)| arguments[place].clone())
                .collect()
        };
        let made = argument(Operation::AllocateRayQuery, 0);
        let traced = argument(Operation::RayQueryTraceRayInline, 2);
        let [walked, backs, fronts] =
            [step_flags(flags), back_flags(flags), front_flags(flags)].map(i64::from);
        assert_eq!(
            made,
            [vec![walked], vec![fronts]],
            "the walk's query and the one looking for a face"
        );
        assert_eq!(
            traced,
            [vec![walked], vec![fronts, backs, walked], vec![fronts]],
            "{traced:x?}"
        );
        for taken in made.iter().chain(&traced).flatten() {
            let taken = u32::try_from(*taken).unwrap();
            assert_eq!(taken & OPACITY, opaque, "{taken:#x}");
        }
        let walked = operations(&shape, Way::Candidates);
        for operation in [
            Operation::RayQueryCandidateTriangleRayT,
            Operation::RayQueryCommitNonOpaqueTriangleHit,
        ] {
            assert!(walked.iter().any(|(code, _)| *code == operation as u32));
        }
    }
}

/// A lane's ray: its extent, origin and direction.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ray {
    /// The extent.
    pub(super) extent: f32,
    /// The origin.
    pub(super) origin: [f32; 3],
    /// The direction.
    pub(super) direction: [f32; 3],
}

/// Triangles, each with its class, and a ray a lane; and which triangles
/// are not opaque, none where it is empty.
#[derive(Clone)]
pub(super) struct Scene {
    /// The triangles, three corners each.
    pub(super) triangles: Vec<[f32; 9]>,
    /// Each triangle's class.
    pub(super) classes: Vec<u32>,
    /// Each lane's ray.
    pub(super) rays: Vec<Ray>,
    /// Whether each triangle is not opaque; empty where every one is.
    pub(super) see_through: Vec<bool>,
}

/// The most triangles of a scene with triangles not opaque in each of its
/// two geometries, whose classes start [`GEOMETRY_CLASSES`] apart.
pub(super) const GEOMETRY_CLASSES: usize = 32;

impl Scene {
    /// Its triangles by geometry: the opaque ones, then those not opaque
    /// where there are any, each set in the scene's order, with each
    /// triangle's class.
    fn geometries(&self) -> Vec<(Vec<[f32; 9]>, Vec<u32>, bool)> {
        if self.see_through.is_empty() {
            return vec![(self.triangles.clone(), self.classes.clone(), true)];
        }
        [true, false]
            .into_iter()
            .map(|opaque| {
                let kept = self
                    .see_through
                    .iter()
                    .enumerate()
                    .filter(|&(_, &through)| through != opaque)
                    .map(|(at, _)| at);
                let (triangles, classes) = kept
                    .map(|at| (self.triangles[at], self.classes[at]))
                    .unzip();
                (triangles, classes, opaque)
            })
            .collect()
    }
}

/// The buffer a run of `scene` starts from: the rays, the classes, and
/// room for the results.
pub(super) fn start_of(scene: &Scene) -> Vec<u32> {
    let mut start = vec![0; usize::try_from(RESULTS / 4).unwrap() + RESULT_DWORDS * LANES as usize];
    for (lane, ray) in scene.rays.iter().enumerate() {
        let floats = [ray.extent]
            .into_iter()
            .chain(ray.origin)
            .chain(ray.direction);
        for (at, value) in (lane * 8..).zip(floats) {
            start[at] = value.to_bits();
        }
    }
    let classes = usize::try_from(CLASSES / 4).unwrap();
    for (geometry, (_, held, _)) in scene.geometries().iter().enumerate() {
        let first = classes + geometry * GEOMETRY_CLASSES;
        for (at, &class) in (first..).zip(held) {
            start[at] = class;
        }
    }
    start
}

/// The results each lane stores, from a run's buffer `after`.
pub(super) fn results_of(after: &[u32]) -> Vec<[u32; RESULT_DWORDS]> {
    let first = usize::try_from(RESULTS / 4).unwrap();
    after[first..].as_chunks::<RESULT_DWORDS>().0.to_vec()
}

/// The card, where there is one. WARP's ray queries are left out: a query
/// of WARP's from the next float past a triangle it reported can find that
/// triangle again, and further past it than any step a walk could take
/// without stepping over others, so its stepped walks reach their cap.
pub(super) fn cards() -> Vec<Gpu> {
    Gpu::new().into_iter().collect()
}

/// The ray tracing tier of inline ray queries, D3D12's 1.1.
const RAY_QUERIES: i32 = 11;

/// Whether `gpu` walks inline ray queries, so builds structures.
pub(super) fn walks_rays(gpu: &Gpu) -> bool {
    device_capabilities(gpu.device()).raytracing_tier >= RAY_QUERIES
}

/// The structures of `scene` on `gpu`, a geometry for its opaque
/// triangles and one for the others where there are any; none where the
/// card walks no ray queries. A card that walks them and refuses the
/// structures fails the test.
pub(super) fn top_level(gpu: &mut Gpu, scene: &Scene) -> Option<TopLevel> {
    let geometries = scene.geometries();
    let sets: Vec<(&[[f32; 9]], bool)> = geometries
        .iter()
        .map(|(triangles, _, opaque)| (triangles.as_slice(), *opaque))
        .collect();
    let built = TopLevel::of_geometries(gpu, &sets);
    assert!(
        built.is_ok() || !walks_rays(gpu),
        "a card walking ray queries refused the structures: {:?}",
        built.as_ref().err()
    );
    built.ok()
}

/// What each lane of `shape`'s walk lowered each of `ways` stores over
/// `scene`, on every card that builds structures, a list of the ways'
/// results a card.
pub(super) fn walked(
    shape: &Shape,
    ways: &[Way],
    scene: &Scene,
) -> Vec<Vec<Vec<[u32; RESULT_DWORDS]>>> {
    walked_on(cards(), shape, ways, scene)
}

/// As [`walked`], on each of `gpus` that builds structures.
pub(super) fn walked_on(
    gpus: impl IntoIterator<Item = Gpu>,
    shape: &Shape,
    ways: &[Way],
    scene: &Scene,
) -> Vec<Vec<Vec<[u32; RESULT_DWORDS]>>> {
    let outputs: Vec<LowerOutput> = ways
        .iter()
        .map(|&way| lowered(shape, way, HostFacts::default()))
        .collect();
    let start = start_of(scene);
    let mut runs = Vec::new();
    for mut gpu in gpus {
        let Some(top) = top_level(&mut gpu, scene) else {
            continue;
        };
        runs.push(
            outputs
                .iter()
                .map(|output| {
                    results_of(&traced_ran(&mut gpu, output, (&start, &top), (&[], None)).0)
                })
                .collect(),
        );
    }
    runs
}

/// A square across x and y from -2 to 2 at depth `z`, facing a ray along
/// +z where `front`, as two triangles of class `class`.
fn square(z: f32, front: bool, class: u32) -> ([[f32; 9]; 2], [u32; 2]) {
    let corner = |x: f32, y: f32| [x, y, z];
    let triangle = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| {
        let [b, c] = if front { [b, c] } else { [c, b] };
        let mut out = [0.0; 9];
        out[..3].copy_from_slice(&a);
        out[3..6].copy_from_slice(&b);
        out[6..].copy_from_slice(&c);
        out
    };
    (
        [
            triangle(corner(-2.0, -2.0), corner(-2.0, 2.0), corner(2.0, -2.0)),
            triangle(corner(2.0, 2.0), corner(2.0, -2.0), corner(-2.0, 2.0)),
        ],
        [class; 2],
    )
}

/// A scene of squares, each at its depth, facing and class, and rays
/// along about +z from z = 0, reaching 100, each crossing every square
/// within it and on one side of its diagonal.
pub(super) fn squares(layers: &[(f32, bool, u32)]) -> Scene {
    let mut triangles = Vec::new();
    let mut classes = Vec::new();
    for &(z, front, class) in layers {
        let (two, both) = square(z, front, class);
        triangles.extend(two);
        classes.extend(both);
    }
    let rays = (0..LANES)
        .map(|lane| {
            let step = f32::from(u16::try_from(lane).unwrap());
            Ray {
                extent: 100.0,
                origin: [0.1 + 0.025 * step, 0.9 - 0.02 * step, 0.0],
                direction: [0.001 * step, 0.002, 1.0],
            }
        })
        .collect();
    Scene {
        triangles,
        classes,
        rays,
        see_through: Vec::new(),
    }
}

/// The distance along `ray` to the plane z = `z`.
pub(super) fn depth_of(ray: &Ray, z: f32) -> f32 {
    (z - ray.origin[2]) / ray.direction[2]
}

/// Whether the float bits `got` are within a part in 10^5 of `wanted`.
pub(super) fn near(got: u32, wanted: f32) -> bool {
    (f32::from_bits(got) - wanted).abs() <= wanted.abs() * 1e-5
}

/// Inside a closed box of single-sided faces, each facing out, every face
/// a ray meets faces away and is of no class that commits from behind:
/// stepped and as the card walks candidates no face commits, the distance
/// stays the extent and the nearest face facing away is kept, at the box's
/// side the ray leaves by; one opaque query commits that face instead.
#[test]
fn a_probe_inside_a_box_commits_no_face() {
    let corners: [[f32; 3]; 8] = std::array::from_fn(|at| {
        let side = |bit: usize| if at >> bit & 1 == 1 { 3.0 } else { -3.0 };
        [side(0), side(1), side(2)]
    });
    let faces = [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ];
    let mut triangles = Vec::new();
    for face in faces {
        for [a, b, c] in [[face[0], face[1], face[2]], [face[0], face[2], face[3]]] {
            let mut triangle = [0.0; 9];
            for (at, corner) in [a, b, c].into_iter().enumerate() {
                triangle[3 * at..3 * at + 3].copy_from_slice(&corners[corner]);
            }
            triangles.push(triangle);
        }
    }
    let mut random = Random(0xB0C5_1DE0_2026_1211);
    let rays: Vec<Ray> = (0..LANES)
        .map(|_| {
            let toward = [0; 3].map(|_| random.between(-1.0, 1.0));
            let length = toward.iter().map(|side| side * side).sum::<f32>().sqrt();
            Ray {
                extent: 100.0,
                origin: [0; 3].map(|_| random.between(-1.0, 1.0)),
                direction: toward.map(|side| side / length),
            }
        })
        .collect();
    let scene = Scene {
        classes: vec![0; triangles.len()],
        triangles,
        rays,
        see_through: Vec::new(),
    };
    let ways = [Way::Stepped, Way::Candidates, Way::Opaque];
    for run in walked(&recorded(), &ways, &scene) {
        for (lane, ray) in scene.rays.iter().enumerate() {
            let leaves = (0..3)
                .map(|axis| {
                    let wall = 3.0_f32.copysign(ray.direction[axis]);
                    (wall - ray.origin[axis]) / ray.direction[axis]
                })
                .fold(f32::INFINITY, f32::min);
            for (way, got) in run[..2].iter().enumerate() {
                let got = got[lane];
                assert_eq!(
                    got[0], 0,
                    "lane {lane}, way {way}: no face commits: {got:x?}"
                );
                assert_eq!(got[1], 100.0_f32.to_bits(), "lane {lane}");
                assert_eq!(got[2], 0x77, "lane {lane}: the hit kind as at E");
                assert!(
                    near(got[6], leaves),
                    "lane {lane}: {} {leaves}",
                    f32::from_bits(got[6])
                );
                assert_eq!(got[7], FAR.to_bits(), "lane {lane}");
            }
            let opaque = run[2][lane];
            assert_eq!(
                opaque[0], 1,
                "lane {lane}: the opaque query commits the face"
            );
            assert!(near(opaque[1], leaves), "lane {lane}");
            assert_eq!(opaque[2], BACK_FACE, "lane {lane}");
        }
    }
}

/// Before a wall facing the rays, a square of a class the body passes
/// over: stepped and as the card walks candidates, the wall commits and
/// the square's distance is kept; one opaque query commits the square.
#[test]
fn a_class_passed_over_lets_the_wall_commit() {
    let scene = squares(&[(1.0, true, PASSED_CLASS), (2.0, true, 0)]);
    let ways = [Way::Stepped, Way::Candidates, Way::Opaque];
    for run in walked(&recorded(), &ways, &scene) {
        for (lane, ray) in scene.rays.iter().enumerate() {
            for got in &run[..2] {
                let got = got[lane];
                assert_eq!([got[0], got[2]], [1, FRONT_FACE], "lane {lane}");
                assert!(near(got[1], depth_of(ray, 2.0)), "lane {lane}");
                assert!(
                    (2..4).contains(&got[5]),
                    "lane {lane}: the wall's primitive"
                );
                assert!(near(got[7], depth_of(ray, 1.0)), "lane {lane}");
                assert_eq!(got[6], FAR.to_bits(), "lane {lane}");
            }
            let opaque = run[2][lane];
            assert_eq!(opaque[0], 1, "lane {lane}");
            assert!(near(opaque[1], depth_of(ray, 1.0)), "lane {lane}");
            assert!(opaque[5] < 2, "lane {lane}: the square's primitive");
        }
    }
}

/// Behind a single-sided face facing away, a two-sided face facing away:
/// stepped and as the card walks candidates, the two-sided face commits
/// as a back face and the single-sided one's distance is kept.
#[test]
fn a_two_sided_back_face_commits() {
    let scene = squares(&[(0.5, false, 0), (1.0, false, TWO_SIDED)]);
    for run in walked(&recorded(), &[Way::Stepped, Way::Candidates], &scene) {
        for (lane, ray) in scene.rays.iter().enumerate() {
            for got in &run {
                let got = got[lane];
                assert_eq!([got[0], got[2]], [1, BACK_FACE], "lane {lane}");
                assert!(near(got[1], depth_of(ray, 1.0)), "lane {lane}");
                assert!((2..4).contains(&got[5]), "lane {lane}");
                assert!(near(got[6], depth_of(ray, 0.5)), "lane {lane}");
            }
        }
    }
}

/// The walk keeping the nearest front face: with a front face at 1 and a
/// back face at 2 it commits the back face, the front face's distance
/// kept; with front faces alone it misses, the nearest front face's
/// distance kept; stepped as the card walks candidates.
#[test]
fn a_facing_walk_commits_the_back_face_behind() {
    let ways = [Way::Stepped, Way::Candidates];
    let behind = squares(&[(1.0, true, 0), (2.0, false, 0)]);
    for run in walked(&facing(), &ways, &behind) {
        for (lane, ray) in behind.rays.iter().enumerate() {
            for got in &run {
                let got = got[lane];
                assert_eq!(got[0], 1, "lane {lane}");
                assert!(near(got[1], depth_of(ray, 2.0)), "lane {lane}");
                assert!(near(got[2], depth_of(ray, 1.0)), "lane {lane}");
            }
        }
    }
    let fronts = squares(&[(3.0, true, 0), (1.0, true, 0)]);
    for run in walked(&facing(), &ways, &fronts) {
        for (lane, ray) in fronts.rays.iter().enumerate() {
            for got in &run {
                let got = got[lane];
                assert_eq!([got[0], got[1]], [0, 100.0_f32.to_bits()], "lane {lane}");
                assert!(near(got[2], depth_of(ray, 1.0)), "lane {lane}");
            }
        }
    }
}

/// The primitives of the copy facing the rays and of the one facing away
/// of the sheet [`sheet`] makes, the copy facing the rays first among the
/// triangles where `front_first`.
fn copies(front_first: bool) -> (Range<u32>, Range<u32>) {
    if front_first {
        (0..2, 2..4)
    } else {
        (2..4, 0..2)
    }
}

/// Where the tests put a sheet of two copies: at depth 1 along
/// [`squares`]' rays, which meet it at a distance a float holds, and at
/// depth 1.37 along rays of odd directions from odd points, whose
/// distances round.
pub(super) const SHEETS: [(f32, bool); 2] = [(1.0, false), (1.37, true)];

/// A square across the rays at the depth `placed` gives as two copies of
/// the same corners facing apart, the one facing the rays of class `front`
/// and the other of class `back`, the copy facing the rays first among the
/// triangles where `front_first`, and a wall facing the rays one further:
/// each ray meets both copies at one distance. Where `placed` says so, each
/// lane's ray starts at an odd point of z = 0 and takes an odd direction.
pub(super) fn sheet((front, back): (u32, u32), front_first: bool, placed: (f32, bool)) -> Scene {
    let (depth, odd) = placed;
    let (facing, away) = ((depth, true, front), (depth, false, back));
    let [first, second] = if front_first {
        [facing, away]
    } else {
        [away, facing]
    };
    let mut scene = squares(&[first, second, (depth + 1.0, true, 0)]);
    if odd {
        let mut random = Random(0x5EED_0000_0001_0137);
        for ray in &mut scene.rays {
            let toward = [
                random.between(-0.15, 0.15),
                random.between(-0.15, 0.15),
                random.between(0.6, 1.0),
            ];
            let length = toward.iter().map(|side| side * side).sum::<f32>().sqrt();
            ray.direction = toward.map(|side| side / length);
            ray.origin = [random.between(-0.5, 0.5), random.between(-0.5, 0.5), 0.0];
        }
    }
    scene
}

/// Two copies of a square at one distance facing apart, before a wall, in
/// either order among the triangles and at a distance a float holds or one
/// that rounds: stepped, the copy facing the rays is shown first and the
/// one facing away after it, whichever the card reports at that distance.
/// A sheet whose front commits and whose back is single-sided stops every
/// ray at its front, its back never shown; one whose front is of a class
/// passed over commits its two-sided back, the front's distance kept; the
/// walk keeping front faces commits the back copy at the front copy's
/// distance, so no ray reads as inside. The walk of candidates agrees
/// wherever the order of candidates cannot change what the walk leaves,
/// and in every dword in the lanes where the card showed it the front copy
/// first, as its kept distances tell; the card at hand does in the lanes
/// of the sheets whose front copy comes first among the triangles.
#[test]
fn two_copies_at_one_distance_show_the_front_first() {
    let ways = [Way::Stepped, Way::Candidates];
    let far = FAR.to_bits();
    let (mut ran, mut alike) = (0, 0);
    for front_first in [true, false] {
        let (fronts, backs) = copies(front_first);
        for placed in SHEETS {
            let plain = sheet((0, 0), front_first, placed);
            for run in walked(&recorded(), &ways, &plain) {
                ran += 1;
                for (lane, ray) in plain.rays.iter().enumerate() {
                    let (ours, theirs) = (&run[0][lane], &run[1][lane]);
                    assert_eq!(
                        [ours[0], ours[2]],
                        [1, FRONT_FACE],
                        "lane {lane}: {ours:x?}"
                    );
                    assert!(near(ours[1], depth_of(ray, placed.0)), "lane {lane}");
                    assert!(fronts.contains(&ours[5]), "lane {lane}: the front copy");
                    assert_eq!([ours[6], ours[7]], [far; 2], "lane {lane}");
                    assert!(
                        records_agree(ours, theirs),
                        "lane {lane}: {ours:x?} {theirs:x?}"
                    );
                    if theirs[6] == far {
                        assert_eq!(ours, theirs, "lane {lane}");
                        alike += 1;
                    }
                }
            }
            let passed = sheet((PASSED_CLASS, TWO_SIDED), front_first, placed);
            for run in walked(&recorded(), &ways, &passed) {
                for (lane, ray) in passed.rays.iter().enumerate() {
                    let (ours, theirs) = (&run[0][lane], &run[1][lane]);
                    assert_eq!([ours[0], ours[2]], [1, BACK_FACE], "lane {lane}: {ours:x?}");
                    assert!(near(ours[1], depth_of(ray, placed.0)), "lane {lane}");
                    assert!(backs.contains(&ours[5]), "lane {lane}: the back copy");
                    assert_eq!(ours[6], far, "lane {lane}");
                    assert_eq!(ours[7], ours[1], "lane {lane}: the front passed over");
                    assert!(
                        records_agree(ours, theirs),
                        "lane {lane}: {ours:x?} {theirs:x?}"
                    );
                    if theirs[7] == theirs[1] {
                        assert_eq!(ours, theirs, "lane {lane}");
                        alike += 1;
                    }
                }
            }
            for run in walked(&facing(), &ways, &passed) {
                for (lane, ray) in passed.rays.iter().enumerate() {
                    let (ours, theirs) = (&run[0][lane], &run[1][lane]);
                    assert_eq!(ours[0], 1, "lane {lane}: {ours:x?}");
                    assert!(near(ours[1], depth_of(ray, placed.0)), "lane {lane}");
                    assert_eq!(ours[2], ours[1], "lane {lane}: the front's distance kept");
                    assert!(backs.contains(&ours[3]), "lane {lane}: the back copy");
                    assert!(
                        facings_agree(ours, theirs),
                        "lane {lane}: {ours:x?} {theirs:x?}"
                    );
                    if theirs[2] == theirs[1] {
                        assert_eq!(ours, theirs, "lane {lane}");
                        alike += 1;
                    }
                }
            }
        }
    }
    assert!(ran == 0 || alike > 0, "no lane compared in every dword");
}

/// The dwords of the events' raw view on the heap of the capped run.
pub(super) fn events_view() -> Vec<u32> {
    vec![0; usize::try_from(EVENTS * EVENT_BYTES / 4).unwrap()]
}

/// The host's null slot in the capped run.
pub(super) const NULL: u32 = 47;

/// Twenty squares of a class passed over before a wall: stepped, the walk
/// shows its body the cap's candidates, passes over each, and takes the
/// nearest triangle whatever it is, as one opaque query does: the first
/// square, its distance kept as the nearest passed over; every lane is
/// counted where the program reports its events. The walk of candidates
/// reaches the wall.
#[test]
fn the_cap_takes_the_nearest_triangle() {
    let mut layers: Vec<(f32, bool, u32)> = (1..=20_u8)
        .map(|layer| (f32::from(layer), true, PASSED_CLASS))
        .collect();
    layers.push((21.0, true, 0));
    let scene = squares(&layers);
    let host = HostFacts {
        null_slot: NULL,
        events: true,
        ..HostFacts::default()
    };
    let stepped = lowered(&recorded(), Way::Stepped, host);
    let candidates = lowered(&recorded(), Way::Candidates, HostFacts::default());
    let start = start_of(&scene);
    let strides = vec![0; 64];
    let view = events_view();
    for mut gpu in cards() {
        let Some(top) = top_level(&mut gpu, &scene) else {
            continue;
        };
        let views = [HeapView {
            slot: events_slot(NULL),
            writable: true,
            held: Held::Buffer(BufferView::Raw, &view),
        }];
        let (after, held) =
            traced_ran(&mut gpu, &stepped, (&start, &top), (&views, Some(&strides)));
        let walked_far =
            results_of(&traced_ran(&mut gpu, &candidates, (&start, &top), (&[], None)).0);
        for (lane, (got, far)) in results_of(&after).iter().zip(&walked_far).enumerate() {
            let ray = &scene.rays[lane];
            assert_eq!([got[0], got[2]], [1, FRONT_FACE], "lane {lane}");
            assert!(near(got[1], depth_of(ray, 1.0)), "lane {lane}");
            assert!(got[5] < 2, "lane {lane}: the first square's primitive");
            assert!(near(got[7], depth_of(ray, 1.0)), "lane {lane}");
            assert!(
                near(far[1], depth_of(ray, 21.0)),
                "lane {lane}: the candidates reach the wall"
            );
        }
        let place = usize::try_from(KEY % u64::from(EVENTS) * u64::from(EVENT_BYTES / 4)).unwrap();
        let capped = held[0][place + usize::try_from(STEPS_CAPPED / 4).unwrap()];
        assert_eq!(capped, LANES, "every lane capped once");
    }
}

const _: () = assert!(STEP_CAP < 20);

/// Whether two lanes' kept distance `ours` and `theirs` agree past what
/// the order of candidates decides: equal where below the committed
/// distance `committed`, or where nothing committed; else both at or past
/// it.
pub(super) fn kept_alike(ours: u32, theirs: u32, committed: Option<f32>) -> bool {
    match committed {
        Some(distance) if f32::from_bits(ours) >= distance => f32::from_bits(theirs) >= distance,
        _ => ours == theirs,
    }
}

/// Whether two lanes of the walk reading each candidate's class, `ours`
/// and `theirs`, agree past what the order of candidates decides: in
/// whether they hit, the distance, the hit kind, the weights and the
/// committed primitive, and in the two kept distances as [`kept_alike`]
/// says.
fn records_agree(ours: &[u32; RESULT_DWORDS], theirs: &[u32; RESULT_DWORDS]) -> bool {
    let committed = (ours[0] == 1).then(|| f32::from_bits(ours[1]));
    ours[..6] == theirs[..6]
        && [6, 7]
            .into_iter()
            .all(|kept| kept_alike(ours[kept], theirs[kept], committed))
}

/// Whether two lanes of the walk keeping front faces, `ours` and
/// `theirs`, agree past what the order of candidates decides: in whether
/// they hit, the distance and the committed primitive, and in the front
/// face's distance as [`kept_alike`] says.
fn facings_agree(ours: &[u32; RESULT_DWORDS], theirs: &[u32; RESULT_DWORDS]) -> bool {
    let committed = (ours[0] == 1).then(|| f32::from_bits(ours[1]));
    ours[..2] == theirs[..2] && ours[3] == theirs[3] && kept_alike(ours[2], theirs[2], committed)
}

/// The random scenes the stepped walks are compared over.
const SCENES: u32 = 16;

/// Twenty-four random triangles of random classes and facing before
/// random rays: the stepped walk and the walk of candidates agree lane
/// for lane in whether they hit, the distance, the hit kind, the weights
/// and the committed primitive, and in the distances the bodies keep
/// wherever the order of candidates cannot change them; the walk keeping
/// front faces likewise.
#[test]
fn stepped_walks_match_the_walk_of_candidates() {
    let mut random = Random(0x57E9_9ED0_2026_1211);
    let classes = [0, 0, 0, PASSED_CLASS, 0x1000, TWO_SIDED, UNCOMMITTED];
    let mut compared = 0;
    for _ in 0..SCENES {
        let triangles: Vec<[f32; 9]> = (0..24)
            .map(|_| {
                let middle = [
                    random.between(-1.5, 1.5),
                    random.between(-1.5, 1.5),
                    random.between(1.0, 12.0),
                ];
                std::array::from_fn(|at| middle[at % 3] + random.between(-1.5, 1.5))
            })
            .collect();
        let scene = Scene {
            classes: (0..24)
                .map(|_| classes[usize::try_from(random.below(7_u32)).unwrap()])
                .collect(),
            rays: (0..LANES)
                .map(|_| Ray {
                    extent: random.between(5.0, 14.0),
                    origin: [random.between(-1.0, 1.0), random.between(-1.0, 1.0), 0.0],
                    direction: [random.between(-0.3, 0.3), random.between(-0.3, 0.3), 1.0],
                })
                .collect(),
            triangles,
            see_through: Vec::new(),
        };
        let ways = [Way::Stepped, Way::Candidates];
        for run in walked(&recorded(), &ways, &scene) {
            for (lane, (ours, theirs)) in run[0].iter().zip(&run[1]).enumerate() {
                assert!(
                    records_agree(ours, theirs),
                    "lane {lane}: {ours:x?} {theirs:x?}"
                );
                compared += 1;
            }
        }
        for run in walked(&facing(), &ways, &scene) {
            for (lane, (ours, theirs)) in run[0].iter().zip(&run[1]).enumerate() {
                assert!(
                    facings_agree(ours, theirs),
                    "lane {lane}: {ours:x?} {theirs:x?}"
                );
            }
        }
    }
    assert_eq!(compared, walking_cards() * SCENES * LANES);
}

/// How many cards walk ray queries, each of which a comparison over random
/// scenes runs on.
pub(super) fn walking_cards() -> u32 {
    let walking = cards().iter().filter(|gpu| walks_rays(gpu)).count();
    u32::try_from(walking).unwrap()
}

/// The card's time of the stepped walk beside one opaque query a ray, over
/// 4,096 groups of a wave: in a room whose walls face in, where the first
/// face commits; behind eight layers of a class passed over before a wall,
/// where the walk steps nine times, looking behind each layer for a face
/// facing away; and for the walk keeping front faces, a box's front and
/// back, two steps, the front looked behind and the back looked at for a
/// face facing the rays. Run by hand with `--ignored`.
#[test]
#[ignore = "a measurement, printed: run with --ignored --nocapture"]
#[expect(
    clippy::print_stdout,
    reason = "the card time of each way is the test's record"
)]
fn stepped_walks_timed() {
    let room = squares(&[(4.0, true, 0), (6.0, true, 0)]);
    let mut layers: Vec<(f32, bool, u32)> = (1..=8_u8)
        .map(|layer| (f32::from(layer), true, PASSED_CLASS))
        .collect();
    layers.push((9.0, true, 0));
    let layered = squares(&layers);
    let closed = squares(&[(4.0, true, 0), (6.0, false, 0)]);
    let ways = [Way::Stepped, Way::Opaque];
    let shapes = [recorded(), facing()];
    let outputs = shapes
        .each_ref()
        .map(|shape| ways.map(|way| lowered(shape, way, HostFacts::default())));
    let Some(mut gpu) = cards().into_iter().next() else {
        return;
    };
    let scenes = [
        ("room", &room, 0),
        ("eight layers", &layered, 0),
        ("a box's front and back, keeping front faces", &closed, 1),
    ];
    for (name, scene, shape) in scenes {
        let Some(top) = top_level(&mut gpu, scene) else {
            return;
        };
        let start = start_of(scene);
        for (way, output) in ways.iter().zip(&outputs[shape]) {
            let times = traced_timed(&mut gpu, output, (&start, &top), (4096, 9));
            println!(
                "{name}, {way:?}: median {:.3} ms, least {:.3} ms",
                times[times.len() / 2].as_secs_f64() * 1000.0,
                times[0].as_secs_f64() * 1000.0
            );
        }
    }
}

/// The constant flags each query `shape`'s program lowered `way` for a
/// host of `host`, its AMD forms as `amd` keeps them, makes, in order.
fn query_flags_of(shape: &Shape, way: Way, host: HostFacts, amd: AmdForms) -> Vec<i64> {
    operations_with(shape, way, host, amd)
        .into_iter()
        .filter(|(code, _)| *code == Operation::AllocateRayQuery as u32)
        .map(
            |(_, arguments)| match arguments.first().map(Vec::as_slice) {
                Some(&[flags]) => flags,
                _ => panic!("a query made with flags that are no constant"),
            },
        )
        .collect()
}

/// On an AMD card every query skips procedural primitives, which the
/// host's structures never hold, its other flags those the walk gives;
/// with `RAVANA_AMD_TRIANGLE_QUERIES=0`, and on any other card, each keeps
/// the walk's flags as they are.
#[test]
fn amd_queries_skip_procedural_primitives() {
    let amd = HostFacts {
        amd: true,
        ..HostFacts::default()
    };
    let without = AmdForms::ALL.without(AmdForms::TRIANGLE_QUERIES);
    for shape in [recorded(), facing()] {
        for way in [Way::Stepped, Way::Candidates, Way::Opaque] {
            let plain = query_flags_of(&shape, way, HostFacts::default(), AmdForms::ALL);
            let skipping = query_flags_of(&shape, way, amd, AmdForms::ALL);
            let kept = query_flags_of(&shape, way, amd, without);
            assert!(!plain.is_empty(), "{way:?}");
            assert_eq!(
                skipping,
                plain.iter().map(|flags| flags | 0x200).collect::<Vec<_>>(),
                "{way:?}"
            );
            assert_eq!(kept, plain, "{way:?}");
        }
    }
}

/// A ray's start below 0, -0 and minus infinity among them, is +0; a NaN
/// start, of either sign, stays the same NaN, so the ray stays invalid; any
/// other start is itself.
#[test]
fn negative_ray_starts_are_zero() {
    let shape = recorded();
    let (native, marks) = walk_program(&shape);
    let prepared = walked_form(&native, marks, &shape, Way::Stepped);
    let input = LowerInput {
        native: &native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: HostFacts {
            amd: true,
            ..HostFacts::default()
        },
        switches: switches_of(Way::Stepped),
        modes: LowerModes::default(),
        program: KEY,
    };
    let missing = BTreeMap::new();
    let mut attempt = Attempt::new(&input, &missing, false).unwrap();
    let nan = 0x7FC0_0000_u32;
    for (given, started) in [
        ((-1.0_f32).to_bits(), 0),
        ((-0.0_f32).to_bits(), 0),
        (f32::NEG_INFINITY.to_bits(), 0),
        (0, 0),
        (2.5_f32.to_bits(), 2.5_f32.to_bits()),
        (f32::INFINITY.to_bits(), f32::INFINITY.to_bits()),
        (nan, nan),
        (nan | 1 << 31, nan | 1 << 31),
    ] {
        let value = attempt.out.module.f32(given);
        let made = attempt.started(value);
        let int = attempt.out.types.int;
        let entry = attempt.out.entry;
        let bits = attempt.out.module.cast(entry, Cast::Bitcast, made, int);
        let bits = attempt.out.module.int_value(bits).unwrap();
        assert_eq!(
            u32::try_from(bits & 0xFFFF_FFFF).unwrap(),
            started,
            "{given:#x}"
        );
    }
}
