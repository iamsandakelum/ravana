//! Ravana's own textures for frame generation's inputs, made like the
//! game's on the host device while generation runs: three pairs for the
//! depth and motion vectors an upscaling read, copied in the game's list
//! right after it as the game may write them again before its present,
//! and two for the frame as it stood before the game laid its interface
//! over it. A set is made again when what it copies changes shape; the
//! pairs rest read by shaders and the frames as copy destinations, the
//! states they are tagged in.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATES, ID3D12Device,
    ID3D12Resource,
};

use crate::list::host::HostList;
use crate::output::draw::transition;
use crate::resource::copies::PcTexture;

/// The state the depth's and motion vectors' copies rest in: read by
/// shaders other than pixel ones, as frame generation reads them.
pub(crate) const INPUT_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

/// The state the frames without the interface rest in: copied into.
pub(crate) const FRAME_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;

/// The pairs of input copies, used in turn: a present tags one while the
/// lists of the frames after it may already have copied into the others.
pub(crate) const PAIRS: usize = 3;

/// The frames without the interface, used in turn.
pub(crate) const FRAMES: usize = 2;

/// What a texture is made after: its width, height, format and the flags
/// it keeps.
type Shape = (u64, u32, i32, i32);

/// A set of textures made after one shape each, used in turn.
#[derive(Debug)]
struct Set<const N: usize> {
    /// The shapes they were made after.
    made_for: Vec<Shape>,
    /// The textures, one group of them for each turn.
    turns: Vec<Vec<ID3D12Resource>>,
    /// The turn the next copy takes.
    next: usize,
}

/// The pairs of input copies, once made.
static INPUTS: Mutex<Option<Set<PAIRS>>> = Mutex::new(None);

/// The frames without the interface, once made.
static FRAMES_KEPT: Mutex<Option<Set<FRAMES>>> = Mutex::new(None);

/// Whether a texture that could not be made was said.
static UNMADE_SAID: AtomicBool = AtomicBool::new(false);

/// The shape `texture` is made after: one level and slice, one sample,
/// only the depth flag kept, as a copy is written by copies and read by
/// frame generation alone.
fn shape(texture: &ID3D12Resource) -> Option<Shape> {
    let made = unsafe { texture.GetDesc() };
    let plain = made.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && made.DepthOrArraySize == 1
        && made.MipLevels == 1
        && made.SampleDesc.Count == 1;
    plain.then_some((
        made.Width,
        made.Height,
        made.Format.0,
        made.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0,
    ))
}

/// A texture of `shape` on `device`, resting in `state`, named for crash
/// reports by `name`; none, said once, when the device refuses it.
fn made(
    device: &ID3D12Device,
    shape: Shape,
    state: D3D12_RESOURCE_STATES,
    name: &'static str,
) -> Option<ID3D12Resource> {
    let (width, height, format, flags) = shape;
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: width,
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(format),
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAGS(flags),
        ..Default::default()
    };
    let mut texture: Option<ID3D12Resource> = None;
    let result = unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            state,
            None,
            &raw mut texture,
        )
    };
    match (result, texture) {
        (Ok(()), Some(texture)) => {
            crate::removal::name(&texture, || String::from(name));
            Some(texture)
        }
        (result, _) => {
            if !UNMADE_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", width, height, format, error = ?result.err(), "DLSS Frame Generation has no texture for {name}; the game's own is tagged as it stands");
            }
            None
        }
    }
}

