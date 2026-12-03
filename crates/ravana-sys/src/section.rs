//! Committed page-file sections that can be mapped and opened by the GPU.

use std::ffi::c_void;
use std::ptr::NonNull;

use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    MapViewOfFile3, PAGE_PROTECTION_FLAGS, PAGE_READWRITE, SEC_COMMIT, SEC_RESERVE,
    UnmapViewOfFile, VIRTUAL_ALLOCATION_TYPE,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::PCWSTR;

use crate::vm::{self, Placement};
use crate::{SysError, SysResult};

/// A committed section backed by the page file.
#[derive(Debug)]
pub struct Section {
    /// Section handle.
    handle: HANDLE,
    /// Size in bytes.
    size: usize,
}

impl Section {
    /// Creates a committed section of `size` bytes.
    ///
    /// # Errors
    ///
    /// Returns an error when Windows cannot create the section.
    pub fn new(size: usize) -> SysResult<Self> {
        Self::create(size, SEC_COMMIT)
    }

    /// Creates a section of `size` bytes whose pages are only reserved: a
    /// page is committed through a view of it, and then counts as
    /// committed in every view.
    ///
    /// # Errors
    ///
    /// Returns an error when Windows cannot create the section.
    pub fn reserved(size: usize) -> SysResult<Self> {
        Self::create(size, SEC_RESERVE)
    }

    /// Creates a section of `size` bytes, its pages committed or reserved
    /// as `kind` says.
    ///
    /// # Errors
    ///
    /// Returns an error when Windows cannot create the section.
    fn create(size: usize, kind: PAGE_PROTECTION_FLAGS) -> SysResult<Self> {
        let bytes = u64::try_from(size).unwrap_or(u64::MAX);
        let high = u32::try_from(bytes >> 32).unwrap_or(u32::MAX);
        let low = u32::try_from(bytes & 0xFFFF_FFFF).unwrap_or(u32::MAX);
        let protection = PAGE_READWRITE | kind;
        let handle = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                protection,
                high,
                low,
                PCWSTR::null(),
            )
        }
        .map_err(|source| SysError::new("CreateFileMappingW", source))?;
        Ok(Self { handle, size })
    }

    /// The section another handle names, `size` bytes long, through a
    /// duplicate of that handle: it lives as long as this does, whatever
    /// becomes of the handle it came from.
    ///
    /// # Errors
    ///
    /// Returns an error when Windows cannot duplicate the handle.
    pub fn duplicate(handle: HANDLE, size: usize) -> SysResult<Self> {
        let process = unsafe { GetCurrentProcess() };
        let mut copy = HANDLE::default();
        unsafe {
            DuplicateHandle(
                process,
                handle,
                process,
                &raw mut copy,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
        }
        .map_err(|source| SysError::new("DuplicateHandle", source))?;
        Ok(Self { handle: copy, size })
    }

    /// Size in bytes.
    pub fn size(&self) -> usize {
        self.size
    }

    /// The section handle. Valid while the section lives; do not close it.
    pub fn raw_handle(&self) -> HANDLE {
        self.handle
    }

    /// Maps the whole section read-write.
    ///
    /// # Errors
    ///
    /// Returns an error when Windows cannot map the view.
    pub fn map(&self) -> SysResult<View> {
        let address = unsafe { MapViewOfFile(self.handle, FILE_MAP_ALL_ACCESS, 0, 0, self.size) };
        let base = NonNull::new(address.Value.cast::<u8>())
            .ok_or_else(|| SysError::new("MapViewOfFile", windows::core::Error::from_thread()))?;
        Ok(View {
            base,
            size: self.size,
        })
    }

    /// Maps `size` bytes of the section from byte `offset` read-write,
    /// anywhere.
    ///
    /// # Errors
    ///
    /// Returns an error when Windows cannot map the view.
    pub fn map_part(&self, offset: u64, size: usize) -> SysResult<View> {
        let high = u32::try_from(offset >> 32).unwrap_or(u32::MAX);
        let low = u32::try_from(offset & 0xFFFF_FFFF).unwrap_or(u32::MAX);
        let address = unsafe { MapViewOfFile(self.handle, FILE_MAP_ALL_ACCESS, high, low, size) };
        let base = NonNull::new(address.Value.cast::<u8>())
            .ok_or_else(|| SysError::new("MapViewOfFile", windows::core::Error::from_thread()))?;
        Ok(View { base, size })
    }

    /// Maps the whole section read-write somewhere within `placement`.
    ///
    /// # Errors
    ///
    /// Returns an error when Windows cannot map the view there.
    pub fn map_within(&self, placement: Placement) -> SysResult<View> {
        let mut requirements = vm::requirements(placement);
        let mut parameters = [vm::address_parameter(&mut requirements)];
        let process = unsafe { GetCurrentProcess() };
        let address = unsafe {
            MapViewOfFile3(
                self.handle,
                Some(process),
                None,
                0,
                self.size,
                VIRTUAL_ALLOCATION_TYPE(0),
                PAGE_READWRITE.0,
                Some(&mut parameters),
            )
        };
        let base = NonNull::new(address.Value.cast::<u8>())
            .ok_or_else(|| SysError::new("MapViewOfFile3", windows::core::Error::from_thread()))?;
        Ok(View {
            base,
            size: self.size,
        })
    }
}

