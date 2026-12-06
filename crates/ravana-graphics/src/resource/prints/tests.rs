//! Fingerprints of title memory: their windows, what they see and what
//! they leave unseen, and the same print in place as of the bytes read.

use super::{in_place, of, windows};

/// Bytes of `size` numbered from `seed`, so no two windows hold alike.
fn bytes(size: usize, seed: u8) -> Vec<u8> {
    (0..size)
        .map(|at| u8::try_from(at % 251).unwrap_or(0).wrapping_add(seed))
        .collect()
}

/// Memory up to 48 KiB is one window of all of it; more is 16 KiB at the
/// start, at the middle rounded down to 4 KiB, and at the end.
#[test]
fn windows_by_size() {
    assert_eq!(windows(1), vec![(0, 1)]);
    assert_eq!(windows(48 << 10), vec![(0, 48 << 10)]);
    let size = (1 << 20) + 6_000;
    assert_eq!(
        windows(size),
        vec![
            (0, 16 << 10),
            ((size / 2) & !0xFFF, 16 << 10),
            (size - (16 << 10), 16 << 10)
        ]
    );
}

/// A print is never 0, and any byte of memory up to 48 KiB changes it.
#[test]
fn small_memory_is_seen_whole() {
    let first = bytes(40 << 10, 3);
    let print = of(&first);
    assert_ne!(print, 0);
    for at in [0, 777, 20 << 10, (40 << 10) - 1] {
        let mut changed = first.clone();
        changed[at] ^= 0x5A;
        assert_ne!(of(&changed), print);
    }
}

/// Of a mebibyte, a byte changed at its start, middle or end changes the
/// print, and one between the windows leaves it, as only the windows are
/// digested.
#[test]
fn large_memory_is_seen_at_its_windows() {
    let size = 1 << 20;
    let first = bytes(size, 9);
    let print = of(&first);
    for at in [5, size / 2 + 100, size - 1] {
        let mut changed = first.clone();
        changed[at] ^= 0x33;
        assert_ne!(of(&changed), print);
    }
    let mut unseen = first.clone();
    unseen[size / 4] ^= 0x33;
    assert_eq!(of(&unseen), print);
}

/// Memory looked at where it lies prints as the same bytes read do, an
/// empty range has no print, and memory not all mapped prints its missing
/// bytes as zeros.
#[test]
fn prints_in_place_match_prints_of_reads() {
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc,
        VirtualFree,
    };
    ravana_sys::safe::install();
    let held = bytes(200 << 10, 21);
    let from = held.as_ptr().expose_provenance();
    assert_eq!(in_place(from, held.len()), Some(of(&held)));
    assert_eq!(in_place(from, 0), None);
    let small = bytes(4 << 10, 2);
    let at = small.as_ptr().expose_provenance();
    assert_eq!(in_place(at, small.len()), Some(of(&small)));
    let memory = unsafe { VirtualAlloc(None, 64 << 10, MEM_RESERVE, PAGE_NOACCESS) };
    assert!(!memory.is_null());
    assert!(!unsafe { VirtualAlloc(Some(memory), 4 << 10, MEM_COMMIT, PAGE_READWRITE) }.is_null());
    unsafe { memory.cast::<u8>().write_bytes(7, 4 << 10) };
    let mut read = vec![0_u8; 8 << 10];
    read[..4 << 10].fill(7);
    assert_eq!(
        in_place(memory.expose_provenance(), 8 << 10),
        Some(of(&read))
    );
    unsafe { VirtualFree(memory, 0, MEM_RELEASE) }.unwrap();
}
