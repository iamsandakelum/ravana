//! The presenter (spec 04 3.11.2 and 3.11.3): the swap chain in the
//! title's window on the PC's direct queue, made at the first present and
//! made again after a failure. Each present plans its picture, resizes the
//! swap chain to the window's client area and the picture's format when
//! either changed, records the picture into the back buffer on a list it
//! runs and waits for, or at flights' stage 3 sends without a wait from a
//! ring of lists kept until the card is past them, and shows it as the
//! variable refresh setting chooses (spec 15 3.8.4): by default waiting
//! for the refresh where the display refreshes a whole number of times a
//! frame, going out at once within the display's variable refresh range
//! otherwise, the display looked at now and then. A minimised window is
//! shown nothing until it is restored, and on a first start frames are
//! held while the pipelines it asks for are made. Ravana's logo is drawn
//! over the start screen's picture while it shows, Ravana's panels over
//! any picture while one shows (`super::overlay`, which keeps to its own
//! rules of cost), with `RAVANA_FRAME_WATCH=1` each picture is measured by
//! the frame watch (`super::frame_watch`), and the frames asked for are
//! kept. The frame meter counts each present the title makes, shown or
//! not, and the launcher's live panel is told of it.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use ravana_core::refresh::Choice;
use ravana_core::switches::{Flag, Rule};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATES, D3D12_VIEWPORT,
    ID3D12CommandAllocator, ID3D12DescriptorHeap, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_UNSPECIFIED, DXGI_FORMAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
    DXGI_PRESENT_ALLOW_TEARING, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, DXGI_USAGE_SHADER_INPUT, IDXGIFactory1, IDXGIFactory2,
    IDXGISwapChain1, IDXGISwapChain3,
};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::Interface;

use super::capture::{self, Copy};
use super::card_times;
use super::composer::Composer;
use super::display;
use super::draw::{self, Shown, Target};
use super::fit::Place;
use super::formats::{self, Plane};
use super::frame_watch::Watch;
use super::hold::{self, Hold};
use super::logo::Splash;
use super::meter;
use super::overlay::{self, Output, Recorded, Shown as Panels};
use super::places::{self, Checked};
use super::plan::{self, Given, Overlay, Path, Plan, plan};
use super::route::{Route, Showing};
use super::scene::{SCENE_REST, Scene};
use super::vrr::{self, Refresh};
use crate::error::{GraphicsError, check};
use crate::host::Host;
use crate::queue::Present;
use crate::resource::copies::{self, Ask, PcTexture};
use crate::resource::objects::description_at;

/// Buffers in the swap chain.
const BUFFERS: u32 = 2;

/// Presents between refreshes refused in a row after which none is asked
/// for again.
const REFUSALS: u32 = 3;

/// The most present lists sent without a wait, spec 03 3.9 stage 3.
const AHEAD: usize = 3;

/// Whether presents may ask to go out between refreshes.
static TEARING: Flag = Flag::new("RAVANA_TEARING", Rule::OnUnlessZero);

/// Whether each plane is drawn from the part of its texture its entry
/// names into the place it names: `RAVANA_PLANE_PLACES`, on unless 0.
static PLANE_PLACES: Flag = Flag::new("RAVANA_PLANE_PLACES", Rule::OnUnlessZero);

/// The title's window, once the runtime gives it, as an address.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// The presenter, once made.
static PRESENTER: Mutex<Option<Presenter>> = Mutex::new(None);

/// Whether a present shown nothing for want of a PC copy was said.
static NO_COPY_SAID: AtomicBool = AtomicBool::new(false);

/// Takes `window`, the title's window as an address, for the presenter,
/// and gives it the caption's name.
pub fn use_window(window: usize) {
    WINDOW.store(window, Ordering::Release);
    super::caption::name(window);
}

/// Whether frames may go out between refreshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tearing {
    /// The swap chain cannot, or the switch says not to.
    Never,
    /// They may.
    Allowed,
    /// The card refused a present asking for it; none asks any more.
    Refused,
}

/// A picture a present is given: the base's PC texture with the state it
/// is in, its format, and the format it is read in when drawn.
#[derive(Debug, Clone)]
pub struct Picture {
    /// The texture.
    pub shown: Shown,
    /// Its format.
    pub format: u32,
    /// Its view format, when it can be drawn.
    pub view: Option<u32>,
    /// The interface plane over it, when the title gives one.
    pub overlay: Option<InterfacePlane>,
    /// The title's frame it shows, when known.
    pub frame: Option<u64>,
    /// The base's and the interface plane's rectangles as the title's
    /// entries give them, checked: the whole of each where none is given.
    pub places: [Checked; 2],
}

/// The interface plane a present is given over its base: its PC texture
/// with the state it is in, and the format it is read in when drawn.
#[derive(Debug, Clone)]
pub struct InterfacePlane {
    /// The texture.
    pub shown: Shown,
    /// Its view format, when it can be drawn.
    pub view: Option<u32>,
}

/// A present list sent without a wait, spec 03 3.9 stage 3, kept with
/// what it draws until the card is past it.
#[derive(Debug)]
struct Ahead {
    /// Its allocator.
    allocator: ID3D12CommandAllocator,
    /// The list.
    list: ID3D12GraphicsCommandList,
    /// The submit fence's value behind it when it was last sent; 0 before.
    value: u64,
    /// The copies it draws.
    kept: Vec<Arc<PcTexture>>,
    /// The stamps of the card's clock its last run took, with
    /// `RAVANA_CARD_TIMES=1`, counted once the slot is used again.
    stamps: Option<card_times::Stamps>,
}

