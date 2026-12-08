//! Textures: arrays of two-dimensional layers, a cube's six faces among
//! them, of one level or more, volumes and arrays of rows, and targets
//! pixel programs draw into, filled and read back through buffers.

use std::mem::ManuallyDrop;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE1D,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS,
    D3D12_RESOURCE_STATE_COMMON, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R16_FLOAT,
    DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32_FLOAT,
    DXGI_FORMAT_R32_SINT, DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32_UINT,
    DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R32G32B32A32_UINT, DXGI_SAMPLE_DESC,
};

use crate::error::check;
use crate::{Buffer, D3dError, D3dResult, Gpu, MemoryKind};

/// The alignment of each subresource's place in a buffer copy.
const PLACEMENT: u64 = 512;

/// A texel format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TexelFormat {
    /// One 32-bit float.
    R32Float,
    /// One 32-bit unsigned integer.
    R32Uint,
    /// One 32-bit signed integer.
    R32Sint,
    /// Two 32-bit unsigned integers, which 64-bit atomics see as one.
    Rg32Uint,
    /// Four 8-bit channels read as 0 to 1.
    Rgba8Unorm,
    /// One 16-bit float.
    R16Float,
    /// Two 16-bit floats.
    Rg16Float,
    /// Four 16-bit floats.
    Rgba16Float,
    /// Four 32-bit floats.
    Rgba32Float,
    /// Four 32-bit unsigned integers.
    Rgba32Uint,
    /// Red and green as 11-bit floats and blue as a 10-bit one, none
    /// signed.
    R11g11b10Float,
}

impl TexelFormat {
    /// The DXGI format.
    pub(crate) const fn dxgi(self) -> DXGI_FORMAT {
        match self {
            Self::R32Float => DXGI_FORMAT_R32_FLOAT,
            Self::R32Uint => DXGI_FORMAT_R32_UINT,
            Self::R32Sint => DXGI_FORMAT_R32_SINT,
            Self::Rg32Uint => DXGI_FORMAT_R32G32_UINT,
            Self::Rgba8Unorm => DXGI_FORMAT_R8G8B8A8_UNORM,
            Self::R16Float => DXGI_FORMAT_R16_FLOAT,
            Self::Rg16Float => DXGI_FORMAT_R16G16_FLOAT,
            Self::Rgba16Float => DXGI_FORMAT_R16G16B16A16_FLOAT,
            Self::Rgba32Float => DXGI_FORMAT_R32G32B32A32_FLOAT,
            Self::Rgba32Uint => DXGI_FORMAT_R32G32B32A32_UINT,
            Self::R11g11b10Float => DXGI_FORMAT_R11G11B10_FLOAT,
        }
    }

    /// Bytes per texel.
    pub const fn bytes(self) -> u32 {
        match self {
            Self::R32Float
            | Self::R32Uint
            | Self::R32Sint
            | Self::Rgba8Unorm
            | Self::Rg16Float
            | Self::R11g11b10Float => 4,
            Self::R16Float => 2,
            Self::Rg32Uint | Self::Rgba16Float => 8,
            Self::Rgba32Float | Self::Rgba32Uint => 16,
        }
    }
}

/// How a texture's layers lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// Two-dimensional layers.
    Planes,
    /// A volume's slices.
    Volume,
    /// One-dimensional rows.
    Rows,
}

/// An array of two-dimensional layers, of one level or more, a volume of
/// slices, or an array of rows.
#[derive(Debug)]
pub struct Texture {
    /// The resource.
    resource: ID3D12Resource,
    /// Its texel format.
    format: TexelFormat,
    /// Texels per row.
    width: u32,
    /// Rows per layer.
    height: u32,
    /// Layers, or a volume's slices.
    layers: u32,
    /// Levels, each half the size of the one before.
    levels: u32,
    /// Whether its layers are a volume's slices, one subresource a level.
    volume: bool,
}

impl Texture {
    /// A texture of `layers` layers of `width` by `height` texels, which
    /// programs read and, when `unordered`, write.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime refuses the texture.
    pub fn new(gpu: &Gpu, format: TexelFormat, size: [u32; 3], unordered: bool) -> D3dResult<Self> {
        Self::with_levels(gpu, format, size, 1, unordered)
    }

