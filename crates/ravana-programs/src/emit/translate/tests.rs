//! Whole containers translated: the part a program is taken from and the
//! stage taken, the host program made of a compute program's `ACCC` part,
//! the rung of the ladder it is made on, and what a container that is
//! none, or holds no program the translation takes, gives.

use super::{NO_STAGE, Options, TranslateError, translate, translate_ranked};
use crate::ShaderError;
use crate::container::Tag;
use crate::container::tests::build;
use crate::dxil::container::Kind;
use crate::dxil::tests::signed;
use crate::emit::binding::WordKind;
use crate::emit::ladder::Rung;
use crate::encode::{LITERAL, int, mubuf, sop1, sopp, vgpr, vop1, vop2};
use crate::lower::Refusal;
use crate::native::Stage;
use crate::native::tests::{fssm, part};

mod fog_tiles;
mod mist;

/// The root parameter slot of the root view a test program writes.
const SLOT: u8 = 1;

/// The user-data dword the root view's address starts at.
const VIEW_WORD: u8 = 4;

/// The `XDAT` kind of a plain FSSM blob.
const FSSM_BLOB: u32 = 0x0c;

/// The words of a compute program storing 7 at each thread's dword of its
/// root view.
pub(crate) fn storing() -> Vec<u32> {
    let mut words = vec![
        sop1("s_mov_b32", 8, 4),
        sop1("s_mov_b32", 9, 5),
        sop1("s_mov_b32", 10, 193),
        sop1("s_mov_b32", 11, LITERAL),
        0x1101_4FAC,
        vop1("v_mov_b32", 1, int(7)),
        vop2("v_lshlrev_b32", 2, int(2), vgpr(0)),
    ];
    words.extend(mubuf("buffer_store_dword", 1, 2, 8, int(0), 0));
    words.push(sopp("s_endpgm", 0));
    words
}

/// An `ACCC` part's data: the `FSPX` program running `words` in a group of
/// 64 threads, in waves of 32 lanes when `wave32`, reading a root view for
/// writing at user data [`VIEW_WORD`] in root slot [`SLOT`].
pub(crate) fn fspx(words: &[u32], wave32: bool) -> Vec<u8> {
    let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let mut registers = vec![0; 0x1C];
    for (at, count) in [(0x0C, 64_u16), (0x0E, 1), (0x10, 1)] {
        registers[at..at + 2].copy_from_slice(&count.to_le_bytes());
    }
    let flags: u16 = if wave32 { 1 << 4 } else { 0 };
    registers[0x12..0x14].copy_from_slice(&flags.to_le_bytes());
    registers[0x14..0x18].copy_from_slice(&1_u32.to_le_bytes());
    registers[0x18..0x1C].copy_from_slice(&(6_u32 << 1).to_le_bytes());
    let mut metadata = vec![0; 0x18];
    metadata[0..4].copy_from_slice(&0x403_u32.to_le_bytes());
    let dwords = u32::try_from(words.len()).unwrap();
    metadata[8..12].copy_from_slice(&dwords.to_le_bytes());
    let mut record = [0; 32];
    record[0] = 0x41;
    record[4] = 3;
    record[5] = 1;
    record[20] = 4;
    record[21] = VIEW_WORD;
    record[22] = SLOT;
    metadata.extend(record);
    let mut last = [0; 32];
    last[0] = 0x43;
    metadata.extend(last);
    let entries: [(u32, &[u8]); 3] = [(0, &registers), (6, &code), (7, &metadata)];
    let mut out = b"FSPX".to_vec();
    out.extend(1_u32.to_le_bytes());
    out.extend(3_u32.to_le_bytes());
    out.extend(0_u32.to_le_bytes());
    let mut offset = 0x10 + 16 * entries.len();
    for (kind, data) in entries {
        for value in [
            kind,
            u32::try_from(offset).unwrap(),
            u32::try_from(data.len()).unwrap(),
            0,
        ] {
            out.extend(value.to_le_bytes());
        }
        offset += data.len();
    }
    for (_, data) in entries {
        out.extend(data);
    }
    out
}

/// A compute program in a container's `ACCC` part translates to a compute
/// host program the validator takes, reading its root view's address from
/// the user data and writing the view as root UAV 1, needing no wave size.
#[test]
fn translates_a_compute_container() {
    let data = build(&[(Tag::ACCC, &fspx(&storing(), true))]);
    let program = translate(&data, &Options::default()).unwrap();
    assert_eq!(program.kind, Kind::Compute);
    assert_eq!(
        signed(&program.finished.container),
        program.finished.container
    );
    assert_eq!(program.finished.root_uavs, [u32::from(SLOT)]);
    assert_eq!(program.finished.wave_size, None);
    assert!(program.static_samplers.is_empty() && program.views.is_empty());
    assert!(
        program
            .user_words
            .iter()
            .all(|word| word.kind == WordKind::Constants || word.slot == u32::from(SLOT))
    );
}

/// The same program in waves of 64 lanes translates for a host whose waves
/// have 32, needing no wave size, as nothing ties its halves.
#[test]
fn translates_waves_of_64_whose_halves_nothing_ties() {
    let data = build(&[(Tag::ACCC, &fspx(&storing(), false))]);
    let mut options = Options::default();
    options.host.widest_wave = 32;
    let program = translate(&data, &options).unwrap();
    assert_eq!(program.finished.wave_size, None);
}

/// Spec 12 3.4: a program the first emission takes is made on the plain
/// rung of the ladder; bytes that are no container reach no rung.
#[test]
fn ranks_first_emissions_plain() {
    let data = build(&[(Tag::ACCC, &fspx(&storing(), false))]);
    let mut options = Options::default();
    options.host.widest_wave = 32;
    let (program, rung) = translate_ranked(&data, &options);
    assert!(program.is_ok());
    assert_eq!(rung, Some(Rung::Plain));
    assert_eq!(translate_ranked(b"no container", &options).1, None);
}

/// Bytes that are no container, and a container with neither a `DXIL` nor
/// an `ACCC` part, are not translated; a `DXIL` part is taken before an
/// `ACCC` one, so one holding only a geometry program is refused though
/// the `ACCC` part holds a compute program.
#[test]
fn takes_the_program_part_first() {
    let options = Options::default();
    assert_eq!(
        translate(b"not a container at all, just bytes", &options),
        Err(TranslateError::Container(ShaderError::NotContainer))
    );
    let empty = build(&[(Tag::ISG1, &[0; 8])]);
    assert_eq!(
        translate(&empty, &options),
        Err(TranslateError::Container(ShaderError::Malformed(
            "no DXIL part"
        )))
    );
    let geometry = part(&[(FSSM_BLOB, &fssm(&[(Stage::Gs, &[0; 8])]))]);
    let both = build(&[(Tag::DXIL, &geometry), (Tag::ACCC, &fspx(&storing(), true))]);
    assert_eq!(
        translate(&both, &options),
        Err(TranslateError::Refused(Refusal {
            offset: 0,
            reason: NO_STAGE,
        }))
    );
}
