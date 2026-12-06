//! The registry of placed textures, with values of its own.

use std::sync::Arc;

use super::{Entry, Kind, Registry, kind_of, next_serial};
use crate::resource::events::hosted::Hosted;
use crate::resource::events::shape::Shape;

/// The key of a 256 by 256 RGBA texture of nine levels, `wide` texels
/// wide.
fn key(wide: u32) -> [u32; 14] {
    let mut key = [0_u32; 14];
    key[..12].copy_from_slice(&[3, 0, 0, 0, wide, 0, 256, 1 | 9 << 16, 28, 1, 0, 0x109]);
    key
}

/// An entry of the texture of `key` from level `first`.
fn entry(key: [u32; 14], first: u32) -> Entry {
    let description = crate::resource::placed::description_of(&key);
    let shape = Arc::new(Shape::of(&description, first, false).unwrap());
    Entry {
        key,
        first,
        serial: next_serial(),
        kind: Kind::New,
        hosted: Arc::new(Hosted::describe(&shape)),
        shape,
        used: 0,
    }
}

/// An event finds its address new, at other levels of the same texture,
/// holding another texture, or the same texture again.
#[test]
fn events_find_their_kind() {
    let (one, other) = (key(256), key(512));
    assert_eq!(kind_of(None, &one, 0), Kind::New);
    assert_eq!(kind_of(Some((one, 2)), &one, 2), Kind::Again);
    assert_eq!(kind_of(Some((one, 2)), &one, 0), Kind::Levels);
    assert_eq!(kind_of(Some((other, 2)), &one, 2), Kind::Other);
    let mut registry = Registry::new();
    assert_eq!(registry.kind_at(0x1_0000, &one, 2), Kind::New);
    assert!(registry.place(0x1_0000, entry(one, 2)).is_none());
    assert_eq!(registry.kind_at(0x1_0000, &one, 2), Kind::Again);
    assert_eq!(registry.kind_at(0x1_0000, &one, 1), Kind::Levels);
    assert_eq!(registry.kind_at(0x1_0000, &other, 2), Kind::Other);
    assert!(registry.place(0x1_0000, entry(one, 1)).is_some());
    assert_eq!(registry.len(), 1);
    assert!(registry.remove(0x1_0000).is_some());
    assert!(registry.is_empty());
}

/// The entries a range meets: one starting below whose levels reach in,
/// those starting inside, and none beside it; later events number higher.
#[test]
fn ranges_meet_the_entries_they_reach() {
    let one = key(256);
    let mut registry = Registry::new();
    let first = entry(one, 2);
    let reach = first.shape.len();
    let serial = first.serial;
    registry.place(0x10_0000, first);
    let second = entry(one, 2);
    assert!(second.serial > serial);
    registry.place(0x10_0000 + reach, second);
    assert_eq!(
        registry.meeting(0x10_0000 + 16, 0x10_0000 + 32),
        [0x10_0000]
    );
    assert_eq!(
        registry.meeting(0x10_0000 + reach - 1, 0x10_0000 + reach + 1),
        [0x10_0000, 0x10_0000 + reach]
    );
    assert_eq!(registry.meeting(0x8_0000, 0x10_0000), Vec::<u64>::new());
}
