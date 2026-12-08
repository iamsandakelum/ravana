//! The output's changes: the sizes taken, the bytes written at each place,
//! and the stock they are checked against.

use std::path::PathBuf;

use super::{
    CAVE, CAVE_BYTES, CLASS_BODY, CLASS_GETTER, CONSOLE_STAGE, INT3, LISTED, MODE_SLOT, Patch,
    Request, SCENE_SCALE, SCREEN_HEIGHT, SCREEN_WIDTH, SETTINGS_COPY, SIXTEEN_NINE,
    SIXTEEN_NINE_TEST, Scene, Stock, UI_POOL, buffers, pair, patches, pool, pool_with, scene_scale,
    shape, stage, takes, tiled,
};
use crate::identity::KNOWN_BUILDS;

/// The request for an output of `size` with two buffers, a whole scene and
/// the view following the stage's shape.
const fn request(size: (u32, u32)) -> Request {
    Request {
        size,
        buffers: 2,
        scene: Scene::Whole,
        view_shape: true,
        hud_shape: true,
    }
}

/// The change at `rva` among `all`.
fn at(all: &[Patch], rva: u32) -> &Patch {
    all.iter().find(|patch| patch.rva == rva).unwrap()
}

/// Where the 32-bit distance at `offset` in `bytes`, placed at `place`,
/// lands: from the end of the distance, which ends its instruction.
fn lands(place: u32, bytes: &[u8], offset: usize) -> u32 {
    let distance = i32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
    (place + u32::try_from(offset + 4).unwrap()).wrapping_add_signed(distance)
}

/// Every size the game takes, on whole multiples of 8.
fn accepted() -> impl Iterator<Item = (u32, u32)> {
    (720..=2160)
        .step_by(8)
        .flat_map(|height| (960..=7680).step_by(8).map(move |width| (width, height)))
        .filter(|size| takes(*size))
}

/// The bytes of `image`, a PE file, at `rva` over `length`, found
/// through its section table.
fn file_bytes(image: &[u8], rva: u32, length: usize) -> &[u8] {
    let word = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap());
    let half = |at: usize| usize::from(u16::from_le_bytes(image[at..at + 2].try_into().unwrap()));
    let header = usize::try_from(word(0x3C)).unwrap();
    let table = header + 24 + half(header + 20);
    (0..half(header + 6))
        .map(|index| table + 40 * index)
        .find_map(|row| {
            let (address, raw, pointer) = (word(row + 12), word(row + 16), word(row + 20));
            (address..address + raw).contains(&rva).then(|| {
                let start = usize::try_from(pointer + rva - address).unwrap();
                &image[start..start + length]
            })
        })
        .unwrap()
}

