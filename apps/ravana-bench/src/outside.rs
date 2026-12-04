//! Looks at a game run from outside its processes, through Windows calls on
//! the processes and windows it is told of, never listing processes (a
//! listing can hang when a process on the machine is stuck), and never
//! taking focus. `ravana-bench sample <out.csv> <seconds> <stop file> <ids
//! file>` writes a row every 10 s: the seconds since it started, the
//! working set and private commit of the game and of its launcher, whose
//! Windows ids the harness writes to the ids file as `game launcher`, the
//! system's commit and its free commit, all in MiB, whether the game's
//! window is the foreground window, and the card memory the game holds, of
//! the card's own and of the PC's, in MiB; it ends after the seconds or when
//! the stop file appears. `ravana-bench shot <out.png> <id>` saves the client
//! area of the largest visible window of the process with Windows id `id`,
//! as Windows composes it.

use std::fmt::Write as _;
use std::os::windows::io::{AsHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ravana_sys::memory::{self, ProcessMemory};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PW_CLIENTONLY, PrintWindow};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible,
    PW_RENDERFULLCONTENT, SetProcessDPIAware,
};
use windows::core::BOOL;

use crate::card_memory::CardMemory;
use crate::picture::Picture;

/// How often a sample is taken.
const EVERY: Duration = Duration::from_secs(10);

/// How often the stop file is looked for between samples.
const LOOK: Duration = Duration::from_secs(1);

/// The bytes of a MiB.
const MIB: u64 = 1 << 20;

/// The memory figures of the process with Windows id `id`; zero where it
/// cannot be opened or does not answer.
fn memory_of(id: u32) -> ProcessMemory {
    if id == 0 {
        return ProcessMemory::default();
    }
    let opened = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
            false,
            id,
        )
    };
    let Ok(handle) = opened else {
        return ProcessMemory::default();
    };
    let owned = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    memory::process_of(owned.as_handle())
}

/// The Windows id of the process whose window is in front; 0 for none.
fn front() -> u32 {
    let window = unsafe { GetForegroundWindow() };
    let mut id = 0_u32;
    unsafe { GetWindowThreadProcessId(window, Some(&raw mut id)) };
    id
}

/// The ids `text` gives as `game launcher`, 0 for each it does not.
fn ids(text: &str) -> [u32; 2] {
    let mut words = text
        .split_whitespace()
        .map(|word| word.parse().unwrap_or(0));
    [words.next().unwrap_or(0), words.next().unwrap_or(0)]
}

/// One sample's row, `seconds` after the start, of the game and launcher
/// with Windows ids `ids`, the game's card memory read through `card`.
fn row(seconds: u64, [game, launcher]: [u32; 2], card: Option<&CardMemory>) -> String {
    let (game_memory, launcher_memory) = (memory_of(game), memory_of(launcher));
    let (committed, free) = memory::status().map_or((0, 0), |status| {
        (
            status.commit_limit.saturating_sub(status.commit_available),
            status.commit_available,
        )
    });
    let in_front = u8::from(game != 0 && front() == game);
    let [own, shared] = card.map_or([0, 0], |card| card.of(game));
    format!(
        "{seconds},{},{},{},{},{},{},{in_front},{},{}",
        game_memory.working_set / MIB,
        game_memory.private / MIB,
        launcher_memory.working_set / MIB,
        launcher_memory.private / MIB,
        committed / MIB,
        free / MIB,
        own / MIB,
        shared / MIB
    )
}

/// Runs `ravana-bench sample` with the arguments after its name.
///
/// # Errors
///
/// Returns an error for arguments it does not take or a file it cannot
/// write.
pub(crate) fn sample(args: &[String]) -> Result<()> {
    let [out, seconds, stop, ids_file] = args else {
        bail!("usage: ravana-bench sample <out.csv> <seconds> <stop file> <ids file>");
    };
    let seconds: u64 = seconds.parse().context("the seconds are a whole number")?;
    let (out, stop, ids_file) = (Path::new(out), Path::new(stop), Path::new(ids_file));
    let mut text = String::from(
        "seconds,game_ws_mib,game_private_mib,launcher_ws_mib,launcher_private_mib,committed_mib,free_commit_mib,game_in_front,game_card_mib,game_card_shared_mib\n",
    );
    std::fs::write(out, &text).with_context(|| format!("writing {}", out.display()))?;
    let card = CardMemory::open();
    let started = Instant::now();
    let going = || started.elapsed().as_secs() < seconds && !stop.exists();
    while going() {
        let told = ids(&std::fs::read_to_string(ids_file).unwrap_or_default());
        let _ = writeln!(
            text,
            "{}",
            row(started.elapsed().as_secs(), told, card.as_ref())
        );
        std::fs::write(out, &text).with_context(|| format!("writing {}", out.display()))?;
        let next = Instant::now() + EVERY;
        while Instant::now() < next && going() {
            std::thread::sleep(LOOK);
        }
    }
    Ok(())
}

