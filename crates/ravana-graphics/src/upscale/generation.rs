//! DLSS Frame Generation on Ravana's presents, through NVIDIA Streamline:
//! with `frame_generation` set to one of DLSS's and DLSS upscaling
//! running, the direct queue and the swap chain are made through
//! Streamline's proxies (`super::library`); each upscaling DLSS records
//! copies its depth and motion vectors into textures of Ravana's right
//! after it (`super::kept`), as the game may write them again before its
//! present, and notes them with the camera, the game's own where it is
//! read (`super::camera`), the list that recorded it carrying its number;
//! once that list is submitted the present after it sets the frame's
//! constants and the latency markers the game's frame loop did not set
//! (`super::markers`), the history started again where an upscaling's
//! reset was not presented, where upscalings were skipped, where
//! generation switches on and where the game's camera has none before it,
//! tags those inputs and the part of the back buffer the picture fills,
//! and switches generation on, with as many frames generated for each drawn
//! as asked and the card answers; a present with no upscaling since the
//! last switches it off. What the area outside the picture holds is copied
//! to generated frames unchanged. The frame without the game's interface
//! is tagged where a present has it, the scene plane of two or the copy
//! taken before the game's own interface composite (`super::hudless`),
//! each the size of the picture's place; with it, the game's interface
//! plane, where no panel of Ravana's shows, so the two make the picture,
//! and the interface is then put back over generated frames. Without it,
//! while Ravana's panels show, their layer is tagged as the interface at
//! the picture's place, and tagged no more if the library refuses it.
//! Frames shown, the generation's status and its memory are read after
//! each present, and told once a second.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::IDXGIFactory2;
use windows::core::Interface;

use super::abi;
use super::camera::Camera;
use super::library::{self, Generation, Library};
use super::plan::View;
use crate::resource::copies::PcTexture;

/// One of frame generation's inputs as it is tagged.
#[derive(Debug, Clone)]
pub(crate) enum Input {
    /// Ravana's copy, made right after the upscaling read the game's,
    /// resting in [`super::kept::INPUT_REST`].
    Kept(ID3D12Resource),
    /// The game's texture's copy, in the state the lists submitted leave
    /// it in.
    Live(Arc<PcTexture>),
}

impl Input {
    /// The input's texture with the card's state it rests in at the
    /// present, for FSR's frame generation.
    pub(crate) fn card(&self) -> (ID3D12Resource, u32) {
        match self {
            Self::Kept(texture) => (
                texture.clone(),
                u32::try_from(super::kept::INPUT_REST.0).unwrap_or(0),
            ),
            Self::Live(copy) => (copy.texture().clone(), copy.state_now()),
        }
    }

    /// The input as frame generation is given it, with its state.
    fn resource(&self) -> abi::Resource {
        match self {
            Self::Kept(texture) => abi::Resource::texture(
                texture.as_raw(),
                u32::try_from(super::kept::INPUT_REST.0).unwrap_or(0),
            ),
            Self::Live(copy) => abi::Resource::texture(copy.texture().as_raw(), copy.state_now()),
        }
    }
}

/// The viewport frame generation runs on, as Streamline asks.
const VIEWPORT: u32 = 0;

/// The swap chain's back buffers, as frame generation is told.
const BACK_BUFFERS: u32 = 2;

/// Upscalings kept noted for lists not submitted yet, the oldest let go.
const NOTED_KEPT: u64 = 16;

/// Whether the swap chain is Streamline's proxy, made for frame generation.
static PROXIED: AtomicBool = AtomicBool::new(false);

/// Upscalings noted so far, which number them.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// The number of the upscaling the last present tagged.
static PRESENTED: AtomicU64 = AtomicU64::new(0);

/// One upscaling's inputs, for the present after its list's submission.
#[derive(Debug, Clone)]
struct Noted {
    /// Its number.
    number: u64,
    /// The depth.
    depth: Input,
    /// The motion vectors.
    motion: Input,
    /// The camera and how to read the inputs.
    view: View,
    /// The game's camera, read as its dispatch was recorded.
    camera: Option<Camera>,
}

/// Upscalings noted in lists not submitted yet.
static PENDING: Mutex<Vec<Noted>> = Mutex::new(Vec::new());

