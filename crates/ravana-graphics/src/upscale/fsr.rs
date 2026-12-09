//! AMD FSR in place of the game's own upscaler: with an FSR mode chosen,
//! the game's FidelityFX calls go through Ravana as for DLSS, and each
//! upscaler the game makes, its own kept at the shipped sizes, gets one of
//! AMD's on the PC at the sizes it asked, made the first time the host
//! device is there to make it on. Each upscale dispatch is recorded by
//! AMD's at that place of the game's list: the game's dispatch copied whole,
//! the PC's list and textures swapped in, each texture's copy readied as a
//! compute program's input would be, the output marked written, and AMD's
//! told the state each is in, from which it moves them and back; then what
//! the list had set is set again. While a frame generation runs, each
//! upscaling's depth and motion vectors are noted for it as DLSS's are
//! (`super::generation`). The game's question of how long its jitter
//! sequence runs is answered by AMD's. An upscaler the game lets go of goes
//! once the card is past its last upscaling.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_core::switches::Text;

use windows::core::Interface;

use super::ffx::{self, UpscaleCall};
use super::record::{self, Outcome, Request};
use crate::host::Host;
use crate::list::host::HostList;

/// What AMD's upscaler made for a game's own is asked for: its creation
/// flags, the largest render size and the largest output size.
pub type Asked = (u32, [u32; 2], [u32; 2]);

/// AMD's upscalers, by the game's own each stands in for: the context's
/// address, 0 for one refused, which is not asked for again.
static MADE: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);

/// The upscaler version asked for, a version or its first parts.
static FSR_VERSION: Text = Text::new("RAVANA_FSR_VERSION");

/// Whether the upscaler works out the exposure itself: `1` on, `0` off,
/// unset as the game makes it.
static FSR_AUTO_EXPOSURE: Text = Text::new("RAVANA_FSR_AUTO_EXPOSURE");

/// The exposure every upscaling is told the colour was drawn at, in place
/// of the game's; unset the game's.
static FSR_PRE_EXPOSURE: Text = Text::new("RAVANA_FSR_PRE_EXPOSURE");

/// Upscalings AMD's recorded since the last line.
static TAKEN: AtomicU64 = AtomicU64::new(0);

/// Upscalings it failed to record since the last line.
static FAILED: AtomicU64 = AtomicU64::new(0);

/// The reasons said so far, each once.
static SAID: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Why FSR did not record an upscaling, and whether AMD's call ran on the
/// list by then, whose own state the list's must then replace.
#[derive(Debug, Clone, Copy)]
struct Failure {
    /// The reason, said once.
    why: &'static str,
    /// Whether AMD's dispatch ran on the list.
    touched: bool,
}

impl From<&'static str> for Failure {
    fn from(why: &'static str) -> Self {
        Self {
            why,
            touched: false,
        }
    }
}

/// AMD's upscalers, locked.
fn made<T>(work: impl FnOnce(&mut HashMap<usize, usize>) -> T) -> T {
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    work(made.get_or_insert_with(HashMap::new))
}

/// Says `why` once.
fn said(why: &'static str) {
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    if !said.contains(&why) {
        said.push(why);
        tracing::warn!(target: "d3d12", "FSR did not record an upscaling: {why}; the output keeps what it had");
    }
}

/// Upscalings AMD's recorded and failed to record since the last time
/// asked.
pub fn counts_since() -> [u64; 2] {
    [&TAKEN, &FAILED].map(|count| count.swap(0, Ordering::Relaxed))
}

/// The game's creation `flags` with the upscaler's own exposure as `text`
/// sets it: `1`, `on` or `true` on, `0`, `off` or `false` off, anything
/// else as the game asked.
pub fn exposure_flags(flags: u32, text: Option<&str>) -> u32 {
    match text.map(str::trim) {
        Some("1" | "on" | "true") => flags | ffx::AUTO_EXPOSURE,
        Some("0" | "off" | "false") => flags & !ffx::AUTO_EXPOSURE,
        _ => flags,
    }
}

/// The exposure `text` gives every upscaling's colour: a positive, finite
/// number; none for anything else, the game's then kept.
pub fn pre_exposure(text: Option<&str>) -> Option<f32> {
    text?
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|exposure| exposure.is_finite() && *exposure > 0.0)
}

