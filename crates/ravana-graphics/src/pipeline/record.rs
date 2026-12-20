//! A title pipeline's record, spec 09 3.4: its key, whether it is a pass
//! over the screen or feeds the first scene, where it stands in the build
//! queue, and its host pipeline once made or refused. A record waits on a
//! condition of its own, so a pipeline made wakes only its own waiters,
//! and the result is published under that condition's lock, so a waiter
//! that found none never sleeps past it. A record's quad-mask variant,
//! made when a draw under the console's quad sample mask first needs it,
//! is a record of its own beside it, of the same stages and state under a
//! key of its own: the first 16 bytes of the BLAKE3 hash of the record's
//! key and `quad-mask variant`, which the warm gives the book the same way.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use super::Shader;
use super::host_build::HostPipeline;
use super::state::GraphicsState;

/// A record not in the build queue.
pub const NOT_QUEUED: u8 = 0;

/// A record queued to be made early, before a draw asks for it.
pub const EARLY: u8 = 1;

/// A record a draw or dispatch asked for.
pub const REQUESTED: u8 = 2;

/// A record a worker is making.
pub const MAKING: u8 = 3;

/// The short hashes of the shaders that make the first scene's inputs:
/// six producers of the first scene; the map of the heads' blend shapes,
/// a pass run once whose loss leaves faces without skin, eyes or teeth;
/// seven pixel shaders that bake decorations; and six pixel shaders that
/// fill lighting lookup tables once: the environment reflectance, area
/// light and hair scattering tables. Each table is drawn a single time and
/// kept across frames, so a lost draw leaves it zero for the whole run:
/// black skin and dark interiors.
pub const SCENE_INPUTS: [&str; 20] = [
    "970c4fbb3b017c0e",
    "068c90badc86f1fd",
    "e4a7e088c7780ce8",
    "ebe4e53f031f5249",
    "2cc4c197ee29e291",
    "369cbe906ea72764",
    "61e54e90adccaf6a",
    "c0a7fe77b1862e10",
    "0d1575a396dfe513",
    "b7cfd8dda91ebb6b",
    "280967ad158cee0b",
    "fa455c8a3c32577b",
    "d126bcae5d5d8d26",
    "fcee612943c008e0",
    "a467d848ace5810d",
    "8992ac65c3b6b5eb",
    "f9b6e2728e0628b0",
    "1b86ffadd1d70850",
    "8919e24c5ce2816a",
    "2a0d503ba0532798",
];

/// A host pipeline made, or why a pipeline has none.
pub type Made = Result<Arc<HostPipeline>, Arc<str>>;

/// A title pipeline's record.
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a fact of its own that the queue and draws read apart"
)]
pub struct Record {
    /// The first 16 bytes of the hash of its stages and state.
    key: [u8; 16],
    /// Its stages' shaders, in order.
    stages: Vec<Arc<Shader>>,
    /// Its graphics state; none for compute and plain graphics forms.
    state: Option<GraphicsState>,
    /// Whether it is a pass over the screen or makes the first scene's
    /// inputs.
    screen: bool,
    /// Whether a stage makes the first scene's inputs.
    scene_input: bool,
    /// Why it is left out by choice, spec 09 3.18; none for one to make.
    left_out: Option<&'static str>,
    /// Whether it is one of the ray-tracing structure builder's, spec 09
    /// 3.18.
    builds: bool,
    /// Where it stands in the build queue.
    queued: AtomicU8,
    /// Whether a worker took it from the list of slow pipelines.
    from_slow: AtomicBool,
    /// Its host pipeline, or why it has none, once made.
    result: OnceLock<Made>,
    /// Held to check for the result and to publish it.
    done: Mutex<()>,
    /// Woken when the result is published.
    ready: Condvar,
    /// When a draw or dispatch first asked for it.
    asked: OnceLock<(Instant, u64)>,
    /// Whether a draw found it without a result long after its first ask.
    late: AtomicBool,
    /// The draws and dispatches that asked for it while it is left out,
    /// since they were last taken.
    left_out_asks: AtomicU64,
    /// Whether a draw or dispatch asked for it while it is left out.
    left_out_asked: AtomicBool,
    /// Whether it is another record's quad-mask variant: its pixel stage
    /// discards the pixels a draw's quad sample mask leaves out.
    quad_mask: bool,
    /// Its quad-mask variant, made when a draw first needs it.
    masked: OnceLock<Arc<Record>>,
}

