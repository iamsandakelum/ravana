//! One DirectStorage request: where its bytes come from, what is done to
//! them on the way, and where they go. Sources are files or memory;
//! destinations are addresses or physical pages named by number; zlib data
//! is inflated straight into the destination when it is one run of memory.
//! BCPack data is unpacked into whole blocks, after inflating when it is
//! zlib too, as the console's hardware does.

use std::ffi::{CStr, c_char, c_void};
use std::time::Duration;

use ravana_core::memory::Event;
use ravana_formats::bcpack::{self, Packing, Tables};
use ravana_sys::SysError;
use zlib_rs::{InflateConfig, ReturnCode, decompress_slice};

use super::{FileState, packed};
use crate::com::{E_INVALIDARG, E_NOTIMPL, Shared, from_io};
use crate::xmem::events;
use crate::xmem::physical::{self, PAGE};

/// Request option: the source is a zlib stream.
const ZLIB: u64 = 1;

/// Request options: bits 1 to 4 name a BC format whose BCPack data the
/// source holds (0: none).
const BCPACK: u64 = 0xF << 1;

/// Request option: the destination is a list of physical page numbers.
const PAGE_DESTINATION: u64 = 1 << 21;

/// Request option: the source is memory, not a file.
pub(super) const MEMORY_SOURCE: u64 = 1 << 22;

/// Every option Ravana carries out.
const KNOWN_OPTIONS: u64 = ZLIB | BCPACK | PAGE_DESTINATION | MEMORY_SOURCE;

/// `HRESULT_FROM_WIN32(ERROR_HANDLE_EOF)`: the source ends early.
const END_OF_FILE: i32 = 0x8007_0026_u32.cast_signed();

/// `HRESULT_FROM_WIN32(ERROR_INVALID_DATA)`: a damaged compressed stream.
const INVALID_DATA: i32 = 0x8007_000D_u32.cast_signed();

/// Windows errors of a read that memory ran short for, which pass once
/// memory frees up: `ERROR_NOT_ENOUGH_MEMORY`, `ERROR_OUTOFMEMORY`,
/// `ERROR_NO_SYSTEM_RESOURCES` and `ERROR_WORKING_SET_QUOTA`.
const SHORT_OF_MEMORY: [u32; 4] = [8, 14, 1450, 1453];

/// Times a read that memory runs short for is tried again, each after
/// twice the wait of the last: about two seconds in all.
const RETRIES: u32 = 8;

/// The smallest piece a read that memory runs short for is split into.
const SMALLEST_PIECE: usize = 64 << 10;

/// A read request as the game builds it, 0x48 bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Request {
    /// Option bits.
    pub(crate) options: u64,
    /// An address, or with [`PAGE_DESTINATION`] a list of page numbers.
    pub(crate) destination: *mut c_void,
    /// With [`PAGE_DESTINATION`], the low 16 bits say where in the first
    /// page the destination starts.
    pub(crate) page_offset: u64,
    /// Bytes the destination holds.
    pub(crate) destination_size: u32,
    /// A file object of Ravana's, or with [`MEMORY_SOURCE`] an address.
    pub(crate) source: *const c_void,
    /// Offset of the source in its file.
    pub(crate) offset: u64,
    /// Bytes of source.
    pub(crate) source_size: u32,
    /// Bytes between two decoding stages.
    pub(crate) intermediate_size: u32,
    /// The game's tag, matched by cancellation.
    pub(crate) tag: u64,
    /// The game's name for the request.
    pub(crate) name: *const c_char,
}

unsafe impl Send for Request {}

impl Request {
    /// Bytes of compressed or raw source the request reads.
    pub(crate) fn cost(&self) -> u64 {
        u64::from(self.source_size).max(1)
    }

    /// The game's name for the request, for the log.
    fn label(&self) -> String {
        if self.name.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(self.name) }
            .to_string_lossy()
            .into_owned()
    }
}

/// The most bytes a worker keeps in one of its buffers between requests:
/// a larger one is let go once its request is done, so a few large
/// requests do not leave every worker holding their size for the run.
const KEPT_MOST: usize = 2 << 20;