/// The upscaler versions made in turn among those `api` offers on
/// `host`'s card, by their identities, found and said once: the one
/// `RAVANA_FSR_VERSION` names, the version itself or its first parts, `3`
/// for the newest 3.x; on an AMD card then the newest FSR 4, which the card
/// and the files offer together, and the newest 3.1,
/// [`ffx::upscaler_order`]. AMD's own choice is made after them all.
fn upscaler_pins(api: &ffx::Api, host: &Host) -> &'static [u64] {
    static PINS: OnceLock<Vec<u64>> = OnceLock::new();
    PINS.get_or_init(|| {
        let asked = FSR_VERSION.get();
        if asked.is_none() && !host.amd() {
            return Vec::new();
        }
        let offered = ffx::offered(api, host.device(), ffx::MAKE_UPSCALER);
        let pinned = ffx::pinned(&offered, asked, true);
        match (asked, &pinned) {
            (Some(asked), Some((_, name))) => {
                tracing::info!(target: "d3d12", asked, version = %name, "the FSR upscaler is pinned");
            }
            (Some(asked), None) => {
                tracing::warn!(target: "d3d12", asked, "RAVANA_FSR_VERSION names no upscaler AMD offers on the card; Ravana's choice is made");
            }
            (None, _) => {}
        }
        let order = if host.amd() {
            ffx::upscaler_order(&offered, asked)
        } else {
            pinned.into_iter().collect()
        };
        order.into_iter().map(|(id, _)| id).collect()
    })
}

/// The context of AMD's upscaler standing in for the game's `game` among
/// `made`, made with `api` on `host`'s device as `asked` the first time;
/// none when AMD's refused, said once and not asked again.
fn context_in(
    made: &mut HashMap<usize, usize>,
    (api, host): (&ffx::Api, &Host),
    game: usize,
    asked: Asked,
) -> Option<usize> {
    if let Some(&context) = made.get(&game) {
        return (context != 0).then_some(context);
    }
    let (flags, render, output) = asked;
    let flags = exposure_flags(flags, FSR_AUTO_EXPOSURE.get());
    let mut creation = Err(0);
    for pin in upscaler_pins(api, host)
        .iter()
        .map(|&id| Some(id))
        .chain([None])
    {
        creation = ffx::make_upscaler(api, host.device(), flags, (render, output), pin);
        match creation {
            Ok(_) => break,
            Err(code) if pin.is_some() => {
                tracing::warn!(target: "d3d12", code, ?pin, "AMD refused the FSR upscaler of this version; the next is tried");
            }
            Err(_) => {}
        }
    }
    let context = match creation {
        Ok(mut context) => {
            let version = ffx::provider(api, &mut context).unwrap_or_default();
            tracing::info!(target: "d3d12", ?render, ?output, version, "AMD's FSR upscaler is made for the game's");
            context.expose_provenance()
        }
        Err(code) => {
            tracing::warn!(target: "d3d12", code, ?render, ?output, "AMD refused to make an FSR upscaler; the picture is scaled plainly");
            0
        }
    };
    made.insert(game, context);
    (context != 0).then_some(context)
}

/// The game made its upscaler `game` as `asked`: AMD's is made for it at
/// once when the host device is there, else at its first upscaling, what
/// an earlier upscaler of the same address left forgotten.
pub fn upscaler_made(game: usize, asked: Asked) {
    made(|made| {
        made.remove(&game);
        if let (Some(api), Some(host)) = (ffx::api(), crate::host::made()) {
            let _ = context_in(made, (api, host), game, asked);
        }
    });
}

/// The game let go of its upscaler `game`: what was submitted is run to
/// its end, then AMD's made for it goes, and an upscaling still asked of it
/// is refused rather than making another.
pub fn upscaler_gone(game: usize) {
    let Some(context) = made(|made| made.insert(game, 0)).filter(|&context| context != 0) else {
        return;
    };
    crate::list::flights::drain_for(crate::list::flights::Why::Synchronous);
    if let Some(host) = crate::host::made() {
        let _ = host.run_now(&[]);
    }
    let Some(api) = ffx::api() else {
        return;
    };
    let mut context = std::ptr::with_exposed_provenance_mut::<c_void>(context);
    let code = ffx::destroy(api, &mut context);
    record::upscaler_let_go();
    tracing::info!(target: "d3d12", code, "the game let go of its upscaler; AMD's made for it goes");
}

