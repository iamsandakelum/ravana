//! The lost runs replayed and the stress, on the card: as Ravana runs now
//! no structure is read before a list sent before built it, none is named
//! before the card built it, no chunk keeps the card past 250 ms and no
//! card is lost; with names resolved as the work is recorded, as before,
//! the same work reads structures not built yet.

use std::time::Duration;

use super::super::{budget, frozen, slabs, timing};
use super::{Found, Mode, RUNS, Replay, Sending, Watch, meshes, on_the_card, stretch};
use crate::host::Host;
use crate::list::host::HostList;

/// The runs' sending: each neighbouring pair of a frame's lists swapped by
/// a chance in four, nothing beside, no bursts.
const AS_RUN: Sending = Sending {
    shuffled: false,
    beside: false,
    heavy: false,
    wide: 0,
    watch: Watch::Loose,
};

/// Each lost run replayed in `mode`, its frames sent as the runs sent
/// theirs, with what it found, by the run's name; where `slow`, after work
/// measured slow taught the budget an eightfold ratio and halved its share
/// for ten seconds, as heavy load on the card leaves it; none without a
/// card that answers DXR 1.1. Host structures' memory is left unbound: a
/// sweep another test's submission ran reads the card's own figures, and
/// past its target they held the builds for memory and changed what the
/// replays found.
#[expect(
    clippy::print_stderr,
    reason = "the replays tell what each found, for the report of the proof"
)]
fn replayed(mode: Mode, slow: bool) -> Option<Vec<(&'static str, Found)>> {
    let meshes = meshes(7, 48, 0);
    let mut found = Vec::new();
    for (seed, (name, stretches)) in (1_u64..).zip(RUNS) {
        let outcome = on_the_card(mode, |host| {
            let _taught = slow.then(|| timing::Lesson::new(8_000, Some(Duration::from_secs(10))));
            super::super::BOUND_TESTED.set(Some(u64::MAX));
            let replayed = Replay::new(host, (mode, AS_RUN), (&meshes, 0), seed).run(stretches);
            super::super::BOUND_TESTED.set(None);
            replayed
        })?;
        match outcome {
            Ok(one) => {
                eprintln!("{name} {mode:?}: {one:?}");
                found.push((name, one));
            }
            Err(why) => panic!("the replay of {name} in {mode:?} failed: {why}"),
        }
    }
    Some(found)
}

/// On the card: the structure work of each run lost on the 7th, replayed as
/// Ravana runs now, never reads a structure no list sent before it built,
/// names no bottom level the card had not built yet in its order, keeps
/// the card past a second over no chunk and loses no card; chunks past
/// 250 ms are told, as other processes' work on the card counts in them.
#[test]
fn lost_runs_replayed_never_read_unbuilt_on_the_card() {
    let Some(found) = replayed(Mode::Ordered, false) else {
        return;
    };
    for (name, found) in found {
        assert!(found.frames > 0 && found.lists > found.frames, "{name}");
        assert_eq!(
            (found.unbuilt_reads, found.named_before_built),
            (0, 0),
            "{name}: {found:?}"
        );
    }
}

/// The same work with names resolved as it is recorded, as before ordered
/// names, reads structures no list sent before it built in each run with
/// updates or copies: the sources of those whose source another list built
/// again in the frame and was sent after. Judged by the ledger alone, as
/// none of it may run on the card.
#[test]
fn lost_runs_replayed_unordered_read_unbuilt() {
    let Some(found) = replayed(Mode::UnorderedJudged, false) else {
        return;
    };
    for ((name, found), (_, stretches)) in found.into_iter().zip(RUNS) {
        let reads = stretches
            .iter()
            .any(|stretch| stretch.updates + stretch.copies > 0);
        assert_eq!(found.unbuilt_reads > 0, reads, "{name}: {found:?}");
    }
}

