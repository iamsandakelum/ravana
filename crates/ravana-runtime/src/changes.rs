//! Changes written over the title's mapped executable before any of its
//! code runs: the write sites that compare before they write
//! (`RAVANA_WRITE_SITES`) and the frame-rate change
//! (`RAVANA_FRAME_INTERVAL_MS`), both worked out from bytes alone by the
//! loader's patch module.

use ravana_core::switches::Text;
use ravana_loader::patch::rate::{self, RateSite};
use ravana_loader::patch::sites;
use ravana_sys::patch::{EXECUTE_READ_WRITE, PatchError};
use ravana_title::frame_rate::SITES;

use crate::image::LoadedImage;

/// The frame interval asked for, in milliseconds.
static FRAME_INTERVAL_MS: Text = Text::new("RAVANA_FRAME_INTERVAL_MS");

/// The rate the title is given instead of the interval's, or `off`.
static TITLE_FPS: Text = Text::new("RAVANA_TITLE_FPS");

/// The file of write sites.
static WRITE_SITES: Text = Text::new("RAVANA_WRITE_SITES");

/// Why a write site was not rewritten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Skipped {
    /// This site is left as it is: why.
    Site(String),
    /// No more sites can be: why.
    All(String),
}

/// Writes `bytes` over code at `at`, its pages opened for the writing and
/// closed again, and makes every processor see them.
///
/// # Errors
///
/// A message when the pages cannot be opened.
pub(crate) fn write_code(at: usize, bytes: &[u8]) -> Result<(), String> {
    let previous = unsafe { ravana_sys::vm::protect(at, bytes.len(), EXECUTE_READ_WRITE) }
        .map_err(|error| format!("the code at {at:#x} cannot be opened: {error}"))?;
    let target = std::ptr::with_exposed_provenance_mut::<u8>(at);
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len()) };
    let _ = unsafe { ravana_sys::vm::protect(at, bytes.len(), previous) };
    ravana_sys::patch::settle(at, bytes.len());
    Ok(())
}

/// The `length` bytes at `base + rva` in an image of `size` bytes, cut at
/// its end.
fn read_clipped(base: usize, size: usize, rva: u32, length: usize) -> Vec<u8> {
    let start = usize::try_from(rva).unwrap_or(usize::MAX).min(size);
    let end = start.saturating_add(length).min(size);
    let at = std::ptr::with_exposed_provenance::<u8>(base + start);
    unsafe { std::slice::from_raw_parts(at, end - start) }.to_vec()
}

/// Gives the title at `base`, of `size` bytes, the frame rate `rate` at
/// each of `sites` whose bytes are the expected ones; how many changed.
pub(crate) fn change_rate(base: usize, size: usize, sites: &[RateSite], rate: u32) -> usize {
    let mut changed = 0;
    for site in sites {
        let stock = read_clipped(base, size, site.rva, site.length);
        let image_size = u64::try_from(size).unwrap_or(u64::MAX);
        let outcome = rate::change(site, image_size, &stock, rate)
            .map_err(|refusal| refusal.to_string())
            .and_then(|bytes| {
                let at = base + usize::try_from(site.rva).unwrap_or(usize::MAX - base);
                write_code(at, &bytes)
            });
        match outcome {
            Ok(()) => {
                changed += 1;
                tracing::info!(target: "pace", rva = format_args!("{:#x}", site.rva), rate, "a frame-rate read now gives the rate asked for");
            }
            Err(why) => {
                tracing::warn!(target: "pace", rva = format_args!("{:#x}", site.rva), "a frame-rate read is left as it is: {why}");
            }
        }
    }
    changed
}

