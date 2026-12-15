//! Pipelines left out by choice, spec 09 3.18: a record whose stage is one
//! of them is never queued or made, and a draw or dispatch asking for it is
//! dropped and counted. The first reason that applies: a stage named by its
//! short hash in `RAVANA_LEAVE_OUT`, a comma list of 16 hex digits each,
//! others ignored, which by default names the pass that compacts one of the
//! title's heaps on the card, 11.85 ms of the card's time a frame in the
//! first area played, and with `RAVANA_MIST_PASS=0` the mist pass too,
//! which blends the light mist and fog scatter into the distance, and when
//! set, empty or `none` included, names those it lists instead; on an
//! AMD card, a stage named by its short hash in `RAVANA_AMD_LEAVE_OUT`,
//! which by default names the breakable glass's depth prepass, whose
//! pipeline AMD's own driver fails to compile on RDNA 2 and 4 cards, and
//! names none on RDNA 3 cards, which build it, unless
//! `RAVANA_AMD_RDNA3_GLASS=0`, and none under the compatibility layer,
//! whose Vulkan driver builds it; a
//! program that resolves the hits of traced rays while no structures are
//! built, neither the console builder, `RAVANA_BVH_BUILDER=1`, nor host
//! structures, unless `RAVANA_RT_RESOLVE` is set to anything but 0; and
//! the screen probes' ray activation with
//! `RAVANA_ACTIVATE_RAYS=0`. `RAVANA_RUN_LEFT_OUT` lets programs run
//! again whatever leaves them out: a comma list of short hashes and of
//! sets, `heap-relocation` and `mist` for those two passes, `listed`
//! for every program the list names, `resolves`, `probe-rays`, and `all`.
//! Programs are known by the length and the FNV-1a 64 of a name a
//! container holds after `CS_`, so no name of the title's sits in the
//! source. Each pipeline left out counts the draws and dispatches that
//! asked for it, and a longer line of the meter tells the most asked, with
//! the calls each rule left out.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};

use ravana_core::switches::{Flag, Rule, Text};

use super::Shader;
use super::record::Record;

/// The short hashes left out instead of the defaults, when set.
static LEAVE_OUT: Text = Text::new("RAVANA_LEAVE_OUT");

/// The short hashes left out on an AMD card instead of its defaults, when
/// set.
static AMD_LEAVE_OUT: Text = Text::new("RAVANA_AMD_LEAVE_OUT");

/// Whether AMD's own driver builds the glass prepass on an RDNA 3 card,
/// rather than leaving it out: on unless `0`.
static RDNA3_GLASS: Flag = Flag::new("RAVANA_AMD_RDNA3_GLASS", Rule::OnUnlessZero);

/// The short hashes and sets of programs to run again whatever leaves them
/// out.
static RUN_LEFT_OUT: Text = Text::new("RAVANA_RUN_LEFT_OUT");

/// Keeps the hit resolves while the builder is off: set to anything but 0.
static RT_RESOLVE: Flag = Flag::new("RAVANA_RT_RESOLVE", Rule::SetNotZero);

/// Keeps the screen probes' ray activation: on unless 0.
static ACTIVATE_RAYS: Flag = Flag::new("RAVANA_ACTIVATE_RAYS", Rule::OnUnlessZero);

/// Runs the mist pass: on unless 0, which leaves it out by default as
/// before.
static MIST_PASS: Flag = Flag::new("RAVANA_MIST_PASS", Rule::OnUnlessZero);

/// The short hashes left out by default: the pass that compacts one of the
/// title's heaps.
pub const DEFAULT: [&str; 1] = [HEAP_RELOCATION];

/// The short hashes left out by default with `RAVANA_MIST_PASS=0`: the
/// heap compaction pass and the mist pass.
const WITHOUT_MIST: [&str; 2] = [HEAP_RELOCATION, MIST];

/// The pass that works out the moves compacting one of the title's heaps.
pub const HEAP_RELOCATION: &str = "02384a60fda6f2d0";

/// The mist pass: it mixes the light mist and fog scatter, the blur they
/// give the distance and heat haze into the picture, over the tiles of 16
/// by 16 pixels the game lists for it, dispatched indirectly. The game asks
/// for it once a frame through most of its play; its forms without heat
/// haze or over the whole picture run as the game picks them.
pub const MIST: &str = "731a39171b568298";

/// The short hashes left out by default: the mist pass among them unless
/// `mist`.
fn defaults(mist: bool) -> &'static [&'static str] {
    if mist { &DEFAULT } else { &WITHOUT_MIST }
}