/// The replays judged by their ledger find the same, lists, reads of
/// structures not built and builds held alike, after work measured slow
/// taught the budget an eightfold ratio and halved its share, as heavy
/// load on the card leaves it: they weigh their builds by the estimates
/// alone.
#[test]
fn lost_runs_judged_alike_after_slow_work() {
    let (Some(untaught), Some(taught)) = (
        replayed(Mode::UnorderedJudged, false),
        replayed(Mode::UnorderedJudged, true),
    ) else {
        return;
    };
    let alike = |found: &[(&'static str, Found)]| -> Vec<(&'static str, u32, u32, u64)> {
        found
            .iter()
            .map(|(name, found)| (*name, found.lists, found.unbuilt_reads, found.held))
            .collect()
    };
    assert_eq!(alike(&untaught), alike(&taught));
}

/// On the card, the runs' builds and top levels with names resolved as
/// recorded name bottom levels the card had not built yet in its order,
/// which its stamps keep it from reading, and lose no card.
#[test]
fn lost_runs_replayed_unordered_name_unbuilt_on_the_card() {
    let Some(found) = replayed(Mode::UnorderedOnCard, false) else {
        return;
    };
    let named: u32 = found
        .iter()
        .map(|(_, found)| found.named_before_built)
        .sum();
    assert!(named > 0, "{found:?}");
}

/// What a stress holds to beside the replays' own: every list holding
/// structure work offered to the second queue kept on the main queue, some
/// offered, some work of Ravana's own run beside it, builds held, and the
/// ring filled past its room, each where the sending asks for it; and
/// whether host structures' memory is bound as in play.
#[derive(Debug, Clone, Copy)]
struct Expect {
    /// Lists offered to the second queue and work run beside.
    beside: bool,
    /// Builds held and the ring filled past its room.
    filled: bool,
    /// Host structures' memory bound as Ravana bounds it on the card
    /// ([`card_bound`]), rather than left to grow as the work asks, as a
    /// test's card has no budget read.
    bound: bool,
}

/// Host structures' memory bound as Ravana bounds it on `host`'s card in
/// play: a quarter of its memory target, the budget Windows gives less a
/// sixteenth of it or 256 MiB, as `resource::room::target` has it; none
/// where Windows gives no budget.
fn card_bound(host: &Host) -> Option<u64> {
    let budget = crate::video::video_memory(host.adapter()?)?.budget;
    Some(budget.saturating_sub((budget / 16).max(256 << 20)) / 4)
}

/// The stress for `seconds` seconds from `seed`, sent as `sending` says,
/// held to what Ravana must keep: no structure read unbuilt, none named
/// before built, no chunk past 250 ms, no card lost, and what `expect`
/// asks; it tells what it found and the snapshots taken.
#[expect(
    clippy::print_stderr,
    reason = "the stress tells what it found, for the report of the proof"
)]
fn stressed(sending: Sending, (seconds, seed): (u64, u64), expect: Expect) {
    let meshes = meshes(11, 48, 6);
    let ([taken, went_past, _], _) = frozen::figures();
    let bound = std::cell::Cell::new(None);
    let Some(outcome) = on_the_card(Mode::Ordered, |host| {
        bound.set(expect.bound.then(|| card_bound(host)).flatten());
        super::super::BOUND_TESTED.set(bound.get());
        super::super::FREE_ROOM_LEFT_TESTED.set(expect.bound);
        let found = Replay::new(host, (Mode::Ordered, sending), (&meshes, 7), seed).stress(seconds);
        super::super::FREE_ROOM_LEFT_TESTED.set(false);
        super::super::BOUND_TESTED.set(None);
        found
    }) else {
        return;
    };
    let found = outcome.unwrap_or_else(|why| panic!("the stress failed: {why}"));
    let ([taken_now, went_past_now, _], _) = frozen::figures();
    eprintln!(
        "stress {sending:?} {seconds} s: {found:?}, snapshots {}, went past {}, bound {} MiB",
        taken_now - taken,
        went_past_now - went_past,
        bound.get().unwrap_or(0) >> 20
    );
    assert_eq!(
        (
            found.unbuilt_reads,
            found.named_before_built,
            found.stuck_chunks
        ),
        (0, 0, 0)
    );
    assert_eq!(found.offered[0], found.offered[1]);
    if expect.beside {
        assert!(found.offered[0] > 0 && found.beside > 0);
    }
    if expect.filled {
        assert!(found.held > 0 && taken_now > taken && went_past_now > went_past);
    }
}