/// The key of `stages` with `state`: each stage's name and short hash in
/// order, then the state's canonical bytes, hashed.
fn key_of(stages: &[Arc<Shader>], state: Option<&GraphicsState>) -> [u8; 16] {
    let mut bytes = Vec::new();
    for shader in stages {
        bytes.extend(shader.stage.as_bytes());
        bytes.extend(shader.short.as_bytes());
    }
    if let Some(state) = state {
        state.canonical(&mut bytes);
    }
    let hash = blake3::hash(&bytes);
    let mut key = [0; 16];
    key.copy_from_slice(&hash.as_bytes()[..16]);
    key
}

/// The key of the quad-mask variant of the record whose key is `key`.
fn masked_key(key: [u8; 16]) -> [u8; 16] {
    let mut bytes = key.to_vec();
    bytes.extend(b"quad-mask variant");
    let hash = blake3::hash(&bytes);
    let mut masked = [0; 16];
    masked.copy_from_slice(&hash.as_bytes()[..16]);
    masked
}

/// `key` as 32 hex digits.
fn hex(key: [u8; 16]) -> String {
    key.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

impl Record {
    /// The record of a pipeline of `stages` with `state`, not queued.
    pub fn new(stages: Vec<Arc<Shader>>, state: Option<GraphicsState>) -> Self {
        let key = key_of(&stages, state.as_ref());
        let scene_input = stages
            .iter()
            .any(|shader| SCENE_INPUTS.contains(&shader.short.as_str()));
        let mesh = stages.iter().any(|shader| shader.stage == "mesh");
        let screen_pass = state.as_ref().is_some_and(GraphicsState::screen_pass);
        let left_out = super::left_out::reason(&stages);
        let builds = super::builder::of_builder(&stages);
        Self {
            key,
            stages,
            state,
            screen: (screen_pass && !mesh) || scene_input,
            scene_input,
            left_out,
            builds,
            queued: AtomicU8::new(NOT_QUEUED),
            from_slow: AtomicBool::new(false),
            result: OnceLock::new(),
            done: Mutex::new(()),
            ready: Condvar::new(),
            asked: OnceLock::new(),
            late: AtomicBool::new(false),
            left_out_asks: AtomicU64::new(0),
            left_out_asked: AtomicBool::new(false),
            quad_mask: false,
            masked: OnceLock::new(),
        }
    }

    /// Its quad-mask variant, made the first time: its stages and state,
    /// a key of its own, not queued.
    pub fn masked(&self) -> &Arc<Self> {
        self.masked.get_or_init(|| Arc::new(self.variant()))
    }

    /// Its quad-mask variant made now and kept apart from it, as a book's
    /// entry of the variant reads back: its stages and state under the
    /// variant's key, not queued.
    pub(super) fn variant(&self) -> Self {
        Self {
            key: masked_key(self.key),
            stages: self.stages.clone(),
            state: self.state.clone(),
            screen: self.screen,
            scene_input: self.scene_input,
            left_out: self.left_out,
            builds: self.builds,
            queued: AtomicU8::new(NOT_QUEUED),
            from_slow: AtomicBool::new(false),
            result: OnceLock::new(),
            done: Mutex::new(()),
            ready: Condvar::new(),
            asked: OnceLock::new(),
            late: AtomicBool::new(false),
            left_out_asks: AtomicU64::new(0),
            left_out_asked: AtomicBool::new(false),
            quad_mask: true,
            masked: OnceLock::new(),
        }
    }

    /// Its quad-mask variant's key as 32 hex digits, whether it is made
    /// or not.
    pub fn masked_key_hex(&self) -> String {
        hex(masked_key(self.key))
    }

    /// Whether it is another record's quad-mask variant.
    pub const fn quad_mask(&self) -> bool {
        self.quad_mask
    }

    /// When a draw or dispatch first asked for it, now at the first ask.
    pub fn first_asked(&self) -> Instant {
        self.first_ask().0
    }

    /// The frame a draw or dispatch first asked for it in, the frame begun
    /// now at the first ask.
    pub fn first_frame(&self) -> u64 {
        self.first_ask().1
    }

    /// When and in which frame a draw or dispatch first asked for it, now
    /// at the first ask.
    fn first_ask(&self) -> (Instant, u64) {
        *self
            .asked
            .get_or_init(|| (Instant::now(), crate::frames_begun()))
    }

    /// Notes that a draw or dispatch asks for it: whether this is the
    /// first ask.
    pub fn note_asked(&self) -> bool {
        self.asked
            .set((Instant::now(), crate::frames_begun()))
            .is_ok()
    }

    /// Whether a draw or dispatch has asked for it, no ask noted.
    pub fn was_asked(&self) -> bool {
        self.asked.get().is_some()
    }

    /// Notes that a draw found it without a result long after its first
    /// ask: whether this is the first time.
    pub fn note_late(&self) -> bool {
        !self.late.swap(true, Ordering::AcqRel)
    }

    /// Whether it was noted late, as [`Record::note_late`] notes it,
    /// without noting it.
    #[cfg(test)]
    pub fn is_late(&self) -> bool {
        self.late.load(Ordering::Acquire)
    }

    /// Notes that a draw or dispatch asked for it while it is left out:
    /// whether this is the first time.
    pub fn note_left_out_ask(&self) -> bool {
        self.left_out_asks.fetch_add(1, Ordering::Relaxed);
        !self.left_out_asked.load(Ordering::Relaxed)
            && !self.left_out_asked.swap(true, Ordering::AcqRel)
    }

    /// The draws and dispatches that asked for it while it is left out
    /// since they were last taken.
    pub fn take_left_out_asks(&self) -> u64 {
        self.left_out_asks.swap(0, Ordering::Relaxed)
    }

    /// Its key.
    pub const fn key(&self) -> [u8; 16] {
        self.key
    }

    /// Its key as 32 hex digits.
    pub fn key_hex(&self) -> String {
        hex(self.key)
    }

    /// Its stages' shaders.
    pub fn stages(&self) -> &[Arc<Shader>] {
        &self.stages
    }

    /// Its graphics state, if kept.
    pub const fn state(&self) -> Option<&GraphicsState> {
        self.state.as_ref()
    }

    /// Whether it is a pass over the screen or makes the first scene's
    /// inputs.
    pub const fn screen(&self) -> bool {
        self.screen
    }

    /// Whether a stage makes the first scene's inputs.
    pub const fn scene_input(&self) -> bool {
        self.scene_input
    }

    /// Why it is left out by choice, spec 09 3.18; none for one to make.
    pub const fn left_out(&self) -> Option<&'static str> {
        self.left_out
    }

    /// Whether it is one of the ray-tracing structure builder's, spec 09
    /// 3.18.
    pub const fn builds(&self) -> bool {
        self.builds
    }

    /// Where it stands in the build queue.
    pub fn priority(&self) -> u8 {
        self.queued.load(Ordering::Acquire)
    }

    /// Sets where it stands in the build queue.
    pub fn set_priority(&self, priority: u8) {
        self.queued.store(priority, Ordering::Release);
    }

    /// Whether a worker took it from the list of slow pipelines.
    pub fn slow_taken(&self) -> bool {
        self.from_slow.load(Ordering::Acquire)
    }

    /// Marks it as taken from the list of slow pipelines.
    pub fn mark_slow(&self) {
        self.from_slow.store(true, Ordering::Release);
    }

    /// Its host pipeline, or why it has none, once made.
    pub fn result(&self) -> Option<&Made> {
        self.result.get()
    }

    /// Publishes `made` as its result and wakes its waiters; a second
    /// result is dropped.
    pub fn publish(&self, made: Made) {
        let _held = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self.result.set(made);
        self.ready.notify_all();
    }

    /// Waits for its result for at most `budget`, for ever without one;
    /// the result, none when the budget passed first.
    pub fn wait(&self, budget: Option<Duration>) -> Option<&Made> {
        let deadline = budget.map(|budget| Instant::now() + budget);
        let mut held = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(made) = self.result.get() {
                return Some(made);
            }
            match deadline {
                None => {
                    held = self
                        .ready
                        .wait(held)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return None;
                    }
                    held = self
                        .ready
                        .wait_timeout(held, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::{NOT_QUEUED, Record, SCENE_INPUTS};
    use crate::pipeline::intern;
    use crate::pipeline::state::GraphicsState;

    /// A record says whether a draw asked for it without noting an ask,
    /// and says so once one is noted.
    #[test]
    fn says_whether_a_draw_asked() {
        let record = Record::new(Vec::new(), None);
        assert!(!record.was_asked());
        assert!(!record.was_asked());
        assert!(record.note_asked());
        assert!(record.was_asked());
    }

    /// Spec 09 case 4: publishing another record wakes no waiter of this
    /// one; publishing this one wakes it.
    #[test]
    fn waiters_wake_for_their_own_record() {
        let mine = Arc::new(Record::new(Vec::new(), None));
        let other = Record::new(vec![intern("compute", &[1, 2, 3])], None);
        let woken = Arc::new(AtomicBool::new(false));
        let waiter = {
            let mine = Arc::clone(&mine);
            let woken = Arc::clone(&woken);
            std::thread::spawn(move || {
                let made = mine.wait(None).is_some();
                woken.store(true, Ordering::SeqCst);
                made
            })
        };
        other.publish(Err(Arc::from("other")));
        std::thread::sleep(Duration::from_millis(50));
        assert!(!woken.load(Ordering::SeqCst));
        mine.publish(Err(Arc::from("mine")));
        assert!(waiter.join().unwrap());
        assert!(woken.load(Ordering::SeqCst));
    }

    /// Spec 09 case 5: a wait with no result and a budget of 10 ms gives
    /// none after 10 ms at least; with a result it returns at once.
    #[test]
    fn budgeted_waits() {
        let record = Record::new(Vec::new(), None);
        let started = Instant::now();
        assert!(record.wait(Some(Duration::from_millis(10))).is_none());
        assert!(started.elapsed() >= Duration::from_millis(10));
        record.publish(Err(Arc::from("refused")));
        let started = Instant::now();
        assert!(record.wait(Some(Duration::from_secs(5))).is_some());
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    /// Keys follow the stages and the state; a screen pass is a screen
    /// record unless a stage is a mesh shader; a scene input always is.
    #[test]
    fn keys_and_screens() {
        let vertex = intern("vertex", &[0xA1; 40]);
        let pixel = intern("pixel", &[0xA2; 40]);
        let screen = GraphicsState {
            target_count: 1,
            topology: 3,
            ..GraphicsState::default()
        };
        let pass = Record::new(
            vec![Arc::clone(&vertex), Arc::clone(&pixel)],
            Some(screen.clone()),
        );
        assert!(pass.screen() && !pass.scene_input());
        let same = Record::new(
            vec![Arc::clone(&vertex), Arc::clone(&pixel)],
            Some(screen.clone()),
        );
        assert_eq!(pass.key(), same.key());
        assert_eq!(pass.key_hex().len(), 32);
        let world = Record::new(
            vec![Arc::clone(&vertex), Arc::clone(&pixel)],
            Some(GraphicsState::default()),
        );
        assert!(!world.screen());
        assert_ne!(pass.key(), world.key());
        let mesh = intern("mesh", &[0xA3; 40]);
        let meshed = Record::new(vec![mesh, Arc::clone(&pixel)], Some(screen));
        assert!(!meshed.screen());
        assert_eq!(SCENE_INPUTS.len(), 20);
    }

    /// A record's quad-mask variant is made once, of the same stages and
    /// state under a key of its own, which the record tells before it is
    /// made; the variant stands unqueued. One made apart, as a book's
    /// entry reads back, is the same variant.
    #[test]
    fn quad_mask_variants() {
        let record = Record::new(
            vec![intern("vertex", &[0xB1; 40]), intern("pixel", &[0xB2; 40])],
            Some(GraphicsState::default()),
        );
        let told = record.masked_key_hex();
        let masked = record.masked();
        assert!(Arc::ptr_eq(masked, record.masked()));
        assert!(masked.quad_mask() && !record.quad_mask());
        assert_eq!(masked.key_hex(), told);
        assert_ne!(masked.key(), record.key());
        assert_eq!(masked.stages().len(), 2);
        assert_eq!(masked.state(), record.state());
        assert_eq!(masked.priority(), NOT_QUEUED);
        let apart = record.variant();
        assert!(apart.quad_mask());
        assert_eq!(apart.key(), masked.key());
        assert_eq!(apart.state(), record.state());
        assert_eq!(apart.stages().len(), 2);
    }

    /// A variant's key is the first 16 bytes of the BLAKE3 hash of its
    /// record's key and `quad-mask variant`, as the warm's test of the key
    /// it gives the book pins it too.
    #[test]
    fn variant_keys_are_pinned() {
        let ramp: [u8; 16] = std::array::from_fn(|at| u8::try_from(at).unwrap());
        assert_eq!(
            super::hex(super::masked_key([0; 16])),
            "e7a1c3fd7ef9239532a528fcec77d8f2"
        );
        assert_eq!(
            super::hex(super::masked_key(ramp)),
            "7b456af49142f3bb983b87a602d3a5b4"
        );
    }
}
