//! Frames kept for checks (PLAN 3.3): with `RAVANA_CAPTURE=30,60,…` the
//! frames the title presents at those numbers are copied back from the
//! card by the present's own list; their pixels are hashed and checked for
//! being all one colour, both logged so runs compare frame by frame, and
//! written as PNG files to the logs folder. With `RAVANA_CAPTURE_EVERY=n`
//! every n-th frame is kept as well, and with `RAVANA_CAPTURE_WORLD=n` the
//! frame after every n-th frame of the world, one of at least 1000 draws,
//! up to 24 of them. With `RAVANA_CAPTURE_BURST=seconds,frames` that many
//! frames in a row are kept from the first presented at or after that many
//! seconds on the clock the runtime gives, the time since the game opened
//! its input, so a scene's flashing can be measured frame to frame. With
//! `RAVANA_CAPTURE_TRIGGER=<file>`, a burst begins at the next frame each
//! time that file appears, which is then removed, so a burst can be asked
//! for from outside while someone plays; it keeps as many frames as the
//! file names, else those `RAVANA_CAPTURE_BURST` names, or 300. A frame
//! shown alone has the swap chain's buffer it was drawn into kept too, as
//! the screen showed it, the logo included; a frame of two planes is kept
//! as the screen showed it. The first frame kept that is not all one
//! colour is said. The copies are read and saved on a thread of their own,
//! and the NaNs and infinities each texture a kept frame drew holds are
//! counted into `frame-<process>-<frame>-nonfinite.txt`, the first such
//! texture, in the order first written, named with the call that first
//! wrote it.

pub mod at;
pub mod indirect;
pub(crate) mod pixels;
pub mod targets;
#[cfg(test)]
mod tests;
pub mod views;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use ravana_core::switches::{Flag, Number, Rule, Text};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATES,
    D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;

use super::draw::transition;

/// The numbers of the frames to keep.
static CAPTURE: Text = Text::new("RAVANA_CAPTURE");

/// The format of a kept copy of a buffer's bytes, saved as words rather
/// than as a picture.
const RAW_BYTES: u32 = 0;

/// Frames between the frames kept besides.
static EVERY: Number = Number::new("RAVANA_CAPTURE_EVERY");

/// Frames of the world between the frames kept after them.
static WORLD: Number = Number::new("RAVANA_CAPTURE_WORLD");

/// Frames after the first frame of the world to keep, comma-separated.
static WORLD_AFTER: Text = Text::new("RAVANA_CAPTURE_WORLD_AFTER");

/// Whether the first frame of the world was seen.
static WORLD_BEGUN: AtomicBool = AtomicBool::new(false);

/// Draws a frame makes at least to be a frame of the world.
const WORLD_DRAWS: u64 = 1000;

/// The most frames kept for following frames of the world.
const MOST_WORLD: usize = 24;

/// Frames of the world seen so far.
static WORLD_FRAMES: AtomicU64 = AtomicU64::new(0);

/// Frames to keep found while playing.
static FOUND: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// Whether [`FOUND`] has held a frame yet, read with no lock: [`wanted`]
/// is asked at every slot of every bind while kept frames keep their
/// textures, so it takes [`FOUND`]'s lock only once a frame was put
/// there, and the apply threads meet on no lock in a run that keeps none.
static FOUND_ANY: AtomicBool = AtomicBool::new(false);

/// Whether a frame kept has shown more than one colour yet.
static SHOWN_SOMETHING: AtomicBool = AtomicBool::new(false);

/// The seconds and the count of a burst of frames kept in a row.
static BURST: Text = Text::new("RAVANA_CAPTURE_BURST");

/// The most frames a burst keeps.
const MOST_BURST: u64 = 1200;

/// No frame: the burst has not begun.
const NOT_BEGUN: u64 = u64::MAX;

/// The first frame of the burst, once its time came; [`NOT_BEGUN`] before.
static BURST_FROM: AtomicU64 = AtomicU64::new(NOT_BEGUN);

/// The frames the burst begun keeps.
static BURST_FRAMES: AtomicU64 = AtomicU64::new(0);

