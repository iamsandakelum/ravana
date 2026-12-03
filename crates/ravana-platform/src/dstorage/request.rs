//! One DirectStorage request as the game lays it out, 0x48 bytes: where
//! its bytes come from, what is done to them on the way, and where they
//! go.

use std::ffi::{CStr, c_char, c_void};

/// Option: the source is a zlib stream (RFC 1950).
pub const ZLIB: u64 = 1;

/// Options: bits 1 to 4 name the BC format whose BCPack data the source
/// holds; 0 for none.
pub const BCPACK: u64 = 0xF << 1;

/// Option: the destination is a list of page numbers, one per 64 KiB.
pub const PAGE_DESTINATION: u64 = 1 << 21;

/// Option: the source is an address in memory.
pub const MEMORY_SOURCE: u64 = 1 << 22;

/// The options this platform carries out.
pub const KNOWN_OPTIONS: u64 = ZLIB | BCPACK | PAGE_DESTINATION | MEMORY_SOURCE;

/// A request.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Request {
    /// Option bits.
    pub options: u64,
    /// An address, or with [`PAGE_DESTINATION`] a list of page numbers.
    pub destination: *mut c_void,
    /// With [`PAGE_DESTINATION`], the low 16 bits say where in the first
    /// page the destination starts.
    pub page_offset: u64,
    /// Bytes the destination holds.
    pub destination_size: u32,
    /// A file object of the platform's, or with [`MEMORY_SOURCE`] an
    /// address.
    pub source: *const c_void,
    /// Offset of the source in its file.
    pub offset: u64,
    /// Bytes of source.
    pub source_size: u32,
    /// Bytes between two decoding stages, zlib then BCPack.
    pub intermediate_size: u32,
    /// The game's tag, matched by cancellation; it leaves it 0.
    pub tag: u64,
    /// The game's name for the request.
    pub name: *const c_char,
}

unsafe impl Send for Request {}

unsafe impl Sync for Request {}

impl Request {
    /// The BC format number whose BCPack data the source holds; 0 for
    /// none.
    pub fn bc(&self) -> u8 {
        u8::try_from((self.options & BCPACK) >> 1).unwrap_or(0)
    }

    /// Whether the source is a zlib stream.
    pub fn zlib(&self) -> bool {
        self.options & ZLIB != 0
    }

    /// Whether the destination is a list of page numbers.
    pub fn goes_to_pages(&self) -> bool {
        self.options & PAGE_DESTINATION != 0
    }

    /// Whether the source is an address in memory.
    pub fn memory_source(&self) -> bool {
        self.options & MEMORY_SOURCE != 0
    }

    /// The bytes of compressed or raw source the request holds in staging
    /// while it runs: a file read that is buffered, as it inflates, unpacks
    /// BCPack or goes to pages, holds its source size; a raw read goes
    /// straight to its destination and a memory source needs none.
    pub fn staging(&self) -> u64 {
        let buffered = self.zlib() || self.bc() != 0 || self.goes_to_pages();
        if self.memory_source() || !buffered {
            0
        } else {
            u64::from(self.source_size)
        }
    }

    /// The game's name for the request, for the log.
    pub fn label(&self) -> String {
        if self.name.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(self.name) }
            .to_string_lossy()
            .into_owned()
    }
}
