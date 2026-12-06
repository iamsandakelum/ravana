//! Static samplers in one order, spec 09 3.14. The driver keeps static
//! samplers in a table of its own, in the order a process first makes each,
//! and a compiled pipeline holds its samplers' places in that table, so its
//! disk cache finds a pipeline again only where those places match: a
//! pipeline made by threads in another order, or in another process, as
//! `ravana warm`'s are, misses. So every static sampler met is written once,
//! in the order first met, to `static-samplers.txt` in the pipelines folder,
//! and every process makes them all in that order as its device is made,
//! each in a root signature of its own kept for the process's life: a
//! sampler's place is then its line, in every process. A line is the
//! sampler's ten words in lowercase hex, unpadded, with single spaces: its
//! filter, its three address modes, its level of detail bias, its most
//! anisotropy, its comparison, its border and its finest and coarsest
//! levels. `RAVANA_SAMPLER_ORDER=0` turns it off. The samplers made as the
//! device is made hold their lines' places in every process, so a pipeline
//! all of whose samplers they are may be kept in the pipeline library with
//! those places in its name, [`primed_places`]; one first met later in a
//! run holds whatever place came next in that process.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use ravana_programs::emit::samplers::StaticSampler;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1_1, D3D12_COMPARISON_FUNC, D3D12_FILTER,
    D3D12_ROOT_SIGNATURE_DESC1, D3D12_ROOT_SIGNATURE_FLAG_NONE, D3D12_SHADER_VISIBILITY_ALL,
    D3D12_STATIC_BORDER_COLOR, D3D12_STATIC_SAMPLER_DESC, D3D12_TEXTURE_ADDRESS_MODE,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC, D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0,
    D3D12SerializeVersionedRootSignature, ID3D12Device, ID3D12RootSignature,
};

use super::{library, translation};

/// Makes static samplers in one order: on unless `RAVANA_SAMPLER_ORDER=0`.
static ORDER: Flag = Flag::new("RAVANA_SAMPLER_ORDER", Rule::OnUnlessZero);

/// The list's file in the pipelines folder.
pub const FILE: &str = "static-samplers.txt";

/// How long to wait between tries for a list another process holds.
const RETRY: Duration = Duration::from_millis(5);

/// How long to try for a list another process holds before going on in
/// this process's own order.
const MOST_WAIT: Duration = Duration::from_secs(10);

/// The Windows error of a file another process holds.
const SHARING_VIOLATION: i32 = 32;

/// A static sampler as the list keeps it.
pub type Words = [u32; 10];

/// The samplers this process made, in order, each with the root signature
/// that keeps it.
#[derive(Debug, Default)]
struct Made {
    /// The samplers made, or tried and refused.
    words: HashSet<Words>,
    /// The root signatures keeping them, kept for the process's life.
    kept: Vec<ID3D12RootSignature>,
    /// The samplers made, in the order made, each at its place in the
    /// driver's table.
    placed: Vec<Words>,
}

/// The samplers this process made, under the lock syncs take.
static MADE: Mutex<Option<Made>> = Mutex::new(None);

/// The samplers made, read without the syncs' lock.
static SEEN: RwLock<Option<HashSet<Words>>> = RwLock::new(None);

/// The places in the driver's table of the samplers made as the device was
/// made, by their words.
static PRIMED: OnceLock<HashMap<Words, u32>> = OnceLock::new();

/// The words of `sampler`.
pub fn words(sampler: &StaticSampler) -> Words {
    let [u, v, w] = sampler.address;
    [
        sampler.filter,
        u,
        v,
        w,
        sampler.mip_lod_bias.to_bits(),
        sampler.max_anisotropy,
        sampler.comparison,
        sampler.border,
        sampler.min_lod.to_bits(),
        sampler.max_lod.to_bits(),
    ]
}

/// The list's line of `words`.
pub fn line(words: &Words) -> String {
    let mut text = String::new();
    for (at, word) in words.iter().enumerate() {
        let _ = write!(text, "{}{word:x}", if at == 0 { "" } else { " " });
    }
    text
}

