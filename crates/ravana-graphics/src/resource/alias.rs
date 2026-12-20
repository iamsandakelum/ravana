//! Alias copies, spec 07 3.7: the title packs light in the shared-exponent
//! format into textures of 32-bit unsigned words with programs that cannot
//! write that format, and samples it through views in it placed at those
//! textures' addresses. On the PC these are two textures, so a placed,
//! game-filled texture that is the alias of a texture the card writes, at
//! exactly its address, is filled from the writer's copy when a list reads
//! it: the writer's texels copied whole into a buffer at the writer's
//! footprints and from the buffer into the placed texture's copy at its
//! own, the two alike in every part's offset, size and pitch, and the copy
//! counted filled, as an upload fills one, so views show it at once. The
//! buffer is cut from the kept heaps for its list alone and goes back once
//! the card has run the list, unless `RAVANA_ALIAS_FILLS_KEPT=0`, where
//! each placed copy keeps a buffer of its own for good: one for every
//! placed copy ever filled, 59 of them and 114 MiB after 330 s of play.
//! Where the writer's copy is castable to the placed format
//! (`super::casts`), the placed views read that copy as it is and nothing
//! is filled ([`cast_writer`]). Else a list fills a placed copy once, and
//! again only once it gave the card the writer to write since, as a
//! draw's target, through an unordered view, or as a copy's, a resolve's
//! or a clear's destination, unless `RAVANA_ALIAS_FILL_ONCE=0`: a fill
//! puts the writer back where the list had it, so every later bind of the
//! placed view, each draw of the tiled lighting's, copied the same texels
//! again. A writer with a depth side or twins is filled at every read, as
//! Ravana's own draws between the sides write it too.

use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ID3D12GraphicsCommandList, ID3D12Resource,
};

use super::copies::{self, Ask, DEPTH_STENCIL, PcTexture, RENDER_TARGET, UNORDERED};
use super::formats::{BUFFER, ResourceDescription, element, family, levels, pc_format};
use super::objects::description_at;
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

/// The most parts an alias copy moves: a cube of nine levels.
const MOST_PARTS: u32 = 54;

/// The copy-source state.
const COPY_SOURCE: u32 = 0x800;

/// The copy-dest state.
const COPY_DEST: u32 = 0x400;

/// The flags of a texture the card renders to or writes.
const WRITTEN: u32 = RENDER_TARGET | DEPTH_STENCIL | UNORDERED;

/// The writers of textures by their title address: textures the card
/// renders to, holds depth in or writes, noted as the title makes them and
/// let go as it frees them.
static WRITERS: LazyLock<Mutex<HashMap<u64, usize>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The buffers alias copies go through, by the placed copy's serial, with
/// `RAVANA_ALIAS_FILLS_KEPT=0`.
static BUFFERS: LazyLock<Mutex<HashMap<u64, Buffer>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Whether the buffer an alias copy goes through is cut from the kept
/// heaps for its list alone: `RAVANA_ALIAS_FILLS_KEPT`, on unless 0; with
/// 0 each placed copy keeps a buffer of its own.
static ALIAS_FILLS_KEPT: Flag = Flag::new("RAVANA_ALIAS_FILLS_KEPT", Rule::OnUnlessZero);

