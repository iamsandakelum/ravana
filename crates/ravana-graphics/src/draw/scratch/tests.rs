//! Spec 03's scratch memory on WARP: pieces cut on 256 bytes from a first
//! chunk of 256 KiB and later ones of 4 MiB, each chunk's buffer 64 KiB
//! longer, a piece past 4 MiB in a buffer of its own, fills remembered
//! until title memory is written, and a PC list's fills done at
//! submission in the order asked.

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use super::{ALIGNMENT, CHUNK, FIRST_CHUNK, GUARD, Scratch};
use crate::host::Host;
use crate::list::host::{HostList, Step};

/// The alignment of a buffer's start on the card.
const BUFFER_ALIGNMENT: u64 = 64 << 10;

/// A host on WARP.
fn warp() -> Host {
    let factory: IDXGIFactory4 =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
    let adapter: IDXGIAdapter1 = unsafe { factory.EnumWarpAdapter() }.unwrap();
    Host::on(Some(&adapter)).unwrap()
}

/// The `count` bytes at processor address `at`.
fn bytes_at(at: usize, count: usize) -> Vec<u8> {
    let start = std::ptr::with_exposed_provenance::<u8>(at);
    unsafe { std::slice::from_raw_parts(start, count) }.to_vec()
}

/// Pieces follow one another on 256 bytes in a first chunk of 256 KiB; a
/// piece that does not fit what is left starts a chunk of 4 MiB; each
/// chunk's buffer runs 64 KiB past the last piece it can hold; one past
/// 4 MiB is a buffer of its own while later pieces go on in the chunk;
/// fills are found by address and bytes until forgotten; after a reset
/// the next piece starts a chunk.
#[test]
fn cuts_pieces() {
    let host = warp();
    let mut scratch = Scratch::default();
    let first = scratch.take(&host, 1).unwrap();
    assert_eq!(first.gpu % BUFFER_ALIGNMENT, 0);
    let second = scratch.take(&host, 300).unwrap();
    assert_eq!(
        (second.gpu, second.cpu),
        (first.gpu + ALIGNMENT, first.cpu + 256)
    );
    let third = scratch.take(&host, FIRST_CHUNK - 768).unwrap();
    assert_eq!(third.gpu, first.gpu + 768);
    let fourth = scratch.take(&host, 16).unwrap();
    assert_eq!(fourth.gpu % BUFFER_ALIGNMENT, 0);
    assert!(fourth.gpu < first.gpu || fourth.gpu >= first.gpu + FIRST_CHUNK + GUARD);
    let own = scratch.take(&host, CHUNK + 1).unwrap();
    assert!(own.gpu < fourth.gpu || own.gpu >= fourth.gpu + CHUNK);
    let fifth = scratch.take(&host, 256).unwrap();
    assert_eq!(fifth.gpu, fourth.gpu + ALIGNMENT);
    let sizes: Vec<u64> = scratch.chunks.iter().map(|chunk| chunk.size).collect();
    assert_eq!(sizes, [FIRST_CHUNK + GUARD, CHUNK + GUARD]);
    scratch.note_fill(0x1000, 64, fifth.gpu);
    assert_eq!(scratch.filled(0x1000, 64), Some(fifth.gpu));
    assert_eq!(scratch.filled(0x1000, 32), None);
    scratch.forget_fills();
    assert_eq!(scratch.filled(0x1000, 64), None);
    scratch.reset();
    let again = scratch.take(&host, 1).unwrap();
    assert_eq!(again.gpu % BUFFER_ALIGNMENT, 0);
}

/// A PC list's fills are steps done at submission in the order asked: the
/// same bytes asked again take the same piece until a title copy writes
/// title memory, after which a new piece takes what the copy wrote; bytes
/// that cannot be read fill as zeros.
#[test]
fn fills_at_submission() {
    ravana_sys::safe::install();
    let host = warp();
    let mut title: Vec<u8> = (0..1024_u32)
        .map(|index| u8::try_from(index * 7 % 251).unwrap_or(0))
        .collect();
    let start = title.as_mut_ptr().expose_provenance() as u64;
    let mut list = HostList::make(&host).unwrap();
    let first = list.fill(&host, start + 16, 400).unwrap();
    assert_eq!(first % ALIGNMENT, 0);
    assert_eq!(list.fill(&host, start + 16, 400), Some(first));
    list.defer_copy(start + 16, start + 600, 8);
    let second = list.fill(&host, start + 16, 400).unwrap();
    assert_ne!(second, first);
    assert!(list.fill(&host, 0x100, 64).is_some());
    let fills: Vec<(u64, usize, u64)> = list
        .steps()
        .iter()
        .filter_map(|step| match *step {
            Step::Fill { from, into, length } => Some((from, into, length)),
            _ => None,
        })
        .collect();
    assert_eq!(list.steps().len(), 4);
    assert!(matches!(list.steps()[1], Step::Copy { .. }));
    assert_eq!(
        fills
            .iter()
            .map(|&(from, _, length)| (from, length))
            .collect::<Vec<_>>(),
        [(start + 16, 400), (start + 16, 400), (0x100, 64)]
    );
    let unread = std::ptr::with_exposed_provenance_mut::<u8>(fills[2].1);
    unsafe { unread.write_bytes(0xAB, 64) };
    let before = title[16..416].to_vec();
    list.prepare();
    let mut after = before.clone();
    after[..8].copy_from_slice(&title[600..608]);
    assert_eq!(title[16..416], after);
    assert_eq!(bytes_at(fills[0].1, 400), before);
    assert_eq!(bytes_at(fills[1].1, 400), after);
    assert_eq!(bytes_at(fills[2].1, 64), [0; 64]);
}

/// The trim lets go of as many spare bytes as the spare never went below
/// in its window, keeping 16 MiB: none when it went down to that or below.
#[test]
fn the_spare_lets_go_of_what_no_list_took() {
    use super::surplus;
    assert_eq!(surplus(64 << 20, 96 << 20), 48 << 20);
    assert_eq!(surplus(128 << 20, 96 << 20), 80 << 20);
    assert_eq!(surplus(16 << 20, 96 << 20), 0);
    assert_eq!(surplus(0, 0), 0);
}

/// On the card: 48 MiB of chunks given back to the spare and taken by no
/// list through a whole window, timed by the test, go at the window's end
/// down to 16 MiB of spare and a chunk, and the ledger's count of the
/// scratch in the PC's memory falls by what went: each chunk let go.
#[test]
fn spare_chunks_no_list_took_go() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    for _ in 0..12 {
        let chunk = super::make(host, CHUNK).unwrap();
        super::give_back(super::device_of(host), chunk);
    }
    let (held, _) = super::spare_figures();
    assert!(held >= 48 << 20, "{held} spare bytes");
    let before = crate::tests::host::pc_held_by("scratch");
    let first = u64::MAX / 4;
    let gone = super::trim_spare(first)
        + super::trim_spare(first + 10_001)
        + super::trim_spare(first + 20_002);
    let after = crate::tests::host::pc_held_by("scratch");
    let (left, _) = super::spare_figures();
    super::TRIM_BEGAN.store(0, std::sync::atomic::Ordering::Relaxed);
    assert!(left <= 20 << 20, "{left} spare bytes left");
    assert!(
        gone >= held - (16 << 20) - (4 << 20),
        "{gone} bytes went of {held}"
    );
    assert!(
        after + gone <= before + (4 << 20),
        "scratch held {before} before, {after} after, {gone} gone"
    );
}