/// The short hashes left out by default on an AMD card run by AMD's own
/// driver: the breakable glass's depth prepass.
pub const AMD_DEFAULT: [&str; 1] = [GLASS_PREPASS];

/// The short hashes left out by default on an AMD card: [`AMD_DEFAULT`]
/// where the workarounds for AMD's own driver apply (`workarounds`) and the
/// card is not one AMD's own driver builds the glass prepass on
/// (`glass_built`), none otherwise, as under the compatibility layer.
pub fn amd_defaults(workarounds: bool, glass_built: bool) -> &'static [&'static str] {
    if workarounds && !glass_built {
        &AMD_DEFAULT
    } else {
        &[]
    }
}

/// Whether AMD's own driver builds the glass prepass on a card of RDNA
/// generation `rdna`: on RDNA 3, as other ports find, unless `switch`,
/// `RAVANA_AMD_RDNA3_GLASS`, is off.
pub const fn glass_built(rdna: u8, switch: bool) -> bool {
    switch && rdna == 3
}

/// The breakable glass's depth prepass, a pixel program whose pipeline
/// AMD's own driver fails to compile on RDNA 2 and 4 cards, ending the
/// run.
pub const GLASS_PREPASS: &str = "cad3ecfdcdcf2a7d";

/// A program known by the length of its name and the name's FNV-1a 64.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Named {
    /// The name's length in bytes.
    pub length: usize,
    /// The FNV-1a 64 of the name.
    pub hash: u64,
}

/// The program that resolves the hits of traced rays.
pub const HIT_RESOLVE: Named = Named {
    length: 20,
    hash: 0x6854_1240_ea05_c84a,
};

/// The program that activates the screen probes' rays.
pub const PROBE_RAYS: Named = Named {
    length: 28,
    hash: 0x4a10_5f92_c2a3_8ecc,
};

/// The FNV-1a 64 of `bytes`.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Where the name of `named` starts in `container`: each `CS_` whose
/// `length` bytes from there hash to its hash.
pub fn places(container: &[u8], named: Named) -> impl Iterator<Item = usize> + '_ {
    container
        .windows(3)
        .enumerate()
        .filter(|(_, window)| *window == b"CS_")
        .map(|(at, _)| at)
        .filter(move |&at| {
            container
                .get(at..at + named.length)
                .is_some_and(|name| fnv1a(name) == named.hash)
        })
}

/// Whether `container` holds the name of `named` anywhere.
pub fn names(container: &[u8], named: Named) -> bool {
    places(container, named).next().is_some()
}

/// The bytes a name found in a container is looked for in: from its `CS_`
/// on, at most this many.
pub const NAME_WINDOW: usize = 64;

/// The bytes from each `CS_` in `container`, [`NAME_WINDOW`] at most or
/// to its end: where [`names`] looks for every name of up to that length,
/// kept so a name is found once the container has left memory.
pub fn name_windows(container: &[u8]) -> Vec<Box<[u8]>> {
    container
        .windows(3)
        .enumerate()
        .filter(|(_, window)| *window == b"CS_")
        .map(|(at, _)| {
            let end = container.len().min(at + NAME_WINDOW);
            Box::from(&container[at..end])
        })
        .collect()
}

/// Whether the name windows `windows` of a container hold the name of
/// `named`, as [`names`] finds it in the container for a name of up to
/// [`NAME_WINDOW`] bytes.
pub fn named_in(windows: &[Box<[u8]>], named: Named) -> bool {
    windows.iter().any(|window| {
        window
            .get(..named.length)
            .is_some_and(|name| fnv1a(name) == named.hash)
    })
}

/// The short hashes `text` lists: 16 hex digits each, trimmed and
/// lowercased, others left out.
pub fn listed(text: &str) -> HashSet<String> {
    text.split(',')
        .map(|entry| entry.trim().to_ascii_lowercase())
        .filter(|entry| entry.len() == 16 && entry.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .collect()
}

/// What runs again whatever leaves it out, as `RAVANA_RUN_LEFT_OUT` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Again {
    /// The short hashes of programs run again.
    pub programs: HashSet<String>,
    /// Every program the list names runs again.
    pub listed: bool,
    /// Every hit resolve runs again.
    pub resolves: bool,
    /// The probes' ray activation runs again.
    pub probe_rays: bool,
}

