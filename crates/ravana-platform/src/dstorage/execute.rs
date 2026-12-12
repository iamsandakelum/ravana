//! Carrying out one request: its source read from a file or taken where
//! it lies in memory, inflated or unpacked from BCPack on the way, and
//! written to an address or to physical pages by number. A page list
//! that names a page the game does not own yet is read again for a while;
//! one that changes while its pages are written is written again; pages
//! Windows will not take are tried again before the request fails.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Number, Rule};
use ravana_formats::bcpack::{self, Packing, Tables};
use zlib_rs::{Inflate, InflateFlush, Status};

use super::FileState;
use super::request::{KNOWN_OPTIONS, Request};
use super::{log, second};
use crate::com::{E_INVALIDARG, E_NOTIMPL, Shared, from_win32};
use crate::xmem::{PAGE, write};

/// `HRESULT_FROM_WIN32(ERROR_HANDLE_EOF)`: the source ends early.
pub const END_OF_FILE: i32 = 0x8007_0026_u32.cast_signed();

/// `HRESULT_FROM_WIN32(ERROR_INVALID_DATA)`: a stream that does not
/// decode.
pub const INVALID_DATA: i32 = 0x8007_000D_u32.cast_signed();

/// Times a failed file read is tried again.
const READ_RETRIES: u32 = 8;

/// The longest a page list naming a page the game does not own is read
/// again.
const LIST_WAIT: Duration = Duration::from_millis(1500);

/// `RAVANA_DSTORAGE_RETRIES`: times pages Windows would not take are
/// written again, 12 by default.
static RETRIES: Number = Number::new("RAVANA_DSTORAGE_RETRIES");

/// `RAVANA_STREAM_NOTICE`: `0` reports a plain write after a write to an
/// address, instead of the kernel's.
static STREAM_NOTICE: Flag = Flag::new("RAVANA_STREAM_NOTICE", Rule::OnUnlessZero);

thread_local! {
    /// This thread's zlib state, reset for each stream.
    static INFLATE: RefCell<Inflate> = RefCell::new(Inflate::new(true, 15));
    /// This thread's buffer for inflating outputs a stream may not fill.
    static SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// The most bytes a thread keeps in its scratch buffer between streams.
const SCRATCH_KEPT: usize = 4 << 20;

/// Where a request's BCPack tables come from: the data folder's, or a
/// test's.
pub type TablesFrom = fn() -> Option<&'static Tables>;

/// Logs a failed request and gives its result.
fn failed(request: &Request, code: i32, why: &str) -> i32 {
    tracing::warn!(
        target: "dstorage",
        options = format_args!("{:#x}", request.options),
        offset = request.offset,
        source = request.source_size,
        destination = request.destination_size,
        tag = request.tag,
        name = request.label(),
        result = format_args!("{:#010x}", code.cast_unsigned()),
        "a request failed: {why}"
    );
    code
}

/// Inflates the zlib stream `input` into `out`, leaving every byte past
/// what it wrote as it was: the inflater may scribble a few bytes past
/// its end when it has room, so a stream that ends short of `out` is
/// inflated through this thread's scratch buffer. The bytes written, as
/// [`inflate_in_place`] gives them.
///
/// # Errors
///
/// As [`inflate_in_place`].
pub fn inflate(input: &[u8], out: &mut [u8]) -> Result<usize, i32> {
    SCRATCH.with(|cell| {
        let mut scratch = cell.borrow_mut();
        scratch.clear();
        scratch.resize(out.len(), 0);
        let produced = inflate_in_place(input, &mut scratch)?;
        out[..produced].copy_from_slice(&scratch[..produced]);
        if scratch.capacity() > SCRATCH_KEPT {
            *scratch = Vec::new();
        }
        Ok(produced)
    })
}

/// Inflates the zlib stream `input` into `out`, whose bytes past those
/// written may change: the bytes written, fewer than `out` holds when the
/// stream says so. Success only when the stream ended within `out`; a
/// damaged, cut or overlong stream, a wrong checksum or no progress is
/// `ERROR_INVALID_DATA`. An empty `out` takes only an empty stream.
///
/// # Errors
///
/// [`INVALID_DATA`] as above.
pub fn inflate_in_place(input: &[u8], out: &mut [u8]) -> Result<usize, i32> {
    let mut scratch = [0_u8; 1];
    let empty = out.is_empty();
    let target: &mut [u8] = if empty { &mut scratch } else { out };
    INFLATE.with(|cell| {
        let mut inflate = cell.borrow_mut();
        inflate.reset(true);
        loop {
            let (read, written) = (inflate.total_in(), inflate.total_out());
            let (Ok(read_at), Ok(written_at)) = (usize::try_from(read), usize::try_from(written))
            else {
                return Err(INVALID_DATA);
            };
            let status = inflate
                .decompress(
                    &input[read_at..],
                    &mut target[written_at..],
                    InflateFlush::NoFlush,
                )
                .map_err(|_| INVALID_DATA)?;
            let produced = usize::try_from(inflate.total_out()).map_err(|_| INVALID_DATA)?;
            if status == Status::StreamEnd {
                return if empty && produced > 0 {
                    Err(INVALID_DATA)
                } else {
                    Ok(produced)
                };
            }
            if inflate.total_in() == read && inflate.total_out() == written {
                return Err(INVALID_DATA);
            }
        }
    })
}

/// Reads `out.len()` source bytes from `offset` of the file object
/// `source` until full. A read of nothing means the source ends early;
/// an error is tried again after 2^tries ms, the kernel told it will
/// write the rest of the buffer, up to 8 times.
///
/// # Errors
///
/// [`END_OF_FILE`], or the last error as a result.
fn read_file(file: &FileState, offset: u64, out: &mut [u8]) -> Result<(), i32> {
    let began = Instant::now();
    let mut done = 0;
    let mut tries = 0_u32;
    let mut window = None;
    while done < out.len() {
        let at = offset + u64::try_from(done).unwrap_or(u64::MAX);
        match file.reader.read_at(&mut out[done..], at) {
            Ok(0) => return Err(END_OF_FILE),
            Ok(read) => done += read,
            Err(code) => {
                tracing::warn!(target: "dstorage", file = %file.name, offset, size = out.len(), done, tries, code, "a file read failed");
                if tries >= READ_RETRIES {
                    return Err(from_win32(code));
                }
                std::thread::sleep(Duration::from_millis(1 << tries));
                tries += 1;
                second::count(second::Counted::ReadRetries, 1);
                let rest = &out[done..];
                window = Some(ravana_watch::kernel::kernel_will_write(
                    rest.as_ptr().addr(),
                    rest.len(),
                ));
            }
        }
    }
    drop(window);
    log::reading(began.elapsed());
    Ok(())
}

/// Fills `out` with source bytes: copied from memory, or read from the
/// file.
///
/// # Errors
///
/// As [`read_file`].
fn read_source(request: &Request, out: &mut [u8]) -> Result<(), i32> {
    if request.memory_source() {
        let source = request.source.cast::<u8>();
        unsafe { source.copy_to_nonoverlapping(out.as_mut_ptr(), out.len()) };
        return Ok(());
    }
    let file = unsafe { Shared::<FileState>::state(request.source) };
    read_file(file, request.offset, out)
}

/// The source bytes: where they lie for a memory source, else read into
/// `buffer`.
///
/// # Errors
///
/// As [`read_file`].
fn source_bytes<'a>(request: &Request, buffer: &'a mut Vec<u8>) -> Result<&'a [u8], i32> {
    let size = usize::try_from(request.source_size).unwrap_or(usize::MAX);
    if request.memory_source() {
        return Ok(unsafe { std::slice::from_raw_parts(request.source.cast::<u8>(), size) });
    }
    buffer.clear();
    buffer.resize(size, 0);
    read_source(request, buffer)?;
    Ok(buffer)
}

