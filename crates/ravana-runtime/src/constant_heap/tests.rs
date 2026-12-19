//! Tests of the constant heap's overflow: its bookkeeping over the tail,
//! opened 4 MiB at a time; where the tail starts; the units the game's
//! free counts; the stubs as instructions; and, where `RAVANA_GAME_DIR`
//! names the game's folder, every site in the game's executable.

use iced_x86::{Code, Decoder, DecoderOptions, Instruction, Register};

use super::overflow::{Overflow, STEP, UNIT};
use super::{
    ALL_USED, ALL_USED_CODE, ARENA_SIZES, ARGUMENT, ARGUMENT_CODE, FREE, FREE_CODE, GIVEN,
    GIVEN_CODE, HEAP_START, LAST_ARENA_BYTES, LAST_PART, LAST_PART_CODE, LAST_SIZE, LAST_SIZE_FROM,
    NO_RUN, NO_RUN_CODE, PAGE, RECORD, RECORD_CODE, RESERVE, RESERVE_CODE, TAIL, TO_NO_RUN,
    argument_code, give_code, no_run_call, tail_start, units_freed,
};

/// Where the tests' tails start.
const START: usize = 0x1000_0000;

/// The units of a step.
const STEP_UNITS: usize = STEP / UNIT;

/// The instructions of `code` decoded from `at`.
fn decoded(code: &[u8], at: u64) -> Vec<Instruction> {
    let mut decoder = Decoder::with_ip(64, code, at, DecoderOptions::NONE);
    let mut instructions = Vec::new();
    while decoder.can_decode() {
        instructions.push(decoder.decode());
    }
    instructions
}

/// The address a RIP-relative operand ending `code`, an instruction at
/// `at`, names.
fn named(code: &[u8], at: usize) -> usize {
    let displacement = i32::from_le_bytes(code[code.len() - 4..].try_into().unwrap());
    (at + code.len()).wrapping_add_signed(isize::try_from(displacement).unwrap())
}

/// The tail opens a step at a time, only when the part open has no run:
/// a run is found across a step's end, and nothing opens past the tail.
#[test]
fn the_tail_opens_four_mib_at_a_time() {
    let mut overflow = Overflow::new(START, 2 * STEP);
    assert_eq!(overflow.bytes(), (0, 0, 0), "nothing open before a block");
    assert_eq!(overflow.give(STEP_UNITS - 8), Some(START));
    assert_eq!(overflow.bytes().0, STEP, "one step");
    let across = overflow.give(16);
    assert_eq!(
        across,
        Some(START + (STEP_UNITS - 8) * UNIT),
        "over the step's end"
    );
    assert_eq!(
        overflow.bytes(),
        (2 * STEP, (STEP_UNITS + 8) * UNIT, (STEP_UNITS + 8) * UNIT)
    );
    assert_eq!(
        overflow.give(STEP_UNITS - 8),
        Some(START + (STEP_UNITS + 8) * UNIT)
    );
    assert_eq!(overflow.give(1), None, "the tail is spent");
    assert_eq!(overflow.bytes().0, 2 * STEP, "nothing past the tail");
}

/// No units, more than the tail holds, or a block larger than its room
/// left is refused, nothing taken.
#[test]
fn the_overflow_refuses_what_it_cannot_give() {
    let mut overflow = Overflow::new(START, 2 * STEP);
    assert_eq!(overflow.give(0), None);
    assert_eq!(overflow.give(2 * STEP_UNITS + 1), None);
    assert_eq!(overflow.bytes().1, 0);
    assert_eq!(overflow.give(2 * STEP_UNITS), Some(START), "the whole tail");
    assert_eq!(overflow.give(1), None);
    let mut small = Overflow::new(START, STEP / 2);
    assert_eq!(
        small.give(STEP_UNITS / 2),
        Some(START),
        "a tail shorter than a step"
    );
    assert_eq!(small.bytes().0, STEP / 2);
}

/// Units come back as the game frees them, in parts or several blocks as
/// one, a unit freed twice counted once, and are given again; the next
/// search starts after the last block and comes round to the start.
#[test]
fn units_freed_are_given_again() {
    let mut overflow = Overflow::new(START, STEP);
    let first = overflow.give(4).unwrap();
    let second = overflow.give(4).unwrap();
    assert_eq!(second, first + 4 * UNIT);
    assert!(overflow.take_back(first + UNIT, 1), "a part of a block");
    assert_eq!(overflow.bytes().1, 7 * UNIT);
    assert_eq!(
        overflow.give(1),
        Some(second + 4 * UNIT),
        "after the last block first"
    );
    assert!(overflow.take_back(first, 8), "two blocks as one");
    assert!(overflow.take_back(first, 8), "freed twice");
    assert_eq!(overflow.bytes().1, UNIT, "counted once");
    let rest = STEP_UNITS - 9;
    assert_eq!(
        overflow.give(rest),
        Some(second + 5 * UNIT),
        "to the tail's end"
    );
    assert_eq!(overflow.give(8), Some(first), "round to the start");
    assert_eq!(overflow.bytes().2, STEP, "the most in use");
}

