//! Spec 09 3.18's pipelines left out by choice: the FNV-1a 64 of a name,
//! names found after `CS_`, in the container and in the windows kept of
//! it, the short hashes a list gives, the first reason that applies to a
//! pipeline's stages, those an AMD card leaves out, and the defaults with
//! the mist pass's switch on and at 0.

use std::collections::HashSet;

use super::{
    AMD_DEFAULT, Again, DEFAULT, GLASS_PREPASS, HEAP_RELOCATION, LISTED, MIST, NAME_WINDOW, Named,
    Rules, WITHOUT_MIST, amd_defaults, defaults, fnv1a, glass_built, listed, listed_reason,
    name_windows, named_in, names,
};
use crate::pipeline::{Shader, intern};

/// The rules leaving out `listed`, resolves and probe rays named `resolve`
/// and `rays`, kept as `keep` says.
fn rules(listed: &[&str], keep: (bool, bool), resolve: &[u8], rays: &[u8]) -> Rules {
    let named = |name: &[u8]| Named {
        length: name.len(),
        hash: fnv1a(name),
    };
    Rules {
        listed: listed.iter().map(|&short| short.to_owned()).collect(),
        amd_listed: AMD_DEFAULT.iter().map(|&short| short.to_owned()).collect(),
        keep_resolves: keep.0,
        keep_probe_rays: keep.1,
        resolve: named(resolve),
        probe_rays: named(rays),
        again: Again::default(),
    }
}

/// FNV-1a 64 as its offset basis and prime give it.
#[test]
fn hashes_names() {
    assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
}

/// A name is found from any `CS_` whose bytes of its length hash to it,
/// not at another length nor cut short by the container's end.
#[test]
fn finds_names_after_cs() {
    let container = b"..CS_Other\0..CS_Wanted_Name\0";
    let wanted = Named {
        length: 14,
        hash: fnv1a(b"CS_Wanted_Name"),
    };
    assert!(names(container, wanted));
    assert!(!names(
        container,
        Named {
            length: 13,
            ..wanted
        }
    ));
    assert!(!names(&container[..20], wanted));
    assert!(!names(b"no such program", wanted));
}

/// The name windows kept of a container find each name as the container
/// does: the wanted one at its length, not at another, not where the
/// container cut it short, and nothing in bytes without `CS_`.
#[test]
fn name_windows_find_names_as_the_container_does() {
    let container = b"..CS_Other\0..CS_Wanted_Name\0";
    let wanted = Named {
        length: 14,
        hash: fnv1a(b"CS_Wanted_Name"),
    };
    let shorter = Named {
        length: 13,
        ..wanted
    };
    let windows = name_windows(container);
    assert_eq!(windows.len(), 2);
    assert!(named_in(&windows, wanted));
    assert!(!named_in(&windows, shorter));
    assert!(!named_in(&name_windows(&container[..20]), wanted));
    assert_eq!(name_windows(b"no such program"), Vec::<Box<[u8]>>::new());
    let long = [b"CS_".as_slice(), &[b'x'; 100]].concat();
    assert_eq!(name_windows(&long)[0].len(), NAME_WINDOW);
}

/// A list keeps 16 hex digits an entry, trimmed and lowercased, and drops
/// the rest, `none` among them.
#[test]
fn lists_short_hashes() {
    assert_eq!(
        listed(" 02384A60FDA6F2D0 , none, 731a39171b568298,xyz,0123"),
        HashSet::from([
            String::from("02384a60fda6f2d0"),
            String::from("731a39171b568298")
        ])
    );
    assert!(listed("").is_empty());
}

