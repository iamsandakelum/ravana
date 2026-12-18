//! A profile: groups of threads sampled every period by a thread of its
//! own, `ravana-samples`, each sample counted for its group's class, and
//! the classes' functions ranked and told every so often for the time
//! since the last telling, and at the end for the whole run; the run's
//! tally is written to a file at each telling, so a run cut short leaves
//! what it had.
//!
//! A group's threads are sampled every tick, or a given number of them a
//! tick in turn, each sample then standing for the ticks between its
//! thread's samples. A group may count a sample in another class where no
//! frame of it lies in the profiled image, which tells the game's threads
//! inside Ravana's calls apart from those in the game's own code. The
//! groups are asked again every second, the threads gone let go and the
//! new ones opened; the profile's own thread is never sampled. That thread
//! runs above normal priority, so its ticks keep time however busy the
//! processor is and the samples do not fall where the load leaves room. A
//! sample finding its thread in a system call that waits counts as
//! waiting ([`Waits`]). Functions are named ([`Namer`]) only when told or
//! written, never while a thread stands stopped.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::names::{Image, Namer, Source};
use super::tally::{Header, Report, State, Tally};
use super::{Frames, Sampled, Sampler, Waits};

/// How often the groups are asked again.
const GROUPS_EVERY: Duration = Duration::from_secs(1);

/// The thousandths of a tick a sample taken every tick stands for.
const ONE_TICK: u64 = 1000;

/// Threads of one kind to sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// The class their samples count in.
    pub class: usize,
    /// The class their samples count in where no frame lies in the
    /// profiled image; none counts them all in `class`.
    pub elsewhere: Option<usize>,
    /// The threads' ids.
    pub threads: Vec<u32>,
    /// How many of them are sampled a tick, in turn; none samples every
    /// one each tick.
    pub each_tick: Option<usize>,
}

/// A telling: the classes' reports and what they cover.
#[derive(Debug, Clone, PartialEq)]
pub struct Telling {
    /// The reports of the classes with samples.
    pub reports: Vec<Report>,
    /// The seconds covered.
    pub seconds: f64,
    /// The ticks taken in them.
    pub ticks: u64,
    /// The nanoseconds the profile's thread spent a tick taking samples.
    pub tick_nanos: u64,
    /// The file the run's tally went to, or why it did not; none where
    /// none is asked.
    pub written: Option<Result<PathBuf, String>>,
}

/// What a profile tells.
#[derive(Debug)]
pub enum Told<'a> {
    /// It started sampling, the profiled image's names to come from the
    /// source given.
    Started(&'a Source),
    /// The time since the last telling.
    Window(&'a Telling),
    /// The whole run, at its end.
    End(&'a Telling),
}

/// What to sample, how often, and where the findings go.
pub struct Plan {
    /// The classes' names, by number.
    pub classes: Vec<String>,
    /// The profiled image.
    pub image: Image,
    /// The folders its PDB is looked for in.
    pub folders: Vec<PathBuf>,
    /// The time between ticks.
    pub period: Duration,
    /// The time between tellings.
    pub every: Duration,
    /// The functions each rank tells.
    pub most: usize,
    /// The file the run's tally is written to, where one is asked.
    pub file: Option<PathBuf>,
    /// The groups of threads to sample, asked every second.
    pub groups: Box<dyn FnMut() -> Vec<Group> + Send>,
    /// What hears each telling.
    pub told: Box<dyn FnMut(Told<'_>) + Send>,
}

impl std::fmt::Debug for Plan {
    /// Its classes, image, times and file.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Plan")
            .field("classes", &self.classes)
            .field("image", &self.image)
            .field("period", &self.period)
            .field("every", &self.every)
            .field("file", &self.file)
            .finish_non_exhaustive()
    }
}

/// A profile running.
#[derive(Debug)]
pub struct Profile {
    /// Set to end it.
    stop: Arc<AtomicBool>,
    /// Told once its last telling is given.
    ended: mpsc::Receiver<()>,
}

impl Profile {
    /// Starts `plan` on a thread of its own, `ravana-samples`, above
    /// normal priority.
    ///
    /// # Errors
    ///
    /// Windows' error where the thread cannot start.
    pub fn start(plan: Plan) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ending, ended) = mpsc::channel();
        let stopping = Arc::clone(&stop);
        std::thread::Builder::new()
            .name(String::from("ravana-samples"))
            .spawn(move || {
                let _ = crate::cpu::set_current_thread_priority(crate::cpu::Priority::AboveNormal);
                Running::new(plan).run(&stopping);
                let _ = ending.send(());
            })?;
        Ok(Self { stop, ended })
    }

    /// Ends the profile and waits for its last telling, `wait` at most;
    /// whether it came in time.
    pub fn finish(self, wait: Duration) -> bool {
        self.stop.store(true, Ordering::Relaxed);
        self.ended.recv_timeout(wait).is_ok()
    }
}

