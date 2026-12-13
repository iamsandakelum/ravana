//! The buffers a draw reads by address, spec 06 3.7 steps 4 and 5 and
//! 3.6.4: vertex buffers in the slots the pipeline's inputs read, the index
//! buffer, and root views. Each is found in the PC copy of title memory
//! covering it, brought up to date, and bound at the copy's card address,
//! no longer than the copy holds: a vertex buffer the title left empty, or
//! no copy covers, binds as an empty view; an index buffer no copy covers
//! drops the draw. A root view has no size of its own, so a root constant
//! buffer view may read 64 KiB from where it binds: it binds in its copy
//! only where the copy puts it on 256 bytes, as the PC wants constant
//! buffers, and the copy's buffer holds all 64 KiB; otherwise it reads a
//! copy on 256 bytes filled into the list's scratch at submission, the
//! title's own 64 KiB where no copy holds it. A fill is taken from title
//! memory as the list is submitted, so it does not show what shaders of
//! the same submission wrote to those bytes, as the copy would.

use windows::Win32::Graphics::Direct3D12::{D3D12_INDEX_BUFFER_VIEW, D3D12_VERTEX_BUFFER_VIEW};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use crate::list::state::{VERTEX_SLOTS, View};

/// The most bytes a root constant buffer view reads.
pub const ROOT_CBV_BYTES: u64 = 64 << 10;

/// What the card address of a constant buffer view is a multiple of.
pub const CONSTANT_ALIGNMENT: u64 = 256;

/// Where a copy holds a title address, nothing brought up to date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Held {
    /// The card address of the title address in the copy.
    pub gpu: u64,
    /// The bytes from the title address to the copy's end.
    pub rest: u64,
    /// The bytes of the buffer shaders bind from the card address to its
    /// end: no fewer than the rest.
    pub room: u64,
}

/// PC copies of title memory, as draws find them.
pub trait Copies {
    /// The card address of title `address` in the copy holding it, brought
    /// up to date over `length` bytes, or to its end for 0 bytes, with the
    /// bytes from `address` to the copy's end; none when no copy holds it.
    fn find(&mut self, address: u64, length: u64) -> Option<(u64, u64)>;

    /// Where the copy holding title `address` holds it; none when no copy
    /// holds it.
    fn locate(&mut self, address: u64) -> Option<Held>;

    /// The card address of a copy on 256 bytes of `length` bytes of title
    /// memory at `address`, filled at submission, with at least 64 KiB of
    /// memory after its start whatever `length` is; none when there is no
    /// room for it.
    fn fill(&mut self, address: u64, length: u64) -> Option<u64>;
}

/// The title address in a vertex or index buffer view's words.
const fn address(view: &View) -> u64 {
    (view[1] as u64) << 32 | view[0] as u64
}

/// The views of the vertex buffers `views` that the slots of `slots`, a
/// bit each, read, from slot 0 to the highest read: each found in its copy
/// and cut to what the copy holds, an empty view where the title gave no
/// address or size or no copy covers it.
pub fn vertex_views(
    views: &[View; VERTEX_SLOTS],
    slots: u32,
    copies: &mut dyn Copies,
) -> Vec<D3D12_VERTEX_BUFFER_VIEW> {
    let count = usize::try_from(slots.bit_width()).unwrap_or(0);
    views
        .iter()
        .take(count)
        .enumerate()
        .map(|(slot, view)| {
            let size = u64::from(view[2]);
            let read = slots & (1 << slot) != 0;
            let found = (read && address(view) != 0 && size != 0)
                .then(|| copies.find(address(view), size))
                .flatten();
            found.map_or_else(D3D12_VERTEX_BUFFER_VIEW::default, |(gpu, rest)| {
                D3D12_VERTEX_BUFFER_VIEW {
                    BufferLocation: gpu,
                    SizeInBytes: u32::try_from(size.min(rest)).unwrap_or(u32::MAX),
                    StrideInBytes: view[3],
                }
            })
        })
        .collect()
}

