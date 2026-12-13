//! The layout of one plane of a console texture, as AMD's address library
//! lays GFX10 surfaces out (its notice is in the pattern module): the block,
//! where each mip level and slice lies, the address of every element, and
//! copies between tiled memory and linear rows.
//!
//! A slice holds its whole mip chain: the mip tail (the levels small enough
//! to share one block) first, then the other levels from the smallest to
//! level 0. An element is a texel, or a 4x4 block of a block-compressed
//! format.

use std::ops::Range;

use crate::patterns::Pattern;
use crate::swizzle::{Dimension, Order, Pipes, Swizzle};

/// Mip levels a layout holds at most.
pub const MAX_MIPS: u32 = 16;

/// The widest, tallest and deepest texture, in texels.
const MAX_EXTENT: u32 = 1 << 14;

/// Elements of a 256-byte block of the thin modes, by log2 of the element
/// size.
const BLOCK_256_2D: [[u32; 2]; 5] = [[16, 16], [16, 8], [8, 8], [8, 4], [4, 4]];

/// Elements of a 256-byte block of the thick modes.
const BLOCK_256_3D: [[u32; 3]; 5] = [[8, 4, 8], [4, 4, 8], [4, 4, 4], [4, 2, 4], [2, 2, 4]];

/// Elements of a 1 KiB block of the thick modes.
const BLOCK_1K_3D: [[u32; 3]; 5] = [[16, 8, 8], [8, 8, 8], [8, 8, 4], [8, 4, 4], [4, 4, 4]];

/// Why a layout cannot be made, or a copy done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The description makes no texture the hardware can lay out.
    Invalid,
    /// A buffer is smaller than the copy needs.
    TooSmall,
}

/// One plane of a texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Desc {
    /// Row, plane or volume.
    pub dimension: Dimension,
    /// Width in texels.
    pub width: u32,
    /// Height in texels.
    pub height: u32,
    /// Depth of a volume, else the array size.
    pub depth: u32,
    /// Mip levels, at least 1.
    pub mips: u32,
    /// log2 of the bytes per element, 0 to 4.
    pub element_log2: u32,
    /// Texels per element side: 1, or 4 for block compression.
    pub block: u32,
    /// Samples per texel: 1, 2, 4 or 8.
    pub samples: u32,
    /// The swizzle mode.
    pub swizzle: Swizzle,
    /// A depth or stencil plane.
    pub depth_stencil: bool,
}

/// Where one mip level lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mip {
    /// Elements holding data across.
    pub width: u32,
    /// Elements holding data down.
    pub height: u32,
    /// Depth slices holding data: 1 unless a volume.
    pub depth: u32,
    /// Elements the level spans across, padded.
    pub pitch: u32,
    /// Rows the level spans, padded.
    pub rows: u32,
    /// Depth slices the level spans: the plane's slices for a volume,
    /// else 1.
    pub slices: u32,
    /// Where its first block lies in a slice, or in a slab of a thick
    /// volume; 0 in the tail.
    pub offset: u64,
    /// Where it starts in the plane, counting every depth slice of a
    /// volume.
    pub plane_offset: u64,
    /// Where in the tail block it starts, when it is in the tail.
    pub tail: Option<Tail>,
}

/// A mip level's place in the tail block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tail {
    /// Bytes from the tail block's start.
    pub offset: u32,
    /// The element the level starts at, across.
    pub x: u32,
    /// The element the level starts at, down.
    pub y: u32,
}

/// The in-block address bits each coordinate contributes, by coordinate
/// value: a block offset is the XOR of one entry from each.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Axes {
    /// By element column.
    x: Vec<u32>,
    /// By element row.
    y: Vec<u32>,
    /// By slice.
    z: Vec<u32>,
    /// By sample.
    s: Vec<u32>,
}

impl Axes {
    /// The tables of `pattern`'s first `bits` address bits.
    fn new(pattern: &Pattern, bits: u32) -> Self {
        let used = pattern.iter().take(usize::try_from(bits).unwrap_or(0));
        let mut masks = [[0_u32; 16]; 4];
        for (address_bit, &bit) in used.enumerate() {
            for (axis, axis_masks) in masks.iter_mut().enumerate() {
                let coordinate_bits = (bit >> (16 * axis)) & 0xFFFF;
                for (coordinate_bit, mask) in axis_masks.iter_mut().enumerate() {
                    if coordinate_bits >> coordinate_bit & 1 != 0 {
                        *mask |= 1 << address_bit;
                    }
                }
            }
        }
        let [x, y, z, s] = masks.map(|axis| Self::table(&axis));
        Self { x, y, z, s }
    }

    /// The table of one coordinate whose bit `b` flips the address bits
    /// `bits[b]`.
    fn table(bits: &[u32; 16]) -> Vec<u32> {
        let width = bits
            .iter()
            .rposition(|&mask| mask != 0)
            .map_or(0, |highest| highest + 1);
        let mut table = vec![0_u32; 1 << width];
        for value in 1..table.len() {
            let lower = table.get(value & (value - 1)).copied().unwrap_or(0);
            let flip = bits
                .get(value.trailing_zeros() as usize)
                .copied()
                .unwrap_or(0);
            if let Some(entry) = table.get_mut(value) {
                *entry = lower ^ flip;
            }
        }
        table
    }

    /// The address bits of `value` in `table`, whose length is a power of
    /// two.
    fn lookup(table: &[u32], value: u32) -> u32 {
        let mask = table.len().saturating_sub(1);
        table
            .get(usize::try_from(value).unwrap_or(0) & mask)
            .copied()
            .unwrap_or(0)
    }

    /// The offset in a block of element `(x, y)` of slice `z`, sample `s`.
    fn offset(&self, x: u32, y: u32, z: u32, s: u32) -> u32 {
        Self::lookup(&self.x, x)
            ^ Self::lookup(&self.y, y)
            ^ Self::lookup(&self.z, z)
            ^ Self::lookup(&self.s, s)
    }
}