/// 2560x1440 and 1920x1080, the sizes Ravana made before, keep exactly
/// their four changes in either scene with the view following the stage:
/// the store in the padding with the console's stage and the output,
/// byte for byte at 1440p, the copy's jump to it, a pool of two console
/// stages and two outputs (94 MiB, and the Series S's 82 MiB at 1080p)
/// and a scene scale of one. The game's own 3840x2160 gets none.
#[test]
fn listed_sizes_keep_todays_bytes() {
    let cave_1440p: [u8; CAVE_BYTES] = [
        0xC5, 0xFC, 0x11, 0x86, 0x38, 0x06, 0x00, 0x00, 0xC6, 0x86, 0x38, 0x06, 0x00, 0x00, 0x01,
        0x48, 0xB8, 0x00, 0x0F, 0x00, 0x00, 0x70, 0x08, 0x00, 0x00, 0x48, 0x89, 0x86, 0x3C, 0x06,
        0x00, 0x00, 0x48, 0xB8, 0x00, 0x0A, 0x00, 0x00, 0xA0, 0x05, 0x00, 0x00, 0x48, 0x89, 0x86,
        0x54, 0x06, 0x00, 0x00, 0xC5, 0xF8, 0x77, 0xE9, 0xE5, 0x18, 0x77, 0xFC, 0xCC, 0xCC,
    ];
    let jump = [
        0xE9, 0xE8, 0xE6, 0x88, 0x03, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90,
    ];
    for (size, pool_bytes) in [
        ((2560, 1440), [0xB9, 0x00, 0x00, 0xE0, 0x05]),
        ((1920, 1080), [0xB9, 0x00, 0x00, 0x20, 0x05]),
    ] {
        for scene in [Scene::Whole, Scene::Capped] {
            let all = patches(&Request {
                scene,
                ..request(size)
            })
            .unwrap();
            let places: Vec<u32> = all.iter().map(|patch| patch.rva).collect();
            assert_eq!(places, [CAVE, SETTINGS_COPY, UI_POOL, SCENE_SCALE]);
            assert_eq!(at(&all, SETTINGS_COPY).bytes, jump);
            let cave = &at(&all, CAVE).bytes;
            assert_eq!(cave.len(), CAVE_BYTES);
            assert_eq!(lands(CAVE, cave, 53), SETTINGS_COPY + 11);
            assert_eq!(cave[17..25], pair((3840, 2160)));
            assert_eq!(cave[34..42], pair(size));
            assert_eq!(at(&all, UI_POOL).bytes, pool_bytes);
            assert_eq!(at(&all, SCENE_SCALE).bytes, 1.0_f32.to_le_bytes());
        }
    }
    let all = patches(&request((2560, 1440))).unwrap();
    assert_eq!(at(&all, CAVE).bytes, cave_1440p);
    assert_eq!(patches(&request((3840, 2160))), Some(Vec::new()));
}

/// A size the table of display modes does not list takes the place of its
/// 1664x936 at 60 over 1, which is checked there first: 3440x1440 gives its
/// own width and height at the same refresh. A listed size leaves the
/// table alone.
#[test]
fn wide_outputs_write_the_mode_record() {
    let all = patches(&request((3440, 1440))).unwrap();
    let record = at(&all, MODE_SLOT);
    assert_eq!(
        record.bytes,
        [
            0x70, 0x0D, 0, 0, 0xA0, 0x05, 0, 0, 0x3C, 0, 0, 0, 1, 0, 0, 0
        ]
    );
    assert_eq!(
        record.stock,
        Stock::Bytes(vec![
            0x80, 0x06, 0, 0, 0xA8, 0x03, 0, 0, 0x3C, 0, 0, 0, 1, 0, 0, 0
        ])
    );
    for size in LISTED {
        let all = patches(&request(size)).unwrap();
        assert!(all.iter().all(|patch| patch.rva != MODE_SLOT), "{size:?}");
    }
}

/// 16:9 sizes the table does not list, 3200x1800 and 2048x1152, get the
/// table's entry and the console's stage but keep the console's view
/// class. 1600x900 is refused for its 900 lines; the 1600x896 a 1600x900
/// display is given is a little wider than 16:9 and follows its shape.
#[test]
fn unlisted_sixteen_by_nine_sizes_get_the_entry() {
    for size in [(3200, 1800), (2048, 1152)] {
        let all = patches(&request(size)).unwrap();
        let places: Vec<u32> = all.iter().map(|patch| patch.rva).collect();
        assert_eq!(
            places,
            [CAVE, SETTINGS_COPY, UI_POOL, SCENE_SCALE, MODE_SLOT]
        );
        assert_eq!(stage(size), (3840, 2160));
    }
    assert_eq!(patches(&request((1600, 900))), None);
    let all = patches(&request((1600, 896))).unwrap();
    assert!(all.iter().any(|patch| patch.rva == MODE_SLOT));
    assert!(all.iter().any(|patch| patch.rva == CLASS_BODY));
    assert_eq!(stage((1600, 896)), (3864, 2160));
}

