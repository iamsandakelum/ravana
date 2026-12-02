//! The DXBC container a shader comes in: a header, then parts tagged by
//! four characters.
//!
//! ```text
//! 0x00  "DXBC", digest[16], u16 major, u16 minor, u32 total size,
//!       u32 part count, u32 part offsets[count]
//! part  tag[4], u32 size, data[size]
//! ```

use std::fmt;

use crate::{ShaderError, span, u32_at};

/// The header before the part offsets.
const HEADER: usize = 0x20;

/// The most parts a container is believed to hold.
const MOST_PARTS: usize = 64;

/// A part's four-character tag.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Tag(pub [u8; 4]);

impl Tag {
    /// The program: bitcode on the PC, and on the console a header and an
    /// `XDAT` table of native programs.
    pub const DXIL: Self = Self(*b"DXIL");
    /// A second copy of the program with its debug data.
    pub const STAT: Self = Self(*b"STAT");
    /// A program another compiler made natively (`FSPX`).
    pub const ACCC: Self = Self(*b"ACCC");
    /// The root signature.
    pub const RTS0: Self = Self(*b"RTS0");
    /// Pipeline state validation data.
    pub const PSV0: Self = Self(*b"PSV0");
    /// The input signature.
    pub const ISG1: Self = Self(*b"ISG1");
    /// The output signature.
    pub const OSG1: Self = Self(*b"OSG1");
    /// The per-primitive output signature of a mesh shader.
    pub const PSG1: Self = Self(*b"PSG1");
    /// Feature flags.
    pub const SFI0: Self = Self(*b"SFI0");
    /// The shader hash.
    pub const HASH: Self = Self(*b"HASH");
}

impl fmt::Display for Tag {
    /// Writes the tag, printable characters as they are.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for &character in &self.0 {
            let shown = if character.is_ascii_graphic() {
                char::from(character)
            } else {
                '.'
            };
            write!(formatter, "{shown}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Tag {
    /// Writes the tag as [`fmt::Display`] does.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

/// One part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part<'a> {
    /// Its tag.
    pub tag: Tag,
    /// Its data.
    pub data: &'a [u8],
}

/// A parsed container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container<'a> {
    /// The digest the header carries.
    pub digest: [u8; 16],
    /// The parts, in the order of the offset table.
    pub parts: Vec<Part<'a>>,
}

impl<'a> Container<'a> {
    /// Parses `data`.
    ///
    /// # Errors
    ///
    /// Returns [`ShaderError::NotContainer`] without the `DXBC` magic, and
    /// [`ShaderError::Malformed`] when the sizes and offsets contradict the
    /// data.
    pub fn parse(data: &'a [u8]) -> Result<Self, ShaderError> {
        if data.len() < HEADER || !data.starts_with(b"DXBC") {
            return Err(ShaderError::NotContainer);
        }
        let digest = span(data, 4, 16)
            .and_then(|bytes| bytes.first_chunk::<16>())
            .copied()
            .ok_or(ShaderError::NotContainer)?;
        let total = u32_at(data, 0x18)? as usize;
        let data = data
            .get(..total)
            .filter(|_| total >= HEADER)
            .ok_or(ShaderError::Malformed("the container's size disagrees"))?;
        let count = u32_at(data, 0x1C)? as usize;
        if count > MOST_PARTS {
            return Err(ShaderError::Malformed("too many parts"));
        }
        let table_end = HEADER + 4 * count;
        let mut parts = Vec::with_capacity(count);
        for index in 0..count {
            let offset = u32_at(data, HEADER + 4 * index)? as usize;
            if offset < table_end {
                return Err(ShaderError::Malformed("a part overlaps the header"));
            }
            let tag = span(data, offset, 4)
                .and_then(|bytes| bytes.first_chunk::<4>())
                .copied()
                .ok_or(ShaderError::Malformed("a part runs past the container"))?;
            let size = u32_at(data, offset + 4)? as usize;
            let body = span(data, offset + 8, size)
                .ok_or(ShaderError::Malformed("a part runs past the container"))?;
            parts.push(Part {
                tag: Tag(tag),
                data: body,
            });
        }
        Ok(Self { digest, parts })
    }

    /// The data of the first part tagged `tag`.
    pub fn part(&self, tag: Tag) -> Option<&'a [u8]> {
        self.parts
            .iter()
            .find(|part| part.tag == tag)
            .map(|part| part.data)
    }

    /// The digest its `HASH` part holds.
    pub fn hash(&self) -> Option<[u8; 16]> {
        hash_of(self.part(Tag::HASH)?)
    }
}

