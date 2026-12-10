//! Ravana's logo on the game's start screen: while the game waits for the
//! player to press A or pick an account, the empty slate above its prompts
//! shows the logo, drawn over the game's own picture and nowhere else, and
//! once the player moves on everything made for it is freed.
//!
//! Each frame shown, once the game's picture is drawn into the swap chain's
//! buffer, its frame and any plane laid over it, a look on the card tests
//! that picture for the start screen, and the logo's draw is predicated on
//! the same frame's verdict, so the logo is on exactly the frames that are
//! the start screen, one whose prompts the game leaves out for a frame
//! included. The verdicts also come back a few frames later,
//! without a wait, to tell when the screen was first seen. From then the first press of A
//! the game takes, Enter included, fades the logo out over 150 ms; a
//! picture that stops being the start screen without one frees it after
//! six frames; and when the game draws its world without the screen ever
//! showing, the look stops. The programs and the logo are made on helper
//! threads, its pixels scaled once to the size drawn and freed as soon as
//! the card has them. Once it is over the presenter records nothing more
//! for it and holds nothing of it, and it is not shown again. It is drawn
//! into swap chains of bytes in either order; one of another family shows
//! the start screen without it. `RAVANA_LOGO=0` leaves it out.

mod art;
mod gpu;
mod place;
mod screen;
mod state;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_VIEWPORT, ID3D12Device,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use self::gpu::{Kit, Logo, Views};
use self::place::Rect;
use self::state::{Phase, State, Why};

/// Presses of A the game has taken from the pad.
static PRESSES: AtomicU64 = AtomicU64::new(0);

/// Counts a press of A the game took.
pub(crate) fn pressed() {
    PRESSES.fetch_add(1, Ordering::Relaxed);
}

/// Whether the look found the start screen, or a first screen of the
/// game's menus it takes for it.
static SEEN: AtomicBool = AtomicBool::new(false);

/// Whether the look found the start screen, or a first screen of the
/// game's menus it takes for it.
pub(crate) fn seen() -> bool {
    SEEN.load(Ordering::Acquire)
}

/// What a helper thread made.
enum Made {
    /// The programs and fixed objects, or why not.
    Kit(Result<Kit, String>),
    /// The logo at a width, and the CPU bytes its pixels took, or why not.
    Logo(u32, Result<(Logo, u64), String>),
}

/// What a frame recorded, kept until its verdict is read back.
#[derive(Debug, Clone, Copy)]
struct Slot {
    /// Presses of A by then.
    presses: u64,
    /// Where the logo goes in it.
    spot: Rect,
    /// Whether the logo was drawn.
    drawn: bool,
}

/// What the card may still use, kept until the presenter's fence passes
/// the last frame that used it.
#[derive(Debug)]
enum Held {
    /// An upload whose copy was recorded.
    Upload(ID3D12Resource),
    /// A logo of a size no longer drawn.
    Logo(Logo),
    /// Everything, the logo being over, and why.
    All(Option<Kit>, Option<Logo>, Why),
}

/// Ravana's logo on the start screen.
#[derive(Debug)]
pub(crate) struct Splash {
    /// The device.
    device: ID3D12Device,
    /// The swap chain's buffers.
    buffers: usize,
    /// When the logo shows and goes.
    state: State,
    /// The logo's width and height in its PNG.
    art: (u32, u32),
    /// The programs and fixed objects, once made.
    kit: Option<Kit>,
    /// The logo at the size it is drawn, once made.
    logo: Option<Logo>,
    /// Whether the programs were asked for.
    asked: bool,
    /// The width of the logo being made, while one is.
    making: Option<u32>,
    /// What the helpers made, as they make it.
    made: Receiver<Made>,
    /// Where they send it.
    maker: Sender<Made>,
    /// What each buffer's last frame recorded.
    slots: Vec<Option<Slot>>,
    /// What the card may still use, with the fence value it waits for.
    held: Vec<(u64, Held)>,
    /// The fence value of the last frame recorded.
    used: u64,
    /// Draws recorded and the game's frame at the last present.
    draws: Option<(u64, u64)>,
    /// Whether the last verdict found the start screen.
    last: Option<bool>,
    /// CPU bytes the logo's pixels took, all freed once on the card.
    pixels: u64,
    /// Whether it is over and everything it made is held to be freed.
    over: bool,
}