/// The newest upscaling submitted.
static SUBMITTED: Mutex<Option<Noted>> = Mutex::new(None);

/// What is switched between presents, one present at a time.
#[derive(Debug)]
struct Switched {
    /// Whether generation is on.
    on: bool,
    /// Frames generated for each drawn, as last asked.
    generated: u32,
    /// Presents to pass before generation is switched on again after the
    /// card had no room for it.
    held: u32,
    /// Whether the interface is put back over generated frames, as last
    /// asked.
    recompose: bool,
}

/// The state between presents.
static SWITCHED: Mutex<Switched> = Mutex::new(Switched {
    on: false,
    generated: 0,
    held: 0,
    recompose: false,
});

/// Frames shown for each the game draws while generation is on, 1 while
/// it is off.
static SHOWN_EACH: AtomicU32 = AtomicU32::new(1);

/// Presents that pass before generation, held off as the card had no room
/// for it, is asked again.
const HELD_PRESENTS: u32 = 300;

/// Whether generation was said held off for want of room on the card.
static HELD_SAID: AtomicBool = AtomicBool::new(false);

/// Presents with generation on and off since the last line, and frames it
/// presented.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Where [`COUNTS`] counts presents with generation on.
const ON: usize = 0;

/// Where it counts presents with it off.
const OFF: usize = 1;

/// Where it counts the frames it presented.
const SHOWN: usize = 2;

/// The generation's status as last read.
static STATUS: AtomicU32 = AtomicU32::new(0);

/// Whether generation is to be switched on again with more frames: when it
/// was switched on, the most it makes was not known yet.
static RAISE: AtomicBool = AtomicBool::new(false);

/// Whether a failed present was said.
static FAILED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the library refused the panels' layer as the interface: it is
/// tagged no more.
static INTERFACE_REFUSED: AtomicBool = AtomicBool::new(false);

/// The card memory generation estimates it takes, in bytes, as last read.
static CARD_BYTES: AtomicU64 = AtomicU64::new(0);

/// The frames shown for each the title presented over the last line's
/// second, as f64 bits; 0 before a line.
static PER_FRAME: AtomicU64 = AtomicU64::new(0);

/// Whether the swap chain is Streamline's proxy, made for frame generation.
pub fn proxied() -> bool {
    PROXIED.load(Ordering::Acquire)
}

/// Whether frame generation runs: its functions fetched and the swap chain
/// Streamline's proxy.
pub fn running() -> bool {
    proxied() && library::generation().is_some()
}

/// Whether upscalings' inputs are noted for a frame generation that runs:
/// DLSS's, or FSR's on AMD's swap chain.
pub(crate) fn noting() -> bool {
    running() || super::fsr_frames::running()
}

/// What a present prepares for FSR's frame generation: the depth and the
/// motion vectors, each with the card's state it rests in, and the camera.
#[derive(Debug, Clone)]
pub(crate) struct Fresh {
    /// The depth.
    pub depth: (ID3D12Resource, u32),
    /// The motion vectors.
    pub motion: (ID3D12Resource, u32),
    /// The camera and how to read the inputs, its history started again
    /// where an upscaling was missed.
    pub view: View,
}

/// The newest upscaling submitted since the last present took one, for
/// FSR's frame generation, now taken, its history started again where it
/// says so or upscalings between were never presented: none when there is
/// none.
pub(crate) fn take_fresh() -> Option<Fresh> {
    let noted = SUBMITTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .filter(|noted| noted.number > PRESENTED.load(Ordering::Relaxed))
        .cloned()?;
    let presented = PRESENTED.swap(noted.number, Ordering::Relaxed);
    let mut view = noted.view;
    view.reset = starts_again(noted.number, presented, true, view.reset);
    Some(Fresh {
        depth: noted.depth.card(),
        motion: noted.motion.card(),
        view,
    })
}

/// The card memory frame generation estimates it takes, in bytes, as last
/// read while it runs; 0 when it does not run.
pub fn card_bytes() -> u64 {
    if running() {
        CARD_BYTES.load(Ordering::Relaxed)
    } else {
        0
    }
}

