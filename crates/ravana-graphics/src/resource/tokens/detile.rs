//! How a token's levels go from the bytes its reads brought to the card:
//! the shape of a token's texture for one description and first level, the
//! texture itself, made the first time something needs it, and the
//! detiling of a transient buffer's bytes into upload memory at the host's
//! footprints of the pieces, each a level of a slice, that the buffer holds
//! whole.

use std::collections::{BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError};

use ravana_formats::{Dimension, Layout};

use super::super::copies::{self, PcTexture};
use super::super::formats::{ResourceDescription, TEXTURE_3D, layout};
use super::super::placed::description_of;
use super::super::sizes::{self, Placed};
use crate::host::Host;
use crate::memory::factory::{self, Buffer};

/// The alignment each piece's footprint starts at in upload memory.
const PLACEMENT: u64 = 512;

/// How a token's texture of one description holds the levels from one
/// first level on, of every slice.
#[derive(Debug)]
pub struct Shape {
    /// The console layout of the description's one plane.
    layout: Layout,
    /// The title level that is the host texture's level 0.
    base: u32,
    /// The first title level it holds.
    held: u32,
    /// The host texture's description: the title's cut to start at
    /// `base`, in the host's format.
    host: ResourceDescription,
}

/// Shapes by description key and first level; none for a description no
/// shape takes.
type Shapes = HashMap<([u32; 14], u32), Option<Arc<Shape>>>;

/// Shapes made so far.
static SHAPES: LazyLock<Mutex<Shapes>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The shape of a token's texture of description `key` holding the levels
/// from `first` on, made the first time it is asked for; none for a
/// description without a console layout, of more than one plane, or laid
/// out in a mode whose addresses hang on the console's pipes.
pub fn shape(key: &[u32; 14], first: u32) -> Option<Arc<Shape>> {
    SHAPES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry((*key, first))
        .or_insert_with(|| Shape::of(key, first).map(Arc::new))
        .clone()
}

/// The shape of description `key` cut to start at level `first`, its sides
/// halved that many times and its levels that many fewer, whose level 0 is
/// title level `first`: the layout a whole cube range's bytes are in.
pub fn shifted(key: &[u32; 14], first: u32) -> Option<Arc<Shape>> {
    let mut cut = *key;
    let width = (u64::from(key[5]) << 32 | u64::from(key[4])) >> first.min(63);
    cut[4] = u32::try_from(width & u64::from(u32::MAX)).unwrap_or(0);
    cut[5] = u32::try_from(width >> 32).unwrap_or(0);
    cut[6] = key[6].checked_shr(first).unwrap_or(0);
    let levels = (key[7] >> 16).saturating_sub(first);
    cut[7] = key[7] & 0xFFFF | levels << 16;
    shape(&cut, 0)
}

impl Shape {
    /// The shape of `key` from `first`, made now.
    fn of(key: &[u32; 14], first: u32) -> Option<Self> {
        let description = description_of(key);
        let texture = layout(&description)?;
        if texture.swizzle.xor() || texture.planes.len() != 1 {
            return None;
        }
        let plane = texture.planes.into_iter().next()?.layout;
        let last = plane.desc.mips.checked_sub(1)?;
        let held = first.min(last);
        let base = whole_blocks_from(&description, plane.desc.block, held);
        let host = cut(&description, base, plane.desc.mips);
        Some(Self {
            layout: plane,
            base,
            held,
            host,
        })
    }

    /// The console layout of the description's plane.
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The title level that is the host texture's level 0.
    pub fn base(&self) -> u32 {
        self.base
    }

    /// The first title level it holds.
    pub fn held(&self) -> u32 {
        self.held
    }

    /// The host texture's description.
    pub fn host(&self) -> &ResourceDescription {
        &self.host
    }

    /// The host texture's levels.
    pub fn levels(&self) -> u32 {
        u32::from(self.host.mips).max(1)
    }

    /// The host texture's slices: one for a volume, else its array size.
    pub fn slices(&self) -> u32 {
        if self.host.dimension == TEXTURE_3D {
            1
        } else {
            u32::from(self.host.depth_or_array).max(1)
        }
    }

