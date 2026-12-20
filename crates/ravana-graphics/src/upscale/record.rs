//! An upscaling the game asks for, spec 09 3.23 and 3.24: checked on the
//! game's thread, then recorded by DLSS at that place of the game's list:
//! each texture's copy readied as a compute program's input would be and
//! moved to the state DLSS is told, the mode whose size holds the game's
//! render, the options, the frame's constants and the tags, then
//! `slEvaluateFeature` on the list's PC list, after which what the list
//! had set is set again.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule, Text};
use windows::core::Interface;

use super::abi;
use super::library;
use super::plan::{self, View};
use crate::host::Host;
use crate::list::host::HostList;
use crate::list::object::List;
use crate::object::Object;
use crate::resource::copies::{self, Ask, PcTexture};

/// The colour's place among a request's textures.
pub const COLOUR: usize = 0;

/// The depth's.
pub const DEPTH: usize = 1;

/// The motion vectors'.
pub const MOTION: usize = 2;

/// The exposure's.
pub const EXPOSURE: usize = 3;

/// The reactive mask's.
pub const REACTIVE: usize = 4;

/// The transparency mask's, which DLSS does not read.
pub const TRANSPARENCY: usize = 5;

/// The output's.
pub const OUTPUT: usize = 6;

/// The viewport DLSS's upscaling is set on.
const VIEWPORT: u32 = 1;

/// The model for every mode: `RAVANA_DLSS_PRESET`.
static PRESET: Text = Text::new("RAVANA_DLSS_PRESET");

/// What the jitter is multiplied by: `RAVANA_DLSS_JITTER`.
static JITTER: Text = Text::new("RAVANA_DLSS_JITTER");

/// What the motion vectors' scale is multiplied by: `RAVANA_DLSS_MV`.
static MOTION_BY: Text = Text::new("RAVANA_DLSS_MV");

/// What the jitter and the motion vectors' scale are multiplied by, as
/// `RAVANA_DLSS_JITTER` and `RAVANA_DLSS_MV` ask.
pub(super) fn multipliers() -> ([f32; 2], [f32; 2]) {
    (
        plan::multipliers(JITTER.get()),
        plan::multipliers(MOTION_BY.get()),
    )
}

/// Whether the reactive mask is given to DLSS: `RAVANA_DLSS_REACTIVE`, on
/// unless 0.
static GIVE_REACTIVE: Flag = Flag::new("RAVANA_DLSS_REACTIVE", Rule::OnUnlessZero);

/// One upscaling the game asks for, read from its dispatch.
#[derive(Debug, Clone, Copy)]
pub struct Request {
    /// The game's list.
    pub list: usize,
    /// Its seven textures, each the resource, 0 for none, and the
    /// FidelityFX state it is in: colour, depth, motion vectors, exposure,
    /// reactive mask, transparency mask, output.
    pub textures: [(usize, u32); 7],
    /// The camera and how to read the inputs.
    pub view: View,
    /// The exposure the colour was drawn with.
    pub pre_exposure: f32,
    /// The frame's time in milliseconds.
    pub frame_ms: f32,
    /// The game's camera, read as the dispatch was recorded, for frame
    /// generation.
    pub camera: Option<super::camera::Camera>,
    /// The game's camera, read as the dispatch was recorded, for DLSS's
    /// history through repeated resets ([`super::history`]).
    pub seen: Option<super::camera::Camera>,
}

/// What became of a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// DLSS recorded it: the game's own must not run.
    Taken,
    /// DLSS did not, for this reason.
    Refused(&'static str),
}

/// What the library is asked from one upscaling to the next.
#[derive(Debug, Default)]
struct Asked {
    /// The render size DLSS wants for an output and mode, as it answered.
    sizes: HashMap<([u32; 2], u32), Option<[u32; 2]>>,
    /// The mode, render and output the last options named.
    last: Option<(u32, [u32; 2], [u32; 2])>,
    /// Upscalings recorded so far, which number their frames.
    count: u64,
}

