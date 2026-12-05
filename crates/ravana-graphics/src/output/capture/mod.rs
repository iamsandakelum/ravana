//! Frames kept for checks (PLAN 3.3): with `RAVANA_CAPTURE=30,60,…` the
//! frames the title presents at those numbers are copied back from the
//! card by the present's own list; their pixels are hashed and checked for
//! being all one colour, both logged so runs compare frame by frame, and
//! written as PNG files to the logs folder. With `RAVANA_CAPTURE_EVERY=n`
//! every n-th frame is kept as well, and with `RAVANA_CAPTURE_WORLD=n` the
//! frame after every n-th frame of the world, one of at least 1000 draws,
//! up to 24 of them. A frame shown alone has the swap chain's buffer it was
//! drawn into kept too, as the screen showed it, the logo included; a
//! frame of two planes is kept as the screen showed it. The first frame
//! kept that is not all one colour is said. The copies are read and saved
//! on a thread of their own.

pub mod at;
pub mod indirect;
mod pixels;
pub mod targets;
#[cfg(test)]
mod tests;
pub mod views;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Number, Text};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATES,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource,
};

use super::draw::transition;

/// The numbers of the frames to keep.
static CAPTURE: Text = Text::new("RAVANA_CAPTURE");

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

/// Whether a frame kept has shown more than one colour yet.
static SHOWN_SOMETHING: AtomicBool = AtomicBool::new(false);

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

/// Whether the title's frame `number` is one to keep.
pub fn wanted(number: u64) -> bool {
    let every = count(&EVERY);
    named().contains(&number)
        || (every > 0 && number.is_multiple_of(every))
        || FOUND
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&number)
}

/// Notes that the title presented frame `number` after `draws` draws:
/// with `RAVANA_CAPTURE_WORLD_AFTER`, the frames that many frames after the
/// first frame of at least `WORLD_DRAWS` draws are kept; with
/// `RAVANA_CAPTURE_WORLD=n`, the frame after every n-th frame of at least
/// `WORLD_DRAWS` draws is kept, up to `MOST_WORLD` of them, whatever number
/// the world starts at.
pub fn presented(number: u64, draws: u64) {
    if draws >= WORLD_DRAWS && !WORLD_BEGUN.swap(true, Ordering::Relaxed) {
        let after: Vec<u64> = WORLD_AFTER.get().map_or_else(Vec::new, |list| {
            list.split(',')
                .filter_map(|item| item.trim().parse().ok())
                .collect()
        });
        if !after.is_empty() {
            let kept: Vec<u64> = after.iter().map(|&frames| number + frames).collect();
            tracing::info!(target: "host", first = number, ?kept, "the first frame of the world: frames after it are to be kept");
            FOUND
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend(kept);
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
    let mut found = FOUND.lock().unwrap_or_else(PoisonError::into_inner);
    if found.len() < MOST_WORLD {
        found.push(number + 1);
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
        })
    }
}

/// Reads `copies`, made by a list of the title's frame `number` that has
/// run, and saves them on a thread of their own, the frame's indirect
/// records first; a copy that cannot be read is said.
pub fn keep(number: u64, copies: Vec<Copy>) {
    if copies.is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana capture"))
        .spawn(move || {
            indirect::write(number);
            for copy in &copies {
                match copy.read(number) {
                    Ok(frame) => save(&frame),
                    Err(error) => {
                        tracing::warn!(target: "host", frame = number, %error, "a kept frame could not be read");
                    }
                }
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(target: "host", %error, "no thread to keep a frame");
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

/// Hashes `frame`, checks whether it is one colour, writes its PNG to
/// the logs folder when its format is one read here, a texture the frame
/// drew scaled to show what it holds, with its raw values beside it where
/// [`pixels::raw_values`] reads them, and logs all three.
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