/// The layout of one plane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// What it lays out.
    pub desc: Desc,
    /// Elements of a block across, down and deep; for linear, the pitch
    /// alignment, 1 and 1.
    pub block: [u32; 3],
    /// log2 of the block size in bytes, 0 for linear.
    pub block_log2: u32,
    /// A volume whose blocks hold several depth slices.
    pub thick: bool,
    /// Array slices, or a volume's depth slices padded to whole blocks.
    pub slices: u32,
    /// Bytes of one slice: its whole mip chain.
    pub slice_size: u64,
    /// Bytes of the plane.
    pub size: u64,
    /// Alignment of the plane's start.
    pub alignment: u64,
    /// The first level in the mip tail; the level count without a tail.
    pub first_tail_mip: u32,
    /// Every mip level.
    pub mips: Vec<Mip>,
    /// The block pattern's tables, for tiled modes.
    axes: Option<Axes>,
}

/// `value` rounded up to a multiple of `align`, a power of two.
const fn align(value: u32, align: u32) -> u32 {
    (value + align - 1) & !(align - 1)
}

/// `value` divided by `2^shift`, rounded up, at least 1.
const fn shift_ceil(value: u32, shift: u32) -> u32 {
    let value = if value == 0 { 1 } else { value };
    (value + (1 << shift) - 1) >> shift
}

/// Elements holding data along one side of level `mip`: texels halve,
/// rounding down to at least one, then round up to whole elements.
const fn data_extent(texels: u32, mip: u32, block: u32) -> u32 {
    let level = texels >> mip;
    let level = if level == 0 { 1 } else { level };
    level.div_ceil(block)
}

impl Layout {
    /// The layout of `desc` on a GPU with `pipes`.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] when the hardware cannot lay `desc` out.
    pub fn new(desc: &Desc, pipes: Pipes) -> Result<Self, Error> {
        validate(desc)?;
        match desc.swizzle.block_log2().ok_or(Error::Invalid)? {
            0 => Ok(Self::linear(*desc)),
            8 => Self::micro(*desc, pipes),
            block_log2 => Self::macro_tiled(*desc, pipes, block_log2),
        }
    }

    /// Bytes per element.
    pub const fn element_bytes(&self) -> u32 {
        1 << self.desc.element_log2
    }

    /// Elements of level 0 across and down.
    const fn elements(desc: &Desc) -> (u32, u32) {
        (
            desc.width.div_ceil(desc.block),
            desc.height.div_ceil(desc.block),
        )
    }

    /// A level's data extent.
    const fn data(desc: &Desc, mip: u32) -> (u32, u32, u32) {
        let depth = if matches!(desc.dimension, Dimension::D3) {
            data_extent(desc.depth, mip, 1)
        } else {
            1
        };
        (
            data_extent(desc.width, mip, desc.block),
            data_extent(desc.height, mip, desc.block),
            depth,
        )
    }

    /// Rows of 256-byte aligned pitch, each level after the smaller ones.
    fn linear(desc: Desc) -> Self {
        let bytes = u64::from(1_u32 << desc.element_log2);
        let pitch_align = (256 >> desc.element_log2).max(1);
        let (width, height) = Self::elements(&desc);
        let volume = matches!(desc.dimension, Dimension::D3);
        let slices = desc.depth.max(1);
        let mut mips = Vec::with_capacity(desc.mips as usize);
        let mut slice_size = 0_u64;
        for mip in (0..desc.mips).rev() {
            let (data_width, data_height, data_depth) = Self::data(&desc, mip);
            let pitch = align(shift_ceil(width, mip), pitch_align);
            let rows = shift_ceil(height, mip);
            mips.push(Mip {
                width: data_width,
                height: data_height,
                depth: data_depth,
                pitch,
                rows,
                slices: if volume { slices } else { 1 },
                offset: slice_size,
                plane_offset: slice_size,
                tail: None,
            });
            slice_size += u64::from(pitch) * u64::from(rows) * bytes;
        }
        mips.reverse();
        Self {
            desc,
            block: [pitch_align, 1, 1],
            block_log2: 0,
            thick: false,
            slices,
            slice_size,
            size: slice_size * u64::from(slices),
            alignment: 256,
            first_tail_mip: desc.mips,
            mips,
            axes: None,
        }
    }

    /// 256-byte blocks, each level after the smaller ones, with no tail.
    fn micro(desc: Desc, pipes: Pipes) -> Result<Self, Error> {
        let block = thin_block(8, desc.element_log2, desc.samples);
        let pattern = desc
            .swizzle
            .pattern(desc.dimension, desc.element_log2, desc.samples, pipes)
            .ok_or(Error::Invalid)?;
        let bytes = u64::from(1_u32 << desc.element_log2);
        let (width, height) = Self::elements(&desc);
        let mut mips = Vec::with_capacity(desc.mips as usize);
        let mut slice_size = 0_u64;
        for mip in (0..desc.mips).rev() {
            let (data_width, data_height, data_depth) = Self::data(&desc, mip);
            let pitch = align(shift_ceil(width, mip), block[0]);
            let rows = align(shift_ceil(height, mip), block[1]);
            mips.push(Mip {
                width: data_width,
                height: data_height,
                depth: data_depth,
                pitch,
                rows,
                slices: 1,
                offset: slice_size,
                plane_offset: slice_size,
                tail: None,
            });
            slice_size += u64::from(pitch) * u64::from(rows) * bytes;
        }
        mips.reverse();
        let slices = desc.depth.max(1);
        Ok(Self {
            desc,
            block,
            block_log2: 8,
            thick: false,
            slices,
            slice_size,
            size: slice_size * u64::from(slices),
            alignment: 256,
            first_tail_mip: desc.mips,
            mips,
            axes: Some(Axes::new(pattern, 8)),
        })
    }

