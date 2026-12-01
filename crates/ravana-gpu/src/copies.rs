//! The copies that bring a texture's bytes from title memory into its PC
//! texture, a subresource at a time. A linear subresource that lies in one
//! open arena from an offset copies may start at is copied from the
//! arena's buffer with no work on the CPU: the GPU reads title memory when
//! the copy runs. Any other is detiled by the CPU into upload memory, a few
//! rows at a time through a small buffer of the worker's, each block's
//! elements in runs. A texture the CPU writes copies every mapped
//! subresource once its digest says it changed; any other is digested a
//! subresource at a time and copies those that changed since its last
//! upload. Of a texture not all of whose memory is mapped, only the levels
//! that are mapped and its own are copied, smallest first, up to the first
//! that is not ([`crate::partial`]); on the first upload of a texture into
//! memory another texture held before, the rest are copied from zeros. A
//! PC texture that holds the console's levels from a base on is copied
//! from those levels, its own level 0 from the base.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ravana_formats::{Layout, Plane, Texture, TextureDesc};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, D3D12_SUBRESOURCE_FOOTPRINT,
    ID3D12Resource,
};

use crate::pages::{Lie, Pages};
use crate::partial::{self, Read};
use crate::staging::{self, Piece};
use crate::texture::HostTexture;
use crate::transfer::{self, Copy, Work};

/// Bytes of the buffer of zeros copies clear levels from.
const ZEROS: u64 = 4 << 20;

/// Bytes of rows a worker gathers before writing them to upload memory,
/// which takes large writes best.
const BOUNCE: usize = 64 << 10;

/// The PC texture's subresources as copies lay them out.
#[derive(Debug)]
pub(crate) struct Footprints {
    /// Each subresource's, by index.
    each: Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
    /// Rows of each.
    rows: Vec<u32>,
    /// Mip levels.
    mips: u32,
    /// Array slices; 1 for a volume.
    layers: u32,
}

/// What a PC texture keeps for its uploads.
#[derive(Debug, Default)]
pub(crate) struct Kept {
    /// The console layout of a texture the CPU writes, which is read every
    /// frame, worked out the first time.
    layout: OnceLock<Option<Texture>>,
    /// The PC footprints, asked for the first time.
    footprints: OnceLock<Option<Footprints>>,
    /// Digests of the bytes last uploaded to each subresource, for
    /// textures not written by the CPU, and whether it was uploaded.
    digests: Mutex<(Vec<Option<u64>>, bool)>,
    /// Whether a batch of its copies was lost, so its next upload copies
    /// everything again.
    lost: AtomicBool,
    /// The game resource behind it and where its memory starts, once its
    /// first upload is queued.
    noted: OnceLock<(usize, u64)>,
}

impl Kept {
    /// The console layout of `desc`, of a texture the CPU writes, worked
    /// out the first time.
    pub(crate) fn layout(&self, desc: &TextureDesc) -> Option<&Texture> {
        self.layout
            .get_or_init(|| Texture::new(desc, crate::pipes()).ok())
            .as_ref()
    }

    /// The footprints of PC texture `resource`, asked for the first time.
    fn footprints(&self, resource: &ID3D12Resource) -> Option<&Footprints> {
        self.footprints
            .get_or_init(|| footprints(resource))
            .as_ref()
    }

    /// Notes that a batch of its copies was lost.
    pub(crate) fn lose(&self) {
        self.lost.store(true, Ordering::Release);
    }

    /// Whether a batch of its copies was lost since its last upload.
    pub(crate) fn lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    /// Whether it has been uploaded once.
    pub(crate) fn uploaded(&self) -> bool {
        self.digests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
    }

    /// Notes the game resource `key` behind it and where its memory
    /// `start`s, the first time.
    pub(crate) fn note(&self, key: usize, start: u64) {
        let mut first = false;
        self.noted.get_or_init(|| {
            first = true;
            (key, start)
        });
        if first {
            partial::begins(start);
        }
    }
}

impl Drop for Kept {
    /// Forgets where the texture's memory starts.
    fn drop(&mut self) {
        if let Some(&(key, start)) = self.noted.get() {
            partial::forget(key, start);
        }
    }
}