impl Splash {
    /// The logo for a swap chain of `buffers` buffers on `device`; `None`
    /// when `RAVANA_LOGO=0` leaves it out or its picture does not read.
    pub(crate) fn new(device: &ID3D12Device, buffers: usize) -> Option<Self> {
        if std::env::var_os("RAVANA_LOGO").is_some_and(|value| value == "0") {
            tracing::info!(target: "d3d12", "RAVANA_LOGO=0: the start screen shows without Ravana's logo");
            return None;
        }
        let header = art::header(art::LOGO)
            .inspect_err(|error| tracing::warn!(target: "d3d12", %error, "Ravana's logo does not read; the start screen shows without it"))
            .ok()?;
        let (maker, made) = mpsc::channel();
        Some(Self {
            device: device.clone(),
            buffers,
            state: State::new(),
            art: (header.width, header.height),
            kit: None,
            logo: None,
            asked: false,
            making: None,
            made,
            maker,
            slots: vec![None; buffers],
            held: Vec::new(),
            used: 0,
            draws: None,
            last: None,
            pixels: 0,
            over: false,
        })
    }

    /// Runs before buffer `index` is recorded again, the buffer's last
    /// frame done and the presenter's fence at `completed`, the frame to
    /// show being the game's frame `order`: takes what the helpers made,
    /// reads the verdict the buffer's last frame wrote, counts presses and
    /// draws, and frees what the card is done with. False once all of it is
    /// freed, when the logo can go.
    pub(crate) fn before(&mut self, index: usize, completed: u64, order: Option<u64>) -> bool {
        self.receive();
        self.read_back(index);
        self.state
            .pressed(PRESSES.load(Ordering::Relaxed), Instant::now());
        let draws = self.draws_per_frame(order);
        self.state.drew(draws);
        if let Phase::Gone(why) = self.state.phase() {
            self.finish(why);
        }
        self.free(completed);
        !(self.over && self.held.is_empty())
    }

    /// Records into `list`, for swap-chain buffer `index`, `buffer` in
    /// `format` and the render-target state, once the game's frame was
    /// drawn into it through `viewport` with any plane over it, the look at
    /// that picture and the logo predicated on it, for the frame of fence
    /// value `value`.
    pub(crate) fn record(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        (index, buffer, format): (usize, &ID3D12Resource, u32),
        viewport: &D3D12_VIEWPORT,
        value: u64,
    ) {
        let Some(fade) = self.state.fade(Instant::now()) else {
            return;
        };
        let image = place::image(viewport);
        let Some(spot) = place::logo(image, self.art) else {
            return;
        };
        let Some(views) = self.views(format) else {
            return;
        };
        if !self.readable(buffer) {
            return;
        }
        self.ask(spot.width);
        let (Some(kit), Some(kept)) = (self.kit.as_ref(), self.slots.get_mut(index)) else {
            return;
        };
        let area = [image.x, image.y, image.width, image.height];
        kit.look_at_buffer(list, (buffer, views), area, index);
        let logo = self.logo.as_mut().filter(|logo| logo.width() == spot.width);
        let shown = logo.is_some();
        if let Some(logo) = logo {
            if let Some(upload) = logo.upload(list) {
                self.held.push((value, Held::Upload(upload)));
            }
            kit.draw(list, logo, (buffer, views.write), index, spot, fade);
        }
        *kept = Some(Slot {
            presses: PRESSES.load(Ordering::Relaxed),
            spot,
            drawn: shown,
        });
        self.used = value;
    }