/// The seconds a stress runs, `RAVANA_TEST_STRESS_SECONDS` or `unset`.
fn seconds_or(unset: u64) -> u64 {
    std::env::var("RAVANA_TEST_STRESS_SECONDS")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(unset)
}

/// On the card, the whole stress: frames drawn like the runs' busiest,
/// each frame's lists shuffled, the game's compute queue's lists offered to
/// the second queue beside work of Ravana's own there, and bursts of one
/// heavy build and 150 wide ones held with their inputs filling the ring.
/// It lost the card once: run by hand under the lock, the loss report told
/// on the error output.
#[test]
#[ignore = "lost the card once: run by hand under the lock while the PC is free"]
fn stressed_on_the_card() {
    let sending = Sending {
        shuffled: true,
        beside: true,
        heavy: true,
        wide: 150,
        watch: Watch::Strict,
    };
    let expect = Expect {
        beside: true,
        filled: true,
        bound: false,
    };
    stressed(sending, (seconds_or(20), 3), expect);
}

/// The whole stress with host structures' memory bound as in play, a
/// quarter of the card's memory target: where the whole stress loses the
/// card and this does not, the card was lost for memory.
#[test]
#[ignore = "isolates the stress's loss: run by hand under the lock while the PC is free"]
fn stressed_bound_on_the_card() {
    let sending = Sending {
        shuffled: true,
        beside: true,
        heavy: true,
        wide: 150,
        watch: Watch::Strict,
    };
    let expect = Expect {
        beside: true,
        filled: true,
        bound: true,
    };
    stressed(sending, (seconds_or(20), 3), expect);
}

/// The stress's lists shuffled alone, nothing beside, no bursts.
#[test]
#[ignore = "isolates the stress's loss: run by hand under the lock while the PC is free"]
fn stressed_shuffled_alone_on_the_card() {
    let sending = Sending {
        shuffled: true,
        beside: false,
        heavy: false,
        wide: 0,
        watch: Watch::Strict,
    };
    let expect = Expect {
        beside: false,
        filled: false,
        bound: false,
    };
    stressed(sending, (seconds_or(20), 7), expect);
}

/// The stress's work beside on the second queue alone, the game's compute
/// queue's lists offered there, no bursts.
#[test]
#[ignore = "isolates the stress's loss: run by hand under the lock while the PC is free"]
fn stressed_beside_alone_on_the_card() {
    let sending = Sending {
        shuffled: false,
        beside: true,
        heavy: false,
        wide: 0,
        watch: Watch::Strict,
    };
    let expect = Expect {
        beside: true,
        filled: false,
        bound: false,
    };
    stressed(sending, (seconds_or(20), 9), expect);
}

/// The stress's heavy builds alone, one a burst, nothing held into the
/// ring past it.
#[test]
#[ignore = "isolates the stress's loss: run by hand under the lock while the PC is free"]
fn stressed_heavy_alone_on_the_card() {
    let sending = Sending {
        shuffled: false,
        beside: false,
        heavy: true,
        wide: 0,
        watch: Watch::Strict,
    };
    let expect = Expect {
        beside: false,
        filled: false,
        bound: false,
    };
    stressed(sending, (seconds_or(20), 13), expect);
}

/// The ring filled alone: bursts of 300 wide builds without a heavy one,
/// held past the frame's share with their inputs filling the ring.
#[test]
#[ignore = "isolates the stress's loss: run by hand under the lock while the PC is free"]
fn stressed_ring_alone_on_the_card() {
    let sending = Sending {
        shuffled: false,
        beside: false,
        heavy: false,
        wide: 300,
        watch: Watch::Strict,
    };
    let expect = Expect {
        beside: false,
        filled: true,
        bound: false,
    };
    stressed(sending, (seconds_or(20), 17), expect);
}

