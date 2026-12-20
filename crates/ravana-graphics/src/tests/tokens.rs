//! Streamed levels held on the card under tokens: the drain's list and the
//! slots of tokens' views, on the card, with values of their own.

use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use ravana_core::graphics::TextureDetail;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_GPU_DESCRIPTOR_HANDLE,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SHADER_BYTECODE, D3D12_SUBRESOURCE_FOOTPRINT,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use super::descriptor::heap;
use crate::descriptor::freed;
use crate::descriptor::heap::{DescriptorHeap, heap_of};
use crate::descriptor::pc::{Held, PcHeap, make_slot_at, rebuild_slot};
use crate::descriptor::record::{self, Named, VIEW_TAG};
use crate::descriptor::write::{placed_resource, shader_resource};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{Buffer, Kind, make};
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, PcTexture, copy_of, transition};
use crate::resource::detail;
use crate::resource::objects::{create_at, token_of};
use crate::resource::placed::description_of;
use crate::resource::tokens::{
    self, Count, Layer, RESTING, Range, TOKEN_BIT, record_ahead, send_from, shape,
};

/// The copy-source state.
const COPY_SOURCE: u32 = 0x800;

/// The description of a 2D texture of 64 by 64 texels, one slice and seven
/// levels in RGBA8, laid out in the library's pick.
pub(super) fn description() -> [u32; 14] {
    let mut words = [0; 14];
    words[0] = 3;
    words[4] = 64;
    words[6] = 64;
    words[7] = 1 | 7 << 16;
    words[8] = 28;
    words[9] = 1;
    words
}

/// `len` bytes telling title level `level` apart.
fn texels(level: u32, len: usize) -> Vec<u8> {
    (0..len)
        .map(|at| {
            let at = u32::try_from(at).unwrap();
            u8::try_from((at * 3 + level * 41) % 253).unwrap()
        })
        .collect()
}

/// The image of the texture of `description`, every level's texels tiled
/// in as [`texels`] gives them.
pub(super) fn image() -> Vec<u8> {
    let layout = shape(&description(), 0).unwrap().layout().clone();
    let mut image = vec![0; usize::try_from(layout.size).unwrap()];
    for level in 0..layout.desc.mips {
        let mip = &layout.mips[usize::try_from(level).unwrap()];
        let row = usize::try_from(mip.width * 4).unwrap();
        let rows = usize::try_from(mip.height).unwrap();
        layout
            .tile(
                &mut image,
                level,
                0,
                &texels(level, row * rows),
                row,
                row * rows,
            )
            .unwrap();
    }
    image
}

/// Where the texture of `description` puts title level `level` in its
/// image: its first byte and the byte past its last.
fn place(level: u32) -> (usize, usize) {
    let layout = shape(&description(), 0).unwrap().layout().clone();
    let mip = &layout.mips[usize::try_from(level).unwrap()];
    let start = usize::try_from(mip.offset).unwrap();
    let bytes = if mip.tail.is_some() {
        1 << layout.block_log2
    } else {
        usize::try_from(mip.pitch * mip.rows * 4).unwrap()
    };
    (start, start + bytes)
}

/// Reads `bytes`, the range's image from `offset`, into `token` of
/// `tokens`, landing whole with upload memory from the host.
pub(super) fn read(tokens: &Layer, token: u64, offset: usize, bytes: &[u8]) {
    let at = tokens.read_into(
        token,
        u64::try_from(offset).unwrap(),
        u64::try_from(bytes.len()).unwrap(),
    );
    let target = std::ptr::with_exposed_provenance_mut::<u8>(at);
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len()) };
    let destination = tokens.destination(at, bytes.len());
    tokens.landed(destination, true);
}

/// Sends what `tokens` queued in a drain on `host`, run at once.
pub(super) fn drain(tokens: &'static Layer, host: &Host) {
    let drained = send_from(tokens, host).unwrap();
    host.run_now(&[drained.command_list()]).unwrap();
    drained.landed(host);
}

/// The tight rows of subresource `index` of `texture`, `width` by `height`
/// texels of four bytes, read back on `host`, the texture moved from its
/// resting states and back.
fn read_back(
    host: &Host,
    texture: &Arc<PcTexture>,
    index: u32,
    (width, height): (u32, u32),
) -> Vec<u8> {
    let pitch = (width * 4).next_multiple_of(256);
    let back = make(host, Kind::ReadBack, u64::from(pitch * height)).unwrap();
    let list = HostList::fresh(host).unwrap();
    transition(list.list(), texture.texture(), RESTING, COPY_SOURCE);
    let target = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(back.resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(28),
                    Width: width,
                    Height: height,
                    Depth: 1,
                    RowPitch: pitch,
                },
            },
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.texture().clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    };
    unsafe {
        list.list()
            .CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None);
    }
    drop(ManuallyDrop::into_inner(target.pResource));
    drop(ManuallyDrop::into_inner(source.pResource));
    transition(list.list(), texture.texture(), COPY_SOURCE, RESTING);
    let mut list = list;
    list.close().unwrap();
    host.run_now(&[list.command_list()]).unwrap();
    let start = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    let bytes = unsafe { std::slice::from_raw_parts(start, usize::try_from(back.size).unwrap()) };
    let row = usize::try_from(width * 4).unwrap();
    let pitch = usize::try_from(pitch).unwrap();
    (0..usize::try_from(height).unwrap())
        .flat_map(|at| bytes[at * pitch..at * pitch + row].to_vec())
        .collect()
}

