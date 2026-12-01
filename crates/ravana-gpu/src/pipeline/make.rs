//! Pipelines as Ravana keeps them: one per key, whichever call and however
//! often the game made it. A worker builds each from its description: the
//! stages' programs translated, the PC pipeline made, and what each
//! stage's context needs at a draw or dispatch.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_shader::dxil::container::Kind as ProgramKind;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPARISON_FUNC_ALWAYS, D3D12_DEPTH_STENCIL_DESC1, ID3D12PipelineState,
};

use crate::pipeline::describe::{Description, Key, Kind, Method};
use crate::pipeline::program::{self, Translated};
use crate::pipeline::recipe::{Recipe, StageInfo, tail};
use crate::pipeline::state::{GraphicsState, Topology};
use crate::pipeline::why::Why;
use crate::pipeline::{pso, root, workers};

/// A built pipeline: what draws and dispatches need of it.
#[derive(Debug)]
pub(crate) struct Built {
    /// The PC pipeline.
    pub(crate) pipeline: ID3D12PipelineState,
    /// Its stages, in the order of the description: the compute, vertex
    /// or mesh program, then any pixel program.
    pub(crate) stages: Vec<StageInfo>,
    /// The primitives it draws.
    pub(crate) topology: Topology,
    /// Its depth, stencil and depth bounds tests, for traced draws.
    pub(crate) tests: Option<D3D12_DEPTH_STENCIL_DESC1>,
}

/// How long the parts of a build took.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Timing {
    /// Translating or loading the programs.
    pub(crate) programs: Duration,
    /// Making the PC pipeline.
    pub(crate) pipeline: Duration,
}

/// Microseconds draws and dispatches have waited for pipelines since the
/// last [`take_frame_wait`].
static FRAME_WAIT: AtomicU64 = AtomicU64::new(0);

/// The microseconds draws and dispatches waited for pipelines since the
/// last call: a frame's, called once a frame.
pub(crate) fn take_frame_wait() -> u64 {
    FRAME_WAIT.swap(0, Ordering::Relaxed)
}

/// How long an ordinary draw looks for a worker to take its pipeline
/// before it goes without: it waits only for a pipeline being built, as
/// it is drawn again in the next frame.
const TAKE_GRACE: Duration = Duration::from_millis(2);

/// Whether a draw or dispatch that has waited `waited` of the `left` it may
/// keeps waiting for a pipeline that a worker has `taken` or not; a
/// `patient` one, a pass over the screen or a dispatch the game may make
/// only once, waits for one still queued too, as every worker takes those
/// first.
fn keeps_waiting(patient: bool, taken: bool, waited: Duration, left: Duration) -> bool {
    waited < left && (patient || taken || waited < TAKE_GRACE)
}

/// Whether every draw and dispatch waits for its pipeline until it is
/// built or refused (`RAVANA_PIPELINE_WAIT_ALL`, on unless `0`). The game
/// makes some only once, a pass filling a table or starting a history such
/// as its exposure's, and one that goes without is lost for the rest of
/// the run; waiting stalls the frame while the driver builds instead.
fn wait_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("RAVANA_PIPELINE_WAIT_ALL").is_none_or(|value| value != "0")
    })
}

/// How much longer draws or dispatches of `wait` may wait for one
/// pipeline they waited `waited` for over every frame already: what their
/// kind allows one pipeline less that; unbounded for ordinary draws.
fn allowance(wait: Wait, waited: Duration) -> Duration {
    wait.per_pipeline()
        .map_or(Duration::MAX, |most| most.saturating_sub(waited))
}

/// The bytes of PC programs from which a pipeline is huge: the driver
/// takes minutes and gigabytes of memory to build one, more than ten
/// minutes and 10 GB for the largest, a 14 MiB program.
const HUGE: usize = 4 << 20;

/// Whether a huge pipeline is being built now.
static HUGE_BUILDING: AtomicBool = AtomicBool::new(false);

/// The turn to build a huge pipeline, given back when dropped.
#[derive(Debug)]
struct HugeTurn;

