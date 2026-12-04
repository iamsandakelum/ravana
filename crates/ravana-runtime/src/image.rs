//! A title image as Windows mapped it, the prepared copy of the title's
//! executable or of one of its libraries, read by RVA. Reads that would
//! pass the image's end give zero. From main's `image.rs`.

use std::ops::Range;

use ravana_loader::BootRecord;

/// The PE header's offset is kept here.
const LFANEW: u32 = 0x3C;

/// The size of the headers page, readable in every mapped image.
const HEADERS: usize = 0x1000;

/// The data directory of the TLS directory.
pub(crate) const TLS_DIRECTORY: u32 = 9;

/// The data directory of the delay-import descriptors.
const DELAY_IMPORT_DIRECTORY: u32 = 13;

/// A mapped title image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LoadedImage {
    /// The mapping's first byte.
    base: usize,
    /// Its size of image.
    size: usize,
}

impl LoadedImage {
    /// The image Windows mapped at `base`, which stays mapped while it is
    /// read.
    pub(crate) fn new(base: usize) -> Self {
        let headers = Self {
            base,
            size: HEADERS,
        };
        let pe = headers.u32_at(LFANEW);
        let size = usize::try_from(headers.u32_at(pe + 24 + 56)).unwrap_or(0);
        Self {
            base,
            size: size.max(HEADERS),
        }
    }

    /// The mapping's address.
    pub(crate) fn base_address(self) -> usize {
        self.base
    }

    /// Its size of image.
    pub(crate) fn size(self) -> usize {
        self.size
    }

    /// The address of `rva`.
    pub(crate) fn address(self, rva: u32) -> usize {
        self.base + usize::try_from(rva).unwrap_or(usize::MAX - self.base)
    }

    /// The addresses the mapping spans.
    pub(crate) fn span(self) -> Range<usize> {
        self.base..self.base + self.size
    }

    /// The `N` bytes at `rva`; zeros when they would pass the image's end.
    fn bytes_at<const N: usize>(self, rva: u32) -> [u8; N] {
        let mut bytes = [0_u8; N];
        let Ok(offset) = usize::try_from(rva) else {
            return bytes;
        };
        if offset.checked_add(N).is_none_or(|end| end > self.size) {
            return bytes;
        }
        let at = std::ptr::with_exposed_provenance::<u8>(self.base + offset);
        unsafe { std::ptr::copy_nonoverlapping(at, bytes.as_mut_ptr(), N) };
        bytes
    }

    /// The byte at `rva`.
    pub(crate) fn u8_at(self, rva: u32) -> u8 {
        self.bytes_at::<1>(rva)[0]
    }

    /// The `u16` at `rva`.
    pub(crate) fn u16_at(self, rva: u32) -> u16 {
        u16::from_le_bytes(self.bytes_at(rva))
    }

    /// The `u32` at `rva`.
    pub(crate) fn u32_at(self, rva: u32) -> u32 {
        u32::from_le_bytes(self.bytes_at(rva))
    }

    /// The `u64` at `rva`.
    pub(crate) fn u64_at(self, rva: u32) -> u64 {
        u64::from_le_bytes(self.bytes_at(rva))
    }

    /// The NUL-terminated text at `rva`, at most 512 bytes of it.
    pub(crate) fn c_string(self, rva: u32) -> String {
        let bytes: Vec<u8> = (rva..rva.saturating_add(512))
            .map(|offset| self.u8_at(offset))
            .take_while(|&byte| byte != 0)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// The bytes from `rva` to `rva + length`, cut at the image's end.
    pub(crate) fn read(self, rva: u32, length: usize) -> Vec<u8> {
        let start = usize::try_from(rva).unwrap_or(usize::MAX).min(self.size);
        let end = start.saturating_add(length).min(self.size);
        let at = std::ptr::with_exposed_provenance::<u8>(self.base + start);
        unsafe { std::slice::from_raw_parts(at, end - start) }.to_vec()
    }

    /// The boot record the launcher left at the start of the `.rvdata`
    /// section.
    ///
    /// # Errors
    ///
    /// A message when the image has no such section or no record in it.
    pub(crate) fn boot_record(self) -> Result<BootRecord, String> {
        let rva = self
            .section(*b".rvdata\0")
            .ok_or("the image was not prepared by Ravana's launcher")?;
        BootRecord::decode(&self.read(rva, 64)).map_err(|error| error.to_string())
    }

    /// The RVA and size of data directory `index`; (0, 0) when the image
    /// has none.
    pub(crate) fn directory(self, index: u32) -> (u32, u32) {
        let optional = self.u32_at(LFANEW) + 24;
        if index >= self.u32_at(optional + 108) {
            return (0, 0);
        }
        let entry = optional + 112 + index * 8;
        (self.u32_at(entry), self.u32_at(entry + 4))
    }

    /// The RVA of the delay-import descriptors; 0 when there are none.
    pub(crate) fn delay_imports(self) -> u32 {
        self.directory(DELAY_IMPORT_DIRECTORY).0
    }

    /// Whether the image has static TLS.
    pub(crate) fn has_static_tls(self) -> bool {
        self.directory(TLS_DIRECTORY).0 != 0
    }

    /// Whether the image is a DLL, by its file header.
    pub(crate) fn is_dll(self) -> bool {
        self.u16_at(self.u32_at(LFANEW) + 22) & 0x2000 != 0
    }

    /// The RVA of the section named `name`.
    fn section(self, name: [u8; 8]) -> Option<u32> {
        let pe = self.u32_at(LFANEW);
        let count = u32::from(self.u16_at(pe + 6));
        let table = pe + 24 + u32::from(self.u16_at(pe + 20));
        (0..count)
            .map(|index| table + index * 40)
            .find(|&entry| self.bytes_at::<8>(entry) == name)
            .map(|entry| self.u32_at(entry + 12))
    }

    /// The relocated addresses of the image's own TLS callbacks, which the
    /// prepared copy hides from Windows.
    ///
    /// # Errors
    ///
    /// A message when the recorded array is not within the mapping.
    pub(crate) fn tls_callbacks(self, boot: &BootRecord) -> Result<Vec<usize>, String> {
        if boot.tls_callbacks == 0 {
            return Ok(Vec::new());
        }
        let rva = boot
            .tls_callbacks
            .checked_sub(boot.image_base)
            .and_then(|offset| u32::try_from(offset).ok())
            .filter(|&rva| usize::try_from(rva).is_ok_and(|rva| rva < self.size))
            .ok_or("the image's TLS callbacks lie outside it")?;
        Ok((0_u32..1024)
            .map(|index| self.u64_at(rva + index * 8))
            .take_while(|&address| address != 0)
            .filter_map(|address| usize::try_from(address).ok())
            .collect())
    }
}
