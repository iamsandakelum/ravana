//! User data read at rows the driver cannot know: a vertex, pixel or mesh
//! program lowered for an NVIDIA card reads each user word at its row plus
//! the host's zero word, itself read once at its own row in a dword of the
//! layout no title word can take, so its user data grow by none, else past
//! the layout's words, and validates; with the switch off, on another card
//! and in a compute program every row stays the one the code names, the
//! program the same bytes. On WARP and the card such a pixel program and
//! such a mesh program read the words they read before, and with the
//! host's zero set to 1 each reads the row after, as only a row worked out
//! on the card can. Most programs here write through a root view, whose
//! skew, a host word past the layout's words, they read too.

use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use super::card::{
    DESCRIPTOR, LANES, STORED, UAV_VIEW, USER_WORDS, gpus, lane_program, parameter, validated_with,
    viewing,
};
use super::exchange_tests::{PLACE, framed, mesh_program, mesh_signatures, ran_container_given};
use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::pixels::{
    covering_with, pixel_program, pixel_signatures, pixel_words, pixels_ran_given,
    validated_stage_for,
};
use super::{LowerInput, LowerOutput, lower_program};
use crate::dxil::container::Kind;
use crate::dxil::tests::signed;
use crate::emit::binding::{HostWord, WordKind};
use crate::encode::{code, exp, int, mubuf, sopp, vop1};
use crate::native::{self, RootKind};
use crate::prepare::prepare;

/// The first of the four VGPRs the pixel program puts its user words in.
const WORDS: u32 = 8;

/// The VGPR the mesh program holds its user word in.
const HELD: u32 = 13;

/// The SGPR a mesh program finds its second root constant in, its user
/// data starting at s8.
const MESH_SECOND: u32 = 9;

/// The first user word past the layout's own of these programs: four root
/// constants and the root view's two dwords.
const PAST: u32 = 6;

/// The user word the host's zero takes in these programs: the first of the
/// root view's two dwords, which no title word can take.
const HOLE: u32 = 4;

/// What each root constant the draws give holds but the host's words: its
/// index plus this.
const MARK: u32 = 0x100;

/// An NVIDIA card's facts.
fn nvidia() -> HostFacts {
    HostFacts {
        nvidia: true,
        ..HostFacts::default()
    }
}

/// The switches with the rows hidden or not, as `hidden` says.
fn rows(hidden: bool) -> LowerSwitches {
    LowerSwitches {
        user_zero: hidden,
        ..LowerSwitches::default()
    }
}

/// A pixel program storing its four root constants, s0 to s3.
fn reading_pixel() -> native::Program {
    let body: Vec<u32> = (0..4)
        .map(|word| vop1("v_mov_b32", WORDS + word, word))
        .collect();
    pixel_program(&pixel_words(&body, &[WORDS]), false)
}

/// A pixel program exporting its four root constants, s0 to s3, as its
/// colour, its layout those four alone.
fn exporting_pixel() -> native::Program {
    let mut words: Vec<u32> = (0..4)
        .map(|word| vop1("v_mov_b32", WORDS + word, word))
        .collect();
    words.extend(exp(0, 0xF, [8, 9, 10, 11], true, false));
    words.push(sopp("s_endpgm", 0));
    native::Program {
        layout: vec![parameter(RootKind::Constants, 0, 4, 0)],
        bindings: Vec::new(),
        code: code(&words),
        ..reading_pixel()
    }
}

/// A mesh program storing its second root constant at each thread's place,
/// read before its descriptor is built over its root constants' SGPRs.
fn reading_mesh() -> native::Program {
    let store = mubuf("buffer_store_dword", HELD, PLACE, DESCRIPTOR, int(0), 0);
    let words = [vec![vop1("v_mov_b32", HELD, MESH_SECOND)], framed(&store)].concat();
    mesh_program(&words)
}

/// A compute program storing its four root constants, s0 to s3.
fn reading_compute() -> native::Program {
    let body: Vec<u32> = (0..4)
        .map(|word| vop1("v_mov_b32", STORED + word, word))
        .collect();
    viewing(&lane_program(&body, &[STORED], None), UAV_VIEW, LANES)
}

/// `native` lowered with the pixel signatures for `host` with `switches`,
/// tidied.
fn pixel_lowered(
    native: &native::Program,
    host: HostFacts,
    switches: LowerSwitches,
) -> LowerOutput {
    let prepared = prepare(native).unwrap();
    lower_program(&LowerInput {
        program: 0,
        native,
        prepared: &prepared,
        signatures: &pixel_signatures(),
        host,
        switches,
        modes: LowerModes::default(),
    })
    .unwrap()
}

/// The host words `output` reads, by index.
fn host_words(output: &LowerOutput) -> Vec<(u32, HostWord)> {
    output
        .user_data
        .iter()
        .filter_map(|word| match word.kind {
            WordKind::Host(host) => Some((word.index, host)),
            WordKind::Constants | WordKind::Table => None,
        })
        .collect()
}