/// A token's range of `kind` of the test description from `first`.
pub(super) fn range(kind: tokens::Kind, first: u32) -> Range {
    Range {
        kind,
        texinfo: 0x3000,
        class: 2,
        description: description(),
        first,
        size: u64::try_from(image().len()).unwrap(),
        cpu_read: false,
        shifted: false,
        content: None,
    }
}

/// On the card: a drain uploads a token's detiled levels into the texture
/// of its change, and the levels a growth keeps are copied on the card
/// from that texture into the next one; read back, each texture holds the
/// texels its levels were tiled from, and rests in the shader-read states.
#[test]
fn drains_upload_levels_and_copy_those_kept() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let tokens: &'static Layer = Box::leak(Box::new(Layer::new(false)));
    let whole = image();
    let token = tokens.hand_out(&range(tokens::Kind::InPlace, 2));
    let (_, end_2) = place(2);
    read(tokens, token, 0, &whole[..end_2]);
    tokens.issued(token);
    drain(tokens, host);
    let first = tokens.shown(token).unwrap();
    let texture = Arc::clone(first.levels.made().unwrap());
    assert_eq!(texture.state(), RESTING);
    assert_eq!(
        read_back(host, &texture, 0, (16, 16)),
        texels(2, 16 * 16 * 4)
    );
    tokens.set_levels(token, 0);
    let (start_1, _) = place(1);
    let (_, end_0) = place(0);
    read(tokens, token, start_1, &whole[start_1..end_0]);
    tokens.issued(token);
    drain(tokens, host);
    let grown = tokens.shown(token).unwrap();
    assert_eq!(grown.first, 0);
    let texture = Arc::clone(grown.levels.made().unwrap());
    assert_eq!(texture.state(), RESTING);
    assert_eq!(
        read_back(host, &texture, 0, (64, 64)),
        texels(0, 64 * 64 * 4)
    );
    assert_eq!(
        read_back(host, &texture, 2, (16, 16)),
        texels(2, 16 * 16 * 4)
    );
    tokens.release(token);
}

/// On the card, with the texture detail by the card's memory: a streamed
/// texture near the camera on a simulated 8 GB card, its memory as a
/// driver reports one, gets its levels from one below the game's choice,
/// and on a 12 GB card all of them. The band choice takes the card's levels
/// off the band the game's rule gives, the game asks for the levels from
/// one a band below the finest, and the texture the drain makes on the card
/// holds them: from the second level, 32 by 32 texels, on the 8 GB card,
/// and from the first, 64 by 64, on the 12 GB one, each with the texels it
/// was tiled from.
#[test]
fn by_card_memory_takes_a_level_off_an_8_gb_card() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let tokens: &'static Layer = Box::leak(Box::new(Layer::new(false)));
    let whole = image();
    let thresholds = [1.0, 4.0, 16.0];
    for (card, first, side) in [((8 << 30) - (100 << 20), 1, 32), (12_282 << 20, 0, 64)] {
        let below = TextureDetail::ByCard.runs(card).below;
        let band = detail::band(0.25, &thresholds, 1.0, below * detail::QUARTERS);
        let asked = detail::FINEST - band;
        assert_eq!(asked, first, "{} MiB", card >> 20);
        let token = tokens.hand_out(&range(tokens::Kind::InPlace, asked));
        let (_, end) = place(asked);
        read(tokens, token, 0, &whole[..end]);
        tokens.issued(token);
        drain(tokens, host);
        let shown = tokens.shown(token).unwrap();
        assert_eq!(shown.first, asked);
        let texture = Arc::clone(shown.levels.made().unwrap());
        let bytes = usize::try_from(side * side * 4).unwrap();
        assert_eq!(
            read_back(host, &texture, 0, (side, side)),
            texels(asked, bytes),
            "{} MiB",
            card >> 20
        );
        tokens.release(token);
    }
}