/// The file whose appearing begins a burst: `RAVANA_CAPTURE_TRIGGER`.
static TRIGGER: Text = Text::new("RAVANA_CAPTURE_TRIGGER");

/// How many frames apart the trigger's file is looked for.
const TRIGGER_EVERY: u64 = 15;

/// The frames a triggered burst keeps where `RAVANA_CAPTURE_BURST` names
/// none.
const TRIGGERED_FRAMES: u64 = 300;

/// Kept frames sent ahead like any other, their copies read once the card
/// has run them: `RAVANA_CAPTURE_AHEAD=1`.
static AHEAD: Flag = Flag::new("RAVANA_CAPTURE_AHEAD", Rule::OnlyIfOne);

/// How long a kept frame sent ahead is waited for before it is left.
const AHEAD_LONGEST: Duration = Duration::from_secs(30);

/// How often a kept frame sent ahead looks whether the card has run it.
const AHEAD_LOOK: Duration = Duration::from_millis(1);

/// Whether kept frames are sent ahead like any other instead of waited
/// for, so frames kept overlap on the card as frames of play do.
pub fn ahead() -> bool {
    AHEAD.on()
}

/// The clock bursts are timed by, which the runtime gives: the time since
/// the game opened its input.
static CLOCK: OnceLock<fn() -> Option<Duration>> = OnceLock::new();

/// Gives the clock bursts are timed by, `clock`, the time since the game
/// opened its input; the first given stays.
pub fn time_bursts_by(clock: fn() -> Option<Duration>) {
    let _ = CLOCK.set(clock);
}

/// The time since the game opened its input, by the clock the runtime
/// gave; none before it gave one or while the input is not open.
pub fn since_opened() -> Option<Duration> {
    CLOCK.get().and_then(|clock| clock())
}

/// The seconds and the frames `text` asks a burst for, as
/// `seconds,frames`, the frames held to [`MOST_BURST`]; none for anything
/// else or for no frames.
fn burst_of(text: &str) -> Option<(f64, u64)> {
    let (seconds, frames) = text.split_once(',')?;
    let seconds = seconds
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)?;
    let frames = frames
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|&frames| frames > 0)?;
    Some((seconds, frames.min(MOST_BURST)))
}

/// The burst `RAVANA_CAPTURE_BURST` asks for.
fn burst_asked() -> Option<(f64, u64)> {
    static ASKED: OnceLock<Option<(f64, u64)>> = OnceLock::new();
    *ASKED.get_or_init(|| BURST.get().and_then(burst_of))
}

/// Whether frame `number` lies in a burst of `frames` from `from`.
const fn in_burst(number: u64, from: u64, frames: u64) -> bool {
    from != NOT_BEGUN && number >= from && number - from < frames
}

/// The file `RAVANA_CAPTURE_TRIGGER` names, read once.
fn trigger_file() -> Option<&'static Path> {
    static FILE: OnceLock<Option<PathBuf>> = OnceLock::new();
    FILE.get_or_init(|| {
        TRIGGER
            .get()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(PathBuf::from)
    })
    .as_deref()
}

/// The frames a triggered burst keeps: those its file names, `text`, held
/// to [`MOST_BURST`], else those `RAVANA_CAPTURE_BURST` names, else
/// [`TRIGGERED_FRAMES`].
fn triggered_frames(text: &str) -> u64 {
    text.trim()
        .parse::<u64>()
        .ok()
        .filter(|&frames| frames > 0)
        .map(|frames| frames.min(MOST_BURST))
        .or_else(|| burst_asked().map(|(_, frames)| frames))
        .unwrap_or(TRIGGERED_FRAMES)
}

/// Whether frame `number` is one the trigger's file is looked for at: one
/// of every [`TRIGGER_EVERY`], with no burst of `frames` from `from`
/// still keeping frames.
const fn trigger_looked_for(number: u64, from: u64, frames: u64) -> bool {
    number.is_multiple_of(TRIGGER_EVERY) && !in_burst(number, from, frames)
}

/// The frame numbers `RAVANA_CAPTURE` names.
fn named() -> &'static [u64] {
    static NAMED: OnceLock<Vec<u64>> = OnceLock::new();
    NAMED.get_or_init(|| {
        CAPTURE.get().map_or_else(Vec::new, |list| {
            list.split(',')
                .filter_map(|item| item.trim().parse().ok())
                .collect()
        })
    })
}