/// The textures of `set`'s next turn for `shapes`, the set made again on
/// `device` when its shapes differ, each resting in `state` and named by
/// `name`; none when a texture cannot be made.
fn next_turn<const N: usize>(
    set: &mut Option<Set<N>>,
    device: &ID3D12Device,
    shapes: &[Shape],
    (state, name): (D3D12_RESOURCE_STATES, &'static str),
) -> Option<Vec<ID3D12Resource>> {
    if set.as_ref().is_none_or(|set| set.made_for != shapes) {
        let mut turns = Vec::with_capacity(N);
        for _ in 0..N {
            let group: Option<Vec<ID3D12Resource>> = shapes
                .iter()
                .map(|&shape| made(device, shape, state, name))
                .collect();
            turns.push(group?);
        }
        *set = Some(Set {
            made_for: shapes.to_vec(),
            turns,
            next: 0,
        });
    }
    let set = set.as_mut()?;
    let turn = set.turns.get(set.next % N)?.clone();
    set.next = (set.next + 1) % N;
    Some(turn)
}

/// Records into `list` a copy of each of `sources`, each the game's
/// texture's copy with the state the upscaling was told it is in, into
/// the next pair of Ravana's: a copy the list moves taken to a copy's
/// source and back, a laid one copied in the layout the list took it to
/// for Ravana's work. The pair, which rests in [`INPUT_REST`]; none when a
/// texture cannot be made or copied.
pub(crate) fn copy_inputs(
    list: &mut HostList,
    sources: [(&Arc<PcTexture>, u32); 2],
) -> Option<[ID3D12Resource; 2]> {
    let host = crate::host::made()?;
    let shapes = [
        shape(sources[0].0.texture())?,
        shape(sources[1].0.texture())?,
    ];
    let turn = next_turn(
        &mut INPUTS.lock().unwrap_or_else(PoisonError::into_inner),
        host.device(),
        &shapes,
        (
            INPUT_REST,
            "a copy of frame generation's depth or motion vectors",
        ),
    )?;
    let [depth, motion] = <[ID3D12Resource; 2]>::try_from(turn).ok()?;
    for ((source, told), into) in sources.into_iter().zip([&depth, &motion]) {
        copy_into(list, (source, told), into, INPUT_REST);
        list.keep_alive(Arc::new(into.clone()));
    }
    Some([depth, motion])
}

/// Records into `list` a copy of the frame `source`, a render target of
/// the game's in the list's state `drawn`, into the next of Ravana's
/// frames without the interface: the copy taken to a copy's source and
/// back, or for a laid one to a layout holding the copy and back. The
/// frame copied into, which rests in [`FRAME_REST`]; none when it cannot
/// be made.
pub(crate) fn copy_frame(
    list: &mut HostList,
    source: &Arc<PcTexture>,
    drawn: u32,
) -> Option<ID3D12Resource> {
    let host = crate::host::made()?;
    let shapes = [shape(source.texture())?];
    let turn = next_turn(
        &mut FRAMES_KEPT.lock().unwrap_or_else(PoisonError::into_inner),
        host.device(),
        &shapes,
        (FRAME_REST, "a copy of the frame without its interface"),
    )?;
    let frame = turn.into_iter().next()?;
    if source.by_title() {
        list.use_laid(
            source,
            crate::list::barrier::laid::ACCESS_COPY_SOURCE,
            crate::list::barrier::laid::own::Own::Frame,
        );
        unsafe { list.list().CopyResource(&frame, source.texture()) };
        list.hand_back();
    } else {
        copy_into(list, (source, drawn), &frame, FRAME_REST);
    }
    list.keep_alive(Arc::new(frame.clone()));
    Some(frame)
}

/// Records into `list` a copy of `source`, the list having it in `told`,
/// into `into`, which rests in `rest`: the source taken to a copy's source
/// and back where the list moves it, copied as it lies where it is laid.
fn copy_into(
    list: &mut HostList,
    (source, told): (&Arc<PcTexture>, u32),
    into: &ID3D12Resource,
    rest: D3D12_RESOURCE_STATES,
) {
    let moved = !source.by_title();
    let reading = u32::try_from(D3D12_RESOURCE_STATE_COPY_SOURCE.0).unwrap_or(0);
    if moved {
        list.want(source, reading);
    }
    let written = rest != D3D12_RESOURCE_STATE_COPY_DEST;
    if written {
        let barrier = transition(into, rest, D3D12_RESOURCE_STATE_COPY_DEST);
        unsafe { list.list().ResourceBarrier(&[barrier]) };
    }
    unsafe { list.list().CopyResource(into, source.texture()) };
    if written {
        let barrier = transition(into, D3D12_RESOURCE_STATE_COPY_DEST, rest);
        unsafe { list.list().ResourceBarrier(&[barrier]) };
    }
    if moved {
        list.want(source, told);
    }
}

/// Lets go of every texture made: frame generation stopped running.
pub(crate) fn let_go() {
    *INPUTS.lock().unwrap_or_else(PoisonError::into_inner) = None;
    *FRAMES_KEPT.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// A frame without the interface `size` wide and high on `device`, made as
/// the copies are, for the tests.
#[cfg(test)]
pub(crate) fn frame_for_tests(device: &ID3D12Device, size: (u32, u32)) -> ID3D12Resource {
    made(
        device,
        (u64::from(size.0), size.1, 28, 0),
        FRAME_REST,
        "a frame of the test's",
    )
    .unwrap()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::PoisonError;

    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ID3D12Resource,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
    };
    use windows::core::Interface;

    use super::{INPUT_REST, PAIRS, Set, made, next_turn, shape};
    use crate::host::Host;

    /// Windows' software adapter, then the card where there is one.
    pub(crate) fn adapters() -> Vec<IDXGIAdapter1> {
        let factory: IDXGIFactory4 =
            unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
        let mut adapters = vec![unsafe { factory.EnumWarpAdapter() }.unwrap()];
        if let Some(card) = crate::adapter::chosen() {
            adapters.push(card.adapter);
        }
        adapters
    }

    /// A texture standing for one of the game's: `size`, DXGI `format`
    /// and `flags`.
    fn game_texture(host: &Host, size: (u32, u32), format: i32, flags: i32) -> ID3D12Resource {
        made(
            host.device(),
            (u64::from(size.0), size.1, format, flags),
            INPUT_REST,
            "a texture of the test's",
        )
        .unwrap()
    }

    /// On WARP and the card, the copies of depth and motion vectors are
    /// made after the game's textures, a depth one keeping its depth flag
    /// and the others' dropped, three pairs taken in turn and made again
    /// when what they copy changes shape.
    #[test]
    fn copies_take_turns_in_the_shapes_they_copy() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for adapter in adapters() {
            let host = Host::on(Some(&adapter)).unwrap();
            let depth = game_texture(
                &host,
                (148, 83),
                39,
                D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0,
            );
            let motion = game_texture(
                &host,
                (148, 83),
                34,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0
                    | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0,
            );
            let shapes = [shape(&depth).unwrap(), shape(&motion).unwrap()];
            assert_eq!(
                shapes,
                [
                    (148, 83, 39, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0),
                    (148, 83, 34, 0)
                ]
            );
            let mut set: Option<Set<PAIRS>> = None;
            let name = (INPUT_REST, "a copy of the test's");
            let turns: Vec<Vec<ID3D12Resource>> = (0..=PAIRS)
                .map(|_| next_turn(&mut set, host.device(), &shapes, name).unwrap())
                .collect();
            let raw = |turn: &Vec<ID3D12Resource>| turn[0].as_raw();
            assert_ne!(raw(&turns[0]), raw(&turns[1]));
            assert_ne!(raw(&turns[1]), raw(&turns[2]));
            assert_eq!(raw(&turns[0]), raw(&turns[PAIRS]), "the first pair again");
            assert_eq!(shape(&turns[0][0]), Some(shapes[0]));
            assert_eq!(shape(&turns[0][1]), Some(shapes[1]));
            let wider = [(296, 166, 39, shapes[0].3), shapes[1]];
            let again = next_turn(&mut set, host.device(), &wider, name).unwrap();
            assert_eq!(shape(&again[0]), Some(wider[0]));
            assert!(turns.iter().all(|turn| raw(turn) != again[0].as_raw()));
        }
    }
}