impl HugeTurn {
    /// A turn to build a pipeline of `bytes` of PC programs: none needed
    /// below [`HUGE`]; huge ones are built only with
    /// `RAVANA_HUGE_PIPELINES=1`, one at a time, as the driver's build
    /// starves the game and the rest of the PC of memory.
    ///
    /// # Errors
    ///
    /// Returns [`Why::Huge`] when it is not built.
    fn take(bytes: usize) -> Result<Option<Self>, Why> {
        static ALLOWED: OnceLock<bool> = OnceLock::new();
        if bytes < HUGE {
            return Ok(None);
        }
        let allowed = *ALLOWED.get_or_init(|| {
            std::env::var_os("RAVANA_HUGE_PIPELINES").is_some_and(|value| value == "1")
        });
        if !allowed || HUGE_BUILDING.swap(true, Ordering::AcqRel) {
            return Err(Why::Huge(bytes));
        }
        Ok(Some(Self))
    }
}

impl Drop for HugeTurn {
    /// Gives the turn back.
    fn drop(&mut self) {
        HUGE_BUILDING.store(false, Ordering::Release);
    }
}

/// Pipelines named in the log when a draw or dispatch first went without
/// them, at most.
const NAMED_MOST: u64 = 64;

/// What a draw or dispatch is to the time it may wait for its pipeline.
/// The game ends itself when its frames stop for 30 s, so the most a
/// frame waits, the rest of it and both budgets below, stays well under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wait {
    /// An ordinary draw: at most the rest of the frame, as the game draws
    /// it again in the next.
    Ordinary,
    /// A pass over the whole screen, which the game may draw once and
    /// never again, such as one filling a lighting table: a frame's passes
    /// wait up to `RAVANA_SCREEN_WAIT_MS` (10 s) together, and their
    /// pipelines are built before any other. One pipeline is waited for
    /// that long at most over every frame: a build taking longer would
    /// otherwise hold back each frame in turn.
    Screen,
    /// A dispatch, whose results the game may read for as long as a scene
    /// lasts: a frame's dispatches wait up to `RAVANA_COMPUTE_WAIT_MS`
    /// (3 s) together, and one pipeline that long at most over every frame.
    Compute,
}

impl Wait {
    /// How draws or dispatches of `description` wait.
    fn of(description: &Description) -> Self {
        match description.kind {
            Kind::Compute => Self::Compute,
            Kind::Vertex
                if description
                    .state
                    .as_ref()
                    .is_some_and(GraphicsState::covers_screen) =>
            {
                Self::Screen
            }
            Kind::Vertex | Kind::Mesh => Self::Ordinary,
        }
    }

    /// Its name for the log.
    const fn name(self) -> &'static str {
        match self {
            Self::Ordinary => "draw",
            Self::Screen => "pass over the screen",
            Self::Compute => "dispatch",
        }
    }

    /// The frame's waits of its kind, which share one budget however many
    /// threads wait at once, and that budget; none for ordinary draws.
    fn shared(self) -> Option<(&'static Mutex<Spent>, Duration)> {
        static BUDGETS: OnceLock<[Duration; 2]> = OnceLock::new();
        let budgets = BUDGETS.get_or_init(|| {
            let millis = |name: &str, default: u64| {
                Duration::from_millis(
                    std::env::var(name)
                        .ok()
                        .and_then(|value| value.trim().parse().ok())
                        .unwrap_or(default),
                )
            };
            [
                millis("RAVANA_SCREEN_WAIT_MS", 10_000),
                millis("RAVANA_COMPUTE_WAIT_MS", 3_000),
            ]
        });
        match self {
            Self::Ordinary => None,
            Self::Screen => Some((&SPENT[0], budgets[0])),
            Self::Compute => Some((&SPENT[1], budgets[1])),
        }
    }

    /// The most draws or dispatches of its kind wait for one pipeline over
    /// every frame together; none for ordinary draws, which wait only for
    /// the rest of a frame.
    fn per_pipeline(self) -> Option<Duration> {
        self.shared().map(|(_, budget)| budget)
    }

    /// Starts a wait of its kind: how long it may go on.
    fn start(self) -> Duration {
        self.shared().map_or_else(rest_of_frame, |(spent, budget)| {
            spent.lock().unwrap_or_else(PoisonError::into_inner).begin(
                FRAME.load(Ordering::Relaxed),
                Instant::now(),
                budget,
            )
        })
    }

    /// Ends a wait of its kind that [`Self::start`] let go on.
    fn end(self) {
        if let Some((spent, _)) = self.shared() {
            spent
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .finish(FRAME.load(Ordering::Relaxed), Instant::now());
        }
    }
}

/// A frame's waits of one kind.
#[derive(Debug)]
struct Spent {
    /// The frame counted.
    frame: u64,
    /// The time a wait of the kind went on in it, up to `since`.
    waited: Duration,
    /// Waits going on now.
    waiting: u32,
    /// Since when one has gone on, while one does.
    since: Option<Instant>,
}