/// `switch` as a count, zero when it is unset or not above zero.
fn count(switch: &Number) -> u64 {
    switch
        .get()
        .and_then(|value| u64::try_from(value).ok())
        .unwrap_or(0)
}

/// Whether the title's frame `number` is one to keep: with no lock taken
/// unless a frame was found while playing ([`FOUND_ANY`]).
pub fn wanted(number: u64) -> bool {
    let every = count(&EVERY);
    let burst = in_burst(
        number,
        BURST_FROM.load(Ordering::Relaxed),
        BURST_FRAMES.load(Ordering::Relaxed),
    );
    named().contains(&number)
        || (every > 0 && number.is_multiple_of(every))
        || burst
        || (FOUND_ANY.load(Ordering::Acquire)
            && FOUND
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&number))
}

/// Puts `frames` among the frames found while playing, telling
/// [`wanted`] to look there from now on.
fn found(frames: impl IntoIterator<Item = u64>) {
    FOUND
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(frames);
    FOUND_ANY.store(true, Ordering::Release);
}

/// The least frames between the starts of two bursts [`begin_for`] begins.
const BEGUN_FOR_APART: u64 = 600;

/// The frame the last burst [`begin_for`] began at; [`NOT_BEGUN`] before.
static BEGUN_FOR: AtomicU64 = AtomicU64::new(NOT_BEGUN);

/// Whether a burst may begin at frame `next`, the last begun for a reason
/// at `last`, with a burst of `frames` from `from`: no burst keeps frames
/// there and none began for a reason in the [`BEGUN_FOR_APART`] frames
/// before it.
const fn may_begin_for(next: u64, last: u64, (from, frames): (u64, u64)) -> bool {
    !in_burst(next, from, frames) && (last == NOT_BEGUN || next >= last + BEGUN_FOR_APART)
}

