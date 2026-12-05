//! Minimum waterfalls in mesh programs, spec 11 3.14.8, on WARP and the
//! card against a console wave of 64 lanes run the same way: each lane
//! walks its own keys, the two halves of a console wave holding different
//! ones, some lanes none and some stuck at a key of all ones. Each round's
//! minimum taken per host wave gives every thread its console lane's sum,
//! also where the work is done in the section's working under the match,
//! the working is written over after the waterfall and read only in the
//! lanes that wrote it, or the rounds end as the console's compiler lays
//! them out with lanes leaving under the match. A waterfall that counts its
//! rounds, keeps its minimum, branches on a scalar made from it or on what
//! other lanes of a round hold, lets its working, a scalar or a mask of one
//! round reach a lane that reads it, reads other lanes there, sends a
//! message or loads into the data share each round, lets its lanes wait,
//! take part or stop otherwise than by their own keys and state, or is
//! left otherwise than once no lane waits or the minimum is all ones, or
//! for two blocks, is refused.

use super::card::DESCRIPTOR;
use super::exchange_tests::{
    EXEC_LOW, LANE, MINUS_ONE, PLACE, READ, STORED, VCC_LOW, framed, mesh_program, mesh_signatures,
    stores_as,
};
use super::minima::waterfall_minimum;
use super::pixels::{lowered_stage, validated_stage};
use super::section::section_end_in;
use super::sections_tests::{ACROSS, WORK, reduction, rows};
use crate::encode::{
    DPP, SDWA, find, int, mubuf, sdwa, sop1, sop2, sopc, sopk, sopp, vgpr, vop1, vop2, vop3_three,
    vopc,
};
use crate::prepare::prepare;

/// The VGPR holding a waterfall lane's first key.
const FIRST_KEY: u32 = 9;

/// The VGPR holding the place of a waterfall lane's next key.
const NEXT: u32 = 13;

/// The VGPR a waterfall lane's work adds up in.
const SUM: u32 = 14;

/// The VGPR holding how many keys a waterfall lane walks.
const KEYS: u32 = 15;

/// The VGPR a lane's facts are worked out in before the waterfall.
const SCRATCH: u32 = 18;

/// The VGPR holding a waterfall lane's key this round.
const KEY: u32 = 19;

/// The VGPR holding the place of the key of all ones a lane meets, one
/// past its keys where it meets none.
const STUCK: u32 = 20;

/// The VGPR a breaking waterfall copies a value of a round into.
const COPIED: u32 = 21;

/// The VGPR a breaking waterfall keeps the largest such copy in.
const LARGEST: u32 = 22;

/// The SGPR pair a waterfall round keeps `EXEC` in while it takes the
/// lanes whose key is the minimum; after the waterfall, `EXEC` before a
/// narrowing.
const ROUND: u32 = 26;

/// The SGPR pair holding the waterfall lanes still waiting.
const WAITING: u32 = 28;

/// The SGPR counting the rounds of a loop after the waterfall.
const TAIL: u32 = 33;

/// The SGPR a waterfall round's minimum is read into.
const MINIMUM: u32 = 34;

/// The SGPR a waterfall round's work makes its scalar in.
const SCALAR: u32 = 35;

/// The SGPR pair holding `EXEC` before the waterfall.
const BEFORE: u32 = 36;

/// The SGPR the mesh program's frame puts its console wave's index in
/// before the waterfall.
const WAVE: u32 = 20;

/// The SGPR pair a round's end keeps its lanes in, the waiting set's among
/// the round's.
const KEPT: u32 = 44;

/// The SGPR pair a breaking waterfall copies the match's `EXEC` into.
const MATCHED: u32 = 38;

/// The SGPR a breaking waterfall sets on a branch before the match.
const SET: u32 = 40;

/// The SGPR code of `EXEC`'s high dword.
const EXEC_HIGH: u32 = 127;

/// The console lanes below which a narrowing after the waterfall keeps
/// lanes.
const NARROWED: u32 = 40;

/// The console lanes below which a narrowing a breaking waterfall reads
/// past keeps lanes: those of the lower half.
const HALF: u32 = 32;

/// The DPP control reading each lane's mirror in its row of 16.
const ROW_MIRROR: u32 = 0x140;

/// The sub-dword selection of a dword's high word.
const HIGH_WORD: u32 = 5;

/// The sub-dword selection of a whole dword.
const DWORD: u32 = 6;

/// The sub-dword fill that keeps the rest of the destination.
const PRESERVE: u32 = 2;

/// The bit of a buffer instruction's first word that sends a load's data
/// to the data share.
const INTO_SHARE: u32 = 1 << 16;