/// On the card: ops recorded ahead of the drain go out in its list, ahead
/// of those it records itself, in the order queued: a token's first levels
/// recorded ahead and its growth left to the drain, each texture holds the
/// texels its levels were tiled from and rests in the shader-read states,
/// and the counts tell the ops each way; with nothing queued nothing is
/// recorded ahead.
#[test]
fn ops_recorded_ahead_go_out_in_the_next_drain() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let tokens: &'static Layer = Box::leak(Box::new(Layer::new(false)));
    assert_eq!(record_ahead(tokens, host), 0);
    let whole = image();
    let token = tokens.hand_out(&range(tokens::Kind::InPlace, 2));
    let (_, end_2) = place(2);
    read(tokens, token, 0, &whole[..end_2]);
    tokens.issued(token);
    let ahead = record_ahead(tokens, host);
    assert!(ahead > 0);
    assert_eq!(record_ahead(tokens, host), 0);
    assert_eq!(tokens.count(Count::OpsAhead), u64::try_from(ahead).unwrap());
    tokens.set_levels(token, 0);
    let (start_1, _) = place(1);
    let (_, end_0) = place(0);
    read(tokens, token, start_1, &whole[start_1..end_0]);
    tokens.issued(token);
    drain(tokens, host);
    assert!(tokens.count(Count::OpsAtDrain) > 0);
    assert_eq!(tokens.count(Count::Drains), 1);
    let grown = tokens.shown(token).unwrap();
    assert_eq!(grown.first, 0);
    let texture = Arc::clone(grown.levels.made().unwrap());
    assert_eq!(texture.state(), RESTING);
    assert_eq!(
        read_back(host, &texture, 0, (64, 64)),
        texels(0, 64 * 64 * 4)
    );
    assert_eq!(
        read_back(host, &texture, 2, (16, 16)),
        texels(2, 16 * 16 * 4)
    );
    assert!(send_from(tokens, host).is_none());
    tokens.release(token);
}

/// Tokens of the test's image whose levels are read whole and issued into
/// `tokens`, `count` of them, their ops queued: the tokens.
fn queue_burst(tokens: &Layer, count: usize) -> Vec<u64> {
    let whole = image();
    (0..count)
        .map(|_| {
            let token = tokens.hand_out(&range(tokens::Kind::InPlace, 0));
            read(tokens, token, 0, &whole);
            tokens.issued(token);
            token
        })
        .collect()
}

/// A bench of what a drain costs the submitting thread in a burst of
/// streamed levels: rounds of 64 tokens, three levels each and so 192
/// uploads a drain, as the busiest seconds of play sent about 200 a drain,
/// drained as the submitting thread drains them with nothing recorded
/// ahead, and with the drains' thread's work done first, as it records
/// the ops while they are queued. Prints the median and the 90th
/// percentile of the drain's time on the submitting thread each way.
#[test]
#[ignore = "bench: cargo test --release -p ravana-graphics drains_recorded_ahead_cost -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn drains_recorded_ahead_cost() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let tokens: &'static Layer = Box::leak(Box::new(Layer::new(false)));
    let mut spans = [Vec::new(), Vec::new()];
    for round in 0..40 {
        let ahead = round % 2 == 1;
        let burst = queue_burst(tokens, 64);
        if ahead {
            while record_ahead(tokens, host) > 0 {}
        }
        let began = std::time::Instant::now();
        let drained = send_from(tokens, host).unwrap();
        spans[usize::from(ahead)].push(began.elapsed());
        host.run_now(&[drained.command_list()]).unwrap();
        drained.landed(host);
        for token in burst {
            tokens.release(token);
        }
    }
    for (name, times) in ["at the drain", "recorded ahead"].iter().zip(&mut spans) {
        times.sort_unstable();
        let at = |share: usize| times[(times.len() - 1) * share / 100].as_secs_f64() * 1e3;
        println!(
            "a drain of 192 uploads, {name}: {:.3} ms at the half, {:.3} ms at the 90th",
            at(50),
            at(90)
        );
    }
}

/// On the card: with textures made ahead the worker that detiled a
/// token's levels makes the texture they go into before any drain, so the
/// drain makes none and only records the upload; without, the drain makes
/// it; either way the texture holds the texels its levels were tiled from
/// and rests in the shader-read states.
#[test]
fn textures_are_made_where_their_levels_were_detiled() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    for ahead in [true, false] {
        let tokens: &'static Layer = Box::leak(Box::new(Layer::new(false).making_ahead(ahead)));
        let whole = image();
        let token = tokens.hand_out(&range(tokens::Kind::InPlace, 2));
        let (_, end_2) = place(2);
        read(tokens, token, 0, &whole[..end_2]);
        tokens.issued(token);
        let shown = tokens.shown(token).unwrap();
        assert_eq!(shown.levels.made().is_some(), ahead);
        assert_eq!(tokens.count(Count::MadeAhead), u64::from(ahead));
        drain(tokens, host);
        assert_eq!(tokens.count(Count::MadeByDrain), u64::from(!ahead));
        let texture = Arc::clone(shown.levels.made().unwrap());
        assert_eq!(texture.state(), RESTING);
        assert_eq!(
            read_back(host, &texture, 0, (16, 16)),
            texels(2, 16 * 16 * 4)
        );
        tokens.release(token);
    }
}

/// On the card: with drops made ahead a token's level drop, which reads
/// nothing, has its texture made by the drops' thread before any drain, so
/// the drain makes none for it and only records the copy of the levels it
/// keeps; without, the drain makes it; either way the texture holds the
/// levels kept, each the texels it was tiled from.
#[test]
fn drops_are_made_ahead_of_the_drain() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    for ahead in [true, false] {
        let tokens: &'static Layer =
            Box::leak(Box::new(Layer::new(false).making_drops_ahead(ahead)));
        let token = tokens.hand_out(&range(tokens::Kind::InPlace, 0));
        read(tokens, token, 0, &image());
        tokens.issued(token);
        drain(tokens, host);
        let [made, _] = tokens::drop_counts();
        tokens.set_levels(token, 1);
        tokens.issued(token);
        if ahead {
            let waited = (0..2_000).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(1));
                tokens::drop_counts()[0] > made
            });
            assert!(waited);
        }
        let by_drain = tokens.count(Count::MadeByDrain);
        drain(tokens, host);
        assert_eq!(
            tokens.count(Count::MadeByDrain) - by_drain,
            u64::from(!ahead)
        );
        let fewer = tokens.shown(token).unwrap();
        assert_eq!(fewer.first, 1);
        let texture = Arc::clone(fewer.levels.made().unwrap());
        assert_eq!(
            read_back(host, &texture, 0, (32, 32)),
            texels(1, 32 * 32 * 4)
        );
        tokens.release(token);
    }
}

