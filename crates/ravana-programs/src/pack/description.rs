//! What a graphics record's metadata holds of its pipeline's description:
//! eight render-target formats at +0x10, the sample mask at +0x1C, the
//! depth format, the count of targets and the topology type at +0x24, the
//! sample count and quality at +0x28, and at +0x4C the input layout of the
//! bytes +0x38 says: u32 elements, each a u32 name length with the NUL, the
//! name, then u32 semantic index, format, input slot, byte offset, class
//! and step rate.

use super::Graphics;
use crate::u32_at;

/// One element of a record's input layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element<'a> {
    /// The semantic's name, without its NUL.
    pub semantic: &'a [u8],
    /// The semantic's index.
    pub index: u32,
    /// Its format.
    pub format: u32,
    /// Its input slot.
    pub slot: u32,
    /// Its byte offset in its vertex.
    pub offset: u32,
    /// 0 per vertex, 1 per instance.
    pub class: u32,
    /// The instances it steps by.
    pub step_rate: u32,
}

/// The dword of `bytes` at `at`.
fn dword(bytes: &[u8], at: usize) -> Option<u32> {
    u32_at(bytes, at).ok()
}

/// The render-target formats of `record`, 0 for a target not drawn into.
pub fn target_formats(record: &Graphics<'_>) -> Option<[u8; 8]> {
    record.metadata.get(0x10..0x18)?.try_into().ok()
}

/// The depth format, the count of targets and the topology type of
/// `record`.
pub fn depth_targets_topology(record: &Graphics<'_>) -> Option<(u8, u8, u8)> {
    let bytes = record.metadata.get(0x24..0x27)?;
    Some((bytes[0], bytes[1], bytes[2]))
}

/// The sample mask, the sample count and the quality of `record`.
pub fn samples(record: &Graphics<'_>) -> Option<(u32, u32, u32)> {
    Some((
        dword(record.metadata, 0x1C)?,
        dword(record.metadata, 0x28)?,
        dword(record.metadata, 0x2C)?,
    ))
}

/// The input layout of `record`; none where its metadata does not read as
/// one.
pub fn input_layout<'a>(record: &Graphics<'a>) -> Option<Vec<Element<'a>>> {
    let metadata = record.metadata;
    let end = 0x4C + usize::try_from(dword(metadata, 0x38)?).ok()?;
    let count = dword(metadata, 0x4C)?;
    let mut at = 0x50;
    let mut out = Vec::new();
    for _ in 0..count {
        let len = usize::try_from(dword(metadata, at)?).ok()?;
        let name = metadata.get(at + 4..at + 4 + len)?;
        at += 4 + len;
        let field = |nth: usize| dword(metadata, at + 4 * nth);
        out.push(Element {
            semantic: name.split(|&byte| byte == 0).next().unwrap_or_default(),
            index: field(0)?,
            format: field(1)?,
            slot: field(2)?,
            offset: field(3)?,
            class: field(4)?,
            step_rate: field(5)?,
        });
        at += 24;
    }
    (at == end && end <= metadata.len()).then_some(out)
}