/// A block outside the open part is no block of the overflow's, and a
/// free past the open part's end takes back what lies inside it.
#[test]
fn the_overflow_takes_back_only_its_own() {
    let mut overflow = Overflow::new(START, 2 * STEP);
    assert!(!overflow.take_back(START, 1), "nothing open yet");
    let block = overflow.give(STEP_UNITS).unwrap();
    for stranger in [START - UNIT, START + STEP, 0, usize::MAX] {
        assert!(!overflow.take_back(stranger, 1), "{stranger:#x}");
    }
    assert!(overflow.take_back(block + (STEP_UNITS - 2) * UNIT, 100));
    assert_eq!(overflow.bytes().1, (STEP_UNITS - 2) * UNIT);
}

/// The tail starts at the last arena's end by the game's record, only
/// where the reservation holding it ends the tail's bytes after it, on a
/// page.
#[test]
fn the_tail_starts_where_the_last_arena_ends() {
    let (first, last, bytes) = (0xE00_0000, 0xE80_0000, 0x330_0000);
    let start = last + bytes;
    let held = |end: usize| Some((first, end - first));
    assert_eq!(tail_start(last, bytes, held(start + TAIL)), Some(start));
    let cases = [
        ("regions not made", 0, 0, Some((0, TAIL))),
        ("no reservation holds it", last, bytes, None),
        ("a reservation of the arena alone", last, bytes, held(start)),
        (
            "a tail of another size",
            last,
            bytes,
            held(start + TAIL + PAGE),
        ),
        (
            "an end inside a page",
            last,
            bytes + 0x1000,
            held(start + 0x1000 + TAIL),
        ),
    ];
    for (name, last, bytes, reservation) in cases {
        assert_eq!(tail_start(last, bytes, reservation), None, "{name}");
    }
}

/// The free counts the units of a block's bytes rounded up to its unit, as
/// the game's own code does, and none for none.
#[test]
fn the_free_counts_units_as_the_game_does() {
    assert_eq!(units_freed(16, 16), Some(1));
    assert_eq!(units_freed(17, 16), Some(2));
    assert_eq!(units_freed(1, 16), Some(1));
    assert_eq!(units_freed(100, 64), Some(8));
    assert_eq!(units_freed(0, 16), None);
    assert_eq!(units_freed(usize::MAX, 16), None);
}

/// The stub keeps the registers the game's path needs in its frame, asks
/// for the units in `rdx`, and either returns to the allocator's end with
/// `rcx` back or restores every register but `r8`, runs the covered
/// instructions and returns past the call.
#[test]
fn the_stub_gives_the_block_or_goes_back_to_the_games_path() {
    let (give, given) = (0x1111_2222_3333, 0x4444_5555_6666);
    let instructions = decoded(&give_code(give, given), 0);
    let codes: Vec<Code> = instructions.iter().map(Instruction::code).collect();
    let mut wanted = vec![Code::Sub_rm64_imm8];
    wanted.extend([Code::Mov_rm64_r64; 7]);
    wanted.extend([
        Code::Mov_rm64_r64,
        Code::Mov_r64_imm64,
        Code::Call_rm64,
        Code::Test_rm64_r64,
        Code::Je_rel8_64,
        Code::Mov_r64_rm64,
        Code::Mov_r64_imm64,
        Code::Mov_rm64_r64,
        Code::Add_rm64_imm8,
        Code::Retnq,
    ]);
    wanted.extend([Code::Mov_r64_rm64; 6]);
    wanted.extend([
        Code::Mov_r32_imm32,
        Code::Mov_rm32_r32,
        Code::Add_rm64_imm8,
        Code::Retnq,
    ]);
    assert_eq!(codes, wanted);
    let kept: Vec<(Register, u64)> = instructions[1..8]
        .iter()
        .map(|keep| (keep.op1_register(), keep.memory_displacement64()))
        .collect();
    let registers = [
        Register::RAX,
        Register::RCX,
        Register::RDX,
        Register::R8,
        Register::R9,
        Register::R10,
        Register::R11,
    ];
    assert_eq!(
        kept,
        registers
            .into_iter()
            .zip((0x20..).step_by(8))
            .collect::<Vec<_>>()
    );
    assert_eq!(instructions[0].immediate8(), 0x58);
    assert_eq!(instructions[9].immediate64(), give);
    assert_eq!(instructions[14].immediate64(), given);
    assert_eq!(
        instructions[15].memory_displacement64(),
        0x58,
        "the return address"
    );
    assert_eq!(instructions[12].near_branch_target(), instructions[18].ip());
    let restored: Vec<(Register, u64)> = instructions[18..24]
        .iter()
        .map(|restore| (restore.op0_register(), restore.memory_displacement64()))
        .collect();
    let back: Vec<(Register, u64)> = kept
        .into_iter()
        .filter(|&(register, _)| register != Register::R8)
        .collect();
    assert_eq!(restored, back);
    let covered = decoded(&NO_RUN_CODE, 0);
    assert_eq!(instructions[24].op0_register(), covered[0].op0_register());
    assert_eq!(instructions[25].op0_register(), covered[1].op0_register());
}

