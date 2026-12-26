//! A diagnostic, off unless `RAVANA_BARRIER_EVERY` is set: one full barrier
//! before the title's calls, so no call can overlap another on the GPU
//! where the console kept them in order. `1` or `dispatches` puts it before
//! every dispatch, `all` before every draw and mesh dispatch too, and a list
//! of programs' short hashes, apart by commas, before each call of a
//! pipeline with one of those programs. If a fault in the picture goes away
//! with the barriers, a list narrows it down to the call that needs the
//! order. The barrier waits for all work recorded before it and makes its
//! writes seen by all work after it. An indirect execution it stands before
//! never joins a run of others, so each keeps its own barrier. A line a
//! second tells the barriers a frame.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Once, OnceLock};

use ravana_core::switches::Text;

use super::binder::Call;
use crate::host::Host;
use crate::list::host::HostList;
use crate::pipeline::host_build::HostPipeline;

/// Which calls get a full barrier before them: `RAVANA_BARRIER_EVERY`, off
/// unless set.
static EVERY: Text = Text::new("RAVANA_BARRIER_EVERY");

/// The barriers recorded so far.
static BARRIERS: AtomicU64 = AtomicU64::new(0);

/// The calls that get a full barrier before them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Every {
    /// None.
    Off,
    /// Every dispatch.
    Dispatches,
    /// Every draw, mesh dispatch and dispatch.
    All,
    /// Each call of a pipeline with one of these programs, by short hash.
    Programs(Vec<String>),
}

/// The calls the switch's text `text` names, none when unset: `0` or
/// nothing for none, `1` or `dispatches` for every dispatch, `all` for every
/// call, else the programs whose short hashes it lists, apart by commas,
/// any case. A listed word that is not 16 hex digits is passed over, and a
/// list with none left names nothing.
pub fn parse(text: Option<&str>) -> Every {
    match text.map(str::trim) {
        None | Some("" | "0") => Every::Off,
        Some("1" | "dispatches") => Every::Dispatches,
        Some("all") => Every::All,
        Some(listed) => {
            let programs: Vec<String> = listed
                .split(',')
                .map(|short| short.trim().to_ascii_lowercase())
                .filter(|short| {
                    short.len() == 16 && short.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
                .collect();
            if programs.is_empty() {
                Every::Off
            } else {
                Every::Programs(programs)
            }
        }
    }
}

/// The calls that get a barrier this run, read once.
fn every() -> &'static Every {
    static READ: OnceLock<Every> = OnceLock::new();
    READ.get_or_init(|| parse(EVERY.get()))
}

/// Whether `every` puts a barrier before a call of kind `call` of a
/// pipeline whose stages' programs have the short hashes `shorts`.
pub fn wants<'a>(every: &Every, call: Call, mut shorts: impl Iterator<Item = &'a str>) -> bool {
    match every {
        Every::Off => false,
        Every::Dispatches => call == Call::Dispatch,
        Every::All => true,
        Every::Programs(programs) => {
            shorts.any(|short| programs.iter().any(|program| program == short))
        }
    }
}

/// Whether this run puts a barrier before a call of kind `call` of a
/// pipeline whose stages' programs have the short hashes `shorts`: as the
/// switch names, or before every call while the refresh trigger's
/// `barriers` holds (`crate::output::refresh`).
pub fn stands_before<'a>(call: Call, shorts: impl Iterator<Item = &'a str>) -> bool {
    crate::output::refresh::barriers() || wants(every(), call, shorts)
}

/// Records on `pc`, of `host`'s device, one full barrier before a call of
/// kind `call` by `made`, where this run puts one there. The barrier is
/// counted, and the first one is said.
pub fn before(host: &Host, pc: &HostList, call: Call, made: &HostPipeline) {
    static SAID: Once = Once::new();
    let shorts = made.stages.iter().map(|stage| stage.shader.short.as_str());
    if !stands_before(call, shorts) {
        return;
    }
    crate::list::barrier::everything(host.device(), pc.list());
    SAID.call_once(|| {
        crate::output::meter::add_speaker(speak);
        tracing::info!(target: "d3d12", every = ?every(), "a full barrier goes before the title's calls the switch names (RAVANA_BARRIER_EVERY)");
    });
    BARRIERS.fetch_add(1, Ordering::Relaxed);
}

/// Says after the frame line, for a second of `frames` frames, the
/// barriers a frame recorded before the title's calls; nothing for a
/// second with none.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's barriers and frames are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let total = BARRIERS.load(Ordering::Relaxed);
    let since = total.saturating_sub(LAST.swap(total, Ordering::Relaxed));
    if since == 0 || frames == 0 {
        return;
    }
    let barriers = format!("{:.1}", since as f64 / frames as f64);
    tracing::info!(target: "d3d12", barriers, "full barriers a frame before the title's calls (RAVANA_BARRIER_EVERY)");
}

#[cfg(test)]
mod tests {
    use super::{Every, parse, wants};
    use crate::draw::binder::Call;

    /// Unset, empty and `0` name no call; `1` and `dispatches` every
    /// dispatch; `all` every call; a list the programs of its 16-digit hex
    /// words, any case, passing over the rest, and naming nothing when none
    /// is left.
    #[test]
    fn reads_which_calls_get_a_barrier() {
        assert_eq!(parse(None), Every::Off);
        assert_eq!(parse(Some("")), Every::Off);
        assert_eq!(parse(Some("0")), Every::Off);
        assert_eq!(parse(Some("1")), Every::Dispatches);
        assert_eq!(parse(Some(" dispatches ")), Every::Dispatches);
        assert_eq!(parse(Some("all")), Every::All);
        assert_eq!(
            parse(Some("214CAE4F6E1EF745, d511f57ab09c0a90,short,")),
            Every::Programs(vec![
                String::from("214cae4f6e1ef745"),
                String::from("d511f57ab09c0a90"),
            ])
        );
        assert_eq!(parse(Some("nothing,1234")), Every::Off);
    }

    /// Every dispatch gets one with dispatches named, and no draw; every
    /// call with all; with programs named, a call of any pipeline with one
    /// of them in any stage, whatever its kind, and no other.
    #[test]
    fn puts_barriers_before_the_calls_named() {
        let named = parse(Some("214cae4f6e1ef745"));
        let calls = [Call::Draw, Call::Mesh, Call::Dispatch];
        for call in calls {
            assert!(!wants(&Every::Off, call, ["214cae4f6e1ef745"].into_iter()));
            assert_eq!(
                wants(&Every::Dispatches, call, std::iter::empty()),
                call == Call::Dispatch
            );
            assert!(wants(&Every::All, call, std::iter::empty()));
            assert!(wants(
                &named,
                call,
                ["0000000000000001", "214cae4f6e1ef745"].into_iter()
            ));
            assert!(!wants(&named, call, ["0000000000000001"].into_iter()));
        }
    }
}