/// The footprints of PC texture `resource`; `None` for a multisampled one,
/// which uploads never fill.
fn footprints(resource: &ID3D12Resource) -> Option<Footprints> {
    let device = crate::host::host()?.device();
    let desc = unsafe { resource.GetDesc() };
    if desc.SampleDesc.Count > 1 {
        return None;
    }
    let volume = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D;
    let mips = u32::from(desc.MipLevels).max(1);
    let layers = if volume {
        1
    } else {
        u32::from(desc.DepthOrArraySize).max(1)
    };
    let count = usize::try_from(mips * layers).ok()?;
    let mut each = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); count];
    let mut rows = vec![0_u32; count];
    unsafe {
        device.GetCopyableFootprints(
            &raw const desc,
            0,
            mips * layers,
            0,
            Some(each.as_mut_ptr()),
            Some(rows.as_mut_ptr()),
            None,
            None,
        );
    }
    Some(Footprints {
        each,
        rows,
        mips,
        layers,
    })
}

/// What a worker keeps from job to job: where the texture lies and room
/// to digest and detile it.
#[derive(Debug, Default)]
pub(crate) struct Room {
    /// Where the texture being uploaded lies.
    pages: Pages,
    /// Rows on their way to upload memory.
    bounce: Vec<u8>,
    /// Bytes on their way to a digest.
    chunk: Vec<u8>,
}

impl Room {
    /// Finds where the `bytes` from `start` lie.
    pub(crate) fn read(&mut self, start: u64, bytes: u64) {
        self.pages.read(start, bytes);
    }

    /// The digest of the bytes of `[start, end)`, zeros where nothing
    /// shows.
    pub(crate) fn digest(&mut self, start: u64, end: u64) -> u64 {
        self.pages.digest(start, end, &mut self.chunk)
    }

    /// The digest of a sample of `[start, end)` ([`Pages::sample`]).
    pub(crate) fn sample(&self, start: u64, end: u64) -> u64 {
        self.pages.sample(start, end)
    }
}

/// How much of a texture's memory a read found mapped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Mapped {
    /// All of it.
    #[default]
    All,
    /// Some, its first bytes among them.
    Part,
    /// Not even its first bytes.
    Nothing,
}

/// What a texture's upload came to.
#[derive(Debug, Default)]
pub(crate) struct Sent {
    /// The copies left to run.
    pub(crate) work: Work,
    /// Bytes copied in all, those already handed over included.
    pub(crate) bytes: u64,
    /// How much of the texture's memory is mapped.
    pub(crate) mapped: Mapped,
    /// Whether some of its copies went to the copy queue before the rest,
    /// to make room in upload memory.
    pub(crate) handed: bool,
    /// Whether a mapped subresource could not be copied.
    pub(crate) failed: bool,
}

/// How a texture's subresources are uploaded.
#[derive(Debug, Clone, Copy)]
struct How {
    /// Every mapped subresource, its digest already taken; else only those
    /// whose digest changed.
    whole: bool,
    /// Its first upload, or one after a batch of its copies was lost.
    first: bool,
    /// Whether subresources not mapped are cleared from zeros.
    zero: bool,
}

/// One texture's upload in progress.
struct Upload<'a> {
    /// The worker's room.
    room: &'a mut Room,
    /// The PC texture.
    texture: &'a Arc<HostTexture>,
    /// The console plane.
    layout: &'a Layout,
    /// Its footprints.
    footprints: &'a Footprints,
    /// The plane's first byte in title memory.
    start: u64,
    /// The first console level the PC texture holds.
    held_from: u32,
    /// The copies gathered.
    work: Work,
    /// Bytes copied, those handed over included.
    bytes: u64,
    /// Whether some copies went to the copy queue before the rest.
    handed: bool,
    /// Whether a mapped subresource could not be copied.
    failed: bool,
}