/// The message a breaking waterfall sends each round.
const MESSAGE: i16 = 1;

/// The sum from which a capped waterfall's lane stops waiting once its
/// work has reached it.
const LIMIT: u32 = 9;

/// The words a test sets in or beside [`waterfall`]'s, each empty for
/// none.
#[derive(Debug, Default)]
struct Parts {
    /// At the start of each round, before the minimum, in the waiting
    /// lanes.
    start: Vec<u32>,
    /// The test of the minimum whose set SCC leaves the waterfall;
    /// `s_cmp_eq_u32` of it with all ones where empty.
    test: Vec<u32>,
    /// The work in the lanes whose key is the minimum; [`work`] where
    /// empty.
    work: Vec<u32>,
    /// After that work, in those lanes.
    matched: Vec<u32>,
    /// At the start of each round's end, in every lane that took part.
    end: Vec<u32>,
    /// After the waterfall, before `EXEC` is given back.
    leaving: Vec<u32>,
    /// After `EXEC` is given back, before the sum is stored.
    after: Vec<u32>,
    /// Whether the last round's minimum is stored in place of the sum.
    minimum: bool,
    /// Whether the lanes without keys enter the waterfall too.
    unfiltered: bool,
    /// Whether a lane whose sum has reached [`LIMIT`] after its work stops
    /// waiting there, under the match.
    capped: bool,
    /// How each round ends after its work.
    ending: Ending,
}

/// How a round of [`waterfall`] ends after its work.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// `EXEC` given back to the round's lanes, the lanes that took part and
    /// have no next key no longer waiting, and the next round's lanes the
    /// waiting set's, gone round again while one waits.
    #[default]
    Waiting,
    /// As the console's compiler lays it out: the round's lanes and-ed with
    /// the waiting set kept before those leave, the waterfall left on the
    /// waiting set's update once no lane waits, and the next round's lanes
    /// the kept ones and-ed with the waiting set.
    Compiled,
    /// As [`Ending::Waiting`], but the next round's lanes the round's, the
    /// waiting set left out.
    RoundLanes,
    /// As [`Ending::Waiting`], but the waterfall left while a lane waits,
    /// and gone round again once none does.
    Inverted,
    /// As [`Ending::Compiled`], but the waterfall left on the waiting set's
    /// update for the second instruction past it, so that it has two ways
    /// out.
    Apart,
}

/// `dwords` as a branch's count.
fn skip(dwords: usize) -> i16 {
    i16::try_from(dwords).unwrap()
}

/// The words setting each lane's facts before the waterfall: its first
/// key, its count of keys, the place of its key of all ones, and its next
/// key and sum at 0, as [`waterfall`] says.
fn lanes() -> Vec<u32> {
    [
        vec![
            vop2("v_and_b32", FIRST_KEY, int(1), LANE),
            vop2("v_lshrrev_b32", SCRATCH, int(5), LANE),
        ],
        vop3_three(
            "v_lshl_add_u32",
            FIRST_KEY,
            vgpr(SCRATCH),
            int(1),
            vgpr(FIRST_KEY),
        )
        .to_vec(),
        vec![
            vop2("v_and_b32", KEYS, int(3), LANE),
            vop2("v_add_nc_u32", KEYS, int(1), KEYS),
            vop2("v_and_b32", SCRATCH, int(15), LANE),
            vopc("v_cmp_ne_u32", int(6), SCRATCH),
            vop2("v_cndmask_b32", KEYS, int(0), KEYS),
            vop2("v_and_b32", SCRATCH, int(7), LANE),
            vopc("v_cmp_eq_u32", int(3), SCRATCH),
        ],
        vop3_three("v_cndmask_b32", STUCK, int(7), int(1), VCC_LOW).to_vec(),
        vec![
            vop1("v_mov_b32", NEXT, int(0)),
            vop1("v_mov_b32", SUM, int(0)),
        ],
    ]
    .concat()
}

/// The work of a round in the lanes whose key is the minimum: twice the
/// minimum plus one, made as a scalar, added to the sum, and the next key.
fn work() -> Vec<u32> {
    vec![
        sop2("s_lshl_b32", SCALAR, MINIMUM, int(1)),
        sop2("s_add_u32", SCALAR, SCALAR, int(1)),
        vop2("v_add_nc_u32", SUM, SCALAR, SUM),
        vop2("v_add_nc_u32", NEXT, int(1), NEXT),
    ]
}