impl Ahead {
    /// A slot of the ring on `host`, its list closed.
    ///
    /// # Errors
    ///
    /// The call that refused.
    fn new(host: &Host) -> Result<Self, GraphicsError> {
        let allocator: ID3D12CommandAllocator = check("CreateCommandAllocator", unsafe {
            host.device()
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
        })?;
        let list: ID3D12GraphicsCommandList = check("CreateCommandList", unsafe {
            host.device()
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
        })?;
        crate::removal::name(&list, || String::from("a present list sent ahead"));
        check("Close", unsafe { list.Close() })?;
        Ok(Self {
            allocator,
            list,
            value: 0,
            kept: Vec::new(),
            stamps: None,
        })
    }
}

/// The swap chain and what drawing into it takes.
#[derive(Debug)]
struct Presenter {
    /// The window, as an address.
    window: usize,
    /// The swap chain.
    chain: IDXGISwapChain3,
    /// What frames are presented through: Streamline's proxy of the swap
    /// chain while DLSS runs, else the swap chain itself.
    shown: IDXGISwapChain3,
    /// The factory it was made from.
    factory: IDXGIFactory2,
    /// Its buffers' width and height.
    size: (u32, u32),
    /// Its buffers' format.
    format: u32,
    /// A render-target view of each buffer.
    views: ID3D12DescriptorHeap,
    /// The distance between two views.
    step: usize,
    /// The allocator of the present list waited for.
    allocator: ID3D12CommandAllocator,
    /// The present list waited for.
    list: ID3D12GraphicsCommandList,
    /// The ring of present lists sent without a wait.
    ahead: Vec<Ahead>,
    /// Whether frames may go out between refreshes.
    tearing: Tearing,
    /// How frames go to the display, once chosen.
    choice: Option<Choice>,
    /// The variable refresh setting and the last choice said.
    refresh: Refresh,
    /// Presents between refreshes refused in a row.
    refusals: u32,
    /// Presents so far.
    presents: u64,
    /// The composer for the swap chain's format, once made.
    composer: Option<Composer>,
    /// Ravana's logo on the start screen, until it is over.
    splash: Option<Splash>,
    /// The title's draws counted at the last present.
    drawn: u64,
    /// The display frames go to and the route they take.
    route: Route,
    /// Whether the window is minimised.
    unseen: bool,
    /// The first-start hold.
    hold: Hold,
    /// Ravana's panels over the picture.
    panels: Panels,
    /// The frame without the game's interface at the picture's place, for
    /// frame generation where that frame is drawn scaled, once made.
    scene: Option<Scene>,
    /// The watch measuring each picture shown.
    watch: Watch,
    /// The stamps of the card's clock the present list waited for took at
    /// its last run, with `RAVANA_CARD_TIMES=1`, counted at its next use.
    stamps: Option<card_times::Stamps>,
}

/// A texture frame generation is given with the state it rests in at the
/// present.
type Tagged = (ID3D12Resource, u32);

/// The swap chain of `description` for the window `handle`, made from
/// `factory`: by AMD's FidelityFX on `host`'s queue while FSR's frame
/// generation is asked, through Streamline's proxies of the factory and the
/// direct queue while DLSS's runs, else, or where either refuses it, on
/// `host`'s queue as before.
///
/// # Errors
///
/// The call that refused.
fn make_chain(
    host: &Host,
    factory: &IDXGIFactory2,
    handle: HWND,
    description: &DXGI_SWAP_CHAIN_DESC1,
) -> Result<IDXGISwapChain1, GraphicsError> {
    if let Some(made) =
        crate::upscale::fsr_frames::swap_chain(factory, host.queue(), handle, description)
    {
        return Ok(made);
    }
    let through =
        crate::upscale::generation::swap_chain_factory(factory).and_then(|(proxy, queue)| {
            let made = unsafe {
                proxy.CreateSwapChainForHwnd(
                    &queue,
                    handle,
                    std::ptr::from_ref(description),
                    None,
                    None,
                )
            };
            crate::upscale::generation::swap_chain_made(made.is_ok(), made.as_ref().err());
            made.ok()
        });
    match through {
        Some(made) => Ok(made),
        None => check("CreateSwapChainForHwnd", unsafe {
            factory.CreateSwapChainForHwnd(
                host.queue(),
                handle,
                std::ptr::from_ref(description),
                None,
                None,
            )
        }),
    }
}

/// The client size of `window`, an address; none while it has no area.
fn client_size(window: usize) -> Option<(u32, u32)> {
    let mut area = RECT::default();
    let handle = HWND(std::ptr::with_exposed_provenance_mut(window));
    unsafe { GetClientRect(handle, &raw mut area) }.ok()?;
    let width = u32::try_from(area.right - area.left).ok()?;
    let height = u32::try_from(area.bottom - area.top).ok()?;
    (width > 0 && height > 0).then_some((width, height))
}

/// The swap chain's flags when `tearing`.
const fn chain_flags(tearing: Tearing) -> DXGI_SWAP_CHAIN_FLAG {
    match tearing {
        Tearing::Never => DXGI_SWAP_CHAIN_FLAG(0),
        Tearing::Allowed | Tearing::Refused => DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING,
    }
}

