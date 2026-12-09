//! The shape the game draws for, told in one line once it presents and
//! again whenever that shape changes, on the build Ravana knows: the
//! screen size its frame resets write, its view class as stored and as its
//! getter gives it to the cameras, its interface targets' aspect and the
//! class picked from them, the output size of its device settings and its
//! interface targets' size, its pillarbox and the bars it gives, the
//! vertical field of view and aspect of the view records its frames take,
//! and where each plane of its last present is shown. A change of the field
//! of view alone is not told again. Each meter second the view's shape and
//! the screen are also given to the panels. Every read is guarded, so
//! memory the game has not set up reads as none.

use std::fmt::Write as _;
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_graphics::queue::present::{self, Placement};
use ravana_title::hooks::{ShapeGlobals, VIEW_PLANES as PLANES, ViewRecords};

/// The view class's getter: it takes nothing and gives the class in
/// `xmm0`.
type Getter = unsafe extern "system" fn() -> f32;

/// The shape globals, the view records, the image's base and the class's
/// getter there, once placed.
static AT: OnceLock<(ShapeGlobals, ViewRecords, usize, Getter)> = OnceLock::new();

/// The readout last told.
static TOLD: Mutex<Option<Readout>> = Mutex::new(None);

/// What the line tells; none for what cannot be read.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Readout {
    /// The screen size the frame resets write.
    screen: Option<[i32; 2]>,
    /// The view class as stored.
    class: Option<f32>,
    /// The view class as its getter gives it to the cameras.
    live_class: Option<f32>,
    /// The interface targets' width over their height.
    interface_aspect: Option<f32>,
    /// The class picked from the interface targets' size.
    interface_class: Option<f32>,
    /// The output size of the device settings.
    output: Option<[i32; 2]>,
    /// The interface targets' size.
    targets: Option<[i32; 2]>,
    /// Whether the pillarbox is on.
    pillarbox: Option<u8>,
    /// The two bars of the pillarbox's record: the first, which a
    /// cutscene's letterbox sets, and the pillarbox's share at each side.
    bars: Option<[f32; 2]>,
    /// The vertical field of view in degrees and the aspect of the record
    /// each of the two view globals names.
    views: [Option<[f32; 2]>; 2],
    /// Where the last present's planes are shown, the scene's first.
    planes: [Placement; 2],
}

impl Readout {
    /// Whether `other` tells the same shape: everything alike but the
    /// views' fields of view.
    fn same_shape(&self, other: &Self) -> bool {
        let aspects = |readout: &Self| readout.views.map(|view| view.map(|[_, aspect]| aspect));
        self.screen == other.screen
            && self.class == other.class
            && self.live_class == other.live_class
            && self.interface_aspect == other.interface_aspect
            && self.interface_class == other.interface_class
            && self.output == other.output
            && self.targets == other.targets
            && self.pillarbox == other.pillarbox
            && self.bars == other.bars
            && aspects(self) == aspects(other)
            && self.planes == other.planes
    }
}

/// Tells the game's shape, its image at `base`, for the build hashing to
/// `build` once it presents, when the build is known.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let Some(hooks) = build.and_then(ravana_title::hooks::hooks) else {
        return;
    };
    let globals = hooks.shape_globals;
    let getter = unsafe { std::mem::transmute::<usize, Getter>(base + globals.getter) };
    if AT.set((globals, hooks.view_records, base, getter)).is_ok() {
        ravana_graphics::output::meter::add_speaker(speak);
    }
}

/// Gives the panels the view's shape and the screen each meter second, and
/// tells the shape when it differs from the one last told.
fn speak(_frames: u64, _long: bool) {
    let Some((globals, records, base, getter)) = AT.get() else {
        return;
    };
    let now = read_at(
        globals,
        records,
        *base,
        (present::placements(), Some(*getter)),
    );
    if let (Some(view), Some([width, height])) = (now.live_class.or(now.class), now.screen) {
        ravana_graphics::output::shapes::set_view(
            view,
            (width.cast_unsigned(), height.cast_unsigned()),
        );
    }
    {
        let mut told = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
        if told.is_some_and(|last| last.same_shape(&now)) {
            return;
        }
        *told = Some(now);
    }
    let [view, other_view] = now.views.map(view_words);
    let [scene_plane, interface_plane] = now.planes.map(|plane| plane_words(&plane));
    tracing::info!(
        target: "display",
        screen = %now.screen.map_or_else(none, |[width, height]| format!("{width}x{height}")),
        class = %number(now.class),
        live_class = %number(now.live_class),
        interface_aspect = %number(now.interface_aspect),
        interface_class = %number(now.interface_class),
        output = %now.output.map_or_else(none, |[width, height]| format!("{width}x{height}")),
        targets = %now.targets.map_or_else(none, |[width, height]| format!("{width}x{height}")),
        pillarbox = %now.pillarbox.map_or_else(none, |on| on.to_string()),
        bars = %now.bars.map_or_else(none, |[first, side]| format!("{first:.4} {side:.4}")),
        %view,
        %other_view,
        %scene_plane,
        %interface_plane,
        "the shape the game draws for"
    );
}