impl Spent {
    /// Counts for frame `frame` from `now` on: what still waits when the
    /// game presents counts towards the new frame from then.
    fn roll(&mut self, frame: u64, now: Instant) {
        if self.frame != frame {
            self.frame = frame;
            self.waited = Duration::ZERO;
            self.since = self.since.map(|_| now);
        }
    }

    /// The time a wait of the kind has gone on in the frame by `now`;
    /// waits at once count once.
    fn by(&self, now: Instant) -> Duration {
        self.waited
            + self
                .since
                .map_or(Duration::ZERO, |since| now.saturating_duration_since(since))
    }

    /// Starts a wait in frame `frame` at `now` within `budget`: how long it
    /// may go on.
    fn begin(&mut self, frame: u64, now: Instant, budget: Duration) -> Duration {
        self.roll(frame, now);
        let left = budget.saturating_sub(self.by(now));
        if !left.is_zero() {
            self.waiting += 1;
            self.since.get_or_insert(now);
        }
        left
    }

    /// Ends a wait [`Self::begin`] let go on, in frame `frame` at `now`.
    fn finish(&mut self, frame: u64, now: Instant) {
        self.roll(frame, now);
        self.waiting = self.waiting.saturating_sub(1);
        if self.waiting == 0
            && let Some(since) = self.since.take()
        {
            self.waited += now.saturating_duration_since(since);
        }
    }
}

/// The frame's waits of passes over the screen and of dispatches.
static SPENT: [Mutex<Spent>; 2] = [const {
    Mutex::new(Spent {
        frame: 0,
        waited: Duration::ZERO,
        waiting: 0,
        since: None,
    })
}; 2];

/// Frames the game has presented, which wait budgets are counted in.
static FRAME: AtomicU64 = AtomicU64::new(0);

/// When the game last presented, in microseconds of [`now_us`]; 0 before
/// it has.
static FRAME_STARTED: AtomicU64 = AtomicU64::new(0);

/// Microseconds since the first call, at least 1.
fn now_us() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    u64::try_from(EPOCH.get_or_init(Instant::now).elapsed().as_micros())
        .unwrap_or(u64::MAX)
        .max(1)
}

/// Starts a new frame for the waits: the game has presented.
pub(crate) fn next_frame() {
    FRAME.fetch_add(1, Ordering::Relaxed);
    FRAME_STARTED.store(now_us(), Ordering::Relaxed);
}

/// The rest of the frame: one frame interval less the time since the game
/// last presented, or since the first wait before it ever has.
fn rest_of_frame() -> Duration {
    let now = now_us();
    let started = FRAME_STARTED
        .compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed)
        .map_or_else(|started| started, |_| now);
    Duration::from_secs_f64(1.0 / crate::frame::rate())
        .saturating_sub(Duration::from_micros(now.saturating_sub(started)))
}

/// A pipeline the game made.
#[derive(Debug)]
pub(crate) struct Pipeline {
    /// What it runs.
    kind: Kind,
    /// Its identity.
    key: Key,
    /// The method that first made it.
    method: Method,
    /// What it is built from, kept so pipelines can be made from it with
    /// parts of its state changed; `None` for pipelines never built.
    description: Option<Arc<Description>>,
    /// The built pipeline, or why there is none.
    built: OnceLock<Result<Built, Why>>,
    /// Whether a worker has taken it.
    taken: AtomicBool,
    /// Whether a draw or dispatch waits for it.
    wanted: AtomicBool,
    /// How draws or dispatches wait for it.
    wait: Wait,
    /// Whether a draw or dispatch went without it, still being built.
    dropped: AtomicBool,
    /// Whether a draw or dispatch has drawn with it this run.
    used: AtomicBool,
    /// Microseconds draws or dispatches have waited for it, over every
    /// frame.
    waited_us: AtomicU64,
}

impl Pipeline {
    /// A pipeline of `description` that `method` made.
    fn new(method: Method, description: Description) -> Self {
        Self {
            kind: description.kind,
            key: description.key,
            method,
            wait: Wait::of(&description),
            description: Some(Arc::new(description)),
            built: OnceLock::new(),
            taken: AtomicBool::new(false),
            wanted: AtomicBool::new(false),
            dropped: AtomicBool::new(false),
            used: AtomicBool::new(false),
            waited_us: AtomicU64::new(0),
        }
    }

