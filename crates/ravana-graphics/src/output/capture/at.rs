//! Textures at the calls of a kept frame: with `RAVANA_CAPTURE_AT` naming
//! programs by their short hashes, comma-separated, each draw or dispatch
//! of a frame `RAVANA_CAPTURE` keeps with its textures
//! (`RAVANA_CAPTURE_TARGETS`) whose pipeline has one of them copies back,
//! just before the call and just after it, every texture copy it binds and
//! the targets it renders to, their first four levels, with the twins of
//! depth copies and the stencil plane of copies with one, saved beside the
//! frame as
//! `frame-<process>-<frame>-at<call>-<before|after>-<hash>-<n>-f<format>-<width>x<height>.png`,
//! the call numbered in the order of the frame's watched calls, so what a
//! pass found and what it left can be told apart.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ravana_core::switches::Text;
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_STATES, ID3D12Device};

use super::Copy;
use crate::list::host::HostList;
use crate::pipeline::Pipeline;
use crate::resource::copies::PcTexture;

/// The programs whose calls are watched, by short hash:
/// `RAVANA_CAPTURE_AT`.
static AT: Text = Text::new("RAVANA_CAPTURE_AT");

/// The levels of a texture copied at most.
const LEVELS: u32 = 4;

/// The format the stencil plane of a depth copy is read in: 8-bit
/// unsigned.
const STENCIL: u32 = 62;

/// A copy kept for a frame not presented yet, with its frame.
type Kept = (u64, Copy);

/// The copies of kept frames not presented yet, each with its frame.
static TAKEN: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

/// The watched calls of the frame being built numbered so far, and that
/// frame.
static CALLS: Mutex<(u64, u64)> = Mutex::new((0, 0));

/// Copies the frame being built kept so far, at most [`MOST`].
static KEPT: AtomicU64 = AtomicU64::new(0);

/// The most copies the watched calls of one frame keep.
const MOST: u64 = 4096;

thread_local! {
    /// The copies the call being bound on this thread named, while it is
    /// watched.
    static SEEN: RefCell<Option<Vec<Arc<PcTexture>>>> = const { RefCell::new(None) };
}

/// The short hashes [`AT`] names, read once.
fn hashes() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| AT.get().map_or_else(Vec::new, parse))
}

/// The short hashes `list` names, comma-separated, in lower case, the
/// empty ones left out.
pub fn parse(list: &str) -> Vec<String> {
    list.split(',')
        .map(|item| item.trim().to_ascii_lowercase())
        .filter(|item| !item.is_empty())
        .collect()
}

/// A watched call: its number in its frame, its frame and the hash that
/// matched.
#[derive(Debug, Clone)]
pub struct Watch {
    /// Its number among the frame's watched calls.
    call: u64,
    /// Its frame.
    frame: u64,
    /// The short hash of its program that is watched.
    hash: String,
}

/// Begins noting the copies the call of `pipeline` being bound on this
/// thread names, when the frame being built is kept with its textures and
/// a program of the pipeline is watched: the watch, numbered.
pub fn watched(pipeline: &Pipeline) -> Option<Watch> {
    let wanted = hashes();
    if wanted.is_empty() {
        return None;
    }
    let frame = crate::queue::presents() + 1;
    if !super::targets::noting(frame) {
        return None;
    }
    let hash = pipeline
        .stages()
        .iter()
        .find(|shader| wanted.iter().any(|known| *known == shader.short))?
        .short
        .clone();
    let call = {
        let mut calls = CALLS.lock().unwrap_or_else(PoisonError::into_inner);
        if calls.1 != frame {
            *calls = (0, frame);
            KEPT.store(0, Ordering::Relaxed);
        }
        calls.0 += 1;
        calls.0
    };
    SEEN.with(|seen| *seen.borrow_mut() = Some(Vec::new()));
    Some(Watch { call, frame, hash })
}

