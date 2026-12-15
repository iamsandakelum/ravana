//! The streamed levels' tokens, buffers, changes and store, with values of
//! their own: textures in RGBA8 laid out in the library's pick, every piece
//! filled with bytes that tell it apart.

use std::collections::BTreeMap;
use std::sync::Arc;

use ravana_formats::{Desc, Dimension, Layout, Pipes, Swizzle};

use super::buffers::cover;
use super::detile::{Read, pieces, place};
use super::{
    Content, Count, Destination, Figures, Kind, Layer, Levels, Op, Premise, Range, Shape, Staging,
    TOKEN_BIT, from_record, is_token, moved_view, next_generation, parts, record_bits, shape,
    shifted, take_placed, token_of,
};
use crate::resource::sizes::Placed;

/// The description of a 2D texture of `width` by `height` texels, `slices`
/// slices and `levels` levels in RGBA8, laid out in the library's pick.
fn description(width: u32, height: u32, slices: u32, levels: u32) -> [u32; 14] {
    let mut words = [0; 14];
    words[0] = 3;
    words[4] = width;
    words[6] = height;
    words[7] = slices | levels << 16;
    words[8] = 28;
    words[9] = 1;
    words
}

/// `len` bytes telling title level `level` of slice `slice` apart.
fn texels(level: u32, slice: u32, len: usize) -> Vec<u8> {
    (0..len)
        .map(|at| {
            let at = u32::try_from(at).unwrap();
            u8::try_from((at * 7 + level * 31 + slice * 101) % 251).unwrap()
        })
        .collect()
}

/// The bytes of a level of `layout`'s tight rows: its row's bytes and its
/// rows.
fn tight(layout: &Layout, level: u32) -> (usize, usize) {
    let mip = &layout.mips[usize::try_from(level).unwrap()];
    let row = usize::try_from(mip.width * layout.element_bytes()).unwrap();
    (row, usize::try_from(mip.height).unwrap())
}

/// The image `layout` makes of every piece's texels, its level 0 being
/// title level `shift`.
fn image(layout: &Layout, shift: u32) -> Vec<u8> {
    let mut image = vec![0; usize::try_from(layout.size).unwrap()];
    for level in 0..layout.desc.mips {
        for slice in 0..layout.slices {
            let (row, rows) = tight(layout, level);
            let linear = texels(level + shift, slice, row * rows);
            layout
                .tile(&mut image, level, slice, &linear, row, row * rows)
                .unwrap();
        }
    }
    image
}

/// A range of `kind` of `description` from `first`, of `size` bytes, with
/// no name.
fn range(kind: Kind, description: [u32; 14], first: u32, size: u64) -> Range {
    Range {
        kind,
        texinfo: 0x1000,
        class: 7,
        description,
        first,
        size,
        cpu_read: false,
        shifted: false,
        content: None,
    }
}

/// Writes `bytes` at `at`, as a storage request does.
fn write(at: usize, bytes: &[u8]) {
    let target = std::ptr::with_exposed_provenance_mut::<u8>(at);
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len()) };
}

/// Reads `bytes` into `token` from `offset` of its range, written by one
/// request whose destination is given back.
fn read(layer: &Layer, token: u64, offset: u64, bytes: &[u8]) -> Destination {
    let at = layer.read_into(token, offset, u64::try_from(bytes.len()).unwrap());
    write(at, bytes);
    layer.destination(at, bytes.len())
}

/// Lands `destination` whole, upload memory plain.
fn land(layer: &Layer, destination: Destination) {
    layer.landed_with(destination, true, &Staging::plain);
}

/// What an op did, its textures numbered in the order they first appear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// An upload into a texture.
    Upload(usize),
    /// A card copy from a texture into another.
    Copy(usize, usize),
    /// A token showing a texture.
    Shows(u64, usize),
}

/// What `ops` did, in order.
fn seen(ops: &[Op]) -> Vec<Seen> {
    let mut known: Vec<*const Levels> = Vec::new();
    let mut number = |levels: &Arc<Levels>| {
        let at = Arc::as_ptr(levels);
        known
            .iter()
            .position(|&seen| seen == at)
            .unwrap_or_else(|| {
                known.push(at);
                known.len() - 1
            })
    };
    ops.iter()
        .map(|op| match op {
            Op::Upload { into, .. } => Seen::Upload(number(into)),
            Op::Copy { from, into, .. } => Seen::Copy(number(from), number(into)),
            Op::Shows { token, levels } => Seen::Shows(*token, number(levels)),
        })
        .collect()
}

/// The tight rows of the piece at `placed` in `bytes`.
fn staged_rows(bytes: &[u8], placed: &Placed) -> Vec<u8> {
    let row = usize::try_from(placed.width * 4).unwrap();
    let pitch = usize::try_from(placed.pitch).unwrap();
    let start = usize::try_from(placed.offset).unwrap();
    let rows = usize::try_from(placed.height * placed.depth).unwrap();
    (0..rows)
        .flat_map(|at| bytes[start + at * pitch..start + at * pitch + row].to_vec())
        .collect()
}

/// The pieces, by title level and slice, an upload into a texture of
/// `shape` fills, each checked to hold its piece's texels at its
/// footprint.
fn checked(shape: &Shape, op: &Op) -> Vec<(u32, u32)> {
    let Op::Upload {
        staging, copies, ..
    } = op
    else {
        panic!("not an upload: {op:?}");
    };
    let levels = shape.levels();
    let mut filled = Vec::new();
    for (index, placed) in copies {
        let level = shape.base() + index % levels;
        let slice = index / levels;
        let (row, rows) = tight(shape.layout(), level);
        assert_eq!(placed.offset % 512, 0);
        assert_eq!(
            staged_rows(staging.bytes(), placed),
            texels(level, slice, row * rows),
            "level {level} slice {slice}"
        );
        filled.push((level, slice));
    }
    filled.sort_unstable();
    filled
}

/// Every piece of the levels `levels` of `slices` slices.
fn every(levels: std::ops::Range<u32>, slices: u32) -> Vec<(u32, u32)> {
    levels
        .flat_map(|level| (0..slices).map(move |slice| (level, slice)))
        .collect()
}

