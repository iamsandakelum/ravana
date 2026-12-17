//! The game's camera for DLSS Frame Generation and for DLSS's history
//! through the game's repeated resets, read from the game's own view
//! record (`ravana_title::hooks::ViewRecords`) on the thread that records
//! its upscale dispatch, on the build Ravana knows: the record the game's
//! post-processing takes its upscaler's planes and field of view from,
//! picked as it picks it, by the calling thread's flags. Every read is
//! guarded, so memory the game has not set up reads as no camera.

use std::sync::OnceLock;

use ravana_core::graphics::FrameKind;
use ravana_graphics::upscale::camera::{self, Camera};
use ravana_graphics::upscale::history;
use ravana_title::hooks::{VIEW_MATRIX as MATRIX, VIEW_PLANES as PLANES, ViewRecords};

/// The view records and the image's base, once placed.
static AT: OnceLock<(ViewRecords, usize)> = OnceLock::new();

/// Gives DLSS the game's camera from the view records of the build hashing
/// to `build`, its image at `base`, when the build is known and DLSS's
/// frame generation is asked for, or an upscaling DLSS's history reads it
/// for.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let (_, upscaling, frames) = ravana_graphics::effective::asked();
    let generating = frames.kind() == Some(FrameKind::Dlss);
    let keeping = history::reads_camera(upscaling);
    if !generating && !keeping {
        return;
    }
    let Some(records) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.view_records)
    else {
        tracing::info!(target: "d3d12", generating, keeping, "this build is unknown to Ravana; DLSS reads no camera of the game's: frame generation keeps its stand-in camera, and DLSS's history passes every reset on");
        return;
    };
    if AT.set((records, base)).is_ok() && camera::set_source(read) {
        tracing::info!(target: "d3d12", generating, keeping, "DLSS reads the game's camera from its view records");
    }
}

/// The game's camera on the calling thread.
fn read() -> Option<Camera> {
    let (records, base) = AT.get()?;
    camera_at(records, *base, ravana_sys::process::static_storage)
}

/// The four-byte word at `at`, none where it cannot be read.
fn word(at: usize) -> Option<u32> {
    let mut bytes = [0_u8; 4];
    ravana_sys::safe::read(at, &mut bytes).then_some(u32::from_le_bytes(bytes))
}

/// The `N` floats from `at`, none where one cannot be read.
fn floats<const N: usize>(at: usize) -> Option<[f32; N]> {
    let mut out = [0.0_f32; N];
    for (number, value) in out.iter_mut().enumerate() {
        *value = f32::from_bits(word(at + 4 * number)?);
    }
    Some(out)
}

/// The camera of the record `records` name for the calling thread, in the
/// image at `base`, the thread's static storage block found by `storage`
/// from the game's thread-storage index: none where the thread has no
/// block, the number is past the table, or anything cannot be read.
fn camera_at(records: &ViewRecords, base: usize, storage: fn(u32) -> usize) -> Option<Camera> {
    let block = storage(word(base + records.thread_index)?);
    if block == 0 {
        return None;
    }
    let flags = word(block + records.thread_flags)?;
    let picked = records.index[usize::from(flags & records.thread_mask != 0)];
    let number = i32::from_le_bytes(word(base + picked)?.to_le_bytes());
    let record = records.record(base, number)?;
    let flat: [f32; 16] = floats(record + MATRIX)?;
    let [near, far, fov_degrees, aspect] = floats(record + PLANES)?;
    Some(Camera {
        matrix: std::array::from_fn(|row| std::array::from_fn(|column| flat[row * 4 + column])),
        near,
        far,
        fov_degrees,
        aspect,
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use ravana_title::hooks::ViewRecords;

    use super::{MATRIX, PLANES, camera_at};

    /// Records laid out in a small image of the test's own: two of them
    /// from 0x100, the numbers at 0x10 and 0x14, the thread-storage index
    /// at 0x20, the flags at 8 in a thread's block.
    const RECORDS: ViewRecords = ViewRecords {
        table: 0x100,
        record_bytes: 0x730,
        records: 2,
        index: [0x10, 0x14],
        thread_flags: 8,
        thread_mask: 0x26,
        thread_index: 0x20,
    };

    /// The thread-storage index the image names.
    const INDEX: u32 = 7;

    thread_local! {
        /// The calling thread's block, 0 for none.
        static BLOCK: Cell<usize> = const { Cell::new(0) };
    }

    /// The calling thread's block for [`INDEX`], none for any other.
    fn storage(index: u32) -> usize {
        if index == INDEX { BLOCK.get() } else { 0 }
    }

    /// Writes `value` at `at` in `image`.
    fn put(image: &mut [u8], at: usize, value: u32) {
        image[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// The image with the numbers `index` and two records, each holding a
    /// camera looking down the world's second axis, the first at 100 along
    /// its first axis and the second at 110, their planes far first.
    fn laid_out(index: [u32; 2]) -> Vec<u8> {
        let mut image = vec![0_u8; 0x1000];
        put(&mut image, RECORDS.thread_index, INDEX);
        put(&mut image, RECORDS.index[0], index[0]);
        put(&mut image, RECORDS.index[1], index[1]);
        for (number, along) in [(0, 100.0), (1, 110.0)] {
            let record = RECORDS.table + number * RECORDS.record_bytes;
            let rows: [[f32; 4]; 4] = [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, -1.0, 0.0, 0.0],
                [along, -5.0, 2.0, 1.0],
            ];
            for (at, value) in rows.iter().flatten().enumerate() {
                put(&mut image, record + MATRIX + 4 * at, value.to_bits());
            }
            for (at, value) in [10_000.0_f32, 0.15, 50.0, 16.0 / 9.0].iter().enumerate() {
                put(&mut image, record + PLANES + 4 * at, value.to_bits());
            }
        }
        image
    }

    /// A thread whose flags hold none of the mask reads the record the
    /// first number names, one holding any reads the second's, its matrix
    /// row by row and its planes as written; a thread with no block, a
    /// number past the table or below 0 reads none.
    #[test]
    fn the_thread_s_flags_pick_the_record() {
        let image = laid_out([1, 0]);
        let base = image.as_ptr().expose_provenance();
        let mut block = [0_u8; 16];
        BLOCK.set(block.as_ptr().expose_provenance());
        let camera = camera_at(&RECORDS, base, storage).unwrap();
        assert_eq!(camera.matrix[3], [110.0, -5.0, 2.0, 1.0]);
        assert_eq!(camera.matrix[2], [0.0, -1.0, 0.0, 0.0]);
        assert_eq!(
            (camera.near, camera.far, camera.fov_degrees, camera.aspect),
            (10_000.0, 0.15, 50.0, 16.0 / 9.0)
        );
        block[8] = 0x02;
        BLOCK.set(block.as_mut_ptr().expose_provenance());
        let render = camera_at(&RECORDS, base, storage).unwrap();
        assert_eq!(render.matrix[3], [100.0, -5.0, 2.0, 1.0]);
        let past = laid_out([2, 2]);
        let past_base = past.as_ptr().expose_provenance();
        assert_eq!(camera_at(&RECORDS, past_base, storage), None);
        let below = laid_out([u32::MAX, u32::MAX]);
        let below_base = below.as_ptr().expose_provenance();
        assert_eq!(camera_at(&RECORDS, below_base, storage), None);
        BLOCK.set(0);
        assert_eq!(camera_at(&RECORDS, base, storage), None);
    }
}
