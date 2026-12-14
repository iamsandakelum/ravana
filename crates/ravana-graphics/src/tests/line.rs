//! Spec 08 cases 8.16 to 8.20: the line's rules on a kind of work of the
//! tests' own (waits on a fence, some a landing still to come may meet,
//! waits for a value in memory and runs that write one, runs, a slow run
//! behind a gate, signals, presents, groups that join up to three, some
//! across queues, and submissions still being gathered), with values of
//! their own; the jobs steps take out, told so; when a patient line passes
//! a wait a present stands behind; when the line counts as busy, sending
//! what scratch slots wait for; where its thread's time and the card's
//! gaps go when its gaps are counted, its mixed parks split by what their
//! first entries stand at and its stands by what freed them; the relay's
//! wake, which never waits for the line's lock; and what may not wait
//! under that lock.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::queue::line::{Doing, LineWork, Park, Standing, SubmitLine};

/// The mark the next batch with a submission takes.
static MARK_NOW: AtomicU64 = AtomicU64::new(0);

/// The mark a wait that goes now raises its queue's floor to.
static MARK_LATER: AtomicU64 = AtomicU64::new(0);

/// A test's fence.
type Fence = Arc<AtomicU64>;

/// The start of the name of a group that takes its time taking along.
const LAGGING: &str = "lagging";

/// How long such a group takes to take along what follows it.
const TAKING: Duration = Duration::from_millis(150);

/// What a test's work did: names in the order they ran, the marks
/// submissions were told, and the waits passed by force.
#[derive(Debug, Default)]
struct Record {
    /// Names, in the order they ran.
    ran: Mutex<Vec<String>>,
    /// `name@mark` for each submission told its mark.
    marks: Mutex<Vec<String>>,
    /// Waits passed by force.
    forced: AtomicUsize,
    /// Names of the jobs steps took out, in order.
    taken: Mutex<Vec<String>>,
}

