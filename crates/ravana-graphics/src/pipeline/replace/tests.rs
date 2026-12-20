//! Which replacement a program gets: the folder's first, whatever the
//! switch says; the built-in one only with the switch on and on a host of
//! the view heap it was written for, the variant the translator's switches
//! ask for in its place; and a built-in one written against another
//! interface leaving the translation in place.

use ravana_programs::container::Tag;
use ravana_programs::dxil::container::{Kind, Validation, build, program, validation};
use ravana_programs::emit::binding::{UserWord, WordKind};
use ravana_programs::emit::program::Finished;
use ravana_programs::emit::switches::LadderSwitches;
use ravana_programs::emit::translate::{HostProgram, Options};
use ravana_programs::lower::options::{HostFacts, LowerSwitches};
use ravana_programs::replace::{CLASS_LISTS, NULL_SLOT, PAIRS_OFF, Replacement, TITLE_SLOTS, read};

use super::{BuiltIns, Found, chosen, fitted};

/// Bitcode the checks never read: a replacement's.
const BITCODE: [u8; 8] = *b"BC\xC0\xDE\0\0\0\0";

/// Bitcode the checks never read: a translation's.
const TRANSLATED: [u8; 8] = *b"BC\xC0\xDE\x01\0\0\0";

/// The short hash the tests replace.
const SHORT: &str = "0123456789abcdef";

/// A compute program's container running 32 threads, binding nothing and
/// holding `bitcode`.
fn container(bitcode: &[u8]) -> Vec<u8> {
    let psv = validation(&Validation {
        kind: Kind::Compute,
        threads: [32, 1, 1],
        wave_size: Some(32),
        resources: &[],
        inputs: &[],
        outputs: &[],
        primitives: &[],
        writes_special: false,
        sample_frequency: false,
        mesh: None,
        geometry: None,
    });
    let code = program(Kind::Compute, bitcode);
    build(&[(Tag::PSV0, psv.as_slice()), (Tag::DXIL, code.as_slice())])
}

/// A replacement of [`SHORT`] from `from`, written against `interface`.
fn replacement(from: &str, interface: Option<String>) -> Replacement {
    replacement_of(SHORT, from, interface)
}

/// A replacement of `short` from `from`, written against `interface`.
fn replacement_of(short: &str, from: &str, interface: Option<String>) -> Replacement {
    let (_, mut made) = read(
        &format!("{short}.compute.dxil"),
        container(&BITCODE),
        from.to_owned(),
    )
    .unwrap();
    made.interface = interface;
    made
}

/// The replacements `made` by key.
fn found(made: Option<Replacement>) -> Found {
    made.into_iter()
        .map(|replacement| ((SHORT.to_owned(), "compute"), replacement))
        .collect()
}

/// The built-in replacements `made` by key, each plain.
fn plain(made: Found) -> BuiltIns {
    made.into_iter()
        .map(|(key, made)| ((key, None), made))
        .collect()
}

/// A translation running 32 threads and reading one table's word.
fn translation() -> HostProgram {
    HostProgram {
        kind: Kind::Compute,
        finished: Finished {
            container: container(&TRANSLATED),
            user_dwords: 4,
            samplers: 0,
            comparisons: 0,
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            structures: Vec::new(),
            copies: Vec::new(),
            wave_size: Some(32),
            inexact: vec!["a form"],
            ordered: Vec::new(),
        },
        user_words: vec![UserWord {
            index: 0,
            slot: 0,
            kind: WordKind::Table,
            dword: 0,
        }],
        sampler_words: Vec::new(),
        static_samplers: Vec::new(),
        views: Vec::new(),
        structures: Vec::new(),
        lift: None,
        listed: Vec::new(),
        list_reads: Some(Vec::new()),
        record_reads: Vec::new(),
        image_reads: Vec::new(),
        effects: None,
    }
}

