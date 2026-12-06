//! The memory of the sources a bake reads, spec 06 3.19: the title bakes
//! its characters' skin and decorations into textures once, for the run,
//! from sources its card holds, so a bake must not read zeros where a
//! source's pages are not mapped yet. The lead-in staging the upload of a
//! bake's source that no upload has filled, whose memory is not all there,
//! holds it until that memory is, up to `RAVANA_BAKE_SOURCE_WAIT_MS` (400,
//! 0 turning the wait off) for the source and two and a half times that
//! for a frame's sources together; a source an upload filled is kept as it
//! is while its memory is partly gone, never staged again with zeros. A
//! source still missing when its time runs out is staged as its memory
//! reads, zeros where it is not there, as the console reads memory not
//! there, told, and not waited for again.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::Number;

use super::copies::Upload;

/// The longest the upload of one bake source waits for its memory, in
/// milliseconds: `RAVANA_BAKE_SOURCE_WAIT_MS`, 400 when unset, 0 turning
/// the wait off.
static SOURCE_WAIT: Number = Number::new("RAVANA_BAKE_SOURCE_WAIT_MS");

/// The milliseconds a source waits when `RAVANA_BAKE_SOURCE_WAIT_MS` is
/// unset.
const SOURCE_WAIT_MS: i64 = 400;

/// The most a frame's bake sources wait for their memory together, in
/// halves of a source's time.
const FRAME_WAIT_HALVES: u64 = 5;

/// How often the memory of a waiting source is looked at.
const LOOK_EVERY: Duration = Duration::from_millis(2);

/// The most sources remembered as having waited out their time, the set
/// emptied when it would grow past them.
const MOST_WAITED_OUT: usize = 4_096;

/// The sources whose waits are told by address.
const MOST_TOLD: u64 = 32;

/// The milliseconds a test has a source wait whatever the switch says; 0
/// for the switch's.
#[cfg(test)]
pub(crate) static TEST_WAIT_MS: AtomicU64 = AtomicU64::new(0);

/// Sources that started waiting for their memory, since the start, for a
/// test to map memory only once a wait is under way.
#[cfg(test)]
pub(crate) static STARTED_WAITING: AtomicU64 = AtomicU64::new(0);

/// Forgets the sources that waited out their time and what the frame's
/// sources waited, so a test's source waits whatever earlier tests did.
#[cfg(test)]
pub(crate) fn forget_waits() {
    WAITED_OUT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    *FRAME_WAITED.lock().unwrap_or_else(PoisonError::into_inner) = (u64::MAX, 0);
}

/// The milliseconds one source waits, as `RAVANA_BAKE_SOURCE_WAIT_MS` says
/// or a test has it.
fn source_wait_ms() -> u64 {
    #[cfg(test)]
    {
        let tested = TEST_WAIT_MS.load(Ordering::Relaxed);
        if tested != 0 {
            return tested;
        }
    }
    u64::try_from(SOURCE_WAIT.or(SOURCE_WAIT_MS)).unwrap_or(0)
}

/// The frame whose sources' waits are being added up, and the
/// milliseconds they waited.
static FRAME_WAITED: Mutex<(u64, u64)> = Mutex::new((u64::MAX, 0));

/// The title addresses of sources that waited out their time.
static WAITED_OUT: LazyLock<Mutex<HashSet<usize>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Where in [`COUNTS`] a source whose memory was all there is counted.
const THERE: usize = 0;

/// Where a source that waited for its memory and got it is counted.
const WAITED: usize = 1;

/// Where a source staged with its memory still not all there is counted.
const MISSING: usize = 2;

/// Where a filled source kept as it was is counted.
const KEPT: usize = 3;

/// Where a source whose read found its memory there only in part is
/// counted.
const PARTLY: usize = 4;

/// Where the milliseconds all sources waited are added up.
const WAITED_MS: usize = 5;

/// Where a source staged missing whose memory came later is counted.
const CAME: usize = 6;

/// Where a source staged missing whose memory had not come 30 seconds on
/// is counted.
const NEVER: usize = 7;

/// Where a source not waited for, a page mapping not made yet covering
/// its memory, is counted.
const MAPPING: usize = 8;