impl Record {
    /// The names that ran.
    fn ran(&self) -> Vec<String> {
        self.ran
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The names of the jobs steps took out.
    fn taken(&self) -> Vec<String> {
        self.taken
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The marks submissions were told.
    fn marks(&self) -> Vec<String> {
        self.marks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Notes that `name` ran.
    fn note(&self, name: String) {
        self.ran
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(name);
    }
}

/// A gate a slow run waits behind: whether it is running, whether it is
/// open.
#[derive(Debug, Default)]
struct Gate {
    /// Running, open.
    state: Mutex<(bool, bool)>,
    /// Wakes the run when the gate opens.
    opened: Condvar,
}

/// The tests' work.
#[derive(Debug)]
enum Fake {
    /// A wait for `fence` to reach a value.
    Wait(Fence, u64, Arc<Record>),
    /// A wait for `fence` to reach a value that a landing still to come
    /// may meet while the flag holds.
    Landing(Fence, u64, Arc<AtomicBool>, Arc<Record>),
    /// A run that takes nothing along, and the mark it was told.
    Run(String, Arc<Record>, Option<u64>),
    /// A run that waits behind a gate.
    Slow(String, Arc<Record>, Arc<Gate>),
    /// A signal of a fence to a value.
    Signal(Fence, u64, Arc<Record>),
    /// A present.
    Present(String, Arc<Record>),
    /// Runs joined, the signals they took along to set after, the mark
    /// they were told, and whether the group joins other queues' first
    /// entries.
    Group(
        Vec<String>,
        Vec<(Fence, u64)>,
        Arc<Record>,
        Option<u64>,
        bool,
    ),
    /// A submission whose parts are known once its fence reaches 1, as a
    /// submission's lists are gathered: its parts.
    Gathering(Fence, Vec<Fake>),
    /// A wait for a value in memory, here a fence, to reach a value, which
    /// parks the line for its writer.
    Value(Fence, u64, Arc<Record>),
    /// A run that writes a value into memory, here a fence, as it runs.
    Writer(String, Fence, u64, Arc<Record>),
}

/// What the tests' work stands at: a fence reaching a value, the flag
/// that holds while a landing still to come may meet it, and why the line
/// parks at it.
#[derive(Debug, Clone)]
struct Reaches(Fence, u64, Option<Arc<AtomicBool>>, Park);

impl LineWork for Fake {
    type Condition = Reaches;

    fn condition(&self) -> Option<Reaches> {
        match self {
            Self::Wait(fence, value, _) => {
                Some(Reaches(Arc::clone(fence), *value, None, Park::Fence))
            }
            Self::Landing(fence, value, landing, _) => Some(Reaches(
                Arc::clone(fence),
                *value,
                Some(Arc::clone(landing)),
                Park::Landing,
            )),
            Self::Gathering(fence, _) => Some(Reaches(Arc::clone(fence), 1, None, Park::Gathering)),
            Self::Value(fence, value, _) => {
                Some(Reaches(Arc::clone(fence), *value, None, Park::Writer))
            }
            _ => None,
        }
    }

    fn is_met(condition: &Reaches) -> bool {
        condition.0.load(Ordering::Acquire) >= condition.1
    }

    fn parks_at(condition: &Reaches) -> Park {
        condition.3
    }

    fn brings(&self, condition: &Reaches) -> bool {
        match self {
            Self::Writer(_, fence, value, _) | Self::Signal(fence, value, _) => {
                Arc::ptr_eq(fence, &condition.0) && *value >= condition.1
            }
            Self::Gathering(gathered, parts) => {
                gathered.load(Ordering::Acquire) >= 1
                    && parts.iter().any(|part| part.brings(condition))
            }
            _ => false,
        }
    }

    fn lands(condition: &Reaches) -> bool {
        condition
            .2
            .as_ref()
            .is_some_and(|landing| landing.load(Ordering::Acquire))
    }

    fn is_present(&self) -> bool {
        matches!(self, Self::Present(..))
    }

    fn is_submission(&self) -> bool {
        matches!(
            self,
            Self::Run(..)
                | Self::Slow(..)
                | Self::Group(..)
                | Self::Gathering(..)
                | Self::Writer(..)
        )
    }

    fn is_placeholder(&self) -> bool {
        matches!(self, Self::Gathering(..))
    }

    fn expand(self) -> Vec<Self> {
        match self {
            Self::Gathering(_, parts) => parts,
            other => vec![other],
        }
    }

    fn take_along(&mut self, next: Self) -> Result<bool, Self> {
        let Self::Group(names, signals, _, _, _) = self else {
            return Err(next);
        };
        if names.iter().any(|name| name.starts_with(LAGGING)) {
            std::thread::sleep(TAKING);
        }
        match next {
            Self::Wait(fence, value, record) => {
                let signalled = signals
                    .iter()
                    .any(|(set, to)| Arc::ptr_eq(set, &fence) && *to >= value);
                if fence.load(Ordering::Acquire) >= value || signalled {
                    Ok(false)
                } else {
                    Err(Self::Wait(fence, value, record))
                }
            }
            Self::Signal(fence, value, _) => {
                signals.push((fence, value));
                Ok(false)
            }
            Self::Group(more, more_signals, record, mark, _) if names.len() + more.len() <= 3 => {
                names.extend(more);
                signals.extend(more_signals);
                drop((record, mark));
                Ok(true)
            }
            other => Err(other),
        }
    }

    fn run(self, forced: bool) {
        match self {
            Self::Wait(_, _, record)
            | Self::Landing(_, _, _, record)
            | Self::Value(_, _, record) => {
                if forced {
                    record.forced.fetch_add(1, Ordering::AcqRel);
                }
            }
            Self::Writer(name, fence, value, record) => {
                fence.fetch_max(value, Ordering::AcqRel);
                record.note(name);
            }
            Self::Run(name, record, mark) => finish(&record, name, mark),
            Self::Slow(name, record, gate) => {
                let mut state = gate.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.0 = true;
                while !state.1 {
                    state = gate
                        .opened
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                drop(state);
                record.note(name);
            }
            Self::Signal(fence, value, record) => {
                fence.store(value, Ordering::Release);
                record.note(format!("signal {value}"));
            }
            Self::Present(name, record) => record.note(name),
            Self::Group(names, signals, record, mark, _) => {
                finish(&record, names.join("+"), mark);
                for (fence, value) in signals {
                    fence.fetch_max(value, Ordering::AcqRel);
                }
            }
            Self::Gathering(_, parts) => {
                for part in parts {
                    part.run(forced);
                }
            }
        }
    }

    fn joins_queues(&self) -> bool {
        matches!(self, Self::Group(.., true))
    }

    fn mark_now() -> u64 {
        MARK_NOW.load(Ordering::Acquire)
    }

    fn mark_later() -> u64 {
        MARK_LATER.load(Ordering::Acquire)
    }

    fn marked(&mut self, mark: u64) {
        if let Self::Run(_, _, told) | Self::Group(_, _, _, told, _) = self {
            *told = Some(mark);
        }
    }

    fn taken_out(&mut self) {
        let (name, record) = match self {
            Self::Wait(_, _, record)
            | Self::Landing(_, _, _, record)
            | Self::Value(_, _, record) => (String::from("wait"), record),
            Self::Signal(_, value, record) => (format!("signal {value}"), record),
            Self::Run(name, record, _)
            | Self::Slow(name, record, _)
            | Self::Present(name, record)
            | Self::Writer(name, _, _, record) => (name.clone(), record),
            Self::Group(names, _, record, _, _) => (names.join("+"), record),
            Self::Gathering(..) => return,
        };
        record
            .taken
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(name);
    }
}

/// Notes that `name` ran, with the mark it was told.
fn finish(record: &Record, name: String, mark: Option<u64>) {
    if let Some(mark) = mark {
        record
            .marks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("{name}@{mark}"));
    }
    record.note(name);
}

/// A run named `name`.
fn run(name: &str, record: &Arc<Record>) -> Fake {
    Fake::Run(name.to_owned(), Arc::clone(record), None)
}

/// A group named `name`.
fn group(name: &str, record: &Arc<Record>) -> Fake {
    Fake::Group(
        vec![name.to_owned()],
        Vec::new(),
        Arc::clone(record),
        None,
        false,
    )
}

/// A group named `name` that joins other queues' first entries.
fn wide(name: &str, record: &Arc<Record>) -> Fake {
    Fake::Group(
        vec![name.to_owned()],
        Vec::new(),
        Arc::clone(record),
        None,
        true,
    )
}

/// A wait for `fence` to reach `value`.
fn wait(fence: &Fence, value: u64, record: &Arc<Record>) -> Fake {
    Fake::Wait(Arc::clone(fence), value, Arc::clone(record))
}

/// A wait for `fence` to reach `value` that a landing still to come may
/// meet while `flying` holds.
fn landing(fence: &Fence, value: u64, flying: &Arc<AtomicBool>, record: &Arc<Record>) -> Fake {
    Fake::Landing(
        Arc::clone(fence),
        value,
        Arc::clone(flying),
        Arc::clone(record),
    )
}

/// A wait for the memory `fence` stands for to reach `value`.
fn value(fence: &Fence, value: u64, record: &Arc<Record>) -> Fake {
    Fake::Value(Arc::clone(fence), value, Arc::clone(record))
}

/// A run named `name` that writes `value` into the memory `fence` stands
/// for.
fn writer(name: &str, fence: &Fence, value: u64, record: &Arc<Record>) -> Fake {
    Fake::Writer(
        name.to_owned(),
        Arc::clone(fence),
        value,
        Arc::clone(record),
    )
}

/// A signal of `fence` to `value`.
fn signal(fence: &Fence, value: u64, record: &Arc<Record>) -> Fake {
    Fake::Signal(Arc::clone(fence), value, Arc::clone(record))
}

/// A present named `name`.
fn present(name: &str, record: &Arc<Record>) -> Fake {
    Fake::Present(name.to_owned(), Arc::clone(record))
}

/// A line that passes waits by force, a record and a fence at 0.
fn parts() -> (SubmitLine<Fake>, Arc<Record>, Fence) {
    (
        SubmitLine::new(true),
        Arc::new(Record::default()),
        Fence::default(),
    )
}

/// A line patient for `patience`, a record and a fence at 0.
fn patient(patience: Duration) -> (SubmitLine<Fake>, Arc<Record>, Fence) {
    (
        SubmitLine::new(true).patient(Some(patience)),
        Arc::new(Record::default()),
        Fence::default(),
    )
}

/// Looks as far as the line goes now.
fn look(line: &SubmitLine<Fake>) {
    line.look(line.limit());
}

/// Case 8.16: a batch with a submission takes one mark when it is put; a
/// wait that goes raises its queue's floor to the later mark; a
/// submission is told the highest of its marks, those of what it took
/// along, and its queue's floor; a present is told none.
#[test]
fn marks_follow_the_floor() {
    let (line, record, fence) = parts();
    MARK_NOW.store(11, Ordering::Release);
    line.put(4, vec![run("p", &record)]);
    MARK_NOW.store(12, Ordering::Release);
    line.put(4, vec![wait(&fence, 1, &record), run("q", &record)]);
    look(&line);
    assert_eq!(record.ran(), ["p"]);
    MARK_LATER.store(15, Ordering::Release);
    fence.store(1, Ordering::Release);
    look(&line);
    MARK_NOW.store(13, Ordering::Release);
    line.put(5, vec![run("r", &record)]);
    MARK_NOW.store(2, Ordering::Release);
    line.put(4, vec![run("s", &record)]);
    look(&line);
    MARK_NOW.store(20, Ordering::Release);
    MARK_LATER.store(22, Ordering::Release);
    let batch = vec![
        group("u", &record),
        wait(&fence, 1, &record),
        group("v", &record),
    ];
    line.put(6, batch);
    line.put(6, vec![present("shown", &record)]);
    look(&line);
    assert_eq!(record.ran(), ["p", "q", "r", "s", "u+v", "shown"]);
    assert_eq!(record.marks(), ["p@11", "q@15", "r@13", "s@15", "u+v@22"]);
}

/// Each job a step takes out of the line is told so before anything is
/// taken along into it, a wait and a present too; a job taken along is
/// not, and a submission still gathering only through the parts it is
/// turned into.
#[test]
fn steps_tell_the_jobs_they_take_out() {
    let (line, record, fence) = parts();
    let gathered = Fence::default();
    line.put(1, vec![wait(&fence, 1, &record), group("a", &record)]);
    line.put(1, vec![group("b", &record)]);
    let becomes = vec![run("c", &record)];
    line.put(2, vec![Fake::Gathering(Arc::clone(&gathered), becomes)]);
    line.put(3, vec![present("shown", &record)]);
    fence.store(1, Ordering::Release);
    gathered.store(1, Ordering::Release);
    look(&line);
    assert_eq!(record.ran(), ["a+b", "c", "shown"]);
    assert_eq!(record.taken(), ["wait", "a", "c", "shown"]);
}

/// Case 8.17: a signal put behind a queue with work in the line keeps its
/// place, its action left alone, and frees another queue's wait in order;
/// put behind an idle queue, its action runs at once.
#[test]
fn signals_keep_their_place() {
    let (line, record, fence) = parts();
    let actions = AtomicUsize::new(0);
    line.put(8, vec![wait(&fence, 1, &record), run("blend", &record)]);
    line.put(7, vec![run("pass 1", &record)]);
    line.put_behind(7, signal(&fence, 1, &record), false, || {
        actions.fetch_add(1, Ordering::AcqRel);
    });
    line.put(7, vec![run("pass 2", &record)]);
    look(&line);
    assert_eq!(record.ran(), ["pass 1", "signal 1", "blend", "pass 2"]);
    assert_eq!(fence.load(Ordering::Acquire), 1);
    assert_eq!(actions.load(Ordering::Acquire), 0);
    line.put_behind(7, signal(&fence, 2, &record), false, || {
        actions.fetch_add(1, Ordering::AcqRel);
    });
    assert_eq!(actions.load(Ordering::Acquire), 1);
    assert_eq!(line.counts(), (0, 0, 0));
}

/// Case 8.18: a submission takes along what follows it of its queue (met
/// waits, signals, waits a signal it took meets, runs up to the group's
/// size); a wait nothing meets is passed by force while a present waits;
/// work put after the look's limit waits for the next look; the counts
/// come back to nothing.
#[test]
fn submissions_join_what_follows() {
    let (line, record, fence) = parts();
    let first = vec![
        group("a", &record),
        wait(&fence, 0, &record),
        group("b", &record),
    ];
    line.put(1, first);
    let other = vec![
        group("other", &record),
        wait(&fence, 1, &record),
        group("behind", &record),
    ];
    line.put(2, other);
    let more = vec![
        signal(&fence, 1, &record),
        wait(&fence, 1, &record),
        group("c", &record),
        group("d", &record),
    ];
    line.put(1, more);
    let last = vec![
        wait(&fence, 9, &record),
        group("held", &record),
        present("present", &record),
        group("next frame", &record),
    ];
    line.put(1, last);
    let limit = line.limit();
    line.put(1, vec![group("later", &record)]);
    line.look(limit);
    let order = [
        "a+b+c",
        "other+behind",
        "d",
        "held",
        "present",
        "next frame",
    ];
    assert_eq!(record.ran(), order);
    assert_eq!(record.forced.load(Ordering::Acquire), 1);
    look(&line);
    assert_eq!(record.ran().last().map(String::as_str), Some("later"));
    assert_eq!(line.counts(), (0, 0, 0));
}

/// Case 8.19: a wait nothing meets holds its own queue and no other; with
/// a present in the line it is passed by force once; a later wait stays
/// until its fence is reached, with no more forcing.
#[test]
fn a_wait_holds_its_own_queue() {
    let (line, record, fence) = parts();
    line.put(2, vec![wait(&fence, 9, &record), run("held", &record)]);
    line.put(1, vec![run("draw", &record)]);
    look(&line);
    assert_eq!(record.ran(), ["draw"]);
    line.put(
        1,
        vec![present("present", &record), run("next frame", &record)],
    );
    line.put(
        2,
        vec![wait(&fence, 10, &record), run("held again", &record)],
    );
    look(&line);
    assert_eq!(record.ran(), ["draw", "held", "present", "next frame"]);
    assert_eq!(record.forced.load(Ordering::Acquire), 1);
    fence.store(10, Ordering::Release);
    look(&line);
    assert_eq!(record.ran().last().map(String::as_str), Some("held again"));
    assert_eq!(record.forced.load(Ordering::Acquire), 1);
    assert_eq!(line.counts(), (0, 0, 0));
}

/// A patient line never passes a wait a landing still to come may meet,
/// however long a present stands behind it, even with no time to spare:
/// the wait goes once the landing meets it, the present behind it, with
/// nothing forced; a wait the landing leaves unmet is passed by force at
/// the next look, and its present goes. A line that is not patient passes
/// such a wait at once.
#[test]
fn a_patient_line_leaves_a_wait_to_its_landing() {
    let (line, record, fence) = patient(Duration::ZERO);
    let flying = Arc::new(AtomicBool::new(true));
    line.put(
        2,
        vec![landing(&fence, 5, &flying, &record), run("held", &record)],
    );
    line.put(1, vec![run("draw", &record), present("present", &record)]);
    look(&line);
    std::thread::sleep(Duration::from_millis(5));
    look(&line);
    let in_the_air = (record.ran(), record.forced.load(Ordering::Acquire));
    fence.store(5, Ordering::Release);
    flying.store(false, Ordering::Release);
    look(&line);
    let met = (record.ran(), record.forced.load(Ordering::Acquire));
    flying.store(true, Ordering::Release);
    line.put(
        2,
        vec![
            landing(&fence, 9, &flying, &record),
            run("held again", &record),
        ],
    );
    line.put(1, vec![present("present 2", &record)]);
    look(&line);
    let again = record.ran().len();
    flying.store(false, Ordering::Release);
    look(&line);
    assert_eq!(in_the_air, (vec![String::from("draw")], 0));
    assert_eq!(
        met,
        (
            vec![
                String::from("draw"),
                String::from("held"),
                String::from("present")
            ],
            0
        )
    );
    assert_eq!(again, 3);
    assert_eq!(
        record.ran(),
        ["draw", "held", "present", "held again", "present 2"]
    );
    assert_eq!(record.forced.load(Ordering::Acquire), 1);
    assert_eq!(line.counts(), (0, 0, 0));
    let (hasty, record, fence) = parts();
    let flying = Arc::new(AtomicBool::new(true));
    hasty.put(
        2,
        vec![landing(&fence, 5, &flying, &record), run("held", &record)],
    );
    hasty.put(1, vec![present("present", &record)]);
    look(&hasty);
    assert_eq!(record.ran(), ["held", "present"]);
    assert_eq!(record.forced.load(Ordering::Acquire), 1);
}

/// A patient line holds a present behind a wait nothing meets for as long
/// as its patience lasts, here longer than any test: looks leave the wait,
/// the frame's work before the present goes, and so does another queue's
/// work put meanwhile; once the processor stores the value the wait goes
/// with nothing forced, the present and the next frame behind it.
#[test]
fn a_patient_line_holds_a_present_behind_a_wait_while_other_work_goes() {
    let (line, record, fence) = patient(Duration::from_secs(600));
    line.put(2, vec![wait(&fence, 9, &record), run("held", &record)]);
    let frame = vec![
        run("draw", &record),
        present("present", &record),
        run("next frame", &record),
    ];
    line.put(1, frame);
    look(&line);
    line.put(3, vec![run("async", &record)]);
    look(&line);
    std::thread::sleep(Duration::from_millis(5));
    look(&line);
    let standing = (record.ran(), line.counts());
    fence.store(9, Ordering::Release);
    look(&line);
    assert_eq!(
        standing,
        (vec![String::from("draw"), String::from("async")], (1, 2, 4))
    );
    assert_eq!(
        record.ran(),
        ["draw", "async", "held", "present", "next frame"]
    );
    assert_eq!(record.forced.load(Ordering::Acquire), 0);
    assert_eq!(line.counts(), (0, 0, 0));
}

/// A patient line passes a wait nothing meets once it has stood for the
/// patience with a present behind it, counted from the first look that
/// found nothing else free: that look leaves it, and work another queue
/// puts every half patience, going meanwhile, does not begin the stand
/// anew, so the wait is passed by force at the first look once the
/// patience has run, by the second such work at the latest, the present
/// and the next frame going behind it.
#[test]
fn a_patient_line_passes_a_wait_once_it_has_stood_the_patience() {
    let patience = Duration::from_millis(100);
    let (line, record, fence) = patient(patience);
    line.put(2, vec![wait(&fence, 9, &record), run("held", &record)]);
    let frame = vec![
        run("draw", &record),
        present("present", &record),
        run("next frame", &record),
    ];
    line.put(1, frame);
    look(&line);
    let begun = record.ran();
    let mut steady = 0;
    while steady < 8 && !record.ran().iter().any(|name| name == "held") {
        std::thread::sleep(patience / 2);
        line.put(3, vec![run(&format!("async {steady}"), &record)]);
        look(&line);
        steady += 1;
    }
    let expected: Vec<String> = std::iter::once(String::from("draw"))
        .chain((0..steady).map(|work| format!("async {work}")))
        .chain(["held", "present", "next frame"].map(String::from))
        .collect();
    assert_eq!(begun, ["draw"]);
    assert!(
        (1..=2).contains(&steady),
        "passed after {steady} works of another queue"
    );
    assert_eq!(record.ran(), expected);
    assert_eq!(record.forced.load(Ordering::Acquire), 1);
    assert_eq!(line.counts(), (0, 0, 0));
}

/// A patient line gives each wait a stand of its own, the parts of a
/// translation sharing their number among them: once the first of two
/// waits a translation became has stood the patience and is passed, the
/// second, standing next, is left at that look and the one after, and is
/// passed only once it has stood the patience itself.
#[test]
fn each_wait_of_a_translation_stands_the_patience() {
    let patience = Duration::from_millis(100);
    let (line, record, fence) = patient(patience);
    let gathered = Fence::default();
    let parts = vec![
        wait(&fence, 5, &record),
        run("first", &record),
        wait(&fence, 9, &record),
        run("second", &record),
    ];
    line.put(2, vec![Fake::Gathering(Arc::clone(&gathered), parts)]);
    line.put(1, vec![present("present", &record)]);
    gathered.store(1, Ordering::Release);
    look(&line);
    let begun = record.ran();
    std::thread::sleep(patience);
    look(&line);
    let first = (record.ran(), record.forced.load(Ordering::Acquire));
    look(&line);
    let second = record.ran();
    std::thread::sleep(patience);
    look(&line);
    assert_eq!(begun, Vec::<String>::new());
    assert_eq!(first, (vec![String::from("first")], 1));
    assert_eq!(second, ["first"]);
    assert_eq!(record.ran(), ["first", "second", "present"]);
    assert_eq!(record.forced.load(Ordering::Acquire), 2);
    assert_eq!(line.counts(), (0, 0, 0));
}

/// Served by its thread, a patient line holds a present behind a wait for
/// a value the processor stores only after the present was put, as the
/// game's processor stores a value its frame's lists wait for, at times
/// once the line has come to the wait: the store frees the wait with
/// nothing forced and the present goes after it; a value never stored is
/// passed by force once the wait has stood for the patience.
#[test]
fn a_patient_line_waits_for_a_value_stored_after_the_present() {
    let patience = Duration::from_secs(1);
    let line = Arc::new(SubmitLine::new(true).patient(Some(patience)));
    let (record, fence) = (Arc::new(Record::default()), Fence::default());
    let server = Arc::clone(&line);
    std::thread::spawn(move || server.serve());
    let frame = vec![
        wait(&fence, 1, &record),
        run("frame 1", &record),
        present("present 1", &record),
    ];
    line.put(1, frame);
    std::thread::sleep(Duration::from_millis(30));
    let before = record.ran();
    fence.store(1, Ordering::Release);
    within(Duration::from_secs(5), || record.ran().len() == 2);
    let stored = record.forced.load(Ordering::Acquire);
    let began = Instant::now();
    let frame = vec![
        wait(&fence, 2, &record),
        run("frame 2", &record),
        present("present 2", &record),
    ];
    line.put(1, frame);
    within(Duration::from_secs(5), || record.ran().len() == 4);
    let stood = began.elapsed();
    assert_eq!(before, Vec::<String>::new());
    assert_eq!(stored, 0);
    assert!(stood >= patience, "passed after {stood:?}");
    assert_eq!(
        record.ran(),
        ["frame 1", "present 1", "frame 2", "present 2"]
    );
    assert_eq!(record.forced.load(Ordering::Acquire), 1);
}

/// Waits until `done` holds, for a second at the most.
fn within_a_second(done: impl Fn() -> bool) {
    within(Duration::from_secs(1), done);
}

/// Waits until `done` holds, for `most` at the most.
fn within(most: Duration, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < most, "not within {most:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Case 8.20, with the serving thread: waiting for at most one present
/// returns at once while one is in the line, and after a second one only
/// once the first was done; a drain returns once everything free has run;
/// room is given while the line stands at a wait; a fence the processor
/// sets is seen within the line's re-look.
#[test]
fn the_serving_thread() {
    let line = Arc::new(SubmitLine::new(true));
    let (record, fence, gate) = (
        Arc::new(Record::default()),
        Fence::default(),
        Arc::new(Gate::default()),
    );
    let server = Arc::clone(&line);
    std::thread::spawn(move || server.serve());
    let slow = Fake::Slow(String::from("slow"), Arc::clone(&record), Arc::clone(&gate));
    line.put(3, vec![slow]);
    line.put_behind(3, signal(&fence, 1, &record), false, || {});
    line.put(3, vec![present("present 1", &record)]);
    line.wait_for_presents(1);
    assert_eq!(fence.load(Ordering::Acquire), 0);
    assert_eq!(record.ran().len(), 0);
    within_a_second(|| gate.state.lock().unwrap_or_else(PoisonError::into_inner).0);
    line.put(3, vec![run("second", &record)]);
    line.put(3, vec![present("present 2", &record)]);
    let opener = Arc::clone(&gate);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        opener
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1 = true;
        opener.opened.notify_all();
    });
    line.wait_for_presents(1);
    assert_eq!(fence.load(Ordering::Acquire), 1);
    line.drain();
    let order = ["slow", "signal 1", "present 1", "second", "present 2"];
    assert_eq!(record.ran(), order);
    line.put(
        3,
        vec![wait(&fence, 5, &record), run("after the wait", &record)],
    );
    line.drain();
    assert_eq!(record.ran().len(), 5);
    line.wait_for_room(0);
    fence.store(5, Ordering::Release);
    within_a_second(|| record.ran().len() == 6);
    assert_eq!(record.ran()[5], "after the wait");
}

/// A group taking its time to take along what follows it does so with the
/// line's lock let go: work put on another queue meanwhile goes in at once,
/// and the group still runs with what it took.
#[test]
fn taking_along_lets_the_line_be_put_to() {
    let (line, record, _) = parts();
    line.put(
        1,
        vec![group("lagging-a", &record), group("lagging-b", &record)],
    );
    let line = Arc::new(line);
    let serving = {
        let line = Arc::clone(&line);
        std::thread::spawn(move || look(&line))
    };
    std::thread::sleep(Duration::from_millis(40));
    let began = Instant::now();
    line.put(2, vec![group("free", &record)]);
    let waited = began.elapsed();
    assert!(serving.join().is_ok());
    assert!(waited < TAKING / 2, "the put waited {waited:?}");
    look(&line);
    assert_eq!(record.ran(), ["lagging-a+lagging-b", "free"]);
}

/// The line is busy, so takes of scratch slots wait for what it sends,
/// from a step that finds work until a look finds nothing more: while a
/// slow run behind a gate is done, and neither once the look is over nor
/// while all it holds stands at a fence that is not there.
#[test]
fn busy_from_free_work_until_none_is_left() {
    let (line, record, fence) = parts();
    let gate = Arc::new(Gate::default());
    let slow = Fake::Slow(String::from("slow"), Arc::clone(&record), Arc::clone(&gate));
    line.put(1, vec![slow]);
    let idle_at_first = !line.busy();
    let line = Arc::new(line);
    let looking = {
        let line = Arc::clone(&line);
        std::thread::spawn(move || look(&line))
    };
    within_a_second(|| gate.state.lock().unwrap_or_else(PoisonError::into_inner).0);
    let working = line.busy();
    gate.state.lock().unwrap_or_else(PoisonError::into_inner).1 = true;
    gate.opened.notify_all();
    assert!(looking.join().is_ok());
    let done = !line.busy();
    line.put(1, vec![wait(&fence, 1, &record), run("held", &record)]);
    look(&line);
    let standing = !line.busy();
    assert!(idle_at_first && working && done && standing);
    assert_eq!(record.ran(), ["slow"]);
}

/// Joins across queues: a submission that joins other queues takes along,
/// after what follows it of its own queue, the first entries of other
/// queues that are free submissions, in the line's order and up to its
/// group's size, a queue's next entry offered once its first is taken; a
/// queue whose first entry is a wait is passed over and held as before; a
/// submission that does not join other queues takes none of theirs.
#[test]
fn submissions_join_heads_of_other_queues() {
    for (joins, order) in [
        (true, vec!["a+b+c", "d", "held"]),
        (false, vec!["a", "b+c", "d", "held"]),
    ] {
        let (line, record, fence) = parts();
        let first = if joins {
            wide("a", &record)
        } else {
            group("a", &record)
        };
        line.put(1, vec![first]);
        line.put(2, vec![wait(&fence, 9, &record), group("held", &record)]);
        line.put(3, vec![group("b", &record), group("c", &record)]);
        line.put(4, vec![group("d", &record)]);
        look(&line);
        assert_eq!(line.counts(), (0, 1, 2));
        fence.store(9, Ordering::Release);
        look(&line);
        assert_eq!(record.ran(), order);
        assert_eq!(record.forced.load(Ordering::Acquire), 0);
        assert_eq!(line.counts(), (0, 0, 0));
    }
}

/// Joins across queues stop at the first present in the line: what was
/// given after it, the next frame's, waits behind the present.
#[test]
fn joins_across_queues_stop_at_a_present() {
    let (line, record, _) = parts();
    line.put(1, vec![wide("a", &record)]);
    line.put(2, vec![group("b", &record)]);
    line.put(3, vec![present("shown", &record)]);
    line.put(2, vec![group("next", &record)]);
    line.put(4, vec![group("later", &record)]);
    look(&line);
    assert_eq!(record.ran(), ["a+b", "shown", "next", "later"]);
    assert_eq!(line.counts(), (0, 0, 0));
}

/// A queue whose first entry a group took along counts as being done until
/// the group is: a signal put behind that queue while the group takes it
/// along goes into the line behind the group, its action left alone, and is
/// set once the group has run.
#[test]
fn a_signal_behind_a_queue_taken_along_waits_for_the_group() {
    let (line, record, fence) = parts();
    line.put(1, vec![wide("lagging-a", &record)]);
    line.put(2, vec![group("b", &record)]);
    let line = Arc::new(line);
    let serving = {
        let line = Arc::clone(&line);
        std::thread::spawn(move || look(&line))
    };
    std::thread::sleep(Duration::from_millis(40));
    let actions = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&actions);
    line.put_behind(2, signal(&fence, 1, &record), false, move || {
        counted.fetch_add(1, Ordering::AcqRel);
    });
    assert!(serving.join().is_ok());
    look(&line);
    assert_eq!(actions.load(Ordering::Acquire), 0);
    assert_eq!(record.ran(), ["lagging-a+b", "signal 1"]);
    assert_eq!(fence.load(Ordering::Acquire), 1);
    assert_eq!(line.counts(), (0, 0, 0));
}

/// Two queues signalling each other's waits, each group joining the other
/// queue's free first entries, served by the line's thread: every run is
/// done once, in an order the fences allow, with nothing passed by force
/// and no stall.
#[test]
fn queues_signalling_each_other_finish_with_joins_across() {
    let line = Arc::new(SubmitLine::new(true));
    let record = Arc::new(Record::default());
    let (one, two) = (Fence::default(), Fence::default());
    line.put(
        1,
        vec![
            wide("a1", &record),
            signal(&one, 1, &record),
            wait(&two, 1, &record),
            wide("a2", &record),
        ],
    );
    line.put(
        2,
        vec![
            wide("b1", &record),
            wait(&one, 1, &record),
            signal(&two, 1, &record),
            wide("b2", &record),
        ],
    );
    let server = Arc::clone(&line);
    std::thread::spawn(move || server.serve());
    line.wake();
    within_a_second(|| record.ran().len() == 3);
    line.drain();
    assert_eq!(record.ran(), ["a1+b1", "signal 1", "a2+b2"]);
    assert_eq!(record.forced.load(Ordering::Acquire), 0);
    assert_eq!(
        (one.load(Ordering::Acquire), two.load(Ordering::Acquire)),
        (1, 1)
    );
    assert_eq!(line.counts(), (0, 0, 0));
}

/// A group joining other queues turns another queue's first entry that is
/// a submission gathered by now into its parts and takes them along; one
/// still gathering is passed over, holds its own queue alone, and runs once
/// gathered.
#[test]
fn joins_across_queues_take_gathered_submissions() {
    let (line, record, fence) = parts();
    let gathered = Fence::default();
    gathered.store(1, Ordering::Release);
    line.put(1, vec![wide("a", &record)]);
    line.put(
        2,
        vec![Fake::Gathering(
            Arc::clone(&gathered),
            vec![group("b", &record)],
        )],
    );
    line.put(
        3,
        vec![Fake::Gathering(
            Arc::clone(&fence),
            vec![group("c", &record)],
        )],
    );
    look(&line);
    assert_eq!(record.ran(), ["a+b"]);
    assert_eq!(line.counts(), (0, 1, 1));
    fence.store(1, Ordering::Release);
    look(&line);
    assert_eq!(record.ran(), ["a+b", "c"]);
    assert_eq!(line.counts(), (0, 0, 0));
}

/// The microseconds `gaps` split into the bin of `doing`.
fn spent(split: &[u64], doing: Doing) -> u64 {
    split.get(doing.slot()).copied().unwrap_or(0)
}

/// With its gaps counted, the serving thread's time goes by what it does:
/// parked while a submission is gathered, at a fence, at both at once and
/// with nothing in the line, each by its reason; waits that ran out their
/// relook are counted, and the looks after them that found work, what the
/// processor set with no ask; asks that wake it are counted with their
/// time; and a gap of the card's opened and closed meanwhile is counted
/// once, its length split by what the thread did in it, here parked with
/// nothing in the line.
#[test]
fn gaps_split_the_serving_threads_time() {
    let line = Arc::new(SubmitLine::new(true).measured(true));
    let (record, fence, gathered) = (
        Arc::new(Record::default()),
        Fence::default(),
        Fence::default(),
    );
    let server = Arc::clone(&line);
    std::thread::spawn(move || server.serve());
    let pause = Duration::from_millis(25);
    let parts = vec![run("gathered", &record)];
    line.put(2, vec![Fake::Gathering(Arc::clone(&gathered), parts)]);
    std::thread::sleep(pause);
    line.put(1, vec![wait(&fence, 1, &record), run("held", &record)]);
    std::thread::sleep(pause);
    gathered.store(1, Ordering::Release);
    within_a_second(|| record.ran().len() == 1);
    std::thread::sleep(pause);
    fence.store(1, Ordering::Release);
    within_a_second(|| record.ran().len() == 2);
    std::thread::sleep(pause);
    line.card_idle();
    std::thread::sleep(pause);
    line.card_fed();
    line.card_fed();
    line.put(3, vec![run("last", &record)]);
    within_a_second(|| record.ran().len() == 3);
    let gaps = line.take_gaps();
    assert_eq!(record.ran(), ["gathered", "held", "last"]);
    let least = 5_000;
    for park in [Park::Gathering, Park::Mixed, Park::Fence, Park::Empty] {
        let parked = spent(&gaps.line, Doing::Parked(park));
        assert!(parked >= least, "{park:?} {parked} {gaps:?}");
    }
    assert!(gaps.relooks >= 2 && gaps.relooks_found >= 2, "{gaps:?}");
    assert!(gaps.wakes >= 1 && gaps.woken > 0, "{gaps:?}");
    assert_eq!(gaps.gaps, 1, "{gaps:?}");
    let card: u64 = gaps.card.iter().sum();
    assert!(gaps.longest >= 20_000, "{gaps:?}");
    assert!(
        card <= gaps.longest && card + 50 >= gaps.longest,
        "{gaps:?}"
    );
    assert!(
        spent(&gaps.card, Doing::Parked(Park::Empty)) >= 20_000,
        "{gaps:?}"
    );
    let again = line.take_gaps();
    assert_eq!((again.gaps, again.relooks, again.wakes), (0, 0, 0));
}

/// The microseconds of `bins` at `standing`'s place.
fn under(bins: &[u64], standing: Standing) -> u64 {
    bins.get(standing.slot()).copied().unwrap_or(0)
}

/// With its gaps counted, a mixed park is split by what its queues' first
/// entries stand at, each counted with its time: a memory wait whose
/// writer is another queue's submission in the line, behind a fence wait,
/// stands as unsent beside the fence, within a gap of the card's too; one
/// whose writer may be among another queue's lists still being gathered,
/// as ungathered beside the gathering; one nothing in the line writes, as
/// unseen beside another fence wait. Each stand of the line goes to what
/// freed it: the fence met, the gathering done and the processor's store,
/// and the line standing empty to the work put after it, none of it to
/// the waits that came with that work.
#[test]
fn mixed_parks_split_by_what_their_first_entries_stand_at() {
    let line = Arc::new(SubmitLine::new(true).measured(true));
    let record = Arc::new(Record::default());
    let [gate, written, gathered, later, stored, fenced]: [Fence; 6] = Default::default();
    let server = Arc::clone(&line);
    std::thread::spawn(move || server.serve());
    let pause = Duration::from_millis(25);
    let least = 15_000;
    std::thread::sleep(pause * 4);
    line.put(
        2,
        vec![wait(&gate, 1, &record), writer("w", &written, 1, &record)],
    );
    line.put(1, vec![value(&written, 1, &record), run("a", &record)]);
    line.card_idle();
    std::thread::sleep(pause);
    gate.store(1, Ordering::Release);
    within_a_second(|| record.ran().len() == 2);
    line.card_fed();
    let unsent = line.take_gaps();
    let parts = vec![writer("v", &later, 1, &record)];
    line.put(2, vec![Fake::Gathering(Arc::clone(&gathered), parts)]);
    line.put(1, vec![value(&later, 1, &record), run("b", &record)]);
    std::thread::sleep(pause);
    gathered.store(1, Ordering::Release);
    within_a_second(|| record.ran().len() == 4);
    let ungathered = line.take_gaps();
    line.put(3, vec![wait(&fenced, 1, &record), run("c", &record)]);
    line.put(1, vec![value(&stored, 1, &record), run("d", &record)]);
    std::thread::sleep(pause);
    stored.store(1, Ordering::Release);
    within_a_second(|| record.ran().len() == 5);
    fenced.store(1, Ordering::Release);
    within_a_second(|| record.ran().len() == 6);
    let unseen = line.take_gaps();
    assert_eq!(record.ran(), ["w", "a", "v", "b", "d", "c"]);
    let put = crate::queue::line::FREED_BY_PUT;
    for (gaps, stood, beside, freed) in [
        (&unsent, Standing::Unsent, Standing::Fence, Standing::Fence),
        (
            &ungathered,
            Standing::Ungathered,
            Standing::Gathering,
            Standing::Gathering,
        ),
        (&unseen, Standing::Unseen, Standing::Fence, Standing::Unseen),
    ] {
        for standing in [stood, beside] {
            assert!(
                under(&gaps.mixed, standing) >= least,
                "{standing:?} {gaps:?}"
            );
            assert!(
                under(&gaps.mixed_heads, standing) >= 1,
                "{standing:?} {gaps:?}"
            );
        }
        let others = Standing::ALL
            .into_iter()
            .filter(|standing| ![stood, beside].contains(standing))
            .map(|standing| under(&gaps.mixed, standing) + under(&gaps.mixed_heads, standing))
            .sum::<u64>();
        assert_eq!(others, 0, "{gaps:?}");
        assert!(under(&gaps.freed, freed) >= least, "{freed:?} {gaps:?}");
        assert_eq!(under(&gaps.freed_count, freed), 1, "{freed:?} {gaps:?}");
        assert!(
            spent(&gaps.line, Doing::Parked(Park::Mixed)) >= least,
            "{gaps:?}"
        );
    }
    assert!(unsent.freed[put] >= 5 * least, "{unsent:?}");
    assert!(
        under(&unsent.freed, Standing::Fence) < 100_000,
        "{unsent:?}"
    );
    assert!(
        under(&unsent.mixed_card, Standing::Unsent) >= least,
        "{unsent:?}"
    );
    assert!(
        under(&unsent.freed_card, Standing::Fence) >= least,
        "{unsent:?}"
    );
    assert_eq!(under(&unseen.freed_count, Standing::Fence), 1, "{unseen:?}");
}

/// A first entry parking the line stands as its park says for a
/// gathering, a landing and a fence; a memory wait for its writer stands
/// as unsent where another queue's submission in the line writes it, else
/// as ungathered where another queue's lists are still being gathered,
/// else as unseen; each standing has a place and a word of its own, and
/// new work put the place after them.
#[test]
fn standings_follow_where_the_writer_is() {
    let of = Standing::of;
    assert_eq!(of(Park::Gathering, (true, true)), Standing::Gathering);
    assert_eq!(of(Park::Landing, (true, false)), Standing::Landing);
    assert_eq!(of(Park::Fence, (true, true)), Standing::Fence);
    assert_eq!(of(Park::Writer, (true, true)), Standing::Unsent);
    assert_eq!(of(Park::Writer, (false, true)), Standing::Ungathered);
    assert_eq!(of(Park::Writer, (false, false)), Standing::Unseen);
    let slots: Vec<usize> = Standing::ALL
        .iter()
        .map(|standing| standing.slot())
        .collect();
    assert_eq!(slots, (0..Standing::ALL.len()).collect::<Vec<_>>());
    let mut words: Vec<&str> = (0..crate::queue::line::FREED)
        .map(Standing::freed_word)
        .collect();
    assert_eq!(words.pop(), Some("put"));
    words.sort_unstable();
    words.dedup();
    assert_eq!(words.len(), Standing::ALL.len());
}

/// A memory wait whose writer is in another queue's submission already
/// gathered but behind that queue's own wait, not yet turned into its
/// parts, stands as unsent; while that submission is still being gathered,
/// as ungathered; with nothing in the line to write it, as unseen. The
/// queue holding the writer stands at its fence.
#[test]
fn a_gathered_writer_not_yet_turned_into_parts_is_unsent() {
    let record = Arc::new(Record::default());
    let [fence, written, done, undone]: [Fence; 4] = Default::default();
    done.store(1, Ordering::Release);
    let stands = |gathered: &Fence| {
        let line = SubmitLine::new(true);
        let parts = vec![writer("w", &written, 1, &record)];
        let gathering = Fake::Gathering(Arc::clone(gathered), parts);
        line.put(2, vec![wait(&fence, 1, &record), gathering]);
        line.put(1, vec![value(&written, 1, &record)]);
        line.standings()
    };
    assert_eq!(stands(&done), [(0, Standing::Fence), (2, Standing::Unsent)]);
    assert_eq!(
        stands(&undone),
        [(0, Standing::Fence), (2, Standing::Ungathered)]
    );
    let line = SubmitLine::new(true);
    line.put(1, vec![value(&written, 1, &record)]);
    assert_eq!(line.standings(), [(0, Standing::Unseen)]);
}

/// Works on the processor for `micros` microseconds, as a list call
/// applied does.
fn busy_for(micros: u64) {
    let until = Instant::now() + Duration::from_micros(micros);
    while Instant::now() < until {
        std::hint::spin_loop();
    }
}

/// A stream of `calls` calls of 8 microseconds each, as a list's applied
/// calls take, handed over to the threads.
fn recorded(calls: u32) -> Arc<crate::list::thin::Stream> {
    let stream = Arc::new(crate::list::thin::Stream::default());
    for _ in 0..calls {
        stream.defer(|| busy_for(8));
    }
    stream
}

/// The median of `values`, sorted in place.
fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or(0.0)
}