/// Begins a burst of `frames` frames, at most `MOST_BURST`, at the next
/// frame, for `why`, said, where `may_begin_for` lets it: for what the
/// runtime finds wrong while nobody is there to ask for one.
pub fn begin_for(frames: u64, why: &str) {
    let next = crate::queue::presents() + 1;
    let last = BEGUN_FOR.load(Ordering::Relaxed);
    let running = (
        BURST_FROM.load(Ordering::Relaxed),
        BURST_FRAMES.load(Ordering::Relaxed),
    );
    if !may_begin_for(next, last, running)
        || BEGUN_FOR
            .compare_exchange(last, next, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let frames = frames.min(MOST_BURST);
    BURST_FRAMES.store(frames, Ordering::Relaxed);
    BURST_FROM.store(next, Ordering::Relaxed);
    tracing::info!(target: "host", first = next, frames, why, "frames are kept in a row from here");
}

/// Begins the burst `RAVANA_CAPTURE_BURST` asks for at the frame after
/// `number` once its time has come on the clock given, said once.
fn begin_burst(number: u64) {
    let Some((seconds, frames)) = burst_asked() else {
        return;
    };
    if BURST_FROM.load(Ordering::Relaxed) != NOT_BEGUN {
        return;
    }
    let due = CLOCK
        .get()
        .and_then(|clock| clock())
        .is_some_and(|since| since.as_secs_f64() >= seconds);
    if !due {
        return;
    }
    BURST_FRAMES.store(frames, Ordering::Relaxed);
    if BURST_FROM
        .compare_exchange(NOT_BEGUN, number + 1, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
    {
        tracing::info!(target: "host", first = number + 1, frames, seconds, "frames are kept in a row from here (RAVANA_CAPTURE_BURST)");
    }
}

/// Begins a burst at the frame after `number` where the file
/// `RAVANA_CAPTURE_TRIGGER` names has appeared, keeping as many frames as
/// [`triggered_frames`] reads from it, removing it, said each time; looked
/// for every [`TRIGGER_EVERY`] frames while no burst keeps frames.
fn begin_triggered(number: u64) {
    let Some(file) = trigger_file() else {
        return;
    };
    let from = BURST_FROM.load(Ordering::Relaxed);
    if !trigger_looked_for(number, from, BURST_FRAMES.load(Ordering::Relaxed)) {
        return;
    }
    let Ok(text) = std::fs::read_to_string(file) else {
        return;
    };
    if std::fs::remove_file(file).is_err() {
        return;
    }
    let frames = triggered_frames(&text);
    BURST_FRAMES.store(frames, Ordering::Relaxed);
    BURST_FROM.store(number + 1, Ordering::Relaxed);
    tracing::info!(target: "host", first = number + 1, frames, file = %file.display(), "frames are kept in a row from here (RAVANA_CAPTURE_TRIGGER)");
}

/// Notes that the title presented frame `number` after `draws` draws:
/// with `RAVANA_CAPTURE_WORLD_AFTER`, the frames that many frames after the
/// first frame of at least `WORLD_DRAWS` draws are kept; with
/// `RAVANA_CAPTURE_WORLD=n`, the frame after every n-th frame of at least
/// `WORLD_DRAWS` draws is kept, up to `MOST_WORLD` of them, whatever number
/// the world starts at; with `RAVANA_CAPTURE_BURST`, the burst begins at
/// the next frame once its time has come, and with
/// `RAVANA_CAPTURE_TRIGGER` each time its file appears.
pub fn presented(number: u64, draws: u64) {
    begin_burst(number);
    begin_triggered(number);
    if draws >= WORLD_DRAWS && !WORLD_BEGUN.swap(true, Ordering::Relaxed) {
        let after: Vec<u64> = WORLD_AFTER.get().map_or_else(Vec::new, |list| {
            list.split(',')
                .filter_map(|item| item.trim().parse().ok())
                .collect()
        });
        if !after.is_empty() {
            let kept: Vec<u64> = after.iter().map(|&frames| number + frames).collect();
            tracing::info!(target: "host", first = number, ?kept, "the first frame of the world: frames after it are to be kept");
            found(kept);
        }
    }
    let every = count(&WORLD);
    if every == 0 || draws < WORLD_DRAWS {
        return;
    }
    let seen = WORLD_FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    if !seen.is_multiple_of(every) {
        return;
    }
    let room = FOUND.lock().unwrap_or_else(PoisonError::into_inner).len() < MOST_WORLD;
    if room {
        found([number + 1]);
        tracing::info!(target: "host", frame = number + 1, draws, "a frame of the world is to be kept");
    }
}

/// A texture copied back: its rows packed tight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// The title's frame it shows.
    pub number: u64,
    /// Whether it is the swap chain's buffer, as the screen showed it.
    pub screen: bool,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The DXGI format its pixels are read in.
    pub format: u32,
    /// Bytes of one row.
    pub row_bytes: usize,
    /// The rows.
    pub pixels: Vec<u8>,
    /// What a texture the frame drew is named by, none for the frame.
    pub tag: Option<String>,
    /// The list that first wrote a texture the frame drew, none for the
    /// frame.
    pub writer: Option<u64>,
}

/// A texture's copy recorded into a list, read once the list has run.
#[derive(Debug)]
pub struct Copy {
    /// Whether it is the swap chain's buffer.
    screen: bool,
    /// The DXGI format its pixels are read in.
    format: u32,
    /// The buffer it is copied into.
    buffer: ID3D12Resource,
    /// Its first level's place in the buffer.
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    /// Its rows.
    rows: u32,
    /// Bytes of one row.
    row_bytes: u64,
    /// What a texture the frame drew is named by, none for the frame.
    pub tag: Option<String>,
    /// The list that first wrote a texture the frame drew, none for the
    /// frame.
    pub writer: Option<u64>,
}

/// The location of `resource`'s first level, or of `footprint` in it
/// when given; it holds no reference of its own to the resource.
fn location(
    resource: &ID3D12Resource,
    footprint: Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
) -> D3D12_TEXTURE_COPY_LOCATION {
    location_of(resource, footprint, 0)
}

/// The location of subresource `index` of `resource`, or of `footprint`
/// in it when given; it holds no reference of its own to the resource.
fn location_of(
    resource: &ID3D12Resource,
    footprint: Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
    index: u32,
) -> D3D12_TEXTURE_COPY_LOCATION {
    let held = unsafe {
        std::mem::transmute_copy::<ID3D12Resource, std::mem::ManuallyDrop<Option<ID3D12Resource>>>(
            resource,
        )
    };
    match footprint {
        Some(footprint) => D3D12_TEXTURE_COPY_LOCATION {
            pResource: held,
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        },
        None => D3D12_TEXTURE_COPY_LOCATION {
            pResource: held,
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: index,
            },
        },
    }
}