/// The library's state between upscalings, one caller at a time, as its
/// calls are not safe from several threads.
static ASKED: Mutex<Option<Asked>> = Mutex::new(None);

/// The render and output sizes DLSS was last asked to upscale between,
/// each side in 16 bits, the render's width lowest; 0 for none. Stored only
/// when they change, for Ravana's panels.
static SIZES: AtomicU64 = AtomicU64::new(0);

/// Upscalings DLSS recorded since the last line.
static TAKEN: AtomicU64 = AtomicU64::new(0);

/// Upscalings it failed to record since the last line.
static FAILED: AtomicU64 = AtomicU64::new(0);

/// Plain scales run in DLSS's place since the last line.
static SCALED: AtomicU64 = AtomicU64::new(0);

/// Upscalings DLSS recorded with the card's memory over its budget since the
/// last line.
static OVER_BUDGET: AtomicU64 = AtomicU64::new(0);

/// Upscalings DLSS recorded with the scene's samples jittered since the last
/// line, as the game's own upscaler is given them.
static JITTERED: AtomicU64 = AtomicU64::new(0);

/// What the upscalings DLSS recorded since the last line were given beyond
/// their count: those that started their history again and those whose
/// reset it kept its history through, the jitter's least and most and the
/// frame times' least and most.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Spread {
    /// Upscalings that started their history again, as the game asked or
    /// as the console's field-of-view rule did, and DLSS's history passed
    /// on ([`super::history`]).
    pub resets: u64,
    /// Upscalings asked to start their history again whose reset DLSS's
    /// history kept from DLSS, a run of resets that follow each other past
    /// its warm-up.
    pub kept: u64,
    /// The jitter's least, x and y, then its most; none before the first.
    pub jitter: Option<[[f32; 2]; 2]>,
    /// The dispatches' frame times' least and most, in milliseconds; none
    /// before the first.
    pub frame_ms: Option<[f32; 2]>,
    /// The exposures the game drew the colour at, least and most; none
    /// before the first.
    pub pre_exposure: Option<[f32; 2]>,
}

impl Spread {
    /// `self` with one upscaling more, which was asked to start its history
    /// again when `asked` and started it again when `started`, was
    /// jittered by `jitter`, told a frame of `frame_ms` and a colour drawn
    /// at the exposure `pre_exposure`; a NaN leaves the least and most as
    /// they were.
    #[must_use]
    pub fn with(
        self,
        (asked, started): (bool, bool),
        jitter: [f32; 2],
        (frame_ms, pre_exposure): (f32, f32),
    ) -> Self {
        let jitter = Some(self.jitter.map_or([jitter, jitter], |[least, most]| {
            [
                [least[0].min(jitter[0]), least[1].min(jitter[1])],
                [most[0].max(jitter[0]), most[1].max(jitter[1])],
            ]
        }));
        let frame_ms = Some(self.frame_ms.map_or([frame_ms, frame_ms], |[least, most]| {
            [least.min(frame_ms), most.max(frame_ms)]
        }));
        let pre_exposure = Some(
            self.pre_exposure
                .map_or([pre_exposure, pre_exposure], |[least, most]| {
                    [least.min(pre_exposure), most.max(pre_exposure)]
                }),
        );
        Self {
            resets: self.resets + u64::from(started),
            kept: self.kept + u64::from(asked && !started),
            jitter,
            frame_ms,
            pre_exposure,
        }
    }

    /// The jitter's spread in words: each axis's least and most.
    #[must_use]
    pub fn jitter_words(&self) -> String {
        self.jitter.map_or_else(
            || String::from("-"),
            |[least, most]| {
                format!(
                    "x {:.3}..{:.3} y {:.3}..{:.3}",
                    least[0], most[0], least[1], most[1]
                )
            },
        )
    }

    /// The frame times' spread in words.
    #[must_use]
    pub fn frame_ms_words(&self) -> String {
        self.frame_ms.map_or_else(
            || String::from("-"),
            |[least, most]| format!("{least:.1}..{most:.1}"),
        )
    }