/// The frames shown for each the title presented, over the last second
/// told, as the library counted the frames it presented: only while frame
/// generation runs and made frames of its own that second, never a guess.
pub fn shown_per_frame() -> Option<f64> {
    let per_frame = f64::from_bits(PER_FRAME.load(Ordering::Relaxed));
    (running() && per_frame > 0.0).then_some(per_frame)
}

/// Frames to generate for each drawn: those shown less one, at least one
/// and no more than `most`.
fn generated(most: u32) -> u32 {
    let shown = crate::effective::effective().frame_generation.runs.count();
    shown.saturating_sub(1).clamp(1, most.max(1))
}

/// Streamline's proxy of `factory` and the direct queue's proxy, to make
/// the swap chain with, while frame generation runs; none, said, to make
/// it as before.
pub(crate) fn swap_chain_factory(
    factory: &IDXGIFactory2,
) -> Option<(IDXGIFactory2, ID3D12CommandQueue)> {
    let library = library::library()?;
    library::generation()?;
    let queue = library::proxies()?.queue.clone();
    let mut raw = factory.as_raw();
    let code = unsafe { (library.upgrade)(&raw mut raw) };
    if code != 0 || raw.is_null() || raw == factory.as_raw() {
        tracing::warn!(target: "d3d12", result = abi::result(code), "DLSS Frame Generation stays off: Streamline made no proxy of the factory");
        return None;
    }
    Some((unsafe { IDXGIFactory2::from_raw(raw) }, queue))
}

/// The swap chain was made through Streamline's proxy, `proxied`, or not
/// after all for `error`, frame generation then staying off.
pub(crate) fn swap_chain_made(proxied: bool, error: Option<&windows::core::Error>) {
    PROXIED.store(proxied, Ordering::Release);
    if proxied {
        tracing::info!(target: "d3d12", "the swap chain is Streamline's proxy: DLSS Frame Generation runs on its presents");
    } else {
        tracing::warn!(target: "d3d12", error = error.map_or_else(String::new, ToString::to_string), "DLSS Frame Generation stays off: the swap chain could not be made through Streamline's proxy");
    }
}

/// Frames shown for each the game draws: those generated and the drawn one
/// while generation is on, 1 while it is off or does not run.
pub fn shown_each() -> u32 {
    if running() {
        SHOWN_EACH.load(Ordering::Relaxed).max(1)
    } else {
        1
    }
}

/// Notes the inputs of an upscaling DLSS or FSR records, its depth and
/// motion vectors `inputs` with `view` and the game's `camera` read as its
/// dispatch was recorded, for the present after its list's submission; its
/// number, for the list to carry, while a frame generation runs, DLSS's or
/// FSR's.
pub(crate) fn note(inputs: [Input; 2], view: View, camera: Option<Camera>) -> Option<u64> {
    if !noting() {
        return None;
    }
    let number = NEXT.fetch_add(1, Ordering::Relaxed) + 1;
    let [depth, motion] = inputs;
    let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    pending.retain(|noted| number.saturating_sub(noted.number) < NOTED_KEPT);
    pending.push(Noted {
        number,
        depth,
        motion,
        view,
        camera,
    });
    Some(number)
}

/// A list that noted upscaling `number` was submitted, in submission
/// order, before the present after it: the newest submitted is what that
/// present tags, keeping the reset of one it takes the place of that no
/// present took.
pub(crate) fn submitted(number: u64) {
    let noted = {
        let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
        let at = pending.iter().position(|noted| noted.number == number);
        at.map(|at| pending.swap_remove(at))
    };
    let Some(mut noted) = noted else {
        return;
    };
    let mut newest = SUBMITTED.lock().unwrap_or_else(PoisonError::into_inner);
    if newest
        .as_ref()
        .is_some_and(|newest| newest.number >= noted.number)
    {
        return;
    }
    noted.view.reset |= newest.as_ref().is_some_and(|earlier| {
        carried_reset(
            earlier.number,
            PRESENTED.load(Ordering::Relaxed),
            earlier.view.reset,
        )
    });
    *newest = Some(noted);
}

/// Whether an upscaling numbered `earlier` with history started again,
/// `reset`, passes that on to the one taking its place, the last presented
/// being `presented`: only when no present took it.
pub(crate) const fn carried_reset(earlier: u64, presented: u64, reset: bool) -> bool {
    reset && earlier > presented
}

