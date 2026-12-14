//! Files opened for reading at any offset from many threads at once. Reads
//! are overlapped on the host, so threads reading one file do not queue
//! behind each other the way reads through one synchronous handle do.
//! Whole files mapped into memory: read-only, or new and writable, so a
//! large output is written in place without a buffer of its size.

use std::cell::OnceCell;

use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_HANDLE_EOF, ERROR_IO_PENDING,
    GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ,
    GetFileSizeEx, OPEN_EXISTING, ReadFile,
};
use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED, OVERLAPPED_0, OVERLAPPED_0_0};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FlushViewOfFile, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READONLY, PAGE_READWRITE,
    UnmapViewOfFile,
};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcess};
use windows::core::PCWSTR;

use crate::vm::{self, Placement};
use crate::{SysError, SysResult};

/// The largest single host read.
const CHUNK: usize = 1 << 29;

thread_local! {
    /// This thread's event for waiting on its own reads.
    static EVENT: OnceCell<Event> = const { OnceCell::new() };
}

/// An event handle closed with its thread.
#[derive(Debug)]
struct Event(HANDLE);

impl Drop for Event {
    /// Closes the event.
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// A file open for reading.
#[derive(Debug)]
pub struct ReadOnlyFile {
    /// The overlapped handle.
    handle: HANDLE,
}

unsafe impl Send for ReadOnlyFile {}

unsafe impl Sync for ReadOnlyFile {}

impl ReadOnlyFile {
    /// Opens the file at the NUL-terminated UTF-16 `path` for reading,
    /// sharing reads with others.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be opened.
    pub fn open(path: &[u16]) -> SysResult<Self> {
        if path.last() != Some(&0) {
            return Err(unterminated());
        }
        let handle = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .map_err(|source| SysError::new("CreateFileW", source))?;
        Ok(Self { handle })
    }

    /// Reads into `buffer` from `offset`. Returns the bytes read, fewer than
    /// asked only at the end of the file.
    ///
    /// # Errors
    ///
    /// Returns an error when the host read fails.
    pub fn read_at(&self, buffer: &mut [u8], offset: u64) -> SysResult<usize> {
        let mut done = 0;
        while done < buffer.len() {
            let end = buffer.len().min(done + CHUNK);
            let position = offset + u64::try_from(done).unwrap_or(u64::MAX);
            let read = self.read_once(&mut buffer[done..end], position)?;
            if read == 0 {
                break;
            }
            done += read;
        }
        Ok(done)
    }

