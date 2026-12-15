//! Pixel programs on an AMD card: those `RAVANA_AMD_KILLS_LEAVE` names
//! discard a killed lane where its compare decides it, and store on WARP
//! and the card what the plain form stores; a fact decides the last export
//! false where every way of the export's function past it is false; with
//! `RAVANA_AMD_HELPER_LANES=0` a first-lane read asks nothing of which lanes
//! are helpers, and stores what the plain form does.

use super::card::gpus;
use super::kills::falls;
use super::options::{HostFacts, LowerModes, LowerSwitches, Programs};
use super::pixels::{COLUMN, ROW, WIDTH, pixel_program, pixel_signatures, pixel_words, pixels_ran};
use super::{LowerInput, LowerOutput, lower_program};
use crate::dxil::tests::signed;
use crate::emit::switches::lower_switches;
use crate::encode::{int, vgpr, vop1, vop2, vopc};
use crate::front::ir::Value;
use crate::hash::FastMap;
use crate::lanes::bdd::{Atom, Node, Store};
use crate::native;
use crate::prepare::prepare;

/// The key the programs here are lowered as.
const KEY: u64 = 0x0123_4567_89AB_CDEF;

/// The first of the four VGPRs a pixel stores.
const STORED: u32 = 8;

/// The column from which pixels are killed.
const KILLED_FROM: u32 = 10;

/// `native` lowered as the program of key [`KEY`] for `host` with
/// `switches`, the validator taking it.
fn lowered(native: &native::Program, host: HostFacts, switches: LowerSwitches) -> LowerOutput {
    let prepared = prepare(native).unwrap();
    let output = lower_program(&LowerInput {
        program: KEY,
        native,
        prepared: &prepared,
        signatures: &pixel_signatures(),
        host,
        switches,
        modes: LowerModes::default(),
    })
    .unwrap();
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    output
}

/// The switches with `name` set to `text`, the others unset.
fn with(name: &'static str, text: &'static str) -> LowerSwitches {
    lower_switches(|asked| (asked == name).then(|| String::from(text)))
}

/// An AMD card.
fn amd() -> HostFacts {
    HostFacts {
        amd: true,
        ..HostFacts::default()
    }
}

/// A pixel program that kills the pixels of columns 10 and on with a
/// `v_cmpx`, then stores its column and row, 1 and 0 and exports: named by
/// `RAVANA_AMD_KILLS_LEAVE` on an AMD card, by its key or `all`, it
/// discards them at the kill, another translation than the plain one; not
/// named, on another card or with the switch unset, it keeps the plain one.
/// On WARP and the card both forms store the column and row of the pixels
/// left and nothing for those killed.
#[test]
fn named_programs_leave_at_their_kills() {
    let body = [
        vopc("v_cmpx_gt_u32", int(KILLED_FROM), COLUMN),
        vop1("v_mov_b32", STORED, vgpr(COLUMN)),
        vop1("v_mov_b32", STORED + 1, vgpr(ROW)),
        vop1("v_mov_b32", STORED + 2, int(1)),
        vop1("v_mov_b32", STORED + 3, int(0)),
    ];
    let native = pixel_program(&pixel_words(&body, &[STORED]), false);
    let plain = lowered(&native, amd(), LowerSwitches::default());
    let named = lowered(
        &native,
        amd(),
        with("RAVANA_AMD_KILLS_LEAVE", "0123456789abcdef"),
    );
    let every = lowered(&native, amd(), with("RAVANA_AMD_KILLS_LEAVE", "all"));
    assert_ne!(named.finished.container, plain.finished.container);
    assert_eq!(every.finished.container, named.finished.container);
    let other = lowered(
        &native,
        amd(),
        with("RAVANA_AMD_KILLS_LEAVE", "fedcba9876543210"),
    );
    assert_eq!(other.finished.container, plain.finished.container);
    let elsewhere = HostFacts::default();
    assert_eq!(
        lowered(&native, elsewhere, with("RAVANA_AMD_KILLS_LEAVE", "all"))
            .finished
            .container,
        lowered(&native, elsewhere, LowerSwitches::default())
            .finished
            .container
    );
    for mut gpu in gpus() {
        for output in [&plain, &named] {
            for (pixel, got) in (0..).zip(pixels_ran(&mut gpu, output, 1)) {
                let (column, row) = (pixel % WIDTH, pixel / WIDTH);
                let wanted = if column < KILLED_FROM {
                    [column, row, 1, 0]
                } else {
                    [0; 4]
                };
                assert_eq!(got, wanted, "pixel {pixel}");
            }
        }
    }
}