impl Presenter {
    /// The presenter of `window` (an address) on `host`, its swap chain
    /// `size` and `format`.
    ///
    /// # Errors
    ///
    /// The call that refused.
    fn new(
        host: &Host,
        window: usize,
        size: (u32, u32),
        format: u32,
    ) -> Result<Self, GraphicsError> {
        let factory: IDXGIFactory2 = check("CreateDXGIFactory2", unsafe {
            CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))
        })?;
        let tearing = if TEARING.on() && ravana_sys::display::tearing() {
            Tearing::Allowed
        } else {
            Tearing::Never
        };
        if let Ok(listing) = factory.cast() {
            display::log(&listing);
        }
        tracing::info!(target: "host", tearing = tearing == Tearing::Allowed, "frames may go out between refreshes where the display paces them");
        let description = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0,
            Height: size.1,
            Format: DXGI_FORMAT(i32::try_from(format).unwrap_or(0)),
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT | DXGI_USAGE_SHADER_INPUT,
            BufferCount: BUFFERS,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
            Flags: u32::try_from(chain_flags(tearing).0).unwrap_or(0),
        };
        let handle = HWND(std::ptr::with_exposed_provenance_mut(window));
        let made = make_chain(host, &factory, handle, &description)?;
        overlay::tell_window(window);
        let chain: IDXGISwapChain3 = check("a swap chain's newer interface", made.cast())?;
        let shown = crate::upscale::presenting(&chain);
        if let Err(error) = unsafe { factory.MakeWindowAssociation(handle, DXGI_MWA_NO_ALT_ENTER) }
        {
            tracing::warn!(target: "d3d12", %error, "DXGI may still take Alt+Enter to full screen of its own");
        }
        let views_description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: BUFFERS,
            ..Default::default()
        };
        let views: ID3D12DescriptorHeap = check("CreateDescriptorHeap", unsafe {
            host.device()
                .CreateDescriptorHeap(&raw const views_description)
        })?;
        let step = usize::try_from(unsafe {
            host.device()
                .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV)
        })
        .unwrap_or(0);
        let allocator: ID3D12CommandAllocator = check("CreateCommandAllocator", unsafe {
            host.device()
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
        })?;
        let list: ID3D12GraphicsCommandList = check("CreateCommandList", unsafe {
            host.device()
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
        })?;
        crate::removal::name(&list, || String::from("the present list"));
        check("Close", unsafe { list.Close() })?;
        let presenter = Self {
            window,
            chain,
            shown,
            factory,
            size,
            format,
            views,
            step,
            allocator,
            list,
            ahead: Vec::new(),
            tearing,
            choice: None,
            refresh: Refresh::default(),
            refusals: 0,
            presents: 0,
            composer: None,
            splash: Splash::new(host.device(), usize::try_from(BUFFERS).unwrap_or(0)),
            drawn: crate::list::state::called().0,
            route: Route::default(),
            unseen: false,
            hold: Hold::default(),
            panels: Panels::default(),
            scene: None,
            watch: Watch::default(),
            stamps: None,
        };
        presenter.make_views(host)?;
        tracing::info!(target: "host", width = size.0, height = size.1, format, "the swap chain is made");
        Ok(presenter)
    }

    /// The render-target view of buffer `index`.
    fn view(&self, index: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let start = unsafe { self.views.GetCPUDescriptorHandleForHeapStart() };
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start.ptr + self.step * usize::try_from(index).unwrap_or(0),
        }
    }

    /// Makes a render-target view of each buffer.
    ///
    /// # Errors
    ///
    /// The call that refused.
    fn make_views(&self, host: &Host) -> Result<(), GraphicsError> {
        for index in 0..BUFFERS {
            let buffer: ID3D12Resource =
                check("GetBuffer", unsafe { self.chain.GetBuffer(index) })?;
            let view = self.view(index);
            unsafe { host.device().CreateRenderTargetView(&buffer, None, view) };
        }
        Ok(())
    }

    /// Resizes the swap chain to `size` and `format`, once the card is
    /// done with every frame.
    ///
    /// # Errors
    ///
    /// The call that refused.
    fn resize(&mut self, host: &Host, size: (u32, u32), format: u32) -> Result<(), GraphicsError> {
        host.run_now(&[])?;
        crate::upscale::generation::resizing();
        crate::upscale::fsr_frames::resizing(&self.chain);
        check("ResizeBuffers", unsafe {
            self.chain.ResizeBuffers(
                BUFFERS,
                size.0,
                size.1,
                DXGI_FORMAT(i32::try_from(format).unwrap_or(0)),
                chain_flags(self.tearing),
            )
        })?;
        if self
            .composer
            .as_ref()
            .is_some_and(|made| made.format() != format)
        {
            self.composer = None;
        }
        self.size = size;
        self.format = format;
        self.make_views(host)?;
        tracing::info!(target: "host", width = size.0, height = size.1, format, "the swap chain is resized");
        Ok(())
    }

    /// Shows `picture` by `planned` on `host`, keeping `kept`, the copies it
    /// draws, until the card is past it; whether it was shown.
    fn show(
        &mut self,
        host: &Host,
        planned: &Plan,
        picture: &Picture,
        kept: Vec<Arc<PcTexture>>,
    ) -> bool {
        self.see(true);
        if planned.resize
            && let Err(error) = self.resize(host, planned.screen, planned.format)
        {
            tracing::warn!(target: "host", %error, "the swap chain does not resize; nothing is shown");
            return false;
        }
        let index = unsafe { self.chain.GetCurrentBackBufferIndex() };
        let Ok(back) = (unsafe { self.chain.GetBuffer::<ID3D12Resource>(index) }) else {
            return false;
        };
        self.presents += 1;
        self.before_logo(index, picture.frame);
        let number = picture.frame.unwrap_or(self.presents);
        let ahead = self.ahead_slot(host, number);
        let (allocator, list) = match ahead.and_then(|at| self.ahead.get(at)) {
            Some(slot) => (slot.allocator.clone(), slot.list.clone()),
            None => (self.allocator.clone(), self.list.clone()),
        };
        let slot = ahead.map_or(0, |at| at + 1);
        let target = Target {
            resource: &back,
            view: self.view(index),
        };
        if unsafe { allocator.Reset() }.is_err() || unsafe { list.Reset(&allocator, None) }.is_err()
        {
            return false;
        }
        let mut stamps = self.restamp(host, ahead, &list);
        let (into_common, laid_back) = laid_around(&kept);
        crate::list::barrier::laid::record_textures(&list, &into_common);
        let interface = picture
            .overlay
            .as_ref()
            .and_then(|plane| Some((&plane.shown, plane.view?)));
        let together = planned.path == Path::Composed
            && picture.view.is_some()
            && interface.is_some()
            && self.composer.is_some();
        match (
            planned.path,
            picture.view,
            interface,
            self.composer.as_mut(),
        ) {
            (Path::Composed, Some(format), Some(interface), Some(composer)) => {
                draw::record_composed(
                    &list,
                    planned,
                    [(&picture.shown, format), interface],
                    target,
                    (composer, slot),
                    picture.places,
                );
            }
            (Path::Scaled, Some(format), _, Some(composer)) => draw::record_scaled(
                &list,
                planned,
                (&picture.shown, format),
                target,
                (composer, slot),
            ),
            _ => {
                if !draw::record(&list, planned, &picture.shown, target) {
                    let _ = unsafe { list.Close() };
                    return false;
                }
            }
        }
        self.record_logo(&list, index, &back, planned.place);
        let generation = self.generation_frames(&list, (planned, picture, together), slot);
        let panels = self.record_panels(&list, (&back, index));
        let watched = self.measure(host, &list, picture, (slot, number));
        let copies = if capture::wanted(number) {
            let mut copies = self.record_copies(host, &list, picture, planned.path, &back);
            copies.extend(capture::targets::record(host.device(), &list, number));
            copies.extend(capture::at::taken(number));
            copies
        } else {
            Vec::new()
        };
        crate::list::barrier::laid::record_textures(&list, &laid_back);
        draw::finish(&list, target);
        self.frames_prepared(host, &list, planned.place);
        let Some(command) = closed(&list, &mut stamps) else {
            self.watch.dropped(watched);
            return false;
        };
        let sent = self.send(host, (ahead, command, kept), (number, copies), panels);
        self.keep_stamps(ahead, stamps, sent);
        self.watched(host, (watched, sent), ahead);
        if !sent {
            return false;
        }
        self.choose_pacing(host);
        if !self.hold.keeps(hold::waiting(), Instant::now()) {
            self.present_frame((number, picture.frame), planned.place, &generation);
        }
        self.note_draws(number);
        true
    }

    /// Records into `list`, the list of present slot `slot`, the frame
    /// watch's measure of `picture`, the title's frame `number`, with the
    /// draws the title made since the last present; the entry it went
    /// into, none for a picture that cannot be read.
    fn measure(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        picture: &Picture,
        (slot, number): (usize, u64),
    ) -> Option<usize> {
        let format = picture.view?;
        let draws = crate::list::state::called().0.saturating_sub(self.drawn);
        let shown = (&picture.shown.resource, picture.shown.state, format);
        self.watch.record(host, list, shown, (slot, number, draws))
    }

    /// Tells the frame watch of its entry `watched`'s list: given up when
    /// it was not `sent`, else sent on slot `ahead` of the ring without a
    /// wait or waited for; and has it read what the card is past.
    fn watched(
        &mut self,
        host: &Host,
        (watched, sent): (Option<usize>, bool),
        ahead: Option<usize>,
    ) {
        if sent {
            let value = ahead
                .and_then(|at| self.ahead.get(at))
                .map(|slot| slot.value);
            self.watch.sent(watched, value);
            self.watch.poll(host.finished());
        } else {
            self.watch.dropped(watched);
        }
    }

    /// Presents frame `number`, the game's present `title` where it is
    /// one, its picture filling `place`, frame generation told before and
    /// after what it may tag of it: the frame without the game's interface
    /// and the interface alone `generation` holds, and Ravana's panels'
    /// layer while they show; NVIDIA Reflex's markers stand around the
    /// present call itself.
    fn present_frame(
        &mut self,
        (number, title): (u64, Option<u64>),
        place: Place,
        (hudless, interface): &(Option<Tagged>, Option<Tagged>),
    ) {
        let shows = crate::upscale::generation::Shows {
            back: [self.size.0, self.size.1],
            place: [place.top, place.left, place.width, place.height],
            hudless: hudless.as_ref().map(|(texture, state)| (texture, *state)),
            interface: interface.as_ref().map(|(texture, state)| (texture, *state)),
            panels: self.panels.layer(),
        };
        let presenting = crate::upscale::generation::present_begins(number, &shows);
        let reflex = crate::reflex::present_begins(title);
        self.present();
        crate::reflex::present_ends(reflex);
        crate::upscale::generation::present_ends(presenting.as_ref());
    }

    /// Records into the present's `list` on `host`, its last work, what
    /// FSR's frame generation takes for the present of a picture filling
    /// `place` of the back buffer, while it runs on AMD's swap chain.
    fn frames_prepared(&self, host: &Host, list: &ID3D12GraphicsCommandList, place: Place) {
        let back = [self.size.0, self.size.1];
        let place = [place.top, place.left, place.width, place.height];
        crate::upscale::fsr_frames::present_begins(
            host,
            list,
            &self.chain,
            (back, self.format, place),
        );
    }

    /// The frame without the game's interface and the game's interface
    /// alone, each the size of `planned`'s place with the state it rests in
    /// at the present, for frame generation while it runs: the scene plane
    /// of planes `composed` together, else the copy of the lone `picture`
    /// taken before the game's interface composite, as it is where it is
    /// the place's size and else drawn scaled into a frame of that size in
    /// `list` for present slot `slot`; and the interface plane where it is
    /// the place's size.
    fn generation_frames(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        (planned, picture, composed): (&Plan, &Picture, bool),
        slot: usize,
    ) -> (Option<Tagged>, Option<Tagged>) {
        if !crate::upscale::generation::running() {
            return (None, None);
        }
        let place = (planned.place.width, planned.place.height);
        let state = |state: D3D12_RESOURCE_STATES| u32::try_from(state.0).unwrap_or(0);
        let source = if composed {
            Some((picture.shown.resource.clone(), picture.shown.state))
        } else {
            let address = picture.shown.resource.as_raw().addr();
            crate::upscale::hudless::for_present(address)
                .map(|frame| (frame, crate::upscale::kept::FRAME_REST))
        };
        let hudless = source.and_then(|(texture, rests)| {
            if picture.shown.size == place {
                return Some((texture, state(rests)));
            }
            let drawn = self.scene_drawn(list, (&texture, rests, picture.view?), place, slot);
            let scene = self.scene.as_ref().filter(|_| drawn)?;
            Some((scene.texture.clone(), state(SCENE_REST)))
        });
        let interface = picture
            .overlay
            .as_ref()
            .filter(|plane| composed && plane.shown.size == place)
            .map(|plane| (plane.shown.resource.clone(), state(plane.shown.state)));
        (hudless, interface)
    }

    /// Records into `list` the frame `source`, in its state and read in its
    /// format, drawn scaled into the frame without the interface at a
    /// place `place` wide and high, made for it first, for present slot
    /// `slot`, the composer's views apart from the picture's. Whether it
    /// was.
    fn scene_drawn(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        source: (&ID3D12Resource, D3D12_RESOURCE_STATES, u32),
        place: (u32, u32),
        slot: usize,
    ) -> bool {
        let fits = self
            .scene
            .as_ref()
            .is_some_and(|scene| scene.size == place && scene.format == self.format);
        if !fits {
            self.scene =
                crate::host::made().and_then(|host| Scene::made(host.device(), place, self.format));
        }
        let (Some(scene), Some(composer)) = (self.scene.as_ref(), self.composer.as_mut()) else {
            return false;
        };
        scene.record(list, source, (composer, slot + AHEAD + 1))
    }

    /// Records into `list` Ravana's panels over `back`, the swap chain's
    /// buffer `index`, while one shows.
    fn record_panels(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        (back, index): (&ID3D12Resource, u32),
    ) -> Option<Recorded> {
        let output = Output {
            width: self.size.0,
            height: self.size.1,
            format: self.format,
        };
        let view = self.view(index);
        self.panels.record(list, (back, view), output)
    }

    /// Sends `command`, the present's list: on slot `ahead` of the ring
    /// without a wait, the slot keeping `kept`, or run and waited for, frame
    /// `number`'s `copies` kept then; the panels it recorded, `panels`, are
    /// told the submit fence's value behind it. Whether it was sent.
    fn send(
        &mut self,
        host: &Host,
        (ahead, command, kept): (
            Option<usize>,
            windows::Win32::Graphics::Direct3D12::ID3D12CommandList,
            Vec<Arc<PcTexture>>,
        ),
        (number, copies): (u64, Vec<Copy>),
        panels: Option<Recorded>,
    ) -> bool {
        let value = if let Some(at) = ahead {
            Some(self.send_ahead(host, at, command, kept))
        } else {
            if host.run_now(&[Some(command)]).is_err() {
                return false;
            }
            capture::keep(number, copies);
            None
        };
        if let Some(panels) = panels {
            self.panels
                .sent(panels, value.unwrap_or_else(|| host.finished()));
        }
        true
    }

    /// The stamps of the card's clock `list`, the present list of slot
    /// `ahead` (none for the list waited for), takes from its start on
    /// `host`, with `RAVANA_CARD_TIMES=1`; those it took at its last run
    /// counted first, as that run is over once the slot is used again.
    fn restamp(
        &mut self,
        host: &Host,
        ahead: Option<usize>,
        list: &ID3D12GraphicsCommandList,
    ) -> Option<card_times::Stamps> {
        let done = match ahead {
            Some(at) => self.ahead.get_mut(at).and_then(|slot| slot.stamps.take()),
            None => self.stamps.take(),
        };
        if let Some(done) = done {
            card_times::landed(done);
        }
        let mut stamps = None;
        card_times::work(
            host,
            list,
            &mut stamps,
            card_times::Program::Own(card_times::PRESENT),
        );
        stamps
    }

    /// Keeps `stamps`, the present list's of slot `ahead` (none for the
    /// list waited for), to be counted at the list's next use once it was
    /// `sent`; else their slab is given back.
    fn keep_stamps(
        &mut self,
        ahead: Option<usize>,
        stamps: Option<card_times::Stamps>,
        sent: bool,
    ) {
        let Some(stamps) = stamps else {
            return;
        };
        if !sent {
            card_times::give_back(stamps);
            return;
        }
        match ahead.and_then(|at| self.ahead.get_mut(at)) {
            Some(slot) => slot.stamps = Some(stamps),
            None => self.stamps = Some(stamps),
        }
    }

    /// The slot of the ring whose list frame `number`'s present is sent on
    /// without a wait, spec 03 3.9 stage 3: one the card is past, its
    /// copies let go, else a new one while the ring holds fewer than
    /// [`AHEAD`]. None below stage 3, while the logo shows, for a frame
    /// kept, and while every slot is still on the card: such a present's
    /// list is waited for.
    fn ahead_slot(&mut self, host: &Host, number: u64) -> Option<usize> {
        if crate::list::flights::stage() < 3 || self.splash.is_some() || capture::wanted(number) {
            return None;
        }
        let finished = host.finished();
        if let Some(free) = self.ahead.iter().position(|slot| slot.value <= finished) {
            if let Some(slot) = self.ahead.get_mut(free) {
                slot.kept.clear();
            }
            return Some(free);
        }
        if self.ahead.len() >= AHEAD {
            return None;
        }
        let made = Ahead::new(host).ok()?;
        self.ahead.push(made);
        Some(self.ahead.len() - 1)
    }

    /// Sends `command`, the list of slot `at`, to the card without a wait,
    /// the submit fence signalled behind it, the slot keeping `kept` until
    /// the card is past it; a slot whose signal is refused is never used
    /// again. The fence's value behind the list.
    fn send_ahead(
        &mut self,
        host: &Host,
        at: usize,
        command: windows::Win32::Graphics::Direct3D12::ID3D12CommandList,
        kept: Vec<Arc<PcTexture>>,
    ) -> u64 {
        host.queue_lists(&[Some(command)]);
        let value = host.signal_next().unwrap_or(u64::MAX);
        if let Some(slot) = self.ahead.get_mut(at) {
            slot.value = value;
            slot.kept = kept;
        }
        value
    }

    /// Records into `list` copies of what the frame shows, to
    /// keep: the base as it is and the back buffer `back` as the screen
    /// shows it, or the back buffer alone when two planes were drawn
    /// together along `path`; the back buffer is a copy destination then.
    fn record_copies(
        &self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        picture: &Picture,
        path: Path,
        back: &ID3D12Resource,
    ) -> Vec<Copy> {
        let alone = path != Path::Composed;
        let base = if alone {
            let format = picture.view.unwrap_or(picture.format);
            let shown = (&picture.shown.resource, picture.shown.state);
            Copy::record(host.device(), list, shown, format, false)
        } else {
            None
        };
        let screen = (back, D3D12_RESOURCE_STATE_COPY_DEST);
        let seen = Copy::record(host.device(), list, screen, self.format, alone);
        base.into_iter().chain(seen).collect()
    }

    /// Tells the frames kept of the draws the title made for its frame
    /// `number`.
    fn note_draws(&mut self, number: u64) {
        let (draws, _) = crate::list::state::called();
        capture::presented(number, draws.saturating_sub(self.drawn));
        self.drawn = draws;
    }

    /// Lets the logo on the start screen read what buffer `index`'s last
    /// frame found and free what the card is done with, every earlier
    /// present's list being done, before the buffer is recorded again for
    /// the title's frame `frame`; the logo goes once it is over.
    fn before_logo(&mut self, index: u32, frame: Option<u64>) {
        let Some(splash) = self.splash.as_mut() else {
            return;
        };
        let done = self.presents.saturating_sub(1);
        if !splash.before(usize::try_from(index).unwrap_or(0), done, frame) {
            self.splash = None;
        }
    }

    /// Records into `list` the logo over the picture drawn into `back`,
    /// buffer `index`, at `place`, while it lasts: the buffer drawable for
    /// it, then a copy destination again.
    #[expect(
        clippy::cast_precision_loss,
        reason = "window sizes are far below 2^24"
    )]
    fn record_logo(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        index: u32,
        back: &ID3D12Resource,
        place: Place,
    ) {
        let Some(splash) = self.splash.as_mut() else {
            return;
        };
        let viewport = D3D12_VIEWPORT {
            TopLeftX: place.left as f32,
            TopLeftY: place.top as f32,
            Width: place.width as f32,
            Height: place.height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let (copied, drawn) = (
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
        );
        let buffer = (usize::try_from(index).unwrap_or(0), back, self.format);
        let into = draw::transition(back, copied, drawn);
        let back_again = draw::transition(back, drawn, copied);
        unsafe { list.ResourceBarrier(&[into]) };
        splash.record(list, buffer, &viewport, self.presents);
        unsafe { list.ResourceBarrier(&[back_again]) };
    }

    /// Chooses how frames go to the display containing the window, drawn
    /// on `host`'s device, by the variable refresh setting and the rate
    /// frames are shown at, and says so when it changes; the display is
    /// looked at now and then, as [`Route`] says.
    fn choose_pacing(&mut self, host: &Host) {
        let factory: &IDXGIFactory1 = &self.factory;
        let showing = Showing {
            chain: &self.chain,
            factory,
            device: host.device(),
            window: self.window,
        };
        let Some((screen, direct)) = self.route.screen(showing) else {
            return;
        };
        let tearing = self.tearing == Tearing::Allowed;
        self.choice = Some(
            self.refresh
                .choose(screen, vrr::shown_rate(), tearing, direct),
        );
    }

    /// Notes whether the window can be seen, saying each change.
    fn see(&mut self, visible: bool) {
        if self.unseen != visible {
            return;
        }
        self.unseen = !visible;
        if visible {
            tracing::info!(target: "host", "the window is restored; frames are shown again");
        } else {
            tracing::info!(target: "host", "the window is minimised: nothing is shown until it is restored");
        }
    }

    /// Presents the back buffer as the choice says. A present between
    /// refreshes that DXGI refuses goes at the refresh instead, unlimited
    /// frames at once without tearing, and three refused in a row stop
    /// presents asking for good, said once, as DXGI's reasons are its own
    /// and need not pass.
    fn present(&mut self) {
        let choice = self.choice.unwrap_or(Choice::Uneven);
        let free = choice == Choice::Free;
        if choice.tears() && self.tearing == Tearing::Allowed {
            if unsafe { self.shown.Present(0, DXGI_PRESENT_ALLOW_TEARING) }.is_ok() {
                self.refusals = 0;
                if let Some(choice) = self.refresh.presented(&self.chain) {
                    self.choice = Some(choice);
                }
                return;
            }
            self.refusals += 1;
            if self.refusals >= REFUSALS {
                vrr::refused(self.refusals, free);
                self.tearing = Tearing::Refused;
                self.choice = Some(if free { Choice::Free } else { Choice::Uneven });
            }
            let again = u32::from(!free);
            let _ = unsafe { self.shown.Present(again, DXGI_PRESENT(0)) };
            return;
        }
        let _ = unsafe { self.shown.Present(choice.sync_interval(), DXGI_PRESENT(0)) };
    }
}