    /// A texture of `layers` layers of `levels` levels, the first `width`
    /// by `height` texels and each next half the one before, which programs
    /// read and, when `unordered`, write.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime refuses the texture.
    pub fn with_levels(
        gpu: &Gpu,
        format: TexelFormat,
        size: [u32; 3],
        levels: u32,
        unordered: bool,
    ) -> D3dResult<Self> {
        Self::made(
            gpu,
            format,
            (size, levels),
            flags(unordered),
            Layout::Planes,
        )
    }

    /// A texture of one layer and one level of `width` by `height` texels,
    /// which pixel programs draw into.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime refuses the texture.
    pub(crate) fn target(
        gpu: &Gpu,
        format: TexelFormat,
        [width, height]: [u32; 2],
    ) -> D3dResult<Self> {
        Self::made(
            gpu,
            format,
            ([width, height, 1], 1),
            D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            Layout::Planes,
        )
    }

    /// A volume of `depth` slices of `width` by `height` texels and one
    /// level, which programs read and, when `unordered`, write.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime refuses the texture.
    pub fn volume(
        gpu: &Gpu,
        format: TexelFormat,
        size: [u32; 3],
        unordered: bool,
    ) -> D3dResult<Self> {
        Self::made(gpu, format, (size, 1), flags(unordered), Layout::Volume)
    }

    /// An array of `layers` rows of `width` texels each, one-dimensional,
    /// of one level, which programs read and, when `unordered`, write.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime refuses the texture.
    pub fn rows(
        gpu: &Gpu,
        format: TexelFormat,
        width: u32,
        layers: u32,
        unordered: bool,
    ) -> D3dResult<Self> {
        Self::made(
            gpu,
            format,
            ([width, 1, layers], 1),
            flags(unordered),
            Layout::Rows,
        )
    }

    /// A texture of `levels` levels whose first is `width` by `height`
    /// texels by `layers` layers lying as `layout` says, made with `flags`.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime refuses the texture.
    fn made(
        gpu: &Gpu,
        format: TexelFormat,
        ([width, height, layers], levels): ([u32; 3], u32),
        flags: D3D12_RESOURCE_FLAGS,
        layout: Layout,
    ) -> D3dResult<Self> {
        let properties = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: match layout {
                Layout::Planes => D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Layout::Volume => D3D12_RESOURCE_DIMENSION_TEXTURE3D,
                Layout::Rows => D3D12_RESOURCE_DIMENSION_TEXTURE1D,
            },
            Alignment: 0,
            Width: u64::from(width),
            Height: height,
            DepthOrArraySize: u16::try_from(layers).map_err(|_| D3dError::Range("layers"))?,
            MipLevels: u16::try_from(levels).map_err(|_| D3dError::Range("levels"))?,
            Format: format.dxgi(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: flags,
        };
        let mut resource: Option<ID3D12Resource> = None;
        check("CreateCommittedResource", unsafe {
            gpu.device().CreateCommittedResource(
                &raw const properties,
                D3D12_HEAP_FLAG_NONE,
                &raw const desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &raw mut resource,
            )
        })?;
        Ok(Self {
            resource: resource.ok_or(D3dError::Range("texture"))?,
            format,
            width,
            height,
            layers,
            levels,
            volume: layout == Layout::Volume,
        })
    }

    /// Its texel format.
    pub fn format(&self) -> TexelFormat {
        self.format
    }

    /// Its layers.
    pub fn layers(&self) -> u32 {
        self.layers
    }

    /// Its levels.
    pub fn levels(&self) -> u32 {
        self.levels
    }

    /// The resource.
    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// Where each layer of level `level` sits in a buffer copy, a volume's
    /// slices together, and the buffer's size.
    fn footprints(&self, gpu: &Gpu, level: u32) -> (Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>, u64) {
        let desc = unsafe { self.resource.GetDesc() };
        let subresources = if self.volume { 1 } else { self.layers };
        let mut layouts = Vec::with_capacity(subresources as usize);
        let mut total = 0;
        for layer in 0..subresources {
            let mut layout = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut size = 0;
            unsafe {
                gpu.device().GetCopyableFootprints(
                    &raw const desc,
                    level + layer * self.levels,
                    1,
                    total,
                    Some(&raw mut layout),
                    None,
                    None,
                    Some(&raw mut size),
                );
            }
            layouts.push(layout);
            total = (layout.Offset + size).next_multiple_of(PLACEMENT);
        }
        (layouts, total)
    }

