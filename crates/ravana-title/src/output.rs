//! The game's output size on a Series X. The known build draws its scene at
//! 2560 by 1440 and has its own temporal pass scale that to a 3840 by 2160
//! output. Like a Series X plugged into another display, it makes an output
//! of another size and shape from changes made before it runs:
//!
//! - its settings copy, which every store of its settings goes through,
//!   ends in a jump to padding between two functions, where the copy's last
//!   store is made and then three video settings: the legacy UI flag, the
//!   legacy UI size (the stage its menus and HUD are laid out on: 3840 by
//!   2160, widened or heightened to the output's shape) and the output size;
//! - its table of display modes lists five sizes, and the device settings
//!   it makes at boot take the listed size nearest the one asked for, so
//!   for any other size the table's 1664 by 936, which nothing else asks
//!   for, becomes the output's;
//! - its UI memory pool holds its stage surfaces and its UI targets, one of
//!   each per buffer, as the game stops when the pool overflows and when
//!   more than 2 MiB of it is left over;
//! - its temporal pass's scene scale goes from two thirds to one, or, with
//!   its own upscaler on an output larger than the console's scene, to the
//!   share of each side that keeps the console's scene pixel count;
//! - at shapes other than 16:9, its view class becomes the stage's own
//!   width over height, read at every call, and its sixteen-by-nine test
//!   takes any class at least that wide, so the cameras keep their height
//!   of view and widen it, and their frustums cover the whole picture;
//! - or, asked to keep the console's stage, its menus and HUD keep their
//!   3840 by 2160 layout, which Ravana draws centred in the output at 16:9,
//!   while the class's getter gives the output's width over its height to
//!   the cameras alone: every place that reads it works in the view.
//!
//! Each place is checked to hold what the known build has there before
//! anything is written: data by its bytes, code by its BLAKE3 hash, so none
//! of the game's code is kept here. The game's own 3840 by 2160 needs
//! nothing.
//!
//! The places where the known build keeps what it makes of its screen's
//! shape are listed as well, for a readout of them while it runs.

use std::cmp::Ordering;
use std::ops::RangeInclusive;

/// What a place must hold before anything is written there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stock {
    /// These bytes.
    Bytes(Vec<u8>),
    /// Bytes whose BLAKE3 hash, lowercase hexadecimal, is this.
    Hash(&'static str),
}

impl Stock {
    /// Whether `found` holds what this asks.
    #[must_use]
    pub fn held_by(&self, found: &[u8]) -> bool {
        match self {
            Self::Bytes(bytes) => found == bytes.as_slice(),
            Self::Hash(hash) => blake3::hash(found).to_hex().as_str() == *hash,
        }
    }
}

/// What the known build has at a place, and what it gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    /// What the place is, for the log.
    pub what: &'static str,
    /// Where, relative to the image's base.
    pub rva: u32,
    /// What the known build has there, over as many bytes as `bytes`.
    pub stock: Stock,
    /// The bytes it gets.
    pub bytes: Vec<u8>,
}

/// The scene the game's temporal pass draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scene {
    /// At the output's own size: what another upscaler checks for before
    /// it writes its own share, and the game's own upscaler's when its cap
    /// is off.
    Whole,
    /// With the game's own upscaler, at the share of each side that keeps
    /// the console's scene pixel count, never above the output's size.
    Capped,
}

/// What Ravana asks of the known build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    /// The output's size, width by height.
    pub size: (u32, u32),
    /// The game's buffers of UI targets and of stage surfaces: two, or
    /// three with triple buffering.
    pub buffers: u32,
    /// The scene its temporal pass draws.
    pub scene: Scene,
    /// Whether the view class follows the stage's shape where that is not
    /// 16:9.
    pub view_shape: bool,
    /// Whether the menus and HUD are laid out on a stage of the output's
    /// shape; else on the console's 3840 by 2160, drawn centred at 16:9.
    pub hud_shape: bool,
}

impl Request {
    /// The stage the menus and HUD are laid out on: of the output's shape,
    /// or the console's own.
    #[must_use]
    pub fn stage(&self) -> (u32, u32) {
        if self.hud_shape {
            stage(self.size)
        } else {
            CONSOLE_STAGE
        }
    }
}

/// The sizes the game's table of display modes lists, in its order.
pub const LISTED: [(u32, u32); 5] = [
    (1280, 720),
    (1664, 936),
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
];