/// Whether the history starts again at a present of upscaling `number`,
/// the last presented being `presented`, with generation on before it
/// when `was_on`: when the upscaling says so, when upscalings between were
/// never presented, or when generation switches on.
pub(crate) const fn starts_again(number: u64, presented: u64, was_on: bool, reset: bool) -> bool {
    reset || number > presented + 1 || !was_on
}

/// What a present shows that frame generation may tag beside the depth and
/// motion vectors.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Shows<'a> {
    /// The back buffer's width and height.
    pub back: [u32; 2],
    /// The part of the back buffer the picture fills: top, left, width,
    /// height.
    pub place: [u32; 4],
    /// The frame without the game's interface, the size of the place, with
    /// the state it rests in at the present.
    pub hudless: Option<(&'a ID3D12Resource, u32)>,
    /// The game's interface alone, premultiplied, the size of the place,
    /// with its state.
    pub interface: Option<(&'a ID3D12Resource, u32)>,
    /// Ravana's panels' layer, the size of the back buffer, with the state
    /// it rests in, while they show.
    pub panels: Option<(&'a ID3D12Resource, u32)>,
}

/// The interface a present tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InterfaceTag {
    /// None.
    Untagged,
    /// The game's own interface plane.
    Game,
    /// Ravana's panels' layer.
    Panels,
}

/// What a present's interface tags come to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Parts {
    /// Whether the frame without the interface is tagged.
    pub hudless: bool,
    /// The interface tagged.
    pub interface: InterfaceTag,
}

impl Parts {
    /// The parts for a present showing the frame without the interface
    /// when `hudless`, the game's interface alone when `interface`, and
    /// Ravana's panels when `panels`: the frame without the interface
    /// wherever there is one, the game's interface with it only where no
    /// panel shows, as the two must make the picture, which the panels lie
    /// over; without it, the panels' layer while they show.
    pub(crate) const fn of(hudless: bool, interface: bool, panels: bool) -> Self {
        let interface = match (hudless, interface, panels) {
            (true, true, false) => InterfaceTag::Game,
            (false, _, true) => InterfaceTag::Panels,
            _ => InterfaceTag::Untagged,
        };
        Self { hudless, interface }
    }

    /// Whether the interface is put back over generated frames: with the
    /// frame without it and the game's interface both tagged.
    pub(crate) const fn recompose(self) -> bool {
        self.hudless && matches!(self.interface, InterfaceTag::Game)
    }
}

/// What a present's start began, for its end.
#[derive(Debug)]
pub(crate) struct Presenting {
    /// The frame.
    frame: u32,
}

/// A token of the library's for `frame`, none where it gives none.
fn token(library: &Library, frame: u32) -> Option<*mut abi::Token> {
    let mut token: *mut abi::Token = std::ptr::null_mut();
    let code = unsafe { (library.new_token)(&raw mut token, &raw const frame) };
    (code == 0 && !token.is_null()).then_some(token)
}

/// Before the swap chain's Present of frame `frame`, showing `shows`: the
/// frame's latency markers the game's frame loop did not set
/// ([`super::markers`]), and, when an upscaling was submitted since the
/// last present, its constants and tags, generation switched on, with the
/// interface put back over generated frames where its tags allow; with
/// none, switched off; then its present start. What the present's end
/// needs, while frame generation runs.
pub(crate) fn present_begins(frame: u64, shows: &Shows<'_>) -> Option<Presenting> {
    if !running() {
        return None;
    }
    let library = library::library()?;
    let generation = library::generation()?;
    let frame = u32::try_from(frame & u64::from(u32::MAX)).unwrap_or(0);
    let token = token(library, frame)?;
    let mut switched = SWITCHED.lock().unwrap_or_else(PoisonError::into_inner);
    super::markers::present_begins(u64::from(frame));
    let viewport = abi::Viewport::numbered(VIEWPORT);
    let fresh = SUBMITTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .filter(|noted| noted.number > PRESENTED.load(Ordering::Relaxed))
        .cloned();
    let parts = Parts::of(
        shows.hudless.is_some(),
        shows.interface.is_some(),
        shows.panels.is_some() && !INTERFACE_REFUSED.load(Ordering::Relaxed),
    );
    let mut tagged = None;
    let on = fresh.is_some_and(|mut noted| {
        let presented = PRESENTED.swap(noted.number, Ordering::Relaxed);
        let anew = noted.view.reset || super::camera::reset_due(noted.camera.as_ref(), &noted.view);
        noted.view.reset = starts_again(noted.number, presented, switched.on, anew);
        tagged = tag(library, token, &viewport, &noted, (shows, parts));
        tagged.is_some()
    });
    let on = on && (switched.on || room_for_generation(&mut switched));
    let raise = on && switched.on && RAISE.swap(false, Ordering::Relaxed);
    let recompose = on && tagged.is_some_and(Parts::recompose);
    if on != switched.on || raise || (on && recompose != switched.recompose) {
        switch(
            generation,
            &viewport,
            (on, recompose),
            shows.back,
            &mut switched,
        );
    }
    let counted = if switched.on { ON } else { OFF };
    COUNTS[counted].fetch_add(1, Ordering::Relaxed);
    drop(switched);
    super::markers::present_starts(u64::from(frame));
    Some(Presenting { frame })
}

