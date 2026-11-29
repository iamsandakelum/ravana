//! The game's shader archives: SGD5 databases inside its packages, whose
//! records each hold one deflate-packed shader container. Records are
//! found by their marker, so a package is scanned whole without its index.
//!
//! ```text
//! u8 name length (with the NUL), name, NUL, u8 kind, u32 size,
//! u32 0x000DDCE7, u32 size, u32 unpacked size, raw deflate (size - 12 bytes)
//! ```

use memchr::memmem;
use zlib_rs::{InflateConfig, ReturnCode, decompress_slice};

use crate::container::hash_in_prefix;
use crate::{ShaderError, inflate, span};

/// The marker that starts a record.
pub const MARKER: [u8; 4] = 0x000D_DCE7_u32.to_le_bytes();

/// The largest container a record is believed to hold.
const LARGEST: usize = 64 << 20;

/// One record: a packed shader container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record<'a> {
    /// Where its marker is in the file.
    pub offset: usize,
    /// Its name, such as `PS_<effect>_<hash>`, when the bytes before the
    /// record read as one.
    pub name: Option<&'a str>,
    /// Its kind; its meaning is not known.
    pub kind: u8,
    /// The raw deflate stream.
    packed: &'a [u8],
    /// The container's size.
    size: usize,
}

impl Record<'_> {
    /// The container's size.
    pub const fn size(&self) -> usize {
        self.size
    }

    /// The packed stream's size.
    pub const fn packed_size(&self) -> usize {
        self.packed.len()
    }

    /// Unpacks the container.
    ///
    /// # Errors
    ///
    /// Returns [`ShaderError::Unpacking`] when the stream is damaged.
    pub fn unpack(&self) -> Result<Vec<u8>, ShaderError> {
        inflate(self.packed, self.size, true)
    }

    /// Where the packed stream starts in the file.
    pub const fn stream_offset(&self) -> usize {
        self.offset + 12
    }

    /// The digest in the `HASH` part of the container, unpacking only as
    /// much of the stream as holds it.
    pub fn hash_digest(&self) -> Option<[u8; 16]> {
        let mut wanted = FIRST_PREFIX.min(self.size);
        loop {
            let prefix = inflate_prefix(self.packed, wanted)?;
            match hash_in_prefix(&prefix)? {
                Ok(digest) => return Some(digest),
                Err(needed) if needed > wanted && needed <= self.size => wanted = needed,
                Err(_) => return None,
            }
        }
    }
}

/// How much of a container is unpacked first to find its digest.
const FIRST_PREFIX: usize = 1024;

/// The first `len` bytes a raw deflate stream unpacks to, `None` when the
/// stream is damaged or shorter.
fn inflate_prefix(stream: &[u8], len: usize) -> Option<Vec<u8>> {
    let mut out = vec![0_u8; len];
    let config = InflateConfig { window_bits: -15 };
    let (written, code) = decompress_slice(&mut out, stream, config);
    let whole = written.len() == len;
    (whole && matches!(code, ReturnCode::Ok | ReturnCode::BufError)).then_some(out)
}

/// Unpacks a record's stream of `packed_size` bytes to its `size`-byte
/// container, the stream read from wherever the caller keeps the file.
///
/// # Errors
///
/// Returns [`ShaderError::Unpacking`] when the stream is damaged.
pub fn unpack_stream(stream: &[u8], size: usize) -> Result<Vec<u8>, ShaderError> {
    inflate(stream, size, true)
}

/// Every record in `file`, in file order.
pub fn records(file: &[u8]) -> impl Iterator<Item = Record<'_>> {
    memmem::find_iter(file, &MARKER).filter_map(|at| record(file, at))
}

/// The little-endian `u32` at `at`, as a size.
fn size_at(file: &[u8], at: usize) -> Option<usize> {
    let bytes = span(file, at, 4)?.first_chunk::<4>()?;
    usize::try_from(u32::from_le_bytes(*bytes)).ok()
}