/// Whether `presenter` has a composer drawing into `format`, made on
/// `host` here when it has none; a composer that cannot be made is said
/// and the base is shown alone at its own size.
fn has_composer(presenter: &mut Presenter, host: &Host, format: u32) -> bool {
    if presenter
        .composer
        .as_ref()
        .is_some_and(|made| made.format() == format)
    {
        return true;
    }
    match Composer::new(host.device(), format) {
        Ok(made) => {
            presenter.composer = Some(made);
            true
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the composer is not made; pictures are shown at their own size");
            false
        }
    }
}

/// The swap chain's width, height and format, once it is made.
pub fn chain() -> Option<(u32, u32, u32)> {
    PRESENTER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|made| (made.size.0, made.size.1, made.format))
}

/// The submit fence's values behind the present lists of the ring, in
/// slot order.
#[cfg(test)]
pub(super) fn ahead_values() -> Vec<u64> {
    PRESENTER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or_else(Vec::new, |made| {
            made.ahead.iter().map(|slot| slot.value).collect()
        })
}

/// Whether the logo's look last found the start screen in the swap
/// chain's buffers, once it read a verdict and while the logo lasts.
#[cfg(test)]
pub(super) fn logo_found() -> Option<bool> {
    PRESENTER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()?
        .splash
        .as_ref()?
        .found()
}