/// Bench of a queue's wait for a value another queue's submission writes,
/// that submission's lists still being applied by the threads applying
/// list calls, which hold two lists recorded ahead of any submission for
/// each thread, 250 calls of 8 microseconds each, as a busy frame holds
/// them; the submitted list, 100 such calls, sets what the line's
/// gathering stands at and wakes the line, as a gathering's last list
/// does. Nine rounds with streams taken in the order they came and nine
/// with streams due first, by turns: the medians of the milliseconds from
/// the put to the waiting queue's run, and of the line's stands freed by
/// the gathering; the writer runs before the waiter every round.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(
    clippy::print_stdout,
    clippy::cast_precision_loss,
    reason = "a bench tells its figures, microseconds far below 2^52"
)]
fn a_wait_on_a_submission_gathered_behind_lists_recorded_ahead() {
    let line = Arc::new(SubmitLine::new(true).measured(true));
    let server = Arc::clone(&line);
    std::thread::spawn(move || server.serve());
    let mut waited: [Vec<f64>; 2] = Default::default();
    let mut freed: [Vec<f64>; 2] = Default::default();
    for _ in 0..9 {
        for (slot, due_first) in [false, true].into_iter().enumerate() {
            crate::list::thin::force_due_first(Some(due_first));
            let record = Arc::new(Record::default());
            let [gathered, written]: [Fence; 2] = Default::default();
            let hold = crate::list::thin::hold_every_thread();
            let ahead: Vec<_> = (0..2 * crate::list::thin::threads())
                .map(|_| {
                    let stream = recorded(250);
                    stream.flush();
                    stream
                })
                .collect();
            let submitted = recorded(100);
            let (done, woken) = (Arc::clone(&gathered), Arc::clone(&line));
            submitted.defer_submitted(move || {
                done.store(1, Ordering::Release);
                woken.wake();
            });
            let parts = vec![writer("w", &written, 1, &record)];
            line.put(2, vec![Fake::Gathering(gathered, parts)]);
            line.put(1, vec![value(&written, 1, &record), run("a", &record)]);
            let _ = line.take_gaps();
            let put = Instant::now();
            hold.release();
            within(Duration::from_secs(10), || record.ran().len() == 2);
            let took = put.elapsed().as_secs_f64() * 1_000.0;
            let gaps = line.take_gaps();
            submitted.settle();
            for stream in &ahead {
                stream.settle();
            }
            assert_eq!(record.ran(), ["w", "a"]);
            waited[slot].push(took);
            freed[slot].push(under(&gaps.freed, Standing::Gathering) as f64 / 1_000.0);
        }
    }
    crate::list::thin::force_due_first(None);
    for (slot, told) in ["in the order they came", "due first"]
        .into_iter()
        .enumerate()
    {
        println!(
            "a wait on a submission gathered behind lists recorded ahead, streams {told}: waiter ran after {:.2} ms (median of {:?}), stands freed by the gathering {:.2} ms",
            median(&mut waited[slot].clone()),
            waited[slot]
                .iter()
                .map(|ms| (ms * 100.0).round() / 100.0)
                .collect::<Vec<f64>>(),
            median(&mut freed[slot])
        );
    }
}

