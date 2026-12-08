//! A present's picture recorded into the back buffer (spec 04 3.11.3
//! steps 12 to 14): one plane copied whole when it is the screen's size,
//! else drawn scaled or copied at its own size into its place on a black
//! screen; two planes drawn together, the interface at its own shape
//! where it has another than the picture's. The planes are left in the
//! states they came in; the back buffer goes from the present state to
//! copy destination, and [`finish`] takes it back.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BOX, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_BARRIER_FLAG_NONE,
    D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATES,
    D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ID3D12GraphicsCommandList, ID3D12Resource,
};

use super::composer::{Composer, Over, Read};
use super::fit::{Place, within};
use super::places::Checked;
use super::plan::{Path, Plan};

/// Opaque black, the screen around a picture.
pub const OPAQUE_BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// Whether two planes drawn together were said.
static COMPOSED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether an interface plane drawn at its own shape was said.
static OWN_SHAPE_SAID: AtomicBool = AtomicBool::new(false);

/// Whether planes drawn each from its part into its place were said.
static PLACED_SAID: AtomicBool = AtomicBool::new(false);

/// A texture a present shows: its PC resource, the state it is in and is
/// left in, and its width and height.
#[derive(Debug, Clone)]
pub struct Shown {
    /// The resource.
    pub resource: ID3D12Resource,
    /// The state it is in.
    pub state: D3D12_RESOURCE_STATES,
    /// Its width and height.
    pub size: (u32, u32),
}

/// The back buffer a present draws into, in the present state, and a
/// render-target view of it.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    /// The buffer.
    pub resource: &'a ID3D12Resource,
    /// Its render-target view.
    pub view: D3D12_CPU_DESCRIPTOR_HANDLE,
}

/// A barrier moving all of `resource` from `before` to `after`; it holds
/// no reference of its own to the resource.
pub fn transition(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe {
                    std::mem::transmute_copy::<ID3D12Resource, ManuallyDrop<Option<ID3D12Resource>>>(
                        resource,
                    )
                },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// The location of `resource`'s first subresource; it holds no reference
/// of its own to the resource.
fn first_subresource(resource: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe {
            std::mem::transmute_copy::<ID3D12Resource, ManuallyDrop<Option<ID3D12Resource>>>(
                resource,
            )
        },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    }
}

/// Records into `list` the one-plane copy `plan` says of `base` into
/// `target`: whole as it is, or at its own size into the place with the
/// rest black. Other paths need the composer and record nothing here; the
/// answer says whether something was recorded.
pub fn record(
    list: &ID3D12GraphicsCommandList,
    plan: &Plan,
    base: &Shown,
    target: Target<'_>,
) -> bool {
    let source_moves = base.state != D3D12_RESOURCE_STATE_COPY_SOURCE;
    let into_source = transition(&base.resource, base.state, D3D12_RESOURCE_STATE_COPY_SOURCE);
    match plan.path {
        Path::Whole => {
            let mut barriers = vec![transition(
                target.resource,
                D3D12_RESOURCE_STATE_PRESENT,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )];
            if source_moves {
                barriers.push(into_source);
            }
            unsafe { list.ResourceBarrier(&barriers) };
            unsafe { list.CopyResource(target.resource, &base.resource) };
        }
        Path::AtOwnSize => {
            let mut barriers = vec![transition(
                target.resource,
                D3D12_RESOURCE_STATE_PRESENT,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            )];
            if source_moves {
                barriers.push(into_source);
            }
            let source = D3D12_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: base.size.0.min(plan.screen.0),
                bottom: base.size.1.min(plan.screen.1),
                back: 1,
            };
            let into_copy = transition(
                target.resource,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            let (destination, from) = (
                first_subresource(target.resource),
                first_subresource(&base.resource),
            );
            unsafe { list.ResourceBarrier(&barriers) };
            unsafe { list.ClearRenderTargetView(target.view, &OPAQUE_BLACK, None) };
            unsafe { list.ResourceBarrier(&[into_copy]) };
            unsafe {
                list.CopyTextureRegion(
                    &raw const destination,
                    plan.place.left,
                    plan.place.top,
                    0,
                    &raw const from,
                    Some(&raw const source),
                );
            };
        }
        Path::Composed | Path::Scaled => return false,
    }
    if source_moves {
        unsafe {
            list.ResourceBarrier(&[transition(
                &base.resource,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                base.state,
            )]);
        }
    }
    true
}

/// Records into `list` the back buffer's move from copy destination back
/// to the present state, once nothing else draws into it.
pub fn finish(list: &ID3D12GraphicsCommandList, target: Target<'_>) {
    unsafe {
        list.ResourceBarrier(&[transition(
            target.resource,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_PRESENT,
        )]);
    }
}