    /// A new handle to the file, which the caller owns and closes.
    ///
    /// # Errors
    ///
    /// Returns an error when the handle cannot be duplicated.
    pub fn duplicate(&self) -> SysResult<HANDLE> {
        let process = unsafe { GetCurrentProcess() };
        let mut copy = HANDLE::default();
        unsafe {
            DuplicateHandle(
                process,
                self.handle,
                process,
                &raw mut copy,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
        }
        .map_err(|source| SysError::new("DuplicateHandle", source))?;
        Ok(copy)
    }

    /// One host read of at most [`CHUNK`] bytes.
    fn read_once(&self, buffer: &mut [u8], offset: u64) -> SysResult<usize> {
        let event = EVENT.with(|cell| {
            cell.get_or_init(|| {
                Event(
                    unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.unwrap_or_default(),
                )
            })
            .0
        });
        let mut overlapped = OVERLAPPED {
            Anonymous: OVERLAPPED_0 {
                Anonymous: OVERLAPPED_0_0 {
                    Offset: u32::try_from(offset & 0xFFFF_FFFF).unwrap_or(0),
                    OffsetHigh: u32::try_from(offset >> 32).unwrap_or(0),
                },
            },
            hEvent: event,
            ..OVERLAPPED::default()
        };
        let started =
            unsafe { ReadFile(self.handle, Some(buffer), None, Some(&raw mut overlapped)) };
        match started {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_IO_PENDING.to_hresult() => {}
            Err(error) if error.code() == ERROR_HANDLE_EOF.to_hresult() => return Ok(0),
            Err(error) => return Err(SysError::new("ReadFile", error)),
        }
        let mut transferred = 0_u32;
        match unsafe {
            GetOverlappedResult(
                self.handle,
                &raw const overlapped,
                &raw mut transferred,
                true,
            )
        } {
            Ok(()) => Ok(usize::try_from(transferred).unwrap_or(0)),
            Err(error) if error.code() == ERROR_HANDLE_EOF.to_hresult() => Ok(0),
            Err(error) => Err(SysError::new("GetOverlappedResult", error)),
        }
    }
}

impl Drop for ReadOnlyFile {
    /// Closes the handle.
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

/// A whole file mapped read-only into memory; its pages come from the
/// system's file cache as they are touched.
#[derive(Debug)]
pub struct MappedFile {
    /// The first byte of the view, or null for an empty file.
    view: *const u8,
    /// The file's size.
    len: usize,
}

unsafe impl Send for MappedFile {}

unsafe impl Sync for MappedFile {}

impl MappedFile {
    /// Maps the file at the NUL-terminated UTF-16 `path` within
    /// `placement`, sharing reads with others.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be opened or mapped.
    pub fn open(path: &[u16], placement: Placement) -> SysResult<Self> {
        if path.last() != Some(&0) {
            return Err(unterminated());
        }
        let file = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .map_err(|source| SysError::new("CreateFileW", source))?;
        let mapped = Self::map(file, placement);
        let _ = unsafe { CloseHandle(file) };
        mapped
    }

    /// Maps the open file `file` within `placement`.
    ///
    /// # Errors
    ///
    /// Returns an error when its size cannot be read or it cannot be mapped.
    fn map(file: HANDLE, placement: Placement) -> SysResult<Self> {
        let mut size = 0_i64;
        unsafe { GetFileSizeEx(file, &raw mut size) }
            .map_err(|source| SysError::new("GetFileSizeEx", source))?;
        let len = usize::try_from(size).unwrap_or(0);
        if len == 0 {
            return Ok(Self {
                view: std::ptr::null(),
                len: 0,
            });
        }
        let mapping =
            unsafe { CreateFileMappingW(file, None, PAGE_READONLY, 0, 0, PCWSTR::null()) }
                .map_err(|source| SysError::new("CreateFileMappingW", source))?;
        let view = vm::map_read_only(mapping, placement);
        let _ = unsafe { CloseHandle(mapping) };
        Ok(Self {
            view: std::ptr::with_exposed_provenance(view?),
            len,
        })
    }

    /// The file's bytes.
    pub fn bytes(&self) -> &[u8] {
        if self.view.is_null() {
            return &[];
        }
        unsafe { std::slice::from_raw_parts(self.view, self.len) }
    }

