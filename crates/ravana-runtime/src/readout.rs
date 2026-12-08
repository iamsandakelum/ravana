//! What the game makes of its screen's shape, read out while it runs on
//! the build Ravana knows, for starts at outputs of other sizes and
//! shapes. Once a second a thread reads the screen's size, the view class
//! as stored and as its getter gives it, the output's width over its
//! height and the one the views are given, the device settings' output
//! and the UI targets' sizes, the pillarbox and its bars, and the shape
//! and height of view of the two view records the game picks between. It
//! logs them at the first read and whenever any but a height of view
//! changes, and gives the panels the view's shape and the stage each time.
//! Every read is guarded, so memory the game has not set up reads as
//! nothing.

use std::time::Duration;

use ravana_core::switches::Text;
use ravana_title::hooks::{VIEW_PLANES as PLANES, ViewRecords};
use ravana_title::output::Shape;

use crate::image::LoadedImage;

/// The build the launcher found, by its BLAKE3 hash.
static BUILD: Text = Text::new("RAVANA_BUILD");

/// How often the places are read.
const EVERY: Duration = Duration::from_secs(1);

/// Where a view record's height of view lies among the numbers of its
/// projection.
const HEIGHT_OF_VIEW: usize = 8;

/// Where a view record's width over its height lies among the numbers of
/// its projection.
const VIEW_SHAPE: usize = 12;

/// The view class's getter: it takes nothing and gives the class in
/// `xmm0`.
type Getter = unsafe extern "system" fn() -> f32;

/// One read of the places, words as found so that floats compare by their
/// bits; none where a place could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Reading {
    /// The screen's width and height.
    screen: Option<[u32; 2]>,
    /// The view class as stored.
    stored_class: Option<u32>,
    /// The view class as its getter gives it.
    class: u32,
    /// The output's width over its height, as the device settings keep it.
    output_aspect: Option<u32>,
    /// The width over the height the views are given.
    view_aspect: Option<u32>,
    /// The device settings' output size.
    output: Option<[u32; 2]>,
    /// The UI targets' size.
    targets: Option<[u32; 2]>,
    /// Whether the pillarbox is on.
    pillarbox: Option<u8>,
    /// The pillarbox's bars.
    bars: Option<[u32; 2]>,
    /// The width over the height of the two view records in use.
    view_shapes: [Option<u32>; 2],
}

/// Starts the readout of the game in `image`, when its build is the one
/// Ravana knows.
pub(crate) fn start(image: LoadedImage) {
    let Some(build) = BUILD.get() else {
        return;
    };
    let (Some(shape), Some(hooks)) = (
        ravana_title::output::shape(build),
        ravana_title::hooks::hooks(build),
    ) else {
        return;
    };
    let base = image.base_address();
    let records = &hooks.view_records;
    let getter = unsafe { std::mem::transmute::<usize, Getter>(base + shape.class) };
    let started = std::thread::Builder::new()
        .name(String::from("ravana shape readout"))
        .spawn(move || watch(shape, records, base, getter));
    if let Err(error) = started {
        tracing::warn!(target: "display", %error, "the readout of the game's screen shape could not start");
    }
}

/// Reads the places once a second for ever, giving the panels the view's
/// shape and the stage each time, logging at the first read and at every
/// change but a height of view's.
fn watch(shape: &Shape, records: &ViewRecords, base: usize, getter: Getter) {
    let mut last = None;
    loop {
        let (reading, heights) = read(shape, records, base, getter);
        if let Some(stage) = reading.screen {
            ravana_graphics::output::shapes::set_view(
                f32::from_bits(reading.class),
                (stage[0], stage[1]),
            );
        }
        if last != Some(reading) {
            log(&reading, heights);
            last = Some(reading);
        }
        std::thread::sleep(EVERY);
    }
}

/// One read of the places of `shape` and `records` in the image at `base`,
/// the class from `getter`, and the heights of view of the two records in
/// use.
fn read(
    shape: &Shape,
    records: &ViewRecords,
    base: usize,
    getter: Getter,
) -> (Reading, [Option<u32>; 2]) {
    let in_use = records.index.map(|index| {
        word(base + index).and_then(|number| records.record(base, number.cast_signed()))
    });
    let projection = |offset: usize| in_use.map(|record| word(record? + PLANES + offset));
    let reading = Reading {
        screen: pair(base + shape.screen),
        stored_class: word(base + shape.stored_class),
        class: unsafe { getter() }.to_bits(),
        output_aspect: word(base + shape.output_aspect),
        view_aspect: word(base + shape.view_aspect),
        output: pair(base + shape.output),
        targets: pair(base + shape.targets),
        pillarbox: byte(base + shape.pillarbox),
        bars: pair(base + shape.bars),
        view_shapes: projection(VIEW_SHAPE),
    };
    (reading, projection(HEIGHT_OF_VIEW))
}