    /// A pipeline `method` made that is never built, for `why`.
    pub(crate) fn refused(method: Method, kind: Kind, why: Why) -> Arc<Self> {
        let pipeline = Self {
            kind,
            key: [0; 32],
            method,
            description: None,
            built: OnceLock::new(),
            taken: AtomicBool::new(true),
            wanted: AtomicBool::new(false),
            wait: Wait::Ordinary,
            dropped: AtomicBool::new(false),
            used: AtomicBool::new(false),
            waited_us: AtomicU64::new(0),
        };
        let _ = pipeline.built.set(Err(why));
        Arc::new(pipeline)
    }

    /// A pipeline of `kind` built already as `built`, for tests.
    #[cfg(test)]
    pub(crate) fn ready(kind: Kind, built: Built) -> Arc<Self> {
        let pipeline = Self {
            kind,
            key: [0x7E; 32],
            method: Method::Graphics,
            description: None,
            built: OnceLock::new(),
            taken: AtomicBool::new(true),
            wanted: AtomicBool::new(false),
            wait: Wait::Ordinary,
            dropped: AtomicBool::new(false),
            used: AtomicBool::new(false),
            waited_us: AtomicU64::new(0),
        };
        let _ = pipeline.built.set(Ok(built));
        Arc::new(pipeline)
    }

    /// What it runs.
    pub(crate) const fn kind(&self) -> Kind {
        self.kind
    }

    /// Its identity.
    pub(crate) const fn key(&self) -> &Key {
        &self.key
    }

    /// The method that first made it.
    pub(crate) const fn method(&self) -> Method {
        self.method
    }

    /// The built pipeline or why there is none, if a worker is done with
    /// it; never waits.
    pub(crate) fn built(&self) -> Option<&Result<Built, Why>> {
        self.built.get()
    }

    /// The built pipeline or why there is none, waiting for a worker to
    /// finish it first, ahead of every pipeline nothing waits for.
    #[cfg(test)]
    pub(crate) fn wait(self: &Arc<Self>) -> &Result<Built, Why> {
        if let Some(built) = self.built.get() {
            return built;
        }
        if !self.wanted.swap(true, Ordering::AcqRel) {
            workers::want(self);
        }
        self.built.wait()
    }

    /// The built pipeline or why there is none, waiting for a worker to
    /// finish it, ahead of every pipeline nothing waits for, as long as
    /// its kind of draw or dispatch may in this frame and a worker builds
    /// it; `None` when it is still being built then, or no worker took it.
    /// The time waited counts towards the frame's.
    pub(crate) fn wait_within(self: &Arc<Self>) -> Option<&Result<Built, Why>> {
        if let Some(built) = self.built.get() {
            self.note_used(built);
            return Some(built);
        }
        if !self.wanted.swap(true, Ordering::AcqRel) {
            workers::want(self);
        }
        if wait_all() {
            let started = Instant::now();
            let built = self.built.wait();
            let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
            FRAME_WAIT.fetch_add(micros, Ordering::Relaxed);
            self.waited_us.fetch_add(micros, Ordering::Relaxed);
            self.note_used(built);
            return Some(built);
        }
        let own = self.allowance();
        let left = if own.is_zero() {
            Duration::ZERO
        } else {
            self.wait.start().min(own)
        };
        let started = Instant::now();
        let mut pause = Duration::from_micros(50);
        let built = loop {
            if let Some(built) = self.built.get() {
                break Some(built);
            }
            let waited = started.elapsed();
            let patient = self.wait != Wait::Ordinary;
            if !keeps_waiting(patient, self.taken.load(Ordering::Acquire), waited, left) {
                break None;
            }
            std::thread::sleep(pause.min(left.saturating_sub(waited)));
            pause = (pause * 2).min(Duration::from_millis(2));
        };
        if !left.is_zero() {
            self.wait.end();
        }
        let waited = started.elapsed();
        let micros = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX);
        FRAME_WAIT.fetch_add(micros, Ordering::Relaxed);
        self.waited_us.fetch_add(micros, Ordering::Relaxed);
        match built {
            Some(built) => self.note_used(built),
            None => self.went_without(waited),
        }
        built
    }

    /// How much longer draws or dispatches may wait for it over every
    /// frame, as [`allowance`] says.
    fn allowance(&self) -> Duration {
        allowance(
            self.wait,
            Duration::from_micros(self.waited_us.load(Ordering::Relaxed)),
        )
    }

    /// Notes in the list kept for later runs, the first time this run, that
    /// a draw or dispatch draws with it, as `built`.
    fn note_used(&self, built: &Result<Built, Why>) {
        if built.is_ok()
            && !self.used.load(Ordering::Relaxed)
            && !self.used.swap(true, Ordering::Relaxed)
        {
            super::history::USED.note(&self.key);
        }
    }

    /// Names it in the log the first time a draw or dispatch goes without
    /// it, having waited `waited`, for the first [`NAMED_MOST`] pipelines.
    fn went_without(&self, waited: Duration) {
        static NAMED: AtomicU64 = AtomicU64::new(0);
        if self.dropped.swap(true, Ordering::Relaxed)
            || NAMED.fetch_add(1, Ordering::Relaxed) >= NAMED_MOST
        {
            return;
        }
        tracing::info!(
            target: "pipelines",
            pipeline = workers::name(self),
            waited_ms = format_args!("{:.1}", waited.as_secs_f64() * 1000.0),
            "a {} went without its pipeline, still being built",
            self.wait.name()
        );
    }

    /// Whether it draws passes over the whole screen, whose pipelines are
    /// built before any other.
    pub(crate) const fn covers_screen(&self) -> bool {
        matches!(self.wait, Wait::Screen)
    }

    /// Whether a draw or dispatch waits for it.
    pub(crate) fn is_wanted(&self) -> bool {
        self.wanted.load(Ordering::Acquire)
    }

    /// Takes it for building; `None` when a worker has it already.
    pub(crate) fn take(&self) -> Option<Arc<Description>> {
        if self.taken.swap(true, Ordering::AcqRel) {
            return None;
        }
        self.description.clone()
    }

    /// What it is built from, if it is built at all.
    pub(crate) fn description(&self) -> Option<&Description> {
        self.description.as_deref()
    }

    /// Builds it from `description`, taken by [`Pipeline::take`]; how long
    /// it took.
    pub(crate) fn build(&self, description: &Description) -> Timing {
        let mut timing = Timing::default();
        let result = build(description, &mut timing);
        let _ = self.built.set(result);
        timing
    }
}