    /// Takes the view's pages out of the working set, 64 MiB at a time
    /// with `pause` between steps, to the standby list, from which a later
    /// read takes them back with no read of the disk while the PC has the
    /// memory: whether it was done, [`vm::leave_working_set`].
    pub fn leave_working_set(&self, pause: std::time::Duration) -> bool {
        !self.view.is_null() && vm::leave_working_set(self.view.addr(), self.len, pause)
    }
}

impl Drop for MappedFile {
    /// Unmaps the view.
    fn drop(&mut self) {
        if !self.view.is_null() {
            let address = MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.view.cast_mut().cast(),
            };
            let _ = unsafe { UnmapViewOfFile(address) };
        }
    }
}

/// The error a path without its closing NUL, or a file of no bytes to
/// make, gets: the bad parameter `CreateFileW` would give.
fn unterminated() -> SysError {
    SysError::new(
        "CreateFileW",
        windows::core::Error::from_hresult(windows::core::HRESULT(0x8007_0057_u32.cast_signed())),
    )
}

/// A new file mapped writable into memory, to write a large output in
/// place. Its pages are the file's, so writing them costs the process no
/// commit, where a buffer of its size would cost all of it.
#[derive(Debug)]
pub struct WrittenFile {
    /// The open file, closed with the view.
    file: HANDLE,
    /// The first byte of the view.
    view: *mut u8,
    /// The file's size.
    len: usize,
}

unsafe impl Send for WrittenFile {}

impl WrittenFile {
    /// Makes the file at the NUL-terminated UTF-16 `path`, `len` bytes, in
    /// place of any file there, and maps all of it writable within
    /// `placement`.
    ///
    /// # Errors
    ///
    /// Returns an error when the path has no closing NUL, `len` is none,
    /// or the file cannot be made, sized or mapped, as on a full drive.
    pub fn create(path: &[u16], len: usize, placement: Placement) -> SysResult<Self> {
        if path.last() != Some(&0) || len == 0 {
            return Err(unterminated());
        }
        let file = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ,
                None,
                CREATE_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .map_err(|source| SysError::new("CreateFileW", source))?;
        let size = len as u64;
        let mapping = unsafe {
            CreateFileMappingW(
                file,
                None,
                PAGE_READWRITE,
                u32::try_from(size >> 32).unwrap_or(u32::MAX),
                u32::try_from(size & 0xFFFF_FFFF).unwrap_or(0),
                PCWSTR::null(),
            )
        };
        let mapping = match mapping {
            Ok(mapping) => mapping,
            Err(source) => {
                let _ = unsafe { CloseHandle(file) };
                return Err(SysError::new("CreateFileMappingW", source));
            }
        };
        let view = vm::map_read_write(mapping, 0, len, placement);
        let _ = unsafe { CloseHandle(mapping) };
        match view {
            Ok(view) => Ok(Self {
                file,
                view: std::ptr::with_exposed_provenance_mut(view),
                len,
            }),
            Err(error) => {
                let _ = unsafe { CloseHandle(file) };
                Err(error)
            }
        }
    }

    /// The view's pages as bytes, to write the file in place.
    pub fn pages(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.view, self.len) }
    }

    /// Starts writing the view's pages to the file, then unmaps the view
    /// and closes the file, so it can be renamed.
    ///
    /// # Errors
    ///
    /// Returns an error when the pages cannot be written.
    pub fn finish(self) -> SysResult<()> {
        unsafe { FlushViewOfFile(self.view.cast_const().cast(), 0) }
            .map_err(|source| SysError::new("FlushViewOfFile", source))
    }
}

impl Drop for WrittenFile {
    /// Unmaps the view and closes the file.
    fn drop(&mut self) {
        let address = MEMORY_MAPPED_VIEW_ADDRESS {
            Value: self.view.cast(),
        };
        let _ = unsafe { UnmapViewOfFile(address) };
        let _ = unsafe { CloseHandle(self.file) };
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::ffi::OsStrExt;
    use std::time::Duration;

    use super::{MappedFile, ReadOnlyFile, WrittenFile};
    use crate::vm::Placement;

    /// A file of 96 MiB mapped and read whole lies in the working set, and
    /// leaves it once asked, a step and a pause at a time, reading as
    /// before after; under the compatibility layer, in the test lane on
    /// Linux, nothing is asked and the pages stay.
    #[test]
    fn a_view_leaves_the_working_set() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("view.bin");
        let bytes: Vec<u8> = (0..=255_u8).cycle().take(96 << 20).collect();
        std::fs::write(&path, &bytes).unwrap();
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let file = MappedFile::open(&wide, Placement::ANYWHERE).unwrap();
        let sum: u64 = file
            .bytes()
            .iter()
            .step_by(4096)
            .map(|&byte| u64::from(byte))
            .sum();
        assert_eq!(sum, 0);
        let base = file.bytes().as_ptr().addr();
        let pages: Vec<usize> = (0..(96 << 20) / 4096)
            .map(|page| base + page * 4096)
            .collect();
        let resident = |pages: &[usize]| {
            crate::vm::resident(pages).map(|found| found.iter().filter(|&&held| held).count())
        };
        assert!(resident(&pages).unwrap() > pages.len() * 9 / 10);
        let layered = crate::layer::layered();
        assert_eq!(file.leave_working_set(Duration::from_millis(2)), !layered);
        let after = resident(&pages).unwrap();
        if layered {
            assert!(after > pages.len() * 9 / 10, "{after}");
        } else {
            assert!(after < pages.len() / 100, "{after}");
        }
        assert_eq!(file.bytes()[(64 << 20) + 7], 7);
    }