/// The stage keeps the console's 3840x2160 whole and takes the output's
/// shape: wider outputs keep its 2160 lines, taller ones its 3840 columns,
/// the new side rounded up to a multiple of 8.
#[test]
fn the_stage_keeps_the_console_stage_whole() {
    for (size, expected) in [
        ((3440, 1440), (5160, 2160)),
        ((2560, 1080), (5120, 2160)),
        ((3840, 1600), (5184, 2160)),
        ((5120, 1440), (7680, 2160)),
        ((3840, 1080), (7680, 2160)),
        ((2560, 1600), (3840, 2400)),
        ((1920, 1200), (3840, 2400)),
        ((1280, 960), (3840, 2880)),
        ((2560, 1440), (3840, 2160)),
    ] {
        assert_eq!(stage(size), expected, "{size:?}");
    }
    for size in accepted() {
        let (width, height) = stage(size);
        assert!(width >= 3840 && height >= 2160, "{size:?}");
        assert!(width % 8 == 0 && height % 8 == 0, "{size:?}");
        let across = u64::from(width) * u64::from(size.1);
        let down = u64::from(height) * u64::from(size.0);
        assert!(
            across.abs_diff(down) < 8 * u64::from(size.0.max(size.1)),
            "{size:?}"
        );
    }
}

/// The pool holds every UI target and stage surface whole and leaves less
/// than 2 MiB over: the values at two buffers for the shapes Ravana
/// offers, and at three with triple buffering, for every size taken.
#[test]
fn pools_hold_the_stages_and_the_targets() {
    for (size, expected) in [
        ((3440, 1440), 0x0800_0000),
        ((2560, 1080), 0x06C0_0000),
        ((5120, 1440), 0x0BC0_0000),
        ((3840, 1080), 0x0A20_0000),
        ((3840, 1600), 0x0880_0000),
        ((2560, 1600), 0x0680_0000),
        ((2560, 1440), 0x05E0_0000),
        ((1920, 1080), 0x0520_0000),
    ] {
        assert_eq!(pool(size, 2), Some(expected), "{size:?}");
    }
    assert_eq!(pool((2560, 1440), 3), Some(0x08E0_0000));
    for size in accepted() {
        for count in [2, 3] {
            let held = u64::from(count) * (tiled(stage(size)) + tiled(size));
            let made = u64::from(pool(size, count).unwrap());
            assert!(made >= held && made - held <= 0x1F_FFFF, "{size:?}");
        }
    }
}

/// The saved video settings' triple buffering gives three buffers;
/// anything else, the setting off, missing, outside the video settings or
/// no file at all, gives two.
#[test]
fn buffers_follow_the_saved_triple_buffering() {
    let saved = |value: &str| {
        format!(
            "<settings>\n  <video>\n    <uiOverlay value=\"true\" />\n    <tripleBuffered value=\"{value}\" />\n  </video>\n</settings>\n"
        )
    };
    assert_eq!(buffers(Some(&saved("true"))), 3);
    assert_eq!(buffers(Some(&saved("false"))), 2);
    assert_eq!(buffers(Some("<settings><video></video></settings>")), 2);
    assert_eq!(
        buffers(Some(
            "<other><tripleBuffered value=\"true\" /></other><video></video>"
        )),
        2
    );
    assert_eq!(buffers(None), 2);
    let all = patches(&Request {
        buffers: 3,
        ..request((2560, 1440))
    })
    .unwrap();
    assert_eq!(at(&all, UI_POOL).bytes, [0xB9, 0x00, 0x00, 0xE0, 0x08]);
}