/// Builds the PC pipeline of `description`, timing its parts in `timing`.
///
/// # Errors
///
/// Returns why there is none.
fn build(description: &Description, timing: &mut Timing) -> Result<Built, Why> {
    if description
        .stages
        .iter()
        .any(|stage| super::left_out(&stage.digest))
    {
        return Err(Why::LeftOut);
    }
    let started = Instant::now();
    let translated = description
        .stages
        .iter()
        .map(program::translated)
        .collect::<Result<Vec<_>, _>>();
    timing.programs = started.elapsed();
    let translated = translated?;
    let started = Instant::now();
    let geometry = rectangles(description, &translated);
    timing.programs += started.elapsed();
    let geometry = geometry?;
    let host = crate::host::host().ok_or(Why::Device)?;
    let roots = root::roots().ok_or(Why::Device)?;
    let first = translated.first().ok_or(Why::Described("no program"))?;
    let parameters = match description.kind {
        Kind::Compute => expect(first, ProgramKind::Compute, &[root::COMPUTE])?,
        Kind::Vertex => expect(first, ProgramKind::Vertex, &[root::VERTEX, root::PIXEL])?,
        Kind::Mesh => expect(first, ProgramKind::Mesh, &[root::MESH, root::PIXEL])?,
    };
    if let Some(pixel) = translated.get(1)
        && pixel.kind != ProgramKind::Pixel
    {
        return Err(Why::Program(String::from("a pixel stage of another kind")));
    }
    let bytes = translated
        .iter()
        .map(|program| program.dxil.len())
        .sum::<usize>()
        + geometry.as_ref().map_or(0, Vec::len);
    let _turn = HugeTurn::take(bytes)?;
    let started = Instant::now();
    let tested = description.state.as_ref().map(|state| {
        let mut state = state.clone();
        if description
            .stages
            .iter()
            .any(|stage| crate::pipeline::depth_always(&stage.digest))
        {
            state.depth.DepthFunc = D3D12_COMPARISON_FUNC_ALWAYS;
            state.depth.StencilEnable = false.into();
            state.depth.DepthBoundsTestEnable = false.into();
        }
        state
    });
    let made = match (&tested, description.kind) {
        (_, Kind::Compute) => pso::compute(host.device(), roots, &first.dxil),
        (Some(state), _) => pso::graphics(
            host.device(),
            roots,
            pso::Programs {
                main: &first.dxil,
                kind: first.kind,
                geometry: geometry.as_deref(),
                pixel: translated.get(1).map(|pixel| pixel.dxil.as_slice()),
            },
            state,
        ),
        (None, _) => Err(Why::Described("no fixed-function state")),
    };
    timing.pipeline = started.elapsed();
    let pipeline = made?;
    let stages = translated
        .iter()
        .zip(parameters)
        .zip(&description.stages)
        .map(|((translated, &parameter), source)| stage_info(translated, parameter, source.digest))
        .collect();
    Ok(Built {
        pipeline,
        stages,
        topology: description
            .state
            .as_ref()
            .map_or(Topology::Undefined, |state| state.topology),
        tests: tested.map(|state| state.depth),
    })
}