/// The four-byte word at `at`, none where it cannot be read.
fn word(at: usize) -> Option<u32> {
    let mut bytes = [0_u8; 4];
    ravana_sys::safe::read(at, &mut bytes).then_some(u32::from_le_bytes(bytes))
}

/// The float at `at`, none where it cannot be read.
fn float(at: usize) -> Option<f32> {
    word(at).map(f32::from_bits)
}

/// The byte at `at`, none where it cannot be read.
fn byte(at: usize) -> Option<u8> {
    let mut bytes = [0_u8; 1];
    ravana_sys::safe::read(at, &mut bytes).then_some(u8::from_le_bytes(bytes))
}

/// The readout of the image at `base` through `globals` and `records`, the
/// last present's planes shown at `planes` and the class's getter `getter`
/// called where it is given.
fn read_at(
    globals: &ShapeGlobals,
    records: &ViewRecords,
    base: usize,
    (planes, getter): ([Placement; 2], Option<Getter>),
) -> Readout {
    let side = |at: usize| word(at).map(u32::cast_signed);
    let pair = |at: usize| {
        side(base + at)
            .zip(side(base + at + 4))
            .map(|(width, height)| [width, height])
    };
    let screen = side(base + globals.screen).zip(side(base + globals.screen + 4));
    let view = |global: usize| {
        let number = word(base + global)?.cast_signed();
        let record = records.record(base, number)?;
        Some([float(record + PLANES + 8)?, float(record + PLANES + 12)?])
    };
    Readout {
        screen: screen.map(|(width, height)| [width, height]),
        class: float(base + globals.class),
        live_class: getter.map(|getter| unsafe { getter() }),
        interface_aspect: float(base + globals.interface_aspect),
        interface_class: float(base + globals.interface_class),
        output: pair(globals.output),
        targets: pair(globals.targets),
        pillarbox: byte(base + globals.pillarbox),
        bars: float(base + globals.bars)
            .zip(float(base + globals.bars + 4))
            .map(|(first, side)| [first, side]),
        views: records.index.map(view),
        planes,
    }
}

/// The word for what cannot be read.
fn none() -> String {
    String::from("none")
}

/// `value` to four places, or the word for none.
fn number(value: Option<f32>) -> String {
    value.map_or_else(none, |value| format!("{value:.4}"))
}

/// A view's field of view in degrees and its aspect, or the word for none.
fn view_words(view: Option<[f32; 2]>) -> String {
    view.map_or_else(none, |[fov, aspect]| {
        format!("fov {fov:.2} aspect {aspect:.4}")
    })
}

/// Where a plane is shown: its source rectangle in pixels and its place
/// in fractions of the screen, each left, top, right and bottom, or the
/// word for none given.
fn plane_words(plane: &Placement) -> String {
    let mut words = String::from("source ");
    match plane.source {
        Some([left, top, right, bottom]) => {
            let _ = write!(words, "{left},{top},{right},{bottom}");
        }
        None => words.push_str("none"),
    }
    words.push_str(" place ");
    match plane.place {
        Some([left, top, right, bottom]) => {
            let _ = write!(words, "{left:.4},{top:.4},{right:.4},{bottom:.4}");
        }
        None => words.push_str("none"),
    }
    words
}

#[cfg(test)]
mod tests {
    use ravana_graphics::queue::present::Placement;
    use ravana_title::hooks::{ShapeGlobals, ViewRecords};

    use super::{PLANES, Readout, plane_words, read_at, view_words};

    /// Globals laid out in a small image of the test's own.
    const GLOBALS: ShapeGlobals = ShapeGlobals {
        screen: 0x40,
        class: 0x48,
        getter: 0,
        interface_aspect: 0x4C,
        interface_class: 0x50,
        output: 0x58,
        targets: 0x60,
        pillarbox: 0x68,
        bars: 0x6C,
    };

    /// A getter of the class that gives 2.5.
    extern "system" fn live() -> f32 {
        2.5
    }

    /// Two records from 0x100, the numbers naming them at 0x10 and 0x14.
    const RECORDS: ViewRecords = ViewRecords {
        table: 0x100,
        record_bytes: 0x730,
        records: 2,
        index: [0x10, 0x14],
        thread_flags: 8,
        thread_mask: 0x26,
        thread_index: 0x20,
    };

