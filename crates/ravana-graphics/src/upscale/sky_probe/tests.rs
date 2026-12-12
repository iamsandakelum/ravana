//! The sky probe: its words read back as the sky watch takes them, the
//! formats and states it reads, on WARP and the card the sky of a drawn
//! picture read within the render's extent, with the motion vectors and
//! colours at its points, and what probing costs on the card.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_TYPE_READBACK, D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
    D3D12_QUERY_TYPE_TIMESTAMP, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATES, ID3D12QueryHeap,
};

use super::{Kit, RING, WORDS, colour_view, drawn_of, motion_view, record_into, stamp, taken};
use crate::output::draw::transition;
use crate::output::draw_tests::{CARD, open_list, run};
use crate::output::frame_watch::depth_view;
use crate::output::frame_watch::tests::{
    NAN_HALF, ONE_HALF, QUARTER_HALF, buffer, depth, hosts, picture,
};
use crate::upscale::plan::{INVERTED_DEPTH, View};

/// Three, as a 16-bit float.
const THREE_HALF: u16 = 0x4200;

/// Four, as a 16-bit float.
const FOUR_HALF: u16 = 0x4400;

/// One, as a 16-bit float.
const ONE_WHOLE: u16 = 0x3C00;

/// The words of an entry read back as the picture drawn: the sky's share of
/// the 2,304 points, its light over its points and the rest's over the
/// others, the motion vectors not finite in the low half of the bad count
/// and the colours in the high one, the longest motion vector over the
/// bands, and the restart as noted.
#[test]
fn words_read_as_the_probe_stores_them() {
    let mut words = [0_u32; WORDS];
    words[0] = 7;
    words[4..9].copy_from_slice(&[
        384,
        192.0_f32.to_bits(),
        0.0_f32.to_bits(),
        3 | (2 << 16),
        12.5_f32.to_bits(),
    ]);
    for band in 1..6 {
        let at = 4 + band * 5;
        words[at..at + 5].copy_from_slice(&[
            0,
            0.0_f32.to_bits(),
            96.0_f32.to_bits(),
            0,
            2.0_f32.to_bits(),
        ]);
    }
    let drawn = drawn_of(&words, true);
    assert!((drawn.side.share - 1.0 / 6.0).abs() < 1e-6);
    assert!((drawn.side.sky - 0.5).abs() < 1e-6);
    assert!((drawn.side.ground - 0.25).abs() < 1e-6);
    assert_eq!((drawn.motion_bad, drawn.colour_bad), (3, 2));
    assert!((drawn.motion_most - 12.5).abs() < f32::EPSILON);
    assert!(drawn.reset);
    let empty = drawn_of(&[0; WORDS], false);
    assert!(empty.side.share.abs() < f32::EPSILON && empty.side.sky.abs() < f32::EPSILON);
    assert_eq!(stamp(0x1_0000_0007), 7);
}

/// Colours are read in their typed float or normalized format, motion
/// vectors in their typed float one, neither in a depth's or a format of
/// one channel; depths in their first plane's float.
#[test]
fn formats_read() {
    assert_eq!(
        [1, 2, 9, 10, 23, 24, 26, 27, 28, 87, 90].map(colour_view),
        [
            Some(2),
            Some(2),
            Some(10),
            Some(10),
            Some(24),
            Some(24),
            Some(26),
            Some(28),
            Some(28),
            Some(87),
            Some(87)
        ]
    );
    assert_eq!([41, 34, 56, 61].map(colour_view), [None; 4]);
    assert_eq!(
        [1, 2, 9, 10, 15, 16, 33, 34].map(motion_view),
        [
            Some(2),
            Some(2),
            Some(10),
            Some(10),
            Some(16),
            Some(16),
            Some(34),
            Some(34)
        ]
    );
    assert_eq!([41, 26, 28, 54].map(motion_view), [None; 4]);
}

/// The view of a frame drawn at 64 by 36, depth inverted, its motion
/// vectors in half render pixels.
const fn drawn_view() -> View {
    View {
        jitter: [0.0, 0.0],
        motion: [2.0, 2.0],
        render: [64, 36],
        output: [128, 72],
        near: 10_000.0,
        far: 0.15,
        fov_y: 0.5,
        reset: false,
        flags: INVERTED_DEPTH,
    }
}

/// Both shader read states, as the upscaler is told its inputs.
const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATES(
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0,
);

