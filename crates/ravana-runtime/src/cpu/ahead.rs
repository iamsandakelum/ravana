//! The console's instructions in the game's code, rewritten before any of
//! it runs (`RAVANA_CONSOLE_REWRITE`, on unless 0). The executable's code
//! sections are searched once at start ([`scan`]), and each `CLZERO`,
//! `MONITORX`, `MWAITX`, `EXTRQ` and `INSERTQ` found becomes a jump to a
//! stub near it that does its work natively ([`stubs`], and SSE4a's
//! trampolines), then jumps back: no fault is taken there again. A
//! `CLZERO` loop runs whole in its stub. An `RDPRU` becomes `rdtsc` in
//! place, the counter the handler gives for it. The game's clearing of a
//! large object, five `CLZERO` loops that each faulted once, about 2,000
//! faults a frame in the streets, took 5.2 us with the handler answering
//! and takes 0.3 us rewritten.
//!
//! A site is left as it is, to the handler, where the processor has the
//! instruction, and where the code around it cannot move or a stub cannot
//! be placed near it; one line at start tells how many were rewritten and
//! left, and why each was left.

mod scan;
mod stubs;
#[cfg(test)]
mod tests;

use std::arch::x86_64::{__cpuid, __cpuid_count};
use std::sync::OnceLock;
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};
use ravana_sys::cpu::Extension;
use ravana_sys::patch::{self, PatchError, detour};
use windows::Win32::System::Threading::TlsAlloc;

use self::scan::{Found, Headers, Image, Kind, Plan, Section, Site};
use self::stubs::Wait;
use super::sse4a;
use crate::crash;
use crate::image::LoadedImage;

/// Whether the console's instructions are rewritten before the game runs:
/// `RAVANA_CONSOLE_REWRITE`, on unless 0.
static CONSOLE_REWRITE: Flag = Flag::new("RAVANA_CONSOLE_REWRITE", Rule::OnUnlessZero);

/// The bytes of an image's headers read.
const HEADERS: usize = 0x1000;

/// Where a thread's own TLS slots start in its block, from `gs`.
const TLS_SLOTS: u32 = 0x1480;

/// The TLS slots a thread's block holds itself.
const OWN_SLOTS: u32 = 64;

/// `int3`, over the bytes a site's jump covers past its five.
const TRAP: u8 = 0xCC;

/// `rdtsc` and `nop`, in place of an `RDPRU`.
const CLOCK: [u8; 3] = [0x0F, 0x31, 0x90];

/// What the processor runs of the console's instructions.
#[derive(Debug, Clone, Copy)]
struct Host {
    /// Whether it has an extension of the console's itself.
    runs: fn(Extension) -> bool,
    /// Whether it has `UMONITOR` and `UMWAIT`.
    waitpkg: bool,
}

impl Host {
    /// This processor.
    fn this() -> Self {
        Self {
            runs: Extension::is_supported,
            waitpkg: waitpkg(),
        }
    }

    /// How a rewritten `MWAITX` waits here: on `UMWAIT`, else watching its
    /// line from two TLS slots, else spinning a short while.
    fn wait(self) -> Wait {
        if self.waitpkg {
            return Wait::Umwait {
                cap: stubs::WAIT_TICKS,
            };
        }
        poll_slots().map_or(Wait::Pause, |(address, hash)| Wait::Poll { address, hash })
    }
}

/// Whether the processor has `UMONITOR` and `UMWAIT`: bit 5 of `ecx` in
/// CPUID leaf 7.
fn waitpkg() -> bool {
    __cpuid(0).eax >= 7 && __cpuid_count(7, 0).ecx & (1 << 5) != 0
}

/// Two of each thread's own TLS slots, as offsets from `gs`, for a watched
/// line's address and hash; taken once, `None` when two are not free.
fn poll_slots() -> Option<(u32, u32)> {
    static SLOTS: OnceLock<Option<(u32, u32)>> = OnceLock::new();
    *SLOTS.get_or_init(|| Some((own_slot()?, own_slot()?)))
}

/// A TLS slot each thread's block holds itself, as an offset from `gs`;
/// `None` when none is free.
fn own_slot() -> Option<u32> {
    let index = unsafe { TlsAlloc() };
    (index < OWN_SLOTS).then(|| TLS_SLOTS + 8 * index)
}

/// What became of a site.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Fate {
    /// The processor runs it: it stays.
    Native,
    /// It is rewritten so.
    Rewritten(Plan),
    /// It stays for the handler: why.
    Left(&'static str),
}

/// What became of an image's sites, and how its rewritten waits wait.
#[derive(Debug)]
struct Outcome {
    /// The sites and the code around them.
    found: Found,
    /// Each site's fate, in their order.
    fates: Vec<Fate>,
    /// How a rewritten `MWAITX` waits.
    wait: Wait,
}