/// A capped scene keeps 2560x1440's pixels on a larger output and the
/// output's own size on a smaller one; a whole scene is always one.
#[test]
fn the_capped_scene_keeps_the_console_pixel_count() {
    for (size, expected) in [
        ((3440, 1440), 0.8627),
        ((5120, 1440), std::f32::consts::FRAC_1_SQRT_2),
        ((2560, 1600), 0.9487),
        ((2560, 1440), 1.0),
        ((1920, 1080), 1.0),
    ] {
        let scale = scene_scale(size, Scene::Capped);
        assert!((scale - expected).abs() < 1e-4, "{size:?}");
    }
    assert_eq!(
        scene_scale((5120, 1440), Scene::Whole).to_le_bytes(),
        1.0_f32.to_le_bytes()
    );
    let all = patches(&Request {
        scene: Scene::Capped,
        ..request((3440, 1440))
    })
    .unwrap();
    assert_eq!(
        at(&all, SCENE_SCALE).bytes,
        scene_scale((3440, 1440), Scene::Capped).to_le_bytes()
    );
}

/// At a shape other than 16:9 the getter jumps to the body; the body
/// reads the screen's height, keeps 16/9 when it is 0, else divides the
/// width by it; the shape test compares `xmm0` with 16/9 and sets `al` at
/// or above it. Each is as long as its place and checked by the known
/// build's hash. With the view's shape off, none of them is written.
#[test]
fn the_view_class_follows_the_stage() {
    let all = patches(&request((3440, 1440))).unwrap();
    let getter = at(&all, CLASS_GETTER);
    assert_eq!(getter.bytes.len(), 16);
    assert_eq!(getter.bytes[0], 0xE9);
    assert_eq!(lands(CLASS_GETTER, &getter.bytes, 1), CLASS_BODY);
    assert!(getter.bytes[5..].iter().all(|&byte| byte == INT3));
    let body = &at(&all, CLASS_BODY).bytes;
    assert_eq!(body.len(), 48);
    assert_eq!(lands(CLASS_BODY, body, 2), SCREEN_HEIGHT);
    assert_eq!(body[6..10], [0x85, 0xC0, 0x74, 17]);
    assert_eq!(lands(CLASS_BODY, body, 18), SCREEN_WIDTH);
    assert_eq!(body[26], 0xC3);
    assert_eq!(lands(CLASS_BODY, body, 31), SIXTEEN_NINE);
    assert_eq!(body[35], 0xC3);
    assert!(body[36..].iter().all(|&byte| byte == INT3));
    let test = &at(&all, SIXTEEN_NINE_TEST).bytes;
    assert_eq!(test.len(), 41);
    assert_eq!(lands(SIXTEEN_NINE_TEST, test, 4), SIXTEEN_NINE);
    assert_eq!(test[8..12], [0x0F, 0x93, 0xC0, 0xC3]);
    assert!(test[12..].iter().all(|&byte| byte == INT3));
    for rva in [CLASS_GETTER, CLASS_BODY, SIXTEEN_NINE_TEST] {
        let Stock::Hash(hash) = at(&all, rva).stock else {
            panic!("code is checked by its hash");
        };
        assert_eq!(hash.len(), 64);
    }
    let off = patches(&Request {
        view_shape: false,
        ..request((3440, 1440))
    })
    .unwrap();
    assert!(
        off.iter()
            .all(|patch| ![CLASS_GETTER, CLASS_BODY, SIXTEEN_NINE_TEST].contains(&patch.rva))
    );
}

/// Every change of every size taken keeps its place's length: stock bytes
/// as many as are written, and code checked by its hash.
#[test]
fn every_change_keeps_its_length() {
    for size in accepted() {
        for patch in patches(&request(size)).unwrap() {
            if let Stock::Bytes(stock) = &patch.stock {
                assert_eq!(stock.len(), patch.bytes.len(), "{size:?} {}", patch.what);
            }
        }
    }
}

/// Sizes past 3840x2160's pixels or 2160 lines, sides off whole multiples
/// of 8, fewer than 720 lines, and shapes narrower than 4:3 or wider than
/// 32:9 are refused.
#[test]
fn refuses_sizes_past_4k_pixels_and_odd_sides() {
    for size in [
        (5120, 2160),
        (3848, 2160),
        (3840, 2168),
        (1600, 900),
        (3444, 1440),
        (1280, 1024),
        (7680, 1080),
        (1080, 1920),
        (1280, 712),
        (0, 0),
    ] {
        assert_eq!(patches(&request(size)), None, "{size:?}");
    }
    assert!(takes((960, 720)));
    assert!(takes((5120, 1440)));
}