/// The words of the list's `line`; none unless it holds ten hex words.
pub fn parse(line: &str) -> Option<Words> {
    let mut words = [0_u32; 10];
    let mut parts = line.split(' ');
    for word in &mut words {
        *word = u32::from_str_radix(parts.next()?, 16).ok()?;
    }
    parts.next().is_none().then_some(words)
}

/// The sampler of `words` as D3D12 describes a static one, in register 0
/// of space 0, seen by every stage.
fn described(words: &Words) -> D3D12_STATIC_SAMPLER_DESC {
    let code = |value: u32| value.cast_signed();
    D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER(code(words[0])),
        AddressU: D3D12_TEXTURE_ADDRESS_MODE(code(words[1])),
        AddressV: D3D12_TEXTURE_ADDRESS_MODE(code(words[2])),
        AddressW: D3D12_TEXTURE_ADDRESS_MODE(code(words[3])),
        MipLODBias: f32::from_bits(words[4]),
        MaxAnisotropy: words[5],
        ComparisonFunc: D3D12_COMPARISON_FUNC(code(words[6])),
        BorderColor: D3D12_STATIC_BORDER_COLOR(code(words[7])),
        MinLOD: f32::from_bits(words[8]),
        MaxLOD: f32::from_bits(words[9]),
        ShaderRegister: 0,
        RegisterSpace: 0,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

/// A root signature of the one sampler `words` alone, made on `device`;
/// none when refused.
pub(crate) fn keeper(device: &ID3D12Device, words: &Words) -> Option<ID3D12RootSignature> {
    let sampler = described(words);
    let description = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: 0,
                pParameters: std::ptr::null(),
                NumStaticSamplers: 1,
                pStaticSamplers: &raw const sampler,
                Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
            },
        },
    };
    let mut blob: Option<ID3DBlob> = None;
    unsafe { D3D12SerializeVersionedRootSignature(&raw const description, &raw mut blob, None) }
        .ok()?;
    let blob = blob?;
    let pointer = unsafe { blob.GetBufferPointer() };
    let length = unsafe { blob.GetBufferSize() };
    let bytes = unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), length) };
    unsafe { device.CreateRootSignature::<ID3D12RootSignature>(0, bytes) }.ok()
}

/// The list in `folder`, opened for this process alone, made when missing;
/// tried again every 5 ms for 10 s while another process holds it. None
/// when it cannot be opened, said.
fn lock_list(folder: &Path) -> Option<File> {
    let started = Instant::now();
    loop {
        let opened = std::fs::create_dir_all(folder).and_then(|()| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .open(folder.join(FILE))
        });
        match opened {
            Ok(file) => return Some(file),
            Err(error)
                if error.raw_os_error() == Some(SHARING_VIOLATION)
                    && started.elapsed() < MOST_WAIT =>
            {
                std::thread::sleep(RETRY);
            }
            Err(error) => {
                tracing::warn!(target: "pipelines", %error, "the static samplers' list cannot be opened: this process makes them in its own order");
                return None;
            }
        }
    }
}

/// The lines of the list `text` to make, in its order, then those of
/// `mine` it lacks, none of them made in this process already, `made`; and
/// the text to append for those of `mine`.
fn queue(text: &str, mine: &[Words], made: &HashSet<Words>) -> (Vec<Words>, String) {
    let mut queued = Vec::new();
    let mut listed = HashSet::new();
    for words in text.lines().filter_map(parse) {
        if listed.insert(words) && !made.contains(&words) {
            queued.push(words);
        }
    }
    let mut append = String::new();
    if !text.is_empty() && !text.ends_with('\n') && mine.iter().any(|words| !listed.contains(words))
    {
        append.push('\n');
    }
    for words in mine {
        if listed.insert(*words) {
            if !made.contains(words) {
                queued.push(*words);
            }
            append.push_str(&line(words));
            append.push('\n');
        }
    }
    (queued, append)
}

