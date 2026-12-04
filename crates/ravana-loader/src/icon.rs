//! Ravana's icon filed as resources of a prepared executable: each picture
//! of a Windows icon file under `RT_ICON` and their directory under
//! `RT_GROUP_ICON`, so Explorer, the taskbar and Task Manager show it and
//! the runtime can give it to the game's window.

use crate::bytes::{read_u16, read_u32};
use crate::{LoaderError, LoaderResult};

/// The group the icon is filed under, which the runtimes load for the
/// game's window.
pub const ICON_GROUP: u16 = 1;

/// `RT_ICON`.
const ICON: u32 = 3;

/// `RT_GROUP_ICON`.
const GROUP: u32 = 14;

/// U.S. English, the language the resources are filed under.
const LANGUAGE: u32 = 0x0409;

/// Size of a resource directory's header.
const DIRECTORY: usize = 16;

/// Size of a resource directory's entry.
const ENTRY: usize = 8;

/// Size of a resource data entry.
const DATA_ENTRY: usize = 16;

/// The bit of an entry's target marking a directory.
const SUBDIRECTORY: u32 = 0x8000_0000;

/// Size of an icon file's directory entry.
const FILE_ENTRY: usize = 16;

/// Bytes of an icon file's directory entry kept in a group's entry: size,
/// colours, planes, bits and length.
const KEPT: usize = 12;

/// Alignment of each resource's data.
const DATA_ALIGNMENT: usize = 8;

/// One picture of an icon file.
#[derive(Debug, Clone, Copy)]
struct Picture<'a> {
    /// The first bytes of its directory entry, as a group lists it.
    entry: &'a [u8],
    /// Its image, a bitmap or a PNG.
    bytes: &'a [u8],
}

/// The pictures of the icon file `icon`.
fn pictures(icon: &[u8]) -> LoaderResult<Vec<Picture<'_>>> {
    if read_u16(icon, 0)? != 0 || read_u16(icon, 2)? != 1 {
        return Err(LoaderError::Layout("the icon is not a Windows icon"));
    }
    let count = read_u16(icon, 4)?;
    if count == 0 {
        return Err(LoaderError::Layout("the icon has no pictures"));
    }
    (0..usize::from(count))
        .map(|index| {
            let at = 6 + index * FILE_ENTRY;
            let length = usize::try_from(read_u32(icon, at + 8)?);
            let offset = usize::try_from(read_u32(icon, at + 12)?);
            let (Ok(length), Ok(offset)) = (length, offset) else {
                return Err(LoaderError::Layout("the icon is cut short"));
            };
            let entry = icon.get(at..at + KEPT);
            let bytes = offset
                .checked_add(length)
                .and_then(|end| icon.get(offset..end));
            match (entry, bytes) {
                (Some(entry), Some(bytes)) => Ok(Picture { entry, bytes }),
                _ => Err(LoaderError::Layout("the icon is cut short")),
            }
        })
        .collect()
}

/// `value` as a 32-bit offset or size.
fn narrow(value: usize) -> LoaderResult<u32> {
    u32::try_from(value).map_err(|_| LoaderError::Layout("the icon is too large"))
}

/// Appends a directory header listing `entries` entries by number.
fn directory(out: &mut Vec<u8>, entries: u16) {
    out.extend([0; 12]);
    out.extend(0_u16.to_le_bytes());
    out.extend(entries.to_le_bytes());
}

/// Appends a directory entry naming `id` and leading to `target`.
fn entry(out: &mut Vec<u8>, id: u32, target: u32) {
    out.extend(id.to_le_bytes());
    out.extend(target.to_le_bytes());
}