impl Copy {
    /// Records into `list` a copy of the first level of `texture`, which
    /// is in `state` and is left in it, read in `format`, the swap chain's
    /// buffer when `screen`; `None`, said, for a texture of many samples or
    /// when no buffer for it can be made on `device`.
    pub fn record(
        device: &ID3D12Device,
        list: &ID3D12GraphicsCommandList,
        (texture, state): (&ID3D12Resource, D3D12_RESOURCE_STATES),
        format: u32,
        screen: bool,
    ) -> Option<Self> {
        let mut made = Self::record_of(device, list, (texture, state), format, 0)?;
        made.screen = screen;
        Some(made)
    }

    /// Records into `list` a copy of subresource `index` of `texture`, as
    /// [`Copy::record`] copies its first level, read in `format`.
    pub fn record_of(
        device: &ID3D12Device,
        list: &ID3D12GraphicsCommandList,
        (texture, state): (&ID3D12Resource, D3D12_RESOURCE_STATES),
        format: u32,
        index: u32,
    ) -> Option<Self> {
        let description = unsafe { texture.GetDesc() };
        if description.SampleDesc.Count > 1 {
            tracing::warn!(target: "host", format, "a picture of many samples is not kept");
            return None;
        }
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let (mut rows, mut row_bytes, mut total) = (0_u32, 0_u64, 0_u64);
        unsafe {
            device.GetCopyableFootprints(
                &raw const description,
                index,
                1,
                0,
                Some(&raw mut footprint),
                Some(&raw mut rows),
                Some(&raw mut row_bytes),
                Some(&raw mut total),
            );
        }
        let buffer = super::logo::readback(device, total)
            .inspect_err(
                |error| tracing::warn!(target: "host", %error, "no buffer to keep a frame in"),
            )
            .ok()?;
        let moves = state != D3D12_RESOURCE_STATE_COPY_SOURCE;
        if moves {
            let readable = transition(texture, state, D3D12_RESOURCE_STATE_COPY_SOURCE);
            unsafe { list.ResourceBarrier(&[readable]) };
        }
        let (destination, source) = (
            location(&buffer, Some(footprint)),
            location_of(texture, None, index),
        );
        unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
        if moves {
            let back = transition(texture, D3D12_RESOURCE_STATE_COPY_SOURCE, state);
            unsafe { list.ResourceBarrier(&[back]) };
        }
        Some(Self {
            screen: false,
            format,
            buffer,
            footprint,
            rows,
            row_bytes,
            tag: None,
            writer: None,
        })
    }

