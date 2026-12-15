//! The game's 32-bit requests below 4 GiB: the largest free run and the
//! first fit found from queries, a few small pieces kept, and pieces let
//! go only when no free run holds a request. The test that calls Windows
//! runs in a child with a deadline, keeps only 4 MiB and fills nothing.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ravana_sys::vm::{self, Placement};

use super::low::{Kept, Region, first_fit, first_fit_below_4_gib, largest_run};

/// One mebibyte.
const MIB: usize = 1 << 20;

/// `MEM_RESERVE`, a region's state.
const RESERVED: u32 = 0x2000;

/// `MEM_FREE`, a region's state.
const FREE: u32 = 0x1_0000;

/// `MEM_COMMIT | MEM_RESERVE`.
const COMMIT_RESERVE: u32 = 0x3000;

/// `PAGE_READWRITE`.
const READ_WRITE: u32 = 0x04;

/// `MEM_RELEASE`.
const RELEASE: u32 = 0x8000;

/// The longest the child may take.
const DEADLINE: Duration = Duration::from_secs(60);

/// A region of `bytes` from `start`, free or not.
fn region(start: usize, bytes: usize, free: bool) -> Region {
    Region { start, bytes, free }
}

/// The largest run is the largest free region's whole pieces from a piece
/// boundary, cut at the end of the range; held regions and runs shorter
/// than a piece count for nothing, and the lower of two equal runs wins.
#[test]
fn the_largest_run_comes_from_the_queries() {
    let piece = 4 * MIB;
    let regions = [
        region(0x1_0000, 3 * MIB, true),
        region(0x40_0000, 9 * MIB, false),
        region(0xD0_0000, 23 * MIB, true),
        region(0x240_0000, 40 * MIB, false),
        region(0x4C0_0000, 21 * MIB, true),
    ];
    assert_eq!(
        largest_run(&regions, piece, 1 << 32),
        Some((0x100_0000, 20 * MIB))
    );
    assert_eq!(
        largest_run(&regions, piece, 0x180_0000),
        Some((0x100_0000, 8 * MIB))
    );
    assert_eq!(largest_run(&regions[..2], piece, 1 << 32), None);
    let even = [
        region(0x200_0000, 8 * MIB, true),
        region(0x900_0000, 8 * MIB, true),
    ];
    assert_eq!(
        largest_run(&even, piece, 1 << 32),
        Some((0x200_0000, 8 * MIB))
    );
}

/// The first fit is the lowest free region that holds the request from an
/// aligned start, within the end; held regions and short ones are passed.
#[test]
fn the_first_fit_is_the_lowest_that_holds() {
    let regions = [
        region(0x1_0000, 3 * MIB, true),
        region(0x40_0000, 9 * MIB, false),
        region(0xD0_0000, 23 * MIB, true),
        region(0x240_0000, 40 * MIB, true),
    ];
    assert_eq!(first_fit(&regions, MIB, 0, 1 << 32), Some(0x1_0000));
    assert_eq!(first_fit(&regions, 4 * MIB, 0, 1 << 32), Some(0xD0_0000));
    assert_eq!(
        first_fit(&regions, 4 * MIB, 2 * MIB, 1 << 32),
        Some(0xE0_0000)
    );
    assert_eq!(first_fit(&regions, 30 * MIB, 0, 1 << 32), Some(0x240_0000));
    assert_eq!(first_fit(&regions, 30 * MIB, 0, 0x250_0000), None);
    assert_eq!(first_fit(&regions, 64 * MIB, 0, 1 << 32), None);
}

/// Places `asked` bytes at `at`, committed and writable, as the
/// game's 32-bit blocks are.
fn commit_at(at: usize, asked: usize) -> Result<usize, &'static str> {
    vm::allocate(
        Some(at),
        asked,
        COMMIT_RESERVE,
        READ_WRITE,
        Placement::ANYWHERE,
    )
    .map_err(|_| "refused at its address")
}