/// Notes `copy` as named by the call being bound on this thread, once,
/// when the call is watched.
pub fn seen(copy: &Arc<PcTexture>) {
    SEEN.with(|seen| {
        if let Some(named) = seen.borrow_mut().as_mut()
            && !named.iter().any(|known| Arc::ptr_eq(known, copy))
        {
            named.push(Arc::clone(copy));
        }
    });
}

/// Ends noting on this thread: the copies the watched call named, none
/// when no call is watched.
pub fn end() -> Vec<Arc<PcTexture>> {
    SEEN.with(|seen| seen.borrow_mut().take())
        .unwrap_or_default()
}

/// Records on `list`, of `device`, copies of each of `copies` as they
/// stand `when` the watched call `watch` runs: its first four levels,
/// the first level of its twins, and of its stencil plane when it has
/// one, each left in the state the list has it in; those the list does
/// not move are left out, as are those `RAVANA_CAPTURE_ONLY` does not
/// name where it names any. Kept for the frame's present.
pub fn snap(
    device: &ID3D12Device,
    list: &HostList,
    copies: &[Arc<PcTexture>],
    (watch, when): (&Watch, &str),
) {
    let mut kept = Vec::new();
    for (number, copy) in copies.iter().enumerate() {
        if !super::targets::asked(copy) {
            continue;
        }
        let own = (0..levels(copy).min(LEVELS)).map(|level| {
            let part = if level == 0 {
                String::new()
            } else {
                format!("-l{level}")
            };
            (copy, part, copy.format(), level)
        });
        let sides = own
            .chain(
                copy.twin()
                    .map(|twin| (twin, "-twin".to_owned(), twin.format(), 0)),
            )
            .chain(
                copy.plane()
                    .map(|plane| (plane, "-plane".to_owned(), plane.format(), 0)),
            )
            .chain(stenciled(copy).then(|| (copy, "-stencil".to_owned(), STENCIL, planes(copy))));
        for (side, part, format, index) in sides {
            let Some(state) = list.state_of(side) else {
                continue;
            };
            if KEPT.fetch_add(1, Ordering::Relaxed) >= MOST {
                return;
            }
            let state = D3D12_RESOURCE_STATES(state.cast_signed());
            let Some(mut made) =
                Copy::record_of(device, list.list(), (side.texture(), state), format, index)
            else {
                continue;
            };
            let shape = unsafe { side.texture().GetDesc() };
            let level = if part.starts_with("-l") { index } else { 0 };
            made.tag = Some(format!(
                "at{:03}-{when}-{}-{number:02}{part}-f{format}-{}x{}",
                watch.call,
                watch.hash,
                (shape.Width >> level).max(1),
                (shape.Height >> level).max(1)
            ));
            kept.push((watch.frame, made));
        }
    }
    TAKEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(kept);
}

/// Whether `copy` has a stencil plane: a copy in the 32-bit depth family
/// with stencil or the 24-bit one.
fn stenciled(copy: &PcTexture) -> bool {
    matches!(copy.format(), 19..=22 | 44..=47)
}

/// The levels of `copy`.
fn levels(copy: &PcTexture) -> u32 {
    u32::from(unsafe { copy.texture().GetDesc() }.MipLevels)
}

/// The subresources of one plane of `copy`: its levels times its slices,
/// the first subresource of its second plane.
fn planes(copy: &PcTexture) -> u32 {
    let shape = unsafe { copy.texture().GetDesc() };
    u32::from(shape.MipLevels) * u32::from(shape.DepthOrArraySize)
}

/// The copies the watched calls of frame `number` kept, taken for keeping
/// at its present, those of earlier frames let go.
pub fn taken(number: u64) -> Vec<Copy> {
    let mut taken = TAKEN.lock().unwrap_or_else(PoisonError::into_inner);
    let (now, later): (Vec<Kept>, Vec<Kept>) =
        taken.drain(..).partition(|(frame, _)| *frame <= number);
    *taken = later;
    now.into_iter()
        .filter(|(frame, _)| *frame == number)
        .map(|(_, copy)| copy)
        .collect()
}
