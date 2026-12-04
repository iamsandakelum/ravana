//! The address space kept below 4 GiB for the game's 32-bit requests:
//! finding the largest free run from queries, keeping a few small pieces
//! of it, and letting pieces go only when Windows' own placement refuses a
//! request. The test that calls Windows runs in a child with a deadline,
//! keeps only 4 MiB and fills nothing.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ravana_sys::vm::{self, Placement};

use super::low::{Kept, Region, largest_run};

/// One mebibyte.
const MIB: usize = 1 << 20;

/// `MEM_RESERVE`, a region's state.
const RESERVED: u32 = 0x2000;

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

/// The child of the kept-pieces case, run only with `RAVANA_TEST_LOW_KEPT`
/// set: four pieces of 1 MiB kept below 4 GiB, each its own reservation
/// next to the last; a request Windows refuses takes the first run that
/// holds it, once; one Windows places takes nothing; one no run holds
/// keeps Windows' refusal; alignment is honoured.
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
    let asked = MIB + MIB / 2;
    let placed = kept.place(
        asked,
        0,
        || Err("refused"),
        |at| {
            vm::allocate(
                Some(at),
                asked,
                COMMIT_RESERVE,
                READ_WRITE,
                Placement::ANYWHERE,
            )
            .map_err(|_| "again")
        },
    );
    assert_eq!(placed, Ok(starts[0]));
    let byte = std::ptr::with_exposed_provenance_mut::<u8>(starts[0] + MIB);
    unsafe { byte.write_volatile(0x6B) };
    assert_eq!(unsafe { byte.read_volatile() }, 0x6B);
    assert_eq!(kept.starts(), &starts[2..]);
    assert_eq!(
        kept.place(MIB, 0, || Ok(0x2468_0000), |_| Err("unused")),
        Ok(0x2468_0000)
    );
    assert_eq!(
        kept.place(3 * MIB, 0, || Err("refused"), |_| Ok(0)),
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
