//! The game's pool of draw records, made four times its size unless
//! `RAVANA_RECORD_POOL_ROOM=0`: 80,000 records of 48 bytes where its
//! configuration asks for 20,000. A busy scene fills the pool, from 27% to
//! 99% in seven minutes, and a record asked of a full pool is a null the
//! game writes through (`+0x4F3FC13`). The game sizes the pool's storage at
//! one instruction, carves it from its first graphics arena after the
//! per-instance constant heap and makes the pool there itself, so the card
//! reads the records where it always did. Ravana's own reader of the pool
//! (`ravana_title::hooks::RecordPool`) takes the storage and the stride
//! from the pool and indexes it by 22 bits, so it reads the larger pool as
//! it read the smaller.
//!
//! The game stops at a breakpoint when its layout of that arena passes the
//! arena's end. Code put in front of that check gives the pool the size
//! its configuration asks for where the larger one would not fit, or where
//! the configuration asks for as many records or more, so the arena never
//! overflows for it. A line every ten seconds tells the records in use, the
//! most in use since the start and the pool's room. Build 1.0.2.1 only:
//! every site is checked before anything is written.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, PatchError, detour};

/// Whether the pool of draw records is made four times its size:
/// `RAVANA_RECORD_POOL_ROOM`, on unless 0.
static RECORD_POOL_ROOM: Flag = Flag::new("RAVANA_RECORD_POOL_ROOM", Rule::OnUnlessZero);

/// The records the pool is made with: four times the 20,000 the game's
/// configuration asks for.
const GROWN: u32 = 80_000;

/// A record's bytes.
const RECORD: u32 = 48;

/// The most bytes the game's maker of the pool takes; past them it makes
/// no pool.
const MOST_BYTES: u32 = 0x5F_FFFF;

/// Where the game sizes the pool's storage: `mov rax, [rsp+0x58]`, its
/// configuration, then from [`SIZED_FROM`] `mov eax, [rax+0x18]`,
/// `shl eax, 4` and `lea ebx, [rax+rax*2]`, 48 times the count it gives.
const SIZED: usize = 0xCC_83E7;

/// The bytes at [`SIZED`].
const SIZED_CODE: [u8; 14] = [
    0x48, 0x8B, 0x44, 0x24, 0x58, 0x8B, 0x40, 0x18, 0xC1, 0xE0, 0x04, 0x8D, 0x1C, 0x40,
];

/// Where in [`SIZED_CODE`] the sizing starts, the part written over.
const SIZED_FROM: usize = 5;

/// `mov ebx, imm32`, the pool's bytes following, in the sizing's place.
const MOVE_EBX: u8 = 0xBB;

/// `nop`, over the rest of the sizing.
const NOP: u8 = 0x90;

/// The layout's check of the first arena: `mov ecx, ebx`,
/// `lea rcx, [rcx+rax+0x7f]` and `and rcx, -128`, the arena's bytes up to
/// the pool's end from the pool's offset in `rax`; `add rdi, r13`; then
/// from [`COMPARE_FROM`] `cmp rcx, [rip+...]` against the arena's size and
/// a `jbe` past an `int3`.
const CHECK: usize = 0xCC_84E8;

/// The bytes at [`CHECK`].
const CHECK_CODE: [u8; 24] = [
    0x89, 0xD9, 0x48, 0x8D, 0x4C, 0x01, 0x7F, 0x48, 0x83, 0xE1, 0x80, 0x4C, 0x01, 0xEF, 0x48, 0x3B,
    0x0D, 0x1B, 0x66, 0xAE, 0x06, 0x76, 0x01, 0xCC,
];

/// The bytes of [`CHECK_CODE`] that work out the arena's bytes.
const ARENA_SUM: usize = 11;

/// Where in [`CHECK_CODE`] the comparison starts.
const COMPARE_FROM: usize = 14;

/// The comparison's bytes.
const COMPARE: usize = 7;

