//! The console's geometry formats unpacked: a packed index buffer's bytes
//! found from its head and block records, what each unpack writes and
//! dispatches, and, on the card, packed indices and quantised positions
//! written out as the host builds from them, checked against the console's
//! formats as a decoder of the processor's reads them, reads bounded by the
//! bytes found, positions out of bounds made NaN or kept, and bytes copied
//! as they lie.

use std::sync::PoisonError;

use super::{Pass, Read, Unpack, packed_len, ready, record};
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

/// `len` bytes from card address `at`.
const fn read(at: u64, len: u64) -> Read {
    Read { at, len }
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

/// An unpack or copy reads from 16 bytes at or before its bytes, never
/// past them and the bytes found, on 4; writes twelve bytes a vertex, a
/// triangle of 32-bit indices or a pair of triangles of 16-bit ones on 256,
/// and runs a thread for each, 64 a group, refused past 65,535 groups; the
/// index passes keep the vertices no index written reaches, and the
/// position passes whether a vertex out of bounds is kept and a vertex of
/// 16-bit floats has two.
#[test]
fn unpacks_size_what_they_write() {
    let indices = Unpack::indices(read(0x1003, 10), 5, true, 9);
    assert_eq!((indices.source, indices.bias, indices.step), (0x1000, 3, 1));
    assert_eq!(
        (
            indices.bytes(),
            indices.groups(),
            indices.limit,
            indices.length
        ),
        (256, Some(1), 9, 16)
    );
    let positions = Unpack::positions(read(0x2010, 832), 100, 16, false);
    assert_eq!(
        (positions.source, positions.bias, positions.mode),
        (0x2010, 0, 0)
    );
    assert_eq!((positions.bytes(), positions.groups()), (1280, Some(2)));
    assert_eq!(Unpack::positions(read(0, 8), 1, 8, true).mode, 1);
    let most = Unpack::positions(read(0, 8), 64 * 65_535, 8, false);
    assert_eq!(most.groups(), Some(65_535));
    assert_eq!(
        Unpack::positions(read(0, 8), 64 * 65_535 + 1, 8, false).groups(),
        None
    );
    assert_eq!(
        Unpack::indices(read(0, 8), 128 * 65_535 + 1, false, 3).groups(),
        None
    );
    let pairs = Unpack::copied_indices(read(0x1006, 30), 5, 2, 9);
    assert_eq!(
        (pairs.pass, pairs.source, pairs.bias, pairs.length),
        (Pass::Indices16, 0x1000, 6, 36)
    );
    assert_eq!(
        (pairs.bytes(), pairs.groups(), pairs.limit),
        (256, Some(1), 9)
    );
    let words = Unpack::copied_indices(read(0x1004, 360), 30, 4, 9);
    assert_eq!(
        (words.pass, words.bytes(), words.groups()),
        (Pass::Indices32, 512, Some(1))
    );
    let floats = Unpack::copied_floats(read(0x2008, 1200), 100, 12, true);
    assert_eq!(
        (floats.pass, floats.bias, floats.step, floats.mode),
        (Pass::Floats, 8, 12, 1)
    );
    assert_eq!((floats.bytes(), floats.groups()), (1280, Some(2)));
    let two = Unpack::copied_halves(read(0x3002, 40), 10, 4, (true, false));
    assert_eq!(
        (two.pass, two.bias, two.mode, two.length),
        (Pass::Halves, 2, 2, 44)
    );
    assert_eq!(
        Unpack::copied_halves(read(0, 8), 1, 8, (false, true)).mode,
        1
    );
    assert!(floats.writes_positions() && positions.writes_positions() && two.writes_positions());
    assert!(!pairs.writes_positions() && !indices.writes_positions());
}

/// A pass reads from the first byte it was given to the end of what it
/// may, and moved to another place reads as many bytes from there, the
/// rest of it alike; bytes as they lie are copied a dword a thread, four
/// bytes written each.
#[test]
fn passes_read_the_same_bytes_moved() {
    let floats = Unpack::copied_floats(read(0x2006, 1197), 100, 12, true);
    assert_eq!(floats.read(), read(0x2006, 1198));
    let moved = floats.read_at(0x9_000A);
    assert_eq!(moved.read(), read(0x9_000A, 1198));
    assert_eq!(
        (moved.source, moved.bias, moved.length),
        (0x9_0000, 10, 1208)
    );
    assert_eq!(
        (moved.pass, moved.count, moved.step, moved.mode),
        (floats.pass, floats.count, floats.step, floats.mode)
    );
    let bytes = Unpack::copied_bytes(read(0x3002, 1030)).unwrap();
    assert_eq!(
        (bytes.pass, bytes.count, bytes.bias, bytes.length),
        (Pass::Bytes, 258, 2, 1032)
    );
    assert_eq!((bytes.bytes(), bytes.groups()), (1280, Some(5)));
    assert!(!bytes.writes_positions());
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

/// Runs `unpacks` on `host`'s queue, waited for.
fn ran(host: &crate::host::Host, unpacks: &[(Unpack, u64)]) {
    let mut list = HostList::fresh(host).unwrap();
    record(host, list.list(), unpacks);
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
}

/// On the card: packed indices unpack into 16-bit indices, two triangles
/// in three dwords, corners 0 and 2 swapped when asked, a triangle naming
/// a vertex at or past the geometry's count written 0 0 0; quantised
/// positions unpack into three floats, each value times its scale plus its
/// offset, in the order the head asks, a vertex past 1e6 written as three
/// NaNs, or kept as the geometry's first vertex where asked.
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
    far[4] = 1.0e7_f32.to_bits();
    far.extend([(4 << 8) | 8, 3 << 16]);
    put(&source, 1024, &far);
    let whole = packed_bytes();
    let unpacks = [
        (
            Unpack::indices(read(source.gpu + 4, whole), 2, false, 14),
            written.gpu,
        ),
        (
            Unpack::indices(read(source.gpu + 4, whole), 2, true, 14),
            written.gpu + 256,
        ),
        (
            Unpack::positions(read(source.gpu + 256, 40), 1, 8, false),
            written.gpu + 512,
        ),
        (
            Unpack::positions(read(source.gpu + 512, 40), 1, 8, false),
            written.gpu + 768,
        ),
        (
            Unpack::positions(read(source.gpu + 768, 40), 1, 8, false),
            written.gpu + 1024,
        ),
        (
            Unpack::indices(read(source.gpu + 4, whole), 2, false, 13),
            written.gpu + 1280,
        ),
        (
            Unpack::positions(read(source.gpu + 1024, 48), 2, 8, false),
            written.gpu + 1536,
        ),
        (
            Unpack::positions(read(source.gpu + 1024, 48), 2, 8, true),
            written.gpu + 1792,
        ),
    ];
    ran(host, &unpacks);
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
    assert_eq!(words_at(&written, 1536, 6), [QUIET_NAN; 6]);
    assert_eq!(words_at(&written, 1792, 6), [0; 6]);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// The bytes of [`packed`]'s buffer.
fn packed_bytes() -> u64 {
    u64::try_from(4 * packed(0).len()).unwrap()
}

/// A quiet NaN's bits, as the passes write a vertex they make inactive.
const QUIET_NAN: u32 = 0x7FC0_0000;

/// On the card: 16 and 32-bit indices are copied as they come, a triangle
/// naming a vertex at or past the geometry's count written 0 0 0, the
/// 16-bit ones two triangles in three dwords from wherever they start; float
/// positions are copied three a vertex from their stride, a vertex with a
/// coordinate not finite or past 1e6 written as three NaNs and one at 1e6
/// kept, and, for a structure that takes updates, kept as the geometry's
/// first vertex instead; 16-bit float positions are written as three
/// 32-bit floats, an infinity among them made NaN. A build given the
/// title's own would read past its vertices or meet positions it cannot
/// bound.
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
        [0.0, 1.0e7, 0.0, 0.0],
        [f32::NAN, 0.0, 0.0, 0.0],
        [-5.0e5, 0.0, 7.0, 0.0],
        [1.0e6, 0.0, 0.0, 0.0],
    ];
    let words: Vec<u32> = vertices
        .as_flattened()
        .iter()
        .map(|value| value.to_bits())
        .collect();
    put(&source, 512, &words);
    let sixteen: [u16; 8] = [0x3C00, 0x4000, 0x4200, 0, 0x7C00, 0, 0, 0];
    let sixteen_bytes: Vec<u8> = sixteen.iter().flat_map(|half| half.to_le_bytes()).collect();
    let into = std::ptr::with_exposed_provenance_mut::<u8>(source.cpu + 1024);
    unsafe { into.copy_from_nonoverlapping(sixteen_bytes.as_ptr(), sixteen_bytes.len()) };
    let copies = [
        (
            Unpack::copied_indices(read(source.gpu + 6, 18), 3, 2, 4),
            written.gpu,
        ),
        (
            Unpack::copied_indices(read(source.gpu + 256, 24), 2, 4, 4),
            written.gpu + 256,
        ),
        (
            Unpack::copied_floats(read(source.gpu + 512, 96), 6, 16, false),
            written.gpu + 512,
        ),
        (
            Unpack::copied_floats(read(source.gpu + 512, 96), 6, 16, true),
            written.gpu + 768,
        ),
        (
            Unpack::copied_halves(read(source.gpu + 1024, 16), 2, 8, (false, false)),
            written.gpu + 1024,
        ),
    ];
    ran(host, &copies);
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
    let at = |base: usize, vertex: usize| words_at(&written, base + 12 * vertex, 3);
    let first = [1.0_f32, 2.0, 3.0].map(f32::to_bits);
    assert_eq!(at(512, 0), first);
    for vertex in 1..=3 {
        assert_eq!(at(512, vertex), [QUIET_NAN; 3], "vertex {vertex}");
        assert_eq!(at(768, vertex), first, "kept vertex {vertex}");
    }
    assert_eq!(at(512, 4), [-5.0e5_f32, 0.0, 7.0].map(f32::to_bits));
    assert_eq!(at(512, 5), [1.0e6_f32, 0.0, 0.0].map(f32::to_bits));
    assert_eq!(at(1024, 0), first);
    assert_eq!(at(1024, 1), [QUIET_NAN; 3]);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: bytes are copied as they lie from any place in a dword,
/// written from the start of where they go, never read past the bytes
/// given.
#[test]
fn bytes_are_copied_as_they_lie_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    assert!(ready(host));
    let source = make(host, Kind::Shared, 4096).unwrap();
    let written = make(host, Kind::Shared, 4096).unwrap();
    let words: Vec<u32> = (1..=64)
        .map(|word| 0x0403_0201_u32.wrapping_mul(word))
        .collect();
    put(&source, 0, &words);
    let copies = [
        (
            Unpack::copied_bytes(read(source.gpu + 6, 10)).unwrap(),
            written.gpu,
        ),
        (
            Unpack::copied_bytes(read(source.gpu + 64, 64)).unwrap(),
            written.gpu + 256,
        ),
    ];
    ran(host, &copies);
    let bytes = bytes_of(&words);
    let landed = bytes_of(&words_at(&written, 0, 3));
    assert_eq!(landed[..10], bytes[6..16]);
    assert_eq!(words_at(&written, 256, 16), words[16..32]);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// The indices a decoder of the processor's makes of a packed index
/// buffer of `words`, as spec 15 3.5.4 tells the console's format: the
/// block records counted in the head's low 17 bits from byte 12, a
/// triangle dword for each of the head's second dword, its corners in
/// bits 0-6, 7-13 and 14-20 and its block in bits 21-31, each corner read
/// as a 16-bit index at its block's first index, bit 14 of the record's
/// first dword over the low 16 bits of its second, plus the corner; corners
/// 0 and 2 swapped when `swap`; `triangles` of them, those past the dwords
/// or naming a block past the records or a vertex at or past `vertices`
/// 0 0 0.
fn oracle(words: &[u32], triangles: u32, swap: bool, vertices: u32) -> Vec<[u32; 3]> {
    let half = |at: usize| -> u32 {
        let word = words[at / 4];
        if at.is_multiple_of(4) {
            word & 0xFFFF
        } else {
            word >> 16
        }
    };
    let blocks = words[0] & 0x1_FFFF;
    let dwords = words[1];
    let first = 3 + 4 * usize::try_from(blocks).unwrap();
    let indices = 4 * (first + usize::try_from(dwords).unwrap());
    (0..triangles)
        .map(|which| {
            if which >= dwords {
                return [0; 3];
            }
            let word = words[first + usize::try_from(which).unwrap()];
            let block = word >> 21;
            if block >= blocks {
                return [0; 3];
            }
            let record = 3 + 4 * usize::try_from(block).unwrap();
            let base = (((words[record] >> 14) & 1) << 16) | (words[record + 1] & 0xFFFF);
            let mut corners = [word & 0x7F, (word >> 7) & 0x7F, (word >> 14) & 0x7F];
            if swap {
                corners.swap(0, 2);
            }
            let read =
                corners.map(|corner| half(indices + 2 * usize::try_from(base + corner).unwrap()));
            if read.iter().any(|&index| index >= vertices) {
                [0; 3]
            } else {
                read
            }
        })
        .collect()
}

/// A packed index buffer of three blocks, the last starting past 2^16, of
/// eleven triangle dwords, one naming a block past the records and one a
/// vertex past the count, and the 16-bit indices they reach.
fn three_blocks() -> Vec<u32> {
    let bases = [0_u32, 40, 0x1_0002];
    let mut words = vec![3, 11, 0];
    for base in bases {
        words.extend([((base >> 16) & 1) << 14, base & 0xFFFF, 0, 0]);
    }
    let triangle = |block: u32, corners: [u32; 3]| {
        corners[0] | (corners[1] << 7) | (corners[2] << 14) | (block << 21)
    };
    words.extend([
        triangle(0, [0, 1, 2]),
        triangle(0, [3, 2, 1]),
        triangle(1, [0, 1, 2]),
        triangle(1, [5, 6, 127]),
        triangle(2, [0, 1, 2]),
        triangle(2, [2, 3, 4]),
        triangle(3, [0, 1, 2]),
        triangle(1, [1, 2, 3]),
        triangle(2, [4, 5, 6]),
        triangle(0, [7, 8, 9]),
        triangle(2, [7, 7, 7]),
    ]);
    let reach = 0x1_0002 + 128;
    let mut halves: Vec<u32> = (0..reach).map(|index| (index * 7 + 3) % 900).collect();
    halves[0x1_0002 + 7] = 4000;
    words.extend(
        halves
            .chunks(2)
            .map(|pair| pair[0] | (pair.get(1).copied().unwrap_or(0) << 16)),
    );
    words
}

/// On the card: a packed index buffer of several blocks, one starting past
/// 2^16, unpacks as the processor's decoder of the console's format reads
/// it, with and without corners 0 and 2 swapped, a triangle past the
/// dwords, naming a block past the records or a vertex past the count
/// written 0 0 0; read with fewer bytes than it holds, the triangles whose
/// indices lie past them are 0 0 0.
#[test]
fn packed_indices_unpack_as_the_console_lays_them_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    assert!(ready(host));
    let words = three_blocks();
    let bytes = u64::try_from(4 * words.len()).unwrap();
    let source = make(host, Kind::Shared, bytes.next_multiple_of(256) + 256).unwrap();
    let written = make(host, Kind::Shared, 1024).unwrap();
    put(&source, 0, &words);
    let (triangles, vertices) = (12, 1000);
    let short = u64::try_from(4 * (3 + 12 + 11) + 2 * 100).unwrap();
    let unpacks = [
        (
            Unpack::indices(read(source.gpu, bytes), triangles, false, vertices),
            written.gpu,
        ),
        (
            Unpack::indices(read(source.gpu, bytes), triangles, true, vertices),
            written.gpu + 256,
        ),
        (
            Unpack::indices(read(source.gpu, short), triangles, false, vertices),
            written.gpu + 512,
        ),
    ];
    ran(host, &unpacks);
    let unpacked = |at: usize| -> Vec<[u32; 3]> {
        let words = words_at(&written, at, 18);
        let halves: Vec<u32> = words
            .iter()
            .flat_map(|word| [word & 0xFFFF, word >> 16])
            .collect();
        halves
            .chunks(3)
            .map(|three| [three[0], three[1], three[2]])
            .collect()
    };
    assert_eq!(unpacked(0), oracle(&words, triangles, false, vertices));
    assert_eq!(unpacked(256), oracle(&words, triangles, true, vertices));
    let cut = oracle(&words, triangles, false, vertices);
    let within: Vec<[u32; 3]> = cut
        .iter()
        .enumerate()
        .map(|(which, corners)| {
            if [0, 1, 2, 7, 9].contains(&which) {
                *corners
            } else {
                [0; 3]
            }
        })
        .collect();
    assert_eq!(unpacked(512), within);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}