/// The rows of the reads of constant buffers in `container`, as the SDK
/// compiler lists them, sorted: a row the program works out as none, first,
/// a row the code names as its number; none where the compiler is not
/// there.
fn listed_rows(container: &[u8]) -> Option<Vec<Option<u32>>> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let compiler = ravana_d3d::pc_compiler()?;
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let file =
        std::env::temp_dir().join(format!("ravana-rows-{}-{number}.dxil", std::process::id()));
    std::fs::write(&file, container).unwrap();
    let listed = Command::new(compiler)
        .arg("-dumpbin")
        .arg(&file)
        .output()
        .unwrap();
    std::fs::remove_file(&file).unwrap();
    let text = String::from_utf8_lossy(&listed.stdout);
    let mut rows: Vec<Option<u32>> = text
        .lines()
        .filter(|line| line.contains("call ") && line.contains("@dx.op.cbufferLoadLegacy"))
        .map(|line| {
            let call = &line[line.find("@dx.op.cbufferLoadLegacy").unwrap()..];
            let arguments = &call[call.find('(').unwrap() + 1..call.find(')').unwrap()];
            let row = arguments.rsplit(", ").next().unwrap();
            row.strip_prefix("i32 ").unwrap().parse().ok()
        })
        .collect();
    assert!(!rows.is_empty(), "{text}");
    rows.sort_unstable();
    Some(rows)
}

/// The root constants a draw gives `output`'s program: the host's zero
/// `zero`, its other host words 0, every other place its index plus
/// [`MARK`]; and 0 a row on from each of those other host words, so a
/// program that reads every row a row on, as one hiding its rows does with
/// the zero at 1, still finds its root view where it is.
fn given(output: &LowerOutput, zero: u32) -> [u32; USER_WORDS as usize] {
    let mut words: [u32; USER_WORDS as usize] =
        std::array::from_fn(|index| MARK + u32::try_from(index).unwrap());
    for (index, host) in host_words(output) {
        let at = usize::try_from(index).unwrap();
        words[at] = if host == HostWord::Zero { zero } else { 0 };
        if host != HostWord::Zero
            && let Some(next) = words.get_mut(at + 4)
        {
            *next = 0;
        }
    }
    words
}

/// The hidden rows are an NVIDIA card's vertex, pixel and mesh programs'
/// alone, and its switch takes them away.
#[test]
fn hides_rows_on_nvidia_graphics_stages_only() {
    let other = HostFacts {
        amd: true,
        ..HostFacts::default()
    };
    for (host, kind, hidden, wanted) in [
        (nvidia(), Kind::Pixel, true, true),
        (nvidia(), Kind::Vertex, true, true),
        (nvidia(), Kind::Mesh, true, true),
        (nvidia(), Kind::Compute, true, false),
        (nvidia(), Kind::Pixel, false, false),
        (nvidia(), Kind::Mesh, false, false),
        (other, Kind::Pixel, true, false),
        (other, Kind::Mesh, true, false),
        (HostFacts::default(), Kind::Pixel, true, false),
    ] {
        assert_eq!(
            host.hides_rows(&rows(hidden), kind),
            wanted,
            "{kind:?} nvidia {} amd {} switch {hidden}",
            host.nvidia,
            host.amd
        );
    }
}

/// An NVIDIA card's pixel program takes the host's zero, once, in its root
/// view's first dword, which no title word can take, so its user data are
/// as many dwords as the plain program's; it reads the zero at its own row
/// and every other user word at its row plus it, and validates tidied and
/// untidied: of its reads of user data, the zero's alone names its row.
/// Its quad-mask form reads the mask word so too.
#[test]
fn an_nvidia_pixel_program_hides_its_rows() {
    let native = reading_pixel();
    let hidden = validated_stage_for(&native, &pixel_signatures(), nvidia());
    assert_eq!(
        host_words(&hidden),
        [(HOLE, HostWord::Zero), (PAST, HostWord::RootViewSkew)]
    );
    assert_eq!(hidden.finished.user_dwords, PAST + 1);
    let constants: Vec<u32> = hidden
        .user_data
        .iter()
        .filter(|word| word.kind == WordKind::Constants)
        .map(|word| word.index)
        .collect();
    assert_eq!(constants, [0, 1, 2, 3]);
    if let Some(rows) = listed_rows(&hidden.finished.container) {
        assert_eq!(rows, [None, None, Some(HOLE / 4)]);
    }
    let masked = LowerSwitches {
        quad_mask: Some(0),
        ..rows(true)
    };
    let masked = pixel_lowered(&native, nvidia(), masked);
    assert_eq!(
        signed(&masked.finished.container),
        masked.finished.container
    );
    assert_eq!(
        host_words(&masked),
        [
            (HOLE, HostWord::Zero),
            (PAST, HostWord::QuadMask),
            (PAST + 1, HostWord::RootViewSkew)
        ]
    );
    if let Some(rows) = listed_rows(&masked.finished.container) {
        assert_eq!(rows, [None, None, Some(HOLE / 4)]);
    }
}

