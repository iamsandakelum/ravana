//! Replacements: files named by short hash and stage, containers checked
//! as they are read, a replacement held to what its translation declares,
//! its code alone taking the translation's place, and a program the PC's
//! shader compiler makes read and taken.

use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use ravana_programs::container::Tag;
use ravana_programs::dxil::container::{
    BoundResource, Kind, Validation, build, program, validation,
};
use ravana_programs::emit::binding::{OrderedTable, UserWord, WordKind};
use ravana_programs::emit::program::Finished;
use ravana_programs::emit::translate::HostProgram;

use super::{BUILT_IN, Bound, declared, key, other_group, read, swapped, undeclared};

/// Bitcode the checks never read.
const BITCODE: [u8; 8] = *b"BC\xC0\xDE\0\0\0\0";

/// A translation declaring user data, root views, a structure, two
/// samplers, the second comparing, and an ordered table in space 2.
fn translation() -> HostProgram {
    HostProgram {
        kind: Kind::Compute,
        finished: Finished {
            container: vec![1, 2, 3],
            user_dwords: 8,
            samplers: 2,
            comparisons: 2,
            root_cbvs: vec![2],
            root_srvs: vec![3, 255],
            root_uavs: vec![5, 253],
            structures: vec![248],
            copies: Vec::new(),
            wave_size: Some(32),
            inexact: vec!["a form"],
            ordered: vec![OrderedTable {
                space: 2,
                kind: 2,
                element: 9,
            }],
        },
        user_words: vec![UserWord {
            index: 0,
            slot: 1,
            kind: WordKind::Table,
            dword: 0,
        }],
        sampler_words: vec![
            [0x92, 0x00C0_0000, 0x1450_0000, 0],
            [0x3092, 0x00C0_0000, 0x1850_0000, 0],
        ],
        static_samplers: Vec::new(),
        views: Vec::new(),
        structures: Vec::new(),
        lift: None,
    }
}

/// A resource of `class` at `lower` to `upper` of `space`, of DXIL kind
/// `kind`.
const fn resource(class: u32, space: u32, (lower, upper): (u32, u32), kind: u32) -> BoundResource {
    BoundResource {
        class,
        space,
        lower,
        upper,
        kind,
    }
}

/// The container of a program of `kind` binding `resources`, with the
/// further parts `more`.
fn container(kind: Kind, resources: &[BoundResource], more: &[(Tag, &[u8])]) -> Vec<u8> {
    grouped(kind, [32, 1, 1], resources, more)
}

/// The container of a program of `kind` running `threads` in a group and
/// binding `resources`, with the further parts `more`.
fn grouped(
    kind: Kind,
    threads: [u32; 3],
    resources: &[BoundResource],
    more: &[(Tag, &[u8])],
) -> Vec<u8> {
    let psv = validation(&Validation {
        kind,
        threads,
        wave_size: Some(32),
        resources,
        inputs: &[],
        outputs: &[],
        primitives: &[],
        writes_special: false,
        sample_frequency: false,
        mesh: None,
        geometry: None,
    });
    let code = program(kind, &BITCODE);
    let mut parts: Vec<(Tag, &[u8])> =
        vec![(Tag::PSV0, psv.as_slice()), (Tag::DXIL, code.as_slice())];
    parts.extend_from_slice(more);
    build(&parts)
}

/// A replacement file is named by the 16 lower-case hex digits of a short
/// hash and a stage the replacements know.
#[test]
fn names_are_short_hashes_and_stages() {
    assert_eq!(
        key("191ecaed66eea3b1.compute.dxil"),
        Some((String::from("191ecaed66eea3b1"), "compute", 5))
    );
    assert_eq!(key("c3f65a5eb6b8cbb3.pixel.dxil").map(|key| key.2), Some(0));
    for name in [
        "191ECAED66EEA3B1.compute.dxil",
        "191ecaed66eea3b.compute.dxil",
        "191ecaed66eea3b1.hull.dxil",
        "191ecaed66eea3b1.compute.hlsl",
        "191ecaed66eea3b1.dxil",
    ] {
        assert_eq!(key(name), None, "{name}");
    }
}