/// Logs `reading` with the heights of view of the two records in use.
fn log(reading: &Reading, heights: [Option<u32>; 2]) {
    let floats = |words: [Option<u32>; 2]| words.map(|found| found.map(f32::from_bits));
    tracing::info!(
        target: "display",
        screen = %size(reading.screen),
        class = f32::from_bits(reading.class),
        stored_class = ?reading.stored_class.map(f32::from_bits),
        output_aspect = ?reading.output_aspect.map(f32::from_bits),
        view_aspect = ?reading.view_aspect.map(f32::from_bits),
        output = %size(reading.output),
        targets = %size(reading.targets),
        pillarbox = ?reading.pillarbox,
        bars = ?reading.bars.map(|bars| bars.map(f32::from_bits)),
        view_shapes = ?floats(reading.view_shapes),
        view_heights = ?floats(heights),
        "what the game makes of its screen's shape"
    );
}

/// `sides` as `WxH`, or `?` where they could not be read.
fn size(sides: Option<[u32; 2]>) -> String {
    sides.map_or_else(
        || String::from("?"),
        |[width, height]| format!("{width}x{height}"),
    )
}

/// The byte at `at`, none where it cannot be read.
fn byte(at: usize) -> Option<u8> {
    let mut bytes = [0_u8; 1];
    ravana_sys::safe::read(at, &mut bytes).then_some(u8::from_le_bytes(bytes))
}

/// The four-byte word at `at`, none where it cannot be read.
fn word(at: usize) -> Option<u32> {
    let mut bytes = [0_u8; 4];
    ravana_sys::safe::read(at, &mut bytes).then_some(u32::from_le_bytes(bytes))
}

/// The two words from `at`, none where either cannot be read.
fn pair(at: usize) -> Option<[u32; 2]> {
    Some([word(at)?, word(at + 4)?])
}

#[cfg(test)]
mod tests {
    use ravana_title::hooks::{VIEW_PLANES as PLANES, ViewRecords};
    use ravana_title::output::Shape;

    use super::{read, size};

    /// The places of a small image of the test's own.
    const SHAPE: Shape = Shape {
        screen: 0x100,
        stored_class: 0x110,
        class: 0,
        output_aspect: 0x120,
        view_aspect: 0x130,
        output: 0x140,
        targets: 0x150,
        pillarbox: 0x160,
        bars: 0x168,
    };

    /// Two view records from 0x1000, their numbers at 0x200 and 0x204.
    const RECORDS: ViewRecords = ViewRecords {
        table: 0x1000,
        record_bytes: 0x730,
        records: 2,
        index: [0x200, 0x204],
        thread_flags: 0,
        thread_mask: 0,
        thread_index: 0,
    };

    /// A getter of the class that gives 2.5.
    extern "system" fn class() -> f32 {
        2.5
    }

    /// Writes `value` at `at` in `image`.
    fn put(image: &mut [u8], at: usize, value: u32) {
        image[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Every place reads as written, each record in use gives its shape
    /// and height of view, and a record number past the table reads as no
    /// record.
    #[test]
    fn reads_what_the_game_keeps() {
        let mut image = vec![0_u8; 0x2000];
        for (at, value) in [
            (0x100, 3440),
            (0x104, 1440),
            (0x110, (16.0_f32 / 9.0).to_bits()),
            (0x120, 2.25_f32.to_bits()),
            (0x130, 2.5_f32.to_bits()),
            (0x140, 3440),
            (0x144, 1440),
            (0x150, 3440),
            (0x154, 1440),
            (0x168, 0),
            (0x16C, 0.125_f32.to_bits()),
            (0x200, 1),
            (0x204, 0),
        ] {
            put(&mut image, at, value);
        }
        image[0x160] = 1;
        for (number, height, shape) in [(0, 40.0_f32, 1.75_f32), (1, 50.0, 2.5)] {
            let planes = RECORDS.table + number * RECORDS.record_bytes + PLANES;
            put(&mut image, planes + 8, height.to_bits());
            put(&mut image, planes + 12, shape.to_bits());
        }
        let base = image.as_ptr().addr();
        let (reading, heights) = read(&SHAPE, &RECORDS, base, class);
        assert_eq!(size(reading.screen), "3440x1440");
        assert_eq!(reading.class, 2.5_f32.to_bits());
        assert_eq!(reading.stored_class, Some((16.0_f32 / 9.0).to_bits()));
        assert_eq!(reading.output_aspect, Some(2.25_f32.to_bits()));
        assert_eq!(reading.view_aspect, Some(2.5_f32.to_bits()));
        assert_eq!(reading.output, Some([3440, 1440]));
        assert_eq!(reading.targets, Some([3440, 1440]));
        assert_eq!(reading.pillarbox, Some(1));
        assert_eq!(reading.bars, Some([0, 0.125_f32.to_bits()]));
        assert_eq!(
            reading.view_shapes,
            [Some(2.5_f32.to_bits()), Some(1.75_f32.to_bits())]
        );
        assert_eq!(
            heights,
            [Some(50.0_f32.to_bits()), Some(40.0_f32.to_bits())]
        );
        put(&mut image, 0x200, 7);
        let (reading, heights) = read(&SHAPE, &RECORDS, base, class);
        assert_eq!(reading.view_shapes[0], None);
        assert_eq!(heights[0], None);
        assert_eq!(size(None), "?");
    }
}
