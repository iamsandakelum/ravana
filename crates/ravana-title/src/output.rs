//! The game's output size on a Series X. The known build draws its scene at
//! 2560 by 1440 and has its own temporal pass scale that to a 3840 by 2160
//! output. Like a Series X plugged into a 1440p or 1080p display, it can make
//! a 2560 by 1440 or 1920 by 1080 output instead, from four changes made
//! before it runs:
//!
//! - its settings copy, which every store of its settings goes through, ends
//!   in a jump to padding between two functions, where the copy's last
//!   store is made and then the three video settings a Series S's preset
//!   gives: the legacy UI flag, the legacy UI size 3840 by 2160 (the stage
//!   its menus and HUD are laid out on) and the output size;
//! - its UI memory pool is sized for the two 3840 by 2160 legacy surfaces
//!   and the two UI targets of the output, as the game asserts that less
//!   than 2 MiB of it is left over; for 1080p that is the Series S's own
//!   pool;
//! - its temporal pass's scene scale goes from two thirds to one, so the
//!   scene stays at the output's size.
//!
//! Each place is checked to hold what the known build has there before
//! anything is written; the game's Series X display mode is left as it is.

/// What the known build has at a place, and what it gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    /// Where, relative to the image's base.
    pub rva: u32,
    /// The bytes the known build has there.
    pub stock: Vec<u8>,
    /// The bytes it gets, as many as `stock`.
    pub bytes: Vec<u8>,
}

/// `mov ecx, imm32`, the first byte of the UI pool's size.
const MOV_ECX: u8 = 0xB9;

/// The UI pool's size in the UI setup: `mov ecx, 0x4000000`, the Series X
/// pool.
const UI_POOL: u32 = 0x0247_AD4A;

/// The Series X UI pool's size.
const SERIES_X_POOL: u32 = 0x0400_0000;

/// The temporal pass's scene scale, an immediate of an instruction.
const SCENE_SCALE: u32 = 0x028F_1E7E;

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

/// The legacy UI size: the stage the menus and HUD are laid out on.
const LEGACY_UI: (u32, u32) = (3840, 2160);

/// The UI targets at a 1440p or wider output.
const UI_TARGETS_1440P: (u32, u32) = (2560, 1440);

/// The pool's leftover the game allows is below this, and its size a
/// multiple of it.
const POOL_STEP: u64 = 2 << 20;

/// Bytes of a 64 KiB-tiled RGBA8 surface of `width` by `height`: tiles of
/// 128 by 128 texels.
fn tiled_bytes((width, height): (u32, u32)) -> u64 {
    u64::from(width.div_ceil(128)) * u64::from(height.div_ceil(128)) * (64 << 10)
}

/// The UI pool for an output of `size`: two legacy surfaces and two UI
/// targets, the targets 2560 by 1440 at 1440 lines or more and the output's
/// size below.
fn ui_pool(size: (u32, u32)) -> Option<u32> {
    let targets = if size.1 >= UI_TARGETS_1440P.1 {
        UI_TARGETS_1440P
    } else {
        size
    };
    let bytes = 2 * tiled_bytes(LEGACY_UI) + 2 * tiled_bytes(targets);
    u32::try_from(bytes.next_multiple_of(POOL_STEP)).ok()
}

/// A width and height as one little-endian `u64`, width first.
fn pair((width, height): (u32, u32)) -> [u8; 8] {
    ((u64::from(height) << 32) | u64::from(width)).to_le_bytes()
}

/// The `rel32` of a jump at `from`, `length` bytes long, to `to`.
fn relative(from: u32, length: u32, to: u32) -> Option<[u8; 4]> {
    let distance = i64::from(to) - i64::from(from) - i64::from(length);
    i32::try_from(distance).ok().map(i32::to_le_bytes)
}

/// The new store in the padding: the copy's store, the three settings with
/// an output of `size`, and the jump back after the copy's site; padded
/// with `int3`.
fn cave(size: (u32, u32)) -> Option<Vec<u8>> {
    let mut code = Vec::with_capacity(CAVE_BYTES);
    code.extend_from_slice(&STORE_VIDEO);
    code.extend_from_slice(&SET_LEGACY_FLAG);
    code.extend_from_slice(&MOV_RAX);
    code.extend_from_slice(&pair(LEGACY_UI));
    code.extend_from_slice(&STORE_LEGACY_SIZE);
    code.extend_from_slice(&MOV_RAX);
    code.extend_from_slice(&pair(size));
    code.extend_from_slice(&STORE_OUTPUT_SIZE);
    code.extend_from_slice(&VZEROUPPER);
    let at = CAVE + u32::try_from(code.len()).ok()?;
    let back = SETTINGS_COPY + u32::try_from(STORE_VIDEO.len() + VZEROUPPER.len()).ok()?;
    code.push(JMP);
    code.extend_from_slice(&relative(at, 5, back)?);
    (code.len() <= CAVE_BYTES).then(|| {
        code.resize(CAVE_BYTES, INT3);
        code
    })
}