/// The first arena's size the comparison names.
const ARENA_BYTES: usize = 0x77A_EB18;

/// The pool's bytes, stored after the sizing, which the pool's maker reads.
const POOL_BYTES: usize = 0x77A_E300;

/// The maker's refusal of more than [`MOST_BYTES`]: `cmp edi, 0x5fffff`.
const LIMIT: usize = 0xCC_133D;

/// The bytes at [`LIMIT`].
const LIMIT_CODE: [u8; 6] = [0x81, 0xFF, 0xFF, 0xFF, 0x5F, 0x00];

/// The maker's store of the pool in its global: `mov [rip+...], rsi`.
const MADE: usize = 0xCC_1385;

/// The bytes at [`MADE`].
const MADE_CODE: [u8; 7] = [0x48, 0x89, 0x35, 0x3C, 0x24, 0x26, 0x08];

/// The pool's global.
const POOL: usize = 0x8F2_37C8;

/// In the pool: the address of its bytes, one a record, the low bit set
/// while it is taken.
const TAKEN_AT: usize = 0;

/// In the pool: its count of records.
const COUNT_AT: usize = 0x24;

/// `mov r8, [rsp+0x60]`, `mov r8d, [r8+0x18]`, `lea r8d, [r8+r8*2]` and
/// `shl r8d, 4`: the bytes the configuration asks for, read through the
/// layout's frame past the guard's return address.
const ASKED: [u8; 17] = [
    0x4C, 0x8B, 0x44, 0x24, 0x60, 0x45, 0x8B, 0x40, 0x18, 0x47, 0x8D, 0x04, 0x40, 0x41, 0xC1, 0xE0,
    0x04,
];

/// `mov rdx, imm64`, the address of the arena's size following.
const ARENA_IN_RDX: [u8; 2] = [0x48, 0xBA];

/// `cmp ebx, r8d`: the pool's bytes against those asked.
const AGAINST_ASKED: [u8; 3] = [0x44, 0x39, 0xC3];

/// The opcode of `jbe rel8`.
const JBE: u8 = 0x76;

/// `cmp rcx, [rdx]`: the arena's bytes against its size, as the game's
/// comparison.
const AGAINST_ARENA: [u8; 3] = [0x48, 0x3B, 0x0A];

/// `mov ebx, r8d`: the bytes asked.
const ASKED_IN_EBX: [u8; 3] = [0x44, 0x89, 0xC3];

/// `mov r9, imm64`, the address of the pool's bytes following.
const POOL_IN_R9: [u8; 2] = [0x49, 0xB9];

/// `mov [r9], ebx`.
const STORE_EBX: [u8; 3] = [0x41, 0x89, 0x19];

/// `ret`.
const RET: u8 = 0xC3;

/// The image's base, once the line may read the pool.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// The most records in use at a line.
static MOST: AtomicU32 = AtomicU32::new(0);

/// Whether the pool's sizing was written over.
static GROWING: AtomicBool = AtomicBool::new(false);

/// Whether the pool's size was told.
static SIZE_TOLD: AtomicBool = AtomicBool::new(false);

/// The code in the sizing's place: `mov ebx` the bytes of [`GROWN`]
/// records, `nop` over the rest.
fn sized_code() -> [u8; 9] {
    let mut code = [NOP; 9];
    code[0] = MOVE_EBX;
    code[1..5].copy_from_slice(&(GROWN * RECORD).to_le_bytes());
    code
}