/// The digest of a `HASH` part's data: a `u32` of flags, then 16 bytes.
fn hash_of(part: &[u8]) -> Option<[u8; 16]> {
    span(part, 4, 16)?.try_into().ok()
}

/// What the `HASH` part says of a container whose first bytes are
/// `prefix`: its digest, or how many bytes of the container hold it when
/// `prefix` is too short; `None` when the container has no such part.
pub fn hash_in_prefix(prefix: &[u8]) -> Option<Result<[u8; 16], usize>> {
    if !prefix.starts_with(b"DXBC") {
        return None;
    }
    let count = u32_at(prefix, 0x1C).ok()? as usize;
    if count > MOST_PARTS {
        return None;
    }
    let table_end = HEADER + 4 * count;
    if prefix.len() < table_end {
        return Some(Err(table_end));
    }
    for index in 0..count {
        let offset = u32_at(prefix, HEADER + 4 * index).ok()? as usize;
        let Some(tag) = span(prefix, offset, 4) else {
            return Some(Err(offset + 28));
        };
        if tag == Tag::HASH.0 {
            return Some(
                span(prefix, offset + 8, 20)
                    .and_then(hash_of)
                    .ok_or(offset + 28),
            );
        }
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Container, Tag};
    use crate::ShaderError;

    /// A container of `parts`.
    pub(crate) fn build(parts: &[(Tag, &[u8])]) -> Vec<u8> {
        let table = 0x20 + 4 * parts.len();
        let total = table + parts.iter().map(|(_, data)| 8 + data.len()).sum::<usize>();
        let mut out = b"DXBC".to_vec();
        out.extend([0; 16]);
        out.extend(1_u16.to_le_bytes());
        out.extend(0_u16.to_le_bytes());
        out.extend(u32::try_from(total).unwrap().to_le_bytes());
        out.extend(u32::try_from(parts.len()).unwrap().to_le_bytes());
        let mut offset = table;
        for (_, data) in parts {
            out.extend(u32::try_from(offset).unwrap().to_le_bytes());
            offset += 8 + data.len();
        }
        for (tag, data) in parts {
            out.extend(tag.0);
            out.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
            out.extend(*data);
        }
        out
    }

    /// Parts come back by tag.
    #[test]
    fn reads_parts() {
        let bytes = build(&[(Tag::SFI0, &[1, 2, 3, 4]), (Tag::HASH, &[9; 20])]);
        let container = Container::parse(&bytes).unwrap();
        assert_eq!(container.parts.len(), 2);
        assert_eq!(container.part(Tag::SFI0), Some(&[1_u8, 2, 3, 4][..]));
        assert_eq!(container.part(Tag::HASH).map(<[u8]>::len), Some(20));
        assert_eq!(container.part(Tag::DXIL), None);
        assert_eq!(container.hash(), Some([9; 16]));
    }

    /// The digest is found in a prefix of the container, or the prefix
    /// needed is named.
    #[test]
    fn hash_in_prefixes() {
        let mut hash = [0_u8; 20];
        hash[4..].copy_from_slice(&[5; 16]);
        let bytes = build(&[(Tag::SFI0, &[0; 100]), (Tag::HASH, &hash)]);
        let whole = super::hash_in_prefix(&bytes);
        assert_eq!(whole, Some(Ok([5; 16])));
        let Some(Err(needed)) = super::hash_in_prefix(&bytes[..0x30]) else {
            panic!("a short prefix names what it needs");
        };
        assert_eq!(super::hash_in_prefix(&bytes[..needed]), Some(Ok([5; 16])));
        let none = build(&[(Tag::SFI0, &[0; 8])]);
        assert_eq!(super::hash_in_prefix(&none), None);
    }

    /// Cut, damaged and foreign data is refused without panicking.
    #[test]
    fn refuses_bad_data() {
        let bytes = build(&[(Tag::SFI0, &[0; 8])]);
        for len in 0..bytes.len() {
            assert!(Container::parse(&bytes[..len]).is_err());
        }
        for offset in [0_u32, 0x23, u32::MAX] {
            let mut bad = bytes.clone();
            bad[0x20..0x24].copy_from_slice(&offset.to_le_bytes());
            assert!(Container::parse(&bad).is_err());
        }
        assert_eq!(Container::parse(b"nope"), Err(ShaderError::NotContainer));
    }
}