/// Carries out `request`, with BCPack tables from `tables`.
///
/// # Errors
///
/// The result the request's status entry takes.
pub fn execute(request: &Request, tables: TablesFrom) -> Result<(), i32> {
    if request.options & !KNOWN_OPTIONS != 0 {
        return Err(failed(request, E_NOTIMPL, "unsupported options"));
    }
    if request.source.is_null() || request.destination.is_null() {
        return Err(failed(request, E_INVALIDARG, "no source or destination"));
    }
    let bc = request.bc();
    let out_size = usize::try_from(request.destination_size).unwrap_or(usize::MAX);
    let source_size = usize::try_from(request.source_size).unwrap_or(usize::MAX);
    if !request.zlib() && bc == 0 {
        if source_size > out_size {
            return Err(failed(
                request,
                E_INVALIDARG,
                "a source larger than its destination",
            ));
        }
        return write_destination(request, source_size, &mut |out| {
            read_source(request, out).map(|()| out.len())
        })
        .map_err(|code| failed(request, code, "copying"));
    }
    let tables = if bc == 0 {
        None
    } else {
        Some(tables().ok_or(E_NOTIMPL)?)
    };
    let mut buffer = Vec::new();
    let source = source_bytes(request, &mut buffer)
        .map_err(|code| failed(request, code, "reading the source"))?;
    let mut intermediate = Vec::new();
    let input = if bc != 0 && request.zlib() {
        intermediate.resize(
            usize::try_from(request.intermediate_size).unwrap_or(usize::MAX),
            0,
        );
        let produced = inflate_in_place(source, &mut intermediate)
            .map_err(|code| failed(request, code, "zlib"))?;
        &intermediate[..produced]
    } else {
        source
    };
    let result = match tables {
        Some(tables) => write_destination(request, out_size, &mut |out| {
            let format = Packing::from_number(bc).ok_or(INVALID_DATA)?;
            bcpack::unpack(format, input, out, tables)
                .map(|()| out.len())
                .map_err(|_| INVALID_DATA)
        }),
        None => write_destination(request, out_size, &mut |out| inflate(input, out)),
    };
    result.map_err(|code| failed(request, code, "writing the destination"))
}