/// The guard the comparison calls in its place, with the arena's size at
/// `arena` and the pool's bytes at `pool`: where the pool's bytes are no
/// more than those asked, or the arena's bytes pass its size, the bytes
/// asked go back into `ebx` and the pool's global and the arena's bytes
/// are worked out again as the game works them out; then the comparison,
/// its flags left for the game's `jbe`.
fn guard_code(arena: u64, pool: u64) -> Vec<u8> {
    let mut restore = ASKED_IN_EBX.to_vec();
    restore.extend_from_slice(&POOL_IN_R9);
    restore.extend_from_slice(&pool.to_le_bytes());
    restore.extend_from_slice(&STORE_EBX);
    restore.extend_from_slice(&CHECK_CODE[..ARENA_SUM]);
    restore.extend_from_slice(&AGAINST_ARENA);
    let fits = [AGAINST_ARENA.as_slice(), &[JBE, short(restore.len())]].concat();
    let mut code = ASKED.to_vec();
    code.extend_from_slice(&ARENA_IN_RDX);
    code.extend_from_slice(&arena.to_le_bytes());
    code.extend_from_slice(&AGAINST_ASKED);
    code.extend_from_slice(&[JBE, short(fits.len())]);
    code.extend_from_slice(&fits);
    code.extend_from_slice(&restore);
    code.push(RET);
    code
}

/// `bytes` as a short jump's forward reach; 0 past it, which the guard's
/// own lengths never are.
fn short(bytes: usize) -> u8 {
    u8::try_from(bytes)
        .ok()
        .filter(|&reach| reach < 0x80)
        .unwrap_or(0)
}

/// Puts the guard in front of the layout's check, then the pool's larger
/// size in its sizing, in the image at `base`.
///
/// # Errors
///
/// Why one could not be written; nothing is written after it.
///
/// # Safety
///
/// The image at `base` is the known build's, its sites checked, and none of
/// its code runs yet.
unsafe fn grow(base: usize) -> Result<(), PatchError> {
    let arena = u64::try_from(base + ARENA_BYTES).map_err(|_| PatchError::OutOfReach)?;
    let pool = u64::try_from(base + POOL_BYTES).map_err(|_| PatchError::OutOfReach)?;
    let compare = &CHECK_CODE[COMPARE_FROM..COMPARE_FROM + COMPARE];
    let at = base + CHECK + COMPARE_FROM;
    unsafe { detour::call_stub(at, compare, &guard_code(arena, pool)) }?;
    let sizing = &SIZED_CODE[SIZED_FROM..];
    unsafe { detour::rewrite(base + SIZED + SIZED_FROM, sizing, &sized_code()) }
}

/// Makes the pool of draw records four times its size in the image at
/// `base`, whose executable hashes to `build`, unless
/// `RAVANA_RECORD_POOL_ROOM=0`, and lets the line read the pool of a known
/// build either way: every site checked first, the game's code kept where
/// one differs, said once. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        return;
    }
    if !patch::holds(base + MADE, &MADE_CODE) {
        tracing::warn!(target: "host", "the game's pool of draw records differs from the known build's; it keeps its size and is not told (RAVANA_RECORD_POOL_ROOM)");
        return;
    }
    BASE.store(base, Ordering::Release);
    if !RECORD_POOL_ROOM.on() {
        return;
    }
    let sites: [(usize, &[u8]); 3] = [
        (SIZED, &SIZED_CODE),
        (CHECK, &CHECK_CODE),
        (LIMIT, &LIMIT_CODE),
    ];
    if let Some((offset, _)) = sites
        .iter()
        .find(|(offset, code)| !patch::holds(base + offset, code))
    {
        tracing::warn!(target: "host", at = format_args!("{offset:#x}"), "the game's sizing of its pool of draw records differs from the known build's; the pool keeps its size (RAVANA_RECORD_POOL_ROOM)");
        return;
    }
    match unsafe { grow(base) } {
        Ok(()) => {
            GROWING.store(true, Ordering::Relaxed);
            tracing::info!(target: "host", records = GROWN, "the game's pool of draw records is made four times its size, where its arena has room (RAVANA_RECORD_POOL_ROOM)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the game's pool of draw records could not be made larger; it keeps its size (RAVANA_RECORD_POOL_ROOM)");
        }
    }
}