/// On the card, as a block of the texture pool leaves the card: a token
/// whose texture lies in it is moved, and after a drain shows a texture of
/// its own outside the block, from the same first level, whose levels hold
/// the texels they were tiled from, copied on the card from the old one,
/// which nothing holds once the token's entry and the drain let it go.
#[test]
fn textures_move_out_of_blocks_leaving_the_card() {
    use crate::resource::pool::{FRESH_TESTED, leaving_tested};
    use std::sync::atomic::Ordering;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    FRESH_TESTED.store(true, Ordering::Relaxed);
    let whole_shape = shape(&description(), 0).unwrap();
    let room: Vec<_> = (0..2)
        .map(|_| crate::resource::copies::card_levels(host, whole_shape.host(), 0))
        .collect();
    FRESH_TESTED.store(false, Ordering::Relaxed);
    let tokens: &'static Layer = Box::leak(Box::new(Layer::new(false)));
    let whole = image();
    let token = tokens.hand_out(&range(tokens::Kind::InPlace, 0));
    read(tokens, token, 0, &whole);
    tokens.issued(token);
    drain(tokens, host);
    let before = tokens.shown(token).unwrap();
    let old = Arc::clone(before.levels.made().unwrap());
    let Some(spot) = old.spot() else {
        tokens.release(token);
        return;
    };
    leaving_tested(spot, true);
    let moved = tokens.leave(host, &[spot], 16);
    let elsewhere = tokens.leave(host, &[(spot.0, spot.1 + 1_000)], 16);
    drain(tokens, host);
    leaving_tested(spot, false);
    assert_eq!((moved.0, elsewhere.0), (1, 0));
    let after = tokens.shown(token).unwrap();
    assert_eq!(after.first, 0);
    let new = Arc::clone(after.levels.made().unwrap());
    assert!(!Arc::ptr_eq(&old, &new));
    assert_ne!(new.spot(), Some(spot));
    assert_eq!(new.state(), RESTING);
    for level in 0..3 {
        let side = 64 >> level;
        assert_eq!(
            read_back(host, &new, level, (side, side)),
            texels(level, usize::try_from(side * side * 4).unwrap()),
            "level {level}"
        );
    }
    let gone = Arc::downgrade(&old);
    drop((old, before));
    drop(tokens.due(host.finished()));
    assert!(gone.upgrade().is_none());
    tokens.release(token);
    drop(room);
}

/// On the card, as a block of the texture pool leaves the card with the
/// textures of four tokens in it, each of other texels: a sweep whose time
/// for moves is spent moves one texture, the next one each sweep, counting
/// those left as left for later, and four sweeps move all four, a fifth
/// none; a sweep with no time limit moves all four at once.
#[test]
fn moves_out_of_blocks_leaving_go_a_texture_a_spent_sweep() {
    use crate::resource::pool::{FRESH_TESTED, leaving_tested};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    FRESH_TESTED.store(true, Ordering::Relaxed);
    let whole_shape = shape(&description(), 0).unwrap();
    let room: Vec<_> = (0..2)
        .map(|_| crate::resource::copies::card_levels(host, whole_shape.host(), 0))
        .collect();
    FRESH_TESTED.store(false, Ordering::Relaxed);
    let mut sweeps = Vec::new();
    for spent in [true, false] {
        let tokens: &'static Layer = Box::leak(Box::new(Layer::new(false)));
        let handed: Vec<u64> = (0..4_u8)
            .map(|index| {
                let mut whole = image();
                whole[0] = index;
                let token = tokens.hand_out(&range(tokens::Kind::InPlace, 0));
                read(tokens, token, 0, &whole);
                tokens.issued(token);
                token
            })
            .collect();
        drain(tokens, host);
        let old: Vec<_> = handed
            .iter()
            .map(|&token| Arc::clone(tokens.shown(token).unwrap().levels.made().unwrap()))
            .collect();
        let mut spots: Vec<_> = old.iter().filter_map(|texture| texture.spot()).collect();
        spots.sort_unstable();
        spots.dedup();
        for &spot in &spots {
            leaving_tested(spot, true);
        }
        let deferred = tokens.count(Count::MoveDeferred);
        let moved: Vec<u64> = if spent {
            (0..5)
                .map(|_| tokens.leave_while(host, &spots, 16, || false).0)
                .collect()
        } else {
            vec![tokens.leave(host, &spots, 16).0]
        };
        let left = tokens.count(Count::MoveDeferred) - deferred;
        drain(tokens, host);
        for &spot in &spots {
            leaving_tested(spot, false);
        }
        let all_moved = handed.iter().zip(&old).all(|(&token, before)| {
            let now = tokens.shown(token).unwrap();
            !Arc::ptr_eq(now.levels.made().unwrap(), before)
        });
        for token in handed {
            tokens.release(token);
        }
        sweeps.push((moved, left, all_moved));
    }
    drop(room);
    assert_eq!(sweeps[0], (vec![1, 1, 1, 1, 0], 6, true));
    assert_eq!(sweeps[1], (vec![4], 0, true));
}