/// Whether a list fills a placed copy from its writer again only once the
/// card was given the writer to write since its last fill there:
/// `RAVANA_ALIAS_FILL_ONCE`, on unless 0.
static ALIAS_FILL_ONCE: Flag = Flag::new("RAVANA_ALIAS_FILL_ONCE", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread fills once a write whatever the switch
    /// says; the switch rules with none.
    pub(crate) static ONCE_TESTED: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Whether a list fills a placed copy once a write of its writer: a
/// test's choice on its thread, else `RAVANA_ALIAS_FILL_ONCE`.
fn fill_once() -> bool {
    #[cfg(test)]
    if let Some(once) = ONCE_TESTED.get() {
        return once;
    }
    ALIAS_FILL_ONCE.on()
}

/// The alias fills made since the start, for the tests.
static FILLS: AtomicU64 = AtomicU64::new(0);

/// The alias fills made since the start.
#[cfg(test)]
pub(crate) fn fills_made() -> u64 {
    FILLS.load(Ordering::Relaxed)
}

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread cuts alias copies' buffers from the
    /// kept heaps whatever the switch says; the switch rules with none.
    pub(crate) static KEPT_TESTED: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Whether alias copies' buffers are cut from the kept heaps: a test's
/// choice on its thread, else `RAVANA_ALIAS_FILLS_KEPT`.
fn kept() -> bool {
    #[cfg(test)]
    if let Some(kept) = KEPT_TESTED.get() {
        return kept;
    }
    ALIAS_FILLS_KEPT.on()
}

/// The placed copies keeping a buffer of their own for alias copies.
#[cfg(test)]
pub(crate) fn own_buffers() -> usize {
    BUFFERS.lock().unwrap_or_else(PoisonError::into_inner).len()
}

/// Whether a writer and a placed texture that differ was said.
static UNLIKE_SAID: AtomicBool = AtomicBool::new(false);

/// Notes the texture at `resource`, of `description` at `address`, as one
/// the card writes, when its flags say the title does not fill it, as the
/// title makes it, spec 07 3.7.
pub fn note_writer(resource: usize, address: u64, description: &ResourceDescription) {
    if description.flags & WRITTEN != 0 && description.dimension != BUFFER {
        WRITERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(address, resource);
    }
}

/// Lets the texture at `resource` go as the writer at `address` while the
/// title frees it, when that is still the writer noted there.
pub fn forget_writer(resource: usize, address: u64) {
    let mut writers = WRITERS.lock().unwrap_or_else(PoisonError::into_inner);
    if writers.get(&address) == Some(&resource) {
        writers.remove(&address);
    }
}

/// Whether a texture the card writes was made at `address`, so a placed
/// texture there may be its alias; no copy is made to tell.
pub fn has_writer(address: u64) -> bool {
    WRITERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&address)
}

/// Whether the placed texture `placed` is the alias of the written one
/// `written`, spec 07 3.7: neither a buffer, the placed one game-filled,
/// both of one sample, alike in dimension, width, height, levels and
/// slices, the written one neither depth nor in a stand-in's copy
/// (`stood_in`), and both formats of single-texel elements of the same
/// bytes.
pub fn aliases(
    placed: &ResourceDescription,
    written: &ResourceDescription,
    stood_in: bool,
) -> bool {
    let texel = |format: u32| match element(pc_format(format)) {
        Some((bytes, 1)) => Some(bytes),
        _ => None,
    };
    placed.dimension != BUFFER
        && placed.dimension == written.dimension
        && placed.flags & WRITTEN == 0
        && placed.samples.max(1) == 1
        && written.samples.max(1) == 1
        && placed.width == written.width
        && placed.height == written.height
        && placed.depth_or_array.max(1) == written.depth_or_array.max(1)
        && levels(placed) == levels(written)
        && written.flags & DEPTH_STENCIL == 0
        && !stood_in
        && texel(placed.format).is_some()
        && texel(placed.format) == texel(written.format)
}

/// The copy of the writer the placed texture of `description` at
/// `address` is the alias of, made now if needed; none for no writer
/// there or one it is not the alias of (said once).
fn writer_of(address: u64, description: &ResourceDescription) -> Option<Arc<PcTexture>> {
    let resource = *WRITERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&address)?;
    let written = unsafe { description_at(resource) }?;
    let (copy, _) = unsafe { copies::copy_of(resource, Ask::Make) }?;
    let stood_in = family(copy.format()) != family(pc_format(written.format));
    if aliases(description, &written, stood_in) {
        return Some(copy);
    }
    if !UNLIKE_SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", address = format_args!("{address:#x}"), placed = description.format, written = written.format, "a placed texture at a written texture's address is not its alias");
    }
    None
}