/// The group's data: the icon directory with each picture's resource
/// number in place of its file offset.
fn group(pictures: &[Picture<'_>], count: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + pictures.len() * (KEPT + 2));
    out.extend(0_u16.to_le_bytes());
    out.extend(1_u16.to_le_bytes());
    out.extend(count.to_le_bytes());
    for (id, picture) in (1_u16..).zip(pictures) {
        out.extend_from_slice(picture.entry);
        out.extend(id.to_le_bytes());
    }
    out
}

/// The resource tree filing the icon file `icon`, laid out to sit at
/// `base`, the RVA of its first byte, which is a multiple of eight: the
/// root, the two kinds, a directory per picture and one for the group, each
/// leading to its language's data entry, then the data.
///
/// # Errors
///
/// Returns an error when `icon` is not a Windows icon file, is cut short or
/// is too large.
pub(crate) fn resources(icon: &[u8], base: u32) -> LoaderResult<Vec<u8>> {
    let pictures = pictures(icon)?;
    let count = read_u16(icon, 4)?;
    let images = usize::from(count);
    let named = DIRECTORY + ENTRY;
    let icon_kind = DIRECTORY + 2 * ENTRY;
    let group_kind = icon_kind + DIRECTORY + images * ENTRY;
    let icon_names = group_kind + named;
    let group_name = icon_names + images * named;
    let data_entries = group_name + named;
    let mut out = Vec::new();
    directory(&mut out, 2);
    entry(&mut out, ICON, SUBDIRECTORY | narrow(icon_kind)?);
    entry(&mut out, GROUP, SUBDIRECTORY | narrow(group_kind)?);
    directory(&mut out, count);
    for (id, index) in (1_u32..).zip(0..images) {
        entry(
            &mut out,
            id,
            SUBDIRECTORY | narrow(icon_names + index * named)?,
        );
    }
    directory(&mut out, 1);
    entry(
        &mut out,
        u32::from(ICON_GROUP),
        SUBDIRECTORY | narrow(group_name)?,
    );
    for index in 0..=images {
        directory(&mut out, 1);
        entry(
            &mut out,
            LANGUAGE,
            narrow(data_entries + index * DATA_ENTRY)?,
        );
    }
    let group = group(&pictures, count);
    let blobs: Vec<&[u8]> = pictures
        .iter()
        .map(|picture| picture.bytes)
        .chain([group.as_slice()])
        .collect();
    let mut at = (data_entries + blobs.len() * DATA_ENTRY).next_multiple_of(DATA_ALIGNMENT);
    for blob in &blobs {
        let rva = base
            .checked_add(narrow(at)?)
            .ok_or(LoaderError::Layout("the icon is too large"))?;
        out.extend(rva.to_le_bytes());
        out.extend(narrow(blob.len())?.to_le_bytes());
        out.extend([0; 8]);
        at = (at + blob.len()).next_multiple_of(DATA_ALIGNMENT);
    }
    for blob in blobs {
        out.resize(out.len().next_multiple_of(DATA_ALIGNMENT), 0);
        out.extend_from_slice(blob);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{ICON_GROUP, resources};
    use crate::bytes::{read_u16, read_u32};

    /// An icon file of two pictures, of three and five bytes.
    fn icon() -> Vec<u8> {
        let mut out = vec![0, 0, 1, 0, 2, 0];
        for (side, length, offset) in [(16_u8, 3_u32, 38_u32), (0, 5, 41)] {
            out.extend([side, side, 0, 0, 1, 0, 32, 0]);
            out.extend(length.to_le_bytes());
            out.extend(offset.to_le_bytes());
        }
        out.extend([1, 2, 3, 4, 5, 6, 7, 8]);
        out
    }

    /// The data `tree`, laid out at `base`, files under kind `kind`, number
    /// `id` and its one language.
    fn find(tree: &[u8], base: u32, kind: u32, id: u32) -> Vec<u8> {
        let mut at = 0_usize;
        for key in [kind, id] {
            let entries = usize::from(read_u16(tree, at + 14).unwrap());
            let found = (0..entries)
                .map(|index| at + 16 + index * 8)
                .find(|&entry| read_u32(tree, entry).unwrap() == key)
                .unwrap();
            let target = read_u32(tree, found + 4).unwrap();
            assert_ne!(target & 0x8000_0000, 0);
            at = usize::try_from(target & 0x7FFF_FFFF).unwrap();
        }
        assert_eq!(read_u16(tree, at + 14).unwrap(), 1);
        assert_eq!(read_u32(tree, at + 16).unwrap(), 0x0409);
        let data = usize::try_from(read_u32(tree, at + 20).unwrap()).unwrap();
        let rva = read_u32(tree, data).unwrap();
        let length = usize::try_from(read_u32(tree, data + 4).unwrap()).unwrap();
        assert_eq!(rva % 8, 0);
        let start = usize::try_from(rva - base).unwrap();
        tree[start..start + length].to_vec()
    }

    /// Each picture is filed under its number and the group lists them by
    /// those numbers, with the sizes and lengths the file gave.
    #[test]
    fn files_each_picture_and_their_group() {
        let base = 0x1234_5000;
        let tree = resources(&icon(), base).unwrap();
        assert_eq!(find(&tree, base, 3, 1), [1, 2, 3]);
        assert_eq!(find(&tree, base, 3, 2), [4, 5, 6, 7, 8]);
        let group = find(&tree, base, 14, u32::from(ICON_GROUP));
        assert_eq!(&group[..6], &[0, 0, 1, 0, 2, 0]);
        assert_eq!(&group[6..18], &[16, 16, 0, 0, 1, 0, 32, 0, 3, 0, 0, 0]);
        assert_eq!(&group[18..20], &[1, 0]);
        assert_eq!(&group[20..32], &[0, 0, 0, 0, 1, 0, 32, 0, 5, 0, 0, 0]);
        assert_eq!(&group[32..34], &[2, 0]);
    }

    /// Files that are not icons, or whose pictures run past their end, are
    /// refused.
    #[test]
    fn refuses_what_is_not_an_icon() {
        assert!(resources(b"not an icon", 0).is_err());
        let mut short = icon();
        short.truncate(40);
        assert!(resources(&short, 0).is_err());
        assert!(resources(&[0, 0, 1, 0, 0, 0], 0).is_err());
    }
}
