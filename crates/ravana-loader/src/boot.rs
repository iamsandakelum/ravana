//! The boot record: what the runtime needs to know about the original image,
//! stored at the start of the prepared image's `.rvdata` section.

use crate::bytes::{read_u32, read_u64, write, write_u32, write_u64};
use crate::{LoaderError, LoaderResult};

/// First eight bytes of a boot record.
pub const BOOT_MAGIC: [u8; 8] = *b"RAVANA\x00\x01";

/// Encoded size of a boot record.
pub(crate) const BOOT_SIZE: usize = 64;

/// What the prepared image replaced, so the runtime can finish the job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootRecord {
    /// RVA of the original entry point.
    pub entry: u32,
    /// RVA of the original import directory.
    pub imports: u32,
    /// Size of the original import directory.
    pub imports_size: u32,
    /// Address of the original TLS callback array as written in the file
    /// (relative to `image_base`), or 0 when there were none.
    pub tls_callbacks: u64,
    /// The image base the addresses above assume.
    pub image_base: u64,
}

impl BootRecord {
    /// The record's bytes.
    pub(crate) fn encode(&self) -> LoaderResult<[u8; BOOT_SIZE]> {
        let mut out = [0_u8; BOOT_SIZE];
        write(&mut out, 0, &BOOT_MAGIC)?;
        write_u32(&mut out, 8, self.entry)?;
        write_u32(&mut out, 12, self.imports)?;
        write_u32(&mut out, 16, self.imports_size)?;
        write_u64(&mut out, 24, self.tls_callbacks)?;
        write_u64(&mut out, 32, self.image_base)?;
        Ok(out)
    }

    /// Decodes a record from the start of `bytes`.
    ///
    /// # Errors
    ///
    /// Returns [`LoaderError::Layout`] when the bytes are too short or do
    /// not start with [`BOOT_MAGIC`].
    pub fn decode(bytes: &[u8]) -> LoaderResult<Self> {
        if bytes.get(..8) != Some(&BOOT_MAGIC[..]) {
            return Err(LoaderError::Layout("no boot record"));
        }
        Ok(Self {
            entry: read_u32(bytes, 8)?,
            imports: read_u32(bytes, 12)?,
            imports_size: read_u32(bytes, 16)?,
            tls_callbacks: read_u64(bytes, 24)?,
            image_base: read_u64(bytes, 32)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::BootRecord;

    /// A record survives encoding and decoding, and garbage is refused.
    #[test]
    fn round_trips() {
        let record = BootRecord {
            entry: 0x56_A1EC8,
            imports: 0x679_1AB4,
            imports_size: 0x564,
            tls_callbacks: 0x1_4677_1E00,
            image_base: 0x1_4000_0000,
        };
        assert_eq!(
            BootRecord::decode(&record.encode().unwrap()).unwrap(),
            record
        );
        assert!(BootRecord::decode(&[0_u8; 64]).is_err());
    }
}