/// What the memory bound's test reads of the card's state, to tell with a
/// failure: host structures' memory in its slabs, its pool of triangles'
/// copies and its scratch; the ring's free bytes, the snapshots taken and
/// the builds gone past the frame's share for want of room in it; the
/// bottom levels held as past the bound and gone past it at their call;
/// the builds held all told; and the lists set aside unfinished.
#[derive(Debug, Clone, Copy)]
#[expect(dead_code, reason = "read through Debug, for a failure's message")]
struct Ring {
    /// Host structures' slabs, bytes.
    slabs: u64,
    /// Their pool of triangles' copies, bytes.
    pool: u64,
    /// Their scratch, bytes.
    scratch: u64,
    /// The ring's free bytes.
    free: u64,
    /// Snapshots taken since the start.
    snapshots: u64,
    /// Builds gone past the frame's share for want of room in the ring.
    no_room: u64,
    /// Bottom levels held as past the bound, and gone past it at their call.
    bound: [u64; 2],
    /// Builds held all told since the start.
    held: u64,
    /// Lists set aside whose submission the card has not run.
    aside: usize,
}

impl Ring {
    /// The card's state now.
    fn now() -> Self {
        let ([snapshots, no_room, _], free) = frozen::figures();
        let [past, _, went, _] = budget::memory_figures();
        Self {
            slabs: slabs::bytes(),
            pool: super::super::positions::figures().0,
            scratch: slabs::scratch_made(),
            free,
            snapshots,
            no_room,
            bound: [past, went],
            held: budget::figures().1,
            aside: crate::list::host::set_aside_count(),
        }
    }
}

/// Settles the card for a test that bounds host structures' memory, as
/// earlier work on it may have left it: the card runs all sent so far, the
/// lists set aside are recycled as any that has run, the builds earlier
/// work left waiting are let go with their snapshots, and the scratch the
/// pool keeps for earlier work with them, so the bound stands against the
/// test's own work alone; why not, where the card refuses.
fn settled(host: &Host) -> Result<(), String> {
    let mut list = HostList::fresh(host).map_err(|error| error.to_string())?;
    list.close().map_err(|error| error.to_string())?;
    host.run_now(&[list.command_list()])
        .map_err(|error| error.to_string())?;
    list.recycle();
    HostList::fresh(host)
        .map_err(|error| error.to_string())?
        .recycle();
    budget::forget(0, u64::MAX);
    slabs::scratch_let_go();
    Ok(())
}

/// On the card, host structures' memory bound 8 MiB past what they hold
/// as the replay begins, the card settled first ([`settled`]) and nothing
/// taught, against frames of twenty builds each, each build weighed by all
/// the memory it is reckoned to take (`RAVANA_RT_FREE_ROOM=0`): bottom
/// levels past the bound wait for a later frame, counted, and nothing is
/// read unbuilt or named before built, though once the ring is full those
/// whose inputs cannot be kept go past the bound. The replay's own scratch,
/// made again from none once the card is settled, passes the bound whatever
/// free room earlier work left in the buffers structures lie in, which the
/// replay's structures may fill without the memory growing. A failure tells
/// the card's state as the replay began and ended ([`Ring`]).
#[test]
fn builds_past_the_memory_bound_wait_on_the_card() {
    bound_held(None);
}

/// The same after earlier work left 256 MiB of scratch whose need has
/// lapsed, which the replay's first scratch given back would let go,
/// dropping host structures' memory far under the bound: settled first,
/// the bound stands against the replay's own work and builds wait.
#[test]
fn builds_past_the_memory_bound_wait_after_scratch_left_on_the_card() {
    bound_held(Some(256 << 20));
}