/// Copies `texture`'s console `plane` from `start` in title memory, where
/// [`Room::read`] found it lies: every mapped subresource when `whole`,
/// else those whose bytes changed since its last upload. What a short
/// texture of game resource `key` read is noted.
pub(crate) fn send(
    room: &mut Room,
    texture: &Arc<HostTexture>,
    plane: &Plane,
    start: u64,
    whole: bool,
    key: Option<usize>,
) -> Sent {
    let Some(footprints) = texture.uploads().footprints(texture.resource()) else {
        return Sent::default();
    };
    let layout = &plane.layout;
    let base = texture.base();
    let nominal = start + layout.bytes_from(base);
    let all = room.pages.mapped(start, nominal);
    let end = if all {
        nominal
    } else {
        partial::end(start, nominal)
    };
    let head = room
        .pages
        .mapped(start, start + partial::HEAD.min(layout.size));
    let lost = texture.uploads().lost.swap(false, Ordering::AcqRel);
    let (mut digests, uploaded) = {
        let kept = texture
            .uploads()
            .digests
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (kept.0.clone(), kept.1)
    };
    let first = !uploaded || lost;
    if first {
        digests.clear();
    }
    digests.resize(footprints.each.len(), None);
    let zero = first && texture.placed();
    let mut upload = Upload {
        room,
        texture,
        layout,
        footprints,
        start,
        held_from: base,
        work: Work::default(),
        bytes: 0,
        handed: false,
        failed: false,
    };
    let how = How { whole, first, zero };
    let fresh = if layout.span(0, 0).is_some() {
        upload.subresources(end, how, &mut digests)
    } else {
        upload.volume(all, how, &mut digests)
    };
    {
        let mut kept = texture
            .uploads()
            .digests
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *kept = (digests, true);
    }
    if let Some(key) = key {
        let read = if all {
            Read::Whole
        } else {
            Read::Short { head, new: fresh }
        };
        partial::read(key, start, end, read);
    }
    Sent {
        bytes: upload.bytes,
        work: upload.work,
        mapped: match (all, head) {
            (true, _) => Mapped::All,
            (false, true) => Mapped::Part,
            (false, false) => Mapped::Nothing,
        },
        handed: upload.handed,
        failed: upload.failed,
    }
}