impl Again {
    /// What `text` lets run again: its short hashes, and its sets
    /// `heap-relocation`, `mist` or as before `heat-haze`, `listed`,
    /// `resolves`, `probe-rays` and `all`; other words left out.
    pub fn of(text: &str) -> Self {
        let mut again = Self {
            programs: listed(text),
            ..Self::default()
        };
        for word in text.split(',').map(|word| word.trim().to_ascii_lowercase()) {
            match word.as_str() {
                "heap-relocation" => {
                    again.programs.insert(HEAP_RELOCATION.to_owned());
                }
                "mist" | "heat-haze" => {
                    again.programs.insert(MIST.to_owned());
                }
                "listed" => again.listed = true,
                "resolves" => again.resolves = true,
                "probe-rays" => again.probe_rays = true,
                "all" => {
                    again.listed = true;
                    again.resolves = true;
                    again.probe_rays = true;
                }
                _ => {}
            }
        }
        again
    }

    /// Whether `shader` runs again whatever leaves it out by name.
    fn names(&self, shader: &Shader) -> bool {
        self.programs.contains(&shader.short)
    }
}

/// What leaves a pipeline out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    /// The short hashes left out.
    pub listed: HashSet<String>,
    /// The short hashes left out on an AMD card.
    pub amd_listed: HashSet<String>,
    /// Whether hit resolves are kept.
    pub keep_resolves: bool,
    /// Whether the probes' ray activation is kept.
    pub keep_probe_rays: bool,
    /// The program that resolves hits.
    pub resolve: Named,
    /// The program that activates the probes' rays.
    pub probe_rays: Named,
    /// What runs again whatever leaves it out.
    pub again: Again,
}

impl Rules {
    /// The rules the switches choose: the short hashes `RAVANA_LEAVE_OUT`
    /// lists when set, else the defaults, the mist pass among them with
    /// `RAVANA_MIST_PASS=0`; on an AMD card those `RAVANA_AMD_LEAVE_OUT`
    /// lists when set, else its defaults, none under the compatibility
    /// layer unless its switch is 0; hit resolves kept with the
    /// builder, host structures or `RAVANA_RT_RESOLVE`; the probes' rays
    /// unless 0; what `RAVANA_RUN_LEFT_OUT` lets run again.
    fn chosen() -> &'static Self {
        static CHOSEN: LazyLock<Rules> = LazyLock::new(|| Rules {
            listed: LEAVE_OUT.get().map_or_else(
                || {
                    defaults(MIST_PASS.on())
                        .iter()
                        .map(|&short| short.to_owned())
                        .collect()
                },
                listed,
            ),
            amd_listed: AMD_LEAVE_OUT.get().map_or_else(
                || {
                    amd_defaults(
                        crate::host::amd_workarounds(),
                        glass_built(crate::host::amd_rdna(), RDNA3_GLASS.on()),
                    )
                    .iter()
                    .map(|&short| short.to_owned())
                    .collect()
                },
                listed,
            ),
            keep_resolves: super::builder::on() || crate::structures::wanted() || RT_RESOLVE.on(),
            keep_probe_rays: ACTIVATE_RAYS.on(),
            resolve: HIT_RESOLVE,
            probe_rays: PROBE_RAYS,
            again: RUN_LEFT_OUT.get().map_or_default(Again::of),
        });
        &CHOSEN
    }

    /// Why a pipeline of `stages` is left out on a card that is an AMD
    /// card where `amd`, the first reason that applies to a stage not run
    /// again; none for one to make.
    pub fn reason(&self, stages: &[Arc<Shader>], amd: bool) -> Option<&'static str> {
        let held = || stages.iter().filter(|shader| !self.again.names(shader));
        if !self.again.listed
            && let Some(shader) = held().find(|shader| self.listed.contains(&shader.short))
        {
            return Some(listed_reason(&shader.short));
        }
        if amd && !self.again.listed && held().any(|shader| self.amd_listed.contains(&shader.short))
        {
            return Some(AMD_LISTED);
        }
        let compute = || held().filter(|shader| shader.stage == "compute");
        let resolves = self.keep_resolves || self.again.resolves;
        if !resolves && compute().any(|shader| named_in(&shader.facts.names, self.resolve)) {
            return Some(RESOLVE);
        }
        let probe_rays = self.keep_probe_rays || self.again.probe_rays;
        if !probe_rays && compute().any(|shader| named_in(&shader.facts.names, self.probe_rays)) {
            return Some(PROBE);
        }
        None
    }
}

/// The reason a program the list names gives.
const LISTED: &str = "a program RAVANA_LEAVE_OUT names";

/// The reason the heap compaction pass gives when the list names it.
const HEAP_LISTED: &str = "the heap compaction pass, which RAVANA_LEAVE_OUT leaves out by default";