/// On the card, as the texture detail has the game take a level off a
/// streamed texture and give it back: after the drop the texture shown
/// holds the levels from the next one on, copied on the card from the one
/// before, each the texels its level was tiled from, and a view of the
/// token from its finest level reads the coarser texture's first level,
/// never one it lacks; brought back, the finest level is read again and
/// every level holds its texels as before.
#[test]
fn levels_taken_off_and_given_back_keep_their_texels() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let tokens: &'static Layer = Box::leak(Box::new(Layer::new(false)));
    let whole = image();
    let token = tokens.hand_out(&range(tokens::Kind::InPlace, 0));
    read(tokens, token, 0, &whole);
    tokens.issued(token);
    drain(tokens, host);
    let full = tokens.shown(token).unwrap();
    assert_eq!(full.first, 0);
    let texture = Arc::clone(full.levels.made().unwrap());
    assert_eq!(
        read_back(host, &texture, 0, (64, 64)),
        texels(0, 64 * 64 * 4)
    );
    drop((texture, full));
    tokens.set_levels(token, 1);
    tokens.issued(token);
    drain(tokens, host);
    let fewer = tokens.shown(token).unwrap();
    assert_eq!(fewer.first, 1);
    let texture = Arc::clone(fewer.levels.made().unwrap());
    assert_eq!(texture.state(), RESTING);
    assert_eq!(
        read_back(host, &texture, 0, (32, 32)),
        texels(1, 32 * 32 * 4)
    );
    assert_eq!(
        read_back(host, &texture, 1, (16, 16)),
        texels(2, 16 * 16 * 4)
    );
    let held = shape(&description(), 1).unwrap();
    let mut view = [0_u32; 10];
    view[..2].copy_from_slice(&[28, 4]);
    view[5] = u32::MAX;
    let moved = tokens::moved_view(view, &held);
    assert_eq!((moved[4], moved[5]), (0, u32::MAX));
    drop((texture, fewer));
    tokens.set_levels(token, 0);
    let (start_0, end_0) = place(0);
    read(tokens, token, start_0, &whole[start_0..end_0]);
    tokens.issued(token);
    drain(tokens, host);
    let back = tokens.shown(token).unwrap();
    assert_eq!(back.first, 0);
    let texture = Arc::clone(back.levels.made().unwrap());
    assert_eq!(
        read_back(host, &texture, 0, (64, 64)),
        texels(0, 64 * 64 * 4)
    );
    assert_eq!(
        read_back(host, &texture, 1, (32, 32)),
        texels(1, 32 * 32 * 4)
    );
    tokens.release(token);
}