/// Makes on `device` the samplers of the list in `folder` this process has
/// not, in its order, and then those of `mine` it lacks, written to it;
/// how many were made. One the card refuses is said and not tried again.
pub(crate) fn sync(device: &ID3D12Device, folder: Option<&Path>, mine: &[Words]) -> usize {
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    let made = made.get_or_insert_with(Made::default);
    let mut file = folder.and_then(lock_list);
    let mut text = String::new();
    if let Some(file) = file.as_mut()
        && let Err(error) = file.read_to_string(&mut text)
    {
        tracing::warn!(target: "pipelines", %error, "the static samplers' list cannot be read");
        text.clear();
    }
    let (queued, append) = queue(&text, mine, &made.words);
    let mut count = 0;
    for words in &queued {
        if let Some(kept) = keeper(device, words) {
            made.kept.push(kept);
            made.placed.push(*words);
            count += 1;
        } else {
            tracing::warn!(target: "pipelines", sampler = line(words), "the card refuses a static sampler of the list");
        }
        made.words.insert(*words);
    }
    if let Some(file) = file.as_mut()
        && !append.is_empty()
        && let Err(error) = file
            .seek(SeekFrom::End(0))
            .and_then(|_| file.write_all(append.as_bytes()))
    {
        tracing::warn!(target: "pipelines", %error, "the static samplers' list cannot be written");
    }
    *SEEN.write().unwrap_or_else(PoisonError::into_inner) = Some(made.words.clone());
    count
}

/// The pipelines folder, which holds the list; none in this crate's own
/// tests, which make their samplers in their own order and leave the list
/// alone.
fn folder() -> Option<std::path::PathBuf> {
    if cfg!(test) {
        return None;
    }
    translation::cache_root().map(|root| root.join(library::FOLDER))
}

/// Makes on `device`, just made, every sampler of the list in its order,
/// before anything else can make one.
pub fn prime(device: &ID3D12Device) {
    if !ORDER.on() {
        return;
    }
    let made = sync(device, folder().as_deref(), &[]);
    let placed = MADE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or_else(HashMap::new, |made| places_of(&made.placed));
    let _ = PRIMED.set(placed);
    tracing::info!(target: "pipelines", made, "the static samplers of the list are made in its order");
}

/// Each of `placed`, samplers in the order made, by its place in the
/// driver's table.
fn places_of(placed: &[Words]) -> HashMap<Words, u32> {
    placed
        .iter()
        .zip(0_u32..)
        .map(|(words, place)| (*words, place))
        .collect()
}

/// The places in the driver's table of `samplers` when [`prime`] made every
/// one of them, so each holds its line's place in every process; none when
/// one was not, as one first met in this run, or the order is off.
pub fn primed_places<'a>(
    samplers: impl IntoIterator<Item = &'a StaticSampler>,
) -> Option<Vec<u32>> {
    let primed = PRIMED.get()?;
    places_in(primed, samplers.into_iter().map(words))
}

/// The places `primed` gives each of `samplers`; none when it gives one
/// none.
fn places_in(
    primed: &HashMap<Words, u32>,
    samplers: impl Iterator<Item = Words>,
) -> Option<Vec<u32>> {
    samplers.map(|words| primed.get(&words).copied()).collect()
}

/// Makes the static samplers of `samplers` this process has not, in the
/// list's order, writing new ones to it, before a root signature holding
/// them is made on `device`.
pub fn know<'a>(device: &ID3D12Device, samplers: impl IntoIterator<Item = &'a StaticSampler>) {
    let mine: Vec<Words> = samplers.into_iter().map(words).collect();
    if mine.is_empty() || !ORDER.on() {
        return;
    }
    let known = SEEN
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|seen| mine.iter().all(|words| seen.contains(words)));
    if !known {
        sync(device, folder().as_deref(), &mine);
    }
}

#[cfg(test)]
mod tests;