/// The reason the mist pass gives when the list names it.
const MIST_LISTED: &str = "the mist pass, which RAVANA_MIST_PASS=0 or RAVANA_LEAVE_OUT leaves out";

/// The reason a program the list names gives, by its short hash: the heap
/// compaction pass and the mist pass name themselves, so the warm can tell
/// what it left out.
fn listed_reason(short: &str) -> &'static str {
    match short {
        HEAP_RELOCATION => HEAP_LISTED,
        MIST => MIST_LISTED,
        _ => LISTED,
    }
}

/// The reason a program the AMD list names gives on an AMD card.
const AMD_LISTED: &str = "a program RAVANA_AMD_LEAVE_OUT names, on an AMD card";

/// The reason a hit resolve with no structures gives.
const RESOLVE: &str = "a resolve of traced rays' hits while no structures are built";

/// The reason the probes' ray activation switched off gives.
const PROBE: &str = "the screen probes' ray activation, switched off";

/// Why a pipeline of `stages` is left out by choice as the switches say,
/// on the run's card, the first reason that applies; none for one to make.
pub fn reason(stages: &[Arc<Shader>]) -> Option<&'static str> {
    Rules::chosen().reason(stages, crate::host::amd_card())
}

/// The pipelines left out that a draw or dispatch asked for.
static ASKED: Mutex<Vec<Weak<Record>>> = Mutex::new(Vec::new());

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// The frames begun when the line last spoke.
static TOLD_AT: AtomicU64 = AtomicU64::new(0);

/// A draw or dispatch asked for `record`, left out: counted on it, and it
/// is kept for the line the first time.
pub fn asked(record: &Arc<Record>) {
    if record.note_left_out_ask() {
        ASKED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::downgrade(record));
        if !SPEAKING.swap(true, Ordering::Relaxed) {
            TOLD_AT.store(crate::frames_begun(), Ordering::Relaxed);
            crate::output::meter::add_speaker(speak);
        }
    }
}

/// The calls a frame each rule left out since the line last spoke, and
/// the pipelines most asked for, each as its stages' short hashes and its
/// calls a frame, the eight most first, with how many pipelines were
/// asked for.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts and frames far below 2^52"
)]
fn speak(_frames: u64, long: bool) {
    if !long {
        return;
    }
    let now = crate::frames_begun();
    let frames = now
        .saturating_sub(TOLD_AT.swap(now, Ordering::Relaxed))
        .max(1) as f64;
    let records: Vec<Arc<Record>> = ASKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter_map(Weak::upgrade)
        .collect();
    let mut asked: Vec<(u64, &Arc<Record>)> = records
        .iter()
        .map(|record| (record.take_left_out_asks(), record))
        .filter(|&(calls, _)| calls > 0)
        .collect();
    if asked.is_empty() {
        return;
    }
    let by = |reason: &str| -> u64 {
        asked
            .iter()
            .filter(|(_, record)| record.left_out() == Some(reason))
            .map(|&(calls, _)| calls)
            .sum()
    };
    let listed = by(LISTED) + by(HEAP_LISTED) + by(MIST_LISTED);
    let (amd, resolves, probes) = (by(AMD_LISTED), by(RESOLVE), by(PROBE));
    asked.sort_by_key(|&(calls, _)| std::cmp::Reverse(calls));
    let most: Vec<String> = asked
        .iter()
        .take(8)
        .map(|(calls, record)| {
            let stages: Vec<&str> = record
                .stages()
                .iter()
                .map(|shader| shader.short.as_str())
                .collect();
            format!("{}:{:.1}", stages.join("+"), *calls as f64 / frames)
        })
        .collect();
    tracing::info!(target: "pipelines", listed = format_args!("{:.1}", listed as f64 / frames), amd_listed = format_args!("{:.1}", amd as f64 / frames), resolves = format_args!("{:.1}", resolves as f64 / frames), probe_rays = format_args!("{:.1}", probes as f64 / frames), pipelines = asked.len(), most = %most.join(" "), "pipelines left out by choice that calls asked for, calls a frame (RAVANA_RUN_LEFT_OUT runs them again)");
}

/// Whether traced hits can be resolved against structures on this card:
/// the game's builder runs, host structures are built, or
/// `RAVANA_RT_RESOLVE` keeps the resolves. It asks the card, so only once
/// the host's device is made.
pub fn hits_resolvable() -> bool {
    super::builder::on() || crate::structures::on() || RT_RESOLVE.on()
}

#[cfg(test)]
mod tests;