/// Buffers a worker keeps between requests.
#[derive(Debug, Default)]
pub(crate) struct Scratch {
    /// Source bytes read from a file.
    source: Vec<u8>,
    /// Output for destinations that are not one run of memory.
    output: Vec<u8>,
    /// Inflated BCPack data.
    intermediate: Vec<u8>,
}

impl Scratch {
    /// Lets go of the buffers larger than [`KEPT_MOST`]; the bytes those
    /// kept hold.
    pub(crate) fn settle(&mut self) -> usize {
        [&mut self.source, &mut self.output, &mut self.intermediate]
            .into_iter()
            .map(|buffer| {
                if buffer.capacity() > KEPT_MOST {
                    *buffer = Vec::new();
                }
                buffer.capacity()
            })
            .sum()
    }
}

/// Where the BCPack tables come from: Ravana's data folder, or a test's.
type TablesFrom = fn() -> Option<&'static Tables>;

/// Carries out `request`, and tells the graphics layer what it wrote at an
/// address.
///
/// # Errors
///
/// Returns the HRESULT the game's status entry receives.
pub(crate) fn execute(request: &Request, scratch: &mut Scratch) -> Result<(), i32> {
    if request.options & BCPACK != 0 {
        packed::note(request);
    }
    carry_out(request, scratch, packed::tables)?;
    if request.options & PAGE_DESTINATION == 0 {
        events::emit(&Event::Written {
            va: request.destination.addr() as u64,
            bytes: u64::from(request.destination_size),
        });
    } else if let Some((numbers, offset, length)) = pages_written(request) {
        for (address, bytes) in physical::shown_at(&numbers, offset, length) {
            events::emit(&Event::Written {
                va: address as u64,
                bytes: bytes as u64,
            });
        }
    }
    Ok(())
}

/// The pages a request with a page list writes, the offset into the first
/// and the bytes written.
fn pages_written(request: &Request) -> Option<(Vec<usize>, usize, usize)> {
    let length = usize::try_from(request.destination_size).ok()?;
    let offset = usize::try_from(request.page_offset & 0xFFFF).ok()?;
    let count = (offset + length).div_ceil(PAGE);
    let list = request.destination.cast::<usize>().cast_const();
    let numbers: Vec<usize> = (0..count)
        .map(|index| {
            let entry = list.wrapping_add(index);
            unsafe { entry.read_volatile() }
        })
        .collect();
    Some((numbers, offset, length))
}

/// Moves `request`'s bytes from its source to its destination, with the
/// BCPack tables `tables` gives.
///
/// # Errors
///
/// Returns the HRESULT the game's status entry receives.
fn carry_out(request: &Request, scratch: &mut Scratch, tables: TablesFrom) -> Result<(), i32> {
    let options = request.options;
    if options & !KNOWN_OPTIONS != 0 {
        return Err(failed(request, E_NOTIMPL, "unsupported request options"));
    }
    if request.source.is_null() || request.destination.is_null() {
        return Err(failed(request, E_INVALIDARG, "no source or destination"));
    }
    let destination = destination(request)
        .ok_or_else(|| failed(request, E_INVALIDARG, "the destination pages are unknown"))?;
    if options & BCPACK != 0 {
        return unpack(request, &destination, scratch, tables);
    }
    if options & ZLIB == 0 {
        let length = usize::try_from(request.source_size).unwrap_or(usize::MAX);
        if request.source_size > request.destination_size {
            return Err(failed(
                request,
                E_INVALIDARG,
                "source larger than destination",
            ));
        }
        return copy(request, &destination, length, scratch);
    }
    let Scratch { source, output, .. } = scratch;
    let input = read_source(request, source)?;
    let wanted = usize::try_from(request.destination_size).unwrap_or(usize::MAX);
    match destination.as_slice() {
        [(address, length)] => {
            let out = unsafe { std::slice::from_raw_parts_mut(*address as *mut u8, *length) };
            inflate(input, out).map_err(|code| failed(request, code, "inflating"))?;
        }
        runs => {
            output.clear();
            output.resize(wanted, 0);
            let written =
                inflate(input, output).map_err(|code| failed(request, code, "inflating"))?;
            scatter(&output[..written], runs);
        }
    }
    Ok(())
}

