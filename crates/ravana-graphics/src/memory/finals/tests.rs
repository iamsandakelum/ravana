//! Final ranges with addresses of our own, far from any other test's: made
//! in place of those they overlap, ended by range, by origin and by
//! Ravana's own writes, and taken by a copy once a generation.

use super::{Class, Ended, Held, end, end_origin, in_class, make, refresh, touches, written};

/// The first address these tests use.
const BASE: usize = 0x7E_0000_0000;

/// A final range over others takes their place; one ended by a range it
/// shares a byte with is gone whole, by its origin too, and so where
/// Ravana writes.
#[test]
fn final_ranges_come_and_go() {
    let class = Class::WriteCombined;
    let first = make(class, (BASE, BASE + 0x1000), BASE);
    let second = make(class, (BASE + 0x1000, BASE + 0x2000), BASE);
    assert!(second > first);
    assert!(touches(BASE, BASE + 1) && in_class(class, BASE + 0x1FFF));
    assert!(!in_class(class, BASE + 0x2000));
    make(class, (BASE + 0x800, BASE + 0x1800), BASE + 0x800);
    assert!(!in_class(class, BASE) && in_class(class, BASE + 0x800));
    assert!(!in_class(class, BASE + 0x1800));
    end(BASE + 0x17FF, BASE + 0x1800, Ended::LockOpened);
    assert!(!in_class(class, BASE + 0x800));
    make(class, (BASE + 0x3000, BASE + 0x3100), BASE + 0x3000);
    make(class, (BASE + 0x3100, BASE + 0x3200), BASE + 0x3000);
    make(class, (BASE + 0x3200, BASE + 0x3300), BASE + 0x3200);
    end_origin(class, BASE + 0x3000, Ended::Released);
    assert!(!in_class(class, BASE + 0x3000) && !in_class(class, BASE + 0x3100));
    assert!(in_class(class, BASE + 0x3200));
    written(BASE + 0x32F0, 16, true);
    assert!(!in_class(class, BASE + 0x3200));
}

/// A copy takes the parts of a final range it does not hold at its
/// generation and leaves the rest to its caller as plain ranges; asked
/// again it takes nothing of it, and once a new generation stands there it
/// takes it again.
#[test]
fn copies_take_final_ranges_once_a_generation() {
    let class = Class::WriteCombined;
    let base = BASE + 0x10_0000;
    make(class, (base + 0x100, base + 0x200), base + 0x100);
    let held = Held::new();
    let mut taken = Vec::new();
    let mut take = |from: usize, to: usize| {
        taken.push((from, to));
        u64::try_from(to - from).unwrap()
    };
    let (plain, bytes) = refresh(&held, (base, base + 0x180), &mut take).unwrap();
    assert_eq!(plain, [(base, base + 0x100)]);
    assert_eq!(bytes, 0x80);
    let (plain, bytes) = refresh(&held, (base + 0x80, base + 0x300), &mut take).unwrap();
    assert_eq!(
        plain,
        [(base + 0x80, base + 0x100), (base + 0x200, base + 0x300)]
    );
    assert_eq!(bytes, 0x80);
    assert_eq!(
        refresh(&held, (base + 0x100, base + 0x200), &mut take)
            .unwrap()
            .1,
        0
    );
    make(class, (base + 0x100, base + 0x200), base + 0x100);
    assert_eq!(
        refresh(&held, (base + 0x100, base + 0x200), &mut take)
            .unwrap()
            .1,
        0x100
    );
    assert!(refresh(&held, (base + 0x400, base + 0x500), &mut take).is_none());
    drop(take);
    assert_eq!(
        taken,
        [
            (base + 0x100, base + 0x180),
            (base + 0x180, base + 0x200),
            (base + 0x100, base + 0x200)
        ]
    );
}