/// Where a source read through the pool memory page mappings not made yet
/// will show at its address is counted.
const AHEAD: usize = 9;

/// Bake sources by what came of their memory, and the milliseconds they
/// waited, since the start.
static COUNTS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// The title addresses of the textures bakes start their colour targets
/// from, the slots at word 0x20 of their material constants.
static BASE_TEXTURES: LazyLock<Mutex<HashSet<u64>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// The title addresses of the textures bakes start their material and
/// specular targets from, the slots at words 0x40 and 0x60 of their
/// material constants.
static MATTE_TEXTURES: LazyLock<Mutex<HashSet<u64>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// The most bases remembered, the set emptied when it would grow past
/// them.
const MOST_BASES: usize = 4_096;

/// Whether a bake's data map, a source in BC7 unorm the material's own
/// constants name rather than its decoration records, takes the specular
/// colour of skin when it reads as nothing, [`BC7_SKIN`], rather than
/// none: `RAVANA_BAKE_DATA_GREY`, only when set to 1.
static DATA_GREY: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_BAKE_DATA_GREY",
    ravana_core::switches::Rule::OnlyIfOne,
);

/// Whether a test has data maps take the neutral blank whatever the switch
/// says.
#[cfg(test)]
pub(crate) static DATA_GREY_TESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The title addresses of the textures the material constants of bakes
/// name, their data maps and bases among them.
static MATERIAL_TEXTURES: LazyLock<Mutex<HashSet<u64>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// The host format of a data map: BC7 unorm.
const DATA_MAP: u32 = 98;

/// A BC7 block of the specular colour of skin, 30 of 255 in each colour,
/// which the title's ped pass reads as a fresnel of 0.028, with alpha just
/// under a half: mode 6, both endpoints alike with their low bits clear,
/// every texel the first.
pub(crate) const BC7_SKIN: [u8; 16] = (1_u128 << 6
    | 0x0F << 7
    | 0x0F << 14
    | 0x0F << 21
    | 0x0F << 28
    | 0x0F << 35
    | 0x0F << 42
    | 0x3F << 49
    | 0x3F << 56)
    .to_le_bytes();

/// Notes the texture whose memory starts at `address` as one the material
/// constants of a bake name.
pub fn note_material(address: u64) {
    let mut material = MATERIAL_TEXTURES
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if material.len() >= MOST_BASES {
        material.clear();
    }
    material.insert(address);
}

/// The blank a bake's source of host format `format` whose memory starts at
/// `address` reads when nothing of its memory is there, chosen by the word
/// of the material's constants that names it: zeros for the base of a
/// material or specular target, no specular colour, as the neutral grey
/// reads as a fresnel of 0.44, sixteen times skin's, a lacquered surface;
/// the neutral blank for the base of a colour target; with
/// `RAVANA_BAKE_DATA_GREY` the specular colour of skin for a data map the
/// material's constants name; else the bake's own, zeros but for a flat
/// normal, as decoration layers and the normal base keep.
pub fn blank_for(address: u64, format: u32) -> &'static [u8] {
    if is_matte(address) {
        return &[0];
    }
    if is_base(address) {
        return super::copies::blank_of(format);
    }
    let data_grey = {
        #[cfg(test)]
        let tested = DATA_GREY_TESTED.load(Ordering::Relaxed);
        #[cfg(not(test))]
        let tested = false;
        tested || DATA_GREY.on()
    };
    let data = format == DATA_MAP
        && data_grey
        && MATERIAL_TEXTURES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&address);
    if data {
        &BC7_SKIN
    } else {
        super::copies::bake_blank_of(format)
    }
}

/// Notes the texture whose memory starts at `address` as one a bake starts
/// a material or specular target from.
pub fn note_matte(address: u64) {
    let mut matte = MATTE_TEXTURES
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if matte.len() >= MOST_BASES {
        matte.clear();
    }
    matte.insert(address);
}

/// Whether the texture whose memory starts at `address` is one a bake
/// starts a material or specular target from.
fn is_matte(address: u64) -> bool {
    MATTE_TEXTURES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&address)
}

/// Notes the texture whose memory starts at `address` as one a bake starts
/// a colour target from.
pub fn note_base(address: u64) {
    let mut bases = BASE_TEXTURES.lock().unwrap_or_else(PoisonError::into_inner);
    if bases.len() >= MOST_BASES {
        bases.clear();
    }
    bases.insert(address);
}