/// A layout whose every dword a title word can take leaves the host's zero
/// the first user word past it, its user data a dword more, every other
/// read hidden behind it as before.
#[test]
fn a_layout_without_room_takes_the_zero_past_its_words() {
    let native = exporting_pixel();
    let hidden = validated_stage_for(&native, &pixel_signatures(), nvidia());
    assert_eq!(host_words(&hidden), [(4, HostWord::Zero)]);
    assert_eq!(hidden.finished.user_dwords, 5);
    if let Some(rows) = listed_rows(&hidden.finished.container) {
        assert_eq!(rows, [None, Some(1)]);
    }
    let plain = validated_stage_for(&native, &pixel_signatures(), HostFacts::default());
    assert_eq!(plain.finished.user_dwords, 4);
    if let Some(rows) = listed_rows(&plain.finished.container) {
        assert_eq!(rows, [Some(0)]);
    }
}

/// With the switch off, on another card, and in an NVIDIA card's compute
/// program, the programs take no zero, read every row the code names and
/// are the same bytes as for a card that is no NVIDIA one.
#[test]
fn other_programs_keep_the_rows_their_code_names() {
    let native = reading_pixel();
    let plain = validated_stage_for(&native, &pixel_signatures(), HostFacts::default());
    assert_eq!(host_words(&plain), [(PAST, HostWord::RootViewSkew)]);
    assert_eq!(plain.finished.user_dwords, PAST + 1);
    if let Some(rows) = listed_rows(&plain.finished.container) {
        assert_eq!(rows, [Some(0), Some(PAST / 4)]);
    }
    let switched_off = pixel_lowered(&native, nvidia(), rows(false));
    assert_eq!(
        switched_off,
        pixel_lowered(&native, HostFacts::default(), rows(true))
    );
    assert_eq!(switched_off.finished.container, plain.finished.container);
    let amd = HostFacts {
        amd: true,
        ..HostFacts::default()
    };
    assert_eq!(
        host_words(&pixel_lowered(&native, amd, rows(true))),
        [(PAST, HostWord::RootViewSkew)]
    );
    let compute = reading_compute();
    let on_nvidia = validated_with(&compute, nvidia(), rows(true));
    let elsewhere = validated_with(&compute, HostFacts::default(), rows(true));
    assert!(
        host_words(&on_nvidia)
            .iter()
            .all(|&(_, host)| host != HostWord::Zero)
    );
    assert_eq!(on_nvidia, elsewhere);
}

/// On WARP and the card, an NVIDIA card's pixel program reads the root
/// constants it read before; with the host's zero at 1 it reads the row
/// after, the zero itself and the skew's place among them, while the
/// program for another card reads its row as before.
#[test]
fn hidden_rows_read_the_user_data_on_the_card() {
    let hidden = validated_stage_for(&reading_pixel(), &pixel_signatures(), nvidia());
    let plain = validated_stage_for(&reading_pixel(), &pixel_signatures(), HostFacts::default());
    let vertex = covering_with(&[], Vec::new(), 0);
    let gpus = gpus();
    assert!(!gpus.is_empty());
    for mut gpu in gpus {
        for (output, zero, row) in [
            (&hidden, 0, 0),
            (&plain, 0, 0),
            (&hidden, 1, 1),
            (&plain, 1, 0),
        ] {
            let words = given(output, zero);
            let stored = pixels_ran_given(&mut gpu, (&vertex, output), 1, &words);
            let wanted = &words[row * 4..row * 4 + 4];
            assert!(
                stored.iter().all(|pixel| pixel == wanted),
                "zero {zero}: {:?}, wanted {wanted:?}",
                &stored[..2]
            );
        }
    }
}

/// On WARP and the card, an NVIDIA card's mesh program reads the root
/// constant it read before; with the host's zero at 1, the one a row on.
#[test]
fn a_mesh_program_reads_hidden_rows_on_the_card() {
    let mesh = validated_stage_for(&reading_mesh(), &mesh_signatures(), nvidia());
    assert_eq!(
        host_words(&mesh),
        [(HOLE, HostWord::Zero), (PAST, HostWord::RootViewSkew)]
    );
    if let Some(rows) = listed_rows(&mesh.finished.container) {
        assert_eq!(rows, [None, None, Some(HOLE / 4)]);
    }
    for (zero, read) in [(0, 1), (1, 5)] {
        let words = given(&mesh, zero);
        let wanted = words[read];
        let ran = ran_container_given(&mesh.finished.container, gpus(), &words);
        assert_ne!(ran, Vec::<Vec<u32>>::new());
        for dwords in ran {
            assert!(
                dwords.iter().all(|&dword| dword == wanted),
                "zero {zero}: {:?}, wanted {wanted:#x}",
                &dwords[..4]
            );
        }
    }
}