/// The title object of the writer whose copy the views of the placed
/// texture at `object`, placed at `address`, read as it is in their own
/// format: the alias's writer, its copy made now if needed and castable to
/// the placed texture's format (`super::casts`); none otherwise, the
/// placed texture then filled from it.
///
/// # Safety
///
/// `object` is 0, a live object, or memory that is no object of Ravana's.
pub unsafe fn cast_writer(object: usize, address: u64) -> Option<usize> {
    let description = unsafe { description_at(object) }?;
    let writer = *WRITERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&address)?;
    let copy = writer_of(address, &description)?;
    copy.casts_to(pc_format(description.format))
        .then_some(writer)
}

/// The footprints of the first `count` parts of `texture` and the bytes
/// they take together; none when the card gives none.
fn footprints(
    host: &Host,
    texture: &ID3D12Resource,
    count: u32,
) -> Option<(Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>, u64)> {
    let shape = unsafe { texture.GetDesc() };
    let length = usize::try_from(count).ok()?;
    let mut placed = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); length];
    let mut total = 0_u64;
    unsafe {
        host.device().GetCopyableFootprints(
            &raw const shape,
            0,
            count,
            0,
            Some(placed.as_mut_ptr()),
            None,
            None,
            Some(&raw mut total),
        );
    }
    (total != u64::MAX && total != 0).then_some((placed, total))
}

/// Whether two parts' footprints lie alike: offset, size and pitch.
fn alike(
    one: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    two: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) -> bool {
    one.Offset == two.Offset
        && one.Footprint.Width == two.Footprint.Width
        && one.Footprint.Height == two.Footprint.Height
        && one.Footprint.Depth == two.Footprint.Depth
        && one.Footprint.RowPitch == two.Footprint.RowPitch
}

/// Records on `list` a move of the buffer `buffer` from `before` to
/// `after`.
fn move_buffer(list: &ID3D12GraphicsCommandList, buffer: &ID3D12Resource, before: u32, after: u32) {
    let barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: ManuallyDrop::new(Some(buffer.clone())),
                Subresource: u32::MAX,
                StateBefore: D3D12_RESOURCE_STATES(before.cast_signed()),
                StateAfter: D3D12_RESOURCE_STATES(after.cast_signed()),
            }),
        },
    };
    unsafe { list.ResourceBarrier(std::slice::from_ref(&barrier)) };
    let made = ManuallyDrop::into_inner(unsafe { barrier.Anonymous.Transition });
    drop(ManuallyDrop::into_inner(made.pResource));
}

/// Records on `list` the copy of part `index` of `texture` into the
/// buffer `buffer` at `footprint`, or out of it when not `into_buffer`.
fn copy_part(
    list: &ID3D12GraphicsCommandList,
    (texture, buffer): (&ID3D12Resource, &ID3D12Resource),
    index: u32,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    into_buffer: bool,
) {
    let part = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    };
    let bytes = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: footprint,
        },
    };
    let (to, from) = if into_buffer {
        (&bytes, &part)
    } else {
        (&part, &bytes)
    };
    unsafe {
        list.CopyTextureRegion(
            std::ptr::from_ref(to),
            0,
            0,
            0,
            std::ptr::from_ref(from),
            None,
        );
    }
    drop(ManuallyDrop::into_inner(part.pResource));
    drop(ManuallyDrop::into_inner(bytes.pResource));
}

/// The buffer the alias copies of the placed copy `serial` go through, at
/// least `total` bytes in the card's own memory: one cut from the kept
/// heaps for the list alone, which the list holds until the card has run
/// it, or with `RAVANA_ALIAS_FILLS_KEPT=0` the placed copy's own, kept for
/// its later fills; none when the card gives none.
fn buffer_for(host: &Host, serial: u64, total: u64) -> Option<Buffer> {
    if kept() {
        return factory::make_for_lists(host, Kind::Unordered, total);
    }
    let mut buffers = BUFFERS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(buffer) = buffers.get(&serial).filter(|buffer| buffer.size >= total) {
        return Some(buffer.clone());
    }
    let made = factory::make(host, Kind::Unordered, total)?;
    buffers.insert(serial, made.clone());
    Some(made)
}