    /// Texels across a row of level `level`.
    fn level_width(&self, level: u32) -> u32 {
        (self.width >> level).max(1)
    }

    /// Rows of level `level`.
    fn level_height(&self, level: u32) -> u32 {
        (self.height >> level).max(1)
    }

    /// Bytes in one tightly packed row of level `level`.
    fn row_bytes(&self, level: u32) -> usize {
        (self.level_width(level) * self.format.bytes()) as usize
    }

    /// Copies `texels`, rows packed tightly and layers in order, into the
    /// texture.
    ///
    /// # Errors
    ///
    /// Returns an error when the staging buffer or the copy fails, or
    /// [`D3dError::Range`] when `texels` is not the texture's size.
    pub fn upload(&self, gpu: &mut Gpu, texels: &[u8]) -> D3dResult<()> {
        self.upload_level(gpu, 0, texels)
    }

    /// Copies `texels`, rows packed tightly and layers in order, into
    /// level `level` of the texture.
    ///
    /// # Errors
    ///
    /// Returns an error when the staging buffer or the copy fails, or
    /// [`D3dError::Range`] when `texels` is not the level's size.
    pub fn upload_level(&self, gpu: &mut Gpu, level: u32, texels: &[u8]) -> D3dResult<()> {
        let row = self.row_bytes(level);
        let height = self.level_height(level);
        let rows = (height * self.layers) as usize;
        if level >= self.levels || texels.len() != row * rows {
            return Err(D3dError::Range("texel data"));
        }
        let (layouts, total) = self.footprints(gpu, level);
        let staging = Buffer::committed(gpu, MemoryKind::Upload, total, false)?;
        let per_layout = if self.volume { rows } else { height as usize };
        for (layout, layer) in layouts.iter().zip(texels.chunks(row * per_layout)) {
            for (line, bytes) in (0_u64..).zip(layer.chunks(row)) {
                let offset = layout.Offset + line * u64::from(layout.Footprint.RowPitch);
                let offset = usize::try_from(offset).map_err(|_| D3dError::Range("offset"))?;
                if !staging.write(offset, bytes) {
                    return Err(D3dError::Range("staging"));
                }
            }
        }
        gpu.run(|commands| {
            for (layout, layer) in layouts.iter().zip(0_u32..) {
                commands.copy_region(
                    subresource(&self.resource, level + layer * self.levels),
                    placed(staging.resource(), *layout),
                );
            }
        })
    }

    /// The texels, rows packed tightly and layers in order.
    ///
    /// # Errors
    ///
    /// Returns an error when the read-back buffer or the copy fails.
    pub fn download(&self, gpu: &mut Gpu) -> D3dResult<Vec<u8>> {
        let (layouts, total) = self.footprints(gpu, 0);
        let readback = Buffer::committed(gpu, MemoryKind::Readback, total, false)?;
        gpu.run(|commands| {
            for (layout, layer) in layouts.iter().zip(0_u32..) {
                commands.copy_region(
                    placed(readback.resource(), *layout),
                    subresource(&self.resource, layer * self.levels),
                );
            }
        })?;
        let row = self.row_bytes(0);
        let mut texels = vec![0; row * (self.height * self.layers) as usize];
        let mut lines = texels.chunks_mut(row);
        let per_layout = if self.volume {
            self.height * self.layers
        } else {
            self.height
        };
        for layout in &layouts {
            for line in 0..u64::from(per_layout) {
                let offset = layout.Offset + line * u64::from(layout.Footprint.RowPitch);
                let offset = usize::try_from(offset).map_err(|_| D3dError::Range("offset"))?;
                let out = lines.next().ok_or(D3dError::Range("texels"))?;
                if !readback.read(offset, out) {
                    return Err(D3dError::Range("read back"));
                }
            }
        }
        Ok(texels)
    }
}

/// The flags of a texture programs read and, when `unordered`, write.
fn flags(unordered: bool) -> D3D12_RESOURCE_FLAGS {
    if unordered {
        D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
    } else {
        D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS | D3D12_RESOURCE_FLAG_NONE
    }
}

/// The copy location of subresource `index` of `resource`.
fn subresource(resource: &ID3D12Resource, index: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    }
}

/// The copy location of a layer laid out as `layout` in buffer `resource`.
fn placed(
    resource: &ID3D12Resource,
    layout: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: layout,
        },
    }
}