/// The view of the index buffer `view`, found in its copy and cut to what
/// the copy holds, in the title's format; none when no copy covers it.
pub fn index_view(view: &View, copies: &mut dyn Copies) -> Option<D3D12_INDEX_BUFFER_VIEW> {
    let size = u64::from(view[2]);
    let (gpu, rest) = copies.find(address(view), size)?;
    Some(D3D12_INDEX_BUFFER_VIEW {
        BufferLocation: gpu,
        SizeInBytes: u32::try_from(size.min(rest)).unwrap_or(u32::MAX),
        Format: DXGI_FORMAT(view[3].cast_signed()),
    })
}

/// The card address a root view at title `address` binds at, a constant
/// buffer view when `constants`, spec 06 3.6.4. Any other view binds in
/// its copy, brought up to date over `limit` bytes or to the copy's end,
/// and has none where no copy holds it. Constants bind in their copy,
/// brought up to date over 64 KiB at most, where the copy puts them on
/// 256 bytes and its buffer holds the 64 KiB a constant view may read;
/// otherwise in a copy of those bytes on 256 bytes filled at submission,
/// and where no copy holds them in a fill of the title's own 64 KiB. A
/// fill does not show what shaders of the same submission wrote to those
/// bytes, which the copy would: the price of never reading past the
/// copy's buffer. None when no scratch can be had for a fill.
pub fn root_view(
    address: u64,
    constants: bool,
    limit: Option<u64>,
    copies: &mut dyn Copies,
) -> Option<u64> {
    if !constants {
        return copies.find(address, limit.unwrap_or(0)).map(|(gpu, _)| gpu);
    }
    let Some(held) = copies.locate(address) else {
        return copies.fill(address, ROOT_CBV_BYTES);
    };
    let length = held.rest.min(ROOT_CBV_BYTES);
    if held.gpu.is_multiple_of(CONSTANT_ALIGNMENT) && held.room >= ROOT_CBV_BYTES {
        return copies.find(address, length).map(|(gpu, _)| gpu);
    }
    copies.fill(address, length)
}

/// The card address the constants of `rows` bytes at title `address` a
/// table's entry names bind at as a root constant view, and whether they
/// lie there: in their copy, those bytes asked up to date, where the copy
/// holds them all on 256 bytes and its buffer holds the 64 KiB a constant
/// view may read from there; otherwise in a copy of those bytes on 256
/// bytes filled at submission into scratch with 64 KiB past it, as a
/// table's constant view filled is. None when no scratch can be had for a
/// fill.
pub fn table_constants(address: u64, rows: u64, copies: &mut dyn Copies) -> Option<(u64, bool)> {
    let held = copies.locate(address).filter(|held| {
        held.gpu.is_multiple_of(CONSTANT_ALIGNMENT)
            && held.room >= ROOT_CBV_BYTES
            && held.rest >= rows
    });
    if let Some(held) = held
        && let Some((gpu, _)) = copies.find(address, rows)
        && gpu == held.gpu
    {
        return Some((gpu, true));
    }
    copies.fill(address, rows).map(|gpu| (gpu, false))
}

#[cfg(test)]
mod tests {
    use super::{Copies, Held, index_view, root_view, table_constants, vertex_views};
    use crate::list::state::{VERTEX_SLOTS, View};

    /// One copy of title memory from 0x1000 to 0x9000 at card address
    /// `0x7000_0000`, in a buffer of 64 KiB, with the ranges it was asked
    /// to bring up to date and to fill.
    #[derive(Default)]
    struct One {
        /// The ranges asked to be brought up to date.
        found: Vec<(u64, u64)>,
        /// The ranges asked to be filled.
        filled: Vec<(u64, u64)>,
    }

    impl Copies for One {
        fn find(&mut self, address: u64, length: u64) -> Option<(u64, u64)> {
            let held = self.locate(address)?;
            self.found.push((address, length));
            Some((held.gpu, held.rest))
        }

        fn locate(&mut self, address: u64) -> Option<Held> {
            (0x1000..0x9000).contains(&address).then(|| Held {
                gpu: 0x7000_0000 + address - 0x1000,
                rest: 0x9000 - address,
                room: 0x1_0000 - (address - 0x1000),
            })
        }

        fn fill(&mut self, address: u64, length: u64) -> Option<u64> {
            self.filled.push((address, length));
            Some(0x5000_0000)
        }
    }