/// Shows `picture`, the title's frame; whether it was shown. The first
/// present makes the presenter; one that cannot be made is tried again at
/// the next. A minimised window is shown nothing.
pub fn show(picture: &Picture) -> bool {
    show_keeping(picture, Vec::new())
}

/// Shows `picture` as [`show`] does, keeping `kept`, the copies it draws,
/// until the card is past it.
fn show_keeping(picture: &Picture, kept: Vec<Arc<PcTexture>>) -> bool {
    let Some(host) = crate::host::host() else {
        return false;
    };
    let window = WINDOW.load(Ordering::Acquire);
    if window == 0 {
        return false;
    }
    let overlay = picture.overlay.as_ref().map_or(Overlay::Absent, |plane| {
        plane.view.map_or(Overlay::Undrawable, Overlay::Drawable)
    });
    let mut presenter = PRESENTER.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(client) = client_size(window) else {
        if let Some(made) = presenter.as_mut() {
            made.see(false);
        }
        return false;
    };
    let mut given = Given {
        picture: shown_part(picture),
        format: picture.format,
        base_view: picture.view,
        overlay,
        composer: plan::Composer::Missing,
        chain: presenter
            .as_ref()
            .map(|made| (made.size.0, made.size.1, made.format)),
        client: Some(client),
    };
    let planned = match plan(&given) {
        Ok(planned) => planned,
        Err(why) => {
            tracing::warn!(target: "host", format = picture.format, "{why}");
            return false;
        }
    };
    if presenter.is_none() {
        match Presenter::new(host, window, planned.screen, planned.format) {
            Ok(made) => *presenter = Some(made),
            Err(error) => {
                tracing::warn!(target: "host", %error, "no swap chain");
                return false;
            }
        }
    }
    let Some(made) = presenter.as_mut() else {
        return false;
    };
    let composing = matches!(overlay, Overlay::Drawable(_)) && picture.view.is_some();
    let scaling = planned.path == Path::AtOwnSize
        && (planned.place.width, planned.place.height) != picture.shown.size
        && picture.view.is_some();
    let planned = if (composing || scaling) && has_composer(made, host, planned.format) {
        given.composer = plan::Composer::Ready;
        plan(&given).unwrap_or(planned)
    } else {
        planned
    };
    let fresh = Plan {
        resize: planned.resize && (made.size, made.format) != (planned.screen, planned.format),
        ..planned
    };
    made.show(host, &fresh, picture, kept)
}