    /// Writes `value` at `at` in `image`.
    fn put(image: &mut [u8], at: usize, value: u32) {
        image[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// A game drawing a 3440x1440 screen with the stock 16/9 class, its
    /// interface targets at their own 43/18, the second global naming the
    /// record with a narrower field of view.
    fn laid_out() -> Vec<u8> {
        let mut image = vec![0_u8; 0x1000];
        put(&mut image, GLOBALS.screen, 3440);
        put(&mut image, GLOBALS.screen + 4, 1440);
        put(&mut image, GLOBALS.class, (16.0_f32 / 9.0).to_bits());
        put(
            &mut image,
            GLOBALS.interface_aspect,
            (43.0_f32 / 18.0).to_bits(),
        );
        put(
            &mut image,
            GLOBALS.interface_class,
            (16.0_f32 / 9.0).to_bits(),
        );
        put(&mut image, GLOBALS.output, 3440);
        put(&mut image, GLOBALS.output + 4, 1440);
        put(&mut image, GLOBALS.targets, 3440);
        put(&mut image, GLOBALS.targets + 4, 1440);
        image[GLOBALS.pillarbox] = 1;
        put(&mut image, GLOBALS.bars + 4, 0.125_f32.to_bits());
        put(&mut image, RECORDS.index[0], 0);
        put(&mut image, RECORDS.index[1], 1);
        for (number, fov) in [(0, 50.0_f32), (1, 40.0)] {
            let planes = RECORDS.table + number * RECORDS.record_bytes + PLANES;
            for (at, value) in [0.15_f32, 10_000.0, fov, 43.0 / 18.0].iter().enumerate() {
                put(&mut image, planes + 4 * at, value.to_bits());
            }
        }
        image
    }

    /// The globals, both views and the planes given read as laid out; a
    /// view global naming no record reads as none, and an image that
    /// cannot be read reads as none throughout.
    #[test]
    fn reads_the_shape_the_game_draws_for() {
        let mut image = laid_out();
        let planes = [
            Placement {
                source: Some([0, 0, 3440, 1440]),
                place: Some([0.0, 0.0, 1.0, 1.0]),
            },
            Placement::NONE,
        ];
        let read = read_at(
            &GLOBALS,
            &RECORDS,
            image.as_ptr().addr(),
            (planes, Some(live)),
        );
        assert_eq!(read.screen, Some([3440, 1440]));
        assert_eq!(read.class, Some(16.0 / 9.0));
        assert_eq!(read.live_class, Some(2.5));
        assert_eq!(read.output, Some([3440, 1440]));
        assert_eq!(read.targets, Some([3440, 1440]));
        assert_eq!(read.pillarbox, Some(1));
        assert_eq!(read.bars, Some([0.0, 0.125]));
        assert_eq!(read.interface_aspect, Some(43.0 / 18.0));
        assert_eq!(read.interface_class, Some(16.0 / 9.0));
        assert_eq!(
            read.views,
            [Some([50.0, 43.0 / 18.0]), Some([40.0, 43.0 / 18.0])]
        );
        assert_eq!(read.planes, planes);
        put(&mut image, RECORDS.index[1], 7);
        let past = read_at(&GLOBALS, &RECORDS, image.as_ptr().addr(), (planes, None));
        assert_eq!(past.views[1], None);
        let lost = read_at(&GLOBALS, &RECORDS, 0x10, ([Placement::NONE; 2], None));
        assert_eq!(
            lost,
            Readout {
                screen: None,
                class: None,
                live_class: None,
                interface_aspect: None,
                interface_class: None,
                output: None,
                targets: None,
                pillarbox: None,
                bars: None,
                views: [None; 2],
                planes: [Placement::NONE; 2],
            }
        );
    }

    /// A shape is told again when any global, a view's aspect or a plane's
    /// placement changes, not for a field of view alone.
    #[test]
    fn tells_only_a_changed_shape() {
        let image = laid_out();
        let read = read_at(
            &GLOBALS,
            &RECORDS,
            image.as_ptr().addr(),
            ([Placement::NONE; 2], None),
        );
        let zoomed = Readout {
            views: [Some([30.0, 43.0 / 18.0]), read.views[1]],
            ..read
        };
        assert!(read.same_shape(&zoomed));
        let squeezed = Readout {
            views: [Some([50.0, 16.0 / 9.0]), read.views[1]],
            ..read
        };
        assert!(!read.same_shape(&squeezed));
        let wider = Readout {
            class: Some(43.0 / 18.0),
            ..read
        };
        assert!(!read.same_shape(&wider));
        let placed = Readout {
            planes: [
                Placement {
                    source: None,
                    place: Some([0.125, 0.0, 0.875, 1.0]),
                },
                Placement::NONE,
            ],
            ..read
        };
        assert!(!read.same_shape(&placed));
    }

    /// A plane's words give its source rectangle and place as given, or
    /// none; a view's give its field of view and aspect.
    #[test]
    fn words_the_planes_and_views() {
        let given = Placement {
            source: Some([0, 0, 3840, 2160]),
            place: Some([0.125, 0.0, 0.875, 1.0]),
        };
        assert_eq!(
            plane_words(&given),
            "source 0,0,3840,2160 place 0.1250,0.0000,0.8750,1.0000"
        );
        assert_eq!(plane_words(&Placement::NONE), "source none place none");
        assert_eq!(
            view_words(Some([50.0, 16.0 / 9.0])),
            "fov 50.00 aspect 1.7778"
        );
        assert_eq!(view_words(None), "none");
    }
}