/// The call at the allocator's no-room path reaches the stub and leaves
/// `nop`s up to the path's next instruction; the jump where every unit is
/// used lands on that path.
#[test]
fn the_allocators_paths_reach_the_stub() {
    let site = 0x1_400F_A018;
    let code = no_run_call(site, site + 0x2000).unwrap();
    let instructions = decoded(&code, site);
    assert_eq!(instructions[0].code(), Code::Call_rel32_64);
    assert_eq!(instructions[0].near_branch_target(), site + 0x2000);
    assert!(instructions[1..].iter().all(|nop| nop.code() == Code::Nopd));
    assert_eq!(code.len(), NO_RUN_CODE.len());
    let jump = decoded(&TO_NO_RUN, u64::try_from(ALL_USED).unwrap());
    assert_eq!(jump[0].code(), Code::Jmp_rel8_64);
    assert_eq!(jump[0].near_branch_target(), u64::try_from(NO_RUN).unwrap());
    assert_eq!(TO_NO_RUN.len(), ALL_USED_CODE.len());
    assert_eq!(no_run_call(0, 1 << 40), None, "out of reach");
}

/// The stub in the last arena's store stores its size as the game does,
/// past the call's return address, and adds the tail to it; the
/// reservation's part for the last arena reads that argument, the call is
/// the reservation's, the record after it reads `xmm6`, and the free's
/// offset is taken from the heap's first byte.
#[test]
fn the_sites_name_what_the_overflow_reads() {
    let instructions = decoded(&argument_code(), 0);
    let codes: Vec<Code> = instructions.iter().map(Instruction::code).collect();
    assert_eq!(
        codes,
        [
            Code::VEX_Vpextrq_rm64_xmm_imm8,
            Code::Add_rm64_imm32,
            Code::Retnq
        ]
    );
    let store = &ARGUMENT_CODE[LAST_SIZE_FROM..LAST_SIZE_FROM + LAST_SIZE];
    let game = decoded(store, 0);
    assert_eq!(game.len(), 1);
    assert_eq!(game[0].code(), instructions[0].code());
    assert_eq!(game[0].op1_register(), Register::XMM6);
    assert_eq!(game[0].immediate8(), instructions[0].immediate8());
    assert_eq!(game[0].memory_base(), Register::RSP);
    assert_eq!(instructions[0].memory_base(), Register::RSP);
    assert_eq!(
        instructions[0].memory_displacement64(),
        game[0].memory_displacement64() + 8
    );
    assert_eq!(instructions[1].memory_base(), Register::RSP);
    assert_eq!(
        instructions[1].memory_displacement64(),
        instructions[0].memory_displacement64()
    );
    assert_eq!(
        instructions[1].immediate32to64(),
        i64::try_from(TAIL).unwrap()
    );
    let part = decoded(&LAST_PART_CODE, u64::try_from(LAST_PART).unwrap());
    assert_eq!(part[0].memory_base(), Register::RBP);
    assert_eq!(
        part[0].memory_displacement64(),
        0x80,
        "the last arena's size on the stack"
    );
    let call = decoded(&ARGUMENT_CODE, u64::try_from(ARGUMENT).unwrap());
    let reserve_function = 0x1E8_6440;
    assert_eq!(call.last().unwrap().near_branch_target(), reserve_function);
    const { assert!(RESERVE > 0x1E8_6440 && RESERVE < 0x1E8_6480) };
    assert_eq!(named(&RECORD_CODE, RECORD), ARENA_SIZES);
    assert_eq!(LAST_ARENA_BYTES, ARENA_SIZES + 8);
    assert_eq!(named(&FREE_CODE[24..], FREE + 24), HEAP_START);
    assert_eq!(GIVEN_CODE.last(), Some(&0xC3));
}

/// Where `RAVANA_GAME_DIR` names the game's folder, its executable holds
/// every site as the overflow expects it.
#[test]
fn the_games_executable_holds_the_overflows_sites() {
    let Some(game) = crate::tests::game_executable() else {
        return;
    };
    for (offset, code) in [
        (ARGUMENT, ARGUMENT_CODE.as_slice()),
        (RECORD, RECORD_CODE.as_slice()),
        (RESERVE, RESERVE_CODE.as_slice()),
        (LAST_PART, LAST_PART_CODE.as_slice()),
        (NO_RUN, NO_RUN_CODE.as_slice()),
        (ALL_USED, ALL_USED_CODE.as_slice()),
        (GIVEN, GIVEN_CODE.as_slice()),
        (FREE, FREE_CODE.as_slice()),
    ] {
        assert_eq!(
            crate::tests::image_bytes(&game, u32::try_from(offset).unwrap(), code.len()),
            Some(code.to_vec()),
            "{offset:#x}"
        );
    }
}