/// The geometry program completing the rectangles of a vertex pipeline
/// drawing rectangle lists, from its stages' programs `translated`; none
/// for other pipelines.
///
/// # Errors
///
/// Returns why there is none for a pipeline that needs one.
fn rectangles(
    description: &Description,
    translated: &[Arc<Translated>],
) -> Result<Option<Vec<u8>>, Why> {
    let drawn = description
        .state
        .as_ref()
        .is_some_and(|state| state.topology == Topology::Rectangle);
    if description.kind != Kind::Vertex || !drawn {
        return Ok(None);
    }
    let (Some(source), Some(vertex)) = (description.stages.first(), translated.first()) else {
        return Err(Why::Described("no program"));
    };
    let console = program::outputs(source)?;
    let pixel = translated.get(1).map(|pixel| pixel.dxil.as_slice());
    ravana_shader::translate::rectangles(&vertex.dxil, &console, pixel)
        .map(Some)
        .map_err(|refusal| Why::Translation(refusal.to_string()))
}

/// The root parameters of a pipeline whose first program is
/// `translated`, which must be of `kind`.
///
/// # Errors
///
/// Returns why not when it is of another kind.
fn expect<'a>(
    translated: &Translated,
    kind: ProgramKind,
    parameters: &'a [u32],
) -> Result<&'a [u32], Why> {
    if translated.kind == kind {
        Ok(parameters)
    } else {
        Err(Why::Program(String::from("a program of another kind")))
    }
}

/// What a stage's context needs, for `translated`, the program of the
/// container of `digest`, bound at root parameter `parameter`.
fn stage_info(translated: &Translated, parameter: u32, digest: [u8; 16]) -> StageInfo {
    let (recipe, skipped) = Recipe::of(&translated.layout, translated.spill_from);
    if !skipped.is_empty() {
        workers::note_skipped(&skipped, &digest);
    }
    StageInfo {
        parameter,
        recipe,
        tail: tail(&translated.samplers, |sampler| {
            crate::sampler::static_index(sampler.words, sampler.compare)
        }),
        reads_code: translated.reads_code,
        code: Arc::clone(&translated.code),
        code_address: OnceLock::new(),
        digest,
        layout: Arc::from(translated.layout.as_slice()),
        group: translated.group,
        builder: translated.kind == ProgramKind::Compute && translated.spill_from != 0,
        ambient: if translated.kind == ProgramKind::Compute {
            crate::ambient::role(&digest)
        } else {
            None
        },
    }
}

/// A hasher for keys, which are already hashes: their first eight bytes.
#[derive(Debug, Default)]
struct KeyHash(u64);

impl Hasher for KeyHash {
    /// The hash.
    fn finish(&self) -> u64 {
        self.0
    }

    /// Takes the first eight bytes written.
    fn write(&mut self, bytes: &[u8]) {
        if let Some(first) = bytes.first_chunk::<8>() {
            self.0 = u64::from_le_bytes(*first);
        }
    }
}

/// The pipelines of one shard of keys.
type Shard = Mutex<Option<HashMap<Key, Arc<Pipeline>, BuildHasherDefault<KeyHash>>>>;

/// Every pipeline made, by key, in shards so threads making pipelines
/// at once rarely wait on each other.
static REGISTRY: [Shard; 64] = [const { Mutex::new(None) }; 64];

/// The pipeline of `description`, which `method` made: the one made
/// before under its key, or a new one queued for building. Whether it is
/// new.
pub(crate) fn intern(method: Method, description: Description) -> (Arc<Pipeline>, bool) {
    let key = description.key;
    let shard = &REGISTRY[usize::from(key[8] & 63)];
    let mut pipelines = shard.lock().unwrap_or_else(PoisonError::into_inner);
    let pipelines = pipelines.get_or_insert_with(HashMap::default);
    if let Some(pipeline) = pipelines.get(&key) {
        return (Arc::clone(pipeline), false);
    }
    let pipeline = Arc::new(Pipeline::new(method, description));
    pipelines.insert(key, Arc::clone(&pipeline));
    (pipeline, true)
}