/// The folder's replacement comes first, switch on or off and on any
/// host; a built-in one is taken only with the switch on and on a host of
/// a million views without raw twins; a stage the replacements do not know
/// gets none.
#[test]
fn replacements_are_chosen_by_switch_and_heap() {
    let told = |host| Options {
        host,
        switches: LowerSwitches::default(),
        ladder: LadderSwitches::default(),
    };
    let capped = told(HostFacts {
        null_slot: NULL_SLOT,
        title_slots: TITLE_SLOTS,
        ..HostFacts::default()
    });
    let larger = told(HostFacts {
        null_slot: (1 << 21) - 1,
        ..HostFacts::default()
    });
    let none = Found::new();
    let folder = found(Some(replacement("a folder", None)));
    let built_in = plain(found(Some(replacement("built in", None))));
    let from = |options: &Options, on: bool, folder: &Found| {
        chosen(("compute", SHORT), options, on, folder, &built_in)
            .map(|replacement| replacement.from.clone())
    };
    assert_eq!(from(&capped, true, &folder).as_deref(), Some("a folder"));
    assert_eq!(from(&capped, false, &folder).as_deref(), Some("a folder"));
    assert_eq!(from(&larger, true, &folder).as_deref(), Some("a folder"));
    assert_eq!(from(&capped, true, &none).as_deref(), Some("built in"));
    assert_eq!(from(&capped, false, &none), None);
    assert_eq!(from(&larger, true, &none), None);
    assert!(chosen(("hull", SHORT), &capped, true, &folder, &built_in).is_none());
}

/// A replacement written against the interface the translation declares
/// takes its code's place, the translation's forms no longer said of it;
/// one written against another leaves the translation as it is.
#[test]
fn replacements_take_only_the_translation_they_were_written_against() {
    let program = translation();
    let meets = replacement("built in", Some(program.interface()));
    let replaced = fitted("compute", SHORT, program.clone(), &meets);
    assert_eq!(replaced.finished.container, meets.container);
    assert_eq!(replaced.finished.inexact, [] as [&str; 0]);
    let mut moved = translation();
    moved.user_words[0].index = 1;
    let kept = fitted("compute", SHORT, moved.clone(), &meets);
    assert_eq!(kept, moved);
}

/// While the sun shadow's paired pixels are off, the class lists take the
/// built-in variant of their define, with them on the plain replacement;
/// the folder's comes first either way, and a variant the build lacks
/// leaves the translation in place.
#[test]
fn the_class_lists_take_their_variant_while_pairs_are_off() {
    let capped = Options {
        host: HostFacts {
            null_slot: NULL_SLOT,
            title_slots: TITLE_SLOTS,
            ..HostFacts::default()
        },
        switches: LowerSwitches::default(),
        ladder: LadderSwitches::default(),
    };
    let off = Options {
        switches: LowerSwitches {
            shadow_pairs_off: true,
            ..LowerSwitches::default()
        },
        ..capped
    };
    let key = (CLASS_LISTS.to_owned(), "compute");
    let plain_one = replacement_of(CLASS_LISTS, "built in", None);
    let variant = replacement_of(CLASS_LISTS, "built in, variant", None);
    let both: BuiltIns = [
        ((key.clone(), None), plain_one.clone()),
        ((key.clone(), Some(PAIRS_OFF)), variant),
    ]
    .into_iter()
    .collect();
    let none = Found::new();
    let from = |options: &Options, folder: &Found, built_in: &BuiltIns| {
        chosen(("compute", CLASS_LISTS), options, true, folder, built_in)
            .map(|replacement| replacement.from.clone())
    };
    assert_eq!(from(&capped, &none, &both).as_deref(), Some("built in"));
    assert_eq!(
        from(&off, &none, &both).as_deref(),
        Some("built in, variant")
    );
    let folder: Found = [(key.clone(), replacement_of(CLASS_LISTS, "a folder", None))]
        .into_iter()
        .collect();
    assert_eq!(from(&off, &folder, &both).as_deref(), Some("a folder"));
    let lacking: BuiltIns = [((key, None), plain_one)].into_iter().collect();
    assert_eq!(from(&off, &none, &lacking), None);
    assert_eq!(from(&capped, &none, &lacking).as_deref(), Some("built in"));
}