/// Whether the texture whose memory starts at `address` is one a bake
/// starts a colour target from: one that reads as nothing takes the
/// neutral blank, not black, so a skin baked over it is grey until it is
/// right.
pub fn is_base(address: u64) -> bool {
    BASE_TEXTURES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&address)
}

/// The sources staged with their memory missing, watched until it comes:
/// address, bytes and when they were staged.
static WATCHED: Mutex<Vec<(usize, usize, Instant)>> = Mutex::new(Vec::new());

/// The most sources watched at once.
const MOST_WATCHED: usize = 1_024;

/// The sources looked at again a frame at most.
const LOOKS_A_FRAME: usize = 64;

/// How long a source staged missing is watched.
const WATCH_FOR: Duration = Duration::from_secs(30);

/// The bake sources since the start whose memory was all there, those
/// that waited for it and got it, those staged with it still missing,
/// those filled and kept as they were while it was partly gone, those
/// whose read found it there only in part, the milliseconds they all
/// waited, of those staged missing, those whose memory came later and
/// those whose memory had not come 30 seconds on, those not waited for as
/// a page mapping not made yet covered them, and those read through such
/// mappings' pool memory.
pub fn counts() -> [u64; 10] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// Whether the upload of the bake source `upload`, whose copy holds the
/// title memory `(from, size)`, reads that memory in frame `frame`: at
/// once where it is all there; never for a copy an upload filled, kept as
/// it is; at once where the pages with no view yet will be shown from pool
/// memory that is there by page mappings not made yet, read through it;
/// else once its memory is there or its time has run out, as `wait` says.
pub fn ready(upload: &Upload, (from, size): (usize, usize), frame: Option<u64>) -> bool {
    if crate::memory::copy::whole_there(from, size) {
        COUNTS[THERE].fetch_add(1, Ordering::Relaxed);
        return true;
    }
    if upload.copy.filled() {
        COUNTS[KEPT].fetch_add(1, Ordering::Relaxed);
        return false;
    }
    if crate::memory::copy::whole_there_ahead(from, size) {
        COUNTS[AHEAD].fetch_add(1, Ordering::Relaxed);
        return true;
    }
    if wait((from, size), frame) {
        COUNTS[WAITED].fetch_add(1, Ordering::Relaxed);
    } else {
        note_missing(upload, size);
    }
    true
}

/// Waits for title memory `(from, size)` to be all there, looking every
/// two milliseconds, for the source's time or what is left of frame
/// `frame`'s, whichever is less; memory that waited out its time once is
/// not waited for again, nor memory a page mapping not made yet covers, as
/// the thread that would make it is the one staging this upload. Whether
/// it came.
fn wait((from, size): (usize, usize), frame: Option<u64>) -> bool {
    let each = source_wait_ms();
    let waited_out = || WAITED_OUT.lock().unwrap_or_else(PoisonError::into_inner);
    if each == 0 || waited_out().contains(&from) {
        return false;
    }
    if crate::queue::pages::pending_over(from as u64, size as u64).is_some() {
        COUNTS[MAPPING].fetch_add(1, Ordering::Relaxed);
        return false;
    }
    let most = Duration::from_millis(each.min(room(frame.unwrap_or(0), each)));
    if most.is_zero() {
        return false;
    }
    #[cfg(test)]
    {
        STARTED_WAITING.fetch_add(1, Ordering::Relaxed);
    }
    let started = Instant::now();
    let mut there = false;
    while !there && started.elapsed() < most {
        std::thread::sleep(LOOK_EVERY);
        there = crate::memory::copy::whole_there(from, size);
    }
    spend(frame.unwrap_or(0), started.elapsed());
    if there {
        return true;
    }
    let mut out = waited_out();
    if out.len() >= MOST_WAITED_OUT {
        out.clear();
    }
    out.insert(from);
    false
}

/// The milliseconds frame `frame`'s sources may still wait, each source
/// waiting `each` at most.
fn room(frame: u64, each: u64) -> u64 {
    let most = each.saturating_mul(FRAME_WAIT_HALVES) / 2;
    let waited = FRAME_WAITED.lock().unwrap_or_else(PoisonError::into_inner);
    if waited.0 == frame {
        most.saturating_sub(waited.1)
    } else {
        most
    }
}