/// With the game's folder in `RAVANA_GAME_DIR`, every place the changes of
/// a wide, a taller and a listed output check holds its stock in the
/// game's executable.
#[test]
fn every_place_holds_its_stock_in_the_game() {
    let Some(folder) = std::env::var_os("RAVANA_GAME_DIR").map(PathBuf::from) else {
        return;
    };
    let manifest = crate::dump::check(&folder).unwrap();
    let image = std::fs::read(folder.join(&manifest.executable)).unwrap();
    for size in [(3440, 1440), (2560, 1600), (2560, 1440)] {
        for patch in patches(&request(size)).unwrap() {
            let found = file_bytes(&image, patch.rva, patch.bytes.len());
            assert!(patch.stock.held_by(found), "{size:?} {}", patch.what);
        }
    }
}

/// The known build's readout reads the screen and the view class's getter
/// where the changes for the view class read and write them, and a build
/// Ravana does not know has none.
#[test]
fn the_readout_reads_where_the_changes_go() {
    let known = shape(KNOWN_BUILDS[0].blake3).unwrap();
    assert_eq!(known.screen, usize::try_from(SCREEN_WIDTH).unwrap());
    assert_eq!(known.screen + 4, usize::try_from(SCREEN_HEIGHT).unwrap());
    assert_eq!(known.class, usize::try_from(CLASS_GETTER).unwrap());
    assert!(shape("00").is_none());
}

/// The console's stage keeps the HUD at 16:9 while the view widens: asked
/// for it at 3440x1440, the settings keep the 3840 by 2160 stage, the UI
/// pool holds that stage's surfaces beside the output's targets, the class
/// getter gives the output's width over its height from its own padding,
/// the class body is left as the game has it, and the 16:9 test still
/// takes the wide class; at 16:9 the two stages are one.
#[test]
fn the_console_stage_keeps_the_hud_at_16_9() {
    let console = Request {
        hud_shape: false,
        ..request((3440, 1440))
    };
    assert_eq!(console.stage(), CONSOLE_STAGE);
    assert_eq!(request((3440, 1440)).stage(), (5160, 2160));
    let all = patches(&console).unwrap();
    let places: Vec<&str> = all.iter().map(|patch| patch.what).collect();
    assert_eq!(
        places,
        [
            "settings",
            "settings copy",
            "UI pool",
            "scene scale",
            "display modes",
            "view class getter",
            "16:9 test"
        ]
    );
    assert_eq!(&at(&all, CAVE).bytes[17..25], &pair(CONSOLE_STAGE));
    assert_eq!(pool_with(CONSOLE_STAGE, (3440, 1440), 2), Some(0x06A0_0000));
    assert_eq!(at(&all, UI_POOL).bytes, [0xB9, 0x00, 0x00, 0xA0, 0x06]);
    let getter = &at(&all, CLASS_GETTER).bytes;
    assert_eq!(getter.len(), 16);
    assert_eq!(
        getter[..12],
        [
            0xC5, 0xFA, 0x10, 0x05, 0x04, 0x00, 0x00, 0x00, 0xC3, 0xCC, 0xCC, 0xCC
        ]
    );
    assert_eq!(lands(CLASS_GETTER, getter, 4), CLASS_GETTER + 12);
    assert_eq!(getter[12..], (3440.0_f32 / 1440.0).to_le_bytes());
    assert!(all.iter().all(|patch| patch.rva != CLASS_BODY));
    let same = |size| {
        let hud = patches(&request(size)).unwrap();
        let kept = patches(&Request {
            hud_shape: false,
            ..request(size)
        })
        .unwrap();
        hud == kept
    };
    assert!(same((2560, 1440)));
    assert!(same((3200, 1800)));
}
