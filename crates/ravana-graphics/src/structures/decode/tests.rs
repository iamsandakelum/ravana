//! The console's geometry formats unpacked: a packed index buffer's bytes
//! found from its head and block records, what each unpack writes and
//! dispatches, and, on the card, packed indices and quantised positions
//! written out as the host builds from them.

use std::sync::PoisonError;

use super::{Pass, Unpack, packed_len, ready, record};
use crate::list::host::HostList;
use crate::memory::factory::{Buffer, Kind, make};

/// The words of a packed index buffer of two triangles in one block whose
/// first index is `base`: (0, 1, 2) and (2, 1, 3) of the indices 10 to 13.
fn packed(base: u32) -> Vec<u32> {
    let record = [((base >> 16) & 1) << 14, base & 0xFFFF, 0, 0];
    let triangles = [(1 << 7) | (2 << 14), 2 | (1 << 7) | (3 << 14)];
    let mut words = vec![1, 2, 0];
    words.extend(record);
    words.extend(triangles);
    words.extend([0x000B_000A, 0x000D_000C]);
    words
}

/// The bytes of `words`, little-endian.
fn bytes_of(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// A packed index buffer's bytes run past its triangle dwords to its
/// furthest block's first index and 128 corners past it; one whose head
/// cannot be read has none.
#[test]
fn packed_buffers_reach_their_furthest_block() {
    let near = bytes_of(&packed(0));
    let at = u64::try_from(near.as_ptr().expose_provenance()).unwrap();
    assert_eq!(packed_len(at), Some(36 + 2 * 128 + 4));
    let far = bytes_of(&packed(0x1_0005));
    let at = u64::try_from(far.as_ptr().expose_provenance()).unwrap();
    assert_eq!(packed_len(at), Some(36 + 2 * (0x1_0005 + 128) + 4));
    assert_eq!(packed_len(0), None);
}

/// An unpack or copy reads from 16 bytes at or before its bytes, writes
/// twelve bytes a vertex, a triangle of 32-bit indices or a pair of
/// triangles of 16-bit ones on 256, and runs a thread for each, 64 a group,
/// refused past 65,535 groups; the index passes keep the vertices no index
/// written reaches.
#[test]
fn unpacks_size_what_they_write() {
    let indices = Unpack::indices(0x1003, 5, true, 9);
    assert_eq!((indices.source, indices.bias, indices.step), (0x1000, 3, 1));
    assert_eq!(
        (indices.bytes(), indices.groups(), indices.limit),
        (256, Some(1), 9)
    );
    let positions = Unpack::positions(0x2010, 100, 16);
    assert_eq!((positions.source, positions.bias), (0x2010, 0));
    assert_eq!((positions.bytes(), positions.groups()), (1280, Some(2)));
    let most = Unpack::positions(0, 64 * 65_535, 8);
    assert_eq!(most.groups(), Some(65_535));
    assert_eq!(Unpack::positions(0, 64 * 65_535 + 1, 8).groups(), None);
    assert_eq!(
        Unpack::indices(0, 128 * 65_535 + 1, false, 3).groups(),
        None
    );
    let halves = Unpack::copied_indices(0x1006, 5, 2, 9);
    assert_eq!(
        (halves.pass, halves.source, halves.bias),
        (Pass::Indices16, 0x1000, 6)
    );
    assert_eq!(
        (halves.bytes(), halves.groups(), halves.limit),
        (256, Some(1), 9)
    );
    let words = Unpack::copied_indices(0x1004, 30, 4, 9);
    assert_eq!(
        (words.pass, words.bytes(), words.groups()),
        (Pass::Indices32, 512, Some(1))
    );
    assert_eq!(
        Unpack::copied_indices(0, 64 * 65_535 + 1, 4, 3).groups(),
        None
    );
    assert_eq!(
        Unpack::copied_indices(0, 128 * 65_535, 2, 3).groups(),
        Some(65_535)
    );
    let floats = Unpack::copied_floats(0x2008, 100, 12);
    assert_eq!(
        (floats.pass, floats.bias, floats.step),
        (Pass::Floats, 8, 12)
    );
    assert_eq!((floats.bytes(), floats.groups()), (1280, Some(2)));
    assert!(floats.writes_positions() && positions.writes_positions());
    assert!(!halves.writes_positions() && !indices.writes_positions());
}

/// The 32-byte head and one vertex of quantised positions with the offset
/// (1, 2, 3), the scale (0.5, 0.25, 2) and `order`, the vertex holding 4,
/// 8 and 3.
fn quantised(order: u32) -> Vec<u32> {
    let floats = [1.0_f32, 2.0, 3.0].map(f32::to_bits);
    let scale = [0.5_f32, 0.25, 2.0].map(f32::to_bits);
    let mut words = floats.to_vec();
    words.push(order);
    words.extend(scale);
    words.push(0);
    words.extend([(4 << 8) | 8, 3 << 16]);
    words
}

/// Writes `words` into the shared buffer `buffer` from byte `at`.
fn put(buffer: &Buffer, at: usize, words: &[u32]) {
    let bytes = bytes_of(words);
    let into = std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu + at);
    unsafe { into.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
}

/// The `count` words of the shared buffer `buffer` from byte `at`.
fn words_at(buffer: &Buffer, at: usize, count: usize) -> Vec<u32> {
    let from = std::ptr::with_exposed_provenance::<u32>(buffer.cpu + at);
    unsafe { std::slice::from_raw_parts(from, count) }.to_vec()
}

/// On the card: packed indices unpack into 16-bit indices, two triangles
/// in three dwords, corners 0 and 2 swapped when asked, a triangle naming
/// a vertex at or past the geometry's count written 0 0 0; quantised
/// positions unpack into three floats, each value times its scale plus its
/// offset, in the order the head asks, a vertex past 1e10 written as three
/// NaNs.
#[test]
fn the_console_formats_unpack_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    assert!(ready(host));
    let source = make(host, Kind::Shared, 4096).unwrap();
    let written = make(host, Kind::Shared, 4096).unwrap();
    put(&source, 4, &packed(0));
    for (order, at) in [(2, 256), (0, 512), (1, 768)] {
        put(&source, at, &quantised(order));
    }
    let mut far = quantised(2);
    far[4] = 1.0e30_f32.to_bits();
    put(&source, 1024, &far);
    let unpacks = [
        (Unpack::indices(source.gpu + 4, 2, false, 14), written.gpu),
        (
            Unpack::indices(source.gpu + 4, 2, true, 14),
            written.gpu + 256,
        ),
        (Unpack::positions(source.gpu + 256, 1, 8), written.gpu + 512),
        (Unpack::positions(source.gpu + 512, 1, 8), written.gpu + 768),
        (
            Unpack::positions(source.gpu + 768, 1, 8),
            written.gpu + 1024,
        ),
        (
            Unpack::indices(source.gpu + 4, 2, false, 13),
            written.gpu + 1280,
        ),
        (
            Unpack::positions(source.gpu + 1024, 1, 8),
            written.gpu + 1536,
        ),
    ];
    let mut list = HostList::fresh(host).unwrap();
    record(host, list.list(), &unpacks);
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    assert_eq!(
        words_at(&written, 0, 3),
        [0x000B_000A, 0x000C_000C, 0x000D_000B]
    );
    assert_eq!(
        words_at(&written, 256, 3),
        [0x000B_000C, 0x000D_000A, 0x000C_000B]
    );
    let floats = |at| {
        words_at(&written, at, 3)
            .into_iter()
            .map(f32::from_bits)
            .collect::<Vec<_>>()
    };
    assert_eq!(floats(512), [3.0, 4.0, 9.0]);
    assert_eq!(floats(768), [9.0, 4.0, 3.0]);
    assert_eq!(floats(1024), [4.0, 9.0, 3.0]);
    assert_eq!(
        words_at(&written, 1280, 3),
        [0x000B_000A, 0x0000_000C, 0x0000_0000]
    );
    assert_eq!(words_at(&written, 1536, 3), [QUIET_NAN; 3]);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// A quiet NaN's bits, as the passes write a vertex they make inactive.
const QUIET_NAN: u32 = 0x7FC0_0000;

/// On the card: 16 and 32-bit indices are copied as they come, a triangle
/// naming a vertex at or past the geometry's count written 0 0 0, the
/// 16-bit ones two triangles in three dwords from wherever they start; float
/// positions are copied three a vertex from their stride, a vertex with a
/// coordinate not finite or past 1e10 written as three NaNs and one at 1e10
/// kept. A build given the title's own would read past its vertices or meet
/// positions it cannot bound.
#[test]
fn what_builds_read_is_copied_safe_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    assert!(ready(host));
    let source = make(host, Kind::Shared, 4096).unwrap();
    let written = make(host, Kind::Shared, 4096).unwrap();
    let halves: [u16; 10] = [0, 0, 1, 2, 1, 2, 9, 3, 3, 3];
    let half_bytes: Vec<u8> = halves.iter().flat_map(|half| half.to_le_bytes()).collect();
    let into = std::ptr::with_exposed_provenance_mut::<u8>(source.cpu + 4);
    unsafe { into.copy_from_nonoverlapping(half_bytes.as_ptr(), half_bytes.len()) };
    put(&source, 256, &[0, 1, 2, 5, 1, 2]);
    let vertices: [[f32; 4]; 6] = [
        [1.0, 2.0, 3.0, 0.0],
        [f32::INFINITY, 0.0, 0.0, 0.0],
        [0.0, 1.0e11, 0.0, 0.0],
        [f32::NAN, 0.0, 0.0, 0.0],
        [-5.0e9, 0.0, 7.0, 0.0],
        [1.0e10, 0.0, 0.0, 0.0],
    ];
    let words: Vec<u32> = vertices
        .as_flattened()
        .iter()
        .map(|value| value.to_bits())
        .collect();
    put(&source, 512, &words);
    let copies = [
        (Unpack::copied_indices(source.gpu + 6, 3, 2, 4), written.gpu),
        (
            Unpack::copied_indices(source.gpu + 256, 2, 4, 4),
            written.gpu + 256,
        ),
        (
            Unpack::copied_floats(source.gpu + 512, 6, 16),
            written.gpu + 512,
        ),
    ];
    let mut list = HostList::fresh(host).unwrap();
    record(host, list.list(), &copies);
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    assert_eq!(
        words_at(&written, 0, 6),
        [
            0x0001_0000,
            0x0000_0002,
            0x0000_0000,
            0x0003_0003,
            0x0000_0003,
            0x0000_0000
        ]
    );
    assert_eq!(words_at(&written, 256, 6), [0, 1, 2, 0, 0, 0]);
    let at = |vertex: usize| words_at(&written, 512 + 12 * vertex, 3);
    assert_eq!(at(0), [1.0_f32, 2.0, 3.0].map(f32::to_bits));
    for vertex in 1..=3 {
        assert_eq!(at(vertex), [QUIET_NAN; 3], "vertex {vertex}");
    }
    assert_eq!(at(4), [-5.0e9_f32, 0.0, 7.0].map(f32::to_bits));
    assert_eq!(at(5), [1.0e10_f32, 0.0, 0.0].map(f32::to_bits));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}