/// The console's stage, and the game's own output: 3840 by 2160.
const CONSOLE_STAGE: (u32, u32) = (3840, 2160);

/// The lines an output may have.
const LINES: RangeInclusive<u32> = 720..=2160;

/// The most pixels an output may have: 3840 by 2160's.
const MOST_PIXELS: u64 = 3840 * 2160;

/// The console's scene pixel count, 2560 by 1440.
const CONSOLE_SCENE: f64 = 3_686_400.0;

/// `mov ecx, imm32`, the first byte of the UI pool's size.
const MOV_ECX: u8 = 0xB9;

/// The UI pool's size in the UI setup: `mov ecx, 0x4000000`, the Series X
/// pool.
const UI_POOL: u32 = 0x0247_AD4A;

/// The Series X UI pool's size.
const SERIES_X_POOL: u32 = 0x0400_0000;

/// The temporal pass's scene scale, an immediate of an instruction.
const SCENE_SCALE: u32 = 0x028F_1E7E;

/// The temporal pass's own scene scale: two thirds.
const STOCK_SCENE_SCALE: f32 = 2.0 / 3.0;

/// The settings copy's last store and the `vzeroupper` after it.
const SETTINGS_COPY: u32 = 0x01D7_0B98;

/// Padding of `int3` between two functions, one byte in, where the new
/// store goes.
const CAVE: u32 = 0x055F_F285;

/// Bytes of padding the new store may take.
const CAVE_BYTES: usize = 59;

/// The padding's byte, `int3`.
const INT3: u8 = 0xCC;

/// `vmovups [rsi+0x638], ymm0`: the settings copy's last store, of the
/// video settings from the legacy UI flag on.
const STORE_VIDEO: [u8; 8] = [0xC5, 0xFC, 0x11, 0x86, 0x38, 0x06, 0x00, 0x00];

/// `vzeroupper`.
const VZEROUPPER: [u8; 3] = [0xC5, 0xF8, 0x77];

/// `mov byte [rsi+0x638], 1`: the legacy UI flag set.
const SET_LEGACY_FLAG: [u8; 7] = [0xC6, 0x86, 0x38, 0x06, 0x00, 0x00, 0x01];

/// `mov rax, imm64`, before the immediate.
const MOV_RAX: [u8; 2] = [0x48, 0xB8];

/// `mov [rsi+0x63c], rax`: the legacy UI size.
const STORE_LEGACY_SIZE: [u8; 7] = [0x48, 0x89, 0x86, 0x3C, 0x06, 0x00, 0x00];

/// `mov [rsi+0x654], rax`: the output size.
const STORE_OUTPUT_SIZE: [u8; 7] = [0x48, 0x89, 0x86, 0x54, 0x06, 0x00, 0x00];

/// `jmp rel32`.
const JMP: u8 = 0xE9;

/// `nop`.
const NOP: u8 = 0x90;

/// The table of display modes' entry that becomes the output's size:
/// width, height, and the refresh 60 over 1, four `u32`s.
const MODE_SLOT: u32 = 0x0615_C0D0;

/// The size that entry lists in the known build.
const SLOT_SIZE: (u32, u32) = (1664, 936);

/// The refresh every entry of the table lists, numerator and denominator.
const MODE_REFRESH: [u32; 2] = [60, 1];

/// The view class's getter, which every user of the class calls: nine
/// bytes of code and seven of padding.
const CLASS_GETTER: u32 = 0x0073_C0D0;

/// The getter's bytes with its padding.
const CLASS_GETTER_BYTES: usize = 16;

/// Where in the getter's bytes its ratio lies when it gives one: after its
/// load, its `ret` and padding, the last four of its sixteen.
const RATIO_AT: usize = CLASS_GETTER_BYTES - 4;

/// The BLAKE3 hash of the getter's bytes in the known build.
const CLASS_GETTER_HASH: &str = "d592b9c03ca1708ad171b98b7812f0cf755f6f420a6021805b3640d5d6707ab9";

/// The view class's body: 36 bytes of code and 12 of padding, before the
/// shape test another caller still calls.
const CLASS_BODY: u32 = 0x0073_C790;

/// The body's bytes with its padding.
const CLASS_BODY_BYTES: usize = 48;

/// The BLAKE3 hash of the body's bytes in the known build.
const CLASS_BODY_HASH: &str = "9175e3f9966c933d94507b4febf21e65922738e573d69334c07365581aaadeaa";

/// The test of whether the class in `xmm0` is 16:9, its result in `al`.
const SIXTEEN_NINE_TEST: u32 = 0x03DD_C4F0;