    /// The host subresource holding title level `level` of slice `slice`;
    /// none for a level or slice the texture does not hold.
    pub fn subresource(&self, level: u32, slice: u32) -> Option<u32> {
        if level < self.held.max(self.base) {
            return None;
        }
        let levels = self.levels();
        let within = level - self.base;
        (within < levels && slice < self.slices()).then(|| slice * levels + within)
    }

    /// The host's footprint of subresource `index`, at offset 0, by the
    /// PC's documented rules.
    pub fn footprint(&self, index: u32) -> Option<sizes::Footprint> {
        sizes::subresource(&self.host, index)
    }
}

/// The finest level from `held` down whose sides, of the texture of
/// `description`, are whole blocks of `block` texels: `held` for a format
/// that is not block-compressed.
fn whole_blocks_from(description: &ResourceDescription, block: u32, held: u32) -> u32 {
    let block = u64::from(block);
    if block <= 1 {
        return held;
    }
    let whole = |level: u32| {
        let side = |texels: u64| (texels >> level).max(1).is_multiple_of(block);
        side(description.width) && side(u64::from(description.height))
    };
    (0..=held).rev().find(|&level| whole(level)).unwrap_or(0)
}

/// The host description of a texture of `description` and `levels` levels
/// cut to start at level `base`: its sides, and a volume's depth, halved
/// that many times, at least 1, the levels from `base` on, in the host's
/// format for a texture shaders only read.
fn cut(description: &ResourceDescription, base: u32, levels: u32) -> ResourceDescription {
    let depth_or_array = if description.dimension == TEXTURE_3D {
        description
            .depth_or_array
            .checked_shr(base)
            .unwrap_or(0)
            .max(1)
    } else {
        description.depth_or_array
    };
    ResourceDescription {
        alignment: 0,
        width: description.width.checked_shr(base).unwrap_or(0).max(1),
        height: description.height.checked_shr(base).unwrap_or(0).max(1),
        depth_or_array,
        mips: u16::try_from(levels.saturating_sub(base).max(1)).unwrap_or(1),
        format: copies::host_format(description.format, description.flags, |_| false),
        ..*description
    }
}

/// A change's texture on the card: its shape, the host texture made the
/// first time a drain or a slot needs it, or ahead of them, its bytes once
/// made, and the submission whose drain first sent its copies.
#[derive(Debug)]
pub struct Levels {
    /// Its shape.
    shape: Arc<Shape>,
    /// The host texture once asked for; none inside when the host had no
    /// memory for it.
    texture: OnceLock<Option<Arc<PcTexture>>>,
    /// Held while its host texture is made, so two makers never make one
    /// each.
    making: Mutex<()>,
    /// Its bytes on the card once made; 0 before.
    bytes: AtomicU64,
    /// The submission whose drain first sent its copies; 0 before.
    sent: AtomicU64,
}

impl Levels {
    /// The texture of a change of `shape`, not made yet.
    pub fn new(shape: Arc<Shape>) -> Arc<Self> {
        Arc::new(Self {
            shape,
            texture: OnceLock::new(),
            making: Mutex::new(()),
            bytes: AtomicU64::new(0),
            sent: AtomicU64::new(0),
        })
    }

    /// Its shape.
    pub fn shape(&self) -> &Arc<Shape> {
        &self.shape
    }

    /// The host texture, made now on `host` if nothing made it before;
    /// none when the host had no memory for it, at this or any later ask.
    pub fn texture(&self, host: &Host) -> Option<&Arc<PcTexture>> {
        if let Some(made) = self.texture.get() {
            return made.as_ref();
        }
        let _making = self.making.lock().unwrap_or_else(PoisonError::into_inner);
        self.texture.get_or_init(|| self.make(host)).as_ref()
    }

    /// The host texture, made now on `host` if nothing made it before, as
    /// [`Levels::texture`] makes it, but a host with no memory for it now
    /// leaves it to be asked again rather than refused for good, as one
    /// made ahead of its need may find the card full a moment before the
    /// drain finds room.
    pub fn try_texture(&self, host: &Host) -> Option<&Arc<PcTexture>> {
        if let Some(made) = self.texture.get() {
            return made.as_ref();
        }
        let _making = self.making.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(made) = self.texture.get() {
            return made.as_ref();
        }
        let made = self.make(host)?;
        self.texture.get_or_init(|| Some(made)).as_ref()
    }