/// A stage the list names leaves its pipeline out first; a compute stage
/// naming the hit resolve does unless resolves are kept, and the probes'
/// rays only when they are not; other pipelines are made.
#[test]
fn leaves_out_by_the_first_reason() {
    let vertex = intern("vertex", b"a vertex program for the left-out test");
    let resolve = intern("compute", b"..CS_Test_Resolve\0 left-out test");
    let rays = intern("compute", b"..CS_Test_Rays\0 left-out test");
    let plain = rules(&[], (false, true), b"CS_Test_Resolve", b"CS_Test_Rays");
    assert_eq!(plain.reason(std::slice::from_ref(&vertex), false), None);
    assert!(
        plain
            .reason(std::slice::from_ref(&resolve), false)
            .unwrap()
            .contains("resolve")
    );
    assert_eq!(plain.reason(std::slice::from_ref(&rays), false), None);
    let named = rules(
        &[vertex.short.as_str()],
        (true, false),
        b"CS_Test_Resolve",
        b"CS_Test_Rays",
    );
    assert!(
        named
            .reason(&[vertex], false)
            .unwrap()
            .contains("RAVANA_LEAVE_OUT")
    );
    assert_eq!(named.reason(&[resolve], false), None);
    assert!(named.reason(&[rays], false).unwrap().contains("probes"));
}

/// The breakable glass's depth prepass is left out by default on an AMD
/// card alone, and made where a run-again list names it or every listed
/// program; any other card makes it.
#[test]
fn an_amd_card_leaves_out_the_glass_prepass() {
    let glass = std::sync::Arc::new(Shader::new("pixel", GLASS_PREPASS.to_owned(), &[]));
    let other = intern("pixel", b"another pixel program for the AMD left-out test");
    let amd = rules(&[], (true, true), b"CS_Test_Resolve", b"CS_Test_Rays");
    assert!(
        amd.reason(std::slice::from_ref(&glass), true)
            .unwrap()
            .contains("RAVANA_AMD_LEAVE_OUT")
    );
    assert_eq!(amd.reason(std::slice::from_ref(&glass), false), None);
    assert_eq!(amd.reason(std::slice::from_ref(&other), true), None);
    let again = Rules {
        again: Again::of(GLASS_PREPASS),
        ..amd.clone()
    };
    assert_eq!(again.reason(std::slice::from_ref(&glass), true), None);
    let every = Rules {
        again: Again::of("listed"),
        ..amd
    };
    assert_eq!(every.reason(&[glass], true), None);
}

/// Where the workarounds for AMD's own driver do not apply, as under the
/// compatibility layer, and on an RDNA 3 card with `RAVANA_AMD_RDNA3_GLASS`
/// on, an AMD card makes the glass prepass by default; where they apply on
/// another generation, or with the switch off, it leaves it out.
#[test]
fn the_glass_prepass_is_made_without_amds_own_driver() {
    assert_eq!(amd_defaults(true, false), &AMD_DEFAULT[..]);
    assert_eq!(amd_defaults(false, false), [""; 0]);
    assert_eq!(amd_defaults(true, true), [""; 0]);
    assert!(glass_built(3, true));
    assert!(!glass_built(3, false));
    assert!(!glass_built(2, true));
    assert!(!glass_built(4, true));
    assert!(!glass_built(0, true));
    let glass = std::sync::Arc::new(Shader::new("pixel", GLASS_PREPASS.to_owned(), &[]));
    let own = rules(&[], (true, true), b"CS_Test_Resolve", b"CS_Test_Rays");
    let layered = Rules {
        amd_listed: amd_defaults(false, false)
            .iter()
            .map(|&short| short.to_owned())
            .collect(),
        ..own.clone()
    };
    assert!(own.reason(std::slice::from_ref(&glass), true).is_some());
    assert_eq!(layered.reason(&[glass], true), None);
}

/// The sets and short hashes a run-again list gives: the heap compaction
/// and mist passes by name, the mist pass by its old name too, every
/// listed program, the resolves, the probes' rays, all of them with `all`,
/// other words left out.
#[test]
fn reads_what_runs_again() {
    let again = Again::of(" heap-relocation, MIST ,0123456789abcdef, resolves, more");
    assert_eq!(
        again.programs,
        HashSet::from([
            String::from("02384a60fda6f2d0"),
            String::from("731a39171b568298"),
            String::from("0123456789abcdef")
        ])
    );
    assert_eq!(
        Again::of("heat-haze").programs,
        HashSet::from([String::from(MIST)])
    );
    assert!(again.resolves && !again.listed && !again.probe_rays);
    let all = Again::of("all");
    assert!(all.listed && all.resolves && all.probe_rays && all.programs.is_empty());
    assert_eq!(Again::of(""), Again::default());
}