/// The class a sample walked into `frames` counts in for `group`: the
/// group's, or the other class it names where no frame lies in `image`.
pub(super) fn class_of(group: &Group, frames: &Frames, image: &Range<u64>) -> usize {
    match group.elsewhere {
        Some(other) if !frames.walked().any(|(at, _)| image.contains(&at)) => other,
        _ => group.class,
    }
}

/// A group and its threads opened.
#[derive(Debug)]
struct Member {
    /// The group.
    group: Group,
    /// Its threads opened.
    threads: Vec<Sampled>,
    /// The next of them to sample, where a few are sampled a tick.
    turn: usize,
}

/// A profile on its thread.
#[derive(Debug)]
struct Running {
    /// What to sample and where the findings go.
    plan: Plan,
    /// The names of the functions met.
    namer: Namer,
    /// The system calls that wait.
    waits: Waits,
    /// The room samples are taken in.
    sampler: Sampler,
    /// The stack last walked.
    frames: Frames,
    /// The groups and their threads.
    members: Vec<Member>,
    /// The samples since the last telling.
    window: Tally,
    /// The run's samples, with their stacks.
    total: Tally,
    /// When the profile began, and when the window did.
    began: (Instant, Instant),
    /// The ticks of the run, and of the window.
    ticks: (u64, u64),
    /// The time spent taking samples in the run, and in the window.
    taking: (Duration, Duration),
    /// The profile's own thread, never sampled.
    own: u32,
}

impl Running {
    /// `plan` readied on the profile's thread, its image's names loaded.
    fn new(plan: Plan) -> Self {
        let namer = Namer::new(&plan.image, &plan.folders);
        let classes = plan.classes.len();
        let now = Instant::now();
        Self {
            plan,
            namer,
            waits: Waits::system(),
            sampler: Sampler::default(),
            frames: Frames::default(),
            members: Vec::new(),
            window: Tally::new(classes, false),
            total: Tally::new(classes, true),
            began: (now, now),
            ticks: (0, 0),
            taking: (Duration::ZERO, Duration::ZERO),
            own: crate::cpu::current_thread_id(),
        }
    }

    /// Samples every period until `stop`, a tick's own time taken off the
    /// rest after it, the groups asked again every second and a telling
    /// given every so often, then the run's.
    fn run(&mut self, stop: &AtomicBool) {
        (self.plan.told)(Told::Started(self.namer.source()));
        let mut groups_due = Instant::now();
        let mut telling_due = self.began.0 + self.plan.every;
        while !stop.load(Ordering::Relaxed) {
            if Instant::now() >= groups_due {
                self.regroup();
                groups_due = Instant::now() + GROUPS_EVERY;
            }
            let tick = Instant::now();
            self.tick();
            let spent = tick.elapsed();
            self.taking = (self.taking.0 + spent, self.taking.1 + spent);
            self.ticks = (self.ticks.0 + 1, self.ticks.1 + 1);
            if Instant::now() >= telling_due {
                self.tell(false);
                telling_due += self.plan.every;
            }
            std::thread::sleep(self.plan.period.saturating_sub(tick.elapsed()));
        }
        self.tell(true);
    }