    /// Records into `list` a copy of `length` bytes of the buffer
    /// `source` from `offset`, in a state a copy reads or promoted to one,
    /// saved as words with `tag`; `None`, said, when no buffer for them can
    /// be made on `device` or `length` is past 4 GiB.
    pub fn record_bytes(
        device: &ID3D12Device,
        list: &ID3D12GraphicsCommandList,
        (source, offset): (&ID3D12Resource, u64),
        length: u64,
        tag: String,
    ) -> Option<Self> {
        let width = u32::try_from(length).ok()?;
        let buffer = super::logo::readback(device, length)
            .inspect_err(
                |error| tracing::warn!(target: "host", %error, "no buffer to keep a frame's constants in"),
            )
            .ok()?;
        unsafe { list.CopyBufferRegion(&buffer, 0, source, offset, length) };
        Some(Self {
            screen: false,
            format: RAW_BYTES,
            buffer,
            footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT_UNKNOWN,
                    Width: width,
                    Height: 1,
                    Depth: 1,
                    RowPitch: width,
                },
            },
            rows: 1,
            row_bytes: length,
            tag: Some(tag),
            writer: None,
        })
    }

    /// The texture as copied back, of the title's frame `number`, once the
    /// list that copied it has run.
    ///
    /// # Errors
    ///
    /// The buffer's mapping refused, or sizes past the address space.
    pub fn read(&self, number: u64) -> windows::core::Result<Frame> {
        let fail = || windows::core::Error::from(E_FAIL);
        let row_bytes = usize::try_from(self.row_bytes).map_err(|_| fail())?;
        let pitch = usize::try_from(self.footprint.Footprint.RowPitch).map_err(|_| fail())?;
        let first = usize::try_from(self.footprint.Offset).map_err(|_| fail())?;
        let rows = usize::try_from(self.rows).map_err(|_| fail())?;
        let mut mapped = std::ptr::null_mut();
        unsafe { self.buffer.Map(0, None, Some(&raw mut mapped)) }?;
        let mut pixels = Vec::with_capacity(row_bytes * rows);
        for row in 0..rows {
            let start = mapped.cast::<u8>().wrapping_add(first + row * pitch);
            pixels.extend_from_slice(unsafe { std::slice::from_raw_parts(start, row_bytes) });
        }
        unsafe { self.buffer.Unmap(0, None) };
        Ok(Frame {
            number,
            screen: self.screen,
            width: self.footprint.Footprint.Width,
            height: self.footprint.Footprint.Height,
            format: self.format,
            row_bytes,
            pixels,
            tag: self.tag.clone(),
            writer: self.writer,
        })
    }
}

/// Reads `copies`, made by a list of the title's frame `number` that has
/// run, and saves them on a thread of their own, the frame's indirect
/// records first and the NaNs and infinities of the textures it drew
/// last; a copy that cannot be read is said.
pub fn keep(number: u64, copies: Vec<Copy>) {
    keep_once_run(number, copies, None);
}

/// Saves `copies` of the title's frame `number` as [`keep`] does, made by a
/// list sent ahead whose submission is numbered `value`: its thread reads
/// them once the card has run it.
pub fn keep_after(number: u64, copies: Vec<Copy>, value: u64) {
    keep_once_run(number, copies, Some(value));
}

/// Whether the card has run the submission numbered `value`, looking every
/// [`AHEAD_LOOK`] for [`AHEAD_LONGEST`] at most.
fn run_by_card(value: u64) -> bool {
    let Some(host) = crate::host::host() else {
        return false;
    };
    let started = std::time::Instant::now();
    while host.finished() < value {
        if started.elapsed() >= AHEAD_LONGEST {
            return false;
        }
        std::thread::sleep(AHEAD_LOOK);
    }
    true
}

/// Saves `copies` of the title's frame `number` on a thread of their own,
/// once the card has run the submission numbered `after` where one is
/// given; a frame the card has not run in [`AHEAD_LONGEST`] is said and
/// left.
fn keep_once_run(number: u64, copies: Vec<Copy>, after: Option<u64>) {
    if copies.is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana capture"))
        .spawn(move || {
            if let Some(value) = after
                && !run_by_card(value)
            {
                tracing::warn!(target: "host", frame = number, value, "a kept frame sent ahead was not run by the card in time; it is left (RAVANA_CAPTURE_AHEAD)");
                return;
            }
            indirect::write(number);
            let mut counted = Vec::new();
            for copy in &copies {
                match copy.read(number) {
                    Ok(frame) => {
                        if frame.format == RAW_BYTES {
                            save_bytes(&frame);
                            continue;
                        }
                        if let Some(tag) = frame.tag.clone() {
                            counted.push(Counted {
                                tag,
                                writer: frame.writer,
                                counts: pixels::non_finite(&frame),
                            });
                        }
                        save(&frame);
                    }
                    Err(error) => {
                        tracing::warn!(target: "host", frame = number, %error, "a kept frame could not be read");
                    }
                }
            }
            write_non_finite(number, &counted);
        });
    if let Err(error) = spawned {
        tracing::warn!(target: "host", %error, "no thread to keep a frame");
    }
}