/// A program run again by its hash is made whatever names it, the rest
/// left out as before; run again as a set, every listed program, every
/// resolve or the probes' rays are made.
#[test]
fn runs_programs_again() {
    let listed_one = intern("compute", b"a program the list names, run-again test");
    let listed_two = intern("compute", b"another program the list names, run-again test");
    let resolve = intern("compute", b"..CS_Again_Resolve\0 run-again test");
    let rays = intern("compute", b"..CS_Again_Rays\0 run-again test");
    let mut rules = rules(
        &[listed_one.short.as_str(), listed_two.short.as_str()],
        (false, false),
        b"CS_Again_Resolve",
        b"CS_Again_Rays",
    );
    rules.again = Again::of(&listed_one.short);
    assert_eq!(rules.reason(std::slice::from_ref(&listed_one), false), None);
    assert!(
        rules
            .reason(std::slice::from_ref(&listed_two), false)
            .is_some()
    );
    rules.again = Again::of(&resolve.short);
    assert_eq!(rules.reason(std::slice::from_ref(&resolve), false), None);
    rules.again = Again::of("listed");
    assert_eq!(rules.reason(std::slice::from_ref(&listed_two), false), None);
    assert!(
        rules
            .reason(std::slice::from_ref(&resolve), false)
            .is_some()
    );
    rules.again = Again::of("resolves,probe-rays");
    assert_eq!(rules.reason(std::slice::from_ref(&resolve), false), None);
    assert_eq!(rules.reason(std::slice::from_ref(&rays), false), None);
    assert!(
        rules
            .reason(std::slice::from_ref(&listed_one), false)
            .is_some()
    );
    rules.again = Again::of("all");
    for stage in [&listed_one, &listed_two, &resolve, &rays] {
        assert_eq!(rules.reason(std::slice::from_ref(stage), false), None);
    }
}

/// The heap compaction and mist passes give reasons that name them, so the
/// warm can say what it left out; any other program the list names gives
/// the list's own reason.
#[test]
fn the_default_passes_name_themselves() {
    assert!(listed_reason(HEAP_RELOCATION).starts_with("the heap compaction pass"));
    assert!(listed_reason(MIST).starts_with("the mist pass"));
    assert_eq!(listed_reason("0123456789abcdef"), LISTED);
}

/// The mist pass is made by default and left out only with its switch at
/// 0, beside the heap compaction pass, which stays left out either way;
/// under the defaults a pipeline of the mist pass is made and one of the
/// heap compaction pass is not.
#[test]
fn the_mist_pass_runs_unless_its_switch_is_0() {
    assert_eq!(defaults(true), DEFAULT.as_slice());
    assert_eq!(defaults(true), [HEAP_RELOCATION].as_slice());
    assert_eq!(defaults(false), WITHOUT_MIST.as_slice());
    assert_eq!(defaults(false), [HEAP_RELOCATION, MIST].as_slice());
    let mist = std::sync::Arc::new(Shader::new("compute", MIST.to_owned(), &[]));
    let heap = std::sync::Arc::new(Shader::new("compute", HEAP_RELOCATION.to_owned(), &[]));
    let chosen = |runs| {
        rules(
            defaults(runs),
            (true, true),
            b"CS_Test_Resolve",
            b"CS_Test_Rays",
        )
    };
    let on = chosen(true);
    assert_eq!(on.reason(std::slice::from_ref(&mist), false), None);
    assert!(
        on.reason(std::slice::from_ref(&heap), false)
            .unwrap()
            .starts_with("the heap compaction pass")
    );
    let off = chosen(false);
    assert!(
        off.reason(std::slice::from_ref(&mist), false)
            .unwrap()
            .starts_with("the mist pass")
    );
    let again = Rules {
        again: Again::of("mist"),
        ..off
    };
    assert_eq!(again.reason(&[mist], false), None);
}