/// The size of the part of `picture`'s base shown: the part its source
/// rectangle names where it comes with an interface plane, as such planes
/// are drawn each from its part, and else its whole texture.
fn shown_part(picture: &Picture) -> (u32, u32) {
    match (&picture.overlay, picture.places[0].source) {
        (Some(_), Some([left, top, right, bottom])) => (right - left, bottom - top),
        _ => picture.shown.size,
    }
}

/// The PC copy of the title's texture at `address`, as a present shows
/// it: the copy, kept alive while the present uses it, its texture in the
/// state its tracking gives after the lists submitted so far, its host
/// format and the format it is read in when drawn; none while the texture
/// has no copy.
fn plane(address: usize) -> Option<(Arc<PcTexture>, Shown, u32, Option<u32>)> {
    let (copy, _) = unsafe { copies::copy_of(address, Ask::Peek) }?;
    let resource = copy.texture().clone();
    let description = unsafe { resource.GetDesc() };
    let format = copy.format();
    let view = formats::view_format(&Plane {
        dimension: u32::try_from(description.Dimension.0).ok()?,
        slices: description.DepthOrArraySize,
        samples: description.SampleDesc.Count,
        flags: u32::try_from(description.Flags.0).ok()?,
        format,
    });
    let shown = Shown {
        resource,
        state: D3D12_RESOURCE_STATES(copy.state().cast_signed()),
        size: (u32::try_from(description.Width).ok()?, description.Height),
    };
    Some((copy, shown, format, view))
}