/// A texture a kept frame drew, counted: its tag, the list that first
/// wrote it, and its NaNs, infinities and texels where its format is read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Counted {
    /// What it is named by.
    tag: String,
    /// The list that first wrote it.
    writer: Option<u64>,
    /// Its NaNs, infinities and texels, where its format is read.
    counts: Option<pixels::Texels>,
}

/// The call that first wrote the texture of order `order`, such as
/// `t014`, in `calls`, a kept frame's order of calls: the first call of
/// list `writer` after the line saying that list writes it.
fn first_call(calls: &str, order: &str, writer: u64) -> Option<String> {
    let list = format!("list {writer} ");
    let marker = format!("{list}writes {order} ");
    let mut lines = calls.lines().skip_while(|line| !line.starts_with(&marker));
    lines.next()?;
    lines
        .filter_map(|line| line.strip_prefix(&list))
        .find(|rest| !rest.starts_with(' ') && !rest.starts_with("writes "))
        .map(str::to_owned)
}

/// The lines of `frame-<process>-<frame>-nonfinite.txt` for the textures
/// `counted` in the order first written, the frame's `calls` naming the
/// call that first wrote the first holding NaN or infinity, and the first
/// holding values at the top of half floats: those two first, then a line
/// for each texture.
fn non_finite_lines(counted: &[Counted], calls: &str) -> Vec<String> {
    let first_where = |held: fn(&pixels::Texels) -> bool, what: &str| {
        counted
            .iter()
            .find(|texture| texture.counts.as_ref().is_some_and(held))
            .map_or_else(
                || format!("no texture holds {what}"),
                |texture| {
                    let order = texture.tag.split('-').next().unwrap_or_default();
                    let call = texture
                        .writer
                        .and_then(|writer| first_call(calls, order, writer))
                        .unwrap_or_else(|| String::from("not in the calls"));
                    format!(
                        "first holding {what}: {}, written first by list {}: {call}",
                        texture.tag,
                        texture
                            .writer
                            .map_or_else(|| String::from("?"), |writer| writer.to_string())
                    )
                },
            )
    };
    [
        first_where(|counts| counts.nan > 0 || counts.inf > 0, "NaN or infinity"),
        first_where(|counts| counts.top > 0, "the top of half floats"),
    ]
    .into_iter()
    .chain(counted.iter().map(|texture| {
        let writer = texture
            .writer
            .map_or_else(String::new, |writer| format!(" list {writer}"));
        match texture.counts {
            Some(counts) => format!(
                "{}{writer}: nan {} inf {} top {} of {}",
                texture.tag, counts.nan, counts.inf, counts.top, counts.all
            ),
            None => format!("{}{writer}: not read", texture.tag),
        }
    }))
    .collect()
}

/// Writes the NaNs, infinities and values at the top of half floats of
/// the textures `counted` that the title's frame `number` drew beside its
/// pictures, and says the first holding a NaN or an infinity, or that none
/// does, and the first holding values at the top, where one does.
fn write_non_finite(number: u64, counted: &[Counted]) {
    if counted.is_empty() {
        return;
    }
    let Ok(config) = ravana_core::Config::load(&ravana_core::ConfigOverrides::default()) else {
        return;
    };
    let process = std::process::id();
    let calls = std::fs::read_to_string(
        config
            .logs_dir()
            .join(format!("frame-{process}-{number}-calls.txt")),
    )
    .unwrap_or_default();
    let lines = non_finite_lines(counted, &calls);
    let path = config
        .logs_dir()
        .join(format!("frame-{process}-{number}-nonfinite.txt"));
    if let Err(error) = std::fs::write(&path, lines.join("\n") + "\n") {
        tracing::warn!(target: "host", %error, "the NaNs of a kept frame's textures could not be written");
    }
    let held = counted.iter().any(|texture| {
        texture
            .counts
            .is_some_and(|counts| counts.nan > 0 || counts.inf > 0)
    });
    let first = lines.first().map_or("", String::as_str);
    if held {
        tracing::warn!(target: "host", frame = number, first, "textures the kept frame drew hold NaN or infinity");
    } else {
        tracing::info!(target: "host", frame = number, textures = counted.len(), "no texture the kept frame drew holds NaN or infinity");
    }
    let top = counted
        .iter()
        .any(|texture| texture.counts.is_some_and(|counts| counts.top > 0));
    if top {
        let first = lines.get(1).map_or("", String::as_str);
        tracing::info!(target: "host", frame = number, first, "textures the kept frame drew hold values at the top of half floats");
    }
}