/// The memory bound's replay, after `left` bytes of scratch left by
/// earlier work where given, held to what its tests say.
fn bound_held(left: Option<u64>) {
    let meshes = meshes(23, 48, 0);
    let [held_before, _, _, _] = budget::memory_figures();
    let bound = std::cell::Cell::new(0_u64);
    let began = std::cell::Cell::new(None);
    let Some(outcome) = on_the_card(Mode::Ordered, |host| {
        if let Some(bytes) = left {
            slabs::scratch_left(host, bytes);
        }
        settled(host)?;
        let _untaught = timing::Lesson::untaught();
        let replay = Replay::new(host, (Mode::Ordered, AS_RUN), (&meshes, 0), 29);
        bound.set(super::super::card_bytes() + (8 << 20));
        began.set(Some(Ring::now()));
        super::super::BOUND_TESTED.set(Some(bound.get()));
        super::super::FREE_ROOM_LEFT_TESTED.set(true);
        let found = replay.run(&[stretch(60, [1_200, 0, 0, 0, 60, 6_000, 0])]);
        super::super::FREE_ROOM_LEFT_TESTED.set(false);
        super::super::BOUND_TESTED.set(None);
        found
    }) else {
        return;
    };
    let ended = Ring::now();
    let state = format!("began {:?}, ended {ended:?}", began.get());
    let found = outcome.unwrap_or_else(|why| panic!("the bound's replay failed: {why}; {state}"));
    let [held_after, _, _, _] = budget::memory_figures();
    assert!(
        held_after > held_before && found.held > 0,
        "{found:?}; {state}"
    );
    assert_eq!(
        (found.unbuilt_reads, found.named_before_built),
        (0, 0),
        "{found:?}; {state}"
    );
}

/// A replay recorded with the recorder on is read back from its trace and
/// replayed on the card, its lists' calls and sendings as recorded: as the
/// replay it came from, nothing is read unbuilt or named before built.
#[test]
fn a_recorded_replay_replays_from_its_trace_on_the_card() {
    use super::super::record::{self, Record};
    let meshes = meshes(31, 24, 0);
    let file = std::env::temp_dir().join(format!("ravana-trace-test-{}.bin", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let Some(first) = on_the_card(Mode::Ordered, |host| {
        record::TESTED.with(|tested| *tested.borrow_mut() = Some(file.clone()));
        let found = Replay::new(host, (Mode::Ordered, AS_RUN), (&meshes, 0), 37).run(RUNS[2].1);
        record::flush();
        record::TESTED.with(|tested| *tested.borrow_mut() = None);
        found
    }) else {
        return;
    };
    first.unwrap_or_else(|why| panic!("the recorded replay failed: {why}"));
    let bytes = std::fs::read(&file).unwrap_or_default();
    let _ = std::fs::remove_file(&file);
    let records = record::read(&bytes);
    assert!(records.iter().any(|one| matches!(one, Record::Builds(..))));
    assert!(records.iter().any(|one| matches!(one, Record::Sent(..))));
    let Some(again) = on_the_card(Mode::Ordered, |host| {
        Replay::new(host, (Mode::Ordered, AS_RUN), (&meshes, 0), 41).traced(&records)
    }) else {
        return;
    };
    let again = again.unwrap_or_else(|why| panic!("the trace's replay failed: {why}"));
    assert!(again.frames > 0);
    assert_eq!(
        (again.unbuilt_reads, again.named_before_built),
        (0, 0),
        "{again:?}"
    );
}

/// A trace recorded in play with `RAVANA_RT_RECORD=1`, the file
/// `RAVANA_TEST_RT_TRACE` names after the part put aside before it where
/// there is one, replayed on the card: what it found is told, and nothing
/// is read unbuilt or named before built and no card is lost. Without the
/// name it does nothing.
#[test]
#[ignore = "replays a trace from play: run by hand under the lock while the PC is free"]
#[expect(
    clippy::print_stderr,
    reason = "the replay tells what it found, for the report of the proof"
)]
fn a_trace_from_play_replays_on_the_card() {
    use super::super::record;
    let Ok(named) = std::env::var("RAVANA_TEST_RT_TRACE") else {
        return;
    };
    let path = std::path::PathBuf::from(named);
    let mut bytes = std::fs::read(path.with_extension("old.bin")).unwrap_or_default();
    bytes
        .extend(std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display())));
    let records = record::read(&bytes);
    let meshes = meshes(7, 48, 0);
    let Some(outcome) = on_the_card(Mode::Ordered, |host| {
        Replay::new(host, (Mode::Ordered, AS_RUN), (&meshes, 0), 43).traced(&records)
    }) else {
        return;
    };
    let found = outcome.unwrap_or_else(|why| panic!("the trace's replay failed: {why}"));
    eprintln!(
        "trace {} ({} records): {found:?}",
        path.display(),
        records.len()
    );
    assert_eq!(
        (found.unbuilt_reads, found.named_before_built),
        (0, 0),
        "{found:?}"
    );
}