/// Adds `took` to what frame `frame`'s sources waited, and to what all
/// sources waited.
fn spend(frame: u64, took: Duration) {
    let millis = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
    COUNTS[WAITED_MS].fetch_add(millis, Ordering::Relaxed);
    let mut waited = FRAME_WAITED.lock().unwrap_or_else(PoisonError::into_inner);
    if waited.0 == frame {
        waited.1 = waited.1.saturating_add(millis);
    } else {
        *waited = (frame, millis);
    }
}

/// Counts the bake source `upload` of `size` bytes staged with its memory
/// still not all there and watches it until its memory comes; told among
/// the first 32 by address, bytes, format, size and the level its copy
/// starts at, with the bytes book views show of it, the 64 KiB pages of it
/// a view of the platform's shows a pool page at, and how long a page
/// mapping over it not made yet has waited.
fn note_missing(upload: &Upload, size: usize) {
    let address = usize::try_from(upload.address).unwrap_or(0);
    {
        let mut watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
        if watched.len() < MOST_WATCHED && !watched.iter().any(|&(at, _, _)| at == address) {
            watched.push((address, size, Instant::now()));
        }
    }
    let seen = COUNTS[MISSING].fetch_add(1, Ordering::Relaxed) + 1;
    if seen > MOST_TOLD {
        return;
    }
    let description = &upload.description;
    let mut runs = Vec::new();
    ravana_watch::hooks::book_runs(address, size, &mut runs);
    let book: usize = runs.iter().map(|&(start, end)| end - start).sum();
    let (shown, pages) =
        crate::queue::pages::shown_pages(upload.address, size as u64).unwrap_or_default();
    let pending_ms =
        crate::queue::pages::pending_over(upload.address, size as u64).map(|age| age.as_millis());
    tracing::warn!(target: "d3d12", seen, address = format_args!("{address:#x}"), size, format = description.format, width = description.width, height = description.height, levels = description.mips, base = upload.copy.base(), book, shown, pages, ?pending_ms, "a bake's source is staged with its memory not all there");
}

/// Looks again, 64 a call at most in turn, at the bake sources staged with
/// their memory missing: one whose memory is all there now is counted as
/// come, the first 32 told with how long after its staging and the pages
/// a view of the platform's shows of it now; one still missing 30 seconds
/// on is counted as never come and no longer watched.
pub fn look_again() {
    let taken: Vec<(usize, usize, Instant)> = {
        let mut watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
        let count = watched.len().min(LOOKS_A_FRAME);
        watched.drain(..count).collect()
    };
    if taken.is_empty() {
        return;
    }
    let mut still = Vec::with_capacity(taken.len());
    for (address, size, since) in taken {
        if crate::memory::copy::whole_there(address, size) {
            let came = COUNTS[CAME].fetch_add(1, Ordering::Relaxed) + 1;
            if came <= MOST_TOLD {
                let after_ms = since.elapsed().as_millis();
                let (shown, pages) = crate::queue::pages::shown_pages(address as u64, size as u64)
                    .unwrap_or_default();
                tracing::warn!(target: "d3d12", came, address = format_args!("{address:#x}"), size, after_ms, shown, pages, "a bake's source staged missing has its memory now");
            }
        } else if since.elapsed() >= WATCH_FOR {
            COUNTS[NEVER].fetch_add(1, Ordering::Relaxed);
        } else {
            still.push((address, size, since));
        }
    }
    WATCHED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(still);
}

/// Counts the bake source `upload` whose read found its memory there only
/// up to `gap` bytes, staged with zeros for the rest, told among the first
/// 32 by address, the bytes there and the level its copy starts at.
pub fn note_partly(upload: &Upload, gap: usize) {
    let seen = COUNTS[PARTLY].fetch_add(1, Ordering::Relaxed) + 1;
    if seen > MOST_TOLD {
        return;
    }
    tracing::warn!(target: "d3d12", seen, address = format_args!("{:#x}", upload.address), gap, base = upload.copy.base(), "a bake's source read its memory there only in part, zeros staged for the rest");
}