impl Upload<'_> {
    /// Copies each slice's levels in the order they lie, smallest first,
    /// while they are mapped and end by `end`; whether any was copied.
    fn subresources(&mut self, end: u64, how: How, digests: &mut [Option<u64>]) -> bool {
        let How { whole, first, zero } = how;
        let mips = self
            .footprints
            .mips
            .min(self.layout.desc.mips.saturating_sub(self.held_from));
        let layers = self.footprints.layers.min(self.layout.slices);
        let mut fresh = false;
        for slice in 0..layers {
            let mut mapped = true;
            for mip in (0..mips).rev() {
                let index = mip + slice * self.footprints.mips;
                let level = mip + self.held_from;
                let Some(span) = self.layout.span(level, slice) else {
                    continue;
                };
                let (from, to) = (self.start + span.start, self.start + span.end);
                mapped = mapped && to <= end && self.room.pages.mapped(from, to);
                if !mapped {
                    if zero {
                        self.zero(index);
                    }
                    continue;
                }
                let digest = (!whole).then(|| self.room.digest(from, to));
                let slot = digests.get_mut(index as usize);
                if digest.is_some() && !first && slot.as_deref() == Some(&digest) {
                    continue;
                }
                let copied = self.copy(index, level, slice);
                if let Some(slot) = slot {
                    *slot = digest.filter(|_| copied);
                }
                fresh |= copied;
                self.failed |= !copied;
            }
        }
        fresh
    }

    /// Copies a volume whole when all of it is mapped and, unless
    /// `whole`, its bytes changed; whether all of it was copied.
    fn volume(&mut self, all: bool, how: How, digests: &mut [Option<u64>]) -> bool {
        let How { whole, first, zero } = how;
        let mips = self
            .footprints
            .mips
            .min(self.layout.desc.mips.saturating_sub(self.held_from));
        if !all {
            if zero {
                for index in 0..mips {
                    self.zero(index);
                }
            }
            return false;
        }
        let digest = (!whole).then(|| self.room.digest(self.start, self.start + self.layout.size));
        if digest.is_some() && !first && digests.first() == Some(&digest) {
            return false;
        }
        let mut copied = true;
        for mip in 0..mips {
            copied &= self.copy(mip, mip + self.held_from, 0);
        }
        if let Some(slot) = digests.first_mut() {
            *slot = digest.filter(|_| copied);
        }
        self.failed |= !copied;
        copied
    }

    /// Copies subresource `index` from console level `mip` of array slice
    /// `slice`, every depth slice of a volume's; whether all of it was.
    fn copy(&mut self, index: u32, mip: u32, slice: u32) -> bool {
        let Some(level) = self.layout.mips.get(mip as usize).copied() else {
            return false;
        };
        let Some(&footprint) = self.footprints.each.get(index as usize) else {
            return false;
        };
        let volume = matches!(
            self.layout.desc.dimension,
            ravana_formats::swizzle::Dimension::D3
        );
        let depths = if volume {
            level.depth.min(footprint.Footprint.Depth)
        } else {
            1
        };
        let mut copied = true;
        for depth in 0..depths {
            let (z, at_z) = if volume { (depth, depth) } else { (slice, 0) };
            copied &= if self.layout.block_log2 == 0 {
                self.linear(index, mip, z, at_z, footprint)
            } else {
                self.detiled(index, mip, z, at_z, footprint)
            };
        }
        copied
    }

    /// Copies the rows of level `mip` at depth or slice `z` of a linear
    /// plane into depth `at_z` of subresource `index`: from the arena when
    /// they lie in one open arena at an offset copies start from, else
    /// through upload memory at the console's own pitch, a band at a time.
    fn linear(
        &mut self,
        index: u32,
        mip: u32,
        z: u32,
        at_z: u32,
        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    ) -> bool {
        let Some(level) = self.layout.mips.get(mip as usize).copied() else {
            return false;
        };
        let pitch = u64::from(level.pitch) * u64::from(self.layout.element_bytes());
        let rows = self.rows(index, level.height);
        let va = self.start + u64::from(z) * self.layout.slice_size + level.offset;
        let bytes = pitch * u64::from(rows);
        let Ok(row_pitch) = u32::try_from(pitch) else {
            return false;
        };
        if let Some(copy) = self.arena_copy(index, va, bytes, row_pitch, at_z, footprint) {
            self.work.copies.push(copy);
            self.work.arena_bytes += bytes;
            self.bytes += bytes;
            return true;
        }
        let band = u32::try_from((staging::BLOCK / pitch.max(1)).max(1)).unwrap_or(u32::MAX);
        let mut first = 0;
        while first < rows {
            let count = band.min(rows - first);
            let length = pitch * u64::from(count);
            let Some(piece) = self.stage(length) else {
                return false;
            };
            let Ok(size) = usize::try_from(length) else {
                return false;
            };
            let from = va + pitch * u64::from(first);
            if !unsafe { self.room.pages.copy(from, piece.cpu(), size) } {
                return false;
            }
            self.staged(index, first, count, row_pitch, at_z, footprint, piece);
            first += count;
        }
        true
    }

    /// The copy of the `bytes` from `va`, rows `row_pitch` apart, straight
    /// from the arena they lie in, when they lie in one open arena at an
    /// offset copies may start from.
    fn arena_copy(
        &self,
        index: u32,
        va: u64,
        bytes: u64,
        row_pitch: u32,
        at_z: u32,
        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    ) -> Option<Copy> {
        let run = self.room.pages.run(va)?;
        let Lie::Arena { arena, offset } = run.lie else {
            return None;
        };
        if run.end() < va + bytes {
            return None;
        }
        let at = offset + (va - run.start);
        if !at.is_multiple_of(staging::ALIGNMENT) {
            return None;
        }
        if arena.on_card() {
            return None;
        }
        let placed = arena.placed()?;
        Some(Copy {
            texture: self.texture.resource().clone(),
            subresource: index,
            at: [0, 0, at_z],
            source: placed.buffer().clone(),
            footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: at,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Depth: 1,
                    RowPitch: row_pitch,
                    ..footprint.Footprint
                },
            },
            arena: Some(arena.id()),
        })
    }

    /// Detiles the rows of level `mip` at depth or slice `z` of a tiled
    /// plane into upload memory laid out as the PC copies `index`, a band
    /// at a time, for depth `at_z`.
    fn detiled(
        &mut self,
        index: u32,
        mip: u32,
        z: u32,
        at_z: u32,
        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    ) -> bool {
        let Some(level) = self.layout.mips.get(mip as usize).copied() else {
            return false;
        };
        let row_pitch = footprint.Footprint.RowPitch;
        let pitch = u64::from(row_pitch);
        let rows = self.rows(index, level.height);
        let band = u32::try_from((staging::BLOCK / pitch.max(1)).max(1)).unwrap_or(u32::MAX);
        let base = self.base(mip, z);
        let mut first = 0;
        while first < rows {
            let count = band.min(rows - first);
            let Some(piece) = self.stage(pitch * u64::from(count)) else {
                return false;
            };
            if !self.detile_band(mip, z, first..first + count, row_pitch, &piece, base) {
                return false;
            }
            self.staged(index, first, count, row_pitch, at_z, footprint, piece);
            first += count;
        }
        true
    }

    /// Where the CPU reads the plane's first byte when the subresource
    /// `mip`, `z` lies in one run of memory, so its elements need no
    /// look-up of their pages.
    fn base(&self, mip: u32, z: u32) -> Option<*const u8> {
        let (from, to) = self
            .layout
            .span(mip, z)
            .map_or((self.start, self.start + self.layout.size), |span| {
                (self.start + span.start, self.start + span.end)
            });
        let run = self.room.pages.run(from)?;
        if run.end() < to {
            return None;
        }
        let at = match run.lie {
            Lie::Arena { arena, offset } => arena.at(offset, run.bytes)?,
            Lie::Address => {
                std::ptr::with_exposed_provenance::<u8>(usize::try_from(run.start).ok()?)
            }
            Lie::Missing => return None,
        };
        let back = usize::try_from(run.start - self.start).ok()?;
        Some(at.wrapping_sub(back))
    }

    /// Detiles `rows` of level `mip` at `z` into `piece`, `row_pitch`
    /// bytes apart, through the worker's bounce buffer; reads through
    /// `base`, the plane's first byte, when given, else page by page.
    /// False where an element's memory shows nowhere.
    fn detile_band(
        &mut self,
        mip: u32,
        z: u32,
        rows: std::ops::Range<u32>,
        row_pitch: u32,
        piece: &Piece,
        base: Option<*const u8>,
    ) -> bool {
        let pitch = row_pitch as usize;
        let element = self.layout.element_bytes() as usize;
        let per = (BOUNCE / pitch.max(1)).max(1);
        if self.room.bounce.len() < per * pitch {
            self.room.bounce.resize(per * pitch, 0);
        }
        let (layout, start, pages) = (self.layout, self.start, &self.room.pages);
        let bounce = &mut self.room.bounce;
        let mut whole = true;
        let mut written = 0_usize;
        let mut y = rows.start;
        while y < rows.end {
            let count = (rows.end - y).min(u32::try_from(per).unwrap_or(u32::MAX));
            for row in 0..count {
                let out = bounce.as_mut_ptr().wrapping_add(row as usize * pitch);
                let ran = layout.row_runs(mip, y + row, z, |x, offset, length| {
                    let to = out.wrapping_add(x as usize * element);
                    let bytes = length as usize * element;
                    match (base, usize::try_from(offset)) {
                        (Some(base), Ok(offset)) => unsafe {
                            std::ptr::copy_nonoverlapping(base.wrapping_add(offset), to, bytes);
                        },
                        _ => whole &= unsafe { pages.copy(start + offset, to, bytes) },
                    }
                });
                whole &= ran.is_ok();
            }
            let length = count as usize * pitch;
            unsafe {
                std::ptr::copy_nonoverlapping(
                    bounce.as_ptr(),
                    piece.cpu().wrapping_add(written),
                    length,
                );
            }
            written += length;
            y += count;
        }
        whole
    }

    /// Rows to copy of subresource `index` whose console level has
    /// `height` rows.
    fn rows(&self, index: u32, height: u32) -> u32 {
        self.footprints
            .rows
            .get(index as usize)
            .map_or(0, |&rows| rows.min(height))
    }

    /// Adds the copy of rows `first..first + count` of subresource `index`,
    /// `row_pitch` apart in `piece`, at depth `at_z`.
    #[expect(clippy::too_many_arguments, reason = "a band and where it goes")]
    fn staged(
        &mut self,
        index: u32,
        first: u32,
        count: u32,
        row_pitch: u32,
        at_z: u32,
        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
        piece: Piece,
    ) {
        let block = self.layout.desc.block;
        let height = (count * block).min(footprint.Footprint.Height.saturating_sub(first * block));
        let bytes = u64::from(row_pitch) * u64::from(count);
        self.work.copies.push(Copy {
            texture: self.texture.resource().clone(),
            subresource: index,
            at: [0, first * block, at_z],
            source: piece.buffer.clone(),
            footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: piece.offset,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Height: height,
                    Depth: 1,
                    RowPitch: row_pitch,
                    ..footprint.Footprint
                },
            },
            arena: None,
        });
        self.work.pieces.push(piece);
        self.work.staged_bytes += bytes;
        self.bytes += bytes;
    }

    /// Clears subresource `index` from the buffer of zeros, a band of rows
    /// at a time.
    fn zero(&mut self, index: u32) {
        let (Some(zeros), Some(&footprint), Some(&rows)) = (
            zeros(),
            self.footprints.each.get(index as usize),
            self.footprints.rows.get(index as usize),
        ) else {
            return;
        };
        let row_pitch = footprint.Footprint.RowPitch;
        let block = self.layout.desc.block;
        let band = u32::try_from((ZEROS / u64::from(row_pitch.max(1))).max(1)).unwrap_or(u32::MAX);
        for z in 0..footprint.Footprint.Depth.max(1) {
            let mut first = 0;
            while first < rows {
                let count = band.min(rows - first);
                let height =
                    (count * block).min(footprint.Footprint.Height.saturating_sub(first * block));
                self.work.copies.push(Copy {
                    texture: self.texture.resource().clone(),
                    subresource: index,
                    at: [0, first * block, z],
                    source: zeros.clone(),
                    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Height: height,
                            Depth: 1,
                            RowPitch: row_pitch,
                            ..footprint.Footprint
                        },
                    },
                    arena: None,
                });
                self.work.zero_bytes += u64::from(row_pitch) * u64::from(count);
                first += count;
            }
        }
    }

    /// A piece of upload memory of `bytes`: when every block is in use,
    /// the copies gathered so far go to the copy queue and the worker
    /// waits for a batch to pass, for as long as it takes. `None` without
    /// a copy queue or any upload memory.
    fn stage(&mut self, bytes: u64) -> Option<Piece> {
        loop {
            if let Some(piece) = staging::take(bytes) {
                return Some(piece);
            }
            if bytes > staging::BLOCK || transfer::lost() || staging::held().0 == 0 {
                return None;
            }
            if !self.work.copies.is_empty() {
                transfer::add(std::mem::take(&mut self.work), self.texture, None);
                self.handed = true;
            }
            if !transfer::room() {
                return None;
            }
        }
    }
}

/// A buffer of zeros in video memory, made the first time.
fn zeros() -> Option<&'static ID3D12Resource> {
    static ZERO: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
    ZERO.get_or_init(|| {
        let device = crate::host::host()?.device();
        let properties = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = crate::arena::buffer_desc(ZEROS, D3D12_RESOURCE_FLAG_NONE);
        let mut resource: Option<ID3D12Resource> = None;
        let made = unsafe {
            device.CreateCommittedResource(
                &raw const properties,
                D3D12_HEAP_FLAG_NONE,
                &raw const desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &raw mut resource,
            )
        };
        if let Err(error) = made {
            tracing::warn!(target: "d3d12", %error, "no buffer of zeros to clear textures from");
        }
        resource
    })
    .as_ref()
}
