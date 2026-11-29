//! Just enough of the zip format to take single files out of an archive,
//! whole in memory or piece by piece from a server: the end record, the
//! central directory, local headers, stored and deflated entries.

use anyhow::{Context, Result, bail, ensure};
use zlib_rs::{InflateConfig, ReturnCode, decompress_slice};

/// Signature of the end of central directory record.
const END_SIGNATURE: u32 = 0x0605_4B50;

/// Signature of a central directory entry.
const ENTRY_SIGNATURE: u32 = 0x0201_4B50;

/// Signature of a local file header.
const LOCAL_SIGNATURE: u32 = 0x0403_4B50;

/// Bytes of a central directory entry before its name.
const ENTRY_HEADER: usize = 46;

/// Bytes of a local file header before its name.
const LOCAL_HEADER: usize = 30;

/// One file the archive holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    /// Path inside the archive, with `/` separators.
    pub(crate) name: String,
    /// 0 stored, 8 deflated.
    pub(crate) method: u16,
    /// CRC-32 of the file.
    pub(crate) crc: u32,
    /// Bytes in the archive.
    pub(crate) packed: u64,
    /// Bytes once unpacked.
    pub(crate) size: u64,
    /// Offset of the local header.
    pub(crate) header: u64,
}

/// Where the central directory lies, from the end record found in `tail`,
/// the last bytes of an archive of `total` bytes: its offset and size.
///
/// # Errors
///
/// Returns an error when no end record is there or the archive is zip64.
pub(crate) fn directory_span(tail: &[u8]) -> Result<(u64, u64)> {
    let start = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&at| read_u32(tail, at) == Some(END_SIGNATURE))
        .context("no zip end record")?;
    let size = read_u32(tail, start + 12).context("short end record")?;
    let offset = read_u32(tail, start + 16).context("short end record")?;
    ensure!(offset != u32::MAX, "zip64 archives are not supported");
    Ok((u64::from(offset), u64::from(size)))
}

/// The entries of a central directory.
///
/// # Errors
///
/// Returns an error when the directory is damaged.
pub(crate) fn entries(directory: &[u8]) -> Result<Vec<Entry>> {
    let mut found = Vec::new();
    let mut at = 0;
    while read_u32(directory, at) == Some(ENTRY_SIGNATURE) {
        let field =
            |offset: usize| read_u16(directory, at + offset).context("short directory entry");
        let method = field(10)?;
        let crc = read_u32(directory, at + 16).context("short directory entry")?;
        let packed = read_u32(directory, at + 20).context("short directory entry")?;
        let size = read_u32(directory, at + 24).context("short directory entry")?;
        let name_length = usize::from(field(28)?);
        let extra_length = usize::from(field(30)?);
        let note_length = usize::from(field(32)?);
        let header = read_u32(directory, at + 42).context("short directory entry")?;
        let name = directory
            .get(at + ENTRY_HEADER..at + ENTRY_HEADER + name_length)
            .context("short directory entry")?;
        found.push(Entry {
            name: String::from_utf8_lossy(name).into_owned(),
            method,
            crc,
            packed: u64::from(packed),
            size: u64::from(size),
            header: u64::from(header),
        });
        at += ENTRY_HEADER + name_length + extra_length + note_length;
    }
    Ok(found)
}

/// Bytes to fetch from `entry`'s local header on to be sure of holding its
/// data: the header, a generous allowance for its name and extra field, and
/// the packed bytes.
pub(crate) fn span_of(entry: &Entry) -> u64 {
    u64::try_from(LOCAL_HEADER).unwrap_or(30) + 4096 + entry.packed
}

/// Unpacks `entry` from `piece`, the archive's bytes from the entry's local
/// header on, and checks its size and CRC-32.
///
/// # Errors
///
/// Returns an error when the piece is short, the method unknown or the
/// result does not match.
pub(crate) fn unpack(entry: &Entry, piece: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        read_u32(piece, 0) == Some(LOCAL_SIGNATURE),
        "no local header for {}",
        entry.name
    );
    let name_length = usize::from(read_u16(piece, 26).context("short local header")?);
    let extra_length = usize::from(read_u16(piece, 28).context("short local header")?);
    let start = LOCAL_HEADER + name_length + extra_length;
    let packed = usize::try_from(entry.packed)?;
    let data = piece
        .get(start..start + packed)
        .with_context(|| format!("{} is cut short", entry.name))?;
    let size = usize::try_from(entry.size)?;
    let bytes = match entry.method {
        0 => data.to_vec(),
        8 => {
            let mut out = vec![0_u8; size];
            let (written, code) =
                decompress_slice(&mut out, data, InflateConfig { window_bits: -15 });
            let written = written.len();
            if !matches!(code, ReturnCode::Ok | ReturnCode::StreamEnd) && written != size {
                bail!("{} does not inflate", entry.name);
            }
            out.truncate(written);
            out
        }
        other => bail!("{} is packed with method {other}", entry.name),
    };
    ensure!(
        bytes.len() == size,
        "{} came out {} bytes, not {size}",
        entry.name,
        bytes.len()
    );
    ensure!(
        zlib_rs::crc32::crc32(0, &bytes) == entry.crc,
        "{} fails its CRC check",
        entry.name
    );
    Ok(bytes)
}

/// The little-endian `u16` at `at`.
fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

/// The little-endian `u32` at `at`.
fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::{directory_span, entries, unpack};

    /// A one-file stored archive, as a zip tool writes it.
    fn archive() -> Vec<u8> {
        let name = b"a/hello.txt";
        let data = b"hello";
        let crc = zlib_rs::crc32::crc32(0, data);
        let mut zip = Vec::new();
        zip.extend_from_slice(&0x0403_4B50_u32.to_le_bytes());
        zip.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&5_u32.to_le_bytes());
        zip.extend_from_slice(&5_u32.to_le_bytes());
        zip.extend_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(name);
        zip.extend_from_slice(data);
        let directory = zip.len();
        zip.extend_from_slice(&0x0201_4B50_u32.to_le_bytes());
        zip.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&5_u32.to_le_bytes());
        zip.extend_from_slice(&5_u32.to_le_bytes());
        zip.extend_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
        zip.extend_from_slice(&[0; 12]);
        zip.extend_from_slice(&0_u32.to_le_bytes());
        zip.extend_from_slice(name);
        let size = zip.len() - directory;
        zip.extend_from_slice(&0x0605_4B50_u32.to_le_bytes());
        zip.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0]);
        zip.extend_from_slice(&u32::try_from(size).unwrap().to_le_bytes());
        zip.extend_from_slice(&u32::try_from(directory).unwrap().to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip
    }

    /// The end record leads to the directory, and the entry unpacks.
    #[test]
    fn reads_an_archive() {
        let zip = archive();
        let (offset, size) = directory_span(&zip).unwrap();
        let start = usize::try_from(offset).unwrap();
        let end = start + usize::try_from(size).unwrap();
        let found = entries(&zip[start..end]).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "a/hello.txt");
        let header = usize::try_from(found[0].header).unwrap();
        assert_eq!(unpack(&found[0], &zip[header..]).unwrap(), b"hello");
    }
}
