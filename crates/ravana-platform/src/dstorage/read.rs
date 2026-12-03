//! Reading the game's files for DirectStorage, as `RAVANA_DSTORAGE_IO`
//! says. Windows does the reads of one synchronous handle one after the
//! other, so by default each file gets one more handle per logical
//! processor and each worker reads through its own; `one` keeps the
//! game's handle alone, `overlapped` reads through one overlapped handle,
//! and `direct` reads unbuffered, whole sectors at a time.

use std::cell::{Cell, OnceCell, RefCell};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_core::switches::Text;
use windows::Win32::Foundation::{CloseHandle, ERROR_HANDLE_EOF, ERROR_IO_PENDING, HANDLE};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ,
    ReOpenFile, ReadFile,
};
use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED, OVERLAPPED_0, OVERLAPPED_0_0};
use windows::Win32::System::Threading::CreateEventW;
use windows::core::PCWSTR;

/// `RAVANA_DSTORAGE_IO`: how workers read files.
static IO: Text = Text::new("RAVANA_DSTORAGE_IO");

/// `GENERIC_READ`.
const GENERIC_READ: u32 = 0x8000_0000;

/// The most bytes one overlapped read asks for.
const OVERLAPPED_MOST: usize = 1 << 30;

/// The sector unbuffered reads align to.
const SECTOR: usize = 4096;

/// The most bytes one unbuffered read of a part of a sector run asks for.
const DIRECT_MOST: usize = 1 << 20;

/// How workers read files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Positional synchronous reads on the game's one handle.
    One,
    /// A handle of their own per logical processor, positional reads.
    Handles,
    /// One overlapped handle, each read waited for.
    Overlapped,
    /// Unbuffered handles per logical processor, whole sectors.
    Direct,
}

/// The mode a switch's text names: `one`, `handles`, `overlapped`,
/// `direct`; anything else the default, `handles`.
pub fn mode_of(text: Option<&str>) -> Mode {
    match text.map(str::trim) {
        Some("one") => Mode::One,
        Some("overlapped") => Mode::Overlapped,
        Some("direct") => Mode::Direct,
        _ => Mode::Handles,
    }
}

/// The mode, read once and logged.
pub fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = mode_of(IO.get());
        tracing::info!(target: "dstorage", ?mode, "DirectStorage reads files this way");
        mode
    })
}

/// Logical processors, 4 when Windows does not say.
pub fn processors() -> usize {
    std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get)
}

/// The next thread number.
static NEXT_THREAD: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// This thread's number, given in the order threads first ask.
    static THREAD: Cell<Option<usize>> = const { Cell::new(None) };
    /// This thread's event for its overlapped reads.
    static EVENT: OnceCell<Owned> = const { OnceCell::new() };
    /// This thread's sector-aligned buffer for unbuffered reads.
    static ALIGNED: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// This thread's number.
fn thread_number() -> usize {
    THREAD.with(|number| {
        number.get().unwrap_or_else(|| {
            let given = NEXT_THREAD.fetch_add(1, Ordering::Relaxed);
            number.set(Some(given));
            given
        })
    })
}

/// A handle closed when dropped.
#[derive(Debug)]
struct Owned(HANDLE);

unsafe impl Send for Owned {}

unsafe impl Sync for Owned {}

impl Drop for Owned {
    /// Closes the handle.
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// A file's reader: the game's handle, and the handles its mode makes on
/// first use.
#[derive(Debug)]
pub struct Reader {
    /// The handle the file was opened with.
    handle: Owned,
    /// How it is read.
    mode: Mode,
    /// The handles of its mode, empty where none could be made.
    extra: OnceLock<Vec<Owned>>,
}

impl Reader {
    /// A reader of the file open at `handle`, which it now owns, in the
    /// mode the switch names.
    pub fn new(handle: HANDLE) -> Self {
        Self::with_mode(handle, mode())
    }

    /// A reader of the file open at `handle`, which it now owns, in
    /// `mode`.
    pub fn with_mode(handle: HANDLE, mode: Mode) -> Self {
        Self {
            handle: Owned(handle),
            mode,
            extra: OnceLock::new(),
        }
    }

    /// The handles of the mode, made the first time.
    fn extra(&self) -> &[Owned] {
        self.extra.get_or_init(|| {
            let (count, flags) = match self.mode {
                Mode::One => (0, 0),
                Mode::Handles => (processors(), 0),
                Mode::Overlapped => (1, FILE_FLAG_OVERLAPPED.0),
                Mode::Direct => (
                    processors(),
                    FILE_FLAG_OVERLAPPED.0 | FILE_FLAG_NO_BUFFERING.0,
                ),
            };
            (0..count)
                .filter_map(|_| {
                    unsafe {
                        ReOpenFile(
                            self.handle.0,
                            GENERIC_READ,
                            FILE_SHARE_READ,
                            FILE_FLAGS_AND_ATTRIBUTES(flags),
                        )
                    }
                    .ok()
                    .map(Owned)
                })
                .collect()
        })
    }

    /// A new handle of the file for reading, which the caller closes.
    pub fn new_handle(&self) -> Option<HANDLE> {
        unsafe {
            ReOpenFile(
                self.handle.0,
                GENERIC_READ,
                FILE_SHARE_READ,
                FILE_FLAGS_AND_ATTRIBUTES(0),
            )
        }
        .ok()
    }