/// The frame-rate change `RAVANA_FRAME_INTERVAL_MS` asks for, with
/// `RAVANA_TITLE_FPS`, over the title's executable `image`.
pub(crate) fn frame_rate(image: LoadedImage) {
    let Some(text) = FRAME_INTERVAL_MS.get() else {
        return;
    };
    let Some(interval) = rate::interval(text) else {
        tracing::warn!(target: "pace", "RAVANA_FRAME_INTERVAL_MS={text} is not a number of milliseconds between 0 and 1000; the game keeps its own pace");
        return;
    };
    let Some(rate) = rate::rate(interval, TITLE_FPS.get()) else {
        tracing::info!(target: "pace", "RAVANA_TITLE_FPS leaves the game its own pace");
        return;
    };
    let changed = change_rate(image.base_address(), image.size(), &SITES, rate);
    tracing::info!(
        target: "pace",
        interval_ms = interval,
        rate,
        changed,
        of = SITES.len(),
        frame_us = rate::frame_us(rate),
        interval_us_at_60_hz = rate::interval_us(rate, 60),
        interval_us_at_120_hz = rate::interval_us(rate, 120),
        "the game's own frame pace"
    );
}

/// Rewrites the write site at `site` to compare before it writes, with
/// AVX2 on the host (`avx2`) for vector stores.
///
/// # Errors
///
/// Why it was not: the site alone, or every later one too.
pub(crate) fn rewrite_site(site: usize, avx2: bool) -> Result<(), Skipped> {
    let mut read = [0_u8; 16];
    let from = std::ptr::with_exposed_provenance::<u8>(site);
    unsafe { std::ptr::copy_nonoverlapping(from, read.as_mut_ptr(), read.len()) };
    let found = sites::recognise(&read, avx2)
        .ok_or_else(|| Skipped::Site(String::from("not a store a stub can compare first")))?;
    let length = sites::stub_length(&found, &read)
        .and_then(|length| u64::try_from(length).ok())
        .ok_or_else(|| Skipped::Site(String::from("its stub cannot be made")))?;
    let at = u64::try_from(site).map_err(|_| Skipped::Site(String::from("out of reach")))?;
    let compare_at =
        ravana_sys::patch::place(at, length, |room| sites::stub_code(&found, &read, at, room))
            .map_err(|error| match error {
                PatchError::NoRoom => Skipped::All(error.to_string()),
                _ => Skipped::Site(error.to_string()),
            })?;
    let jump = sites::site_jump(at, found.length, compare_at)
        .ok_or_else(|| Skipped::Site(String::from("its stub is out of a jump's reach")))?;
    write_code(site, &jump).map_err(Skipped::Site)
}

/// Rewrites the write sites at `offsets` from `base`; how many were.
pub(crate) fn rewrite_sites(base: usize, offsets: &[u64], avx2: bool) -> usize {
    let mut count = 0;
    for &offset in offsets {
        let Some(site) = usize::try_from(offset)
            .ok()
            .and_then(|offset| base.checked_add(offset))
        else {
            continue;
        };
        match rewrite_site(site, avx2) {
            Ok(()) => count += 1,
            Err(Skipped::Site(why)) => {
                tracing::warn!(target: "sites", offset = format_args!("{offset:#x}"), "a write site is left as it is: {why}");
            }
            Err(Skipped::All(why)) => {
                tracing::warn!(target: "sites", offset = format_args!("{offset:#x}"), "no further write sites are rewritten: {why}");
                break;
            }
        }
    }
    count
}

/// The write sites `RAVANA_WRITE_SITES` lists for the title's executable
/// `image`, rewritten.
pub(crate) fn write_sites(image: LoadedImage) {
    let Some(file) = WRITE_SITES.get() else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(file) else {
        return;
    };
    let Some((name, _)) = ravana_sys::process::module_at(image.base_address()) else {
        return;
    };
    let size = u64::try_from(image.size()).unwrap_or(0);
    let offsets = sites::sites(&text, &name, size);
    let avx2 = std::arch::is_x86_feature_detected!("avx2");
    let count = rewrite_sites(image.base_address(), &offsets, avx2);
    tracing::info!(target: "sites", image = name.as_str(), count, listed = offsets.len(), "write sites compare before they write");
}
