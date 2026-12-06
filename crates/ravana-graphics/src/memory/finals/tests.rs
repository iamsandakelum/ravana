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

/// The title's calls over write-combined memory: a write lock seen open
/// makes the locked part of its buffer final at its unlock, its last
/// opener's, and a later write lock ends it; a read lock, a texture, a
/// buffer on memory it did not allocate, or an unlock whose lock was not
/// seen makes nothing final; the release of its memory and a fresh
/// allocation over it end what is final there.
#[test]
fn locks_and_unlocks_make_buffers_final() {
    use super::{
        Buffer, INITIAL_TESTED, Lock, buffer_released, created, locked, released, unlocking,
    };
    let base = BASE + 0x20_0000;
    ravana_watch::notices::write_combined(base, 0x10_0000);
    let class = Class::WriteCombined;
    let buffer = Buffer {
        flags: 4,
        memory: base,
        length: 0x1000,
    };
    let lock = |mode, buffer: Buffer| Lock {
        pointer: buffer.memory,
        size: 0x1000,
        mode,
        buffer: Some(buffer),
    };
    locked(lock(2, buffer));
    unlocking(lock(2, buffer));
    assert!(in_class(class, base) && in_class(class, base + 0xFFF));
    locked(lock(1, buffer));
    assert!(in_class(class, base));
    locked(lock(2, buffer));
    assert!(!in_class(class, base));
    unlocking(lock(2, buffer));
    released(base, 0);
    assert!(!in_class(class, base));
    let other = Buffer {
        memory: base + 0x2000,
        ..buffer
    };
    unlocking(lock(2, other));
    assert!(!in_class(class, other.memory));
    for unfit in [
        Buffer {
            flags: 4 | 0x980,
            ..other
        },
        Buffer { flags: 0, ..other },
        Buffer { flags: 6, ..other },
    ] {
        locked(lock(2, unfit));
        unlocking(lock(2, unfit));
        assert!(!in_class(class, other.memory));
    }
    locked(lock(2, other));
    unlocking(lock(2, other));
    assert!(in_class(class, other.memory));
    created(other, false);
    assert!(!in_class(class, other.memory));
    created(other, true);
    assert!(!in_class(class, other.memory));
    INITIAL_TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    created(other, true);
    assert!(in_class(class, other.memory));
    locked(lock(2, other));
    assert!(!in_class(class, other.memory));
    unlocking(lock(2, other));
    created(
        Buffer {
            flags: 4 | 0x980,
            ..other
        },
        true,
    );
    assert!(!in_class(class, other.memory));
    locked(lock(2, other));
    unlocking(lock(2, other));
    buffer_released(Buffer { flags: 0, ..other });
    assert!(!in_class(class, other.memory));
}