/// On the card: a slot of a token's view shows nothing while the token has
/// no texture, never a stand-in; once the token has a texture whose copies
/// are not ahead of every reader yet, the slot, which showed nothing alike,
/// shows that newest texture at once, its copies queued for the drain
/// ahead of every list sent after, as no list sent before the title wrote
/// the slot names it; and the same texture once a drain sent them.
#[test]
fn token_slots_with_nothing_alike_show_the_newest_texture() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let (made, views) = heap(0, 4, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let tokens = tokens::layer();
    let token = tokens.hand_out(&range(tokens::Kind::Whole, 0));
    assert!(token & TOKEN_BIT != 0);
    let mut view = [0_u32; 16];
    view[..6].copy_from_slice(&[28, 4, 0x1688, 0, 0, u32::MAX]);
    view[10] = u32::try_from(token & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(token >> 32).unwrap();
    let words = description();
    let handle = state.handle(1).unwrap();
    unsafe {
        placed_resource(
            std::ptr::null_mut(),
            &raw const words,
            &raw const view,
            handle,
        );
    }
    rebuild_slot(host, &card, state, 1, false);
    assert!(card.held_texture(1).is_none());
    read(tokens, token, 0, &image());
    tokens.issued(token);
    rebuild_slot(host, &card, state, 1, true);
    let levels = tokens.shown(token).unwrap().levels;
    assert!(
        card.held_texture(1)
            .is_some_and(|shown| Arc::ptr_eq(&shown, levels.made().unwrap()))
    );
    drain(tokens, host);
    rebuild_slot(host, &card, state, 1, true);
    let shown = card.held_texture(1).unwrap();
    assert!(Arc::ptr_eq(&shown, levels.made().unwrap()));
    assert!(shown.card_held());
    tokens.release(token);
    drop(card);
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { super::method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
}

/// On the card: a slot only lists recorded from now on read, a scratch
/// slot of a table made afresh for a draw, reads nothing while a token has
/// no texture, then shows its newest texture as soon as the change that
/// made it is exchanged, its copies queued for the drain ahead of those
/// lists, never a stand-in; the title's own slot, which showed nothing
/// alike, shows the same texture at once, as no list sent before the
/// title wrote it names it, and still after a drain sent the copies.
#[test]
fn own_slots_show_a_token_texture_once_queued() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let (made, views) = heap(0, 4, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let tokens = tokens::layer();
    let token = tokens.hand_out(&range(tokens::Kind::Whole, 0));
    let mut view = [0_u32; 16];
    view[..6].copy_from_slice(&[28, 4, 0x1688, 0, 0, u32::MAX]);
    view[10] = u32::try_from(token & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(token >> 32).unwrap();
    let words = description();
    let handle = state.handle(1).unwrap();
    unsafe {
        placed_resource(
            std::ptr::null_mut(),
            &raw const words,
            &raw const view,
            handle,
        );
    }
    let scratch = card.take(1).unwrap();
    let (shown_none, nothing) = make_slot_at(host, &card, state, 1, scratch, true);
    assert!(!shown_none && nothing.is_none());
    read(tokens, token, 0, &image());
    tokens.issued(token);
    let levels = tokens.shown(token).unwrap().levels;
    let (shown_queued, queued) = make_slot_at(host, &card, state, 1, scratch, true);
    assert!(shown_queued);
    let texture = Arc::clone(levels.made().unwrap());
    assert!(matches!(&queued, Some(Held::Texture(held)) if Arc::ptr_eq(held, &texture)));
    rebuild_slot(host, &card, state, 1, true);
    assert!(
        card.held_texture(1)
            .is_some_and(|held| Arc::ptr_eq(&held, &texture))
    );
    drain(tokens, host);
    rebuild_slot(host, &card, state, 1, true);
    assert!(
        card.held_texture(1)
            .is_some_and(|held| Arc::ptr_eq(&held, &texture))
    );
    card.give_back(scratch, 1);
    drop((queued, texture, levels));
    tokens.release(token);
    drop(card);
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { super::method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
}

/// Writes the title's shader view of `token`'s texture, of the test
/// description from level 0, into slot `slot` of `heap`, as the game writes
/// a streamed texture's view: the slot's card side follows at once.
fn write_view(heap: &DescriptorHeap, slot: u32, token: u64) {
    let mut view = [0_u32; 16];
    view[..6].copy_from_slice(&[28, 4, 0x1688, 0, 0, u32::MAX]);
    view[10] = u32::try_from(token & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(token >> 32).unwrap();
    let words = description();
    let handle = heap.handle(slot).unwrap();
    unsafe {
        placed_resource(
            std::ptr::null_mut(),
            &raw const words,
            &raw const view,
            handle,
        );
    }
}

/// A token of `tokens` for the texture of the texinfo at `texinfo`, of the
/// test description, streamed whole from level 0, its levels read and its
/// change issued: exchanged, its copies sent by no drain yet.
fn streamed(tokens: &Layer, texinfo: usize) -> u64 {
    streamed_from(tokens, texinfo, &image())
}

/// A token as [`streamed`] makes one, its levels read from `whole`, an
/// image of the test description.
fn streamed_from(tokens: &Layer, texinfo: usize, whole: &[u8]) -> u64 {
    let token = tokens.hand_out(&Range {
        texinfo,
        ..range(tokens::Kind::Whole, 0)
    });
    read(tokens, token, 0, whole);
    tokens.issued(token);
    token
}

/// Whether slot `slot` of `card` shows `texture`.
fn shows(card: &PcHeap, slot: u32, texture: &Arc<PcTexture>) -> bool {
    card.held_texture(slot)
        .is_some_and(|held| Arc::ptr_eq(&held, texture))
}

/// On the card, with `RAVANA_KEEP_SAME_TEXTURE` as `same_only` has it: a
/// slot showing one streamed texture is given by the game to another of
/// the same description, as its pool of single views hands out the slot
/// freed last, while the new texture's copies are sent by no drain yet;
/// another slot showing the first texture is rewritten with that texture's
/// next residency, a texinfo's next token. Whether the given slot showed
/// the new texture at once and the slot of the same texture kept its old
/// picture, the given slot counted once either way; after a drain sent the
/// new copies and the card ran it, both show their new textures. Every
/// token is released and the heap let go.
fn give_slot_to_another_texture(same_only: bool) -> Option<(bool, bool)> {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let (made, views) = heap(0, 4, 1, (0, 0));
    assert_eq!(made, S_OK);
    let card = unsafe { heap_of(views.expose_provenance()) }?;
    let host = crate::host::host()?;
    crate::descriptor::kin::SAME_TESTED.set(Some(same_only));
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let tokens = tokens::layer();
    let first = streamed(tokens, 0x3000);
    drain(tokens, host);
    write_view(state, 1, first);
    write_view(state, 2, first);
    let old = Arc::clone(tokens.shown(first).unwrap().levels.made().unwrap());
    assert!(shows(&card, 1, &old) && shows(&card, 2, &old));
    let counted = crate::descriptor::standin::others();
    let other = streamed(tokens, 0x4000);
    write_view(state, 1, other);
    let given = tokens.shown(other).unwrap().levels;
    let given = Arc::clone(given.made().expect("the new texture is made ahead"));
    let shown_at_once = shows(&card, 1, &given);
    assert!(shown_at_once || shows(&card, 1, &old));
    let again = streamed(tokens, 0x3000);
    write_view(state, 2, again);
    let same_kept = shows(&card, 2, &old);
    assert_eq!(crate::descriptor::standin::others(), counted + 1);
    drain(tokens, host);
    tokens::settle(host);
    crate::descriptor::waits::release();
    let next = Arc::clone(tokens.shown(again).unwrap().levels.made().unwrap());
    assert!(shows(&card, 2, &next) && shows(&card, 1, &given));
    crate::descriptor::kin::SAME_TESTED.set(None);
    for token in [first, other, again] {
        tokens.release(token);
    }
    drop((old, given, next, card));
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { super::method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    Some((shown_at_once, same_kept))
}

/// On the card: a slot the game gives to another streamed texture of the
/// same description shows the new texture at once, its copies queued for
/// the drain ahead of every list sent after the write, never the old
/// texture's picture while the new one is not ahead of every reader; a
/// slot rewritten with the same texture at another residency keeps its old
/// picture until the new texture is ahead of every reader, then shows it.
#[test]
fn slots_given_to_another_texture_show_it_at_once() {
    if let Some(found) = give_slot_to_another_texture(true) {
        assert_eq!(found, (true, true));
    }
}

/// On the card, with `RAVANA_KEEP_SAME_TEXTURE=0`: a slot the game gives to
/// another streamed texture of the same description keeps the old
/// texture's picture until the new one is ahead of every reader, as
/// before, and is counted all the same.
#[test]
fn slots_given_to_another_texture_keep_the_old_picture_at_0() {
    if let Some(found) = give_slot_to_another_texture(false) {
        assert_eq!(found, (false, true));
    }
}

/// The program of a list in flight: texel (0, 0) of the texture the one
/// shader view of its table shows, as four bytes in the first dword of a
/// buffer, as the game's programs read a texture they pick by index.
const READ_TEXEL: &str = r#"
#define ROOT "DescriptorTable(SRV(t0)), UAV(u0)"
Texture2D<float4> shown : register(t0);
RWByteAddressBuffer read : register(u0);
[RootSignature(ROOT)]
[numthreads(1, 1, 1)]
void main()
{
    uint4 texel = uint4(round(saturate(shown.Load(int3(0, 0, 0))) * 255.0));
    read.Store(0, texel.x | texel.y << 8 | texel.z << 16 | texel.w << 24);
}
"#;

/// Texel (0, 0) of the test image's first level, as a dword.
const FIRST_TEXEL: u32 = u32::from_le_bytes([0, 3, 6, 9]);

/// Texel (0, 0) of the first level of the test image with every byte
/// flipped, as a dword.
const FLIPPED_TEXEL: u32 = u32::from_le_bytes([255, 252, 249, 246]);

/// A list on `host`, closed and not run, reading with [`READ_TEXEL`] the
/// texel slot `slot` of `card` shows into the first dword of `into`, and
/// the program it runs.
fn texel_reader(
    host: &Host,
    card: &PcHeap,
    slot: u32,
    into: &Buffer,
) -> (HostList, (ID3D12RootSignature, ID3D12PipelineState)) {
    let code = ravana_d3d::compile_hlsl(READ_TEXEL, "main", "cs_5_1").unwrap();
    let device = host.device();
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &code) }.unwrap();
    let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: code.as_ptr().cast(),
            BytecodeLength: code.len(),
        },
        ..Default::default()
    };
    let pipeline: ID3D12PipelineState =
        unsafe { device.CreateComputePipelineState(&raw const description) }.unwrap();
    drop(ManuallyDrop::into_inner(description.pRootSignature));
    let mut list = HostList::fresh(host).unwrap();
    let table = D3D12_GPU_DESCRIPTOR_HANDLE {
        ptr: card.gpu(slot),
    };
    let recording = list.list();
    unsafe { recording.SetDescriptorHeaps(&[Some(card.heap().clone())]) };
    unsafe { recording.SetComputeRootSignature(&root) };
    unsafe { recording.SetPipelineState(&pipeline) };
    unsafe { recording.SetComputeRootDescriptorTable(0, table) };
    unsafe { recording.SetComputeRootUnorderedAccessView(1, into.gpu) };
    unsafe { recording.Dispatch(1, 1, 1) };
    list.close().unwrap();
    (list, (root, pipeline))
}

/// On the card, with freed view slots held back as `waits` has it: a list
/// picking slot 1 by index is recorded while the slot shows one streamed
/// texture, the game frees the slot, its pool, holding a slot given back
/// long before, hands out the slot given back last to the next streamed
/// texture the game makes, of the same description and other texels, a
/// drain sends that texture's copies and the list runs. The texel it read
/// as a dword; the slots held back let go of, the tokens released and the
/// heap let go.
fn read_by_a_list_in_flight(waits: bool) -> Option<u32> {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let (made, views) = heap(0, 4, 1, (0, 0));
    assert_eq!(made, S_OK);
    let card = unsafe { heap_of(views.expose_provenance()) }?;
    let host = crate::host::host()?;
    let into = make(host, Kind::Shared, 256)?;
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let (shown, spare) = (state.handle(1).unwrap(), state.handle(2).unwrap());
    crate::descriptor::kin::SAME_TESTED.set(Some(true));
    freed::WAIT_TESTED.set(Some(waits));
    freed::FRAMES_TESTED.store(100, Ordering::Relaxed);
    freed::tests::cleared();
    let tokens = tokens::layer();
    let first = streamed(tokens, 0x3000);
    drain(tokens, host);
    write_view(state, 1, first);
    freed::tests::pooled(spare);
    let (list, program) = texel_reader(host, &card, 1, &into);
    freed::freeing(shown);
    let given = freed::tests::handed_out()
        .and_then(|handle| state.slot(handle))
        .unwrap();
    let flipped: Vec<u8> = image().iter().map(|byte| !byte).collect();
    let other = streamed_from(tokens, 0x4000, &flipped);
    write_view(state, given, other);
    drain(tokens, host);
    tokens::settle(host);
    host.run_now(&[list.command_list()]).unwrap();
    let texel = unsafe { std::ptr::with_exposed_provenance::<u32>(into.cpu).read_volatile() };
    freed::tests::cleared();
    freed::FRAMES_TESTED.store(0, Ordering::Relaxed);
    freed::WAIT_TESTED.set(None);
    crate::descriptor::kin::SAME_TESTED.set(None);
    for token in [first, other] {
        tokens.release(token);
    }
    drop((list, program, card, into));
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { super::method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    Some(texel)
}

/// On the card: a list recorded while a slot showed one streamed texture,
/// picking it by index, still reads that texture when it runs after the
/// game freed the slot and wrote its next texture's view, as the freed
/// slot is held back from the game's pool until no list in flight can
/// name it and the next texture takes a slot given back long before.
#[test]
fn lists_in_flight_read_what_a_freed_slot_showed() {
    if let Some(texel) = read_by_a_list_in_flight(true) {
        assert_eq!(texel, FIRST_TEXEL);
    }
}

/// On the card, with `RAVANA_FREED_SLOTS_WAIT=0`: the game's pool hands
/// the freed slot straight to the next texture, and the list recorded
/// before the free reads that texture, another object's, as before.
#[test]
fn lists_in_flight_read_the_next_texture_at_0() {
    if let Some(texel) = read_by_a_list_in_flight(false) {
        assert_eq!(texel, FLIPPED_TEXEL);
    }
}

/// On the card: a loaded token's texture, detiled at its hand-out, is sent
/// by the next drain; its level images then come back from the card, each
/// the texels its level was tiled from, the reader waiting for them.
#[test]
fn loaded_level_images_come_back_from_the_card() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let tokens: &'static Layer = Box::leak(Box::new(Layer::new(false)));
    let whole = image();
    let token = tokens
        .hand_out_loaded(&range(tokens::Kind::Loaded, 0), whole.as_ptr().addr())
        .unwrap();
    drain(tokens, host);
    for level in [0, 2] {
        let side = 64_usize >> level;
        let image = tokens.level_image(token, level, 0).unwrap();
        assert_eq!(&*image.bytes, &texels(level, side * side * 4)[..]);
    }
    assert_eq!(tokens.count(Count::ImagesRead), 2);
    tokens.field_names(token, false);
}

/// On the card: the device's object at a loaded token stands for the
/// token's texture with no copy of its own, and mapping it is refused; a
/// shader view the title writes of it is a record of the token's view, the
/// token where the address goes; and the token goes once both the memory
/// field and the object let go of it.
#[test]
fn objects_at_loaded_tokens_stand_for_their_texture() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    if crate::host::host().is_none() {
        return;
    }
    let layer = tokens::layer();
    let whole = image();
    let token = layer
        .hand_out_loaded(&range(tokens::Kind::Loaded, 0), whole.as_ptr().addr())
        .unwrap();
    let described = description_of(&description());
    let mut object = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            token,
            &raw const described,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut object,
        )
    };
    assert_eq!(made, S_OK);
    let at = object.expose_provenance();
    assert_eq!(unsafe { token_of(at) }, Some(token));
    assert!(unsafe { copy_of(at, Ask::Make) }.is_none());
    let resource = unsafe { ID3D12Resource::from_raw(object) };
    let mut mapped = std::ptr::null_mut();
    assert!(unsafe { resource.Map(0, None, Some(&raw mut mapped)) }.is_err());
    let mut slot = [0_u32; 8];
    let handle = slot.as_mut_ptr().expose_provenance();
    unsafe { shader_resource(std::ptr::null_mut(), object, std::ptr::null(), handle) };
    let (i, g) = unsafe { record::read(handle, VIEW_TAG) }.unwrap();
    let Named::Token { bits, .. } = record::named(i, g) else {
        panic!("not a token's record");
    };
    assert_eq!(tokens::from_record(bits), token);
    layer.field_names(token, false);
    assert!(layer.is_loaded(token));
    drop(resource);
    assert!(!layer.is_loaded(token));
}