/// The answer to the game's query at `description` of how long the jitter
/// sequence runs for its upscaler `game`, from AMD's made for it; none when
/// there is none, for the game's own to answer.
///
/// # Safety
///
/// `description` is a live query of the jitter sequence's length.
pub unsafe fn jitter_phases(game: usize, description: *mut u64) -> Option<u32> {
    let api = ffx::api()?;
    let query = description.cast::<ffx::JitterPhases>();
    let (render_width, display_width, out) = unsafe {
        let asked = query.read_unaligned();
        (asked.render_width, asked.display_width, asked.phases)
    };
    if out.is_null() {
        return None;
    }
    let phases = made(|made| {
        let context = made.get(&game).copied().filter(|&context| context != 0)?;
        let mut context = std::ptr::with_exposed_provenance_mut::<c_void>(context);
        ffx::jitter_phases(api, &mut context, render_width, display_width)
    })?;
    unsafe { out.write_unaligned(phases) };
    Some(ffx::OK)
}

/// Whether texture `index` of `request` goes to AMD's upscaler: any the
/// game gives, the exposure only when the upscaler does not work it out
/// itself.
fn given(request: &Request, index: usize) -> bool {
    request.textures[index].0 != 0
        && (index != record::EXPOSURE || request.view.flags & super::plan::OWN_EXPOSURE == 0)
}

/// FSR in place of the game's upscaling `request` on its upscaler `game`
/// made as `asked`, from its dispatch `call` copied whole, recorded at that
/// place of its list, with `RAVANA_THIN` once the list's calls before it
/// are, a failure to record said and counted then, the output keeping what
/// it had and the list's own state set again once AMD's touched it;
/// [`Outcome::Refused`] with the reason when the list does not take it.
pub fn take(request: &Request, game: usize, asked: Asked, call: &UpscaleCall) -> Outcome {
    if ffx::api().is_none() {
        return Outcome::Refused("AMD's FidelityFX is not loaded");
    }
    if let Err(why) = record::check(request) {
        return Outcome::Refused(why);
    }
    let request = *request;
    let call = *call;
    let placed = record::at_place(request.list, move |host, list| {
        let recorded = record_at(host, list, &request, (game, asked), call);
        list.hand_back();
        match recorded {
            Ok(()) => {
                TAKEN.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(failure) => {
                FAILED.fetch_add(1, Ordering::Relaxed);
                said(failure.why);
                failure.touched
            }
        }
    });
    if placed {
        Outcome::Taken
    } else {
        Outcome::Refused("the game's list records nowhere")
    }
}

/// Records AMD's upscaling of `request` into `list` on `host`, for the
/// game's upscaler `game` made as `asked`, from the game's dispatch `call`:
/// the textures readied in the order colour, depth, motion vectors,
/// exposure, reactive mask, transparency mask and output, each set into
/// the dispatch with the state it is in, and the PC's list set into it;
/// then, while a frame generation runs, its depth and motion vectors
/// noted for it as DLSS's are, the list carrying the number.
fn record_at(
    host: &Host,
    list: &mut HostList,
    request: &Request,
    (game, asked): (usize, Asked),
    mut call: UpscaleCall,
) -> Result<(), Failure> {
    let api = ffx::api().ok_or("AMD's FidelityFX is not loaded")?;
    let mut readied = Vec::with_capacity(request.textures.len());
    for index in 0..request.textures.len() {
        let resource = if given(request, index) {
            let (copy, state) = record::ready(list, request, index)?;
            let resource = ffx::resource(copy.texture(), state);
            readied.push(Some((copy, state)));
            resource
        } else {
            readied.push(None);
            ffx::no_resource()
        };
        call.set_texture(index, resource);
    }
    call.set_list(list.list().as_raw());
    if let Some(exposure) = pre_exposure(FSR_PRE_EXPOSURE.get()) {
        call.set_pre_exposure(exposure);
    }
    if crate::output::card_times::on() {
        list.time_work(host, crate::output::card_times::Program::Own("fsr"));
    }
    let code = made(|made| {
        let context = context_in(made, (api, host), game, asked)?;
        let mut context = std::ptr::with_exposed_provenance_mut::<c_void>(context);
        Some(ffx::dispatch(api, &mut context, &mut call))
    });
    let code = code.ok_or(Failure::from("AMD made no upscaler for the game's"))?;
    if code != ffx::OK {
        tracing::warn!(target: "d3d12", code, "AMD's upscaler refused a dispatch");
        return Err(Failure {
            why: "AMD's upscaler refused the dispatch",
            touched: true,
        });
    }
    record::note_sizes(request.view.render, request.view.output);
    if super::generation::noting()
        && let (Some(Some(depth)), Some(Some(motion))) =
            (readied.get(record::DEPTH), readied.get(record::MOTION))
        && let Some(number) = super::generation::note(
            record::inputs(list, depth, motion),
            request.view,
            request.camera,
        )
    {
        list.mark_upscale(number);
    }
    Ok(())
}
