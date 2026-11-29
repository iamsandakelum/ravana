//! Textures of one level: arrays of two-dimensional layers, a cube's six
//! faces among them, filled and read back through buffers.

use std::mem::ManuallyDrop;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32_FLOAT,
    DXGI_FORMAT_R32_SINT, DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32_UINT,
    DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_SAMPLE_DESC,
};

use crate::error::check;
use crate::{Buffer, D3dError, D3dResult, Gpu, MemoryKind};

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
    /// Four 16-bit floats.
    Rgba16Float,
    /// Four 32-bit floats.
    Rgba32Float,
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
            Self::Rgba16Float => DXGI_FORMAT_R16G16B16A16_FLOAT,
            Self::Rgba32Float => DXGI_FORMAT_R32G32B32A32_FLOAT,
        }
    }

    /// Bytes per texel.
    pub const fn bytes(self) -> u32 {
        match self {
            Self::R32Float | Self::R32Uint | Self::R32Sint | Self::Rgba8Unorm => 4,
            Self::Rg32Uint | Self::Rgba16Float => 8,
            Self::Rgba32Float => 16,
        }
    }
}

/// An array of two-dimensional layers of one level.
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
    /// Layers.
    layers: u32,
}

impl Texture {
    /// A texture of `layers` layers of `width` by `height` texels, which
    /// programs read and, when `unordered`, write.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime refuses the texture.
    pub fn new(
        gpu: &Gpu,
        format: TexelFormat,
        [width, height, layers]: [u32; 3],
        unordered: bool,
    ) -> D3dResult<Self> {
        let properties = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let flags = if unordered {
            D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS
                | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        } else {
            D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS | D3D12_RESOURCE_FLAG_NONE
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: u64::from(width),
            Height: height,
            DepthOrArraySize: u16::try_from(layers).map_err(|_| D3dError::Range("layers"))?,
            MipLevels: 1,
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

    /// The resource.
    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// Where each layer sits in a buffer copy, and the buffer's size.
    fn footprints(&self, gpu: &Gpu) -> (Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>, u64) {
        let desc = unsafe { self.resource.GetDesc() };
        let count = self.layers as usize;
        let mut layouts = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); count];
        let mut total = 0;
        unsafe {
            gpu.device().GetCopyableFootprints(
                &raw const desc,
                0,
                self.layers,
                0,
                Some(layouts.as_mut_ptr()),
                None,
                None,
                Some(&raw mut total),
            );
        }
        (layouts, total)
    }

    /// Bytes in one tightly packed row.
    fn row_bytes(&self) -> usize {
        (self.width * self.format.bytes()) as usize
    }

    /// Copies `texels`, rows packed tightly and layers in order, into the
    /// texture.
    ///
    /// # Errors
    ///
    /// Returns an error when the staging buffer or the copy fails, or
    /// [`D3dError::Range`] when `texels` is not the texture's size.
    pub fn upload(&self, gpu: &mut Gpu, texels: &[u8]) -> D3dResult<()> {
        let row = self.row_bytes();
        let rows = (self.height * self.layers) as usize;
        if texels.len() != row * rows {
            return Err(D3dError::Range("texel data"));
        }
        let (layouts, total) = self.footprints(gpu);
        let staging = Buffer::committed(gpu, MemoryKind::Upload, total, false)?;
        for (layout, layer) in layouts
            .iter()
            .zip(texels.chunks(row * self.height as usize))
        {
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
                    subresource(&self.resource, layer),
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
        let (layouts, total) = self.footprints(gpu);
        let readback = Buffer::committed(gpu, MemoryKind::Readback, total, false)?;
        gpu.run(|commands| {
            for (layout, layer) in layouts.iter().zip(0_u32..) {
                commands.copy_region(
                    placed(readback.resource(), *layout),
                    subresource(&self.resource, layer),
                );
            }
        })?;
        let row = self.row_bytes();
        let mut texels = vec![0; row * (self.height * self.layers) as usize];
        let mut lines = texels.chunks_mut(row);
        for layout in &layouts {
            for line in 0..u64::from(self.height) {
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

/// The copy location of layer `layer` of `resource`.
fn subresource(resource: &ID3D12Resource, layer: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: layer,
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