/// A switch's programs: every one with `all` among its entries, else the
/// keys it lists, at most eight; none unset or with no key.
#[test]
fn programs_are_read_from_their_switch() {
    assert!(!Programs::parse(None).holds(KEY));
    assert!(Programs::parse(Some("All")).holds(KEY));
    assert!(Programs::parse(Some("fedcba9876543210, all")).holds(KEY));
    let listed = Programs::parse(Some(" 0123456789abcdef ,fedcba9876543210"));
    assert!(listed.holds(KEY));
    assert!(listed.holds(0xFEDC_BA98_7654_3210));
    assert!(!listed.holds(0));
    assert!(!Programs::parse(Some("none")).holds(KEY));
    assert!(!Programs::parse(Some("0123")).holds(KEY));
}

/// The node of a lane fact named by `value`, made in `store`.
fn fact(store: &mut Store, value: u32) -> Node {
    store.atom(Atom::Lane(Value(value)), 0)
}

/// A fact decides a function false where every way past it is false: of
/// two kills joined, each one's own kill decides it; of either of two
/// facts, neither alone does; and a fact a function does not test decides
/// it only where it is false already.
#[test]
fn a_fact_decides_where_every_way_past_it_falls() {
    let mut store = Store::new();
    let [first, second] = [fact(&mut store, 1), fact(&mut store, 2)];
    let variables = [first, second].map(|node| store.variable(node));
    let both_kept = {
        let [kept_first, kept_second] = [first, second].map(|node| store.not(node));
        store.and(kept_first, kept_second)
    };
    let either = store.or(first, second);
    let mut memo = FastMap::default();
    let mut falls_at = |f: Node, variable: u32, value: bool| {
        memo.clear();
        falls(&store, f, (variable, value), &mut memo)
    };
    assert!(falls_at(both_kept, variables[0], true));
    assert!(falls_at(both_kept, variables[1], true));
    assert!(!falls_at(both_kept, variables[0], false));
    assert!(!falls_at(either, variables[0], false));
    assert!(!falls_at(either, variables[1], false));
    assert!(!falls_at(second, variables[0], true));
    assert!(falls_at(Node::FALSE, variables[0], true));
}

/// A pixel program in waves of 32 lowered for an AMD card whose waves have
/// 64 reads its half's first lane, its helper lanes their own value, as
/// before; with `RAVANA_AMD_HELPER_LANES=0` it asks nothing of which lanes
/// are helpers, another translation, while another card's is the same
/// with the switch or without. On WARP and the card both store, at every
/// pixel, the low two bits of some pixel's column, 1 and 0.
#[test]
fn helper_lanes_keep_their_own_first_lane_unless_switched_off() {
    let body = [
        vop2("v_and_b32", STORED, int(3), COLUMN),
        vop1("v_readfirstlane_b32", 20, vgpr(STORED)),
        vop1("v_mov_b32", STORED, 20),
        vop1("v_mov_b32", STORED + 1, int(1)),
        vop1("v_mov_b32", STORED + 2, int(0)),
        vop1("v_mov_b32", STORED + 3, int(0)),
    ];
    let native = pixel_program(&pixel_words(&body, &[STORED]), false);
    let wide = HostFacts {
        widest_wave: 64,
        ..amd()
    };
    let own = lowered(&native, wide, LowerSwitches::default());
    let read = lowered(&native, wide, with("RAVANA_AMD_HELPER_LANES", "0"));
    assert_ne!(read.finished.container, own.finished.container);
    let elsewhere = HostFacts {
        widest_wave: 32,
        ..HostFacts::default()
    };
    assert_eq!(
        lowered(&native, elsewhere, with("RAVANA_AMD_HELPER_LANES", "0"))
            .finished
            .container,
        lowered(&native, elsewhere, LowerSwitches::default())
            .finished
            .container
    );
    for mut gpu in gpus() {
        for output in [&own, &read] {
            for (pixel, got) in (0..).zip(pixels_ran(&mut gpu, output, 1)) {
                assert!(got[0] < 4, "pixel {pixel}: {got:?}");
                assert_eq!(got[1..], [1, 0, 0], "pixel {pixel}");
            }
        }
    }
}