/// A token is bit 62, its generation and its index, and the bits a view's
/// record carries name it again; a value of another shape names no token,
/// generation 0 names none, and a generation moves on past its largest to
/// 1, never 0.
#[test]
fn tokens_round_trip() {
    let token = token_of(5, 3);
    assert!(is_token(token));
    assert_eq!(token, TOKEN_BIT | 3 << 24 | 5);
    assert_eq!(parts(token), Some((5, 3)));
    assert_eq!(from_record(record_bits(token)), token);
    assert!(record_bits(token) < 1 << 40);
    assert_eq!(parts(0x1234_5000), None);
    assert_eq!(parts(token | 1 << 50), None);
    assert_eq!(
        parts(from_record(record_bits(0x1234_5000))),
        Some((0x34_5000, 0))
    );
    assert_eq!(next_generation(1), 2);
    assert_eq!(next_generation(u16::MAX), 1);
}

/// A token is never 0 and never of generation 0; released, its index is
/// handed out again under the next generation, and the old token is stale.
#[test]
fn stale_tokens_are_refused() {
    let layer = Layer::new(false);
    let key = description(64, 64, 1, 7);
    let first = layer.hand_out(&range(Kind::Whole, key, 0, 1 << 16));
    let second = layer.hand_out(&range(Kind::Whole, key, 0, 1 << 16));
    assert_ne!(first, second);
    for token in [first, second] {
        let (_, generation) = parts(token).unwrap();
        assert_ne!(generation, 0);
    }
    layer.release(first);
    let again = layer.hand_out(&range(Kind::Whole, key, 0, 1 << 16));
    assert_eq!(parts(again).unwrap().0, parts(first).unwrap().0);
    assert_ne!(again, first);
    assert!(!layer.reads_pending(first));
    assert_eq!(layer.broken(Premise::Stale), 1);
    assert!(!layer.reads_pending(TOKEN_BIT | 1));
    assert_eq!(layer.broken(Premise::Unknown), 1);
    assert_eq!(layer.gauges().tokens, 2);
}

/// Pieces landed join the pieces they meet or touch, and bytes landing
/// twice are counted once and said.
#[test]
fn landed_pieces_merge() {
    let mut landed = BTreeMap::new();
    assert_eq!(cover(&mut landed, 0, 10), (10, false));
    assert_eq!(cover(&mut landed, 20, 30), (10, false));
    assert_eq!(cover(&mut landed, 5, 25), (10, true));
    assert_eq!(landed, BTreeMap::from([(0, 30)]));
    assert_eq!(cover(&mut landed, 30, 40), (10, false));
    assert_eq!(cover(&mut landed, 0, 40), (0, true));
    assert_eq!(landed, BTreeMap::from([(0, 40)]));
}