/// Unpacks `request`'s BCPack data, inflated first into its intermediate
/// room when it is zlib too, into the destination runs.
///
/// # Errors
///
/// Returns the HRESULT the game's status entry receives:
/// [`E_NOTIMPL`] for BC2 and when the tables are not imported.
fn unpack(
    request: &Request,
    destination: &[(usize, usize)],
    scratch: &mut Scratch,
    tables: TablesFrom,
) -> Result<(), i32> {
    let number = u8::try_from((request.options & BCPACK) >> 1).unwrap_or(0);
    let Some(format) = Packing::from_number(number) else {
        return Err(failed(
            request,
            E_NOTIMPL,
            &format!("BCPack data of BC{number}"),
        ));
    };
    let Some(tables) = tables() else {
        tracing::debug!(target: "storage", name = request.label(), "a BCPack request failed: no tables");
        return Err(E_NOTIMPL);
    };
    let Scratch {
        source,
        output,
        intermediate,
    } = scratch;
    let mut input = read_source(request, source)?;
    if request.options & ZLIB != 0 {
        intermediate.clear();
        intermediate.resize(
            usize::try_from(request.intermediate_size).unwrap_or(usize::MAX),
            0,
        );
        let written =
            inflate(input, intermediate).map_err(|code| failed(request, code, "inflating"))?;
        input = &intermediate[..written];
    }
    let decode = |out: &mut [u8]| {
        bcpack::unpack(format, input, out, tables)
            .map_err(|error| failed(request, INVALID_DATA, &error.to_string()))
    };
    if let [(address, length)] = destination {
        return decode(unsafe { std::slice::from_raw_parts_mut(*address as *mut u8, *length) });
    }
    output.clear();
    output.resize(
        usize::try_from(request.destination_size).unwrap_or(usize::MAX),
        0,
    );
    decode(output)?;
    scatter(output, destination);
    Ok(())
}

/// Copies `length` raw source bytes into the destination runs.
///
/// # Errors
///
/// Returns the HRESULT of a failed read.
fn copy(
    request: &Request,
    destination: &[(usize, usize)],
    length: usize,
    scratch: &mut Scratch,
) -> Result<(), i32> {
    if let [(address, room)] = destination {
        let out = unsafe { std::slice::from_raw_parts_mut(*address as *mut u8, length.min(*room)) };
        return read_into(request, out);
    }
    let Scratch { source, .. } = scratch;
    let bytes = read_source(request, source)?;
    scatter(&bytes[..length.min(bytes.len())], destination);
    Ok(())
}

/// The runs of memory the request writes: one for an address, the pages'
/// runs for a page list.
fn destination(request: &Request) -> Option<Vec<(usize, usize)>> {
    let length = usize::try_from(request.destination_size).ok()?;
    if request.options & PAGE_DESTINATION == 0 {
        return Some(vec![(request.destination.addr(), length)]);
    }
    let (numbers, offset, length) = pages_written(request)?;
    physical::runs(&numbers, offset, length)
}

/// The request's source bytes: memory as it lies, or a file read into
/// `buffer`.
///
/// # Errors
///
/// Returns the HRESULT of a failed read.
fn read_source<'a>(request: &Request, buffer: &'a mut Vec<u8>) -> Result<&'a [u8], i32> {
    let length = usize::try_from(request.source_size).unwrap_or(usize::MAX);
    if request.options & MEMORY_SOURCE != 0 {
        buffer.clear();
        buffer.extend_from_slice(unsafe {
            std::slice::from_raw_parts(request.source.cast::<u8>(), length)
        });
        return Ok(buffer);
    }
    buffer.clear();
    buffer.resize(length, 0);
    read_into(request, buffer)?;
    Ok(buffer)
}