    /// Asks for the groups again: threads kept where still named and
    /// running, new ones opened, the rest let go; each group's turn kept.
    fn regroup(&mut self) {
        let groups = (self.plan.groups)();
        let mut turns: HashMap<usize, usize> = HashMap::new();
        let mut opened: HashMap<u32, Sampled> = HashMap::new();
        for member in self.members.drain(..) {
            turns.insert(member.group.class, member.turn);
            opened.extend(
                member
                    .threads
                    .into_iter()
                    .filter(Sampled::running)
                    .map(|thread| (thread.id(), thread)),
            );
        }
        for group in groups {
            let threads = group
                .threads
                .iter()
                .filter(|&&id| id != self.own)
                .filter_map(|&id| opened.remove(&id).or_else(|| Sampled::open(id)))
                .collect();
            self.members.push(Member {
                turn: turns.get(&group.class).copied().unwrap_or(0),
                group,
                threads,
            });
        }
    }

    /// Takes a tick's samples: every thread of a group, or its number a
    /// tick in turn, each counted in its class.
    fn tick(&mut self) {
        for member in &mut self.members {
            let count = member.threads.len();
            if count == 0 {
                continue;
            }
            let (taken, weight) = match member.group.each_tick {
                Some(each) if each > 0 && each < count => {
                    let weight = u64::try_from(count).unwrap_or(0) * ONE_TICK
                        / u64::try_from(each).unwrap_or(1);
                    (each, weight)
                }
                _ => (count, ONE_TICK),
            };
            for _ in 0..taken {
                let thread = &member.threads[member.turn % count];
                member.turn = member.turn.wrapping_add(1);
                let Some(stopped) = self.sampler.take(thread, &mut self.frames) else {
                    self.window.missed(member.group.class);
                    self.total.missed(member.group.class);
                    continue;
                };
                let frames = &self.frames;
                let state = if frames.depth > 0 && self.waits.holds(frames.at[0]) {
                    State::Waiting
                } else {
                    State::Busy
                };
                let image = self.plan.image.base..self.plan.image.end;
                let class = class_of(&member.group, frames, &image);
                self.window.add(class, state, frames, weight, stopped);
                self.total.add(class, state, frames, weight, stopped);
            }
        }
    }

    /// Tells the window, or with `last` the whole run, the run's tally
    /// written first; a new window begins.
    fn tell(&mut self, last: bool) {
        let written = self.plan.file.clone().map(|file| self.write(&file));
        let (tally, began, ticks, taking) = if last {
            (&self.total, self.began.0, self.ticks.0, self.taking.0)
        } else {
            (&self.window, self.began.1, self.ticks.1, self.taking.1)
        };
        let namer = &mut self.namer;
        let reports = tally.reports(self.plan.most, &mut |at, _| namer.named(at));
        let telling = Telling {
            reports,
            seconds: began.elapsed().as_secs_f64(),
            ticks,
            tick_nanos: u64::try_from(taking.as_nanos() / u128::from(ticks.max(1)))
                .unwrap_or(u64::MAX),
            written,
        };
        (self.plan.told)(if last {
            Told::End(&telling)
        } else {
            Told::Window(&telling)
        });
        self.window = Tally::new(self.plan.classes.len(), false);
        self.began.1 = Instant::now();
        self.ticks.1 = 0;
        self.taking.1 = Duration::ZERO;
    }

    /// Writes the run's tally to `file`, through a file beside it put in
    /// its place; the file, or why it could not be written.
    fn write(&mut self, file: &Path) -> Result<PathBuf, String> {
        let header = Header {
            classes: self.plan.classes.clone(),
            seconds: self.began.0.elapsed().as_secs_f64(),
            ticks: self.ticks.0,
            image: self.plan.image.clone(),
            pdb: match self.namer.source() {
                Source::Pdb(pdb) => Some(pdb.clone()),
                Source::Exports | Source::Nothing => None,
            },
        };
        let namer = &mut self.namer;
        let text = self.total.write(&header, &mut |at, _| namer.named(at));
        let partial = file.with_extension("partial");
        std::fs::write(&partial, text)
            .and_then(|()| std::fs::rename(&partial, file))
            .map(|()| file.to_path_buf())
            .map_err(|error| format!("{}: {error}", file.display()))
    }
}