    /// 4 KiB and 64 KiB blocks, with the small levels in a tail block.
    fn macro_tiled(desc: Desc, pipes: Pipes, block_log2: u32) -> Result<Self, Error> {
        let thick = desc.swizzle.thick(desc.dimension);
        let block = if thick {
            thick_block(block_log2, desc.element_log2)
        } else {
            thin_block(block_log2, desc.element_log2, desc.samples)
        };
        let pattern = desc
            .swizzle
            .pattern(desc.dimension, desc.element_log2, desc.samples, pipes)
            .ok_or(Error::Invalid)?;
        let block_bytes = 1_u64 << block_log2;
        let bytes = u64::from(1_u32 << desc.element_log2);
        let (width, height) = Self::elements(&desc);
        let slices = align(desc.depth.max(1), block[2]);
        let mut layout = Self {
            desc,
            block,
            block_log2,
            thick,
            slices,
            slice_size: 0,
            size: 0,
            alignment: block_bytes,
            first_tail_mip: desc.mips,
            mips: Vec::with_capacity(desc.mips as usize),
            axes: Some(Axes::new(pattern, block_log2)),
        };
        if desc.mips == 1 {
            let pitch = align(width, block[0]);
            let rows = align(height, block[1]);
            layout.slice_size =
                u64::from(pitch) * u64::from(rows) * bytes * u64::from(desc.samples);
            layout.size = layout.slice_size * u64::from(slices);
            let (data_width, data_height, data_depth) = Self::data(&desc, 0);
            layout.mips.push(Mip {
                width: data_width,
                height: data_height,
                depth: data_depth,
                pitch,
                rows,
                slices: if thick || matches!(desc.dimension, Dimension::D3) {
                    slices
                } else {
                    1
                },
                offset: 0,
                plane_offset: 0,
                tail: None,
            });
            return Ok(layout);
        }
        layout.chain(width, height, bytes);
        Ok(layout)
    }

    /// Places a mip chain of level 0 `width` by `height` elements of
    /// `bytes` each.
    fn chain(&mut self, width: u32, height: u32, bytes: u64) {
        let desc = self.desc;
        let thin = !self.thick;
        let volume = matches!(desc.dimension, Dimension::D3);
        let block_bytes = 1_u64 << self.block_log2;
        let [block_width, block_height, block_depth] = self.block;
        let tail_dim = tail_dimensions(self.block, self.block_log2, thin);
        let in_tail_dim = if desc.swizzle.order() == Some(Order::Depth) && desc.element_log2 <= 1 {
            let element = BLOCK_256_2D
                .get(desc.element_log2 as usize)
                .copied()
                .unwrap_or([1, 1]);
            [
                tail_dim[0] / (element[0] / BLOCK_256_2D[2][0]).max(1),
                tail_dim[1] / (element[1] / BLOCK_256_2D[2][1]).max(1),
            ]
        } else {
            [tail_dim[0], tail_dim[1]]
        };
        let tail_limit = max_mips_in_tail(self.block_log2, thin);
        let level0_depth = if thin { 1 } else { desc.depth.max(1) };
        let mut sizes = Vec::with_capacity(desc.mips as usize);
        let mut first_tail = desc.mips;
        let mut chain = 0_u64;
        for mip in 0..desc.mips {
            let level_width = shift_ceil(width, mip);
            let level_height = shift_ceil(height, mip);
            if level_width <= in_tail_dim[0]
                && level_height <= in_tail_dim[1]
                && desc.mips - mip <= tail_limit
            {
                first_tail = mip;
                chain += block_bytes / u64::from(block_depth);
                break;
            }
            let pitch = align(level_width, block_width);
            let rows = align(level_height, block_height);
            let depth = align(shift_ceil(level0_depth, mip), block_depth);
            let slice = u64::from(pitch) * u64::from(rows) * bytes;
            sizes.push((
                pitch,
                rows,
                slice * u64::from(depth),
                slice * u64::from(block_depth),
            ));
            chain += slice;
        }
        self.slice_size = chain;
        self.size = chain * u64::from(self.slices);
        self.first_tail_mip = first_tail;
        let mut placed = vec![(0_u64, 0_u64); sizes.len()];
        let tail_depth = shift_ceil(level0_depth, first_tail);
        let (mut plane_offset, mut offset) = if first_tail < desc.mips {
            (
                block_bytes * u64::from(align(tail_depth, block_depth)) / u64::from(block_depth),
                block_bytes,
            )
        } else {
            (0, 0)
        };
        for (index, &(_, _, size, slab)) in sizes.iter().enumerate().rev() {
            if let Some(entry) = placed.get_mut(index) {
                *entry = (offset, plane_offset);
            }
            plane_offset += size;
            offset += slab;
        }
        let level_slices = if volume { self.slices } else { 1 };
        for (mip, (&(pitch, rows, _, _), &(offset, plane_offset))) in
            (0_u32..).zip(sizes.iter().zip(&placed))
        {
            let (data_width, data_height, data_depth) = Self::data(&desc, mip);
            self.mips.push(Mip {
                width: data_width,
                height: data_height,
                depth: data_depth,
                pitch,
                rows,
                slices: level_slices,
                offset,
                plane_offset,
                tail: None,
            });
        }
        self.place_tail(tail_dim, tail_limit, tail_depth, level_slices);
    }

    /// Places the levels from the first tail level on inside the tail
    /// block, `tail_depth` being the depth of the first.
    fn place_tail(
        &mut self,
        tail_dim: [u32; 3],
        tail_limit: u32,
        tail_depth: u32,
        level_slices: u32,
    ) {
        let desc = self.desc;
        let element = desc.element_log2 as usize;
        let micro = if self.thick {
            BLOCK_256_3D
                .get(element)
                .map_or([1, 1], |block| [block[0], block[1]])
        } else {
            BLOCK_256_2D.get(element).copied().unwrap_or([1, 1])
        };
        let depth_units = if self.thick {
            let micro_depth = BLOCK_256_3D.get(element).map_or(1, |block| block[2]);
            align(tail_depth, micro_depth) / micro_depth
        } else {
            1
        };
        let mut pitch = tail_dim[0];
        let mut rows = tail_dim[1];
        for mip in self.first_tail_mip..desc.mips {
            let position = tail_limit - 1 - (mip - self.first_tail_mip);
            let offset = if position > 6 {
                16 << position
            } else {
                position << 8
            };
            let mut x = 0;
            let mut y = 0;
            for bit in 0..6 {
                x |= ((offset >> (9 + 2 * bit)) & 1) << bit;
                y |= ((offset >> (8 + 2 * bit)) & 1) << bit;
            }
            let (data_width, data_height, data_depth) = Self::data(&desc, mip);
            self.mips.push(Mip {
                width: data_width,
                height: data_height,
                depth: data_depth,
                pitch,
                rows,
                slices: level_slices,
                offset: 0,
                plane_offset: u64::from(offset) * u64::from(depth_units),
                tail: Some(Tail {
                    offset,
                    x: x * micro[0],
                    y: y * micro[1],
                }),
            });
            pitch = (pitch >> 1).max(micro[0]);
            rows = (rows >> 1).max(micro[1]);
        }
    }

