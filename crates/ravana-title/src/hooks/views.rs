//! The game's view records: a table of the views it draws, each record
//! holding a view's camera and the numbers of its projection, and two
//! globals naming the record the frame being drawn uses, one picked by a
//! thread whose static storage carries certain flags and one by any other,
//! as the game's post-processing picks them before it upscales.

/// The view records of one build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewRecords {
    /// The table's first record, as an offset from the image's base.
    pub table: usize,
    /// The bytes of a record.
    pub record_bytes: usize,
    /// The records the table holds.
    pub records: usize,
    /// The globals holding the number of the record in use, four bytes
    /// each, as offsets from the image's base: the first for a thread
    /// whose flags hold none of [`ViewRecords::thread_mask`], the second
    /// for one whose flags hold any.
    pub index: [usize; 2],
    /// Where a thread's static storage block keeps its flags, four bytes.
    pub thread_flags: usize,
    /// The flags that pick the second global.
    pub thread_mask: u32,
    /// The game's thread-storage index, four bytes, as an offset from the
    /// image's base.
    pub thread_index: usize,
}

/// Where a record keeps its camera: sixteen floats, four rows of four,
/// the camera's right, up and back directions and then its place, the
/// camera looking down the opposite of its back direction.
pub const MATRIX: usize = 0xC0;

/// Where a record keeps the numbers of its projection: the near and far
/// planes in either order, the vertical field of view in degrees and the
/// width over the height, four floats.
pub const PLANES: usize = 0x6D0;

/// Build 1.0.2.1's: sixteen records, the two globals side by side, and the
/// game's thread-storage index the copy-back reads too.
pub(super) const VIEW_RECORDS_1_0_2_1: ViewRecords = ViewRecords {
    table: 0xA94_BBB0,
    record_bytes: 0x730,
    records: 16,
    index: [0xA21_0D10, 0xA21_0D14],
    thread_flags: 0x12D8,
    thread_mask: 0x26,
    thread_index: 0x6E0_8B2C,
};

impl ViewRecords {
    /// Where record `number` begins in the image at `base`; none for a
    /// number past the table.
    #[must_use]
    pub fn record(&self, base: usize, number: i32) -> Option<usize> {
        let number = usize::try_from(number)
            .ok()
            .filter(|&number| number < self.records)?;
        Some(base + self.table + number * self.record_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::{MATRIX, PLANES, VIEW_RECORDS_1_0_2_1};

    /// The start of build 1.0.2.1's data, as an offset from the image's
    /// base.
    const DATA_START: usize = 0x67E_2000;

    /// The table, the globals and the thread-storage index lie in the data,
    /// the globals side by side, a record holds its camera before the
    /// numbers of its projection and both inside it, and a number past the
    /// table or below 0 names no record.
    #[test]
    fn the_view_records_lie_in_the_data() {
        let views = VIEW_RECORDS_1_0_2_1;
        assert!(views.table >= DATA_START);
        assert!(views.index[0] >= DATA_START && views.thread_index >= DATA_START);
        assert_eq!(views.index[1], views.index[0] + 4);
        assert_ne!(views.thread_mask, 0);
        const { assert!(MATRIX + 64 <= PLANES) };
        assert!(PLANES + 16 <= views.record_bytes);
        let base = 0x1_4000_0000;
        assert_eq!(views.record(base, 0), Some(base + views.table));
        assert_eq!(
            views.record(base, 15),
            Some(base + views.table + 15 * views.record_bytes)
        );
        assert_eq!(views.record(base, 16), None);
        assert_eq!(views.record(base, -1), None);
    }
}