/// The `u32` at `address` of the game's memory, none where it cannot be
/// read.
fn word(address: usize) -> Option<u32> {
    let mut bytes = [0_u8; 4];
    ravana_sys::safe::read(address, &mut bytes).then(|| u32::from_le_bytes(bytes))
}

/// The pointer at `address` of the game's memory, none where it cannot be
/// read or holds none.
fn pointer(address: usize) -> Option<usize> {
    let mut bytes = [0_u8; 8];
    ravana_sys::safe::read(address, &mut bytes)
        .then(|| u64::from_le_bytes(bytes))
        .and_then(|value| usize::try_from(value).ok())
        .filter(|&value| value >= 0x1_0000)
}

/// The records marked taken among `taken`, a byte each.
fn in_use(taken: &[u8]) -> u32 {
    let count = taken.iter().filter(|&&byte| byte & 1 != 0).count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// The pool's records in use and its room, once the game has made it.
fn sample(base: usize) -> Option<(u32, u32)> {
    let pool = pointer(base + POOL)?;
    let room = word(pool + COUNT_AT).filter(|&room| room > 0 && room <= MOST_BYTES / RECORD)?;
    let taken = pointer(pool + TAKEN_AT)?;
    let mut bytes = vec![0_u8; usize::try_from(room).ok()?];
    ravana_sys::safe::read(taken, &mut bytes).then(|| (in_use(&bytes), room))
}

/// Tells, with the line on the process's memory, the pool's records in
/// use, the most at a line since the start and its room, once the game has
/// made it; the first time, where its sizing was written over, whether its
/// arena took the larger pool.
pub(crate) fn tell() {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let Some((used, room)) = sample(base) else {
        return;
    };
    let most = MOST.fetch_max(used, Ordering::Relaxed).max(used);
    if GROWING.load(Ordering::Relaxed) && room != GROWN && !SIZE_TOLD.swap(true, Ordering::Relaxed)
    {
        tracing::warn!(target: "host", room, "the game's pool of draw records keeps the size its configuration asks for: its arena has no room for four times as many (RAVANA_RECORD_POOL_ROOM)");
    }
    tracing::info!(target: "host", used, most, room, "the game's pool of draw records: in use, the most in use since the start and its room (RAVANA_RECORD_POOL_ROOM)");
}

#[cfg(test)]
mod tests {
    use iced_x86::{Code, Decoder, DecoderOptions, Instruction, Register};

    use super::{
        ARENA_BYTES, CHECK_CODE, COMPARE, COMPARE_FROM, GROWN, LIMIT, LIMIT_CODE, MADE, MADE_CODE,
        MOST_BYTES, POOL, POOL_BYTES, RECORD, SIZED, SIZED_CODE, SIZED_FROM, guard_code, in_use,
        sized_code,
    };

    /// The instructions of `code` decoded from `at`.
    fn decoded(code: &[u8], at: u64) -> Vec<Instruction> {
        let mut decoder = Decoder::with_ip(64, code, at, DecoderOptions::NONE);
        let mut instructions = Vec::new();
        while decoder.can_decode() {
            instructions.push(decoder.decode());
        }
        instructions
    }

    /// The address a RIP-relative operand of `code`'s one instruction at
    /// `at` names, from its last four bytes.
    fn named(code: &[u8], at: usize) -> usize {
        let displacement = i32::from_le_bytes(code[code.len() - 4..].try_into().unwrap());
        (at + code.len()).wrapping_add_signed(isize::try_from(displacement).unwrap())
    }

    /// The larger pool fits the maker's limit and the sizing's `ebx`.
    #[test]
    fn the_larger_pool_fits_its_maker() {
        const { assert!(GROWN * RECORD <= MOST_BYTES) };
        assert_eq!(
            MOST_BYTES / RECORD,
            0x1_FFFF,
            "the free list's 17-bit index"
        );
        let instructions = decoded(&sized_code(), 0);
        assert_eq!(instructions[0].code(), Code::Mov_r32_imm32);
        assert_eq!(instructions[0].op0_register(), Register::EBX);
        assert_eq!(instructions[0].immediate32(), 3_840_000);
        assert!(instructions[1..].iter().all(|nop| nop.code() == Code::Nopd));
        assert_eq!(sized_code().len(), SIZED_CODE.len() - SIZED_FROM);
    }

    /// The comparison the guard replaces names the arena's size, and the
    /// stores the maker reads name the pool's bytes and its global.
    #[test]
    fn the_sites_name_the_arena_and_the_pool() {
        let compare = &CHECK_CODE[COMPARE_FROM..COMPARE_FROM + COMPARE];
        assert_eq!(named(compare, 0xCC_84F6), ARENA_BYTES);
        assert_eq!(named(&MADE_CODE, MADE), POOL);
        let store = [0x89, 0x1D, 0x05, 0x5F, 0xAE, 0x06];
        assert_eq!(named(&store, SIZED + SIZED_CODE.len()), POOL_BYTES);
    }

    /// The guard reads the bytes asked from the layout's frame, keeps the
    /// pool's bytes where they are larger and fit, else stores those
    /// asked and works the arena's bytes out again, and ends on the
    /// comparison the game's `jbe` reads.
    #[test]
    fn the_guard_keeps_the_larger_pool_only_where_it_fits() {
        let code = guard_code(0x1111_2222_3333, 0x4444_5555_6666);
        let instructions = decoded(&code, 0);
        let codes: Vec<Code> = instructions.iter().map(Instruction::code).collect();
        assert_eq!(
            codes,
            [
                Code::Mov_r64_rm64,
                Code::Mov_r32_rm32,
                Code::Lea_r32_m,
                Code::Shl_rm32_imm8,
                Code::Mov_r64_imm64,
                Code::Cmp_rm32_r32,
                Code::Jbe_rel8_64,
                Code::Cmp_r64_rm64,
                Code::Jbe_rel8_64,
                Code::Mov_rm32_r32,
                Code::Mov_r64_imm64,
                Code::Mov_rm32_r32,
                Code::Mov_rm32_r32,
                Code::Lea_r64_m,
                Code::And_rm64_imm8,
                Code::Cmp_r64_rm64,
                Code::Retnq,
            ]
        );
        assert_eq!(instructions[0].memory_base(), Register::RSP);
        assert_eq!(instructions[0].memory_displacement64(), 0x60);
        assert_eq!(instructions[4].immediate64(), 0x1111_2222_3333);
        assert_eq!(instructions[10].immediate64(), 0x4444_5555_6666);
        assert_eq!(
            instructions[6].near_branch_target(),
            instructions[9].ip(),
            "the pool no larger than asked: the bytes asked"
        );
        assert_eq!(
            instructions[8].near_branch_target(),
            instructions[16].ip(),
            "the larger pool fits: the flags of its comparison"
        );
    }

    /// Records are in use where their byte's low bit is set.
    #[test]
    fn records_in_use_are_the_marked_bytes() {
        assert_eq!(in_use(&[1, 0, 3, 2, 0xFF, 0]), 3);
        assert_eq!(in_use(&[]), 0);
    }

    /// Where `RAVANA_GAME_DIR` names the game's folder, its executable
    /// holds each site as the pool's code expects it.
    #[test]
    fn the_games_executable_holds_the_pools_sites() {
        let Some(game) = crate::tests::game_executable() else {
            return;
        };
        for (offset, code) in [
            (SIZED, SIZED_CODE.as_slice()),
            (super::CHECK, CHECK_CODE.as_slice()),
            (LIMIT, LIMIT_CODE.as_slice()),
            (MADE, MADE_CODE.as_slice()),
        ] {
            assert_eq!(
                crate::tests::image_bytes(&game, u32::try_from(offset).unwrap(), code.len()),
                Some(code.to_vec()),
                "{offset:#x}"
            );
        }
    }
}