/// A container read as a replacement gives what it binds, its digest
/// kept, or set where it did not match; one named for another stage, with
/// a root signature of its own, without validation data or cut short is
/// refused.
#[test]
fn containers_are_read_and_checked() {
    let raw = resource(7, 1, (5, 5), 11);
    let bytes = container(Kind::Compute, &[raw], &[]);
    let ((short, stage), made) = read(
        "0123456789abcdef.compute.dxil",
        bytes.clone(),
        String::from("a test"),
    )
    .unwrap();
    assert_eq!((short.as_str(), stage), ("0123456789abcdef", "compute"));
    assert_eq!(made.container, bytes);
    assert!(!made.digest_set);
    assert_eq!(
        made.bindings,
        [Bound {
            class: 7,
            space: 1,
            lower: 5,
            upper: 5,
            structure: false,
        }]
    );
    let mut unsigned = bytes.clone();
    unsigned[4..20].fill(0);
    let (_, made) = read("0123456789abcdef.compute.dxil", unsigned, String::new()).unwrap();
    assert!(made.digest_set);
    assert_eq!(made.container, bytes);
    assert!(read("0123456789abcdef.pixel.dxil", bytes.clone(), String::new()).is_err());
    let signed = container(Kind::Compute, &[raw], &[(Tag::RTS0, &[0; 24])]);
    assert!(read("0123456789abcdef.compute.dxil", signed, String::new()).is_err());
    let code = program(Kind::Compute, &BITCODE);
    let bare = build(&[(Tag::DXIL, &code)]);
    assert!(read("0123456789abcdef.compute.dxil", bare, String::new()).is_err());
    let cut = bytes[..bytes.len() - 4].to_vec();
    assert!(read("0123456789abcdef.compute.dxil", cut, String::new()).is_err());
}

/// A replacement may bind the user data, the title's root views as raw
/// buffers, the host top levels as structures, the samplers and the
/// ordered views a translation declares, and nothing else.
#[test]
fn replacements_bind_only_what_translations_declare() {
    let program = translation();
    let taken = [
        resource(2, 0, (0, 0), 13),
        resource(2, 1, (2, 2), 13),
        resource(4, 1, (3, 3), 11),
        resource(4, 1, (255, 255), 11),
        resource(7, 1, (5, 5), 11),
        resource(7, 1, (253, 253), 11),
        resource(4, 1, (248, 248), 16),
        resource(1, 0, (0, 1), 14),
        resource(6, 2, (0, u32::MAX), 2),
    ];
    for resource in taken {
        let bound = bound(resource);
        assert!(declared(&program, &bound), "{bound:?}");
    }
    let refused = [
        resource(2, 0, (1, 1), 13),
        resource(2, 1, (4, 4), 13),
        resource(3, 1, (3, 3), 10),
        resource(4, 1, (4, 4), 11),
        resource(4, 1, (3, 3), 16),
        resource(4, 1, (248, 248), 11),
        resource(4, 1, (249, 249), 16),
        resource(6, 1, (5, 5), 10),
        resource(7, 1, (6, 6), 11),
        resource(1, 0, (2, 2), 14),
        resource(4, 1, (3, 400), 11),
        resource(4, 1, (3, u32::MAX), 11),
    ];
    for resource in refused {
        let bound = bound(resource);
        assert!(!declared(&program, &bound), "{bound:?}");
    }
    let mut silent = translation();
    silent.finished.user_dwords = 0;
    assert!(!declared(&silent, &bound(resource(2, 0, (0, 0), 13))));
    assert_eq!(
        program.interface(),
        "user data b0 space0 8 dwords [0:table/1/0]; constant buffers b space1 [2]; raw views t space1 [3,255]; raw views u space1 [5,253]; structures t space1 [248]; ordered views from u0 of spaces [2]; samplers s0 to s1 space0 [0:00000092/00c00000/14500000/00000000 1:00003092/00c00000/18500000/00000000/compare]"
    );
}

/// `resource` as the validation data's reading gives it.
const fn bound(resource: BoundResource) -> Bound {
    Bound {
        class: resource.class,
        space: resource.space,
        lower: resource.lower,
        upper: resource.upper,
        structure: resource.kind == 16,
    }
}

/// A replacement's code takes the translation's place, and nothing else
/// of what the host binds for it changes; the forms of the translation's
/// code are no longer said of it.
#[test]
fn replacements_take_the_code_alone() {
    let program = translation();
    let bytes = container(Kind::Compute, &[resource(7, 1, (5, 5), 11)], &[]);
    let (_, replacement) = read(
        "0123456789abcdef.compute.dxil",
        bytes.clone(),
        String::new(),
    )
    .unwrap();
    assert_eq!(undeclared(&program, &replacement), None);
    let replaced = swapped(program.clone(), &replacement);
    assert_eq!(replaced.finished.container, bytes);
    assert_eq!(replaced.finished.inexact, [] as [&str; 0]);
    let mut expected = program;
    expected.finished.container = bytes;
    expected.finished.inexact.clear();
    assert_eq!(replaced, expected);
    let wider = container(Kind::Compute, &[resource(7, 1, (6, 6), 11)], &[]);
    let (_, wider) = read("0123456789abcdef.compute.dxil", wider, String::new()).unwrap();
    assert_eq!(
        undeclared(&translation(), &wider).map(|bound| bound.lower),
        Some(6)
    );
}