    /// Makes its host texture on `host`, its bytes noted; none when the
    /// host has no memory for it.
    fn make(&self, host: &Host) -> Option<Arc<PcTexture>> {
        let made = copies::card_levels(host, &self.shape.host, self.shape.base)?;
        self.bytes.store(made.bytes().max(1), Ordering::Release);
        Some(made)
    }

    /// The host texture if it was made.
    pub fn made(&self) -> Option<&Arc<PcTexture>> {
        self.texture.get()?.as_ref()
    }

    /// Whether the host had no memory for it.
    pub fn unmade(&self) -> bool {
        matches!(self.texture.get(), Some(None))
    }

    /// Its bytes on the card once made.
    pub fn bytes(&self) -> Option<u64> {
        let bytes = self.bytes.load(Ordering::Acquire);
        (bytes != 0).then_some(bytes)
    }

    /// The submission whose drain first sent its copies; 0 before.
    pub fn sent(&self) -> u64 {
        self.sent.load(Ordering::Acquire)
    }

    /// Notes its copies sent ahead of submission `number`'s lists; the first
    /// such number stays.
    pub fn note_sent(&self, number: u64) {
        let _ = self
            .sent
            .compare_exchange(0, number.max(1), Ordering::AcqRel, Ordering::Acquire);
    }

    /// Notes it made with `bytes` on the card, as a texture made by the host
    /// would be, for what keeps textures by their bytes.
    #[cfg(test)]
    pub(super) fn note_bytes(&self, bytes: u64) {
        self.bytes.store(bytes.max(1), Ordering::Release);
    }

    /// Notes that the host had no memory for it, as a host refusing it
    /// would.
    #[cfg(test)]
    pub(super) fn note_unmade(&self) {
        let _ = self.texture.set(None);
    }
}

/// Upload memory detiled pieces wait in for their copy: a host upload
/// buffer, or plain memory standing for one where there is no host.
#[derive(Debug)]
pub struct Staging {
    /// The upload buffer; none for plain memory.
    buffer: Option<Buffer>,
    /// Plain memory, empty for an upload buffer.
    plain: Vec<u8>,
}

impl Staging {
    /// An upload buffer of at least `size` bytes from the host's pool; none
    /// without a host, or when the host has no upload memory now.
    pub fn upload(size: u64) -> Option<Self> {
        let host = crate::host::made()?;
        let buffer = factory::upload(host, size)?;
        (buffer.cpu != 0).then_some(Self {
            buffer: Some(buffer),
            plain: Vec::new(),
        })
    }

    /// Plain memory of `size` bytes, zeroed.
    pub fn plain(size: u64) -> Option<Self> {
        Some(Self {
            buffer: None,
            plain: vec![0; usize::try_from(size).ok()?],
        })
    }

    /// The upload buffer; none for plain memory.
    pub fn buffer(&self) -> Option<&Buffer> {
        self.buffer.as_ref()
    }

    /// The upload buffer, given up; none for plain memory.
    pub fn into_buffer(mut self) -> Option<Buffer> {
        self.buffer.take()
    }

    /// Its bytes.
    pub fn bytes(&self) -> &[u8] {
        match &self.buffer {
            Some(buffer) => {
                let size = usize::try_from(buffer.size).unwrap_or(0);
                let start = std::ptr::with_exposed_provenance::<u8>(buffer.cpu);
                unsafe { std::slice::from_raw_parts(start, size) }
            }
            None => &self.plain,
        }
    }

    /// Its bytes, to write.
    fn bytes_mut(&mut self) -> &mut [u8] {
        match &self.buffer {
            Some(buffer) => {
                let size = usize::try_from(buffer.size).unwrap_or(0);
                let start = std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu);
                unsafe { std::slice::from_raw_parts_mut(start, size) }
            }
            None => &mut self.plain,
        }
    }
}

impl Drop for Staging {
    /// An upload buffer goes back to the host's pool.
    fn drop(&mut self) {
        if let Some(buffer) = self.buffer.take() {
            factory::give_back(buffer);
        }
    }
}