/// Fills the copy of the placed texture at `object`, placed at `address`,
/// from its writer's copy on `list` when it is the writer's alias, spec
/// 07 3.7: every level of the placed texture wanted first, so a copy made
/// holding only some levels gives way to one holding them all; the writer
/// moved to copy-source and its parts copied whole into the buffer, the
/// buffer into the placed copy, which the list leaves in copy-dest and
/// which counts as filled from then on, and the writer put back where the
/// list had it when that rendered or was written; once in a list while the
/// writer stays in copy-source, and with `RAVANA_ALIAS_FILL_ONCE` while
/// the list gave the card nothing to write a writer outside a depth group
/// since its last fill there. Whether it was filled so: false for no
/// writer, two textures not alike part for part, a placed copy still
/// holding only some levels, or no copy or buffer, and the caller uploads
/// from title memory instead.
///
/// # Safety
///
/// `object` is 0, a live object, or memory that is no object of Ravana's.
pub unsafe fn fill(host: &Host, list: &mut HostList, object: usize, address: u64) -> bool {
    let Some(description) = (unsafe { description_at(object) }) else {
        return false;
    };
    let Some(writer) = writer_of(address, &description) else {
        return false;
    };
    if list.given_up(&writer) {
        super::shared::refusal(super::shared::Refusal::AliasFill);
        return false;
    }
    unsafe { copies::want_level(object, 0) };
    let Some((placed, _)) = (unsafe { copies::copy_of(object, Ask::Make) }) else {
        return false;
    };
    if placed.base() != 0 {
        return false;
    }
    if list.state_of(&placed).is_some() && list.state_of(&writer) == Some(COPY_SOURCE) {
        return true;
    }
    let grouped =
        writer.twin().is_some() || writer.plane().is_some() || writer.depth_of().is_some();
    if !grouped && fill_once() && list.alias_filled(placed.serial(), &writer) {
        return true;
    }
    let slices = if description.dimension == 4 {
        1
    } else {
        u32::from(description.depth_or_array.max(1))
    };
    let parts = levels(&description) * slices;
    if parts == 0 || parts > MOST_PARTS {
        return false;
    }
    let (Some((from, total)), Some((to, other))) = (
        footprints(host, writer.texture(), parts),
        footprints(host, placed.texture(), parts),
    ) else {
        return false;
    };
    if total != other || !from.iter().zip(&to).all(|(one, two)| alike(one, two)) {
        return false;
    }
    let Some(buffer) = buffer_for(host, placed.serial(), total) else {
        return false;
    };
    let before = list.state_of(&writer).unwrap_or_else(|| writer.state());
    list.want(&writer, COPY_SOURCE);
    list.want(&placed, COPY_DEST);
    let own = crate::list::barrier::laid::own::Own::AliasFill;
    list.use_laid(&writer, crate::list::barrier::laid::ACCESS_COPY_SOURCE, own);
    list.use_laid(&placed, crate::list::barrier::laid::ACCESS_COPY_DEST, own);
    let pc = list.list().clone();
    let pair = (writer.texture(), &buffer.resource);
    move_buffer(&pc, &buffer.resource, 0, COPY_DEST);
    for (index, footprint) in (0_u32..).zip(&from) {
        copy_part(&pc, pair, index, *footprint, true);
    }
    move_buffer(&pc, &buffer.resource, COPY_DEST, COPY_SOURCE);
    let pair = (placed.texture(), &buffer.resource);
    for (index, footprint) in (0_u32..).zip(&to) {
        copy_part(&pc, pair, index, *footprint, false);
    }
    move_buffer(&pc, &buffer.resource, COPY_SOURCE, 0);
    list.hand_back();
    if placed.by_title() && placed.laid().is_none() {
        crate::list::barrier::laid::copies_seen(&pc);
    }
    if before & (0x4 | 0x8) != 0 {
        list.want(&writer, before);
    }
    list.hold(buffer);
    copies::note_filled_on_card(&placed);
    list.fills(&placed);
    list.note_alias_fill(placed.serial(), &writer);
    FILLS.fetch_add(1, Ordering::Relaxed);
    true
}
