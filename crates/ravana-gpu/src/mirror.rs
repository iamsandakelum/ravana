//! Textures the GPU writes that lie on the same pages of the game's memory
//! share the card's memory, as they share the console's. The game keeps a
//! pool of pages for the targets of a frame and puts targets that are not
//! alive at once on the same pages; made apart on the PC they took 4 GB of
//! an 8 GB card where the console takes under 2. An arena holding such a
//! texture gets a heap of card memory as large as itself, its mirror, and a
//! texture whose pages lie one after another in the arena is placed in the
//! mirror at the same offset: two textures share card memory exactly where
//! they share pages. A texture larger on the PC than its pages, on pages
//! not one after another, multisampled, or in an arena too large to mirror,
//! is made apart as before.
//! `RAVANA_SHARED_TARGETS=0` makes every one apart.
//!
//! A texture taking over memory another left holds what that one wrote:
//! the game moves it out of the undefined layout first, discarding, which
//! the PC needs too, as its compression starts afresh then.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT, D3D12_BARRIER_LAYOUT_COMMON, D3D12_HEAP_DESC, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_ALLOCATION_INFO,
    D3D12_RESOURCE_DESC1, ID3D12Device10, ID3D12Device12, ID3D12Heap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use crate::directory::{PAGE, PAGE_BITS};

/// The largest arena mirrored, in bytes, unless the game's CPU only writes
/// it: the game's pool of targets takes 710 MiB, and larger arenas hold
/// memory of other kinds. One the CPU only writes is mirrored whatever its
/// size, as shaders then reach all of it on the card.
const LARGEST: u64 = 1 << 30;

/// Why a texture the GPU writes was made apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Apart {
    /// Its pages are not mapped, or not one after another in one arena.
    Scattered,
    /// Its arena is too large to mirror.
    Large,
    /// The PC lays it out larger than its pages, or misaligned there.
    Larger,
    /// It is multisampled, or castable to other formats on a card whose
    /// runtime cannot say what that takes.
    Kind,
    /// The card refused the mirror or the placement.
    Refused,
}

/// Textures placed in mirrors and their bytes, then textures made apart
/// for each [`Apart`], in order.
static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// The mirrors made, by arena id; `None` where the card refused one.
static MIRRORS: LazyLock<Mutex<HashMap<u64, Option<ID3D12Heap>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Bytes of the mirrors made.
static MIRRORED: AtomicU64 = AtomicU64::new(0);

/// Whether textures the GPU writes share mirrors: unless
/// `RAVANA_SHARED_TARGETS=0`.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_SHARED_TARGETS").is_none_or(|value| value != "0"))
}

/// Counts a texture made apart for `why`.
fn apart(why: Apart) {
    let index = match why {
        Apart::Scattered => 2,
        Apart::Large => 3,
        Apart::Larger => 4,
        Apart::Kind => 5,
        Apart::Refused => 6,
    };
    COUNTS[index].fetch_add(1, Ordering::Relaxed);
}

/// The arena the `bytes` of the game's memory at `address` lie in, one page
/// after another: its id, its bytes and the offset of `address` in it.
fn home(address: u64, bytes: u64) -> Option<(u64, u64, u64)> {
    if !address.is_multiple_of(PAGE) {
        return None;
    }
    let title = crate::title::title();
    let first = usize::try_from(address >> PAGE_BITS).ok()?;
    let pages = usize::try_from(bytes.div_ceil(PAGE)).ok()?;
    let (arena, offset) = title.locate(first)?;
    for (page, step) in (first + 1..first + pages).zip(1_u64..) {
        let (other, at) = title.locate(page)?;
        if other.id() != arena.id() || at != offset + step * PAGE {
            return None;
        }
    }
    Some((arena.id(), arena.bytes(), offset))
}

/// The mirror of arena `arena`, `bytes` long, made the first time, and
/// whether it was made now.
fn mirror(device: &ID3D12Device10, arena: u64, bytes: u64) -> Option<(ID3D12Heap, bool)> {
    let mut mirrors = MIRRORS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(made) = mirrors.get(&arena) {
        return made.clone().map(|heap| (heap, false));
    }
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: bytes,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_NONE,
    };
    let mut heap: Option<ID3D12Heap> = None;
    let made = match unsafe { device.CreateHeap(&raw const desc, &raw mut heap) } {
        Ok(()) => heap,
        Err(error) => {
            crate::ledger::out_of_memory(&error);
            tracing::warn!(target: "d3d12", %error, mib = bytes >> 20, "the card refused a mirror of the game's pool of targets; its textures are made apart");
            None
        }
    };
    if made.is_some() {
        MIRRORED.fetch_add(bytes, Ordering::Relaxed);
        crate::ledger::add(crate::ledger::Kind::Targets, bytes, false);
        tracing::info!(target: "d3d12", arena, mib = bytes >> 20, "the game's pool of targets is mirrored on the card: targets sharing its pages share the card's memory");
    }
    mirrors.insert(arena, made.clone());
    made.map(|heap| (heap, true))
}