/// The words of a minimum waterfall and the store after it, with `parts`
/// set in. Console lane `l` walks the keys from `(l & 1) + 2 * (l >> 5)`
/// up by 4, `(l & 3) + 1` of them, none where `l & 15` is 6, its second a
/// key of all ones where `l & 7` is 3. The lanes with keys wait; each
/// round takes the minimum of the waiting lanes' keys, as the console's
/// compiler expands one, leaves when it is all ones, and runs the work in
/// the lanes whose key it is; then the lanes that took part and have no
/// next key stop waiting. The waterfall ends when no lane waits, and every
/// thread stores its sum.
fn waterfall(parts: &Parts) -> Vec<u32> {
    let mut round = vec![
        vop2("v_lshlrev_b32", KEY, int(2), NEXT),
        vop2("v_add_nc_u32", KEY, vgpr(FIRST_KEY), KEY),
        vopc("v_cmp_eq_u32", vgpr(NEXT), STUCK),
    ];
    round.extend(vop3_three(
        "v_cndmask_b32",
        KEY,
        vgpr(KEY),
        MINUS_ONE,
        VCC_LOW,
    ));
    round.extend(&parts.start);
    round.extend(reduction("v_min_u32", KEY, u32::MAX, MINIMUM));
    if parts.test.is_empty() {
        round.push(sopc("s_cmp_eq_u32", MINIMUM, MINUS_ONE));
    } else {
        round.extend(&parts.test);
    }
    let work = if parts.work.is_empty() {
        work()
    } else {
        parts.work.clone()
    };
    let capped = if parts.capped {
        vec![
            vopc("v_cmpx_le_u32", int(LIMIT), SUM),
            sop2("s_andn2_b64", WAITING, WAITING, EXEC_LOW),
        ]
    } else {
        Vec::new()
    };
    let matched = [work, capped, parts.matched.clone()].concat();
    let taking = [
        sop1("s_mov_b64", ROUND, EXEC_LOW),
        vopc("v_cmpx_eq_u32", MINIMUM, KEY),
        sopp("s_cbranch_execz", skip(matched.len())),
    ];
    let next = round_end(parts);
    let to_end = taking.len() + matched.len() + next.len() + 1;
    let mut body = round;
    body.push(sopp("s_cbranch_scc1", skip(to_end)));
    body.extend(taking);
    body.extend(matched);
    body.extend(next);
    let back = match parts.ending {
        Ending::Compiled | Ending::Apart => "s_branch",
        Ending::Inverted => "s_cbranch_execz",
        Ending::Waiting | Ending::RoundLanes => "s_cbranch_execnz",
    };
    body.push(sopp(back, -skip(body.len() + 1)));
    let stored = if parts.minimum {
        vop1("v_mov_b32", STORED, MINIMUM)
    } else {
        vop1("v_mov_b32", STORED, vgpr(SUM))
    };
    let filter = if parts.unfiltered {
        Vec::new()
    } else {
        vec![
            vopc("v_cmpx_ne_u32", int(0), KEYS),
            sopp("s_cbranch_execz", skip(body.len() + 1)),
        ]
    };
    [
        lanes(),
        vec![sop1("s_mov_b64", BEFORE, EXEC_LOW)],
        filter,
        vec![sop1("s_mov_b64", WAITING, EXEC_LOW)],
        body,
        parts.leaving.clone(),
        vec![sop1("s_mov_b64", EXEC_LOW, BEFORE)],
        parts.after.clone(),
        vec![stored],
        mubuf("buffer_store_dword", STORED, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
    ]
    .concat()
}

/// The words of a round's end in [`waterfall`] after the work, `parts`'
/// end among them, before the branch back to the round's start, as its
/// [`Ending`] says.
fn round_end(parts: &Parts) -> Vec<u32> {
    let leaving = [
        vopc("v_cmpx_le_u32", vgpr(KEYS), NEXT),
        sop2("s_andn2_b64", WAITING, WAITING, EXEC_LOW),
    ];
    if matches!(parts.ending, Ending::Compiled | Ending::Apart) {
        let out = if parts.ending == Ending::Apart { 3 } else { 2 };
        return [
            vec![
                sop2("s_and_b64", EXEC_LOW, ROUND, WAITING),
                sop1("s_mov_b64", KEPT, EXEC_LOW),
            ],
            parts.end.clone(),
            leaving.to_vec(),
            vec![
                sopp("s_cbranch_scc0", out),
                sop2("s_and_b64", EXEC_LOW, KEPT, WAITING),
            ],
        ]
        .concat();
    }
    let next = if parts.ending == Ending::RoundLanes {
        ROUND
    } else {
        WAITING
    };
    [
        vec![sop1("s_mov_b64", EXEC_LOW, ROUND)],
        parts.end.clone(),
        leaving.to_vec(),
        vec![sop1("s_mov_b64", EXEC_LOW, next)],
    ]
    .concat()
}

/// Console lane `lane`'s first key.
fn first(lane: usize) -> u32 {
    u32::try_from((lane & 1) + 2 * (lane >> 5)).unwrap()
}

/// How many keys console lane `lane` walks.
fn count(lane: usize) -> u32 {
    if lane & 15 == 6 {
        0
    } else {
        u32::try_from((lane & 3) + 1).unwrap()
    }
}

/// Console lane `lane`'s key at place `next`.
fn key(lane: usize, next: u32) -> u32 {
    if lane & 7 == 3 && next == 1 {
        u32::MAX
    } else {
        first(lane) + 4 * next
    }
}

/// What each lane of a console wave of 64 sums in [`waterfall`], by lane,
/// run as the console runs it: the lanes with keys wait; each round, over
/// the waiting lanes of the whole wave, the minimum of their keys is
/// taken, the waterfall ending where it is all ones, and twice it plus one
/// is added to the sums of the lanes holding it, which move on, those
/// whose sums reach [`LIMIT`] no longer waiting where `capped`; then every
/// lane that took part and has no next key stops waiting.
fn waterfall_sums(capped: bool) -> Vec<u32> {
    let lanes = 64_usize;
    let mut next = vec![0_u32; lanes];
    let mut sum = vec![0_u32; lanes];
    let mut waiting: Vec<bool> = (0..lanes).map(|lane| count(lane) > 0).collect();
    while waiting.contains(&true) {
        let minimum = (0..lanes)
            .filter(|&lane| waiting[lane])
            .map(|lane| key(lane, next[lane]))
            .min()
            .unwrap_or(u32::MAX);
        if minimum == u32::MAX {
            break;
        }
        let took = waiting.clone();
        for lane in 0..lanes {
            if waiting[lane] && key(lane, next[lane]) == minimum {
                sum[lane] += 2 * minimum + 1;
                next[lane] += 1;
                waiting[lane] = !(capped && sum[lane] >= LIMIT);
            }
        }
        for lane in 0..lanes {
            if took[lane] && next[lane] >= count(lane) {
                waiting[lane] = false;
            }
        }
    }
    sum
}

/// Whether the minimum of `parts`' waterfall, in the mesh program running
/// it, is proven a minimum waterfall's, as the lowering's form of the
/// program and its lane form show.
fn proven(parts: &Parts) -> bool {
    let prepared = prepare(&mesh_program(&framed(&waterfall(parts)))).unwrap();
    let program = &prepared.program;
    let start = find(program, "s_or_saveexec_b64", 0);
    let end = section_end_in(&program.blocks[start.block].ops, start.op).unwrap();
    waterfall_minimum(program, &prepared.lanes, start.block, start.op, end)
}

/// Asserts that the minimum of `parts`' waterfall is proven a minimum
/// waterfall's, that the mesh program running it lowers with no form named
/// inexact, and that every thread stores the sum [`waterfall_sums`] gives
/// its console lane, plus what `added` gives that lane, on WARP and the
/// card.
fn stores_console_sums(parts: &Parts, added: impl Fn(u32) -> u32) {
    assert!(proven(parts));
    let output = validated_stage(
        &mesh_program(&framed(&waterfall(parts))),
        &mesh_signatures(),
    );
    assert_eq!(output.finished.inexact, [] as [&str; 0]);
    let sums = waterfall_sums(parts.capped);
    stores_as(&output.finished.container, |thread| {
        let lane = thread % 64;
        sums[usize::try_from(lane).unwrap()] + added(lane)
    });
}

/// After the waterfall, in the lanes below [`NARROWED`], a loop of three
/// rounds every such lane goes round, writing its index over the section's
/// working and 5 over its permlane's, then adding both to the sum.
fn written_over() -> Parts {
    let round = [
        vop1("v_mov_b32", WORK, vgpr(LANE)),
        vop1("v_mov_b32", ACROSS, int(5)),
        vop2("v_add_nc_u32", SUM, vgpr(WORK), SUM),
        vop2("v_add_nc_u32", SUM, vgpr(ACROSS), SUM),
        sop2("s_sub_u32", TAIL, TAIL, int(1)),
        sopc("s_cmp_lg_u32", TAIL, int(0)),
    ];
    Parts {
        after: [
            vec![
                sop1("s_mov_b64", ROUND, EXEC_LOW),
                vopc("v_cmpx_gt_u32", int(NARROWED), LANE),
                sopk("s_movk_i32", TAIL, 3),
            ],
            round.to_vec(),
            vec![
                sopp("s_cbranch_scc1", -skip(round.len() + 1)),
                sop1("s_mov_b64", EXEC_LOW, ROUND),
            ],
        ]
        .concat(),
        ..Parts::default()
    }
}

/// After the waterfall, each lane's index written over the section's
/// working in every lane, then `EXEC` narrowed to the lanes below
/// [`NARROWED`], which add it to their sums.
fn narrowed_read() -> Parts {
    Parts {
        after: vec![
            vop1("v_mov_b32", WORK, vgpr(LANE)),
            vopc("v_cmpx_gt_u32", int(NARROWED), LANE),
            vop2("v_add_nc_u32", SUM, vgpr(WORK), SUM),
            sop1("s_mov_b64", EXEC_LOW, BEFORE),
        ],
        ..Parts::default()
    }
}

/// The work done in the section's working under the match: twice the key
/// plus one, the key the minimum there, made over the working and in place,
/// added to the sum; the key is then written over, as the console's
/// compiler reuses its register, and made again at the next round's start.
fn worked_in_place() -> Parts {
    Parts {
        work: vec![
            vop2("v_lshlrev_b32", WORK, int(1), KEY),
            vop2("v_add_nc_u32", WORK, int(1), WORK),
            vop2("v_add_nc_u32", SUM, vgpr(WORK), SUM),
            vop2("v_add_nc_u32", NEXT, int(1), NEXT),
            vop2("v_mul_u32_u24", KEY, int(3), KEY),
        ],
        ..Parts::default()
    }
}

/// Spec 11 3.14.8 for mesh programs: a minimum waterfall in a loop the
/// group may not run alike takes each round's minimum over the host wave,
/// with no meeting and named exact, and every thread on the card stores
/// the sum a console wave of 64 running the same program gives its lane,
/// though the halves hold different keys and so go round different rounds.
#[test]
fn takes_mesh_waterfall_minima_per_host_wave() {
    stores_console_sums(&Parts::default(), |_| 0);
}

/// Spec 11 3.14.8: a waterfall whose work is made in the section's working
/// under the match, written over it there and then added into in place,
/// its key written over there too, takes its minima per host wave and
/// stores the console's sums.
#[test]
fn takes_mesh_waterfall_minima_worked_in_their_working() {
    stores_console_sums(&worked_in_place(), |_| 0);
}

/// Spec 11 3.14.8: the section's working and its permlane's, written over
/// after the waterfall in a loop of three rounds the lanes below 40 go
/// round, and read there in the block that wrote them, reach no lane as
/// the working, as the console's compiler reuses them: every thread stores
/// its console sum, the lanes below 40 three times their index and 5 more.
#[test]
fn takes_mesh_waterfall_minima_whose_working_is_written_over_after() {
    stores_console_sums(&written_over(), |lane| {
        if lane < NARROWED { 3 * (lane + 5) } else { 0 }
    });
}

/// Spec 11 3.14.8: the working written over in every lane after the
/// waterfall and read after `EXEC` is narrowed, in lanes that all wrote it,
/// is taken: the lanes below 40 add their index to their console sum.
#[test]
fn takes_mesh_waterfall_minima_whose_working_is_read_where_written() {
    stores_console_sums(
        &narrowed_read(),
        |lane| {
            if lane < NARROWED { lane } else { 0 }
        },
    );
}

/// Spec 11 3.14.8: a waterfall whose rounds end as the console's compiler
/// lays them out, the next round's lanes the round's kept ones and-ed with
/// the waiting set and the waterfall left on the waiting set's update,
/// some lanes leaving under the match once their sums reach the limit,
/// takes its minima per host wave and stores the console's sums.
#[test]
fn takes_mesh_waterfall_minima_whose_rounds_end_as_compiled() {
    let parts = Parts {
        capped: true,
        ending: Ending::Compiled,
        ..Parts::default()
    };
    stores_console_sums(&parts, |_| 0);
}

/// The words narrowing `EXEC` to the lanes of the lower half after the
/// waterfall, writing 0 over the section's working there, running
/// `writing` there, giving `EXEC` back and adding the working to the sum.
fn read_past(writing: &[u32]) -> Vec<u32> {
    [
        vec![
            sop1("s_mov_b64", ROUND, EXEC_LOW),
            vopc("v_cmpx_gt_u32", int(HALF), LANE),
            vop1("v_mov_b32", WORK, int(0)),
        ],
        writing.to_vec(),
        vec![
            sop1("s_mov_b64", EXEC_LOW, ROUND),
            vop2("v_add_nc_u32", SUM, vgpr(WORK), SUM),
        ],
    ]
    .concat()
}

/// The words writing each lane's index over the high word of the section's
/// working, its low word kept.
fn high_word() -> [u32; 2] {
    [
        vop1("v_mov_b32", WORK, SDWA),
        sdwa(LANE, [HIGH_WORD, PRESERVE], [DWORD, DWORD], 0),
    ]
}

/// The words after waterfalls whose working reaches a lane that reads it,
/// each named: read straight, written in fewer lanes first, added into,
/// written in half a dword or in its high word, or written over and then
/// read from other lanes.
fn read_after() -> Vec<(&'static str, Vec<u32>)> {
    vec![
        (
            "the working read after the waterfall",
            vec![vop2("v_add_nc_u32", SUM, vgpr(WORK), SUM)],
        ),
        (
            "the working written in fewer lanes and read in every lane",
            read_past(&[]),
        ),
        (
            "the working added into",
            vec![vop2("v_fmac_f32", WORK, vgpr(LANE), LANE)],
        ),
        (
            "a 16-bit write over the working and a read of its dword",
            vec![
                vop1("v_cvt_f16_f32", WORK, vgpr(LANE)),
                vop2("v_add_nc_u32", SUM, vgpr(WORK), SUM),
            ],
        ),
        (
            "a word write over the working and a read of its dword",
            [
                high_word().to_vec(),
                vec![vop2("v_add_nc_u32", SUM, vgpr(WORK), SUM)],
            ]
            .concat(),
        ),
        (
            "a first-lane read of a write over the working",
            vec![
                vop1("v_mov_b32", WORK, vgpr(LANE)),
                vop1("v_readfirstlane_b32", READ, vgpr(WORK)),
                vop2("v_add_nc_u32", SUM, READ, SUM),
            ],
        ),
        (
            "a DPP read of a write over the working",
            vec![
                vop1("v_mov_b32", WORK, vgpr(LANE)),
                vop1("v_mov_b32", ACROSS, DPP),
                rows(WORK, ROW_MIRROR, true),
                vop2("v_add_nc_u32", SUM, vgpr(ACROSS), SUM),
            ],
        ),
    ]
}

/// The words after waterfalls whose working, written over in fewer lanes,
/// reaches the others, each named: through an add in place, an add into
/// it, a 16-bit or word write, the else of the narrowing, `EXEC`'s high
/// dword set again, or a swap once `EXEC` is given back.
fn read_past_writes() -> Vec<(&'static str, Vec<u32>)> {
    vec![
        (
            "an add in place over the working in fewer lanes",
            read_past(&[vop2("v_add_nc_u32", WORK, int(1), WORK)]),
        ),
        (
            "an add into the working in fewer lanes",
            read_past(&[vop2("v_fmac_f32", WORK, vgpr(LANE), LANE)]),
        ),
        (
            "a 16-bit write over the working in fewer lanes",
            read_past(&[vop1("v_cvt_f16_f32", WORK, vgpr(LANE))]),
        ),
        (
            "a word write over the working in fewer lanes",
            read_past(&high_word()),
        ),
        (
            "the working read in the else of a narrowing",
            vec![
                sop1("s_mov_b64", ROUND, EXEC_LOW),
                vopc("v_cmpx_gt_u32", int(HALF), LANE),
                vop1("v_mov_b32", WORK, int(0)),
                sop2("s_andn2_b64", EXEC_LOW, ROUND, EXEC_LOW),
                vop2("v_add_nc_u32", SUM, vgpr(WORK), SUM),
                sop1("s_mov_b64", EXEC_LOW, ROUND),
            ],
        ),
        (
            "the working read once EXEC's high dword is set again",
            vec![
                sop1("s_mov_b32", EXEC_HIGH, int(0)),
                vop1("v_mov_b32", WORK, int(0)),
                sop1("s_mov_b32", EXEC_HIGH, MINUS_ONE),
                vop2("v_add_nc_u32", SUM, vgpr(WORK), SUM),
            ],
        ),
        (
            "the working swapped out once EXEC is given back",
            vec![
                sop1("s_mov_b64", ROUND, EXEC_LOW),
                vopc("v_cmpx_gt_u32", int(HALF), LANE),
                vop1("v_mov_b32", WORK, int(0)),
                sop1("s_mov_b64", EXEC_LOW, ROUND),
                vop1("v_swap_b32", WORK, vgpr(COPIED)),
                vop2("v_add_nc_u32", SUM, vgpr(COPIED), SUM),
            ],
        ),
    ]
}

/// Waterfalls that let a scalar of the loop out of it, or a round's
/// working, scalar or match reach the lanes outside the match, each named.
fn leaking() -> Vec<(&'static str, Parts)> {
    vec![
        (
            "a compare of the loop read after it",
            Parts {
                matched: vec![vopc("v_cmp_gt_u32", int(3), KEY)],
                after: vec![vop2("v_cndmask_b32", SUM, int(0), SUM)],
                ..Parts::default()
            },
        ),
        (
            "a store before EXEC is given back",
            Parts {
                leaving: mubuf("buffer_store_dword", SUM, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
                ..Parts::default()
            },
        ),
        (
            "a write over the working under the match copied after it",
            Parts {
                matched: vec![
                    vop2("v_max_u32", LARGEST, vgpr(COPIED), LARGEST),
                    vop1("v_mov_b32", WORK, int(0)),
                    vop2("v_add_nc_u32", WORK, int(1), WORK),
                ],
                end: vec![vop1("v_mov_b32", COPIED, vgpr(WORK))],
                after: vec![vop2("v_add_nc_u32", SUM, vgpr(LARGEST), SUM)],
                ..Parts::default()
            },
        ),
        (
            "the round's scalar written in the else of the match",
            Parts {
                matched: vec![
                    sop2("s_andn2_b64", EXEC_LOW, ROUND, EXEC_LOW),
                    vop1("v_mov_b32", COPIED, SCALAR),
                    sop2("s_andn2_b64", EXEC_LOW, ROUND, EXEC_LOW),
                ],
                after: vec![vop2("v_add_nc_u32", SUM, vgpr(COPIED), SUM)],
                ..Parts::default()
            },
        ),
        (
            "the round's scalar written once EXEC's high dword is set in the match",
            Parts {
                matched: vec![
                    sop1("s_mov_b32", EXEC_HIGH, MINUS_ONE),
                    vop1("v_mov_b32", COPIED, SCALAR),
                ],
                after: vec![vop2("v_add_nc_u32", SUM, vgpr(COPIED), SUM)],
                ..Parts::default()
            },
        ),
        (
            "the match's lanes read as a mask after it",
            Parts {
                matched: vec![sop1("s_mov_b64", MATCHED, EXEC_LOW)],
                end: vop3_three("v_cndmask_b32", COPIED, int(0), int(1), MATCHED).to_vec(),
                after: vec![vop2("v_add_nc_u32", SUM, vgpr(COPIED), SUM)],
                ..Parts::default()
            },
        ),
        (
            "the match's lanes kept waiting after it",
            Parts {
                matched: vec![sop1("s_mov_b64", MATCHED, EXEC_LOW)],
                end: vec![sop2("s_and_b64", WAITING, WAITING, MATCHED)],
                ..Parts::default()
            },
        ),
    ]
}

/// Waterfalls that branch on a scalar made from the minimum or on what
/// other lanes of a round hold, count every round or keep the last
/// minimum, each named.
fn steering() -> Vec<(&'static str, Parts)> {
    vec![
        (
            "a branch on a scalar made from the minimum",
            Parts {
                matched: vec![
                    sopc("s_cmp_lt_u32", SCALAR, int(9)),
                    sopp("s_cbranch_scc1", 1),
                    vop2("v_add_nc_u32", SUM, int(1), SUM),
                ],
                ..Parts::default()
            },
        ),
        (
            "a scalar set on a branch on VCC before the match",
            Parts {
                start: vec![
                    sop1("s_mov_b32", SET, int(0)),
                    vopc("v_cmp_gt_u32", int(3), KEY),
                    sopp("s_cbranch_vccz", 1),
                    sop1("s_mov_b32", SET, int(1)),
                ],
                matched: vec![vop2("v_add_nc_u32", SUM, SET, SUM)],
                ..Parts::default()
            },
        ),
        (
            "every round counted",
            Parts {
                start: vec![vop2("v_add_nc_u32", SUM, int(1), SUM)],
                ..Parts::default()
            },
        ),
        (
            "the last minimum kept",
            Parts {
                minimum: true,
                ..Parts::default()
            },
        ),
    ]
}

/// Waterfalls whose rounds change state beyond the registers, which a host
/// wave would change as often as it goes round, each named: a message sent
/// or a dword loaded into the data share at each round's start.
fn signalling() -> Vec<(&'static str, Parts)> {
    let mut into_share = mubuf("buffer_load_dword", SCRATCH, PLACE, DESCRIPTOR, int(0), 0);
    into_share[0] |= INTO_SHARE;
    vec![
        (
            "a message sent each round",
            Parts {
                start: vec![sopp("s_sendmsg", MESSAGE)],
                ..Parts::default()
            },
        ),
        (
            "a dword loaded into the data share each round",
            Parts {
                start: into_share.to_vec(),
                ..Parts::default()
            },
        ),
    ]
}

/// Waterfalls whose lanes may wait, take part or stop otherwise than by
/// their own keys and state, each named: lanes without keys let in, whose
/// test for a next key fails as they enter; every lane let back in at each
/// round's start, done or not; the waiting set toggled each round; a mask
/// of one round read at the next round's start; the next round's lanes the
/// round's, the waiting set left out; and a test for a next key reading a
/// scalar the round makes.
fn unsettled() -> Vec<(&'static str, Parts)> {
    vec![
        (
            "lanes without keys let in",
            Parts {
                unfiltered: true,
                ..Parts::default()
            },
        ),
        (
            "every lane let back in before the minimum",
            Parts {
                start: vec![sop1("s_mov_b64", EXEC_LOW, BEFORE)],
                ..Parts::default()
            },
        ),
        (
            "the waiting set toggled each round",
            Parts {
                end: vec![sop2("s_xor_b64", WAITING, WAITING, BEFORE)],
                ..Parts::default()
            },
        ),
        (
            "a mask of one round read at the next round's start",
            Parts {
                start: vop3_three("v_cndmask_b32", COPIED, int(0), int(1), SET).to_vec(),
                matched: vec![vop2("v_add_nc_u32", SUM, vgpr(COPIED), SUM)],
                end: vec![sop1("s_mov_b64", SET, VCC_LOW)],
                ..Parts::default()
            },
        ),
        (
            "the next round's lanes the round's",
            Parts {
                ending: Ending::RoundLanes,
                ..Parts::default()
            },
        ),
        (
            "a test for a next key reading a scalar the round makes",
            Parts {
                start: vec![sop1("s_mov_b32", SET, int(5))],
                end: vec![vopc("v_cmpx_lt_u32", SET, KEYS)],
                ..Parts::default()
            },
        ),
    ]
}

/// Waterfalls that a host wave would leave after another round of its
/// lanes than the console wave, or for another block, each named: left
/// while a lane waits, or while the minimum is a key; left after the match
/// on a test of a value from before the waterfall, which the console wave
/// and each host wave pass after their first rounds; and left for two
/// blocks.
fn ways_out() -> Vec<(&'static str, Parts)> {
    vec![
        (
            "the waterfall left while a lane waits",
            Parts {
                ending: Ending::Inverted,
                ..Parts::default()
            },
        ),
        (
            "the waterfall left while the minimum is a key",
            Parts {
                test: vec![sopc("s_cmp_lg_u32", MINIMUM, MINUS_ONE)],
                ..Parts::default()
            },
        ),
        (
            "the waterfall left after the match on a value from before it",
            Parts {
                end: vec![
                    sopc("s_cmp_lg_u32", WAVE, MINUS_ONE),
                    sopp("s_cbranch_scc1", 4),
                ],
                ..Parts::default()
            },
        ),
        (
            "the waterfall left for two blocks",
            Parts {
                ending: Ending::Apart,
                leaving: vec![sop1("s_mov_b64", EXEC_LOW, BEFORE)],
                ..Parts::default()
            },
        ),
    ]
}

/// The waterfalls that must be refused, each named: those [`read_after`]
/// and [`read_past_writes`] give the words after, and those [`leaking`],
/// [`steering`], [`signalling`], [`unsettled`] and [`ways_out`] give.
fn refused() -> Vec<(&'static str, Parts)> {
    read_after()
        .into_iter()
        .chain(read_past_writes())
        .map(|(name, after)| {
            (
                name,
                Parts {
                    after,
                    ..Parts::default()
                },
            )
        })
        .chain(leaking())
        .chain(steering())
        .chain(signalling())
        .chain(unsettled())
        .chain(ways_out())
        .collect()
}

/// Spec 11 3.14.8 for mesh programs: each waterfall [`refused`] names is
/// no minimum waterfall, and its minimum is refused as one where not every
/// lane runs.
#[test]
fn refuses_mesh_waterfalls_whose_rounds_reach_lanes() {
    for (name, parts) in refused() {
        assert!(!proven(&parts), "{name}");
        let words = framed(&waterfall(&parts));
        let refusal = lowered_stage(&mesh_program(&words), &mesh_signatures()).unwrap_err();
        assert_eq!(
            refusal.reason, "a wave reduction where not every lane runs",
            "{name}"
        );
    }
}