/// Whether generation, off, may be switched on: the card has room for its
/// buffers, else it is held off for [`HELD_PRESENTS`] presents, said once,
/// as switching it on over a full card pages the card's memory out.
fn room_for_generation(switched: &mut Switched) -> bool {
    if switched.held > 0 {
        switched.held -= 1;
        return false;
    }
    if crate::resource::room::has_room() {
        return true;
    }
    switched.held = HELD_PRESENTS;
    if !HELD_SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", "DLSS Frame Generation is held off: the card has no room for its buffers, and switching it on would page the card's memory out");
    }
    false
}

/// Sets `noted`'s constants for the frame of `token` on `viewport`, with
/// the game's camera where it is taken and the history started again when
/// it has none before it, and tags its depth and motion vectors, the back
/// buffer's part the picture fills and of what `shows` holds the parts
/// `parts` asks: the frame without the interface and the game's interface
/// each over the whole of itself, the size of the place, and Ravana's
/// panels' layer at the place. The parts that took, none when the inputs
/// did not: a refused interface is said and the tags set again without it,
/// the panels' layer tagged no more once refused.
fn tag(
    library: &Library,
    token: *mut abi::Token,
    viewport: &abi::Viewport,
    noted: &Noted,
    (shows, parts): (&Shows<'_>, Parts),
) -> Option<Parts> {
    let view = noted.view.planes_in_order();
    let (jitter_by, motion_by) = super::record::multipliers();
    let mut constants = view.constants(jitter_by, motion_by);
    super::camera::fill(&mut constants, noted.camera.as_ref(), &view);
    let set = unsafe { (library.set_constants)(&raw const constants, token, viewport) };
    let mut depth = noted.depth.resource();
    let mut motion = noted.motion.resource();
    let resource = |given: Option<(&ID3D12Resource, u32)>| {
        given.map(|(texture, state)| abi::Resource::texture(texture.as_raw(), state))
    };
    let mut hudless = resource(shows.hudless.filter(|_| parts.hudless));
    let mut interface = resource(match parts.interface {
        InterfaceTag::Game => shows.interface,
        InterfaceTag::Panels => shows.panels,
        InterfaceTag::Untagged => None,
    });
    let [_, _, width, height] = shows.place;
    let whole = [0, 0, width, height];
    let covers = view.motion_covers();
    let mut tags = vec![
        tag_of(
            &raw mut depth,
            abi::DEPTH_BUFFER,
            [0, 0, view.render[0], view.render[1]],
        ),
        tag_of(
            &raw mut motion,
            abi::MOTION_BUFFER,
            [0, 0, covers[0], covers[1]],
        ),
        tag_of(std::ptr::null_mut(), abi::BACK_BUFFER, shows.place),
    ];
    if let Some(hudless) = hudless.as_mut() {
        tags.push(tag_of(hudless, abi::HUDLESS_BUFFER, whole));
    }
    let interface_extent = if parts.interface == InterfaceTag::Panels {
        shows.place
    } else {
        whole
    };
    if let Some(interface) = interface.as_mut() {
        tags.push(tag_of(interface, abi::INTERFACE_BUFFER, interface_extent));
    }
    let set_tags = |tags: &[abi::Tag]| unsafe {
        let count = u32::try_from(tags.len()).unwrap_or(0);
        (library.set_tags)(token, viewport, tags.as_ptr(), count, std::ptr::null_mut())
    };
    let mut took = parts;
    let mut tagged = set_tags(&tags);
    if tagged != 0 && interface.is_some() {
        if parts.interface == InterfaceTag::Panels {
            INTERFACE_REFUSED.store(true, Ordering::Relaxed);
        }
        tracing::warn!(target: "d3d12", result = abi::result(tagged), panels = parts.interface == InterfaceTag::Panels, "DLSS Frame Generation refused the interface it was given; generated frames show it as the picture holds it");
        tags.pop();
        took.interface = InterfaceTag::Untagged;
        tagged = set_tags(&tags);
    }
    if set != 0 || tagged != 0 {
        tracing::warn!(target: "d3d12", constants = abi::result(set), tags = abi::result(tagged), "DLSS Frame Generation was not given a frame's inputs");
        return None;
    }
    Some(took)
}

/// A tag of `resource`, none for the back buffer, as buffer `buffer`
/// until the present, its part `extent`.
const fn tag_of(resource: *mut abi::Resource, buffer: u32, extent: abi::Extent) -> abi::Tag {
    abi::Tag {
        head: abi::Head::of(abi::KIND_TAG, 1),
        resource,
        buffer,
        lifecycle: abi::UNTIL_PRESENT,
        extent,
    }
}

/// Switches generation `on` or off on `viewport` for a back buffer `back`
/// wide and high, asking as many frames generated as [`generated`] allows
/// of what the card answers and the interface put back over them when
/// `recompose`, and notes it in `switched` when it took, the library's
/// warning that the card is over its budget meaning it did, as it does for
/// DLSS: read as a refusal, generation was switched on again at every
/// present, 126 times in combined-19, its buffers made again each time
/// until the card stood at 9.3 GB of its 7.1 GB.
fn switch(
    generation: Generation,
    viewport: &abi::Viewport,
    (on, recompose): (bool, bool),
    back: [u32; 2],
    switched: &mut Switched,
) {
    let mode = if on {
        abi::GENERATION_ON
    } else {
        abi::GENERATION_OFF
    };
    let mut options = abi::GenerationOptions::of(mode);
    if on {
        let mut state = abi::GenerationState::empty();
        let read = unsafe { (generation.state)(viewport, &raw mut state, std::ptr::null()) };
        let most = if read == 0 {
            state.most_generated.max(1)
        } else {
            1
        };
        options.generated = generated(most);
        if switched.generated != options.generated {
            tracing::info!(target: "d3d12", generated = options.generated, most, "DLSS Frame Generation: frames generated for each the game draws");
        }
    }
    options.flags = abi::GENERATION_KEEPS_WHEN_OFF;
    options.back_buffers = BACK_BUFFERS;
    options.colour = back;
    options.failed = Some(present_failed);
    options.recompose = abi::flag(on && recompose);
    let code = unsafe { (generation.set_options)(viewport, &raw const options) };
    tracing::info!(target: "d3d12", on, recompose = on && recompose, result = abi::result(code), "DLSS Frame Generation switched");
    if code == 0 || code == abi::WARN_OUT_OF_VRAM {
        switched.on = on;
        switched.recompose = on && recompose;
        if on {
            switched.generated = options.generated;
        }
        let shown = if on { switched.generated + 1 } else { 1 };
        SHOWN_EACH.store(shown, Ordering::Relaxed);
    }
}

/// Told by Streamline what a present that failed returned: said once.
unsafe extern "C" fn present_failed(error: *const i32) {
    if FAILED_SAID.swap(true, Ordering::Relaxed) {
        return;
    }
    let code = unsafe { error.as_ref() }.copied().unwrap_or(0);
    tracing::warn!(target: "d3d12", result = format_args!("{code:#x}"), "a present with DLSS Frame Generation failed");
}

/// After the swap chain's Present `presenting` began: the frame's present
/// end ([`super::markers`]), and what the generation tells of the frames it
/// presented and its status, the frames it is asked to generate raised
/// later where it makes more than it said at first.
pub(crate) fn present_ends(presenting: Option<&Presenting>) {
    let Some(&Presenting { frame }) = presenting else {
        return;
    };
    let Some(generation) = library::generation() else {
        return;
    };
    super::markers::present_ends(u64::from(frame));
    let switched = SWITCHED.lock().unwrap_or_else(PoisonError::into_inner);
    if !switched.on {
        return;
    }
    let viewport = abi::Viewport::numbered(VIEWPORT);
    let mut state = abi::GenerationState::empty();
    if unsafe { (generation.state)(&raw const viewport, &raw mut state, std::ptr::null()) } != 0 {
        return;
    }
    COUNTS[SHOWN].fetch_add(u64::from(state.presented), Ordering::Relaxed);
    CARD_BYTES.store(state.card_bytes, Ordering::Relaxed);
    if switched.generated < generated(u32::MAX) && state.most_generated > switched.generated {
        RAISE.store(true, Ordering::Relaxed);
    }
    let before = STATUS.swap(state.status, Ordering::Relaxed);
    if state.status != before {
        tracing::warn!(target: "d3d12", status = format_args!("{:#x}", state.status), "DLSS Frame Generation's status changed (0 well, 1 output too small, 2 Reflex not seen, 4 the format of high dynamic range, 8 constants not valid, 16 the back buffer's index not asked)");
    }
}

/// The swap chain's buffers are about to be made again: generation is off
/// until the next present with an upscaling, as Streamline asks.
pub(crate) fn resizing() {
    if !running() {
        return;
    }
    let Some(generation) = library::generation() else {
        return;
    };
    let mut switched = SWITCHED.lock().unwrap_or_else(PoisonError::into_inner);
    if switched.on {
        let options = abi::GenerationOptions::of(abi::GENERATION_OFF);
        let viewport = abi::Viewport::numbered(VIEWPORT);
        unsafe { (generation.set_options)(&raw const viewport, &raw const options) };
        switched.on = false;
        switched.recompose = false;
        SHOWN_EACH.store(1, Ordering::Relaxed);
    }
    drop(switched);
    super::kept::let_go();
    super::hudless::let_go();
}

/// Tells, over `frames` frames, the presents with generation on and off
/// and the frames it presented for each, keeping the frames shown for each
/// the title presented for Ravana's panels when generation made frames of
/// its own; the frames given the game's camera and those whose camera was
/// not read or not taken; the frames whose latency markers the game's
/// frame loop set and those a present set, and the markers Streamline did
/// not take; nothing while it does not run.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts of presents a few seconds long are exact in a float"
)]
pub fn line(frames: u64) {
    if !running() {
        return;
    }
    let [on, off, shown] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let per = |count: u64| count as f64 / frames.max(1) as f64;
    let each = if on == 0 {
        0.0
    } else {
        shown as f64 / on as f64
    };
    let per_frame = if on == 0 || shown <= on {
        0.0
    } else {
        (shown + off) as f64 / (on + off) as f64
    };
    PER_FRAME.store(per_frame.to_bits(), Ordering::Relaxed);
    let [camera, unread, refused] = super::camera::counts_since();
    let [by_game, by_present, not_taken] = super::markers::counts_since();
    let [copied, hudless, without] = super::hudless::counts_since();
    tracing::info!(
        target: "d3d12",
        on = format_args!("{:.2}", per(on)),
        off = format_args!("{:.2}", per(off)),
        shown_for_each = format_args!("{each:.2}"),
        status = format_args!("{:#x}", STATUS.load(Ordering::Relaxed)),
        recompose = SWITCHED.lock().unwrap_or_else(PoisonError::into_inner).recompose,
        interface_copies = copied,
        presents_with_copy = hudless,
        lone_presents_without = without,
        game_camera = format_args!("{:.2}", per(camera)),
        camera_unread = format_args!("{:.2}", per(unread)),
        camera_refused = format_args!("{:.2}", per(refused)),
        game_markers = format_args!("{:.2}", per(by_game)),
        present_markers = format_args!("{:.2}", per(by_present)),
        markers_refused = not_taken,
        "DLSS Frame Generation per frame"
    );
}