    /// Depth slices of subresource `mip`: its depth for a volume, else 1.
    pub fn subresource_depth(&self, mip: u32) -> u32 {
        if matches!(self.desc.dimension, Dimension::D3) {
            self.mips.get(mip as usize).map_or(1, |level| level.depth)
        } else {
            1
        }
    }

    /// Bytes from the plane's start that level `first` and the smaller ones
    /// take, as the smaller a level is the nearer the start it lies: the
    /// end of the largest of them, or the tail block for levels in the
    /// tail. The whole plane for level 0, and where slices, depth or
    /// samples follow each other.
    pub fn bytes_from(&self, first: u32) -> u64 {
        let whole = first == 0
            || first >= self.desc.mips
            || self.slices != 1
            || self.thick
            || self.desc.samples != 1
            || matches!(self.desc.dimension, Dimension::D3);
        if whole {
            return self.size;
        }
        let bytes = u64::from(self.element_bytes());
        self.mips
            .iter()
            .skip(first as usize)
            .map(|level| match level.tail {
                Some(_) => 1 << self.block_log2,
                None => level.offset + u64::from(level.pitch) * u64::from(level.rows) * bytes,
            })
            .max()
            .map_or(self.size, |end| end.min(self.size))
    }

    /// The byte offset from the plane's start of element `(x, y)` of level
    /// `mip`, at array slice or depth `z` and sample `sample`; `None`
    /// outside the texture.
    pub fn offset(&self, mip: u32, x: u32, y: u32, z: u32, sample: u32) -> Option<u64> {
        let level = self.mips.get(mip as usize)?;
        let volume = matches!(self.desc.dimension, Dimension::D3);
        let depth_limit = if volume { level.depth } else { self.slices };
        if x >= level.width || y >= level.height || z >= depth_limit || sample >= self.desc.samples
        {
            return None;
        }
        let bytes = u64::from(self.element_bytes());
        let Some(axes) = &self.axes else {
            let row = u64::from(y) * u64::from(level.pitch) + u64::from(x);
            return Some(u64::from(z) * self.slice_size + level.offset + row * bytes);
        };
        let (x_in, y_in) = level.tail.map_or((x, y), |tail| (x + tail.x, y + tail.y));
        let [block_width, block_height, block_depth] = self.block;
        let blocks_across = u64::from(level.pitch / block_width);
        let block_index = u64::from(y / block_height) * blocks_across + u64::from(x / block_width);
        let base = if self.thick {
            u64::from(z / block_depth) * self.slice_size * u64::from(block_depth)
        } else {
            u64::from(z) * self.slice_size
        };
        let inside = axes.offset(x_in, y_in, z, sample);
        Some(base + level.offset + (block_index << self.block_log2) + u64::from(inside))
    }