    /// The views of a swap chain's buffers in `format`; for a format the
    /// logo is not drawn into, it gives up, saying why once.
    fn views(&mut self, format: u32) -> Option<Views> {
        let views = Views::of(format);
        if views.is_none() {
            tracing::info!(target: "d3d12", format, "the swap chain's format is not one Ravana's logo is drawn into; the start screen shows without it");
            self.state.fail();
        }
        views
    }

    /// Whether the last verdict read found the start screen, once one was.
    #[cfg(test)]
    pub(crate) const fn found(&self) -> Option<bool> {
        self.last
    }

    /// Whether programs may read `buffer`; when they may not, the logo
    /// gives up, saying why once.
    fn readable(&mut self, buffer: &ID3D12Resource) -> bool {
        let flags = unsafe { buffer.GetDesc() }.Flags;
        if flags.0 & D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE.0 == 0 {
            return true;
        }
        tracing::warn!(target: "d3d12", "programs may not read the swap chain's buffers; the start screen shows without Ravana's logo");
        self.state.fail();
        false
    }

    /// Asks the helpers for the programs, once, and for the logo `width`
    /// pixels across while none of that width is made or being made.
    fn ask(&mut self, width: u32) {
        if !self.asked {
            self.asked = true;
            let (device, buffers) = (self.device.clone(), self.buffers);
            self.spawn(move || Made::Kit(Kit::new(&device, buffers)));
        }
        let drawn = self.logo.as_ref().map(Logo::width);
        if self.making.is_none() && drawn != Some(width) {
            self.making = Some(width);
            let device = self.device.clone();
            self.spawn(move || Made::Logo(width, make_logo(&device, width)));
        }
    }

    /// Runs `make` on a helper thread, what it makes sent back.
    fn spawn(&mut self, make: impl FnOnce() -> Made + Send + 'static) {
        let maker = self.maker.clone();
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana logo"))
            .spawn(move || {
                let _ = maker.send(make());
            });
        if let Err(error) = spawned {
            tracing::warn!(target: "d3d12", %error, "no thread to make Ravana's logo; the start screen shows without it");
            self.state.fail();
        }
    }

    /// Takes what the helpers made: kept while the logo goes on, freed at
    /// once when it is over, as the card never used it.
    fn receive(&mut self) {
        while let Ok(made) = self.made.try_recv() {
            let made = match made {
                Made::Kit(kit) => kit.map(|kit| {
                    if !self.over {
                        self.kit = Some(kit);
                    }
                }),
                Made::Logo(width, logo) => {
                    if self.making == Some(width) {
                        self.making = None;
                    }
                    logo.map(|(logo, pixels)| {
                        self.pixels += pixels;
                        if self.over {
                            return;
                        }
                        if let Some(old) = self.logo.replace(logo) {
                            self.held.push((self.used, Held::Logo(old)));
                        }
                    })
                }
            };
            if let Err(error) = made {
                tracing::warn!(target: "d3d12", error, "Ravana's logo cannot be drawn; the start screen shows without it");
                self.state.fail();
            }
        }
    }

    /// Reads the verdict buffer `index`'s last frame wrote, if it recorded
    /// a look, and tells the state.
    fn read_back(&mut self, index: usize) {
        let Some(slot) = self.slots.get_mut(index).and_then(Option::take) else {
            return;
        };
        let Some(verdict) = self.kit.as_ref().and_then(|kit| kit.verdict(index)) else {
            return;
        };
        if self.last.replace(verdict.found) != Some(verdict.found) {
            tracing::debug!(
                target: "d3d12",
                found = verdict.found,
                stray_tiles = verdict.strays,
                lit = verdict.lit,
                "the look's verdict changed"
            );
        }
        if self.state.looked(verdict.found, slot.presses) {
            SEEN.store(true, Ordering::Release);
            tracing::info!(
                target: "d3d12",
                x = slot.spot.x,
                y = slot.spot.y,
                width = slot.spot.width,
                height = slot.spot.height,
                drawn = slot.drawn,
                lit = verdict.lit,
                "the start screen shows; Ravana's logo is drawn over it"
            );
        }
    }