/// Rewrites the console's instructions in the title's executable `image`,
/// mapped and none of its code run, unless `RAVANA_CONSOLE_REWRITE=0`. A
/// line tells how many were rewritten and left.
pub(crate) fn rewrite(image: LoadedImage) {
    if !CONSOLE_REWRITE.on() {
        tracing::info!(target: "cpu", "the game's console instructions are all left to the handler (RAVANA_CONSOLE_REWRITE=0)");
        return;
    }
    let started = Instant::now();
    let Some(headers) = Headers::read(&image.read(0, HEADERS)) else {
        tracing::warn!(target: "cpu", "the game's executable has no headers to read; its console instructions are left to the handler");
        return;
    };
    let Ok(base) = u64::try_from(image.base_address()) else {
        return;
    };
    let view = Image::new(base, mapped(image, &headers), &headers);
    let mut outcome = decide(&view, Host::this());
    apply(&view, &mut outcome);
    tell(&view, &outcome, started);
}

/// The readable sections `headers` names, as `image` maps them.
fn mapped(image: LoadedImage, headers: &Headers) -> Vec<Section<'static>> {
    headers
        .sections
        .iter()
        .filter(|section| section.readable)
        .filter_map(|section| {
            let start = usize::try_from(section.rva).ok()?;
            let length = usize::try_from(section.length).ok()?;
            if start.checked_add(length)? > image.size() {
                return None;
            }
            let at = std::ptr::with_exposed_provenance::<u8>(image.base_address() + start);
            Some(Section {
                rva: section.rva,
                bytes: unsafe { std::slice::from_raw_parts(at, length) },
                code: section.code,
            })
        })
        .collect()
}

/// The sites of `image` and the fate of each on `host`, nothing written
/// yet.
fn decide(image: &Image<'_>, host: Host) -> Outcome {
    let found = scan::find(image);
    let waits = !(host.runs)(Extension::MonitorX)
        && found
            .sites
            .iter()
            .any(|site| site.kind.extension() == Extension::MonitorX);
    let wait = if waits { host.wait() } else { Wait::Pause };
    let mut fates: Vec<Fate> = found
        .sites
        .iter()
        .map(|site| {
            if (host.runs)(site.kind.extension()) {
                return Fate::Native;
            }
            scan::plan(&found, site, wait != Wait::Pause).map_or_else(Fate::Left, Fate::Rewritten)
        })
        .collect();
    refuse_entered(image, &found, &mut fates);
    Outcome { found, fates, wait }
}

/// Leaves to the handler each site whose jump would cover instructions
/// that cannot move out of their function, or that a branch, table or
/// pointer of `image` may enter.
fn refuse_entered(image: &Image<'_>, found: &Found, fates: &mut [Fate]) {
    let mut covered = Vec::new();
    for (site, fate) in found.sites.iter().zip(fates.iter_mut()) {
        let Fate::Rewritten(plan) = fate else {
            continue;
        };
        let Some(run) = found.runs.get(site.run) else {
            continue;
        };
        let inner = plan.covered(site, run);
        if inner.is_empty() {
            continue;
        }
        match scan::movable_from(image, run, site.rva) {
            Ok(()) => covered.extend(inner),
            Err(why) => *fate = Fate::Left(why),
        }
    }
    covered.sort_unstable();
    covered.dedup();
    let entered = scan::entered(image, &covered);
    if entered.is_empty() {
        return;
    }
    for (site, fate) in found.sites.iter().zip(fates.iter_mut()) {
        let Fate::Rewritten(plan) = fate else {
            continue;
        };
        let Some(run) = found.runs.get(site.run) else {
            continue;
        };
        if plan
            .covered(site, run)
            .iter()
            .any(|at| entered.binary_search(at).is_ok())
        {
            *fate = Fate::Left("a branch, table or pointer may enter the code its jump covers");
        }
    }
}

/// Writes each rewrite `outcome` holds over `image`: the stub near the
/// site and the jump to it, or a no-op. A site whose stub or jump cannot
/// be written is left to the handler, its code as it was.
fn apply(image: &Image<'_>, outcome: &mut Outcome) {
    let wait = outcome.wait;
    for (site, fate) in outcome.found.sites.iter().zip(outcome.fates.iter_mut()) {
        let Fate::Rewritten(plan) = fate else {
            continue;
        };
        if let Err(why) = write(image, site, plan, wait) {
            *fate = Fate::Left(why);
        }
    }
}

/// Writes `site`'s rewrite by `plan`, its stub placed near it first.
fn write(image: &Image<'_>, site: &Site, plan: &Plan, wait: Wait) -> Result<(), &'static str> {
    let covered =
        usize::try_from(plan.end(site) - site.rva).map_err(|_| "its code is out of range")?;
    let old = image
        .bytes(site.rva, covered)
        .ok_or("its bytes cannot be read")?
        .to_vec();
    let address = image.base + u64::from(site.rva);
    let new = if *plan == Plan::Nothing {
        stubs::no_op(old.len())
            .ok_or("no no-op has its length")?
            .to_vec()
    } else if *plan == Plan::Clock {
        CLOCK.to_vec()
    } else {
        let length = stub_code(image, site, plan, wait, address)
            .and_then(|code| u64::try_from(code.len()).ok())
            .ok_or("its stub cannot be made")?;
        let stub = patch::place(address, length, |at| stub_code(image, site, plan, wait, at))
            .map_err(placing)?;
        let mut new = vec![TRAP; old.len()];
        new.get_mut(..5)
            .ok_or("it is too short for a jump")?
            .copy_from_slice(&stubs::jump(address, stub).ok_or("its stub is out of reach")?);
        new
    };
    let target = usize::try_from(address).map_err(|_| "its code is out of range")?;
    unsafe { detour::rewrite(target, &old, &new) }.map_err(|_| "its code cannot be written")
}

/// Why a stub could not be placed, as the log says it.
fn placing(error: PatchError) -> &'static str {
    match error {
        PatchError::NoRoom => "no memory is free near it for its stub",
        PatchError::Unwritable => "its stub cannot be written",
        PatchError::OutOfReach | PatchError::Unplaced => "its stub is out of reach",
        PatchError::Mismatch | PatchError::Unreadable => "its code is not as read",
        PatchError::Unregistered => "its stub's unwind data was refused",
    }
}