/// A plain image of a level: tight rows, of blocks for a block-compressed
/// format, slices one after the other.
#[derive(Debug, Clone)]
pub struct Image {
    /// The bytes.
    pub bytes: Arc<[u8]>,
    /// The level's width in texels.
    pub width: u32,
    /// The level's height in texels.
    pub height: u32,
    /// Its slices.
    pub depth: u32,
    /// The bytes of a row.
    pub row_bytes: u32,
    /// The rows of a slice.
    pub rows: u32,
}

/// Where `layout` puts level `level` of slice `slice` in a range's image:
/// its first byte, and the byte past its last; the tail block for a level
/// in the mip tail.
pub(super) fn place(layout: &Layout, level: u32, slice: u32) -> Option<(u64, u64)> {
    let mip = layout.mips.get(usize::try_from(level).ok()?)?;
    let start = u64::from(slice) * layout.slice_size + mip.offset;
    let extent = if mip.tail.is_some() {
        1_u64 << layout.block_log2
    } else {
        u64::from(mip.pitch) * u64::from(mip.rows) * u64::from(layout.element_bytes())
    };
    Some((start, start + extent))
}

/// `layout` as the one slice of a buffer holding a range's image from
/// `offset`, `len` bytes: the levels `taken` of slice `slice` at their
/// places counted from the buffer's start, the others at 0, never
/// detiled from it.
fn relocated(
    layout: &Layout,
    slice: u32,
    (offset, len): (u64, u64),
    taken: &BTreeSet<u32>,
) -> Layout {
    let mut moved = layout.clone();
    moved.slices = 1;
    moved.slice_size = len;
    moved.size = len;
    for (level, mip) in (0_u32..).zip(moved.mips.iter_mut()) {
        mip.offset = taken
            .contains(&level)
            .then(|| place(layout, level, slice))
            .flatten()
            .map_or(0, |(start, _)| start.saturating_sub(offset));
    }
    moved
}

/// One transient buffer's bytes to detile.
#[derive(Debug, Clone, Copy)]
pub(super) struct Read<'a> {
    /// The title levels the change brings, `[from, to)`.
    pub(super) new: (u32, u32),
    /// Where the bytes lie in the range's image.
    pub(super) offset: u64,
    /// The bytes.
    pub(super) bytes: &'a [u8],
    /// The layout the bytes are in, and the title level its level 0 is,
    /// where that is not the shape's.
    pub(super) image: Option<(&'a Layout, u32)>,
    /// Whether level 0 is kept as a plain image.
    pub(super) cpu: bool,
    /// Whether each piece detiled is hashed, for the store's check.
    pub(super) check: bool,
}

/// What detiling a buffer made.
#[derive(Debug, Default)]
pub(super) struct Detiled {
    /// The upload memory and, per host subresource, its footprint in it.
    pub(super) upload: Option<(Staging, Vec<(u32, Placed)>)>,
    /// The pieces detiled, by title level and slice.
    pub(super) done: Vec<(u32, u32)>,
    /// A piece the change brings lay partly in the buffer, none lay whole
    /// in it, or the layout's slices are not the title's.
    pub(super) misplaced: bool,
    /// Pieces the layout could not detile.
    pub(super) failed: u64,
    /// The bytes detiled.
    pub(super) bytes: u64,
    /// Level 0's slices as plain images, by slice.
    pub(super) cpu: Vec<(u32, Vec<u8>)>,
    /// With the check, each piece's hash, by title level and slice.
    pub(super) hashes: Vec<((u32, u32), u64)>,
}

/// What came of detiling a buffer.
#[derive(Debug)]
pub(super) enum Detile {
    /// What it made.
    Done(Detiled),
    /// The host had no upload memory: the buffer waits to be detiled again.
    NoMemory,
}

/// One piece to detile: its title level and slice, its host subresource,
/// its footprint in the upload memory and its rows.
#[derive(Debug, Clone, Copy)]
struct Part {
    /// Its title level.
    level: u32,
    /// Its slice.
    slice: u32,
    /// Its host subresource.
    index: u32,
    /// Its footprint in the upload memory.
    placed: Placed,
    /// Its rows of blocks.
    rows: u32,
    /// The bytes of each of its rows.
    row_size: u64,
}

/// The bytes a footprint of `rows` rows takes in upload memory.
fn footprint_bytes(placed: &Placed, rows: u32) -> u64 {
    u64::from(placed.pitch) * u64::from(rows) * u64::from(placed.depth.max(1))
}

