//! Little-endian reads and writes on byte buffers, with bounds checks.

use crate::{LoaderError, LoaderResult};

/// Reads a `u16` at `offset`.
pub(crate) fn read_u16(data: &[u8], offset: usize) -> LoaderResult<u16> {
    let bytes = data
        .get(offset..offset + 2)
        .ok_or(LoaderError::Layout("read past the end"))?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

/// Reads a `u32` at `offset`.
pub(crate) fn read_u32(data: &[u8], offset: usize) -> LoaderResult<u32> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or(LoaderError::Layout("read past the end"))?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Reads a `u64` at `offset`.
pub(crate) fn read_u64(data: &[u8], offset: usize) -> LoaderResult<u64> {
    let low = u64::from(read_u32(data, offset)?);
    let high = u64::from(read_u32(data, offset + 4)?);
    Ok(low | (high << 32))
}

/// Writes `bytes` at `offset`.
pub(crate) fn write(data: &mut [u8], offset: usize, bytes: &[u8]) -> LoaderResult<()> {
    data.get_mut(offset..offset + bytes.len())
        .ok_or(LoaderError::Layout("write past the end"))?
        .copy_from_slice(bytes);
    Ok(())
}

/// Writes a `u16` at `offset`.
pub(crate) fn write_u16(data: &mut [u8], offset: usize, value: u16) -> LoaderResult<()> {
    write(data, offset, &value.to_le_bytes())
}

/// Writes a `u32` at `offset`.
pub(crate) fn write_u32(data: &mut [u8], offset: usize, value: u32) -> LoaderResult<()> {
    write(data, offset, &value.to_le_bytes())
}

/// Writes a `u64` at `offset`.
pub(crate) fn write_u64(data: &mut [u8], offset: usize, value: u64) -> LoaderResult<()> {
    write(data, offset, &value.to_le_bytes())
}

/// `value` rounded up to a multiple of `alignment`, which must be a power of two.
pub(crate) fn align_up(value: u32, alignment: u32) -> LoaderResult<u32> {
    let mask = alignment
        .checked_sub(1)
        .ok_or(LoaderError::Layout("zero alignment"))?;
    value
        .checked_add(mask)
        .map(|sum| sum & !mask)
        .ok_or(LoaderError::Layout("size overflow"))
}

#[cfg(test)]
mod tests {
    use super::{align_up, read_u64, write_u64};

    /// Values round-trip and alignment rounds up to the next multiple.
    #[test]
    fn round_trips_and_aligns() {
        let mut data = [0_u8; 16];
        write_u64(&mut data, 4, 0x0123_4567_89AB_CDEF).unwrap();
        assert_eq!(read_u64(&data, 4).unwrap(), 0x0123_4567_89AB_CDEF);
        assert!(read_u64(&data, 12).is_err());
        assert_eq!(align_up(0x1001, 0x1000).unwrap(), 0x2000);
        assert_eq!(align_up(0x1000, 0x1000).unwrap(), 0x1000);
    }
}