/// The record whose marker is at `at`, if the bytes around it agree.
fn record(file: &[u8], at: usize) -> Option<Record<'_>> {
    let size = size_at(file, at + 4)?;
    let unpacked = size_at(file, at + 8)?;
    if size_at(file, at.checked_sub(4)?)? != size || size < 12 || unpacked > LARGEST {
        return None;
    }
    let packed = span(file, at + 12, size - 12)?;
    let nul = at.checked_sub(6)?;
    Some(Record {
        offset: at,
        name: (file.get(nul) == Some(&0))
            .then(|| name_before(file, nul))
            .flatten(),
        kind: *file.get(at - 5)?,
        packed,
        size: unpacked,
    })
}

/// The printable name that ends at `nul`, after its length byte, which can
/// itself be printable.
fn name_before(file: &[u8], nul: usize) -> Option<&str> {
    let run = file
        .get(..nul)?
        .iter()
        .rev()
        .take(254)
        .take_while(|byte| byte.is_ascii_graphic())
        .count();
    let start = (nul - run..nul).find(|&start| {
        start
            .checked_sub(1)
            .and_then(|at| file.get(at))
            .is_some_and(|&stated| usize::from(stated) == nul - start + 1)
    })?;
    std::str::from_utf8(file.get(start..nul)?).ok()
}

#[cfg(test)]
mod tests {
    use super::{MARKER, records};
    use crate::tests::pack;

    /// A record named `name` packing `container`.
    fn record(name: &str, container: &[u8]) -> Vec<u8> {
        let stream = pack(container, true);
        let size = u32::try_from(stream.len() + 12).unwrap();
        let mut out = vec![u8::try_from(name.len() + 1).unwrap()];
        out.extend(name.as_bytes());
        out.push(0);
        out.push(0x32);
        out.extend(size.to_le_bytes());
        out.extend(MARKER);
        out.extend(size.to_le_bytes());
        out.extend(u32::try_from(container.len()).unwrap().to_le_bytes());
        out.extend(stream);
        out
    }

    /// Records are found between other data, named and unpacked.
    #[test]
    fn finds_records() {
        let first = b"DXBC first container".repeat(20);
        let second = b"DXBC second".repeat(9);
        let mut file = vec![0xAA; 33];
        file.extend(record("PS_one_0123", &first));
        file.extend([0x55; 7]);
        file.extend(MARKER);
        file.extend(record("CS_two", &second));
        file.extend(b"xyz");
        let long = "PS_a_much_longer_effect_name_0123456789AB_Wrapped";
        file.extend(record(long, &second));
        let found: Vec<_> = records(&file).collect();
        assert_eq!(found.len(), 3);
        assert_eq!(found[2].name, Some(long));
        assert_eq!(found[0].name, Some("PS_one_0123"));
        assert_eq!(found[0].kind, 0x32);
        assert_eq!(found[0].unpack().unwrap(), first);
        assert_eq!(found[1].name, Some("CS_two"));
        assert_eq!(found[1].unpack().unwrap(), second);
        assert_eq!(found[0].hash_digest(), None);
    }

    /// A record's container digest is read from the start of its stream,
    /// however far into the container its part lies.
    #[test]
    fn reads_digests() {
        let mut hash = [0_u8; 20];
        hash[4..].copy_from_slice(&[3; 16]);
        for filler in [16, 4000] {
            let container = crate::container::tests::build(&[
                (crate::container::Tag::SFI0, &vec![0x11; filler]),
                (crate::container::Tag::HASH, &hash),
            ]);
            let file = record("PS_digest", &container);
            let found: Vec<_> = records(&file).collect();
            assert_eq!(found[0].hash_digest(), Some([3; 16]));
            let stream = &file[found[0].stream_offset()..];
            let unpacked = super::unpack_stream(&stream[..found[0].packed_size()], found[0].size());
            assert_eq!(unpacked.unwrap(), container);
        }
    }
}