/// The pieces of the levels `read` brings that lie whole in its bytes, laid
/// out as `layout` whose level 0 is title level `shift`, and whether any
/// is misplaced: a buffer holding the whole image holds every piece;
/// a part of it, cut by the levels' places, only where the layout's slices
/// are the title's (not a volume, thick or multisampled).
pub(super) fn pieces(layout: &Layout, shift: u32, read: &Read<'_>) -> (Vec<(u32, u32)>, bool) {
    let volume = matches!(layout.desc.dimension, Dimension::D3);
    let len = u64::try_from(read.bytes.len()).unwrap_or(u64::MAX);
    let end = read.offset.saturating_add(len);
    let whole = read.offset == 0 && len >= layout.size;
    if !whole && (layout.thick || volume || layout.desc.samples != 1) {
        return (Vec::new(), true);
    }
    let slices = if volume { 1 } else { layout.slices };
    let mut found = Vec::new();
    let mut misplaced = false;
    for level in read.new.0.max(shift)..read.new.1.min(layout.desc.mips + shift) {
        for slice in 0..slices {
            if whole {
                found.push((level, slice));
                continue;
            }
            match place(layout, level - shift, slice) {
                Some((start, stop)) if start >= read.offset && stop <= end => {
                    found.push((level, slice));
                }
                Some((start, stop)) if start < end && stop > read.offset => misplaced = true,
                _ => {}
            }
        }
    }
    let none = found.is_empty();
    (found, misplaced || none)
}

/// Detiles the pieces of the levels `read` brings that lie whole in its
/// bytes into upload memory from `staging`, at the host's footprints of
/// their subresources in the texture of `shape`, packed at 512 bytes; with
/// `read.cpu`, level 0 of each slice also into a plain image.
pub(super) fn detile(
    shape: &Shape,
    read: &Read<'_>,
    staging: &dyn Fn(u64) -> Option<Staging>,
) -> Detile {
    let (layout, shift) = read.image.unwrap_or((&shape.layout, 0));
    let (found, misplaced) = pieces(layout, shift, read);
    let mut detiled = Detiled {
        misplaced,
        ..Detiled::default()
    };
    let mut parts = Vec::with_capacity(found.len());
    let mut total = 0_u64;
    for (level, slice) in found {
        let Some((index, footprint)) = shape
            .subresource(level, slice)
            .and_then(|index| Some((index, shape.footprint(index)?)))
        else {
            detiled.misplaced = true;
            continue;
        };
        total = total.next_multiple_of(PLACEMENT);
        let placed = Placed {
            offset: total,
            ..footprint.placed
        };
        total += footprint_bytes(&placed, footprint.rows);
        parts.push(Part {
            level,
            slice,
            index,
            placed,
            rows: footprint.rows,
            row_size: footprint.row_size,
        });
    }
    if parts.is_empty() {
        return Detile::Done(detiled);
    }
    let Some(mut memory) = staging(total) else {
        return Detile::NoMemory;
    };
    let copies = fill(
        (layout, shift),
        read,
        &parts,
        memory.bytes_mut(),
        &mut detiled,
    );
    if !copies.is_empty() {
        detiled.upload = Some((memory, copies));
    }
    Detile::Done(detiled)
}