/// The test's bytes.
const SIXTEEN_NINE_BYTES: usize = 41;

/// The BLAKE3 hash of the test's bytes in the known build.
const SIXTEEN_NINE_HASH: &str = "0b660505608ef0b061723adf920a13a40d57bb01609afa8c75904817f08d7760";

/// The game's 16/9, a float.
const SIXTEEN_NINE: u32 = 0x0615_A1C0;

/// The game's screen width: the stage, under the legacy UI flag.
const SCREEN_WIDTH: u32 = 0x092D_7924;

/// The game's screen height.
const SCREEN_HEIGHT: u32 = 0x092D_7928;

/// `mov eax, [rip+disp32]`, before its displacement.
const LOAD_EAX: [u8; 2] = [0x8B, 0x05];

/// `test eax, eax`.
const TEST_EAX: [u8; 2] = [0x85, 0xC0];

/// `jz rel8`, before its distance.
const JZ: u8 = 0x74;

/// `vcvtsi2ss xmm1, xmm1, eax`.
const HEIGHT_TO_FLOAT: [u8; 4] = [0xC5, 0xF2, 0x2A, 0xC8];

/// `vcvtsi2ss xmm0, xmm0, [rip+disp32]`, before its displacement.
const WIDTH_TO_FLOAT: [u8; 4] = [0xC5, 0xFA, 0x2A, 0x05];

/// `vdivss xmm0, xmm0, xmm1`.
const DIVIDE: [u8; 4] = [0xC5, 0xFA, 0x5E, 0xC1];

/// `ret`.
const RET: u8 = 0xC3;

/// `vmovss xmm0, [rip+disp32]`, before its displacement.
const LOAD_XMM0: [u8; 4] = [0xC5, 0xFA, 0x10, 0x05];

/// `vucomiss xmm0, [rip+disp32]`, before its displacement.
const COMPARE_XMM0: [u8; 4] = [0xC5, 0xF8, 0x2E, 0x05];

/// `setae al`.
const SET_AT_LEAST: [u8; 3] = [0x0F, 0x93, 0xC0];

/// The bytes the body's `jz` skips to reach its 16/9: the height and
/// width made floats, the division and its `ret`.
const DIVISION_BYTES: usize = HEIGHT_TO_FLOAT.len() + WIDTH_TO_FLOAT.len() + 4 + DIVIDE.len() + 1;

/// The pool's leftover the game allows is below this, and its size a
/// multiple of it.
const POOL_STEP: u64 = 2 << 20;

/// Code put together for a place, its rip-relative operands worked out
/// from where each instruction ends.
struct Code {
    /// Where the code goes, relative to the image's base.
    at: u32,
    /// The bytes so far.
    bytes: Vec<u8>,
}

impl Code {
    /// No code yet, at `at`.
    const fn at(at: u32) -> Self {
        Self {
            at,
            bytes: Vec::new(),
        }
    }

    /// The code with `bytes` after it.
    fn then(mut self, bytes: &[u8]) -> Self {
        self.bytes.extend_from_slice(bytes);
        self
    }

    /// The code with an instruction after it: `opcode`, then the 32-bit
    /// distance from the instruction's end to `target`; none when that
    /// does not fit.
    fn then_to(mut self, opcode: &[u8], target: u32) -> Option<Self> {
        let length = u32::try_from(self.bytes.len() + opcode.len() + 4).ok()?;
        let end = self.at.checked_add(length)?;
        let distance = i32::try_from(i64::from(target) - i64::from(end)).ok()?;
        self.bytes.extend_from_slice(opcode);
        self.bytes.extend_from_slice(&distance.to_le_bytes());
        Some(self)
    }

    /// The code filled with `byte` to `length` bytes; none when it is
    /// longer.
    fn filled(mut self, length: usize, byte: u8) -> Option<Vec<u8>> {
        (self.bytes.len() <= length).then(|| {
            self.bytes.resize(length, byte);
            self.bytes
        })
    }
}

/// Whether `size` is one the game's table of display modes lists.
#[must_use]
pub fn listed(size: (u32, u32)) -> bool {
    LISTED.contains(&size)
}