/// Records into `list` the base drawn scaled into its place by `composer`
/// (spec 04 3.11.3 step 13.3) for present slot `slot`, read in `format`:
/// the base readable by pixel shaders, the back buffer cleared to black
/// and drawn into, then the base back in its state and the back buffer
/// left a copy destination. A draw that cannot be recorded leaves the
/// frame black.
pub fn record_scaled(
    list: &ID3D12GraphicsCommandList,
    plan: &Plan,
    (base, format): (&Shown, u32),
    target: Target<'_>,
    (composer, slot): (&mut Composer, usize),
) {
    let moves = base.state != D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
    let mut before = vec![transition(
        target.resource,
        D3D12_RESOURCE_STATE_PRESENT,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
    )];
    let mut after = vec![transition(
        target.resource,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
        D3D12_RESOURCE_STATE_COPY_DEST,
    )];
    if moves {
        before.push(transition(
            &base.resource,
            base.state,
            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
        ));
        after.push(transition(
            &base.resource,
            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            base.state,
        ));
    }
    unsafe { list.ResourceBarrier(&before) };
    unsafe { list.ClearRenderTargetView(target.view, &OPAQUE_BLACK, None) };
    let read = Read {
        texture: &base.resource,
        format,
    };
    if let Err(error) = composer.record(list, slot, (read, None), target.view, plan.place) {
        tracing::warn!(target: "host", %error, "the scaled picture was not recorded; this frame stays black");
    }
    unsafe { list.ResourceBarrier(&after) };
}

/// Records into `list` the base and the interface plane over it drawn
/// together by `composer` at the plan's place (spec 04 3.11.3 step 12)
/// for present slot `slot`, each read in its format, the interface at its
/// own shape centred in that place where it has another than the base's,
/// and each from the part of its texture into the part of the place its
/// checked rectangles `checked` name where they name any: both readable by
/// pixel shaders, the back buffer drawn into, cleared to black first
/// unless the picture fills it, then both planes back in their states and
/// the back buffer left a copy destination. The first time, the first
/// time the interface has a place of its own and the first time planes
/// are placed apart are said.
pub fn record_composed(
    list: &ID3D12GraphicsCommandList,
    plan: &Plan,
    [(base, base_format), (interface, interface_format)]: [(&Shown, u32); 2],
    target: Target<'_>,
    (composer, slot): (&mut Composer, usize),
    checked: [Checked; 2],
) {
    let mut before = vec![transition(
        target.resource,
        D3D12_RESOURCE_STATE_PRESENT,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
    )];
    let mut after = vec![transition(
        target.resource,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
        D3D12_RESOURCE_STATE_COPY_DEST,
    )];
    for plane in [base, interface] {
        if plane.state != D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE {
            before.push(transition(
                &plane.resource,
                plane.state,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            ));
            after.push(transition(
                &plane.resource,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                plane.state,
            ));
        }
    }
    let place = plan.place;
    let fills =
        (place.left, place.top, place.width, place.height) == (0, 0, plan.screen.0, plan.screen.1);
    unsafe { list.ResourceBarrier(&before) };
    if !fills {
        unsafe { list.ClearRenderTargetView(target.view, &OPAQUE_BLACK, None) };
    }
    let own = within(interface.size, place);
    let over = lying(checked, [base.size, interface.size], place);
    if let Over::Placed([scene_drawn, interface_drawn]) = over
        && !PLACED_SAID.swap(true, Ordering::Relaxed)
    {
        tracing::info!(
            target: "host",
            scene_part = ?scene_drawn.from,
            scene_place = ?scene_drawn.to,
            interface_part = ?interface_drawn.from,
            interface_place = ?interface_drawn.to,
            "the planes are drawn each from the part of its texture the title names into its place (RAVANA_PLANE_PLACES)"
        );
    }
    if own != place && !OWN_SHAPE_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(
            target: "host",
            scene = ?base.size,
            interface = ?interface.size,
            left = own.left,
            top = own.top,
            width = own.width,
            height = own.height,
            "the interface plane has another shape than the scene's: it is drawn at its own, centred over the scene"
        );
    }
    let planes = (
        Read {
            texture: &base.resource,
            format: base_format,
        },
        Some((
            Read {
                texture: &interface.resource,
                format: interface_format,
            },
            over,
        )),
    );
    match composer.record(list, slot, planes, target.view, place) {
        Ok(()) if !COMPOSED_SAID.swap(true, Ordering::Relaxed) => {
            tracing::info!(target: "host", "two planes are drawn together");
        }
        Ok(()) => {}
        Err(error) => {
            tracing::warn!(target: "host", %error, "the planes were not drawn together; this frame stays black");
        }
    }
    unsafe { list.ResourceBarrier(&after) };
}

/// How an interface plane lies over a scene at `place`, given the planes'
/// checked rectangles and their textures' sizes, the scene's first: each
/// from its part into its place where either names one, the interface
/// without a destination at its own shape within `place`; else at its own
/// shape where that differs from the picture's, and over the whole picture
/// where it does not.
pub fn lying(
    [below, over]: [Checked; 2],
    [scene, interface]: [(u32, u32); 2],
    place: Place,
) -> Over {
    let own = within(interface, place);
    if below.whole() && over.whole() {
        return if own == place {
            Over::Whole
        } else {
            Over::Own(own)
        };
    }
    let interface_place = if over.destination.is_none() {
        own
    } else {
        place
    };
    Over::Placed([
        below.drawn(scene, place),
        over.drawn(interface, interface_place),
    ])
}
