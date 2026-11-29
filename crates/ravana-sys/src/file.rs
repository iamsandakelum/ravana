//! Files opened for reading at any offset from many threads at once. Reads
//! are overlapped on the host, so threads reading one file do not queue
//! behind each other the way reads through one synchronous handle do.

use std::cell::OnceCell;

use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_HANDLE_EOF, ERROR_IO_PENDING,
    GENERIC_READ, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, OPEN_EXISTING,
    ReadFile,
};
use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED, OVERLAPPED_0, OVERLAPPED_0_0};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcess};
use windows::core::PCWSTR;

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
            return Err(SysError::new(
                "CreateFileW",
                windows::core::Error::from_hresult(windows::core::HRESULT(
                    0x8007_0057_u32.cast_signed(),
                )),
            ));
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

#[cfg(test)]
mod tests {
    use std::os::windows::ffi::OsStrExt;

    use super::ReadOnlyFile;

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
}