/// A line whose gaps are not asked for counts nothing, whatever its thread
/// waits for and whatever it is told of the card.
#[test]
fn gaps_count_nothing_unless_asked() {
    let line = Arc::new(SubmitLine::new(true));
    let (record, fence) = (Arc::new(Record::default()), Fence::default());
    let server = Arc::clone(&line);
    std::thread::spawn(move || server.serve());
    line.put(1, vec![wait(&fence, 1, &record), run("held", &record)]);
    line.card_idle();
    std::thread::sleep(Duration::from_millis(10));
    fence.store(1, Ordering::Release);
    within_a_second(|| record.ran().len() == 1);
    line.card_fed();
    assert!(!line.gaps_on());
    assert_eq!(line.take_gaps(), crate::queue::line::GapCounts::default());
}

/// The relay's wake never waits for the line's lock: held, here by a put's
/// action run under it, the wake is refused and says so, for the relay to
/// leave it to its helper, as it is while the serving thread looks; free,
/// it is taken, and a parked thread with work in the line is woken by it,
/// the work done once its fence is set.
#[test]
fn a_wake_that_finds_the_lock_held_is_refused() {
    let line = Arc::new(SubmitLine::new(true).measured(true));
    let (record, fence) = (Arc::new(Record::default()), Fence::default());
    let mut refused = None;
    line.put_behind(1, signal(&fence, 1, &record), false, || {
        let other = Arc::clone(&line);
        refused = std::thread::spawn(move || other.try_wake()).join().ok();
    });
    assert_eq!(refused, Some(false));
    assert!(line.try_wake());
    let server = Arc::clone(&line);
    std::thread::spawn(move || server.serve());
    line.put(1, vec![wait(&fence, 5, &record), run("held", &record)]);
    std::thread::sleep(Duration::from_millis(10));
    line.take_gaps();
    let woken = (0..100).any(|_| {
        let free = line.try_wake();
        std::thread::sleep(Duration::from_millis(2));
        free && line.take_gaps().wakes > 0
    });
    assert!(woken, "a parked thread was woken");
    let standing = record.ran();
    fence.store(5, Ordering::Release);
    within_a_second(|| record.ran().len() == 1);
    assert_eq!(standing, Vec::<String>::new());
}

