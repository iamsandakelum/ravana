//! Tests of the native clearing: its lines against the loops' steps, and
//! the memory it writes against the game's own function's, run here under
//! the console instructions' handler where the game's folder is given.

use std::sync::Once;
use std::time::{Duration, Instant};

use ravana_sys::vm::{self, Placement};

use super::{clear, lines};

/// The game's clearing's offset from the image's base and its bytes.
const CLEAR: (u32, usize) = (0x4E8_AA10, 433);

/// The bytes the game's clearing writes within, from the object.
const SPAN: usize = 0xDB00;

/// Run before the object, to see that nothing below it is written.
const BEFORE: usize = 0x100;

/// The console instructions' handler, installed once for these tests.
static INSTALLED: Once = Once::new();

/// A loop's lines start at the line holding its first address and cover
/// one line a step, at least one; a loop whose end would pass the top of
/// the address space is left out.
#[test]
fn lines_follow_the_loops_steps() {
    assert_eq!(lines(0x1_0000, (0x40, 0x39C0)), Some((0x1_0040, 0x3980)));
    assert_eq!(lines(0x1_0020, (0x40, 0x39C0)), Some((0x1_0040, 0x3980)));
    assert_eq!(lines(0x1_0020, (0x70C0, 0x7440)), Some((0x1_70C0, 0x380)));
    assert_eq!(lines(usize::MAX - 0x100, (0x40, 0x39C0)), None);
    assert_eq!(lines(0x1_0000, (0x40, 0x41)), Some((0x1_0040, 0x40)));
}

/// The game's executable's bytes at `rva`, `len` of them, read from the
/// file in the game's folder `RAVANA_GAME_DIR` names; none without one.
fn game_bytes(rva: u32, len: usize) -> Option<Vec<u8>> {
    let folder = std::env::var_os("RAVANA_GAME_DIR")?;
    let data =
        std::fs::read(std::path::Path::new(&folder).join("game_scarlett_master.exe")).ok()?;
    let word = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
    let half = |at: usize| usize::from(u16::from_le_bytes(data[at..at + 2].try_into().unwrap()));
    let header = usize::try_from(word(0x3C)).unwrap();
    let table = header + 24 + half(header + 20);
    (0..half(header + 6)).find_map(|index| {
        let entry = table + 40 * index;
        let (address, size, raw) = (word(entry + 12), word(entry + 16), word(entry + 20));
        (address..address + size).contains(&rva).then(|| {
            let at = usize::try_from(raw + rva - address).unwrap();
            data[at..at + len].to_vec()
        })
    })
}

/// `code` on an executable page of its own: its address.
fn executable(code: &[u8]) -> usize {
    let page = vm::allocate(None, 0x1000, 0x3000, 0x40, Placement::ANYWHERE).unwrap();
    let at = std::ptr::with_exposed_provenance_mut::<u8>(page);
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), at, code.len()) };
    page
}

/// A buffer of `bytes` filled with `fill`, with room to place an object at
/// any line offset.
fn filled(bytes: usize, fill: u8) -> Vec<u8> {
    vec![fill; bytes + 2 * BEFORE + 128]
}

/// The object's address in `buffer` at `offset` past a 64-byte line.
fn object_in(buffer: &mut [u8], offset: usize) -> usize {
    let base = buffer.as_mut_ptr().expose_provenance();
    (base + BEFORE).next_multiple_of(64) + offset
}

/// Runs the game's function at `function` on an object at `offset` past a
/// line of a buffer filled with `fill`, and the native clearing on another:
/// both buffers.
fn both(function: usize, offset: usize, fill: u8) -> (Vec<u8>, Vec<u8>) {
    let game = unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(usize)>(function) };
    let mut theirs = filled(SPAN, fill);
    let mut ours = filled(SPAN, fill);
    let at = object_in(&mut theirs, offset);
    unsafe { game(at) };
    let at = object_in(&mut ours, offset);
    unsafe { clear(at) };
    (theirs, ours)
}

/// Where the game's folder is given, on a processor without `CLZERO`: the
/// game's own clearing, run here with its `CLZERO` loops answered by the
/// handler, and the native clearing write the same bytes, for an object on
/// a line and one 32 bytes into a line, whose loops zero lines starting
/// below their pointers; and the native clearing writes something.
#[test]
fn writes_what_the_games_clearing_writes() {
    let Some(code) = game_bytes(CLEAR.0, CLEAR.1) else {
        return;
    };
    if ravana_sys::cpu::Extension::Clzero.is_supported() {
        return;
    }
    INSTALLED.call_once(crate::cpu::install);
    let function = executable(&code);
    for (offset, fill) in [(0, 0xA5), (32, 0x5A), (0, 0xFF)] {
        let (theirs, ours) = both(function, offset, fill);
        assert!(
            theirs == ours,
            "the bytes differ for an object {offset} into a line"
        );
        assert!(ours.iter().any(|&byte| byte != fill));
    }
}

/// A bench of a clearing's cost on the thread that calls it: the game's
/// own, its five `CLZERO` loops each answered by the handler, against the
/// native one, paired call by call over a few thousand calls. Prints the
/// median and the 90th percentile of each, in microseconds.
#[test]
#[ignore = "bench: set RAVANA_GAME_DIR; cargo test --release -p ravana-runtime clearing_cost -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn clearing_cost() {
    let Some(code) = game_bytes(CLEAR.0, CLEAR.1) else {
        return;
    };
    if ravana_sys::cpu::Extension::Clzero.is_supported() {
        return;
    }
    INSTALLED.call_once(crate::cpu::install);
    let game = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize)>(executable(&code))
    };
    let mut buffer = filled(SPAN, 0x11);
    let at = object_in(&mut buffer, 0);
    let mut times = [Vec::new(), Vec::new()];
    for _ in 0..4000 {
        let began = Instant::now();
        unsafe { game(at) };
        times[0].push(began.elapsed());
        let began = Instant::now();
        unsafe { clear(at) };
        times[1].push(began.elapsed());
    }
    for (name, spans) in ["the game's, through the handler", "native"]
        .iter()
        .zip(&mut times)
    {
        spans.sort_unstable();
        let at = |share: usize| -> Duration { spans[(spans.len() - 1) * share / 100] };
        println!(
            "a clearing, {name}: {:.2} us at the half, {:.2} us at the 90th",
            at(50).as_secs_f64() * 1e6,
            at(90).as_secs_f64() * 1e6
        );
    }
}