/// Whether the game takes an output of `width` by `height`: sides of
/// whole multiples of 8, 720 to 2160 lines, no more pixels than 3840 by
/// 2160, and a shape from 4:3 to 32:9.
#[must_use]
pub fn takes((width, height): (u32, u32)) -> bool {
    let (across, down) = (u64::from(width), u64::from(height));
    width % 8 == 0
        && height % 8 == 0
        && LINES.contains(&height)
        && across * down <= MOST_PIXELS
        && 3 * across >= 4 * down
        && 9 * across <= 32 * down
}

/// Whether `width` by `height` is exactly 16:9.
fn sixteen_by_nine((width, height): (u32, u32)) -> bool {
    u64::from(width) * 9 == u64::from(height) * 16
}

/// `width` over `height` as a float; none for a side past 65535 or a
/// height of 0.
fn ratio((width, height): (u32, u32)) -> Option<f32> {
    let side = |value: u32| u16::try_from(value).ok().map(f32::from);
    let (across, down) = (side(width)?, side(height)?);
    (down > 0.0).then(|| across / down)
}

/// `value` rounded up to a whole multiple of 8.
fn eighths(value: u64) -> u32 {
    u32::try_from(value.next_multiple_of(8)).unwrap_or(u32::MAX)
}

/// The stage the game lays its menus and HUD out on for an output of
/// `width` by `height`: the console's 3840 by 2160 at 16:9, widened to the
/// output's shape on a wider output and heightened on a taller one, its
/// new side rounded up to a whole multiple of 8, so the console's stage
/// always lies whole inside it.
#[must_use]
pub fn stage((width, height): (u32, u32)) -> (u32, u32) {
    let (stage_width, stage_height) = CONSOLE_STAGE;
    let across = u64::from(width) * u64::from(stage_height);
    let down = u64::from(height) * u64::from(stage_width);
    match across.cmp(&down) {
        Ordering::Equal => CONSOLE_STAGE,
        Ordering::Greater => (
            eighths(across.div_ceil(u64::from(height.max(1)))),
            stage_height,
        ),
        Ordering::Less => (stage_width, eighths(down.div_ceil(u64::from(width.max(1))))),
    }
}

/// Bytes of a 64 KiB-tiled surface of four-byte texels, `width` by
/// `height`: tiles of 128 by 128 texels.
fn tiled((width, height): (u32, u32)) -> u64 {
    u64::from(width.div_ceil(128)) * u64::from(height.div_ceil(128)) * (64 << 10)
}

/// The UI pool for an output of `size` and its stage with `buffers` of
/// each: every UI target and stage surface whole, rounded up to the 2 MiB
/// the game's leftover check allows.
#[must_use]
pub fn pool(size: (u32, u32), buffers: u32) -> Option<u32> {
    pool_with(stage(size), size, buffers)
}

/// The UI pool for an output of `size` laid out on `stage`, with `buffers`
/// of each, as [`pool`] works it out.
#[must_use]
pub fn pool_with(stage: (u32, u32), size: (u32, u32), buffers: u32) -> Option<u32> {
    let bytes = u64::from(buffers) * (tiled(stage) + tiled(size));
    u32::try_from(bytes.next_multiple_of(POOL_STEP)).ok()
}

/// The temporal pass's scene scale for an output of `width` by `height`:
/// one, or for a capped scene on an output of more pixels than the
/// console's scene, the share of each side that keeps the console's
/// scene pixel count.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a share from 0 to 1 keeps its value as a float of 32 bits"
)]
#[must_use]
pub fn scene_scale((width, height): (u32, u32), scene: Scene) -> f32 {
    let pixels = f64::from(width) * f64::from(height);
    match scene {
        Scene::Capped if pixels > CONSOLE_SCENE => (CONSOLE_SCENE / pixels).sqrt() as f32,
        Scene::Whole | Scene::Capped => 1.0,
    }
}

/// The buffers of UI targets and of stage surfaces the game makes, from
/// `settings`, its saved settings file: three when its video settings ask
/// for triple buffering, else two, as the game makes two and one more for
/// the setting.
#[must_use]
pub fn buffers(settings: Option<&str>) -> u32 {
    let video = settings.and_then(|text| {
        let rest = &text[text.find("<video>")?..];
        Some(rest.find("</video>").map_or(rest, |end| &rest[..end]))
    });
    let triple = video
        .and_then(|video| video.find("<tripleBuffered").map(|at| &video[at..]))
        .and_then(|tag| tag.split('"').nth(1))
        .is_some_and(|value| value.eq_ignore_ascii_case("true"));
    if triple { 3 } else { 2 }
}