/// On WARP and the card, a picture of 128 by 72 drawn at 64 by 36 in its
/// corner, its depth 0, the sky, in the upper third of that corner and
/// everywhere outside it, as cleared: the probe reads the corner alone, a
/// third of its points sky at a half, the rest at a quarter; a row of the
/// sky's colours NaN counted and left out of its light; the motion vectors
/// of 64 by 36, a row NaN at the sky's points, the others (3, 4) at two
/// render pixels each, read as 64 not finite and the longest 10 pixels;
/// the entry stamped with its frame. Without motion vectors none is
/// counted; inputs in a state compute programs do not read are not taken.
#[test]
fn probes_the_drawn_sky_on_the_card() {
    let _turn = CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (host, _) in hosts() {
        let colour = picture(&host, (128, 72), |column, row| match (column, row) {
            (0..64, 2) => [NAN_HALF, ONE_HALF, ONE_HALF, ONE_WHOLE],
            (_, 0..12) => [ONE_HALF, ONE_HALF, ONE_HALF, ONE_WHOLE],
            _ => [QUARTER_HALF, QUARTER_HALF, QUARTER_HALF, ONE_WHOLE],
        });
        let drawn_depth = depth(&host, (128, 72), |column, row| {
            if column < 64 && (12..36).contains(&row) {
                0.5
            } else {
                0.0
            }
        });
        let motion = picture(&host, (64, 36), |_, row| {
            if row == 0 {
                [NAN_HALF, 0, 0, 0]
            } else {
                [THREE_HALF, FOUR_HALF, 0, 0]
            }
        });
        let unread = taken(Some((&colour, 0x8)), colour_view);
        assert!(unread.is_none());
        let mut kit = Kit::make(&host).unwrap();
        for (frame, with_motion) in [(41_u64, true), (42, false)] {
            let (_allocator, list) = open_list(&host);
            unsafe {
                list.ResourceBarrier(&[
                    transition(&colour, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, READ),
                    transition(&motion, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, READ),
                ]);
            }
            let read = READ.0.cast_unsigned();
            let colour_taken = taken(Some((&colour, read)), colour_view).unwrap();
            let depth_taken = taken(Some((&drawn_depth, 0x40)), depth_view).unwrap();
            let motion_taken = with_motion
                .then(|| taken(Some((&motion, read)), motion_view))
                .flatten();
            let entry = usize::try_from(frame).unwrap() % RING;
            record_into(
                &mut kit,
                (host.device(), &list),
                (colour_taken, depth_taken, motion_taken),
                (&drawn_view(), frame, entry),
            );
            unsafe {
                list.ResourceBarrier(&[
                    transition(&colour, READ, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE),
                    transition(&motion, READ, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE),
                ]);
            }
            run(&host, &list);
            let words = kit.words(entry);
            assert_eq!(words[..2], [stamp(frame), u32::from(with_motion)]);
            let drawn = drawn_of(&words, false);
            assert!((drawn.side.share - 1.0 / 3.0).abs() < 1e-6, "{drawn:?}");
            assert!(
                (drawn.side.sky - 704.0 * 0.5 / 768.0).abs() < 1e-3,
                "{drawn:?}"
            );
            assert!((drawn.side.ground - 0.25).abs() < 1e-3, "{drawn:?}");
            assert_eq!(drawn.colour_bad, 64);
            if with_motion {
                assert_eq!(drawn.motion_bad, 64);
                assert!((drawn.motion_most - 10.0).abs() < 1e-3, "{drawn:?}");
            } else {
                assert_eq!(drawn.motion_bad, 0);
                assert!(drawn.motion_most.abs() < f32::EPSILON);
            }
            assert_eq!(kit.noted[entry], (frame, false));
        }
    }
}

/// On the card, probing a colour, a depth and motion vectors of 1920 by
/// 1080 drawn whole takes well under a tenth of a millisecond, timed by the
/// card's own clock around the probe, the best of five.
#[test]
#[expect(clippy::print_stdout, reason = "the time taken is the test's record")]
fn probing_costs_little_on_the_card() {
    let _turn = CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (host, card) in hosts() {
        if !card {
            continue;
        }
        let colour = picture(&host, (1920, 1080), |column, row| {
            [
                ONE_HALF,
                u16::try_from((column + row) % 0x3000).unwrap(),
                0,
                ONE_WHOLE,
            ]
        });
        let drawn_depth = depth(
            &host,
            (1920, 1080),
            |_, row| if row < 400 { 0.0 } else { 0.5 },
        );
        let motion = picture(&host, (1920, 1080), |_, _| [THREE_HALF, FOUR_HALF, 0, 0]);
        let mut kit = Kit::make(&host).unwrap();
        let heap = D3D12_QUERY_HEAP_DESC {
            Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
            Count: 2,
            NodeMask: 0,
        };
        let mut queries: Option<ID3D12QueryHeap> = None;
        unsafe {
            host.device()
                .CreateQueryHeap(&raw const heap, &raw mut queries)
        }
        .unwrap();
        let queries = queries.unwrap();
        let stamps = buffer(
            &host,
            16,
            D3D12_HEAP_TYPE_READBACK,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        let frequency = unsafe { host.queue().GetTimestampFrequency() }.unwrap();
        let view = View {
            render: [1920, 1080],
            ..drawn_view()
        };
        let read = READ.0.cast_unsigned();
        let mut best = f64::MAX;
        for frame in 0..5_u64 {
            let (_allocator, list) = open_list(&host);
            unsafe {
                list.ResourceBarrier(&[
                    transition(&colour, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, READ),
                    transition(&motion, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, READ),
                ]);
            }
            unsafe { list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0) };
            record_into(
                &mut kit,
                (host.device(), &list),
                (
                    taken(Some((&colour, read)), colour_view).unwrap(),
                    taken(Some((&drawn_depth, 0x40)), depth_view).unwrap(),
                    taken(Some((&motion, read)), motion_view),
                ),
                (&view, frame, usize::try_from(frame).unwrap()),
            );
            unsafe { list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 1) };
            unsafe {
                list.ResolveQueryData(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &stamps, 0);
            }
            unsafe {
                list.ResourceBarrier(&[
                    transition(&colour, READ, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE),
                    transition(&motion, READ, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE),
                ]);
            }
            run(&host, &list);
            let mut mapped: *mut c_void = std::ptr::null_mut();
            unsafe { stamps.Map(0, None, Some(&raw mut mapped)) }.unwrap();
            let [begun, ended] = unsafe { mapped.cast::<[u64; 2]>().read() };
            unsafe { stamps.Unmap(0, None) };
            #[expect(clippy::cast_precision_loss, reason = "ticks of one dispatch")]
            let seconds = ended.saturating_sub(begun) as f64 / frequency as f64;
            best = best.min(seconds);
        }
        println!("the sky probe took {:.1} us at best", best * 1e6);
        assert!(best < 1e-4, "{best}");
    }
}