    /// A file written in place through its view holds the bytes written
    /// once finished, can be renamed then, and replaces a file there
    /// before; a path without its closing NUL and an empty file are
    /// refused.
    #[test]
    fn writes_a_file_in_place() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("library.partial");
        std::fs::write(&path, b"older and longer than the new one").unwrap();
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        assert!(WrittenFile::create(&wide, 16, Placement::ANYWHERE).is_err());
        wide.push(0);
        assert!(WrittenFile::create(&wide, 0, Placement::ANYWHERE).is_err());
        let bytes: Vec<u8> = (0..=255_u8).cycle().take(3 << 20).collect();
        let mut written = WrittenFile::create(&wide, bytes.len(), Placement::ANYWHERE).unwrap();
        written.pages().copy_from_slice(&bytes);
        written.finish().unwrap();
        let renamed = folder.path().join("1.library");
        std::fs::rename(&path, &renamed).unwrap();
        assert_eq!(std::fs::read(&renamed).unwrap(), bytes);
    }

    /// Reads at offsets from several threads see the file's bytes, and the
    /// end of the file shortens a read.
    #[test]
    fn reads_at_offsets_from_threads() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("data.bin");
        let bytes: Vec<u8> = (0..=255_u8).cycle().take(1 << 20).collect();
        std::fs::write(&path, &bytes).unwrap();
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);
        let file = ReadOnlyFile::open(&wide).unwrap();
        std::thread::scope(|scope| {
            for part in 0..8_usize {
                let file = &file;
                let bytes = &bytes;
                scope.spawn(move || {
                    let mut buffer = vec![0_u8; 1000];
                    let offset = part * 100_000 + 7;
                    let read = file.read_at(&mut buffer, offset as u64).unwrap();
                    assert_eq!(read, 1000);
                    assert_eq!(&buffer[..], &bytes[offset..offset + 1000]);
                });
            }
        });
        let mut tail = vec![0_u8; 100];
        assert_eq!(file.read_at(&mut tail, (1 << 20) - 10).unwrap(), 10);
        let handle = file.duplicate().unwrap();
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(handle) };
    }

    /// A mapped file shows its bytes; an empty one shows none.
    #[test]
    fn maps_files() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("mapped.bin");
        let bytes: Vec<u8> = (0..=255_u8).cycle().take(70_000).collect();
        std::fs::write(&path, &bytes).unwrap();
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);
        let high = Placement {
            lowest: 1 << 41,
            highest: 0,
            alignment: 0,
            top_down: false,
        };
        let mapped = MappedFile::open(&wide, high).unwrap();
        assert_eq!(mapped.bytes(), &bytes[..]);
        assert!(mapped.bytes().as_ptr().addr() >= 1 << 41);
        drop(mapped);
        std::fs::write(&path, []).unwrap();
        let empty = MappedFile::open(&wide, Placement::ANYWHERE).unwrap();
        assert_eq!(empty.bytes().len(), 0);
        let missing: Vec<u16> = "Z:\nothing".encode_utf16().chain([0]).collect();
        assert!(MappedFile::open(&missing, Placement::ANYWHERE).is_err());
    }
}