/// Fills the destination's `len` bytes with `fill`, which gives the bytes
/// it produced: an address in place inside a kernel-write window, or the
/// physical pages of a page list.
///
/// # Errors
///
/// The fill's error, or `E_INVALIDARG` for pages never written.
fn write_destination(
    request: &Request,
    len: usize,
    fill: &mut dyn FnMut(&mut [u8]) -> Result<usize, i32>,
) -> Result<(), i32> {
    if request.goes_to_pages() {
        return write_list(request, len, fill);
    }
    let at = request.destination.addr();
    let window = ravana_watch::kernel::kernel_will_write(at, len);
    let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), len) };
    let filled = fill(out);
    drop(window);
    if STREAM_NOTICE.on() {
        ravana_watch::kernel::our_write_coming(at, len);
    } else {
        ravana_watch::kernel::memory_written(at, len, false);
    }
    filled.map(|_| ())
}

/// The page list of `count` numbers at `list`, each read once, volatile:
/// the game fills it in its submit and only ever overwrites it.
fn page_numbers(list: *const u64, count: usize) -> Vec<u64> {
    (0..count)
        .map(|index| unsafe { list.wrapping_add(index).read_volatile() })
        .collect()
}

/// The page list, read again every millisecond for up to 1.5 s while it
/// names a page the game does not own, then taken as it is; a list read
/// again is counted for the line a second.
fn settled_list(list: *const u64, count: usize, offset: usize, len: usize) -> Vec<u64> {
    let began = Instant::now();
    let mut waited = false;
    loop {
        let numbers = page_numbers(list, count);
        if write::known(&numbers, offset, len) {
            return numbers;
        }
        if !waited {
            waited = true;
            second::count(second::Counted::ListWaits, 1);
        }
        if began.elapsed() >= LIST_WAIT {
            tracing::warn!(target: "dstorage", waited_ms = began.elapsed().as_millis(), "a page list still names a page the game does not own");
            return numbers;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Writes a page destination: its pages, then again while the list
/// changed under the write, up to three times in all.
///
/// # Errors
///
/// The first write that failed.
pub(crate) fn write_list(
    request: &Request,
    len: usize,
    fill: &mut dyn FnMut(&mut [u8]) -> Result<usize, i32>,
) -> Result<(), i32> {
    let offset = usize::try_from(request.page_offset & 0xFFFF).unwrap_or(0);
    let count = (offset + len).div_ceil(PAGE);
    let list = request.destination.cast::<u64>().cast_const();
    let mut numbers = settled_list(list, count, offset, len);
    for _ in 0..3 {
        write_pages(&numbers, offset, len, fill)?;
        let again = page_numbers(list, count);
        if again == numbers || !write::known(&again, offset, len) {
            return Ok(());
        }
        tracing::warn!(target: "dstorage", name = request.label(), "a page list changed while its pages were written");
        numbers = again;
    }
    Ok(())
}

/// Writes `len` bytes from `offset` into the pages of `numbers`: in place
/// through a window when they are one run, else through a zeroed buffer,
/// the pages tried again while Windows will not take them.
///
/// # Errors
///
/// The fill's error, or `E_INVALIDARG` when the pages were never written.
fn write_pages(
    numbers: &[u64],
    offset: usize,
    len: usize,
    fill: &mut dyn FnMut(&mut [u8]) -> Result<usize, i32>,
) -> Result<(), i32> {
    if let Some(window) = write::window(numbers, offset, len) {
        let out = unsafe {
            std::slice::from_raw_parts_mut(
                std::ptr::with_exposed_provenance_mut::<u8>(window.at),
                window.len,
            )
        };
        let filled = fill(out);
        drop(window);
        write::written(numbers, offset, len);
        return filled.map(|_| ());
    }
    let mut buffer = vec![0_u8; len];
    let produced = fill(&mut buffer)?;
    let retries = u32::try_from(RETRIES.get().unwrap_or(12)).unwrap_or(12);
    let mut tries = 0;
    while !write::write(numbers, offset, &buffer[..produced]) {
        if tries >= retries {
            tracing::warn!(
                target: "dstorage",
                known = write::known(numbers, offset, len),
                error = crate::ffi::last_error(),
                offset,
                len,
                pages = numbers.len(),
                "pages were never written"
            );
            return Err(E_INVALIDARG);
        }
        std::thread::sleep(Duration::from_millis((2_u64 << tries.min(6)).min(128)));
        tries += 1;
        second::count(second::Counted::PageRetries, 1);
    }
    if tries > 0 {
        tracing::info!(target: "dstorage", tries, "pages written after retries");
    }
    write::written(numbers, offset, produced);
    Ok(())
}