/// The child of the kept-pieces case, run only with `RAVANA_TEST_LOW_KEPT`
/// set: four pieces of 1 MiB kept below 4 GiB, each its own reservation
/// next to the last; the first fit queries find below 4 GiB is free and
/// takes a request at its address; a request no free run holds takes the
/// first kept run that holds it; one a free run holds takes no piece, even
/// when its first try is lost to another thread; one nothing holds is
/// refused; alignment is honoured.
#[test]
fn kept_pieces_child() {
    if std::env::var_os("RAVANA_TEST_LOW_KEPT").is_none() {
        return;
    }
    let mut kept = Kept::keep(4 * MIB, MIB);
    let starts = kept.starts().to_vec();
    assert_eq!(starts.len(), 4);
    for (index, &start) in starts.iter().enumerate() {
        let held = vm::query(start).unwrap();
        assert_eq!((held.base, held.size, held.state), (start, MIB, RESERVED));
        assert!(start.is_multiple_of(MIB) && start + MIB <= 1 << 32);
        assert!(index == 0 || start == starts[index - 1] + MIB);
    }
    let found = first_fit_below_4_gib(MIB, 0).unwrap();
    assert!(found + MIB <= 1 << 32 && vm::query(found).unwrap().state == FREE);
    assert_eq!(commit_at(found, MIB), Ok(found));
    unsafe { vm::free(found, 0, RELEASE) }.unwrap();
    let asked = MIB + MIB / 2;
    let placed = kept.place(asked, 0, || None, |at| commit_at(at, asked), || "refused");
    assert_eq!(placed, Ok(starts[0]));
    let byte = std::ptr::with_exposed_provenance_mut::<u8>(starts[0] + MIB);
    unsafe { byte.write_volatile(0x6B) };
    assert_eq!(unsafe { byte.read_volatile() }, 0x6B);
    assert_eq!(kept.starts(), &starts[2..]);
    let tries = std::cell::Cell::new(0);
    let placed = kept.place(
        MIB,
        0,
        || Some(0x2468_0000),
        |at| {
            tries.set(tries.get() + 1);
            if tries.get() == 1 {
                Err("lost")
            } else {
                Ok(at)
            }
        },
        || "refused",
    );
    assert_eq!((placed, tries.get()), (Ok(0x2468_0000), 2));
    assert_eq!(
        kept.place(3 * MIB, 0, || None, |_| Ok(0), || "refused"),
        Err("refused")
    );
    assert_eq!(kept.starts(), &starts[2..]);
    let aligned = starts[2..]
        .iter()
        .copied()
        .find(|start| start.is_multiple_of(2 * MIB));
    assert_eq!(kept.release_for(MIB, 2 * MIB), aligned);
    unsafe { vm::free(starts[0], 0, RELEASE) }.unwrap();
}

/// Keeping pieces below 4 GiB and handing them to a refused 32-bit
/// request works as the child finds, within its deadline.
#[test]
fn kept_pieces_serve_a_refused_request() {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "xmem::low_tests::kept_pieces_child",
            "--exact",
            "--test-threads=1",
        ])
        .env("RAVANA_TEST_LOW_KEPT", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if started.elapsed() > DEADLINE {
            let _ = child.kill();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.is_some_and(|status| status.success()), "{status:?}");
}

/// The bytes of the game's 32-bit graphics heap, one reservation.
const GAME_HEAP: usize = 185 * MIB;

/// The child of the game heap's case, run only with
/// `RAVANA_TEST_LOW_HEAP` set: the pieces kept as the runtime keeps them
/// as it starts, up to 512 MiB in pieces of 16 MiB, hold the game's 32-bit
/// graphics heap in one run below 4 GiB, and the heap's request, which no
/// free run is told to hold, takes the first of them.
#[test]
fn game_heap_child() {
    if std::env::var_os("RAVANA_TEST_LOW_HEAP").is_none() {
        return;
    }
    let mut kept = Kept::keep(512 * MIB, 16 * MIB);
    let starts = kept.starts().to_vec();
    assert!(
        starts.len() * 16 * MIB >= GAME_HEAP,
        "{} pieces",
        starts.len()
    );
    let placed = kept.place(
        GAME_HEAP,
        0,
        || None,
        |at| commit_at(at, GAME_HEAP),
        || "refused",
    );
    assert_eq!(placed, Ok(starts[0]));
    assert!(starts[0] + GAME_HEAP <= 1 << 32);
    unsafe { vm::free(starts[0], 0, RELEASE) }.unwrap();
}

/// The address space kept below 4 GiB as the runtime starts holds the
/// game's 32-bit graphics heap of 185 MiB, as the child finds: on Windows,
/// and in the test lane on Linux under the compatibility layer, whose own
/// memory takes room below 4 GiB first.
#[test]
fn the_kept_room_holds_the_game_heap() {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "xmem::low_tests::game_heap_child",
            "--exact",
            "--test-threads=1",
        ])
        .env("RAVANA_TEST_LOW_HEAP", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if started.elapsed() > DEADLINE {
            let _ = child.kill();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.is_some_and(|status| status.success()), "{status:?}");
}
