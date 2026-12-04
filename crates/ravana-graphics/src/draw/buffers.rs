//! The buffers a draw reads by address, spec 06 3.7 steps 4 and 5 and
//! 3.6.4: vertex buffers in the slots the pipeline's inputs read, the index
//! buffer, and root views. Each is found in the PC copy of title memory
//! covering it, brought up to date, and bound at the copy's card address,
//! no longer than the copy holds: a vertex buffer the title left empty, or
//! no copy covers, binds as an empty view; an index buffer no copy covers
//! drops the draw. A root constant buffer view is cut at 64 KiB, as a root
//! view has no size of its own.

use windows::Win32::Graphics::Direct3D12::{D3D12_INDEX_BUFFER_VIEW, D3D12_VERTEX_BUFFER_VIEW};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use crate::list::state::{VERTEX_SLOTS, View};

/// The most bytes a root constant buffer view reads.
pub const ROOT_CBV_BYTES: u64 = 64 << 10;

/// PC copies of title memory, as draws find them.
pub trait Copies {
    /// The card address of title `address` in the copy holding it, brought
    /// up to date over `length` bytes or to its end, with the bytes from
    /// `address` to the copy's end; none when no copy holds it.
    fn find(&mut self, address: u64, length: u64) -> Option<(u64, u64)>;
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
/// buffer view when `constants`: found in its copy, brought up to date
/// over 64 KiB for constants, `limit` bytes for others, or to the copy's
/// end; none when no copy holds it.
pub fn root_view(
    address: u64,
    constants: bool,
    limit: Option<u64>,
    copies: &mut dyn Copies,
) -> Option<u64> {
    let most = if constants {
        ROOT_CBV_BYTES
    } else {
        limit.unwrap_or(u64::MAX)
    };
    copies.find(address, most).map(|(gpu, _)| gpu)
}

#[cfg(test)]
mod tests {
    use super::{Copies, index_view, root_view, vertex_views};
    use crate::list::state::{VERTEX_SLOTS, View};

    /// One copy of title memory from 0x1000 to 0x9000 at card address
    /// `0x7000_0000`.
    struct One;

    impl Copies for One {
        fn find(&mut self, address: u64, _length: u64) -> Option<(u64, u64)> {
            (0x1000..0x9000)
                .contains(&address)
                .then(|| (0x7000_0000 + address - 0x1000, 0x9000 - address))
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
        let made = vertex_views(&views, 0b1101, &mut One);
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
        assert_eq!(vertex_views(&views, 0, &mut One).len(), 0);
    }

    /// Spec 06 3.7 step 5 and 3.6.4: an index buffer binds in its format or
    /// drops the draw; a root view binds where its copy holds it, none
    /// without a copy.
    #[test]
    fn binds_index_buffers_and_root_views() {
        let made = index_view(&view(0x4000, 0x40, 42), &mut One).unwrap();
        assert_eq!(
            (made.BufferLocation, made.SizeInBytes, made.Format.0),
            (0x7000_3000, 0x40, 42)
        );
        assert!(index_view(&view(0xA000, 0x40, 42), &mut One).is_none());
        assert_eq!(root_view(0x2000, false, None, &mut One), Some(0x7000_1000));
        assert_eq!(root_view(0x2000, true, None, &mut One), Some(0x7000_1000));
        assert_eq!(
            root_view(0x2000, false, Some(0x8000), &mut One),
            Some(0x7000_1000)
        );
        assert_eq!(root_view(0xA000, true, None, &mut One), None);
    }
}