/// A change completes only once issued with every buffer read for it
/// landed, whatever order its requests land in; its upload comes before
/// the token's showing it.
#[test]
fn changes_complete_once_issued_and_landed() {
    let layer = Layer::new(false);
    let key = description(64, 64, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let whole = image(shape.layout(), 0);
    let token = layer.hand_out(&range(Kind::Whole, key, 0, shape.layout().size));
    let split = usize::try_from(place(shape.layout(), 0, 0).unwrap().0).unwrap();
    let front = read(&layer, token, 0, &whole[..split]);
    let rest = whole.len() - split;
    let at = layer.read_into(
        token,
        u64::try_from(split).unwrap(),
        u64::try_from(rest).unwrap(),
    );
    write(at, &whole[split..]);
    let back_end = layer.destination(at + 4096, rest - 4096);
    let back_start = layer.destination(at, 4096);
    land(&layer, front);
    land(&layer, back_end);
    layer.issued(token);
    assert!(layer.reads_pending(token));
    let mut ops = layer.take();
    assert_eq!(seen(&ops), [Seen::Upload(0)]);
    land(&layer, back_start);
    assert!(!layer.reads_pending(token));
    let shown = layer.shown(token).unwrap();
    assert_eq!(shown.first, 0);
    assert!(Arc::ptr_eq(shown.levels.shape(), &shape));
    ops.extend(layer.take());
    assert_eq!(
        seen(&ops),
        [Seen::Upload(0), Seen::Upload(0), Seen::Shows(token, 0)]
    );
    let mut filled: Vec<(u32, u32)> = ops
        .iter()
        .filter(|op| matches!(op, Op::Upload { .. }))
        .flat_map(|op| checked(&shape, op))
        .collect();
    filled.sort_unstable();
    assert_eq!(filled, every(0..7, 1));
    assert_eq!(layer.gauges().buffers, 0);
}

/// A token's changes complete in the order they were opened: a growth
/// whose reads land first waits for the first residency, and its card copy
/// of the levels it keeps follows the uploads of the texture it copies
/// from, its showing after both.
#[test]
fn changes_complete_in_order() {
    let layer = Layer::new(false);
    let key = description(256, 256, 1, 9);
    let full = shape(&key, 0).unwrap();
    let layout = full.layout();
    let bytes = image(layout, 0);
    let token = layer.hand_out(&range(Kind::InPlace, key, 2, layout.size));
    let end_2 = usize::try_from(place(layout, 2, 0).unwrap().1).unwrap();
    let first = read(&layer, token, 0, &bytes[..end_2]);
    layer.issued(token);
    layer.set_levels(token, 0);
    let start_1 = place(layout, 1, 0).unwrap().0;
    let end_0 = place(layout, 0, 0).unwrap().1;
    let growth = read(
        &layer,
        token,
        start_1,
        &bytes[usize::try_from(start_1).unwrap()..usize::try_from(end_0).unwrap()],
    );
    layer.issued(token);
    land(&layer, growth);
    assert_eq!(seen(&layer.take()), [Seen::Upload(0)]);
    land(&layer, first);
    let ops = layer.take();
    assert_eq!(
        seen(&ops),
        [
            Seen::Upload(0),
            Seen::Shows(token, 0),
            Seen::Copy(0, 1),
            Seen::Shows(token, 1)
        ]
    );
    let held = shape(&key, 2).unwrap();
    assert_eq!(checked(&held, &ops[0]), every(2..9, 1));
    let Op::Copy { pairs, .. } = &ops[2] else {
        panic!("no copy");
    };
    let kept: Vec<(u32, u32)> = (2..9).map(|level| (level - 2, level)).collect();
    assert_eq!(pairs, &kept);
    assert_eq!(layer.count(Count::CardCopies), 7);
    assert_eq!(layer.shown(token).unwrap().first, 2);
    let Op::Shows { levels: grown, .. } = &ops[3] else {
        panic!("no showing");
    };
    assert!(layer.sent(token, grown, 9));
    assert_eq!(grown.sent(), 9);
    assert_eq!(layer.shown(token).unwrap().first, 0);
    assert_eq!(layer.broken(Premise::Misplaced), 0);
}

/// A growth of an in-place texture of two slices whose read brings levels
/// 0 and 1 of the first slice alone misses the second's: with whole levels
/// staying, the complete texture of the first residency stays the token's,
/// no texture shown in its place and the growth counted; without, the
/// incomplete one shows once a drain sends it, as before.
#[test]
fn incomplete_growths_leave_the_complete_texture_shown() {
    for stays in [true, false] {
        let layer = Layer::new(false).staying_whole(stays);
        let key = description(256, 256, 2, 9);
        let full = shape(&key, 0).unwrap();
        let layout = full.layout();
        let bytes = image(layout, 0);
        let token = layer.hand_out(&range(Kind::InPlace, key, 2, layout.size));
        let first = read(&layer, token, 0, &bytes);
        land(&layer, first);
        layer.issued(token);
        let complete = layer.shown(token).unwrap();
        assert_eq!(complete.first, 2);
        drop(layer.take());
        layer.set_levels(token, 0);
        let start = usize::try_from(place(layout, 1, 0).unwrap().0).unwrap();
        let end = usize::try_from(place(layout, 0, 0).unwrap().1).unwrap();
        let growth = read(
            &layer,
            token,
            u64::try_from(start).unwrap(),
            &bytes[start..end],
        );
        land(&layer, growth);
        layer.issued(token);
        let exchanged: Vec<Arc<Levels>> = layer
            .take()
            .into_iter()
            .filter_map(|op| match op {
                Op::Shows { levels, .. } => Some(levels),
                _ => None,
            })
            .collect();
        assert_eq!(exchanged.is_empty(), stays);
        assert_eq!(layer.count(Count::KeptBack), u64::from(stays));
        for levels in &exchanged {
            layer.sent(token, levels, 2);
        }
        let now = layer.shown(token).unwrap();
        assert_eq!(Arc::ptr_eq(&now.levels, &complete.levels), stays);
        assert_eq!(now.first, if stays { 2 } else { 0 });
    }
}

/// A token's first texture shows at once; the textures after it, sent by
/// no drain yet, wait behind it, and the drain that sends one makes it the
/// token's, those that waited before it passed over.
#[test]
fn textures_wait_for_the_drain_that_sends_them() {
    let layer = Layer::new(false);
    let key = description(256, 256, 1, 9);
    let token = layer.hand_out(&range(Kind::InPlace, key, 2, 1 << 20));
    layer.issued(token);
    for first in [1, 0] {
        layer.set_levels(token, first);
        layer.issued(token);
    }
    let shows: Vec<Arc<Levels>> = layer
        .take()
        .into_iter()
        .filter_map(|op| match op {
            Op::Shows { levels, .. } => Some(levels),
            _ => None,
        })
        .collect();
    assert_eq!(shows.len(), 3);
    assert_eq!(layer.shown(token).unwrap().first, 2);
    assert_eq!(layer.gauges().waiting, 2);
    assert!(layer.sent(token, &shows[2], 4));
    assert_eq!(layer.shown(token).unwrap().first, 0);
    assert_eq!(layer.gauges().waiting, 0);
    assert!(!layer.sent(token, &shows[1], 4));
    assert_eq!(layer.shown(token).unwrap().first, 0);
    layer.release(token);
    assert!(layer.shown(token).is_none());
}

/// The growth's own upload, landed before the first residency completed,
/// holds the finer levels it read, at the footprints of the texture of the
/// levels from 0.
#[test]
fn partial_buffers_detile_the_levels_they_hold_whole() {
    let layer = Layer::new(false);
    let key = description(256, 256, 1, 9);
    let full = shape(&key, 0).unwrap();
    let layout = full.layout();
    let bytes = image(layout, 0);
    let token = layer.hand_out(&range(Kind::InPlace, key, 2, layout.size));
    layer.issued(token);
    layer.set_levels(token, 0);
    let start = usize::try_from(place(layout, 1, 0).unwrap().0).unwrap();
    let end = usize::try_from(place(layout, 0, 0).unwrap().1).unwrap();
    let growth = read(
        &layer,
        token,
        u64::try_from(start).unwrap(),
        &bytes[start..end],
    );
    layer.issued(token);
    land(&layer, growth);
    let ops = layer.take();
    let upload = ops
        .iter()
        .find(|op| matches!(op, Op::Upload { .. }))
        .unwrap();
    assert_eq!(checked(&full, upload), every(0..2, 1));
}

/// A buffer holding a level only in part detiles what it holds whole; the
/// piece it cuts is said misplaced and stays out of the upload.
#[test]
fn pieces_cut_by_a_buffer_are_misplaced() {
    let layer = Layer::new(false);
    let key = description(256, 256, 1, 9);
    let held = shape(&key, 2).unwrap();
    let layout = held.layout();
    let bytes = image(layout, 0);
    let token = layer.hand_out(&range(Kind::InPlace, key, 2, layout.size));
    let short = usize::try_from(place(layout, 2, 0).unwrap().1).unwrap() - 1024;
    let cut = read(&layer, token, 0, &bytes[..short]);
    layer.issued(token);
    land(&layer, cut);
    let ops = layer.take();
    assert_eq!(checked(&held, &ops[0]), every(3..9, 1));
    assert_eq!(seen(&ops), [Seen::Upload(0), Seen::Shows(token, 0)]);
    assert!(layer.broken(Premise::Misplaced) >= 1);
}

/// A buffer holding a whole array's image detiles every level of every
/// slice.
#[test]
fn whole_buffers_detile_every_piece() {
    let layer = Layer::new(false);
    let key = description(128, 128, 3, 8);
    let shape = shape(&key, 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let token = layer.hand_out(&range(Kind::Whole, key, 0, shape.layout().size));
    let whole = read(&layer, token, 0, &bytes);
    layer.issued(token);
    land(&layer, whole);
    let ops = layer.take();
    assert_eq!(seen(&ops), [Seen::Upload(0), Seen::Shows(token, 0)]);
    assert_eq!(checked(&shape, &ops[0]), every(0..8, 3));
}

/// A whole cube range from a first level past 0 is the image of the
/// description cut to that level, its faces one such image apart: its
/// pieces are detiled by that layout into the levels they are of.
#[test]
fn whole_cube_ranges_detile_by_the_cut_layout() {
    let layer = Layer::new(false);
    let key = description(64, 64, 6, 7);
    let cut = shifted(&key, 2).unwrap();
    assert_eq!(cut.layout().desc.width, 16);
    assert_eq!(cut.layout().desc.mips, 5);
    let bytes = image(cut.layout(), 2);
    let mut asked = range(Kind::Whole, key, 2, cut.layout().size);
    asked.shifted = true;
    let token = layer.hand_out(&asked);
    let whole = read(&layer, token, 0, &bytes);
    layer.issued(token);
    land(&layer, whole);
    let ops = layer.take();
    let held = shape(&key, 2).unwrap();
    assert_eq!(held.levels(), 5);
    assert_eq!(seen(&ops), [Seen::Upload(0), Seen::Shows(token, 0)]);
    assert_eq!(checked(&held, &ops[0]), every(2..7, 6));
}

/// The layout of one plane of `dimension` in `swizzle`, `depth` deep, of
/// `samples` samples, for refusals.
fn plane(dimension: Dimension, swizzle: u32, depth: u32, samples: u32) -> Layout {
    let desc = Desc {
        dimension,
        width: 64,
        height: 64,
        depth,
        mips: if samples > 1 { 1 } else { 4 },
        element_log2: 2,
        block: 1,
        samples,
        swizzle: Swizzle(swizzle),
        depth_stencil: false,
    };
    Layout::new(&desc, Pipes::SeriesX).unwrap()
}

/// A part of a thick volume's, a thin volume's or a multisampled texture's
/// image is refused, as its slices are not the title's; their whole image
/// is not.
#[test]
fn thick_volume_and_multisampled_parts_are_refused() {
    let thick = plane(Dimension::D3, 5, 8, 1);
    assert!(thick.thick);
    let thin = plane(Dimension::D3, 0, 8, 1);
    assert!(!thin.thick);
    let samples = plane(Dimension::D2, 27, 1, 4);
    for layout in [&thick, &thin, &samples] {
        let bytes = vec![0; usize::try_from(layout.size).unwrap()];
        let part = Read {
            new: (0, layout.desc.mips),
            offset: 4096,
            bytes: &bytes[4096..],
            image: None,
            cpu: false,
            check: false,
        };
        assert_eq!(pieces(layout, 0, &part), (Vec::new(), true));
        let whole = Read {
            offset: 0,
            bytes: &bytes,
            ..part
        };
        let (found, misplaced) = pieces(layout, 0, &whole);
        assert!(!misplaced);
        assert_eq!(found.len(), usize::try_from(layout.desc.mips).unwrap());
    }
}

/// A token released with reads still to land drops their buffers as they
/// land: no upload, no showing, nothing left registered.
#[test]
fn released_tokens_drop_their_buffers_as_they_land() {
    let layer = Layer::new(false);
    let key = description(64, 64, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let token = layer.hand_out(&range(Kind::Whole, key, 0, shape.layout().size));
    let pending = read(&layer, token, 0, &bytes);
    layer.issued(token);
    layer.release(token);
    assert_eq!(layer.broken(Premise::Unlanded), 1);
    assert_eq!(layer.gauges().buffers, 1);
    land(&layer, pending);
    assert!(layer.take().is_empty());
    assert_eq!(layer.gauges().buffers, 0);
    assert!(layer.shown(token).is_none());
    assert_eq!(layer.gauges().tokens, 0);
}

/// A buffer landed whole while the host has no upload memory waits for a
/// drain, its change open; detiled again there, the change completes.
#[test]
fn buffers_without_upload_memory_wait_for_a_drain() {
    let layer = Layer::new(false);
    let key = description(64, 64, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let token = layer.hand_out(&range(Kind::Whole, key, 0, shape.layout().size));
    let whole = read(&layer, token, 0, &bytes);
    layer.issued(token);
    layer.landed_with(whole, true, &|_: u64| None::<Staging>);
    assert_eq!(layer.count(Count::NoUpload), 1);
    assert_eq!(layer.gauges().deferred, 1);
    assert!(layer.take().is_empty());
    assert!(layer.reads_pending(token));
    assert_eq!(layer.retry_with(&Staging::plain), 1);
    let ops = layer.take();
    assert_eq!(seen(&ops), [Seen::Upload(0), Seen::Shows(token, 0)]);
    assert_eq!(checked(&shape, &ops[0]), every(0..7, 1));
}

/// A token handed out with the processor's reads keeps its level 0 as a
/// plain image of tight rows once detiled.
#[test]
fn processor_reads_get_level_0_as_a_plain_image() {
    let layer = Layer::new(false);
    let key = description(64, 32, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let mut asked = range(Kind::Whole, key, 0, shape.layout().size);
    asked.cpu_read = true;
    let token = layer.hand_out(&asked);
    assert!(layer.cpu_image(token).is_none());
    let whole = read(&layer, token, 0, &bytes);
    layer.issued(token);
    land(&layer, whole);
    let level = layer.cpu_image(token).unwrap();
    assert_eq!((level.width, level.height, level.depth), (64, 32, 1));
    assert_eq!((level.row_bytes, level.rows), (256, 32));
    assert_eq!(&*level.bytes, &texels(0, 0, 256 * 32)[..]);
}

/// A change of a name the store holds reads nothing: answered from a
/// texture a token shows, or from a kept one once its last user let it go,
/// it shows that texture with no upload; one of another first level is not
/// answered.
#[test]
fn answered_changes_make_no_read() {
    let layer = Layer::new(true);
    let key = description(64, 64, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let mut asked = range(Kind::Whole, key, 0, shape.layout().size);
    asked.content = Some(Content {
        path: 0xABCD,
        index: 3,
    });
    let token = layer.hand_out(&asked);
    assert!(layer.wants_reads(token));
    let whole = read(&layer, token, 0, &bytes);
    layer.issued(token);
    land(&layer, whole);
    let made = layer.shown(token).unwrap().levels;
    made.note_bytes(1 << 20);
    layer.take();
    let beside = layer.hand_out(&asked);
    assert!(!layer.wants_reads(beside));
    layer.issued(beside);
    assert_eq!(seen(&layer.take()), [Seen::Shows(beside, 0)]);
    assert!(Arc::ptr_eq(&layer.shown(beside).unwrap().levels, &made));
    assert_eq!(layer.count(Count::FromShown), 1);
    layer.release(token);
    layer.release(beside);
    assert_eq!(layer.gauges().kept, 1);
    let kept_again = layer.hand_out(&asked);
    assert!(!layer.wants_reads(kept_again));
    layer.issued(kept_again);
    assert!(Arc::ptr_eq(&layer.shown(kept_again).unwrap().levels, &made));
    assert_eq!(layer.count(Count::FromKept), 1);
    assert_eq!(layer.gauges().kept, 0);
    let mut other = asked;
    other.first = 1;
    let elsewhere = layer.hand_out(&other);
    assert!(layer.wants_reads(elsewhere));
    assert_eq!(layer.count(Count::Reads), 1);
}

/// The ten words of a shader view of `dimension` from `first`, `count`
/// levels, with the clamp `clamp` at its word for the dimension.
fn view_words(dimension: u32, first: u32, count: u32, clamp: f32) -> [u32; 10] {
    let mut words = [0_u32; 10];
    words[0] = 28;
    words[1] = dimension;
    words[4] = first;
    words[5] = count;
    let at = match dimension {
        4 => 7,
        5 => 9,
        3 | 10 => 8,
        _ => 6,
    };
    words[at] = clamp.to_bits();
    words
}

/// A view of a token's texture is moved to it: its first level held to the
/// levels the texture holds and counted from its level 0, the levels it
/// asks ending where the title's do, all of them staying so, and its clamp
/// moved down by the title level of the texture's level 0, at least 0; a
/// buffer view stays as it is.
#[test]
fn views_move_to_the_texture_shown() {
    let held = shape(&description(256, 256, 1, 9), 2).unwrap();
    assert_eq!((held.base(), held.held(), held.levels()), (2, 2, 7));
    let moved = moved_view(view_words(4, 3, u32::MAX, 0.0), &held);
    assert_eq!(
        (moved[4], moved[5], f32::from_bits(moved[7])),
        (1, u32::MAX, 0.0)
    );
    let below = moved_view(view_words(4, 0, 4, 2.5), &held);
    assert_eq!((below[4], below[5], f32::from_bits(below[7])), (0, 2, 0.5));
    let last = moved_view(view_words(4, 8, 1, 1.0), &held);
    assert_eq!((last[4], last[5], f32::from_bits(last[7])), (6, 1, 0.0));
    let past = moved_view(view_words(4, 12, 3, 0.0), &held);
    assert_eq!((past[4], past[5]), (6, 1));
    let array = moved_view(view_words(5, 4, u32::MAX, 3.0), &held);
    assert_eq!((array[4], f32::from_bits(array[9])), (2, 1.0));
    let cube = moved_view(view_words(9, 2, 2, 2.0), &held);
    assert_eq!((cube[4], cube[5], f32::from_bits(cube[6])), (0, 2, 0.0));
    let buffer = view_words(1, 5, 7, 0.0);
    assert_eq!(moved_view(buffer, &held), buffer);
    let mut blocks = description(1024, 1024, 1, 11);
    blocks[8] = 71;
    let coarse = shape(&blocks, 9).unwrap();
    assert_eq!((coarse.base(), coarse.held(), coarse.levels()), (8, 9, 3));
    let moved = moved_view(view_words(4, 9, u32::MAX, 0.0), &coarse);
    assert_eq!(moved[4], 1);
    let low = moved_view(view_words(4, 8, u32::MAX, 0.0), &coarse);
    assert_eq!(low[4], 1);
}

/// A slot shows a token's texture only once its copies are ahead of every
/// list that can read it, sent and every submission before its drain's
/// finished, the texture shown before it until then; the token's slots are
/// due to be made again once it is, with the textures shown before it.
#[test]
fn textures_show_once_ahead_of_every_reader() {
    let layer = Layer::new(false);
    let key = description(256, 256, 1, 9);
    let token = layer.hand_out(&range(Kind::InPlace, key, 2, 1 << 20));
    layer.issued(token);
    let first = layer.shown(token).unwrap().levels;
    assert!(layer.readable(token, 100).is_none());
    assert!(!layer.sent(token, &first, 5));
    assert!(layer.readable(token, 3).is_none());
    assert!(layer.due(3).is_empty());
    assert!(Arc::ptr_eq(
        &layer.readable(token, 4).unwrap().levels,
        &first
    ));
    let due = layer.due(4);
    assert_eq!(due.len(), 1);
    assert!(due[0].1.is_empty());
    layer.set_levels(token, 0);
    layer.issued(token);
    let Some(Op::Shows { levels: grown, .. }) = layer.take().pop() else {
        panic!("no showing");
    };
    assert!(Arc::ptr_eq(
        &layer.readable(token, 100).unwrap().levels,
        &first
    ));
    assert!(layer.sent(token, &grown, 8));
    assert!(Arc::ptr_eq(
        &layer.readable(token, 6).unwrap().levels,
        &first
    ));
    assert!(layer.due(6).is_empty());
    assert!(Arc::ptr_eq(
        &layer.readable(token, 7).unwrap().levels,
        &grown
    ));
    let due = layer.due(7);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].0, token);
    assert!(Arc::ptr_eq(&due[0].1[0].levels, &first));
    assert!(layer.due(7).is_empty());
    assert!(Arc::ptr_eq(
        &layer.readable(token, 7).unwrap().levels,
        &grown
    ));
}

/// `asked` named by content `index` of one file, as the store keeps
/// textures by.
fn named(mut asked: Range, index: u32) -> Range {
    asked.content = Some(Content {
        path: 0xABCD,
        index,
    });
    asked
}

/// The texture `token` shows once its open change read `bytes` whole and
/// they landed, noted made with `made` bytes on the card.
fn landed_whole(layer: &Layer, token: u64, bytes: &[u8], made: u64) -> Arc<Levels> {
    let whole = read(layer, token, 0, bytes);
    layer.issued(token);
    land(layer, whole);
    let levels = layer.shown(token).unwrap().levels;
    levels.note_bytes(made);
    levels
}

/// A name the store keeps, asked for with another description, is not
/// found (said), and its change reads.
#[test]
fn kept_names_of_another_description_are_not_found() {
    let layer = Layer::new(true);
    let key = description(64, 64, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let asked = named(range(Kind::Whole, key, 0, shape.layout().size), 3);
    let token = layer.hand_out(&asked);
    landed_whole(&layer, token, &image(shape.layout(), 0), 1 << 20);
    layer.release(token);
    assert_eq!(layer.gauges().kept, 1);
    let mut other = asked;
    other.description = description(32, 32, 1, 6);
    let elsewhere = layer.hand_out(&other);
    assert!(layer.wants_reads(elsewhere));
    assert_eq!(layer.count(Count::NotFound), 2);
    assert_eq!(layer.broken(Premise::KeptOtherDescription), 1);
    assert_eq!(layer.gauges().kept, 1);
}

/// A texture of the store the host had no memory for is not found.
#[test]
fn unmade_textures_are_not_found() {
    let layer = Layer::new(true);
    let key = description(64, 64, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let asked = named(range(Kind::Whole, key, 0, shape.layout().size), 3);
    let token = layer.hand_out(&asked);
    landed_whole(&layer, token, &image(shape.layout(), 0), 1 << 20).note_unmade();
    let beside = layer.hand_out(&asked);
    assert!(layer.wants_reads(beside));
    assert_eq!(layer.count(Count::FromShown), 0);
    assert_eq!(layer.count(Count::NotFound), 2);
}

/// A texture completed while another of its name has users is shown but
/// not indexed, and letting it go keeps nothing.
#[test]
fn textures_of_a_name_with_users_are_not_indexed() {
    let layer = Layer::new(true);
    let key = description(64, 64, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let asked = named(range(Kind::Whole, key, 0, shape.layout().size), 3);
    let first = layer.hand_out(&asked);
    let second = layer.hand_out(&asked);
    let made = landed_whole(&layer, first, &bytes, 1 << 20);
    let other = landed_whole(&layer, second, &bytes, 1 << 20);
    assert!(!Arc::ptr_eq(&made, &other));
    assert_eq!(layer.count(Count::NotIndexed), 1);
    layer.release(second);
    assert_eq!(layer.gauges().kept, 0);
    layer.release(first);
    assert_eq!(layer.gauges().kept, 1);
}

/// A texture completed while another of its name is kept takes its place
/// in the store, and the next change of the name is answered with it.
#[test]
fn newer_textures_supersede_kept_ones() {
    let layer = Layer::new(true);
    let key = description(64, 64, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let asked = named(range(Kind::Whole, key, 0, shape.layout().size), 3);
    let first = layer.hand_out(&asked);
    let second = layer.hand_out(&asked);
    landed_whole(&layer, first, &bytes, 1 << 20);
    layer.release(first);
    assert_eq!(layer.gauges().kept, 1);
    let newer = landed_whole(&layer, second, &bytes, 2 << 20);
    assert_eq!(layer.count(Count::Superseded), 1);
    assert_eq!(layer.gauges().kept, 0);
    let third = layer.hand_out(&asked);
    assert!(!layer.wants_reads(third));
    layer.issued(third);
    assert!(Arc::ptr_eq(&layer.shown(third).unwrap().levels, &newer));
}

/// A layer keeping one texture of each of `sizes` bytes, each named apart,
/// kept in that order.
fn kept_layer(sizes: &[u64]) -> Layer {
    let layer = Layer::new(true);
    let key = description(64, 64, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let bytes = image(shape.layout(), 0);
    for (index, &size) in (0_u32..).zip(sizes) {
        let token = layer.hand_out(&named(
            range(Kind::Whole, key, 0, shape.layout().size),
            index,
        ));
        landed_whole(&layer, token, &bytes, size);
        layer.release(token);
    }
    layer
}

/// Kept textures go least recently kept first until the blocks have the
/// room the figures ask for, once a frame; bytes dropped count as room
/// while their submissions run or for three frames, then no more. The
/// card's use they are kept under never passes the line copies of title
/// memory are kept under.
#[test]
fn kept_textures_go_least_recent_first_against_the_figures() {
    let layer = kept_layer(&[1 << 20, 2 << 20, 4 << 20]);
    let mut figures = Figures {
        used: 0,
        budget: 1 << 30,
        line: 0,
        free: 0,
        started: 10,
        finished: 5,
        frame: 1,
    };
    assert_eq!(figures.target(), 768 << 20);
    assert_eq!(figures.reserve(), 256 << 20);
    assert_eq!(
        Figures {
            line: 900 << 20,
            ..figures
        }
        .target(),
        768 << 20
    );
    assert_eq!(
        Figures {
            line: 700 << 20,
            ..figures
        }
        .target(),
        700 << 20
    );
    figures.used = figures.target() - figures.reserve() + (2 << 20);
    layer.trim(Some(&figures), 1);
    assert_eq!(layer.gauges().kept, 1);
    assert_eq!(layer.gauges().kept_bytes, 4 << 20);
    assert_eq!(layer.count(Count::DroppedBytes), 3 << 20);
    layer.trim(Some(&figures), 1);
    layer.trim(Some(&figures), 2);
    assert_eq!(layer.gauges().kept, 1);
    figures.finished = 10;
    layer.trim(Some(&figures), 5);
    assert_eq!(layer.gauges().kept, 0);
    assert_eq!(layer.count(Count::Dropped), 3);
    assert_eq!(layer.figures(), Some(figures));
}

/// Hands out to `layer`, lands and releases one whole texture of the test
/// description named by `index`, made at `size` bytes.
fn release_one(layer: &Layer, index: u32, size: u64) {
    let key = description(64, 64, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let token = layer.hand_out(&named(
        range(Kind::Whole, key, 0, shape.layout().size),
        index,
    ));
    landed_whole(layer, token, &bytes, size);
    layer.release(token);
}

/// With textures let go, one whose users go while the last look at the
/// card's memory leaves no room for it, every texture kept with it, goes
/// at once, counted with its bytes, and is never kept; after a look with
/// room the next is kept; a layer that does not let go keeps it until the
/// next trim drops it. A layer letting go looks at the card's memory once
/// every [`FIGURES_FRAMES`] frames while it keeps nothing, one that does
/// not never.
#[test]
fn textures_with_no_room_go_at_once() {
    use super::kept::FIGURES_FRAMES;
    let short = Figures {
        used: 1 << 30,
        budget: 1 << 30,
        line: 0,
        free: 0,
        started: 10,
        finished: 5,
        frame: 1,
    };
    let roomy = Figures { used: 0, ..short };
    let layer = Layer::new(true).letting_go(true);
    release_one(&layer, 0, 1 << 20);
    layer.trim(Some(&short), 1);
    assert_eq!((layer.gauges().kept, layer.count(Count::Dropped)), (0, 1));
    release_one(&layer, 1, 2 << 20);
    assert_eq!(layer.gauges().kept, 0);
    assert_eq!(
        (layer.count(Count::LetGo), layer.count(Count::LetGoBytes)),
        (1, 2 << 20)
    );
    assert_eq!(layer.count(Count::KeptEntered), 1);
    layer.trim_with(FIGURES_FRAMES + 1, || Some(roomy));
    release_one(&layer, 2, 4 << 20);
    assert_eq!(layer.gauges().kept, 1);
    assert_eq!(layer.count(Count::LetGo), 1);
    let plain = Layer::new(true);
    release_one(&plain, 0, 1 << 20);
    plain.trim(Some(&short), 1);
    release_one(&plain, 1, 2 << 20);
    assert_eq!(plain.gauges().kept, 1);
    assert_eq!(plain.count(Count::LetGo), 0);
    for (layer, looked) in [
        (Layer::new(true).letting_go(true), 2),
        (Layer::new(true), 0),
    ] {
        let mut looks = 0;
        for frame in 0..2 * FIGURES_FRAMES {
            layer.trim_with(frame, || {
                looks += 1;
                Some(roomy)
            });
        }
        assert_eq!(looks, looked);
    }
}

/// A store keeping only under the target lets a texture whose users go
/// go at once while the last look has the card's use over the target,
/// though the blocks have the room the trim asks, counted apart; at or
/// under the target, or with the switch off, it is kept as before.
#[test]
fn nothing_is_kept_over_the_target() {
    let over = Figures {
        used: 800 << 20,
        budget: 1 << 30,
        line: 0,
        free: 600 << 20,
        started: 10,
        finished: 5,
        frame: 1,
    };
    let under = Figures {
        used: 700 << 20,
        ..over
    };
    let layer = Layer::new(true).letting_go(true).keeping_under_target(true);
    release_one(&layer, 0, 1 << 20);
    layer.trim(Some(&over), 1);
    assert_eq!(layer.gauges().kept, 1);
    release_one(&layer, 1, 2 << 20);
    assert_eq!(layer.gauges().kept, 1);
    assert_eq!(
        (
            layer.count(Count::LetGo),
            layer.count(Count::LetGoBytes),
            layer.count(Count::LetGoOver)
        ),
        (1, 2 << 20, 1)
    );
    layer.trim(Some(&under), 2);
    release_one(&layer, 2, 4 << 20);
    assert_eq!(layer.gauges().kept, 2);
    assert_eq!(layer.count(Count::LetGoOver), 1);
    let plain = Layer::new(true).letting_go(true);
    release_one(&plain, 0, 1 << 20);
    plain.trim(Some(&over), 1);
    release_one(&plain, 1, 2 << 20);
    assert_eq!(plain.gauges().kept, 2);
    assert_eq!(plain.count(Count::LetGo), 0);
}

/// A store giving way with the caches on the card keeps nothing past the
/// kept levels' line, three quarters of the reserve under the target: the
/// trim drops every texture kept though the blocks have the room it asks,
/// and one whose users go goes at once; at the line it keeps as before, as
/// a store that does not give way does past it.
#[test]
fn kept_levels_give_way_past_their_line() {
    let at_line = Figures {
        used: 576 << 20,
        budget: 1 << 30,
        line: 0,
        free: 600 << 20,
        started: 10,
        finished: 5,
        frame: 1,
    };
    assert_eq!(at_line.kept_line(), at_line.used);
    let past = Figures {
        used: at_line.used + 1,
        ..at_line
    };
    let layer = kept_layer(&[1 << 20, 2 << 20]).giving_way(true);
    layer.trim(Some(&at_line), 1);
    assert_eq!(layer.gauges().kept, 2);
    layer.trim(Some(&past), 2);
    assert_eq!(layer.gauges().kept, 0);
    assert_eq!(
        (
            layer.count(Count::Dropped),
            layer.count(Count::DroppedBytes)
        ),
        (2, 3 << 20)
    );
    release_one(&layer, 2, 4 << 20);
    assert_eq!(layer.gauges().kept, 0);
    assert_eq!(
        (layer.count(Count::LetGo), layer.count(Count::LetGoBytes)),
        (1, 4 << 20)
    );
    let plain = kept_layer(&[1 << 20, 2 << 20]);
    plain.trim(Some(&past), 1);
    release_one(&plain, 2, 4 << 20);
    assert_eq!(plain.gauges().kept, 3);
    assert_eq!(plain.count(Count::LetGo), 0);
}

/// With no figures for the card's memory nothing is kept (said).
#[test]
fn no_figures_keep_nothing() {
    let layer = kept_layer(&[1 << 20, 2 << 20]);
    layer.trim(None, 1);
    assert_eq!(layer.gauges().kept, 0);
    assert_eq!(layer.broken(Premise::NoBudget), 1);
}

/// With the check, a change the store answered still reads, its pieces
/// detiled with nothing uploaded and compared with the store's texture:
/// the same bytes match piece for piece, other bytes differ (said).
#[test]
fn checked_answers_compare_what_they_read_again() {
    let layer = Layer::new(true).checking(true);
    let key = description(64, 64, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let asked = named(range(Kind::Whole, key, 0, shape.layout().size), 3);
    let token = layer.hand_out(&asked);
    let made = landed_whole(&layer, token, &bytes, 1 << 20);
    layer.take();
    let again = layer.hand_out(&asked);
    assert!(layer.wants_reads(again));
    let whole = read(&layer, again, 0, &bytes);
    layer.issued(again);
    land(&layer, whole);
    assert_eq!(seen(&layer.take()), [Seen::Shows(again, 0)]);
    assert!(Arc::ptr_eq(&layer.shown(again).unwrap().levels, &made));
    assert_eq!(layer.count(Count::KeptSame), 7);
    assert_eq!(layer.count(Count::KeptDifferent), 0);
    let changed = layer.hand_out(&asked);
    let whole = read(&layer, changed, 0, &image(shape.layout(), 1));
    layer.issued(changed);
    land(&layer, whole);
    assert_eq!(layer.count(Count::KeptDifferent), 7);
    assert_eq!(layer.broken(Premise::KeptDiffers), 1);
    assert_eq!(layer.broken(Premise::KeptRead), 0);
}

/// A layer holding one loaded token for the test texture of 64 by 32
/// texels and seven levels, detiled into plain memory from `bytes`.
fn loaded(layer: &Layer, bytes: &[u8]) -> u64 {
    let key = description(64, 32, 1, 7);
    let asked = range(Kind::Loaded, key, 0, u64::try_from(bytes.len()).unwrap());
    layer
        .hand_out_loaded_with(&asked, bytes.as_ptr().addr(), &Staging::plain)
        .unwrap()
}

/// A loaded texture is detiled whole at its hand-out from the title memory
/// given, its upload queued and the token showing it in its turn, every
/// piece's texels where they belong, and its memory noted for the
/// placement's end on this thread.
#[test]
fn loaded_textures_are_detiled_at_their_hand_out() {
    let layer = Layer::new(false);
    let shape = shape(&description(64, 32, 1, 7), 0).unwrap();
    let bytes = image(shape.layout(), 0);
    take_placed();
    let token = loaded(&layer, &bytes);
    let ops = layer.take();
    assert_eq!(seen(&ops), [Seen::Upload(0), Seen::Shows(token, 0)]);
    assert_eq!(checked(&shape, &ops[0]), every(0..7, 1));
    assert_eq!(take_placed(), [(bytes.as_ptr().addr(), bytes.len())]);
    assert_eq!(layer.count(Count::HandedLoaded), 1);
    assert_eq!(layer.gauges().tokens, 1);
}

/// While no drain has sent a loaded token's texture its level images come
/// from the upload memory it was detiled into, tight rows of each level's
/// texels, kept once asked; once sent, a level not asked before is read
/// back from the card, and with no texture made there none is had (said).
#[test]
fn loaded_level_images_come_from_upload_memory_until_sent() {
    let layer = Layer::new(false);
    let shape = shape(&description(64, 32, 1, 7), 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let token = loaded(&layer, &bytes);
    for level in 0..6 {
        let image = layer.level_image(token, level, 0).unwrap();
        let (row, rows) = tight(shape.layout(), level);
        assert_eq!(
            (image.row_bytes, image.rows),
            (u32::try_from(row).unwrap(), u32::try_from(rows).unwrap())
        );
        assert_eq!(&*image.bytes, &texels(level, 0, row * rows)[..]);
    }
    assert_eq!(layer.count(Count::ImagesStaged), 6);
    layer.level_image(token, 3, 0).unwrap();
    assert_eq!(layer.count(Count::ImagesStaged), 6);
    let shown = layer.shown(token).unwrap().levels;
    layer.sent(token, &shown, 9);
    assert!(layer.level_image(token, 3, 0).is_some());
    assert!(layer.level_image(token, 6, 0).is_none());
    assert_eq!(layer.broken(Premise::NotReadBack), 1);
}

/// The start of a loaded token's memory is made again from its level
/// images as the title laid it out, a part of it or the whole.
#[test]
fn loaded_memory_starts_are_tiled_back() {
    let layer = Layer::new(false);
    let shape = shape(&description(64, 32, 1, 7), 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let token = loaded(&layer, &bytes);
    assert_eq!(layer.memory_start(token, 4096).unwrap(), bytes[..4096]);
    assert_eq!(layer.memory_start(token, bytes.len()).unwrap(), bytes);
}

/// A loaded token lives while its memory field or an object made at it
/// names it and goes once neither does; one its field did not name when
/// made, with no object, goes at once and is counted.
#[test]
fn loaded_tokens_go_once_nothing_names_them() {
    let layer = Layer::new(false);
    let shape = shape(&description(64, 32, 1, 7), 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let token = loaded(&layer, &bytes);
    layer.field_names(token, true);
    assert!(layer.object_made(token).is_some());
    layer.field_names(token, false);
    assert_eq!(layer.gauges().tokens, 1);
    layer.object_gone(token);
    assert_eq!(layer.gauges().tokens, 0);
    let unnamed = loaded(&layer, &bytes);
    layer.field_names(unnamed, false);
    assert_eq!(layer.gauges().tokens, 0);
    assert_eq!(layer.count(Count::LoadedReleased), 2);
    assert_eq!(layer.count(Count::NamedByNothing), 1);
}

/// A loaded token taken for a streamed one, or a streamed range handed out
/// as loaded, is refused and said.
#[test]
fn loaded_and_streamed_kinds_are_not_mixed() {
    let layer = Layer::new(false);
    let key = description(64, 32, 1, 7);
    let shape = shape(&key, 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let streamed = range(Kind::Whole, key, 0, shape.layout().size);
    assert!(
        layer
            .hand_out_loaded_with(&streamed, bytes.as_ptr().addr(), &Staging::plain)
            .is_none()
    );
    let token = loaded(&layer, &bytes);
    layer.set_levels(token, 2);
    assert_eq!(layer.broken(Premise::KindsMixed), 2);
}

/// Two tokens stand for one streamed texture while both live and the title
/// streams them, whole or in place, for one texinfo, as a swap's old and new
/// ranges do; a token is its own texture; another texinfo's token of the
/// same description is another texture, as is any other loaded token, and a
/// released token stands for none.
#[test]
fn tokens_of_one_texinfo_are_one_texture() {
    let layer = Layer::new(false);
    let key = description(64, 64, 1, 7);
    let size = 1 << 16;
    let coarse = layer.hand_out(&range(Kind::Whole, key, 2, size));
    let fine = layer.hand_out(&range(Kind::Whole, key, 0, size));
    let in_place = layer.hand_out(&range(Kind::InPlace, key, 0, size));
    let other = layer.hand_out(&Range {
        texinfo: 0x2000,
        ..range(Kind::Whole, key, 0, size)
    });
    assert!(layer.same_texture(coarse, coarse));
    assert!(layer.same_texture(coarse, fine) && layer.same_texture(fine, in_place));
    assert!(!layer.same_texture(coarse, other) && !layer.same_texture(other, fine));
    let shape = shape(&description(64, 32, 1, 7), 0).unwrap();
    let bytes = image(shape.layout(), 0);
    let first = loaded(&layer, &bytes);
    let second = loaded(&layer, &bytes);
    take_placed();
    assert!(layer.same_texture(first, first));
    assert!(!layer.same_texture(first, second) && !layer.same_texture(first, coarse));
    layer.release(coarse);
    assert!(!layer.same_texture(coarse, fine) && !layer.same_texture(fine, coarse));
}