/// The changes that give the known build an output of `size`: none for
/// its own 3840 by 2160, `None` for a size it cannot take.
#[must_use]
pub fn patches(size: (u32, u32)) -> Option<Vec<Patch>> {
    if size == LEGACY_UI {
        return Some(Vec::new());
    }
    if !matches!(size, (2560, 1440) | (1920, 1080)) {
        return None;
    }
    let mut copy_stock = STORE_VIDEO.to_vec();
    copy_stock.extend_from_slice(&VZEROUPPER);
    let mut jump = vec![JMP];
    jump.extend_from_slice(&relative(SETTINGS_COPY, 5, CAVE)?);
    jump.resize(copy_stock.len(), NOP);
    let mut pool_stock = vec![MOV_ECX];
    pool_stock.extend_from_slice(&SERIES_X_POOL.to_le_bytes());
    let mut pool = vec![MOV_ECX];
    pool.extend_from_slice(&ui_pool(size)?.to_le_bytes());
    Some(vec![
        Patch {
            rva: CAVE,
            stock: vec![INT3; CAVE_BYTES],
            bytes: cave(size)?,
        },
        Patch {
            rva: SETTINGS_COPY,
            stock: copy_stock,
            bytes: jump,
        },
        Patch {
            rva: UI_POOL,
            stock: pool_stock,
            bytes: pool,
        },
        Patch {
            rva: SCENE_SCALE,
            stock: (2.0_f32 / 3.0).to_le_bytes().to_vec(),
            bytes: 1.0_f32.to_le_bytes().to_vec(),
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::{
        CAVE, CAVE_BYTES, INT3, SETTINGS_COPY, UI_POOL, pair, patches, tiled_bytes, ui_pool,
    };

    /// The pools come out as the game's own: 94 MiB at 1440p, and at
    /// 1080p the Series S pool, whose output and UI that is.
    #[test]
    fn sizes_the_ui_pool() {
        assert_eq!(tiled_bytes((3840, 2160)), 510 << 16);
        assert_eq!(tiled_bytes((2560, 1440)), 240 << 16);
        assert_eq!(ui_pool((2560, 1440)), Some(0x05E0_0000));
        assert_eq!(ui_pool((1920, 1080)), Some(0x0520_0000));
    }

    /// Every change keeps its place's length; the jump lands on the
    /// padding, and the padding's jump comes back right after the copy's
    /// site, with the output size in it.
    #[test]
    fn patches_a_1440p_output() {
        let all = patches((2560, 1440)).unwrap();
        assert_eq!(all.len(), 4);
        for patch in &all {
            assert_eq!(patch.stock.len(), patch.bytes.len());
        }
        let jump = all.iter().find(|patch| patch.rva == SETTINGS_COPY).unwrap();
        let to = i32::from_le_bytes(jump.bytes[1..5].try_into().unwrap());
        assert_eq!((SETTINGS_COPY + 5).wrapping_add_signed(to), CAVE);
        assert!(jump.bytes[5..].iter().all(|&byte| byte == 0x90));
        let cave = &all.iter().find(|patch| patch.rva == CAVE).unwrap().bytes;
        assert_eq!(cave.len(), CAVE_BYTES);
        let end = cave.iter().rposition(|&byte| byte != INT3).unwrap() + 1;
        let back = i32::from_le_bytes(cave[end - 4..end].try_into().unwrap());
        let after = CAVE + u32::try_from(end).unwrap();
        assert_eq!(after.wrapping_add_signed(back), SETTINGS_COPY + 11);
        assert!(cave.windows(8).any(|window| window == pair((2560, 1440))));
        let pool = all.iter().find(|patch| patch.rva == UI_POOL).unwrap();
        assert_eq!(pool.bytes, [0xB9, 0x00, 0x00, 0xE0, 0x05]);
    }

    /// The game's own output needs nothing, and sizes it has no layout for
    /// are refused.
    #[test]
    fn refuses_other_sizes() {
        assert_eq!(patches((3840, 2160)), Some(Vec::new()));
        assert!(patches((1920, 1080)).is_some());
        assert_eq!(patches((2560, 1600)), None);
        assert_eq!(patches((1280, 720)), None);
    }
}