/// What the search for a process's largest window has found.
#[derive(Debug)]
struct Search {
    /// The process's Windows id.
    owner: u32,
    /// The largest visible window so far, with its client area's width and
    /// height.
    best: Option<(HWND, i32, i32)>,
}

/// Notes `window` in the search `data` points at when it belongs to its
/// process, is visible and is larger than any before; goes on through every
/// window.
unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
    let search = unsafe { &mut *(data.0 as *mut Search) };
    let mut id = 0_u32;
    unsafe { GetWindowThreadProcessId(window, Some(&raw mut id)) };
    let visible = unsafe { IsWindowVisible(window) }.as_bool();
    let mut rect = RECT::default();
    let measured = unsafe { GetClientRect(window, &raw mut rect) }.is_ok();
    if id == search.owner && visible && measured {
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        let larger = search.best.is_none_or(|(_, best_width, best_height)| {
            i64::from(width) * i64::from(height) > i64::from(best_width) * i64::from(best_height)
        });
        if larger && width > 0 && height > 0 {
            search.best = Some((window, width, height));
        }
    }
    BOOL(1)
}

/// The largest visible window of the process with Windows id `owner`, with
/// its client area's width and height.
fn largest_window(owner: u32) -> Option<(HWND, i32, i32)> {
    let mut search = Search { owner, best: None };
    let _ = unsafe { EnumWindows(Some(visit), LPARAM((&raw mut search) as isize)) };
    search.best
}

/// The client area of `window`, `width` by `height`, as Windows composes
/// it, top row first, with whether the window drew itself.
fn print(window: HWND, width: i32, height: i32) -> (Picture, bool) {
    let screen = unsafe { GetDC(None) };
    let memory = unsafe { CreateCompatibleDC(Some(screen)) };
    let bitmap = unsafe { CreateCompatibleBitmap(screen, width, height) };
    let old = unsafe { SelectObject(memory, HGDIOBJ(bitmap.0)) };
    let flags = PRINT_WINDOW_FLAGS(PW_CLIENTONLY.0 | PW_RENDERFULLCONTENT);
    let printed = unsafe { PrintWindow(window, memory, flags) }.as_bool();
    unsafe { SelectObject(memory, old) };
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(0),
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let (columns, rows) = (
        usize::try_from(width).unwrap_or(0),
        usize::try_from(height).unwrap_or(0),
    );
    let mut bgra = vec![0_u8; columns * rows * 4];
    let lines = u32::try_from(height).unwrap_or(0);
    unsafe {
        GetDIBits(
            memory,
            bitmap,
            0,
            lines,
            Some(bgra.as_mut_ptr().cast()),
            &raw mut info,
            DIB_RGB_COLORS,
        )
    };
    let _ = unsafe { DeleteObject(HGDIOBJ(bitmap.0)) };
    let _ = unsafe { DeleteDC(memory) };
    unsafe { ReleaseDC(None, screen) };
    let rgb = bgra
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[blue, green, red, _]| [red, green, blue])
        .collect();
    (
        Picture {
            width: columns,
            height: rows,
            rgb,
        },
        printed,
    )
}

/// Runs `ravana-bench shot` with the arguments after its name.
///
/// # Errors
///
/// Returns an error for arguments it does not take, a process without a
/// visible window, or a file it cannot write.
pub(crate) fn shot(args: &[String]) -> Result<()> {
    let [out, id] = args else {
        bail!("usage: ravana-bench shot <out.png> <Windows process id>");
    };
    let id: u32 = id.parse().context("the process id is a whole number")?;
    let _ = unsafe { SetProcessDPIAware() };
    let (window, width, height) =
        largest_window(id).with_context(|| format!("process {id} shows no window"))?;
    let (picture, printed) = print(window, width, height);
    picture.write(Path::new(out))?;
    println!("{out} {width}x{height} printed={printed}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{CardMemory, ids, row};

    /// The ids file reads as `game launcher`, missing or unreadable ones 0;
    /// a row of no processes has their figures 0, card memory too, and the
    /// system's commit.
    #[test]
    fn reads_ids_and_makes_rows() {
        assert_eq!(ids("123 456\n"), [123, 456]);
        assert_eq!(ids("123"), [123, 0]);
        assert_eq!(ids("x 7"), [0, 7]);
        let card = CardMemory::open();
        let made = row(20, [0, 0], card.as_ref());
        let columns: Vec<&str> = made.split(',').collect();
        assert_eq!(columns.len(), 10);
        assert_eq!(&columns[..5], &["20", "0", "0", "0", "0"]);
        assert!(columns[5].parse::<u64>().unwrap() > 0);
        assert_eq!(&columns[7..], &["0", "0", "0"]);
    }
}