    /// Draws the game recorded a frame since the last present, the game's
    /// frame then being `order`.
    fn draws_per_frame(&mut self, order: Option<u64>) -> u64 {
        let recorded = crate::list::state::called().0;
        let frame = order.unwrap_or(0);
        self.draws
            .replace((recorded, frame))
            .map_or(0, |(before, then)| {
                recorded.saturating_sub(before) / frame.saturating_sub(then).max(1)
            })
    }

    /// Holds everything made for the logo to be freed once the card is
    /// done with the last frame that used it, because of `why`.
    fn finish(&mut self, why: Why) {
        if self.over {
            return;
        }
        self.over = true;
        let (kit, logo) = (self.kit.take(), self.logo.take());
        self.held.push((self.used, Held::All(kit, logo, why)));
        self.slots.fill(None);
    }

    /// Frees what the card is done with, the presenter's fence being at
    /// `completed`, and says so.
    fn free(&mut self, completed: u64) {
        for (_, held) in self.held.extract_if(.., |(value, _)| *value <= completed) {
            match held {
                Held::Upload(upload) => {
                    let bytes = gpu::bytes_of(&self.device, &upload);
                    drop(upload);
                    tracing::debug!(target: "d3d12", bytes, "the logo's upload is freed");
                }
                Held::Logo(logo) => {
                    let bytes = logo.bytes(&self.device);
                    drop(logo);
                    tracing::debug!(target: "d3d12", bytes, "the logo at a size no longer drawn is freed");
                }
                Held::All(kit, logo, why) => {
                    let card = kit.as_ref().map_or(0, Kit::bytes)
                        + logo.as_ref().map_or(0, |logo| logo.bytes(&self.device));
                    drop((kit, logo));
                    tracing::info!(
                        target: "d3d12",
                        why = why.name(),
                        card_bytes = card,
                        cpu_bytes = self.pixels,
                        "{}",
                        farewell(why)
                    );
                }
            }
        }
    }
}

/// What the log says once everything made for the logo is freed, for
/// `why`.
const fn farewell(why: Why) -> &'static str {
    match why {
        Why::Press | Why::Picture => {
            "the start screen is left; Ravana's logo and its look are freed"
        }
        Why::Scene => {
            "the game draws its world without the start screen showing; the look is freed"
        }
        Why::Failed => "what was made for Ravana's logo is freed",
    }
}

/// The logo scaled to `width` pixels across and put on `device`, and the
/// CPU bytes its pixels took, all freed by the time it returns.
fn make_logo(device: &ID3D12Device, width: u32) -> Result<(Logo, u64), String> {
    let started = Instant::now();
    let alpha = art::decode(art::LOGO).map_err(|error| error.to_string())?;
    let coverage = art::cover(&alpha, width)
        .ok_or_else(|| String::from("the logo has no size to be drawn at"))?;
    let decoded = alpha.pixels.capacity();
    drop(alpha);
    let logo = Logo::new(device, &coverage).map_err(|error| error.to_string())?;
    let (height, scaled) = (coverage.height, coverage.pixels.capacity());
    drop(coverage);
    let bytes = u64::try_from(decoded + scaled).unwrap_or(u64::MAX);
    tracing::debug!(
        target: "d3d12",
        width,
        height,
        cpu_bytes = bytes,
        ms = started.elapsed().as_millis(),
        "Ravana's logo is scaled to its place and on the card; its pixels are freed"
    );
    Ok((logo, bytes))
}

/// A read-back buffer of `bytes` on `device`, in the copy destination state.
///
/// # Errors
///
/// Returns the device's error.
pub(super) fn readback(device: &ID3D12Device, bytes: u64) -> windows::core::Result<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &raw mut buffer,
        )
    }?;
    buffer.ok_or_else(|| windows::core::Error::from(E_FAIL))
}