/// Nothing done under the line's lock may wait for landings or take
/// scratch slots that may wait: in a build with debug assertions a wait
/// for the flights' line and such a take asked there, here from a put's
/// action run under the lock, panic, and the thread no longer counts as
/// holding the lock once they have.
#[cfg(debug_assertions)]
#[test]
fn waits_for_landings_are_refused_under_the_lock() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use crate::descriptor::scratch::{Patience, Scratch};
    let (line, record, fence) = parts();
    let settled = catch_unwind(AssertUnwindSafe(|| {
        line.put_behind(1, signal(&fence, 1, &record), false, || {
            crate::list::flights::drain();
        });
    }));
    let scratch = Scratch::new(64, 0);
    let taken = catch_unwind(AssertUnwindSafe(|| {
        line.put_behind(2, signal(&fence, 1, &record), false, || {
            let _ = scratch.take_waiting(8, Patience::of_the_card(Duration::ZERO));
        });
    }));
    assert!(settled.is_err(), "a wait for landings under the lock");
    assert!(taken.is_err(), "a take of scratch slots under the lock");
    assert!(!crate::queue::line::holds_line());
    let outside = scratch.take_waiting(8, Patience::of_the_card(Duration::ZERO));
    assert!(outside.is_some(), "a take outside the lock");
}