/// The code of the stub for `site`, rewritten by `plan` and placed at
/// `at`: its work, the instructions its jump covers aimed from there, and
/// the jump back after them; `None` when part of it cannot be made there.
fn stub_code(image: &Image<'_>, site: &Site, plan: &Plan, wait: Wait, at: u64) -> Option<Vec<u8>> {
    let back = image.base + u64::from(plan.end(site));
    let mut code = match (site.kind, plan) {
        (Kind::Sse4a(instruction), _) if plan.moved().is_empty() => {
            return sse4a::trampoline(instruction, at, back);
        }
        (Kind::Sse4a(instruction), _) => {
            let length = u64::try_from(sse4a::trampoline(instruction, at, at)?.len()).ok()?;
            sse4a::trampoline(instruction, at, at + length)?
        }
        (Kind::Clzero { .. }, Plan::Loop { limit, .. }) => stubs::zero_loop(*limit)?,
        (Kind::Clzero { narrow }, Plan::Moved { keep_flags, .. }) => {
            stubs::zero_line(narrow, *keep_flags)
        }
        (Kind::Monitorx { narrow }, _) => stubs::arm(wait, narrow)?,
        (Kind::Mwaitx, _) => stubs::wait_for_line(wait)?,
        (Kind::Clzero { .. } | Kind::Rdpru, _) => return None,
    };
    for &rva in plan.moved() {
        let here = at + u64::try_from(code.len()).ok()?;
        code.extend(scan::moved_code(image, rva, here, site.rva, at)?);
    }
    let here = at + u64::try_from(code.len()).ok()?;
    code.extend(stubs::jump(here, back)?);
    Some(code)
}

/// The sites of each fate, the rewritten ones by kind.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Counts {
    /// Rewritten.
    rewritten: usize,
    /// Left to the handler.
    left: usize,
    /// Run by the processor itself.
    native: usize,
    /// `CLZERO`s rewritten.
    clzero: usize,
    /// `MONITORX`s and `MWAITX`s rewritten.
    waits: usize,
    /// `EXTRQ`s and `INSERTQ`s rewritten.
    sse4a: usize,
    /// `RDPRU`s rewritten.
    rdpru: usize,
}

impl Counts {
    /// The counts of `outcome`.
    fn of(outcome: &Outcome) -> Self {
        let mut counts = Self::default();
        for (site, fate) in outcome.found.sites.iter().zip(&outcome.fates) {
            match fate {
                Fate::Native => counts.native += 1,
                Fate::Left(_) => counts.left += 1,
                Fate::Rewritten(_) => {
                    counts.rewritten += 1;
                    match site.kind.extension() {
                        Extension::Clzero => counts.clzero += 1,
                        Extension::MonitorX => counts.waits += 1,
                        Extension::Rdpru => counts.rdpru += 1,
                        _ => counts.sse4a += 1,
                    }
                }
            }
        }
        counts
    }
}

/// How a rewritten wait waits, as the log says it.
const fn wait_name(wait: Wait, waits: usize) -> &'static str {
    match wait {
        _ if waits == 0 => "none",
        Wait::Umwait { .. } => "umwait",
        Wait::Poll { .. } => "pause, watching the line",
        Wait::Pause => "pause",
    }
}

/// Logs each site left to the handler with why, then the line of counts.
fn tell(image: &Image<'_>, outcome: &Outcome, started: Instant) {
    for (site, fate) in outcome.found.sites.iter().zip(&outcome.fates) {
        if let Fate::Left(why) = fate {
            let place = crash::place(image.base + u64::from(site.rva));
            tracing::info!(target: "cpu", site = %place, "{} is left to the handler: {why}", site.kind.name());
        }
    }
    let counts = Counts::of(outcome);
    let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    tracing::info!(
        target: "cpu",
        rewritten = counts.rewritten,
        left = counts.left,
        native = counts.native,
        clzero = counts.clzero,
        waits = counts.waits,
        sse4a = counts.sse4a,
        rdpru = counts.rdpru,
        wait = wait_name(outcome.wait, counts.waits),
        ms,
        "the game's console instructions: {} rewritten before it runs, {} left to the handler (RAVANA_CONSOLE_REWRITE)",
        counts.rewritten,
        counts.left
    );
}
