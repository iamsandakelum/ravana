//! Where the card's memory lies and whether it spills: makers summed and
//! ranked, what none names worked out, and the line's figures.

use super::{Look, MOST_NAMED, in_pc, on_card, told, told_spill};
use crate::memory::ledger::Site;

/// A MiB.
const MIB: u64 = 1 << 20;

/// Ledger sites of a run: buffers of the feed and of allotments on the
/// card, a target and a depth texture made apart, a structure's buffer,
/// upload buffers in the PC's memory and a PC side of a copy.
fn sites() -> Vec<(Site, u64, u64)> {
    vec![
        ((true, "named buffer", "memory/feed.rs", 339), 900 * MIB, 1),
        (
            (true, "named buffer", "memory/allotted.rs", 738),
            700 * MIB,
            11,
        ),
        (
            (true, "named buffer", "memory/allotted.rs", 740),
            100 * MIB,
            2,
        ),
        (
            (true, "texture apart, target", "resource/copies.rs", 2070),
            600 * MIB,
            40,
        ),
        (
            (true, "texture apart, depth", "resource/copies.rs", 2070),
            300 * MIB,
            9,
        ),
        (
            (true, "named buffer", "structures/positions.rs", 80),
            50 * MIB,
            1,
        ),
        (
            (false, "upload buffer", "memory/arena.rs", 240),
            200 * MIB,
            13,
        ),
        (
            (false, "named buffer", "memory/copy.rs", 900),
            400 * MIB,
            300,
        ),
    ]
}

/// The card's makers: buffers summed by their file, textures by what they
/// are, the pools' own counts beside them, the most first; the
/// structures' buffers left to their own count; what none names is the use
/// less them all, last, and nothing when they pass the use.
#[test]
fn the_card_is_told_by_maker() {
    let pools = [
        ("textures in blocks", 1_000 * MIB),
        ("room in blocks", 800 * MIB),
        ("ray tracing", 0),
    ];
    let makers = on_card(&sites(), &pools, 6_000 * MIB);
    assert_eq!(
        makers,
        [
            ("textures in blocks", 1_000 * MIB),
            ("feed", 900 * MIB),
            ("allotted", 800 * MIB),
            ("room in blocks", 800 * MIB),
            ("texture apart, target", 600 * MIB),
            ("texture apart, depth", 300 * MIB),
            ("unnamed", 1_600 * MIB),
        ]
    );
    let crowded = on_card(&sites(), &pools, 1_000 * MIB);
    assert_eq!(crowded.last(), Some(&("unnamed", 0)));
}

/// Ravana's own memory in the PC's is its ledger's sites there with the
/// pools' own counts, the most first, the empty ones left out.
#[test]
fn the_pc_group_is_told_by_maker() {
    let pools = [("upload heaps", 256 * MIB), ("texture blocks", 0)];
    assert_eq!(
        in_pc(&sites(), &pools),
        [
            ("copy", 400 * MIB),
            ("upload heaps", 256 * MIB),
            ("arena", 200 * MIB),
        ]
    );
}

/// The line names the largest makers alone and sums the rest as others;
/// the spill reads by priority from the least, or unknown.
#[test]
fn makers_and_the_spill_are_told() {
    assert_eq!(
        told(&[("feed", 900 * MIB), ("unnamed", 10 * MIB)]),
        "feed 900, unnamed 10"
    );
    let many: Vec<(&'static str, u64)> = (0..MOST_NAMED + 3).map(|_| ("maker", MIB)).collect();
    let line = told(&many);
    assert_eq!(line.matches("maker 1").count(), MOST_NAMED);
    assert!(line.ends_with("others 3"), "{line}");
    assert_eq!(told_spill(None), "unknown");
    assert_eq!(told_spill(Some([0, 3 * MIB, 0, 0, MIB])), "0/3/0/0/1");
    let look = Look {
        spilled: Some([MIB, 0, 0, 2 * MIB, 0]),
        ..Look::default()
    };
    assert_eq!(look.spilled_bytes(), Some(3 * MIB));
    assert_eq!(Look::default().spilled_bytes(), None);
}