unsafe impl Send for Section {}

unsafe impl Sync for Section {}

impl Drop for Section {
    /// Closes the section handle.
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

/// A read-write view of a whole section.
#[derive(Debug)]
pub struct View {
    /// First byte of the view.
    base: NonNull<u8>,
    /// Size in bytes.
    size: usize,
}

impl View {
    /// First byte of the view.
    pub fn as_ptr(&self) -> *mut u8 {
        self.base.as_ptr()
    }

    /// Size in bytes.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Copies `bytes` into the view at `offset`. Returns false when the range
    /// does not fit.
    pub fn write(&self, offset: usize, bytes: &[u8]) -> bool {
        let fits = offset
            .checked_add(bytes.len())
            .is_some_and(|end| end <= self.size);
        if fits {
            let destination = self.base.as_ptr().wrapping_add(offset);
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), destination, bytes.len()) };
        }
        fits
    }

    /// Copies from the view at `offset` into `out`. Returns false when the
    /// range does not fit.
    pub fn read(&self, offset: usize, out: &mut [u8]) -> bool {
        let fits = offset
            .checked_add(out.len())
            .is_some_and(|end| end <= self.size);
        if fits {
            let source = self.base.as_ptr().wrapping_add(offset);
            unsafe { std::ptr::copy_nonoverlapping(source, out.as_mut_ptr(), out.len()) };
        }
        fits
    }
}

unsafe impl Send for View {}

unsafe impl Sync for View {}

impl Drop for View {
    /// Unmaps the view.
    fn drop(&mut self) {
        let address = MEMORY_MAPPED_VIEW_ADDRESS {
            Value: self.base.as_ptr().cast::<c_void>(),
        };
        let _ = unsafe { UnmapViewOfFile(address) };
    }
}

#[cfg(test)]
mod tests {
    use super::Section;

    /// Two views of one section see each other's writes.
    #[test]
    fn views_share_memory() {
        let section = Section::new(1 << 16).unwrap();
        let first = section.map().unwrap();
        let second = section.map().unwrap();
        assert!(first.write(100, b"ravana"));
        let mut out = [0_u8; 6];
        assert!(second.read(100, &mut out));
        assert_eq!(&out, b"ravana");
        assert!(!first.write(section.size() - 2, b"abc"));
    }

    /// A reserved section's page is committed through one view and is
    /// then there in another; the pages beside it are not.
    #[test]
    fn reserved_sections_commit_through_views() {
        let section = Section::reserved(1 << 16).unwrap();
        let first = section.map().unwrap();
        let second = section.map().unwrap();
        let at = first.as_ptr() as usize + 0x2000;
        assert!(!crate::vm::readable(at, 1));
        crate::vm::allocate(
            Some(at),
            0x1000,
            0x1000,
            0x04,
            crate::vm::Placement::ANYWHERE,
        )
        .unwrap();
        assert!(first.write(0x2000, b"seen"));
        let mut out = [0_u8; 4];
        assert!(second.read(0x2000, &mut out));
        assert_eq!(&out, b"seen");
        assert!(!crate::vm::readable(second.as_ptr() as usize + 0x3000, 1));
    }

    /// A duplicate names the same memory and outlives the original.
    #[test]
    fn duplicates_share_memory() {
        let section = Section::new(1 << 16).unwrap();
        let copy = Section::duplicate(section.raw_handle(), section.size()).unwrap();
        let first = section.map().unwrap();
        assert!(first.write(8, b"arena"));
        drop(first);
        drop(section);
        let mut out = [0_u8; 5];
        assert!(copy.map().unwrap().read(8, &mut out));
        assert_eq!(&out, b"arena");
    }
}
