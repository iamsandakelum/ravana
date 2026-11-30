//! Reading the game's executable as the operating system mapped it.

use std::ops::Range;

use ravana_loader::BootRecord;

/// The mapped game executable.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LoadedImage {
    /// First byte of the mapping.
    base: *const u8,
}

impl LoadedImage {
    /// Wraps the mapping that starts at `base`.
    pub(crate) fn new(base: *const u8) -> Self {
        Self { base }
    }

    /// The mapping's address.
    pub(crate) fn base_address(self) -> usize {
        self.base as usize
    }

    /// The address of `rva`.
    pub(crate) fn address(self, rva: u32) -> usize {
        self.base_address() + rva as usize
    }

    /// The addresses the mapping spans: its headers' size of the image.
    pub(crate) fn span(self) -> Range<usize> {
        let headers = self.u32_at(0x3C);
        let size = self.u32_at(headers + 24 + 56) as usize;
        self.base_address()..self.base_address() + size
    }

    /// Reads a byte at `rva`.
    ///
    /// # Safety
    ///
    /// `rva` lies inside the mapped image, which stays mapped for the process.
    pub(crate) fn u8_at(self, rva: u32) -> u8 {
        unsafe { self.base.wrapping_add(rva as usize).read() }
    }

    /// Reads a `u16` at `rva`.
    ///
    /// # Safety
    ///
    /// `rva` lies inside the mapped image, which stays mapped for the process.
    pub(crate) fn u16_at(self, rva: u32) -> u16 {
        unsafe {
            self.base
                .wrapping_add(rva as usize)
                .cast::<u16>()
                .read_unaligned()
        }
    }

    /// Reads a `u32` at `rva`.
    ///
    /// # Safety
    ///
    /// `rva` lies inside the mapped image, which stays mapped for the process.
    pub(crate) fn u32_at(self, rva: u32) -> u32 {
        unsafe {
            self.base
                .wrapping_add(rva as usize)
                .cast::<u32>()
                .read_unaligned()
        }
    }

    /// Reads a `u64` at `rva`.
    ///
    /// # Safety
    ///
    /// `rva` lies inside the mapped image, which stays mapped for the process.
    pub(crate) fn u64_at(self, rva: u32) -> u64 {
        unsafe {
            self.base
                .wrapping_add(rva as usize)
                .cast::<u64>()
                .read_unaligned()
        }
    }

    /// The NUL-terminated string at `rva`.
    pub(crate) fn c_string(self, rva: u32) -> String {
        let bytes: Vec<u8> = (rva..)
            .map(|offset| self.u8_at(offset))
            .take_while(|&byte| byte != 0)
            .take(512)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// The boot record at the start of the `.rvdata` section.
    ///
    /// # Errors
    ///
    /// Returns a message when the image has no `.rvdata` section or no
    /// valid record in it.
    pub(crate) fn boot_record(self) -> Result<BootRecord, String> {
        let rva = self
            .section(*b".rvdata\0")
            .ok_or("the game's image is not prepared")?;
        let bytes: Vec<u8> = (0..64).map(|index| self.u8_at(rva + index)).collect();
        BootRecord::decode(&bytes).map_err(|error| error.to_string())
    }

    /// The RVA of the section named `name`.
    fn section(self, name: [u8; 8]) -> Option<u32> {
        let pe = self.u32_at(0x3C);
        let count = u32::from(self.u16_at(pe + 6));
        let table = pe + 24 + u32::from(self.u16_at(pe + 20));
        (0..count)
            .map(|index| table + index * 40)
            .find_map(|entry| {
                let matches =
                    (0..8_u32).all(|offset| self.u8_at(entry + offset) == name[offset as usize]);
                matches.then(|| self.u32_at(entry + 12))
            })
    }

    /// The relocated addresses of the original TLS callbacks.
    ///
    /// # Errors
    ///
    /// Returns a message when the recorded array lies outside the image.
    pub(crate) fn tls_callbacks(self, boot: &BootRecord) -> Result<Vec<usize>, String> {
        if boot.tls_callbacks == 0 {
            return Ok(Vec::new());
        }
        let rva = boot
            .tls_callbacks
            .checked_sub(boot.image_base)
            .and_then(|offset| u32::try_from(offset).ok())
            .ok_or("the TLS callback array lies outside the image")?;
        Ok((0_u32..)
            .map(|index| self.u64_at(rva + index * 8))
            .take(4096)
            .take_while(|&address| address != 0)
            .filter_map(|address| usize::try_from(address).ok())
            .collect())
    }
}
