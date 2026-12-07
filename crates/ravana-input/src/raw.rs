//! Raw Input's buffered reports, walked one by one: each report starts on
//! an eight-byte boundary after the one before. A report too large to
//! copy whole is passed over by its size, so the reports after it are
//! still read; only a header that runs past the reports ends the walk.

use windows::Win32::UI::Input::{RAWINPUT, RAWINPUTHEADER};

/// The reports `count` reports in `buffer` hold, in order: those that fit a
/// [`RAWINPUT`] with room to spare, each copied out.
pub(crate) fn entries(buffer: &[u64], count: u32) -> Vec<RAWINPUT> {
    let bytes = buffer.len() * 8;
    let mut found = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    let mut offset = 0_usize;
    for _ in 0..count {
        let Some(header) = header_at(buffer, offset) else {
            break;
        };
        let length = usize::try_from(header.dwSize).unwrap_or(usize::MAX);
        if length < size_of::<RAWINPUTHEADER>() || offset + length > bytes {
            break;
        }
        if length <= size_of::<RAWINPUT>() + 64 {
            found.push(copied(buffer, offset, length));
        }
        offset += length.div_ceil(8) * 8;
    }
    found
}

/// The header of the report at byte `offset` of `buffer`, when it fits.
fn header_at(buffer: &[u64], offset: usize) -> Option<RAWINPUTHEADER> {
    if !offset.is_multiple_of(8) || offset + size_of::<RAWINPUTHEADER>() > buffer.len() * 8 {
        return None;
    }
    let entry = buffer.get(offset / 8..)?;
    Some(unsafe { entry.as_ptr().cast::<RAWINPUTHEADER>().read() })
}

/// The report of `length` bytes at byte `offset` of `buffer`, copied into
/// a whole [`RAWINPUT`].
fn copied(buffer: &[u64], offset: usize, length: usize) -> RAWINPUT {
    let mut raw = RAWINPUT::default();
    let copy = length.min(size_of::<RAWINPUT>());
    let source = buffer[offset / 8..].as_ptr().cast::<u8>();
    unsafe { std::ptr::copy_nonoverlapping(source, (&raw mut raw).cast::<u8>(), copy) };
    raw
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Input::{
        RAWINPUT, RAWINPUT_0, RAWINPUTHEADER, RAWKEYBOARD, RIM_TYPEKEYBOARD,
    };

    use super::entries;

    /// A buffer of reports of the sizes `sizes`, each a keyboard's with the
    /// make code its place in the list, laid one after the other on eight
    /// byte boundaries.
    fn laid(sizes: &[usize]) -> Vec<u64> {
        let total: usize = sizes.iter().map(|size| size.div_ceil(8) * 8).sum();
        let mut buffer = vec![0_u64; total / 8 + 1];
        let mut offset = 0;
        for (place, &size) in sizes.iter().enumerate() {
            let raw = RAWINPUT {
                header: RAWINPUTHEADER {
                    dwType: RIM_TYPEKEYBOARD.0,
                    dwSize: u32::try_from(size).unwrap(),
                    ..RAWINPUTHEADER::default()
                },
                data: RAWINPUT_0 {
                    keyboard: RAWKEYBOARD {
                        MakeCode: u16::try_from(place + 1).unwrap(),
                        ..RAWKEYBOARD::default()
                    },
                },
            };
            let copy = size.min(size_of::<RAWINPUT>());
            let target = buffer[offset / 8..].as_mut_ptr().cast::<u8>();
            unsafe {
                std::ptr::copy_nonoverlapping((&raw const raw).cast::<u8>(), target, copy);
            }
            offset += size.div_ceil(8) * 8;
        }
        buffer
    }

    /// The make codes of the reports read.
    fn codes(found: &[RAWINPUT]) -> Vec<u16> {
        found
            .iter()
            .map(|raw| unsafe { raw.data.keyboard.MakeCode })
            .collect()
    }

    /// Every report is read in order; one too large to copy is passed over
    /// by its size and those after it are still read, where the walk once
    /// stopped and lost them; a header past the reports ends the walk.
    #[test]
    fn walks_every_report() {
        let keyboard = size_of::<RAWINPUTHEADER>() + 16;
        let buffer = laid(&[keyboard, keyboard, keyboard]);
        assert_eq!(codes(&entries(&buffer, 3)), [1, 2, 3]);
        let large = size_of::<RAWINPUT>() + 200;
        let buffer = laid(&[keyboard, large, keyboard]);
        assert_eq!(codes(&entries(&buffer, 3)), [1, 3]);
        assert_eq!(codes(&entries(&buffer, 9)), [1, 3]);
        assert_eq!(codes(&entries(&[], 1)), Vec::<u16>::new());
    }
}
