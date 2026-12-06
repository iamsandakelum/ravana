//! The frame without the game's interface the size of the picture's
//! place, for frame generation, where the frame it comes from, the scene
//! plane of two or the copy of a lone picture taken before the game's own
//! interface composite, is drawn scaled into the back buffer: the composer
//! draws it the same way into a texture of the back buffer's format the
//! size of the place, which rests read by pixel shaders, the state it is
//! tagged in, so frame generation reads it beside the picture as it is
//! shown.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET,
    D3D12_RESOURCE_STATES, D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12DescriptorHeap, ID3D12Device,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use super::composer::{Composer, Read};
use super::draw::transition;
use super::fit::Place;

/// The state the frame rests in: read by pixel shaders.
pub const SCENE_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;

/// The frame without the interface at the picture's place: a render
/// target with a view of its own.
#[derive(Debug)]
pub struct Scene {
    /// The texture.
    pub texture: ID3D12Resource,
    /// The heap of its one render-target view.
    views: ID3D12DescriptorHeap,
    /// Its width and height.
    pub size: (u32, u32),
    /// Its format, the back buffer's.
    pub format: u32,
}

impl Scene {
    /// A frame `size` wide and high in `format` on `device`; none where the
    /// device refuses it.
    pub fn made(device: &ID3D12Device, size: (u32, u32), format: u32) -> Option<Self> {
        let properties = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let description = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size.0),
            Height: size.1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT(i32::try_from(format).ok()?),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let mut texture: Option<ID3D12Resource> = None;
        unsafe {
            device.CreateCommittedResource(
                &raw const properties,
                D3D12_HEAP_FLAG_NONE,
                &raw const description,
                SCENE_REST,
                None,
                &raw mut texture,
            )
        }
        .ok()?;
        let texture = texture?;
        crate::removal::name(&texture, || {
            String::from("frame generation's frame without the interface at the picture's place")
        });
        let heap = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: 1,
            ..Default::default()
        };
        let views: ID3D12DescriptorHeap =
            unsafe { device.CreateDescriptorHeap(&raw const heap) }.ok()?;
        unsafe { device.CreateRenderTargetView(&texture, None, view(&views)) };
        Some(Self {
            texture,
            views,
            size,
            format,
        })
    }

    /// Records into `list` the frame `source`, in `state` and read in
    /// `format`, drawn scaled over the whole of this one by `composer` for
    /// slot `slot`: the source readable by pixel shaders and this one drawn
    /// into, then both back in their states. Whether it was recorded.
    pub fn record(
        &self,
        list: &ID3D12GraphicsCommandList,
        (source, state, format): (&ID3D12Resource, D3D12_RESOURCE_STATES, u32),
        (composer, slot): (&mut Composer, usize),
    ) -> bool {
        let mut before = vec![transition(
            &self.texture,
            SCENE_REST,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
        )];
        let mut after = vec![transition(
            &self.texture,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            SCENE_REST,
        )];
        if state != D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE {
            before.push(transition(
                source,
                state,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            ));
            after.push(transition(
                source,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                state,
            ));
        }
        unsafe { list.ResourceBarrier(&before) };
        let whole = Place {
            left: 0,
            top: 0,
            width: self.size.0,
            height: self.size.1,
        };
        let read = Read {
            texture: source,
            format,
        };
        let recorded = composer
            .record(list, slot, (read, None), view(&self.views), whole)
            .is_ok();
        unsafe { list.ResourceBarrier(&after) };
        recorded
    }
}

/// The render-target view `views` holds.
fn view(views: &ID3D12DescriptorHeap) -> D3D12_CPU_DESCRIPTOR_HANDLE {
    unsafe { views.GetCPUDescriptorHandleForHeapStart() }
}