/// A compute program the PC's shader compiler makes for shader model 6.6,
/// reading its user data and writing a raw view, reads as a replacement
/// with those two bindings, which a translation declaring them takes and
/// one without the view refuses. Skipped without the compiler.
#[test]
fn compiled_programs_are_taken() {
    let Some(bytes) = compiled(
        r"
cbuffer UserData : register(b0, space0) { uint4 words[2]; };
RWByteAddressBuffer written : register(u5, space1);
[numthreads(32, 1, 1)]
void main(uint3 thread : SV_DispatchThreadID)
{
    written.Store(thread.x * 4, words[0].x + words[1].y);
}
",
        "cs_6_6",
    ) else {
        return;
    };
    let (_, replacement) = read(
        "0123456789abcdef.compute.dxil",
        bytes.clone(),
        String::new(),
    )
    .unwrap();
    assert!(!replacement.digest_set);
    let mut classes: Vec<(u32, u32, u32)> = replacement
        .bindings
        .iter()
        .map(|bound| (bound.class, bound.space, bound.lower))
        .collect();
    classes.sort_unstable();
    assert_eq!(classes, [(2, 0, 0), (7, 1, 5)]);
    assert_eq!(undeclared(&translation(), &replacement), None);
    let mut without = translation();
    without.finished.root_uavs.clear();
    assert!(undeclared(&without, &replacement).is_some());
}

/// A replacement runs the threads of its translation's group: one
/// running another group is told apart, and a translation or replacement
/// whose validation data gives no group is not held to one.
#[test]
fn replacements_run_their_translations_group() {
    let (_, replacement) = read(
        "0123456789abcdef.compute.dxil",
        container(Kind::Compute, &[], &[]),
        String::new(),
    )
    .unwrap();
    assert_eq!(replacement.threads, Some([32, 1, 1]));
    let mut program = translation();
    program.finished.container = grouped(Kind::Compute, [32, 1, 1], &[], &[]);
    assert_eq!(other_group(&program, &replacement), None);
    program.finished.container = grouped(Kind::Compute, [16, 16, 1], &[], &[]);
    assert_eq!(
        other_group(&program, &replacement),
        Some(([16, 16, 1], [32, 1, 1]))
    );
    program.finished.container = vec![1, 2, 3];
    assert_eq!(other_group(&program, &replacement), None);
}

/// What each built-in replacement was written against: its short hash, the
/// dwords of user data and the immediate samplers its translation
/// declares, those comparing as a mask, and the threads of its group.
const WRITTEN_AGAINST: [(&str, u32, u32, u64, [u32; 3]); 2] = [
    ("a1bf269d5b19f025", 7, 0, 0, [256, 1, 1]),
    ("e4a9f58e3acfcf7b", 9, 1, 0, [64, 1, 1]),
];

/// Every built-in replacement reads, binds only what the translation it
/// was written against declares, user data, its immediate samplers and the
/// heaps, and runs that translation's group; none is built in without its
/// row.
#[test]
fn built_in_replacements_fit_their_translations() {
    for &(short, stage, bytes) in BUILT_IN {
        let &(_, user_dwords, samplers, comparisons, group) = WRITTEN_AGAINST
            .iter()
            .find(|row| row.0 == short)
            .unwrap_or_else(|| panic!("{short}.{stage} is built in with no translation to fit"));
        let (_, replacement) = read(
            &format!("{short}.{stage}.dxil"),
            bytes.to_vec(),
            String::new(),
        )
        .unwrap();
        let mut program = translation();
        program.finished = Finished {
            container: grouped(Kind::Compute, group, &[], &[]),
            user_dwords,
            samplers,
            comparisons,
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            structures: Vec::new(),
            ordered: Vec::new(),
            ..program.finished
        };
        assert_eq!(undeclared(&program, &replacement), None, "{short}");
        assert_eq!(other_group(&program, &replacement), None, "{short}");
        assert_eq!(replacement.threads, Some(group), "{short}");
    }
}

/// The program `source` compiled for `profile` by the PC's shader
/// compiler; none without one.
fn compiled(source: &str, profile: &str) -> Option<Vec<u8>> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let compiler = ravana_d3d::pc_compiler()?;
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder =
        std::env::temp_dir().join(format!("ravana-replace-{}-{number}", std::process::id()));
    std::fs::create_dir_all(&folder).ok()?;
    let input = folder.join("program.hlsl");
    let output = folder.join("program.dxil");
    std::fs::write(&input, source).ok()?;
    let ran = Command::new(compiler)
        .args([
            "-T",
            profile,
            "-E",
            "main",
            "-HV",
            "2021",
            "-O3",
            "-Qstrip_debug",
            "-Fo",
        ])
        .arg(&output)
        .arg(&input)
        .output()
        .ok()?;
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    let program = std::fs::read(&output).ok();
    let _ = std::fs::remove_dir_all(&folder);
    program
}