/// Fills `out` from the request's source.
///
/// # Errors
///
/// Returns the HRESULT of a failed or short read.
fn read_into(request: &Request, out: &mut [u8]) -> Result<(), i32> {
    if request.options & MEMORY_SOURCE != 0 {
        let source = unsafe { std::slice::from_raw_parts(request.source.cast::<u8>(), out.len()) };
        out.copy_from_slice(source);
        return Ok(());
    }
    let file = unsafe { Shared::<FileState>::state(request.source) };
    let read = |buffer: &mut [u8], at| file.file.read_at(buffer, at);
    let pause = |retries: u32, piece: usize| {
        tracing::info!(
            target: "storage",
            name = request.label(),
            offset = request.offset,
            piece,
            retries,
            "a read ran short of memory: trying it again in smaller pieces"
        );
        std::thread::sleep(Duration::from_millis(4 << retries));
    };
    match read_retrying(out, request.offset, read, pause) {
        Ok(read) if read == out.len() => Ok(()),
        Ok(_) => Err(failed(request, END_OF_FILE, "the file ends early")),
        Err(error) => {
            let code = from_io(&std::io::Error::from_raw_os_error(
                error.source.code().0 & 0xFFFF,
            ));
            Err(failed(request, code, &format!("reading {}", file.name)))
        }
    }
}

/// Fills `out` from `offset` through `read`, which reads at most what it is
/// given; returns the bytes read, fewer only at the end of the source. A
/// read that memory runs short for is tried again up to [`RETRIES`] times,
/// in pieces halved each time down to [`SMALLEST_PIECE`], since a smaller
/// read locks fewer pages at once, after `pause` with the tries so far and
/// the new piece.
///
/// # Errors
///
/// Returns the host's error once the tries are spent, or any other at once.
fn read_retrying(
    out: &mut [u8],
    offset: u64,
    mut read: impl FnMut(&mut [u8], u64) -> Result<usize, SysError>,
    mut pause: impl FnMut(u32, usize),
) -> Result<usize, SysError> {
    let (mut done, mut piece, mut retries) = (0, out.len(), 0);
    while done < out.len() {
        let end = out.len().min(done + piece);
        let at = offset + u64::try_from(done).unwrap_or(u64::MAX);
        match read(&mut out[done..end], at) {
            Ok(0) => break,
            Ok(count) => done += count,
            Err(error) if retries < RETRIES && short_of_memory(&error) => {
                retries += 1;
                piece = (piece / 2).max(SMALLEST_PIECE);
                pause(retries, piece);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(done)
}

/// Whether `error` is one of [`SHORT_OF_MEMORY`].
fn short_of_memory(error: &SysError) -> bool {
    let code = error.source.code().0.cast_unsigned();
    code >> 16 == 0x8007 && SHORT_OF_MEMORY.contains(&(code & 0xFFFF))
}

/// Inflates the zlib stream `input` into `out`; returns the bytes written.
/// A stream that ends short of `out` passes, and so does one that fills
/// `out` exactly, the usual case: destinations are sized to the data.
///
/// # Errors
///
/// Returns [`INVALID_DATA`] for a damaged stream.
fn inflate(input: &[u8], out: &mut [u8]) -> Result<usize, i32> {
    let room = out.len();
    let (written, code) = decompress_slice(out, input, InflateConfig::default());
    match code {
        ReturnCode::Ok | ReturnCode::StreamEnd => Ok(written.len()),
        ReturnCode::BufError if written.len() == room => Ok(room),
        _ => Err(INVALID_DATA),
    }
}

/// Copies `bytes` into the runs in order.
fn scatter(bytes: &[u8], runs: &[(usize, usize)]) {
    let mut done = 0;
    for &(address, length) in runs {
        if done >= bytes.len() {
            break;
        }
        let take = length.min(bytes.len() - done);
        unsafe { std::ptr::copy_nonoverlapping(bytes[done..].as_ptr(), address as *mut u8, take) };
        done += take;
    }
}

/// Logs a failed request and returns its HRESULT.
fn failed(request: &Request, code: i32, why: &str) -> i32 {
    tracing::warn!(
        target: "storage",
        options = format_args!("{:#x}", request.options),
        offset = request.offset,
        source = request.source_size,
        destination = request.destination_size,
        name = request.label(),
        result = format_args!("{:#010x}", code.cast_unsigned()),
        "a request failed: {why}"
    );
    code
}

#[cfg(test)]
mod tests;