/// Whether every pixel of `frame` is the same.
fn uniform(frame: &Frame) -> bool {
    let size = frame.row_bytes / usize::try_from(frame.width.max(1)).unwrap_or(1);
    size > 0
        && frame
            .pixels
            .chunks_exact(size)
            .all(|pixel| frame.pixels.get(..size) == Some(pixel))
}

/// The file name `frame` is written as: the process, the frame's number,
/// and `-screen` for the swap chain's buffer, or the tag of a texture
/// the frame drew.
fn file_name(frame: &Frame) -> String {
    let screen = if frame.screen { "-screen" } else { "" };
    let tag = frame
        .tag
        .as_ref()
        .map_or_else(String::new, |tag| format!("-{tag}"));
    format!(
        "frame-{}-{}{screen}{tag}.png",
        std::process::id(),
        frame.number
    )
}

/// Writes the bytes `frame` holds, a copy of a buffer's bytes, as words
/// in a text file beside the frame's textures, its name the frame's with
/// `.txt`, and logs it.
fn save_bytes(frame: &Frame) {
    let written = ravana_core::Config::load(&ravana_core::ConfigOverrides::default())
        .ok()
        .and_then(|config| {
            let path = config.logs_dir().join(file_name(frame)).with_extension("txt");
            std::fs::write(&path, views::words(&frame.pixels))
                .inspect_err(
                    |error| tracing::warn!(target: "host", %error, "a kept frame's constants could not be written"),
                )
                .ok()
                .map(|()| path)
        });
    tracing::info!(
        target: "host",
        frame = frame.number,
        bytes = frame.pixels.len(),
        hash = &blake3::hash(&frame.pixels).to_hex().as_str()[..16],
        txt = ?written,
        "constants a watched call read captured"
    );
}

/// Hashes `frame`, checks whether it is one colour, writes its PNG to
/// the logs folder when its format is one read here, a texture the frame
/// drew scaled to show what it holds, with its raw values beside it where
/// [`pixels::raw_values`] reads them and its bytes beside it as a `.bin`
/// file where `RAVANA_CAPTURE_ONLY` narrows what is kept, and logs all
/// three.
fn save(frame: &Frame) {
    let hash = blake3::hash(&frame.pixels).to_hex();
    let one_colour = uniform(frame);
    let drawn = frame.tag.is_some();
    if !drawn && !frame.screen && !one_colour && !SHOWN_SOMETHING.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "host", frame = frame.number, "the screen shows more than one colour for the first time");
    }
    let pixels = if drawn {
        pixels::scaled(frame).or_else(|| pixels::rgb(frame))
    } else {
        pixels::rgb(frame)
    };
    let written = pixels.and_then(|rgb| {
        let config = ravana_core::Config::load(&ravana_core::ConfigOverrides::default()).ok()?;
        let path = config.logs_dir().join(file_name(frame));
        std::fs::write(&path, pixels::png(frame.width, frame.height, &rgb))
            .inspect_err(
                |error| tracing::warn!(target: "host", %error, "a kept frame could not be written"),
            )
            .ok()?;
        if drawn && let Some(raw) = pixels::raw_values(frame) {
            let _ = std::fs::write(path.with_extension("txt"), raw);
        }
        if drawn && targets::narrowed() {
            let _ = std::fs::write(path.with_extension("bin"), &frame.pixels);
        }
        Some(path)
    });
    tracing::info!(
        target: "host",
        frame = frame.number,
        width = frame.width,
        height = frame.height,
        format = frame.format,
        hash = &hash.as_str()[..16],
        uniform = one_colour,
        png = ?written,
        "{}",
        match (drawn, frame.screen) {
            (true, _) => "a texture the kept frame drew captured",
            (false, true) => "screen captured",
            (false, false) => "frame captured",
        }
    );
}