    /// Reads at most `buffer.len()` bytes at `offset`: the bytes read, 0
    /// at the end of the file, or Windows' error code.
    ///
    /// # Errors
    ///
    /// The Win32 error of a read Windows refused.
    pub fn read_at(&self, buffer: &mut [u8], offset: u64) -> Result<usize, u32> {
        let extra = self.extra();
        let own = extra.get(thread_number() % extra.len().max(1));
        match (self.mode, own) {
            (Mode::One, _) | (_, None) => synchronous(self.handle.0, buffer, offset),
            (Mode::Handles, Some(handle)) => synchronous(handle.0, buffer, offset),
            (Mode::Overlapped, Some(handle)) => {
                let most = buffer.len().min(OVERLAPPED_MOST);
                overlapped(handle.0, &mut buffer[..most], offset)
            }
            (Mode::Direct, Some(handle)) => direct(handle.0, buffer, offset),
        }
    }
}

/// An `OVERLAPPED` at `offset` signalling `event`.
fn at(offset: u64, event: HANDLE) -> OVERLAPPED {
    OVERLAPPED {
        Anonymous: OVERLAPPED_0 {
            Anonymous: OVERLAPPED_0_0 {
                Offset: u32::try_from(offset & 0xFFFF_FFFF).unwrap_or(0),
                OffsetHigh: u32::try_from(offset >> 32).unwrap_or(0),
            },
        },
        hEvent: event,
        ..OVERLAPPED::default()
    }
}

/// The Win32 code of `error`.
fn code(error: &windows::core::Error) -> u32 {
    error.code().0.cast_unsigned() & 0xFFFF
}

/// A positional read on a synchronous handle.
fn synchronous(handle: HANDLE, buffer: &mut [u8], offset: u64) -> Result<usize, u32> {
    let most = buffer.len().min(OVERLAPPED_MOST);
    let mut overlapped = at(offset, HANDLE::default());
    let mut read = 0_u32;
    match unsafe {
        ReadFile(
            handle,
            Some(&mut buffer[..most]),
            Some(&raw mut read),
            Some(&raw mut overlapped),
        )
    } {
        Ok(()) => Ok(usize::try_from(read).unwrap_or(0)),
        Err(error) if error.code() == ERROR_HANDLE_EOF.to_hresult() => Ok(0),
        Err(error) => Err(code(&error)),
    }
}

/// This thread's event for overlapped reads.
fn event() -> HANDLE {
    EVENT.with(|cell| {
        cell.get_or_init(|| {
            Owned(unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.unwrap_or_default())
        })
        .0
    })
}

/// An overlapped read, waited for.
fn overlapped(handle: HANDLE, buffer: &mut [u8], offset: u64) -> Result<usize, u32> {
    let mut overlapped = at(offset, event());
    let started = unsafe { ReadFile(handle, Some(buffer), None, Some(&raw mut overlapped)) };
    match started {
        Ok(()) => {}
        Err(error) if error.code() == ERROR_IO_PENDING.to_hresult() => {}
        Err(error) if error.code() == ERROR_HANDLE_EOF.to_hresult() => return Ok(0),
        Err(error) => return Err(code(&error)),
    }
    let mut transferred = 0_u32;
    match unsafe { GetOverlappedResult(handle, &raw const overlapped, &raw mut transferred, true) }
    {
        Ok(()) => Ok(usize::try_from(transferred).unwrap_or(0)),
        Err(error) if error.code() == ERROR_HANDLE_EOF.to_hresult() => Ok(0),
        Err(error) => Err(code(&error)),
    }
}

/// An unbuffered read: straight in when offset, length and buffer are
/// sector-aligned, else the whole sectors around the bytes, at most
/// 1 MiB, through this thread's aligned buffer; a part is fine, as the
/// caller reads on.
fn direct(handle: HANDLE, buffer: &mut [u8], offset: u64) -> Result<usize, u32> {
    let aligned = |value: usize| value.is_multiple_of(SECTOR);
    let start = usize::try_from(offset % SECTOR as u64).unwrap_or(0);
    if start == 0 && aligned(buffer.len()) && aligned(buffer.as_ptr().addr()) {
        let most = buffer.len().min(OVERLAPPED_MOST);
        return overlapped(handle, &mut buffer[..most], offset);
    }
    let span = (start + buffer.len()).div_ceil(SECTOR) * SECTOR;
    let span = span.min(DIRECT_MOST);
    ALIGNED.with(|cell| {
        let mut scratch = cell.borrow_mut();
        if scratch.len() < DIRECT_MOST + SECTOR {
            scratch.resize(DIRECT_MOST + SECTOR, 0);
        }
        let skip = scratch.as_ptr().addr().next_multiple_of(SECTOR) - scratch.as_ptr().addr();
        let window = &mut scratch[skip..skip + span];
        let read = overlapped(handle, window, offset - start as u64)?;
        let usable = read.saturating_sub(start).min(buffer.len());
        buffer[..usable].copy_from_slice(&window[start..start + usable]);
        Ok(usable)
    })
}