/// A width and height as one little-endian `u64`, width first.
fn pair((width, height): (u32, u32)) -> [u8; 8] {
    ((u64::from(height) << 32) | u64::from(width)).to_le_bytes()
}

/// The table of display modes' entry for `width` by `height`: the four
/// `u32`s of the size and the table's refresh, little-endian.
fn entry((width, height): (u32, u32)) -> Vec<u8> {
    [width, height, MODE_REFRESH[0], MODE_REFRESH[1]]
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect()
}

/// The new store in the padding: the copy's store, the three settings
/// with a legacy UI size of `stage` and an output of `size`, and the jump
/// back after the copy's site; padded with `int3`.
fn cave(stage: (u32, u32), size: (u32, u32)) -> Option<Vec<u8>> {
    let back = SETTINGS_COPY + u32::try_from(STORE_VIDEO.len() + VZEROUPPER.len()).ok()?;
    Code::at(CAVE)
        .then(&STORE_VIDEO)
        .then(&SET_LEGACY_FLAG)
        .then(&MOV_RAX)
        .then(&pair(stage))
        .then(&STORE_LEGACY_SIZE)
        .then(&MOV_RAX)
        .then(&pair(size))
        .then(&STORE_OUTPUT_SIZE)
        .then(&VZEROUPPER)
        .then_to(&[JMP], back)?
        .filled(CAVE_BYTES, INT3)
}

/// The settings copy's jump to the padding, filled with `nop` to the
/// bytes of the store and `vzeroupper` it takes the place of.
fn copy_jump() -> Option<Vec<u8>> {
    Code::at(SETTINGS_COPY)
        .then_to(&[JMP], CAVE)?
        .filled(STORE_VIDEO.len() + VZEROUPPER.len(), NOP)
}

/// The view class's body for the stage's own shape: the screen's width
/// over its height, read at every call, and the game's 16/9 while the
/// height is still 0; it uses `eax`, `xmm0` and `xmm1` alone, as the body
/// it replaces did, and no stack.
fn class_body() -> Option<Vec<u8>> {
    Code::at(CLASS_BODY)
        .then_to(&LOAD_EAX, SCREEN_HEIGHT)?
        .then(&TEST_EAX)
        .then(&[JZ, u8::try_from(DIVISION_BYTES).ok()?])
        .then(&HEIGHT_TO_FLOAT)
        .then_to(&WIDTH_TO_FLOAT, SCREEN_WIDTH)?
        .then(&DIVIDE)
        .then(&[RET])
        .then_to(&LOAD_XMM0, SIXTEEN_NINE)?
        .then(&[RET])
        .filled(CLASS_BODY_BYTES, INT3)
}

/// The getter's jump to the class body, so every user of the class reads
/// it live.
fn getter_jump() -> Option<Vec<u8>> {
    Code::at(CLASS_GETTER)
        .then_to(&[JMP], CLASS_BODY)?
        .filled(CLASS_GETTER_BYTES, INT3)
}

/// The getter giving `ratio`, the output's width over its height, kept in
/// its own padding after the `ret`, so every place that reads the class
/// works in the output's shape whatever the stage.
fn getter_ratio(ratio: f32) -> Option<Vec<u8>> {
    let at = u32::try_from(RATIO_AT).ok()?;
    let mut bytes = Code::at(CLASS_GETTER)
        .then_to(&LOAD_XMM0, CLASS_GETTER + at)?
        .then(&[RET])
        .filled(RATIO_AT, INT3)?;
    bytes.extend_from_slice(&ratio.to_le_bytes());
    Some(bytes)
}

/// The shape test of the class in `xmm0`: true for any class at least
/// 16/9, so wider shapes keep the cameras' height of view, and narrower
/// ones keep the game's own widening; it reads `xmm0` alone.
fn sixteen_nine_test() -> Option<Vec<u8>> {
    Code::at(SIXTEEN_NINE_TEST)
        .then_to(&COMPARE_XMM0, SIXTEEN_NINE)?
        .then(&SET_AT_LEAST)
        .then(&[RET])
        .filled(SIXTEEN_NINE_BYTES, INT3)
}