/// The barriers taking each of `kept`, the copies a present reads, from
/// the layouts the title's barriers left them in to the common layout,
/// where the present's legacy states find them, and those taking them
/// back: none for a copy in the common layout or one those barriers do
/// not lay out.
fn laid_around(
    kept: &[Arc<PcTexture>],
) -> (
    Vec<crate::list::barrier::scopes::TitleTexture>,
    Vec<crate::list::barrier::scopes::TitleTexture>,
) {
    let mut there = Vec::new();
    let mut back = Vec::new();
    for copy in kept {
        let (to, from) =
            crate::list::barrier::laid::bracket(copy, crate::list::barrier::laid::ACCESS_ANY);
        there.extend(to);
        back.extend(from);
    }
    (there, back)
}

/// `list` closed, its stamps of the card's clock `stamps` closed first, as
/// a list to send; none when it cannot be.
fn closed(
    list: &ID3D12GraphicsCommandList,
    stamps: &mut Option<card_times::Stamps>,
) -> Option<windows::Win32::Graphics::Direct3D12::ID3D12CommandList> {
    card_times::close(list, stamps);
    unsafe { list.Close() }.ok()?;
    list.cast().ok()
}

/// Shows the title's present `present`, as platform's `PresentX` hook gives
/// it (spec 04 3.11.1), counting it in the frame meter and the frame records
/// first, shown or not, and noting its moment for the panels while one
/// shows:
/// its base's PC copy, with its interface plane's when it has one, each
/// read in the state its tracking gives and left in it, the copies kept
/// until the card is past the present's list. A base without a PC copy shows
/// nothing, said the first time with what the title gave: the frame, the
/// base's width, height and format and whether an interface plane came
/// with it.
pub fn show_present(present: &Present) -> bool {
    let now = Instant::now();
    meter::count(now, WINDOW.load(Ordering::Acquire));
    super::frame_records::presented(present.frame, now);
    overlay::presented(now);
    let Some((base, shown, format, view)) = present.base.and_then(plane) else {
        if !NO_COPY_SAID.swap(true, Ordering::Relaxed) {
            let base = present
                .base
                .and_then(|address| unsafe { description_at(address) });
            tracing::warn!(
                target: "host",
                frame = present.frame,
                width = base.map(|base| base.width),
                height = base.map(|base| base.height),
                format = base.map(|base| base.format),
                interface = present.overlay.is_some(),
                "the title's picture has no PC copy; nothing is shown"
            );
        }
        return false;
    };
    let interface = present.overlay.and_then(plane);
    let overlay = interface
        .as_ref()
        .map(|(_, shown, _, view)| InterfacePlane {
            shown: shown.clone(),
            view: *view,
        });
    let interface_size = overlay.as_ref().map(|plane| plane.shown.size);
    let [base_placement, interface_placement] = present.placements;
    places::publish(
        (base_placement, shown.size),
        interface_size.map(|size| (interface_placement, size)),
    );
    let places = if PLANE_PLACES.on() {
        [
            Checked::of(base_placement, shown.size),
            interface_size.map_or_else(Checked::default, |size| {
                Checked::of(interface_placement, size)
            }),
        ]
    } else {
        [Checked::default(); 2]
    };
    let picture = Picture {
        shown,
        format,
        view,
        overlay,
        frame: Some(present.frame),
        places,
    };
    let mut kept = vec![base];
    kept.extend(interface.map(|(copy, ..)| copy));
    show_keeping(&picture, kept)
}