    /// A view's words of `address`, `size` and `stride or format`.
    fn view(address: u64, size: u32, last: u32) -> View {
        [
            u32::try_from(address & 0xFFFF_FFFF).unwrap(),
            u32::try_from(address >> 32).unwrap(),
            size,
            last,
        ]
    }

    /// Spec 06 3.7 step 4: slots read up to the highest bind their copies'
    /// card addresses cut to the copy; slots not read, left empty or not
    /// covered bind empty views.
    #[test]
    fn binds_vertex_buffers() {
        let mut views: [View; VERTEX_SLOTS] = [[0; 4]; VERTEX_SLOTS];
        views[0] = view(0x2000, 0x100, 16);
        views[1] = view(0x3000, 0x100, 32);
        views[2] = view(0xA000, 0x100, 16);
        views[3] = view(0x8F00, 0x100, 12);
        let made = vertex_views(&views, 0b1101, &mut One::default());
        assert_eq!(made.len(), 4);
        assert_eq!(
            (
                made[0].BufferLocation,
                made[0].SizeInBytes,
                made[0].StrideInBytes
            ),
            (0x7000_1000, 0x100, 16)
        );
        assert_eq!(made[1].BufferLocation, 0);
        assert_eq!(made[2].BufferLocation, 0);
        assert_eq!(
            (made[3].BufferLocation, made[3].SizeInBytes),
            (0x7000_7F00, 0x100)
        );
        assert_eq!(vertex_views(&views, 0, &mut One::default()).len(), 0);
    }

    /// Spec 06 3.7 step 5: an index buffer binds in its format, cut to
    /// what its copy holds, or drops the draw.
    #[test]
    fn binds_index_buffers() {
        let mut one = One::default();
        let made = index_view(&view(0x4000, 0x40, 42), &mut one).unwrap();
        assert_eq!(
            (made.BufferLocation, made.SizeInBytes, made.Format.0),
            (0x7000_3000, 0x40, 42)
        );
        assert!(index_view(&view(0xA000, 0x40, 42), &mut one).is_none());
    }

    /// Spec 06 3.6.4: a root view binds where its copy holds it, brought
    /// up to date over its limit or to the copy's end, and has none
    /// without a copy. A constant one binds in place, over 64 KiB at most,
    /// only on 256 bytes with all 64 KiB it may read in the copy's buffer;
    /// otherwise it binds a fill of what the copy holds, and without a
    /// copy a fill of the title's own 64 KiB.
    #[test]
    fn binds_root_views() {
        let mut one = One::default();
        assert_eq!(root_view(0x2000, false, None, &mut one), Some(0x7000_1000));
        assert_eq!(
            root_view(0x2000, false, Some(0x8000), &mut one),
            Some(0x7000_1000)
        );
        assert_eq!(root_view(0xA000, false, None, &mut one), None);
        assert_eq!(root_view(0x1000, true, None, &mut one), Some(0x7000_0000));
        assert_eq!(one.found, [(0x2000, 0), (0x2000, 0x8000), (0x1000, 0x8000)]);
        for address in [0x2000, 0x2010, 0x8F10, 0xA000] {
            assert_eq!(root_view(address, true, None, &mut one), Some(0x5000_0000));
        }
        assert_eq!(
            one.filled,
            [
                (0x2000, 0x7000),
                (0x2010, 0x6FF0),
                (0x8F10, 0xF0),
                (0xA000, 0x1_0000)
            ]
        );
        assert_eq!(one.found.len(), 3);
    }

    /// A table's constants bind as a root constant view in place, over
    /// their rows alone, where their copy holds them all on 256 bytes with
    /// the 64 KiB a constant view may read in its buffer; otherwise a fill
    /// of their rows, off 256 bytes, short of room or with no copy.
    #[test]
    fn binds_table_constants() {
        let mut one = One::default();
        assert_eq!(
            table_constants(0x1000, 0x100, &mut one),
            Some((0x7000_0000, true))
        );
        assert_eq!(one.found, [(0x1000, 0x100)]);
        for address in [0x1100, 0x1010, 0xA000] {
            assert_eq!(
                table_constants(address, 0x100, &mut one),
                Some((0x5000_0000, false))
            );
        }
        assert_eq!(
            one.filled,
            [(0x1100, 0x100), (0x1010, 0x100), (0xA000, 0x100)]
        );
    }
}