    /// The exposures' spread in words.
    #[must_use]
    pub fn pre_exposure_words(&self) -> String {
        self.pre_exposure.map_or_else(
            || String::from("-"),
            |[least, most]| format!("{least:.4}..{most:.4}"),
        )
    }
}

/// The spread of the upscalings DLSS recorded since the last line.
static SPREAD: Mutex<Spread> = Mutex::new(Spread {
    resets: 0,
    kept: 0,
    jitter: None,
    frame_ms: None,
    pre_exposure: None,
});

/// The spread of the upscalings DLSS recorded since the last time asked,
/// which starts again from nothing.
pub fn spread_since() -> Spread {
    std::mem::take(&mut *SPREAD.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Why an upscaling was not recorded, and whether DLSS had set its own state
/// on the PC list by then, which the list's must then replace.
#[derive(Debug, Clone, Copy)]
struct Failure {
    /// The reason, said in the log.
    why: &'static str,
    /// Whether `slEvaluateFeature` ran on the list.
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

/// The reasons said so far, each once.
static SAID: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Whether the published sizes had to choose a mode, said once.
static PUBLISHED_SAID: AtomicBool = AtomicBool::new(false);

/// The render size and the output size DLSS was last asked to upscale
/// between, as it was given them; none before it was asked and after the
/// game let its upscaler go.
pub fn sizes() -> Option<([u32; 2], [u32; 2])> {
    unpacked(SIZES.load(Ordering::Relaxed))
}

/// The render and output sizes `packed` holds as [`SIZES`] does; none for
/// 0.
pub(super) fn unpacked(packed: u64) -> Option<([u32; 2], [u32; 2])> {
    let side = |at: u32| u32::try_from((packed >> at) & 0xFFFF).unwrap_or(0);
    (packed != 0).then(|| ([side(0), side(16)], [side(32), side(48)]))
}

/// `render` and `output` packed as [`SIZES`] holds them, each side kept to
/// 16 bits.
pub(super) fn packed(render: [u32; 2], output: [u32; 2]) -> u64 {
    [render[0], render[1], output[0], output[1]]
        .into_iter()
        .zip([0_u32, 16, 32, 48])
        .fold(0, |packed, (side, at)| {
            packed | (u64::from(side.min(0xFFFF)) << at)
        })
}

/// Upscalings recorded, failed, scaled plainly, recorded over the card's
/// budget and recorded with the scene jittered since the last time asked.
pub fn counts_since() -> [u64; 5] {
    [&TAKEN, &FAILED, &SCALED, &OVER_BUDGET, &JITTERED]
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// Says `why` the upscaler Ravana runs left an upscaling to the game's
/// own, or to a plain scale, once for each reason.
pub fn refused(why: &'static str) {
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    if !said.contains(&why) {
        said.push(why);
        let upscaler = match crate::effective::effective().upscaling.runs {
            ravana_core::graphics::Upscaling::Fsr(_) => "FSR",
            _ => "DLSS",
        };
        tracing::warn!(target: "d3d12", "{upscaler} left an upscaling to the game's own: {why}");
    }
}

/// Notes that an upscaler of Ravana's was asked to upscale from `render`
/// to `output`, for Ravana's panels.
pub(super) fn note_sizes(render: [u32; 2], output: [u32; 2]) {
    SIZES.store(packed(render, output), Ordering::Relaxed);
}

/// Notes that the game let go of the upscaler the panels' sizes were last
/// asked of.
pub(super) fn upscaler_let_go() {
    SIZES.store(0, Ordering::Relaxed);
}

/// The model `RAVANA_DLSS_PRESET` names, read once: the default for none
/// or a name not known, which is said.
fn model() -> u32 {
    static MODEL: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MODEL.get_or_init(|| {
        let Some(name) = PRESET.get() else {
            return 0;
        };
        plan::preset_value(name).unwrap_or_else(|| {
            tracing::warn!(target: "d3d12", name, "RAVANA_DLSS_PRESET names no model of default, e, f, j, k, l or m; DLSS picks its own");
            0
        })
    })
}

/// Whether the address `list` is a list object of Ravana's.
fn is_list(list: usize) -> bool {
    let mut first = [0_u8; 8];
    if list == 0 || !ravana_sys::safe::read(list, &mut first) {
        return false;
    }
    let table = usize::try_from(u64::from_le_bytes(first)).unwrap_or(0);
    [false, true]
        .into_iter()
        .any(|newer| crate::list::methods::list_table(newer).0.as_ptr().addr() == table)
}

/// Whether texture `index` of `request` is given to DLSS: present, the
/// reactive mask only when `RAVANA_DLSS_REACTIVE` allows, the exposure
/// only when the upscaler does not work it out itself.
fn given(request: &Request, index: usize) -> bool {
    request.textures[index].0 != 0
        && index != TRANSPARENCY
        && (index != REACTIVE || GIVE_REACTIVE.on())
        && (index != EXPOSURE || request.view.flags & plan::OWN_EXPOSURE == 0)
}

/// The PC state DLSS is told texture `index` of `request` is in.
fn wanted(request: &Request, index: usize) -> u32 {
    let state = request.textures[index].1;
    if index == OUTPUT {
        plan::write_state(state)
    } else {
        plan::read_state(state)
    }
}

/// Checks `request` on the game's thread, spec 09 3.23 steps 3 to 5: the
/// colour, depth, motion vectors and output there, sizes not empty, and
/// every texture given a copy on the card that can be in the state DLSS is
/// told.
pub(super) fn check(request: &Request) -> Result<(), &'static str> {
    if [COLOUR, DEPTH, MOTION, OUTPUT]
        .into_iter()
        .any(|index| request.textures[index].0 == 0)
    {
        return Err("the colour, depth, motion vectors or output is missing");
    }
    if request.view.render.contains(&0) || request.view.output.contains(&0) {
        return Err("the render or output size is empty");
    }
    for index in [COLOUR, DEPTH, MOTION, EXPOSURE, REACTIVE, OUTPUT] {
        if request.textures[index].0 == 0 {
            continue;
        }
        let Some((copy, _)) = (unsafe { copies::copy_of(request.textures[index].0, Ask::Make) })
        else {
            return Err("a texture has no copy on the card");
        };
        let state = wanted(request, index);
        if copy.legal(state) != state {
            return Err(if index == OUTPUT {
                "the output cannot be written by shaders"
            } else {
                "an input cannot be read by shaders"
            });
        }
    }
    Ok(())
}

/// Runs `work` on the PC list the game's `list` records into, at this
/// place of it, and, when it recorded, sets again on it what the list had
/// set: at once, or with `RAVANA_THIN` written down behind the list's calls
/// before it, as one of them. Whether the list takes the work: a list of
/// Ravana's with a PC list on a host device.
pub(super) fn at_place(
    list: usize,
    work: impl FnOnce(&Host, &mut HostList) -> bool + Send + 'static,
) -> bool {
    if crate::host::made().is_none() || !is_list(list) {
        return false;
    }
    let object = std::ptr::with_exposed_provenance_mut::<std::ffi::c_void>(list);
    if unsafe { Object::<List>::state(object) }
        .lock()
        .host
        .is_none()
    {
        return false;
    }
    let placed = move |this: *mut std::ffi::c_void| unsafe { record_at(this, work) };
    unsafe { crate::list::thin::write(object, placed) };
    true
}

/// [`at_place`] applied on the list at `this`.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn record_at(this: *mut std::ffi::c_void, work: impl FnOnce(&Host, &mut HostList) -> bool) {
    let Some(host) = crate::host::made() else {
        return;
    };
    let title = unsafe { Object::<List>::state(this) };
    let mut fields = title.lock();
    let fields = &mut *fields;
    let Some(current) = fields.host.as_mut() else {
        return;
    };
    current.title_call();
    if !work(host, current) {
        return;
    }
    current.note_work();
    crate::list::record::replay(current, &fields.recorded);
    unsafe {
        crate::draw::targets::bind_targets(
            host,
            current,
            &fields.state.targets,
            fields.state.depth,
        );
    }
}

/// DLSS in place of the game's upscaling `request`, recorded at that place
/// of its list, with `RAVANA_THIN` once the list's calls before it are, a
/// failure to record said and counted then, the output keeping what it
/// had and the list's own state set again once DLSS touched it;
/// [`Outcome::Refused`] with the reason when the list does not take it.
pub fn take(request: &Request) -> Outcome {
    if library::dlss().is_none() {
        return Outcome::Refused("DLSS is not ready on the device");
    }
    if let Err(why) = check(request) {
        return Outcome::Refused(why);
    }
    let asked = *request;
    let placed = at_place(request.list, move |host, list| {
        let evaluated = evaluate(host, list, &asked);
        list.hand_back();
        match evaluated {
            Ok(()) => {
                TAKEN.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(failure) => {
                FAILED.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(
                    target: "d3d12",
                    "DLSS did not record an upscaling: {}; the output keeps what it had",
                    failure.why
                );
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

/// Readies texture `index` of `request` in `list` as DLSS reads or writes
/// it: an input's upload asked as a compute program's view would ask it,
/// the output marked written by the card, and the copy moved to the state
/// DLSS is told; the copy with that state. A copy the title's barriers
/// keep is told in the common state, a laid one taken to the common layout
/// until the evaluation is recorded, as Streamline moves it from there and
/// back.
pub(super) fn ready(
    list: &mut HostList,
    request: &Request,
    index: usize,
) -> Result<(Arc<PcTexture>, u32), &'static str> {
    let resource = request.textures[index].0;
    if index != OUTPUT {
        unsafe { copies::ask_upload(list, resource) };
    }
    let Some((copy, _)) = (unsafe { copies::copy_of(resource, Ask::Make) }) else {
        return Err("a texture has no copy on the card");
    };
    let state = wanted(request, index);
    if index == OUTPUT {
        copy.mark_written();
    }
    if copy.legal(state) != state {
        return Err("a texture cannot take the state DLSS is told");
    }
    if copy.by_title() {
        list.use_laid(
            &copy,
            crate::list::barrier::laid::ACCESS_ANY,
            crate::list::barrier::laid::own::Own::Upscale,
        );
        return Ok((copy, 0));
    }
    list.want(&copy, state);
    Ok((copy, state))
}

/// The mode for `render` within `output`: of those whose size, as DLSS
/// answers it for `model` and keeps in `asked`, holds the render, the
/// smallest; else among the published sizes, said once.
fn mode(
    asked: &mut Asked,
    sizes_of: unsafe extern "C" fn(*const abi::DlssOptions, *mut abi::DlssSizes) -> i32,
    render: [u32; 2],
    output: [u32; 2],
    model: u32,
) -> Option<u32> {
    let mut answers = [None; plan::TRIED.len()];
    for (answer, mode) in answers.iter_mut().zip(plan::TRIED) {
        *answer = *asked.sizes.entry((output, mode)).or_insert_with(|| {
            let options = abi::DlssOptions::at(mode, output, model);
            let mut sizes = abi::DlssSizes::empty();
            let code = unsafe { sizes_of(&raw const options, &raw mut sizes) };
            (code == 0 && sizes.best[0] > 0).then_some(sizes.best)
        });
    }
    let answered = |mode: u32| {
        plan::TRIED
            .iter()
            .position(|&tried| tried == mode)
            .and_then(|index| answers[index])
    };
    plan::mode_among(render, output, &answered).or_else(|| {
        if !PUBLISHED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", ?render, ?output, ?answers, "DLSS's own sizes hold no mode for the game's render; the published ones choose it");
        }
        plan::mode_for(render, output, &|_| None)
    })
}

/// The copies DLSS reads and writes, each with the state it is told,
/// by their places in a request.
type Readied = [Option<(Arc<PcTexture>, u32)>; 7];

/// The places in a request of the inputs [`super::finite`] makes finite,
/// in its order.
const FINITE_INPUTS: [usize; super::finite::INPUTS] = [COLOUR, DEPTH, MOTION];

/// Ravana's finite copies of the colour, depth and motion vectors, each
/// with the state DLSS is told, where the pass made one.
type Finite = super::finite::Swapped;

/// The colour, depth and motion vectors of `textures` made finite in
/// `list` on `host` for an upscaling of `view`, [`super::finite`], the
/// depth's values that are not finite replaced by its far plane's.
fn made_finite(host: &Host, list: &mut HostList, textures: &Readied, view: &View) -> Finite {
    let far = if view.inverted() { 0.0 } else { 1.0 };
    let inputs = FINITE_INPUTS.map(|index| {
        textures[index]
            .as_ref()
            .map(|(copy, state)| (&**copy, *state))
    });
    super::finite::textures(host, list, inputs, far)
}

/// Records DLSS for `request` into `list` on `host`, spec 09 3.24: its
/// jitter, motion scale and exposure made finite, [`super::finite`], the
/// textures readied in the order colour, depth, motion vectors, exposure,
/// reactive mask, output, then the mode, options and constants, their
/// reset as DLSS's history tells it, [`super::history`], the colour,
/// depth and motion vectors copied finite, the tags, and the evaluation,
/// which NIS's sharpening follows when it is asked, [`super::sharpen`];
/// frame generation is given the game's own reset. The history forgets
/// its run where the evaluation is not recorded.
fn evaluate(host: &Host, list: &mut HostList, request: &Request) -> Result<(), Failure> {
    let (Some(library), Some(dlss)) = (library::library(), library::dlss()) else {
        return Err("Streamline is not ready".into());
    };
    let mut finite = *request;
    super::finite::scalars(&mut finite.view, &mut finite.pre_exposure);
    let request = &finite;
    let mut textures: Readied = Default::default();
    for index in [COLOUR, DEPTH, MOTION, EXPOSURE, REACTIVE, OUTPUT] {
        if given(request, index) {
            textures[index] = Some(ready(list, request, index)?);
        }
    }
    let view = request.view;
    let model = model();
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    let asked = asked.get_or_insert_with(Asked::default);
    let mode = mode(asked, dlss.sizes, view.render, view.output, model)
        .ok_or("no DLSS mode takes the game's render for its output")?;
    let viewport = abi::Viewport::numbered(VIEWPORT);
    set_options(
        dlss,
        &viewport,
        request,
        mode,
        model,
        textures[EXPOSURE].is_none(),
    )?;
    asked.count += 1;
    let changed = asked.last != Some((mode, view.render, view.output));
    asked.last = Some((mode, view.render, view.output));
    if changed {
        SIZES.store(packed(view.render, view.output), Ordering::Relaxed);
    }
    let (token, constants, started) = constants_for(library, &viewport, request, asked.count)?;
    if crate::output::card_times::on() {
        list.time_work(host, crate::output::card_times::Program::Own("dlss"));
    }
    let own = made_finite(host, list, &textures, &view);
    if let Err(failure) = run_tagged(library, list, token, &viewport, (&textures, &own), &view) {
        super::history::forget();
        return Err(failure);
    }
    if let Some((output, state)) = &textures[OUTPUT] {
        super::sharpen::after_dlss(host, list, output, *state, view.flags & plan::HDR != 0);
    }
    if constants.offsets[0] != [0.0, 0.0] {
        JITTERED.fetch_add(1, Ordering::Relaxed);
    }
    {
        let mut spread = SPREAD.lock().unwrap_or_else(PoisonError::into_inner);
        *spread = spread.with(
            (view.reset, started),
            constants.offsets[0],
            (request.frame_ms, request.pre_exposure),
        );
    }
    if super::generation::noting()
        && let (Some(depth), Some(motion)) = (&textures[DEPTH], &textures[MOTION])
        && let Some(number) =
            super::generation::note(inputs(list, depth, motion), view, request.camera)
    {
        list.mark_upscale(number);
    }
    if asked.count == 1 || changed {
        tracing::info!(
            target: "d3d12",
            render = ?view.render,
            output = ?view.output,
            mode = plan::mode_name(mode),
            model,
            hdr = view.flags & plan::HDR != 0,
            inverted_depth = view.inverted(),
            own_exposure = textures[EXPOSURE].is_none(),
            reactive = textures[REACTIVE].is_some(),
            jitter = ?constants.offsets[0],
            motion = ?constants.offsets[1],
            near = view.near,
            far = view.far,
            fov = view.fov_y,
            upscalings = asked.count,
            "DLSS upscales in the game's place"
        );
    }
    Ok(())
}

/// Asks Streamline for the token of DLSS's upscaling `number` and gives that
/// frame on `viewport` the constants of `request`'s view, their reset as
/// DLSS's history tells it, [`super::history`]: the token, the constants
/// and whether DLSS starts its history again.
///
/// # Errors
///
/// Returns why Streamline gave no token or refused the constants, the
/// history then forgetting its run.
fn constants_for(
    library: &library::Library,
    viewport: &abi::Viewport,
    request: &Request,
    number: u64,
) -> Result<(*mut abi::Token, abi::Constants, bool), Failure> {
    let frame = u32::try_from(number & u64::from(u32::MAX)).unwrap_or(0);
    let mut token: *mut abi::Token = std::ptr::null_mut();
    let code = unsafe { (library.new_token)(&raw mut token, &raw const frame) };
    if code != 0 || token.is_null() {
        return Err("Streamline gave no frame token".into());
    }
    let (jitter_by, motion_by) = multipliers();
    let started = super::history::started(request.view.reset, number, request);
    let told = View {
        reset: started,
        ..request.view
    };
    let constants = told.constants(jitter_by, motion_by);
    let code = unsafe { (library.set_constants)(&raw const constants, token, viewport) };
    if code != 0 {
        super::history::forget();
        tracing::warn!(target: "d3d12", result = abi::result(code), "Streamline refused the frame's constants");
        return Err("Streamline refused the frame's constants".into());
    }
    Ok((token, constants, started))
}

/// Frame generation's depth and motion vectors after an upscaling read
/// `depth` and `motion`, each with the state it was told: Ravana's copies
/// of them recorded into `list` now, as the game may write them again
/// before its present, or the game's own where no copy could be made.
pub(super) fn inputs(
    list: &mut HostList,
    (depth, depth_told): &(Arc<PcTexture>, u32),
    (motion, motion_told): &(Arc<PcTexture>, u32),
) -> [super::generation::Input; 2] {
    use super::generation::Input;
    super::kept::copy_inputs(list, [(depth, *depth_told), (motion, *motion_told)]).map_or_else(
        || {
            [
                Input::Live(Arc::clone(depth)),
                Input::Live(Arc::clone(motion)),
            ]
        },
        |[depth, motion]| [Input::Kept(depth), Input::Kept(motion)],
    )
}

/// Sets DLSS's options on `viewport` for `request`: `mode` at its output,
/// `model` for every mode, its exposure, high dynamic range as the
/// upscaler was made, and DLSS's own exposure when `own_exposure`.
fn set_options(
    dlss: library::Dlss,
    viewport: &abi::Viewport,
    request: &Request,
    mode: u32,
    model: u32,
    own_exposure: bool,
) -> Result<(), &'static str> {
    let mut options = abi::DlssOptions::at(mode, request.view.output, model);
    options.exposure[1] = if request.pre_exposure > 0.0 {
        request.pre_exposure
    } else {
        1.0
    };
    options.hdr = abi::flag(request.view.flags & plan::HDR != 0);
    options.own_exposure = abi::flag(own_exposure);
    let code = unsafe { (dlss.set_options)(std::ptr::from_ref(viewport), &raw const options) };
    if code != 0 {
        tracing::warn!(target: "d3d12", result = abi::result(code), "DLSS refused its options");
        return Err("DLSS refused its options");
    }
    Ok(())
}

/// Tags `textures` for frame `token` on `viewport`, each with the extent
/// `view` gives it, the colour, depth and motion vectors as Ravana's finite
/// copies in `own` where it holds them, and evaluates DLSS into `list`:
/// recorded too when the library finds the card over its budget after,
/// which it says with its own result.
fn run_tagged(
    library: &library::Library,
    list: &HostList,
    token: *mut abi::Token,
    viewport: &abi::Viewport,
    (textures, own): (&Readied, &Finite),
    view: &View,
) -> Result<(), Failure> {
    let parts = [
        (COLOUR, abi::COLOUR_IN_BUFFER, view.render),
        (DEPTH, abi::DEPTH_BUFFER, view.render),
        (MOTION, abi::MOTION_BUFFER, view.motion_covers()),
        (EXPOSURE, abi::EXPOSURE_BUFFER, [1, 1]),
        (REACTIVE, abi::BIAS_BUFFER, view.render),
        (OUTPUT, abi::COLOUR_OUT_BUFFER, view.output),
    ];
    let mut resources: Vec<(abi::Resource, u32, [u32; 2])> = parts
        .iter()
        .filter_map(|&(index, buffer, size)| {
            let made = FINITE_INPUTS
                .iter()
                .position(|&input| input == index)
                .and_then(|place| own[place].as_ref());
            let (raw, state) = if let Some((texture, state)) = made {
                (texture.as_raw(), *state)
            } else {
                let (copy, state) = textures[index].as_ref()?;
                (copy.texture().as_raw(), *state)
            };
            Some((abi::Resource::texture(raw, state), buffer, size))
        })
        .collect();
    let tags: Vec<abi::Tag> = resources
        .iter_mut()
        .map(|(resource, buffer, size)| abi::Tag {
            head: abi::Head::of(abi::KIND_TAG, 1),
            resource: std::ptr::from_mut(resource),
            buffer: *buffer,
            lifecycle: abi::UNTIL_EVALUATE,
            extent: [0, 0, size[0], size[1]],
        })
        .collect();
    let mut inputs: Vec<*const abi::Head> = Vec::with_capacity(tags.len() + 1);
    inputs.push(std::ptr::from_ref(&viewport.head));
    inputs.extend(tags.iter().map(|tag| std::ptr::from_ref(&tag.head)));
    let count = u32::try_from(inputs.len()).unwrap_or(0);
    let code = unsafe {
        (library.evaluate)(
            abi::DLSS,
            token,
            inputs.as_ptr(),
            count,
            list.list().as_raw(),
        )
    };
    match code {
        0 => Ok(()),
        abi::WARN_OUT_OF_VRAM => {
            OVER_BUDGET.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
        _ => {
            tracing::warn!(target: "d3d12", result = abi::result(code), "DLSS refused to evaluate");
            Err(Failure {
                why: "DLSS refused to evaluate",
                touched: true,
            })
        }
    }
}

/// A plain scale of `request`'s colour over its output in DLSS's place,
/// where the game's own cannot run at the sizes asked: the picture moves
/// on rather than keeping its last frame.
pub fn scale_instead(request: &Request, why: &'static str) {
    refused(why);
    let asked = *request;
    let placed = check(request).is_ok()
        && at_place(request.list, move |host, list| {
            let scaled = super::scale::record(host, list, &asked);
            let count = if scaled { &SCALED } else { &FAILED };
            count.fetch_add(1, Ordering::Relaxed);
            scaled
        });
    if !placed {
        FAILED.fetch_add(1, Ordering::Relaxed);
    }
}

/// The game let go of its upscaler: what was submitted is run to its end,
/// then DLSS lets go of what it made for it, spec 09 3.24's last step, and
/// its history forgets any run of resets.
pub fn upscaler_gone() {
    let Some(library) = library::library() else {
        return;
    };
    crate::list::flights::drain_for(crate::list::flights::Why::Synchronous);
    if let Some(host) = crate::host::made() {
        let _ = host.run_now(&[]);
    }
    let viewport = abi::Viewport::numbered(VIEWPORT);
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    let code = unsafe { (library.free)(abi::DLSS, &raw const viewport) };
    if let Some(asked) = asked.as_mut() {
        asked.last = None;
    }
    super::history::forget();
    SIZES.store(0, Ordering::Relaxed);
    tracing::info!(target: "d3d12", result = abi::result(code), "the game let go of its upscaler; DLSS let go of what it made");
}