/// Where a build keeps what it makes of its screen's shape, as offsets
/// from the image's base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// The screen's width and height, two `u32`s: the stage its menus and
    /// HUD are laid out on.
    pub screen: usize,
    /// The view class as the game stored it, an `f32`.
    pub stored_class: usize,
    /// The view class's getter, which takes nothing and gives the class in
    /// `xmm0`.
    pub class: usize,
    /// The output's width over its height as its device settings keep it,
    /// an `f32`.
    pub output_aspect: usize,
    /// The width over the height the game's views are given, an `f32`.
    pub view_aspect: usize,
    /// The output size of its device settings, two `u32`s.
    pub output: usize,
    /// The size of its UI targets, two `u32`s.
    pub targets: usize,
    /// Whether its pillarbox, which brings a wider screen back to 16:9, is
    /// on: a byte.
    pub pillarbox: usize,
    /// The pillarbox's bars, two `f32`s: nothing, then the share of the
    /// width each side gives up.
    pub bars: usize,
}

/// Build 1.0.2.1's.
const SHAPE_1_0_2_1: Shape = Shape {
    screen: 0x092D_7924,
    stored_class: 0x06C3_2270,
    class: 0x0073_C0D0,
    output_aspect: 0x0A94_3960,
    view_aspect: 0x0801_3340,
    output: 0x0A94_38CC,
    targets: 0x075E_6FE0,
    pillarbox: 0x098C_16D5,
    bars: 0x098C_16D8,
};

/// Where the build whose executable hashes to `blake3`, any case, keeps
/// what it makes of its screen's shape; `None` for a build Ravana does not
/// know.
#[must_use]
pub fn shape(blake3: &str) -> Option<&'static Shape> {
    let build = crate::identity::identify(blake3)?;
    (build.version == "1.0.2.1").then_some(&SHAPE_1_0_2_1)
}

/// The changes that give the known build the output `request` asks for:
/// none for its own 3840 by 2160, `None` for a size it cannot take.
#[must_use]
pub fn patches(request: &Request) -> Option<Vec<Patch>> {
    let size = request.size;
    if size == CONSOLE_STAGE {
        return Some(Vec::new());
    }
    if !takes(size) {
        return None;
    }
    let mut copy_stock = STORE_VIDEO.to_vec();
    copy_stock.extend_from_slice(&VZEROUPPER);
    let mut pool_stock = vec![MOV_ECX];
    pool_stock.extend_from_slice(&SERIES_X_POOL.to_le_bytes());
    let stage = request.stage();
    let mut pool_bytes = vec![MOV_ECX];
    pool_bytes.extend_from_slice(&pool_with(stage, size, request.buffers)?.to_le_bytes());
    let mut all = vec![
        Patch {
            what: "settings",
            rva: CAVE,
            stock: Stock::Bytes(vec![INT3; CAVE_BYTES]),
            bytes: cave(stage, size)?,
        },
        Patch {
            what: "settings copy",
            rva: SETTINGS_COPY,
            stock: Stock::Bytes(copy_stock),
            bytes: copy_jump()?,
        },
        Patch {
            what: "UI pool",
            rva: UI_POOL,
            stock: Stock::Bytes(pool_stock),
            bytes: pool_bytes,
        },
        Patch {
            what: "scene scale",
            rva: SCENE_SCALE,
            stock: Stock::Bytes(STOCK_SCENE_SCALE.to_le_bytes().to_vec()),
            bytes: scene_scale(size, request.scene).to_le_bytes().to_vec(),
        },
    ];
    if !listed(size) {
        all.push(Patch {
            what: "display modes",
            rva: MODE_SLOT,
            stock: Stock::Bytes(entry(SLOT_SIZE)),
            bytes: entry(size),
        });
    }
    if request.view_shape && !sixteen_by_nine(size) && request.hud_shape {
        all.push(Patch {
            what: "view class getter",
            rva: CLASS_GETTER,
            stock: Stock::Hash(CLASS_GETTER_HASH),
            bytes: getter_jump()?,
        });
        all.push(Patch {
            what: "view class",
            rva: CLASS_BODY,
            stock: Stock::Hash(CLASS_BODY_HASH),
            bytes: class_body()?,
        });
    }
    if request.view_shape && !sixteen_by_nine(size) && !request.hud_shape {
        all.push(Patch {
            what: "view class getter",
            rva: CLASS_GETTER,
            stock: Stock::Hash(CLASS_GETTER_HASH),
            bytes: getter_ratio(ratio(size)?)?,
        });
    }
    if request.view_shape && !sixteen_by_nine(size) {
        all.push(Patch {
            what: "16:9 test",
            rva: SIXTEEN_NINE_TEST,
            stock: Stock::Hash(SIXTEEN_NINE_HASH),
            bytes: sixteen_nine_test()?,
        });
    }
    Some(all)
}

#[cfg(test)]
mod tests;