/// Detiles `parts` of `read`'s bytes, laid out as `layout` whose level 0 is
/// title level `shift`, into `data` at their footprints, slice by slice: a
/// buffer holding the whole image by the layout as it is, a part of it by
/// the layout relocated to the buffer. The pieces detiled go into `detiled`
/// with their bytes, and level 0's plain images with `read.cpu`; the host
/// subresources filled, with their footprints.
fn fill(
    (layout, shift): (&Layout, u32),
    read: &Read<'_>,
    parts: &[Part],
    data: &mut [u8],
    detiled: &mut Detiled,
) -> Vec<(u32, Placed)> {
    let len = u64::try_from(read.bytes.len()).unwrap_or(u64::MAX);
    let whole = read.offset == 0 && len >= layout.size;
    let slices: BTreeSet<u32> = parts.iter().map(|part| part.slice).collect();
    let mut copies = Vec::with_capacity(parts.len());
    for slice in slices {
        let these: Vec<&Part> = parts.iter().filter(|part| part.slice == slice).collect();
        let moved;
        let (source, at) = if whole {
            (layout, slice)
        } else {
            let taken = these.iter().map(|part| part.level - shift).collect();
            moved = relocated(layout, slice, (read.offset, len), &taken);
            (&moved, 0)
        };
        for part in &these {
            if detile_part(source, (read.bytes, at), part, shift, data) {
                if read.check {
                    detiled
                        .hashes
                        .push(((part.level, part.slice), piece_hash(data, part)));
                }
                detiled.done.push((part.level, part.slice));
                detiled.bytes += footprint_bytes(&part.placed, part.rows);
                copies.push((part.index, part.placed));
            } else {
                detiled.failed += 1;
            }
        }
        if read.cpu
            && these.iter().any(|part| part.level == 0)
            && let Some(image) = plain_level(source, at, read.bytes)
        {
            detiled.cpu.push((slice, image));
        }
    }
    copies
}

/// Detiles `part` from `bytes`, laid out as `layout` whose level 0 is title
/// level `shift`, at slice `at` of the layout, into `data` at its footprint:
/// whether it could.
fn detile_part(
    layout: &Layout,
    (bytes, at): (&[u8], u32),
    part: &Part,
    shift: u32,
    data: &mut [u8],
) -> bool {
    let (Ok(start), Ok(size), Ok(pitch)) = (
        usize::try_from(part.placed.offset),
        usize::try_from(footprint_bytes(&part.placed, part.rows)),
        usize::try_from(part.placed.pitch),
    ) else {
        return false;
    };
    let Some(linear) = data.get_mut(start..start.saturating_add(size)) else {
        return false;
    };
    let rows = usize::try_from(part.rows).unwrap_or(0);
    layout
        .detile(bytes, part.level - shift, at, linear, pitch, pitch * rows)
        .is_ok()
}

/// The hash of `part`'s rows as detiled into `data`: the bytes of each
/// row, not the padding its pitch leaves.
fn piece_hash(data: &[u8], part: &Part) -> u64 {
    let mut hasher = DefaultHasher::new();
    let (Ok(start), Ok(pitch), Ok(row)) = (
        usize::try_from(part.placed.offset),
        usize::try_from(part.placed.pitch),
        usize::try_from(part.row_size),
    ) else {
        return hasher.finish();
    };
    let rows = u64::from(part.rows) * u64::from(part.placed.depth.max(1));
    for index in 0..usize::try_from(rows).unwrap_or(0) {
        let at = start.saturating_add(index.saturating_mul(pitch));
        if let Some(bytes) = data.get(at..at.saturating_add(row)) {
            hasher.write(bytes);
        }
    }
    hasher.finish()
}

/// Level 0 of slice `slice` of `bytes`, laid out as `layout`, as a plain
/// image of tight rows; none when the layout cannot detile it.
fn plain_level(layout: &Layout, slice: u32, bytes: &[u8]) -> Option<Vec<u8>> {
    let mip = layout.mips.first()?;
    let row_bytes =
        usize::try_from(mip.width).ok()? * usize::try_from(layout.element_bytes()).ok()?;
    let mut image = vec![0; row_bytes * usize::try_from(mip.height).ok()?];
    let slice_bytes = image.len();
    layout
        .detile(bytes, 0, slice, &mut image, row_bytes, slice_bytes)
        .ok()?;
    Some(image)
}

/// The plain image of level 0 of the texture of `shape` once each of its
/// slices was detiled, from `slices`, by slice; none while one is missing.
pub(super) fn image_of(
    shape: &Shape,
    slices: &std::collections::BTreeMap<u32, Vec<u8>>,
) -> Option<Image> {
    let layout = &shape.layout;
    if u32::try_from(slices.len()).ok()? < layout.slices {
        return None;
    }
    let mip = layout.mips.first()?;
    let bytes: Vec<u8> = slices.values().flatten().copied().collect();
    Some(Image {
        bytes: bytes.into(),
        width: layout.desc.width,
        height: layout.desc.height,
        depth: layout.slices,
        row_bytes: mip.width * layout.element_bytes(),
        rows: mip.height,
    })
}
