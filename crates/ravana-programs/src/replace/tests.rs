//! Replacements: files named by short hash and stage, containers checked
//! as they are read, a replacement held to what its translation declares,
//! to the group it runs and to the interface it was written against, its
//! code alone taking the translation's place, a program the PC's shader
//! compiler makes read and taken, the built-in ones and their variants
//! each fitting the interface it names, the hosts and digest of the
//! built-in set, and the variant a switch asks for taken in place of its
//! plain one.

use crate::container::Tag;
use crate::dxil::container::{BoundResource, Kind, Validation, build, program, validation};
use crate::emit::binding::{OrderedTable, UserWord, WordKind};
use crate::emit::program::Finished;
use crate::emit::switches::LadderSwitches;
use crate::emit::translate::{HostProgram, Options};
use crate::lower::options::{HostFacts, LowerSwitches};

use super::card::compiled;
use super::{
    BUILT_IN, Bound, CASCADES, CLASS_LISTS, NULL_SLOT, PAIRS_OFF, TITLE_SLOTS, VARIANTS, built_in,
    declared, digest, fits, key, other_group, other_interface, read, read_built_in, read_variant,
    swapped, undeclared, variant,
};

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
        listed: Vec::new(),
        list_reads: Some(vec![(1, 0), (1, 3)]),
        record_reads: Vec::new(),
        image_reads: Vec::new(),
        effects: None,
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
    assert_eq!(made.interface, None);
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
/// code, the list words it reads and the entries it reads through records
/// are no longer said of it, so its lists hold every word.
#[test]
fn replacements_take_the_code_alone() {
    let mut program = translation();
    program.record_reads = vec![(1, 0)];
    program.image_reads = vec![(1, 2)];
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
    assert_eq!(replaced.list_reads, None);
    assert_eq!(replaced.record_reads, []);
    assert_eq!(replaced.image_reads, []);
    let mut expected = program;
    expected.finished.container = bytes;
    expected.finished.inexact.clear();
    expected.list_reads = None;
    expected.record_reads.clear();
    expected.image_reads.clear();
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

/// A replacement written against an interface is taken only for a
/// translation declaring it, which is said otherwise; one naming none is
/// not held to any.
#[test]
fn replacements_meet_the_interface_they_were_written_against() {
    let program = translation();
    let (_, mut replacement) = read(
        "0123456789abcdef.compute.dxil",
        container(Kind::Compute, &[], &[]),
        String::new(),
    )
    .unwrap();
    assert_eq!(other_interface(&program, &replacement), None);
    replacement.interface = Some(program.interface());
    assert_eq!(other_interface(&program, &replacement), None);
    let mut moved = translation();
    moved.user_words[0].index = 4;
    assert_eq!(
        other_interface(&moved, &replacement),
        Some(moved.interface())
    );
}

/// The declarations an interface line gives, as a translation holding
/// them: the dwords of user data, the root views by kind, the structures,
/// the immediate samplers and which of them compare.
fn declared_by(line: &str) -> HostProgram {
    let list = |label: &str| -> Vec<u32> {
        let after = line.split(label).nth(1).unwrap_or_default();
        let inside = after
            .split_once('[')
            .and_then(|(_, rest)| rest.split_once(']'))
            .map_or("", |(inside, _)| inside);
        inside
            .split(',')
            .filter_map(|number| number.trim().parse().ok())
            .collect()
    };
    let user_dwords = line
        .split("space0 ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .and_then(|number| number.parse().ok())
        .unwrap_or(0);
    let sampler_list = line.rsplit_once("samplers ").map_or("", |(_, rest)| rest);
    let samplers = sampler_list
        .strip_prefix("s0 to s")
        .and_then(|rest| rest.split(' ').next())
        .and_then(|last| last.parse::<u32>().ok())
        .map_or(0, |last| last + 1);
    let comparisons = sampler_list
        .split(' ')
        .filter(|word| word.ends_with("/compare") || word.ends_with("/compare]"))
        .filter_map(|word| {
            word.trim_start_matches('[')
                .split(':')
                .next()?
                .parse::<u32>()
                .ok()
        })
        .fold(0_u64, |mask, slot| mask | 1 << slot);
    let mut program = translation();
    program.finished = Finished {
        user_dwords,
        samplers,
        comparisons,
        root_cbvs: list("constant buffers b space1 "),
        root_srvs: list("raw views t space1 "),
        root_uavs: list("raw views u space1 "),
        structures: list("structures t space1 "),
        ordered: Vec::new(),
        ..program.finished
    };
    program
}

/// Every built-in replacement and every variant of one reads, names the
/// interface of the translation it was written against, and binds only
/// what that interface declares; the line read back gives the same
/// declarations.
#[test]
fn built_in_replacements_fit_their_interfaces() {
    let variants = VARIANTS.iter().map(|(_, entry)| entry);
    for entry in BUILT_IN.iter().chain(variants) {
        let (_, replacement) = read_built_in(entry).unwrap();
        assert_eq!(replacement.interface.as_deref(), Some(entry.2));
        let program = declared_by(entry.2);
        assert_eq!(undeclared(&program, &replacement), None, "{}", entry.0);
        assert!(replacement.threads.is_some(), "{}", entry.0);
    }
    let line = translation().interface();
    let read_back = declared_by(&line);
    assert_eq!(read_back.finished.user_dwords, 8);
    assert_eq!(read_back.finished.samplers, 2);
    assert_eq!(read_back.finished.comparisons, 2);
    assert_eq!(read_back.finished.root_srvs, [3, 255]);
    assert_eq!(read_back.finished.root_uavs, [5, 253]);
}

/// The options a host of `host` is told, the switches at their defaults.
fn told(host: HostFacts) -> Options {
    Options {
        host,
        switches: LowerSwitches::default(),
        ladder: LadderSwitches::default(),
    }
}

/// The built-in replacements are taken by a host of a million views
/// keeping its default title slots without raw twins alone, and their
/// digest is that host's alone: 32 hex digits there, none for a host of a
/// larger heap, with raw twins, or whose scratch asked for cuts the title
/// slots elsewhere.
#[test]
fn built_in_replacements_fit_their_heap() {
    let capped = HostFacts {
        null_slot: NULL_SLOT,
        title_slots: TITLE_SLOTS,
        ..HostFacts::default()
    };
    assert!(fits(&capped));
    let whole = HostFacts {
        null_slot: (1 << 21) - 1,
        ..HostFacts::default()
    };
    let twinned = HostFacts {
        raw_twins: 1 << 21,
        ..whole
    };
    let cut = HostFacts {
        title_slots: TITLE_SLOTS - 65_536,
        ..capped
    };
    assert!(!fits(&whole) && !fits(&twinned) && !fits(&cut));
    assert_eq!(digest(&told(whole)), None);
    assert_eq!(digest(&told(twinned)), None);
    assert_eq!(digest(&told(cut)), None);
    let made = digest(&told(capped));
    assert_eq!(made.is_some(), !BUILT_IN.is_empty());
    if let Some(made) = made {
        assert_eq!(made.len(), 32);
        assert!(made.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(digest(&told(capped)), Some(made));
    }
}

/// On an AMD card of the heap the replacements were written for, every
/// built-in replacement is taken but those that read back across a group
/// barrier what other threads wrote, which any other card takes; the
/// digest of what an AMD card takes is its own.
#[test]
fn an_amd_card_leaves_reads_across_barriers_to_translations() {
    let capped = HostFacts {
        null_slot: NULL_SLOT,
        title_slots: TITLE_SLOTS,
        ..HostFacts::default()
    };
    let amd = HostFacts {
        amd: true,
        ..capped
    };
    for &(short, _, _, _) in BUILT_IN.iter().filter(|&&(short, ..)| short != CASCADES) {
        let across = super::READ_ACROSS_BARRIERS.contains(&short);
        assert!(super::takes(&told(capped), short), "{short}");
        assert_eq!(super::takes(&told(amd), short), !across, "{short}");
    }
    assert!(!super::takes(&told(capped), CASCADES));
    let shared = BUILT_IN
        .iter()
        .any(|&(short, _, _, _)| super::READ_ACROSS_BARRIERS.contains(&short));
    if shared {
        assert_ne!(digest(&told(amd)), digest(&told(capped)));
    }
}

/// The sun's tiled cascade shadow renderer takes its built-in replacement
/// only while its switch is on, and is then translated through views as
/// the replacement reads; with the switch off it is translated as every
/// program no replacement is written for, every other built-in
/// replacement is taken as before and the digest is another.
#[test]
fn the_cascade_renderer_is_replaced_while_its_switch_is_on() {
    let heap = told(HostFacts {
        null_slot: NULL_SLOT,
        title_slots: TITLE_SLOTS,
        ..HostFacts::default()
    });
    let capped = Options {
        ladder: LadderSwitches {
            cascade_lanes: true,
            ..heap.ladder
        },
        ..heap
    };
    let off = Options {
        ladder: LadderSwitches {
            cascade_lanes: false,
            ..capped.ladder
        },
        ..capped
    };
    assert!(BUILT_IN.iter().any(|&(short, ..)| short == CASCADES));
    assert!(super::takes(&capped, CASCADES));
    assert!(super::built_in_for(&capped, CASCADES));
    assert!(super::through_views(&capped, CASCADES, false));
    assert!(!super::takes(&off, CASCADES));
    assert!(!super::built_in_for(&off, CASCADES));
    assert!(!super::through_views(&off, CASCADES, true));
    for &(short, _, _, _) in BUILT_IN.iter().filter(|&&(short, ..)| short != CASCADES) {
        assert!(super::takes(&off, short), "{short}");
    }
    assert_ne!(digest(&off), digest(&capped));
}

/// A program a built-in replacement the host takes is written for is told
/// to read its tables' constant buffers through views and its buffers and
/// textures through its tables' lists rather than their records, as the
/// replacements were written against; any other program is told as every
/// program is, records and all, and a host taking no replacement tells the
/// replaced programs alike.
#[test]
fn replaced_programs_are_told_as_the_replacements_were_written() {
    let host = HostFacts {
        null_slot: NULL_SLOT,
        title_slots: TITLE_SLOTS,
        lists_by_address: true,
        buffer_records: true,
        buffer_handles: true,
        image_records: true,
        copies_run: 16_384,
        ..HostFacts::default()
    };
    let capped = told(host);
    assert_eq!(
        super::options_for(&capped, CASCADES, false).host,
        capped.host
    );
    for &(short, ..) in BUILT_IN.iter().filter(|&&(short, ..)| short != CASCADES) {
        let options = super::options_for(&capped, short, false);
        let host = options.host;
        assert!(!host.lists_by_address, "{short}");
        assert!(!host.buffer_records, "{short}");
        assert!(!host.buffer_handles, "{short}");
        assert!(!host.image_records, "{short}");
    }
    let other = super::options_for(&capped, "0123456789abcdef", false);
    assert_eq!(other.host, capped.host);
    let wider = told(HostFacts {
        null_slot: NULL_SLOT + 1,
        ..host
    });
    for &(short, ..) in BUILT_IN {
        assert_eq!(
            super::options_for(&wider, short, false).host,
            wider.host,
            "{short}"
        );
    }
}

/// On an NVIDIA GPU the deferred lighting's tile depth program and the sun
/// shadow's tile classifier read their tables' constants through views
/// unless the switch says not, on any other GPU never; another program only
/// where a built-in replacement it takes is written for it.
#[test]
fn tile_programs_read_through_views_on_nvidia() {
    let nvidia = told(HostFacts {
        nvidia: true,
        ..HostFacts::default()
    });
    let other = told(HostFacts::default());
    for short in ["2f03a2df10503cef", "9991e29feaa26e3e"] {
        assert!(super::through_views(&nvidia, short, true), "{short}");
        assert!(!super::through_views(&nvidia, short, false), "{short}");
        assert!(!super::through_views(&other, short, true), "{short}");
    }
    assert!(!super::through_views(&nvidia, "0123456789abcdef", true));
    for &(short, _, _, _) in BUILT_IN {
        assert_eq!(
            super::through_views(&other, short, false),
            super::built_in_for(&other, short),
            "{short}"
        );
    }
}

/// While the sun shadow's paired pixels are off, a host of the heap the
/// replacements were written for takes the variant of the class lists'
/// replacement its define names, said to come from it, which has the plain
/// one's interface and other code; every other program, and the class
/// lists with the pairs on, take the plain replacement, a host of another
/// heap none; the digest of what the host takes is another.
#[test]
fn the_class_lists_take_their_variant_while_pairs_are_off() {
    let capped = told(HostFacts {
        null_slot: NULL_SLOT,
        title_slots: TITLE_SLOTS,
        ..HostFacts::default()
    });
    let off = Options {
        switches: LowerSwitches {
            shadow_pairs_off: true,
            ..capped.switches
        },
        ..capped
    };
    let plain = BUILT_IN
        .iter()
        .find(|entry| entry.0 == CLASS_LISTS)
        .expect("the class lists have a built-in replacement");
    assert_eq!(VARIANTS.len(), 1);
    assert_eq!(variant(&capped, CLASS_LISTS), None);
    assert_eq!(variant(&off, CLASS_LISTS), Some(PAIRS_OFF));
    assert_eq!(built_in(&capped, CLASS_LISTS, "compute"), Some(plain));
    let taken = built_in(&off, CLASS_LISTS, "compute").unwrap();
    assert_eq!(VARIANTS[0], (PAIRS_OFF, *taken));
    assert_eq!((taken.0, taken.1, taken.2), (plain.0, plain.1, plain.2));
    assert_ne!(taken.3, plain.3);
    let (_, replacement) = read_variant(&VARIANTS[0]).unwrap();
    assert_eq!(replacement.from, format!("built in, {PAIRS_OFF}"));
    assert_eq!(built_in(&off, CLASS_LISTS, "pixel"), None);
    for entry in BUILT_IN
        .iter()
        .filter(|entry| entry.0 != CLASS_LISTS && entry.0 != CASCADES)
    {
        assert_eq!(variant(&off, entry.0), None, "{}", entry.0);
        assert_eq!(built_in(&off, entry.0, entry.1), Some(entry), "{}", entry.0);
    }
    assert_eq!(built_in(&off, CASCADES, "compute"), None);
    let larger = Options {
        host: HostFacts {
            null_slot: (1 << 21) - 1,
            ..HostFacts::default()
        },
        ..off
    };
    assert_eq!(built_in(&larger, CLASS_LISTS, "compute"), None);
    assert_ne!(digest(&off), digest(&capped));
    assert_eq!(digest(&larger), None);
}