    /// Copies subresource `mip`, `slice` (0 for a volume, whose depth
    /// slices are all copied) from linear rows `row_pitch` bytes apart and
    /// depth slices `depth_pitch` apart into the plane in `tiled`.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a subresource outside the texture,
    /// [`Error::TooSmall`] for a buffer short of the copy.
    pub fn tile(
        &self,
        tiled: &mut [u8],
        mip: u32,
        slice: u32,
        linear: &[u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<(), Error> {
        self.walk(
            mip,
            slice,
            tiled.len(),
            linear.len(),
            row_pitch,
            depth_pitch,
            |at, from, bytes| {
                let source = linear.get(from..from + bytes).ok_or(Error::TooSmall)?;
                let target = tiled.get_mut(at..at + bytes).ok_or(Error::TooSmall)?;
                target.copy_from_slice(source);
                Ok(())
            },
        )
    }

    /// Copies subresource `mip`, `slice` of the plane in `tiled` out to
    /// linear rows, as [`Layout::tile`] lays them out.
    ///
    /// # Errors
    ///
    /// As [`Layout::tile`].
    pub fn detile(
        &self,
        tiled: &[u8],
        mip: u32,
        slice: u32,
        linear: &mut [u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<(), Error> {
        self.walk(
            mip,
            slice,
            tiled.len(),
            linear.len(),
            row_pitch,
            depth_pitch,
            |at, to, bytes| {
                let source = tiled.get(at..at + bytes).ok_or(Error::TooSmall)?;
                let target = linear.get_mut(to..to + bytes).ok_or(Error::TooSmall)?;
                target.copy_from_slice(source);
                Ok(())
            },
        )
    }

    /// Calls `copy(tiled offset, linear offset, bytes)` for every run of
    /// subresource `mip`, `slice` that lies together in both buffers, after
    /// checking both buffers' sizes, the tiled one holding at least the
    /// levels from `mip` on: a whole row of a linear plane, else one
    /// element.
    #[expect(
        clippy::too_many_arguments,
        reason = "the two buffers' shapes and the subresource"
    )]
    fn walk(
        &self,
        mip: u32,
        slice: u32,
        tiled_len: usize,
        linear_len: usize,
        row_pitch: usize,
        depth_pitch: usize,
        mut copy: impl FnMut(usize, usize, usize) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let level = *self.mips.get(mip as usize).ok_or(Error::Invalid)?;
        let volume = matches!(self.desc.dimension, Dimension::D3);
        if (volume && slice != 0) || (!volume && slice >= self.slices) || self.desc.samples != 1 {
            return Err(Error::Invalid);
        }
        let bytes = self.element_bytes() as usize;
        let row_bytes = level.width as usize * bytes;
        let depths = self.subresource_depth(mip) as usize;
        if row_pitch < row_bytes || (depths > 1 && depth_pitch < row_pitch * level.height as usize)
        {
            return Err(Error::TooSmall);
        }
        let needed =
            (depths - 1) * depth_pitch + (level.height as usize - 1) * row_pitch + row_bytes;
        if linear_len < needed || (tiled_len as u64) < self.bytes_from(mip) {
            return Err(Error::TooSmall);
        }
        for depth in 0..depths {
            let z = if volume {
                u32::try_from(depth).map_err(|_| Error::Invalid)?
            } else {
                slice
            };
            for y in 0..level.height {
                let row = depth * depth_pitch + y as usize * row_pitch;
                if self.axes.is_none() {
                    let at = self.offset(mip, 0, y, z, 0).ok_or(Error::Invalid)?;
                    let at = usize::try_from(at).map_err(|_| Error::TooSmall)?;
                    copy(at, row, row_bytes)?;
                    continue;
                }
                for x in 0..level.width {
                    let at = self.offset(mip, x, y, z, 0).ok_or(Error::Invalid)?;
                    let at = usize::try_from(at).map_err(|_| Error::TooSmall)?;
                    copy(at, row + x as usize * bytes, bytes)?;
                }
            }
        }
        Ok(())
    }

    /// The bytes of the plane subresource `mip`, `slice` lies in apart from
    /// the others: its rows, its blocks, or the tail block it shares with
    /// the other small levels. `None` outside the texture and for volumes
    /// deeper than one slice and thick modes, whose levels lie a slice or a
    /// slab at a time.
    pub fn span(&self, mip: u32, slice: u32) -> Option<Range<u64>> {
        let level = self.mips.get(mip as usize)?;
        let volume = matches!(self.desc.dimension, Dimension::D3);
        if self.thick || (volume && (self.desc.depth > 1 || slice > 0)) || slice >= self.slices {
            return None;
        }
        let base = u64::from(slice) * self.slice_size;
        if level.tail.is_some() {
            return Some(base..base + (1 << self.block_log2));
        }
        let bytes = u64::from(self.element_bytes()) * u64::from(self.desc.samples);
        let start = base + level.offset;
        Some(start..start + u64::from(level.pitch) * u64::from(level.rows) * bytes)
    }

    /// Calls `run(x, offset, count)` for row `y` of level `mip` at depth or
    /// array slice `z`: for each run of `count` elements from column `x`
    /// whose bytes follow one another in the plane from `offset`. A run
    /// never leaves its block, so it lies in one aligned piece of memory; a
    /// linear row is one run.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a row outside the texture.
    #[cfg(test)]
    pub(crate) fn row_runs(
        &self,
        mip: u32,
        y: u32,
        z: u32,
        mut run: impl FnMut(u32, u64, u32),
    ) -> Result<(), Error> {
        let level = *self.mips.get(mip as usize).ok_or(Error::Invalid)?;
        let volume = matches!(self.desc.dimension, Dimension::D3);
        let depth_limit = if volume { level.depth } else { self.slices };
        if y >= level.height || z >= depth_limit || level.width == 0 {
            return Err(Error::Invalid);
        }
        let bytes = u64::from(self.element_bytes());
        let Some(axes) = &self.axes else {
            let row = u64::from(y) * u64::from(level.pitch) * bytes;
            run(
                0,
                u64::from(z) * self.slice_size + level.offset + row,
                level.width,
            );
            return Ok(());
        };
        let (tail_x, tail_y) = level.tail.map_or((0, 0), |tail| (tail.x, tail.y));
        let [block_width, block_height, block_depth] = self.block;
        let width_log2 = block_width.trailing_zeros();
        let blocks_across = u64::from(level.pitch / block_width);
        let slab = if self.thick {
            u64::from(z / block_depth) * self.slice_size * u64::from(block_depth)
        } else {
            u64::from(z) * self.slice_size
        };
        let base = slab + level.offset;
        let row_blocks = u64::from(y / block_height) * blocks_across;
        let across =
            Axes::lookup(&axes.y, y + tail_y) ^ Axes::lookup(&axes.z, z) ^ Axes::lookup(&axes.s, 0);
        let mut current: Option<(u32, u64, u32)> = None;
        for x in 0..level.width {
            let column = x >> width_log2;
            let block = base + ((row_blocks + u64::from(column)) << self.block_log2);
            let at = block + u64::from(Axes::lookup(&axes.x, x + tail_x) ^ across);
            match current.as_mut() {
                Some((first, start, count))
                    if *first >> width_log2 == column
                        && *start + u64::from(*count) * bytes == at =>
                {
                    *count += 1;
                }
                _ => {
                    if let Some((first, start, count)) = current {
                        run(first, start, count);
                    }
                    current = Some((x, at, 1));
                }
            }
        }
        if let Some((first, start, count)) = current {
            run(first, start, count);
        }
        Ok(())
    }
}

/// Elements of a thin block of `2^block_log2` bytes across, down and deep.
const fn thin_block(block_log2: u32, element_log2: u32, samples: u32) -> [u32; 3] {
    let samples_log2 = samples.trailing_zeros();
    let count_log2 = block_log2 - element_log2 - samples_log2;
    let width_first = samples_log2 & 1 == 0 || block_log2 & 1 != 0;
    let width_log2 = u32::midpoint(count_log2, if width_first { 1 } else { 0 });
    [1 << width_log2, 1 << (count_log2 - width_log2), 1]
}

/// Elements of a thick block of `2^block_log2` bytes across, down and deep.
const fn thick_block(block_log2: u32, element_log2: u32) -> [u32; 3] {
    let kilobytes_log2 = block_log2 - 10;
    let even = kilobytes_log2 / 3;
    let rest = kilobytes_log2 % 3;
    let base = BLOCK_1K_3D[element_log2 as usize];
    [
        base[0] << even,
        base[1] << (even + rest / 2),
        base[2] << (even + if rest != 0 { 1 } else { 0 }),
    ]
}

/// The largest level a tail block holds: half a block across for thin
/// modes; for thick modes half along the axis the block size picks.
const fn tail_dimensions(block: [u32; 3], block_log2: u32, thin: bool) -> [u32; 3] {
    let [width, height, depth] = block;
    if thin {
        return [width >> 1, height, depth];
    }
    match block_log2 % 3 {
        0 => [width, height >> 1, depth],
        1 => [width >> 1, height, depth],
        _ => [width, height, depth >> 1],
    }
}

/// How many levels a tail block holds at most.
const fn max_mips_in_tail(block_log2: u32, thin: bool) -> u32 {
    let effective = if thin {
        block_log2
    } else {
        block_log2 - (block_log2 - 8) / 3
    };
    if effective <= 11 {
        1 + (1 << (effective - 9))
    } else {
        effective - 4
    }
}

/// Refuses what the hardware cannot lay out.
fn validate(desc: &Desc) -> Result<(), Error> {
    let order = desc.swizzle.order().ok_or(Error::Invalid)?;
    let block_log2 = desc.swizzle.block_log2().ok_or(Error::Invalid)?;
    let multisampled = desc.samples > 1;
    let compressed = desc.block == 4;
    let longest = desc
        .width
        .max(desc.height)
        .max(if matches!(desc.dimension, Dimension::D3) {
            desc.depth
        } else {
            1
        });
    let checks = [
        desc.width >= 1 && desc.height >= 1 && desc.depth >= 1,
        desc.width <= MAX_EXTENT && desc.height <= MAX_EXTENT && desc.depth <= MAX_EXTENT,
        (1..=MAX_MIPS).contains(&desc.mips) && desc.mips <= 32 - longest.leading_zeros(),
        desc.element_log2 <= 4,
        desc.block == 1 || desc.block == 4,
        matches!(desc.samples, 1 | 2 | 4 | 8),
        !matches!(desc.dimension, Dimension::D1) || (desc.height == 1 && !compressed),
        desc.swizzle.allowed(desc.dimension),
        !multisampled
            || (matches!(desc.dimension, Dimension::D2)
                && desc.mips == 1
                && !compressed
                && block_log2 >= 8 + desc.samples.trailing_zeros()),
        !desc.depth_stencil || order == Order::Depth,
        match order {
            Order::Linear | Order::Standard | Order::Display => !multisampled,
            Order::Render => true,
            Order::Depth => {
                desc.element_log2 <= 3 && !compressed && (!multisampled || desc.element_log2 <= 2)
            }
        },
        block_log2 != 8 || (!matches!(desc.dimension, Dimension::D3) && !multisampled),
    ];
    if checks.iter().all(|&ok| ok) {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::{Desc, Error, Layout, thick_block, thin_block};
    use crate::swizzle::{Dimension, Pipes, Swizzle};

    /// A one-plane description.
    fn desc(width: u32, height: u32, mips: u32, element_log2: u32, swizzle: Swizzle) -> Desc {
        Desc {
            dimension: Dimension::D2,
            width,
            height,
            depth: 1,
            mips,
            element_log2,
            block: 1,
            samples: 1,
            swizzle,
            depth_stencil: false,
        }
    }

    /// Blocks hold their size in elements.
    #[test]
    fn blocks() {
        assert_eq!(thin_block(16, 2, 1), [128, 128, 1]);
        assert_eq!(thin_block(16, 0, 1), [256, 256, 1]);
        assert_eq!(thin_block(16, 3, 1), [128, 64, 1]);
        assert_eq!(thin_block(12, 2, 1), [32, 32, 1]);
        assert_eq!(thin_block(8, 2, 1), [8, 8, 1]);
        assert_eq!(thin_block(16, 2, 4), [64, 64, 1]);
        assert_eq!(thick_block(16, 2), [32, 32, 16]);
        assert_eq!(thick_block(12, 2), [8, 16, 8]);
    }

    /// A Series X swap-chain buffer is 510 blocks of 64 KiB.
    #[test]
    fn swap_chain_buffer() {
        let layout = Layout::new(
            &desc(3840, 2160, 1, 2, Swizzle::SW_64KB_R_X),
            Pipes::SeriesX,
        )
        .unwrap();
        assert_eq!(layout.size, 510 << 16);
        assert_eq!(layout.alignment, 1 << 16);
    }

    /// Small levels share the tail block at the start of the slice; the
    /// others follow, level 0 last.
    #[test]
    fn mip_tail() {
        let layout =
            Layout::new(&desc(256, 256, 9, 2, Swizzle::SW_64KB_S), Pipes::SeriesX).unwrap();
        assert_eq!(layout.first_tail_mip, 2);
        assert_eq!(layout.slice_size, (256 + 64 + 64) << 10);
        assert_eq!(layout.mips[1].offset, 64 << 10);
        assert_eq!(layout.mips[0].offset, 128 << 10);
        let tail = layout.mips[2].tail.unwrap();
        assert_eq!((tail.offset, tail.x, tail.y), (32 << 10, 64, 0));
        let next = layout.mips[3].tail.unwrap();
        assert_eq!((next.offset, next.x, next.y), (16 << 10, 0, 64));
        assert!(layout.mips[8].tail.is_some());
    }

    /// Each level detiled from the bytes from it on reads what it reads
    /// from the whole plane, in every swizzle mode the game's textures use.
    #[test]
    fn detile_prefix_equals_whole() {
        for swizzle in [
            Swizzle::SW_4KB_S,
            Swizzle::SW_64KB_S,
            Swizzle::SW_64KB_S_X,
            Swizzle::SW_64KB_R_X,
        ] {
            for (pipes, element_log2) in [(Pipes::SeriesX, 3), (Pipes::SeriesS, 2)] {
                let layout =
                    Layout::new(&desc(1024, 512, 11, element_log2, swizzle), pipes).unwrap();
                let tiled: Vec<u8> = (0..layout.size)
                    .map(|at| (at.wrapping_mul(2_654_435_761) >> 13).to_le_bytes()[0])
                    .collect();
                for mip in 1..11 {
                    let level = layout.mips[usize::try_from(mip).unwrap()];
                    let row = usize::try_from(level.width).unwrap() << element_log2;
                    let rows = usize::try_from(level.height).unwrap();
                    let mut whole = vec![0; row * rows];
                    let mut prefix = vec![1; row * rows];
                    let held = usize::try_from(layout.bytes_from(mip)).unwrap();
                    layout
                        .detile(&tiled, mip, 0, &mut whole, row, row * rows)
                        .unwrap();
                    layout
                        .detile(&tiled[..held], mip, 0, &mut prefix, row, row * rows)
                        .unwrap();
                    assert_eq!(whole, prefix, "{swizzle:?} level {mip}");
                }
            }
        }
    }

    /// The bytes from a level hold every element of it and of the smaller
    /// levels, the tail block alone for levels in the tail, and the whole
    /// plane from level 0 or for arrays.
    #[test]
    fn bytes_from_covers_levels_from() {
        let layout =
            Layout::new(&desc(256, 256, 9, 2, Swizzle::SW_64KB_S), Pipes::SeriesX).unwrap();
        assert_eq!(layout.bytes_from(0), layout.size);
        assert_eq!(layout.bytes_from(1), 128 << 10);
        assert_eq!(layout.bytes_from(2), 64 << 10);
        assert_eq!(layout.bytes_from(8), 64 << 10);
        let mut compressed = desc(1024, 1024, 11, 3, Swizzle::SW_64KB_S);
        compressed.block = 4;
        for (plane, mips) in [
            (compressed, 11),
            (desc(300, 200, 9, 2, Swizzle::SW_4KB_S), 9),
        ] {
            let layout = Layout::new(&plane, Pipes::SeriesX).unwrap();
            let bytes = u64::from(layout.element_bytes());
            for first in 1..mips {
                let held = layout.bytes_from(first);
                assert!(held <= layout.bytes_from(first - 1));
                for mip in first..mips {
                    let level = layout.mips[mip as usize];
                    for y in 0..level.height {
                        for x in 0..level.width {
                            let at = layout.offset(mip, x, y, 0, 0).unwrap();
                            assert!(at + bytes <= held, "level {mip} past level {first}'s bytes");
                        }
                    }
                }
            }
        }
        let mut array = desc(256, 256, 9, 2, Swizzle::SW_64KB_S);
        array.depth = 3;
        let layout = Layout::new(&array, Pipes::SeriesX).unwrap();
        assert_eq!(layout.bytes_from(2), layout.size);
    }

    /// Every element of every level and slice has its own address inside
    /// the plane, in every mode on both consoles.
    #[test]
    fn addresses_are_distinct() {
        for number in [0, 1, 2, 5, 6, 9, 10, 17, 18, 21, 22, 24, 25, 26, 27] {
            for pipes in [Pipes::SeriesX, Pipes::SeriesS] {
                let mut plane = desc(70, 33, 3, 2, Swizzle(number));
                plane.depth = 3;
                let layout = Layout::new(&plane, pipes).unwrap();
                let mut seen = std::collections::HashSet::new();
                for mip in 0..3 {
                    let level = layout.mips[mip as usize];
                    for z in 0..3 {
                        for y in 0..level.height {
                            for x in 0..level.width {
                                let at = layout.offset(mip, x, y, z, 0).unwrap();
                                assert!(at + 4 <= layout.size, "mode {number} beyond its plane");
                                assert!(seen.insert(at), "mode {number} reuses {at:#x}");
                            }
                        }
                    }
                }
            }
        }
    }

    /// Volumes in thick and thin modes address every element apart.
    #[test]
    fn volumes() {
        for number in [5, 9, 17, 21, 25, 26, 27, 24] {
            let mut volume = desc(40, 24, 2, 2, Swizzle(number));
            volume.dimension = Dimension::D3;
            volume.depth = 20;
            let layout = Layout::new(&volume, Pipes::SeriesX).unwrap();
            let mut seen = std::collections::HashSet::new();
            for mip in 0..2 {
                let level = layout.mips[mip as usize];
                for z in 0..level.depth {
                    for y in 0..level.height {
                        for x in 0..level.width {
                            let at = layout.offset(mip, x, y, z, 0).unwrap();
                            assert!(at + 4 <= layout.size);
                            assert!(seen.insert(at), "mode {number} reuses {at:#x}");
                        }
                    }
                }
            }
        }
    }

    /// Copies in and out give back the same rows.
    #[test]
    fn copies_round_trip() {
        let layout =
            Layout::new(&desc(100, 50, 2, 2, Swizzle::SW_64KB_D_X), Pipes::SeriesS).unwrap();
        let rows: Vec<u8> = (0_u32..100 * 50 * 4)
            .map(|index| u8::try_from(index % 251).unwrap())
            .collect();
        let mut tiled = vec![0_u8; usize::try_from(layout.size).unwrap()];
        layout.tile(&mut tiled, 0, 0, &rows, 400, 0).unwrap();
        let mut back = vec![0_u8; rows.len()];
        layout.detile(&tiled, 0, 0, &mut back, 400, 0).unwrap();
        assert_eq!(rows, back);
        assert_eq!(
            layout.tile(&mut tiled, 0, 0, &rows[..100], 400, 0),
            Err(Error::TooSmall)
        );
    }

    /// A linear plane's rows, copied a row at a time, land where each
    /// element's address says, in every level and slice, and come back.
    #[test]
    fn linear_rows() {
        let mut plane = desc(70, 33, 3, 1, Swizzle::LINEAR);
        plane.depth = 2;
        let layout = Layout::new(&plane, Pipes::SeriesX).unwrap();
        for mip in 0..3 {
            let level = layout.mips[mip as usize];
            let (width, height) = (level.width as usize, level.height as usize);
            let row_pitch = width * 2 + 6;
            let rows: Vec<u8> = (0..row_pitch * height)
                .map(|at| u8::try_from(at % 251).unwrap())
                .collect();
            for slice in 0..2 {
                let mut tiled = vec![0_u8; usize::try_from(layout.size).unwrap()];
                layout
                    .tile(&mut tiled, mip, slice, &rows, row_pitch, 0)
                    .unwrap();
                for y in 0..level.height {
                    for x in 0..level.width {
                        let at = layout.offset(mip, x, y, slice, 0).unwrap();
                        let at = usize::try_from(at).unwrap();
                        let from = y as usize * row_pitch + x as usize * 2;
                        assert_eq!(tiled[at..at + 2], rows[from..from + 2]);
                    }
                }
                let mut back = vec![0_u8; rows.len()];
                layout
                    .detile(&tiled, mip, slice, &mut back, row_pitch, 0)
                    .unwrap();
                for row in rows.chunks(row_pitch).zip(back.chunks(row_pitch)) {
                    assert_eq!(row.0[..width * 2], row.1[..width * 2]);
                }
            }
        }
    }

    /// Runs name the address of every element, block by block, in every
    /// mode, level and slice, and spans hold every element of their
    /// subresource and no other's.
    #[test]
    fn runs_match_offsets() {
        let mut layouts = 0;
        for number in [0, 1, 2, 5, 6, 9, 10, 17, 18, 21, 22, 24, 25, 26, 27] {
            for element_log2 in [0, 2, 4] {
                let mut plane = desc(70, 33, 3, element_log2, Swizzle(number));
                plane.depth = 3;
                let Ok(layout) = Layout::new(&plane, Pipes::SeriesX) else {
                    continue;
                };
                layouts += 1;
                let mut owners = std::collections::HashMap::new();
                for mip in 0..3 {
                    let level = layout.mips[mip as usize];
                    for z in 0..3 {
                        let span = layout.span(mip, z).unwrap();
                        for y in 0..level.height {
                            let mut covered = 0;
                            layout
                                .row_runs(mip, y, z, |x, at, count| {
                                    assert_eq!(x, covered, "mode {number} skips a column");
                                    for step in 0..count {
                                        let element = layout.offset(mip, x + step, y, z, 0);
                                        let expected = at + u64::from(step << element_log2);
                                        assert_eq!(element, Some(expected), "mode {number}");
                                        assert!(span.contains(&expected), "mode {number}");
                                        let owner = owners.entry(expected).or_insert((mip, z));
                                        assert_eq!(*owner, (mip, z), "mode {number}");
                                    }
                                    covered += count;
                                })
                                .unwrap();
                            assert_eq!(covered, level.width);
                        }
                    }
                }
            }
        }
        assert!(layouts > 40);
    }

    /// Volumes deeper than a slice have no spans; their runs still name
    /// every element's address.
    #[test]
    fn volume_runs() {
        for number in [5, 9, 17, 21, 25, 26, 27, 24] {
            let mut volume = desc(40, 24, 2, 2, Swizzle(number));
            volume.dimension = Dimension::D3;
            volume.depth = 20;
            let layout = Layout::new(&volume, Pipes::SeriesX).unwrap();
            assert!(layout.span(0, 0).is_none());
            for mip in 0..2 {
                let level = layout.mips[mip as usize];
                for z in 0..level.depth {
                    for y in 0..level.height {
                        layout
                            .row_runs(mip, y, z, |x, at, count| {
                                for step in 0..count {
                                    let element = layout.offset(mip, x + step, y, z, 0);
                                    assert_eq!(element, Some(at + u64::from(step * 4)));
                                }
                            })
                            .unwrap();
                    }
                }
            }
        }
    }

    /// What the hardware refuses is refused.
    #[test]
    fn refusals() {
        let mut depth = desc(64, 64, 1, 2, Swizzle::SW_64KB_R_X);
        depth.depth_stencil = true;
        assert_eq!(Layout::new(&depth, Pipes::SeriesX), Err(Error::Invalid));
        let mut compressed_z = desc(64, 64, 1, 3, Swizzle::SW_64KB_Z_X);
        compressed_z.block = 4;
        assert_eq!(
            Layout::new(&compressed_z, Pipes::SeriesX),
            Err(Error::Invalid)
        );
        let mut msaa = desc(64, 64, 1, 2, Swizzle::SW_4KB_S);
        msaa.samples = 4;
        assert_eq!(Layout::new(&msaa, Pipes::SeriesX), Err(Error::Invalid));
        assert_eq!(
            Layout::new(&desc(64, 64, 9, 2, Swizzle::SW_64KB_S), Pipes::SeriesX),
            Err(Error::Invalid)
        );
        assert_eq!(
            Layout::new(&desc(64, 64, 1, 2, Swizzle(23)), Pipes::SeriesX),
            Err(Error::Invalid)
        );
    }

    /// The bytes a second one thread detiles, a bench: with `--ignored
    /// --nocapture` in release, whole textures of 2048 by 2048 with every
    /// level, block compressed at 8 and 16 bytes a block and plain at 4
    /// bytes a texel, in 64 KiB blocks of standard and display order and
    /// 4 KiB blocks of standard order, each level into rows of its own
    /// width; the best of five runs.
    #[test]
    #[ignore = "a bench: run with --ignored --nocapture, in release"]
    #[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
    #[expect(
        clippy::cast_precision_loss,
        reason = "a bench's bytes and nanoseconds are far below 2^52"
    )]
    fn detile_throughput() {
        let shapes = [("BC1", 3, 4), ("BC7", 4, 4), ("RGBA8", 2, 1)];
        let modes = [
            ("64 KiB standard", Swizzle::SW_64KB_S),
            ("64 KiB display", Swizzle::SW_64KB_D),
            ("4 KiB standard", Swizzle::SW_4KB_S),
        ];
        for (shape, element_log2, block) in shapes {
            for (mode, swizzle) in modes {
                let mut plane = desc(2048, 2048, 12, element_log2, swizzle);
                plane.block = block;
                let Ok(layout) = Layout::new(&plane, Pipes::SeriesX) else {
                    println!("detile {shape}, {mode}: no such layout");
                    continue;
                };
                let tiled = vec![0x5A_u8; usize::try_from(layout.bytes_from(0)).unwrap()];
                let bytes = layout.element_bytes() as usize;
                let levels: Vec<(u32, usize, usize)> = (0_u32..)
                    .zip(&layout.mips)
                    .map(|(mip, level)| {
                        let pitch = level.width as usize * bytes;
                        (mip, pitch, pitch * level.height as usize)
                    })
                    .collect();
                let total: usize = levels.iter().map(|&(_, _, size)| size).sum();
                let mut linear = vec![0_u8; total];
                let best = (0..5)
                    .map(|_| {
                        let began = std::time::Instant::now();
                        let mut at = 0;
                        for &(mip, pitch, size) in &levels {
                            let rows = &mut linear[at..at + size];
                            layout.detile(&tiled, mip, 0, rows, pitch, size).unwrap();
                            at += size;
                        }
                        began.elapsed()
                    })
                    .min()
                    .unwrap();
                println!(
                    "detile {shape}, {mode}: {:.0} MB/s, {:.2} ms for {:.2} MB",
                    total as f64 / best.as_secs_f64() / 1e6,
                    best.as_secs_f64() * 1e3,
                    total as f64 / 1e6
                );
            }
        }
    }
}