/// How many pipelines have been made, all keys.
pub(crate) fn count() -> usize {
    REGISTRY
        .iter()
        .map(|shard| {
            shard
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map_or(0, HashMap::len)
        })
        .sum()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use ravana_shader::native::Stage;

    use super::{Spent, TAKE_GRACE, Wait, allowance, intern, keeps_waiting};
    use crate::pipeline::describe::{Description, Kind, Method};
    use crate::pipeline::program::{ComputeParts, Source, StageSource};
    use crate::pipeline::recipe::tests::console_root;
    use crate::pipeline::recipe::{Op, RootInputs};
    use crate::pipeline::root;
    use crate::pipeline::state::Topology;

    /// A compute program's parts: 64 threads a group in waves of 32, two
    /// user registers holding root constants of parameter 3, and code that
    /// only ends.
    pub(crate) fn compute_parts() -> ComputeParts {
        let mut packet = vec![0_u8; 0x1c];
        packet[0x0c..0x12].copy_from_slice(&[64, 0, 1, 0, 1, 0]);
        packet[0x12] = 1 << 4;
        packet[0x18..0x1c].copy_from_slice(&(2_u32 << 1).to_le_bytes());
        let code = 0xBF81_0000_u32.to_le_bytes().to_vec();
        let mut metadata: Vec<u8> = [0x403_u32, 0x4c, 1, 0, 0, 0x40]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        let mut resource = vec![0_u8; 32];
        resource[0] = 0x41;
        resource[4] = 2;
        resource[0x14] = 2;
        resource[0x16] = 3;
        metadata.extend(resource);
        let mut digest = vec![0x43_u8, 0, 0, 0];
        digest.resize(32, 0);
        metadata.extend(digest);
        ComputeParts {
            packet,
            code,
            metadata,
        }
    }

    /// A metadata record of a resource of `kind` (0 view, 2 constants, 3
    /// writable view) reaching the program as root kind `root` (0
    /// constants, 1 descriptor) of `dwords` dwords at user-data dword
    /// `user`, from root slot `slot`.
    fn resource(kind: u8, root: u8, dwords: u8, user: u8, slot: u8) -> Vec<u8> {
        let mut record = vec![0_u8; 32];
        record[0] = 0x41;
        record[4] = kind;
        record[5] = root;
        record[0x14] = dwords;
        record[0x15] = user;
        record[0x16] = slot;
        record
    }

    /// A compute program's parts, in one wave of 32, that reads a root
    /// view at user data 16 and 16 root constants at user data 20 as the
    /// console's driver spills them, from the table whose address its
    /// first two user registers hold, and writes the constants where the
    /// view points.
    pub(crate) fn spilling_parts() -> ComputeParts {
        let mut packet = vec![0_u8; 0x1c];
        packet[0x0c..0x12].copy_from_slice(&[32, 0, 1, 0, 1, 0]);
        packet[0x12] = 1 << 4;
        packet[0x18..0x1c].copy_from_slice(&(4_u32 << 1).to_le_bytes());
        let mut words: Vec<u32> = vec![
            0x8703_FF01,
            0x0000_00FF,
            0xBE82_0300,
            0xF404_0101,
            0xFA00_0000,
            0xF410_0201,
            0xFA00_0010,
            0xBF8C_C07F,
            0x7E04_0280,
        ];
        for index in 0..16 {
            words.extend([0x7E02_0208 + index, 0xDC70_8000 + 4 * index, 0x0004_0102]);
        }
        words.push(0xBF81_0000);
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let dwords = u32::try_from(words.len()).unwrap();
        let mut metadata: Vec<u8> = [0x403_u32, 0x4c, dwords, 0, 0, 0x40]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        metadata.extend(resource(3, 1, 4, 16, 0));
        metadata.extend(resource(2, 0, 16, 20, 1));
        let mut digest = vec![0x43_u8, 0, 0, 0];
        digest.resize(32, 0);
        metadata.extend(digest);
        ComputeParts {
            packet,
            code,
            metadata,
        }
    }

    /// A compute pipeline made from a stage's own parts is built by a
    /// worker when a dispatch waits for it, with what its context needs.
    /// Skipped without a Direct3D 12 device.
    #[test]
    fn builds_compute_pipelines() {
        let Some(_card) = crate::host::card() else {
            return;
        };
        let key = [0xC5; 32];
        let description = Description {
            kind: Kind::Compute,
            key,
            stages: vec![StageSource {
                stage: Stage::Cs,
                digest: [0x5A; 16],
                source: Source::Archive,
                fallback: Some(Arc::new(compute_parts())),
            }],
            state: None,
        };
        let (pipeline, new) = intern(Method::DeserializeCompute, description.clone());
        assert!(new);
        let (again, new) = intern(Method::DeserializeCompute, description);
        assert!(!new && Arc::ptr_eq(&pipeline, &again));
        let built = pipeline.wait().as_ref().unwrap();
        assert_eq!((pipeline.kind(), pipeline.key()), (Kind::Compute, &key));
        assert!(pipeline.built().is_some());
        assert_eq!(built.topology, Topology::Undefined);
        assert!(unsafe { built.pipeline.GetCachedBlob() }.is_ok());
        let stage = &built.stages[0];
        assert_eq!(stage.parameter, root::COMPUTE);
        assert_eq!(stage.code.len(), 0);
        assert_eq!(
            stage.recipe.ops(),
            &[Op::Constants {
                user: 0,
                slot: 3,
                offset: 0,
                count: 2
            }]
        );
        let root = console_root();
        let mut constants = [0_u32; 64];
        constants[4] = 0xAB;
        constants[5] = 0xCD;
        let inputs = RootInputs {
            root: &root,
            arguments: &[0; 64],
            constants: &constants,
            view_heap: 0,
            sampler_heap: 0,
        };
        let context = stage.context(&inputs, 0, 0);
        assert_eq!(&context[..2], &[0xAB, 0xCD]);
        assert_eq!(context[32], 1);
    }

    /// An ordinary draw waits for a pipeline only while a worker builds it,
    /// a patient one while it is queued too, neither longer than its
    /// budget.
    #[test]
    fn waits_only_for_pipelines_being_built() {
        let budget = Duration::from_millis(30);
        assert!(keeps_waiting(
            false,
            true,
            Duration::from_millis(20),
            budget
        ));
        assert!(!keeps_waiting(false, true, budget, budget));
        assert!(keeps_waiting(false, false, Duration::ZERO, budget));
        assert!(!keeps_waiting(false, false, TAKE_GRACE, budget));
        assert!(!keeps_waiting(false, false, Duration::ZERO, Duration::ZERO));
        assert!(keeps_waiting(
            true,
            false,
            Duration::from_millis(20),
            budget
        ));
        assert!(!keeps_waiting(true, false, budget, budget));
    }

    /// A pass over the screen or a dispatch waits for one pipeline as long
    /// as its kind's budget at most over every frame, ordinary draws only
    /// for the rest of a frame.
    #[test]
    fn one_pipeline_holds_frames_back_once() {
        let compute = Wait::Compute.per_pipeline().unwrap_or_default();
        assert!(!compute.is_zero());
        assert_eq!(allowance(Wait::Compute, Duration::ZERO), compute);
        assert_eq!(allowance(Wait::Compute, compute / 2), compute / 2);
        assert!(allowance(Wait::Compute, compute).is_zero());
        assert!(allowance(Wait::Screen, Duration::from_secs(600)).is_zero());
        assert_eq!(
            allowance(Wait::Ordinary, Duration::from_secs(600)),
            Duration::MAX
        );
    }

    /// Waits at once count once against a frame's budget, waits one after
    /// another add up, and a new frame starts with the whole budget.
    #[test]
    fn waits_share_a_frame_budget() {
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let budget = Duration::from_millis(100);
        let mut spent = Spent {
            frame: 1,
            waited: Duration::ZERO,
            waiting: 0,
            since: None,
        };
        assert_eq!(spent.begin(1, at(0), budget), budget);
        assert_eq!(spent.begin(1, at(30), budget), Duration::from_millis(70));
        spent.finish(1, at(40));
        spent.finish(1, at(50));
        assert_eq!(spent.by(at(50)), Duration::from_millis(50));
        assert_eq!(spent.begin(1, at(90), budget), Duration::from_millis(50));
        spent.finish(1, at(140));
        assert!(spent.begin(1, at(150), budget).is_zero());
        assert_eq!(spent.begin(2, at(150), budget), budget);
    }
}