/// What the card takes for the texture `pc` castable to `castable`.
fn allocation(
    device: &ID3D12Device10,
    pc: &D3D12_RESOURCE_DESC1,
    castable: Option<&[DXGI_FORMAT]>,
) -> Option<D3D12_RESOURCE_ALLOCATION_INFO> {
    let Some(formats) = castable else {
        return Some(unsafe { device.GetResourceAllocationInfo2(0, 1, pc, None) });
    };
    let newer: ID3D12Device12 = device.cast().ok()?;
    let count = u32::try_from(formats.len()).ok()?;
    let list = formats.as_ptr();
    Some(unsafe {
        newer.GetResourceAllocationInfo3(
            0,
            1,
            pc,
            Some(&raw const count),
            Some(&raw const list),
            None,
        )
    })
}

/// The PC texture `pc`, starting in `layout` and castable to `castable`,
/// of a texture the GPU writes that takes `bytes` of the game's memory at
/// `address`, placed in its arena's mirror at the texture's offset there;
/// `None` when it is made apart. A layout the card refuses for the texture
/// (the game starts depth textures in the layout of shader writes) gives
/// way to the common one, as for textures made apart.
pub(crate) fn place(
    device: &ID3D12Device10,
    pc: &D3D12_RESOURCE_DESC1,
    layout: D3D12_BARRIER_LAYOUT,
    castable: Option<&[DXGI_FORMAT]>,
    (address, bytes): (u64, u64),
) -> Option<ID3D12Resource> {
    if !on() || bytes == 0 {
        return None;
    }
    if pc.SampleDesc.Count > 1 {
        apart(Apart::Kind);
        return None;
    }
    let Some((arena, arena_bytes, offset)) = home(address, bytes) else {
        apart(Apart::Scattered);
        return None;
    };
    if arena_bytes > LARGEST && !crate::title::title().writes_never_read(arena) {
        apart(Apart::Large);
        return None;
    }
    let Some(info) = allocation(device, pc, castable) else {
        apart(Apart::Kind);
        return None;
    };
    let alignment = info.Alignment.max(1);
    if info.SizeInBytes > bytes.next_multiple_of(PAGE)
        || offset % alignment != 0
        || offset + info.SizeInBytes > arena_bytes
    {
        apart(Apart::Larger);
        return None;
    }
    let Some((heap, new)) = mirror(device, arena, arena_bytes) else {
        apart(Apart::Refused);
        return None;
    };
    if new {
        crate::title::title().live_on_card(arena, &heap);
    }
    let placed = |layout: D3D12_BARRIER_LAYOUT| {
        let mut resource: Option<ID3D12Resource> = None;
        let made = unsafe {
            device.CreatePlacedResource2(
                &heap,
                offset,
                pc,
                layout,
                None,
                castable,
                &raw mut resource,
            )
        };
        (made, resource)
    };
    let (made, resource) = match placed(layout) {
        (Err(_), _) if layout != D3D12_BARRIER_LAYOUT_COMMON => placed(D3D12_BARRIER_LAYOUT_COMMON),
        made => made,
    };
    match (made, resource) {
        (Ok(()), Some(resource)) => {
            COUNTS[0].fetch_add(1, Ordering::Relaxed);
            COUNTS[1].fetch_add(info.SizeInBytes, Ordering::Relaxed);
            Some(resource)
        }
        (made, _) => {
            if let Err(error) = made {
                tracing::debug!(
                    target: "d3d12",
                    %error,
                    format = pc.Format.0,
                    dimension = pc.Dimension.0,
                    size = format_args!("{}x{}x{}", pc.Width, pc.Height, pc.DepthOrArraySize),
                    levels = pc.MipLevels,
                    flags = format_args!("{:#x}", pc.Flags.0),
                    layout = layout.0,
                    castable = castable.map_or(0, <[DXGI_FORMAT]>::len),
                    offset = format_args!("{offset:#x}"),
                    bytes = info.SizeInBytes,
                    alignment = info.Alignment,
                    "the card refused a texture in a mirror; it is made apart"
                );
            }
            apart(Apart::Refused);
            None
        }
    }
}

/// Logs how textures the GPU writes were placed, when any were made.
pub(crate) fn log() {
    let [placed, bytes, scattered, large, larger, kind, refused] =
        COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed));
    if placed + scattered + large + larger + kind + refused == 0 {
        return;
    }
    tracing::info!(
        target: "d3d12",
        mirrors_mib = MIRRORED.load(Ordering::Relaxed) >> 20,
        placed,
        placed_mib = bytes >> 20,
        apart_scattered = scattered,
        apart_large_arena = large,
        apart_larger = larger,
        apart_kind = kind,
        apart_refused = refused,
        "textures the GPU writes in mirrors of the game's memory"
    );
}
