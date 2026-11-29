//! What the game declares each range of its memory to be for the GPU. The
//! console's `PAGE_GRAPHICS_*` protection bits say whether shaders only
//! read a range or also write it; one placeholder can hold pieces of
//! different classes under one buffer, so classes are kept per range. The
//! graphics layer places memory and clips shader writes by these classes.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

pub(crate) use ravana_core::memory::Class;
use ravana_core::memory::Event;

use super::events;

/// The classes of the game's memory, by range start: end and class.
static CLASSES: Mutex<BTreeMap<usize, (usize, Class)>> = Mutex::new(BTreeMap::new());

/// Locks the classes.
fn classes() -> MutexGuard<'static, BTreeMap<usize, (usize, Class)>> {
    CLASSES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes that `[start, start + size)` has the class console protection
/// `protect` declares, replacing what was noted there. Protection without
/// graphics bits forgets the range.
pub(crate) fn note(start: usize, size: usize, protect: u32) {
    let Some(end) = start.checked_add(size).filter(|&end| end > start) else {
        return;
    };
    let mut classes = classes();
    let overlapping: Vec<(usize, usize, Class)> = classes
        .range(..end)
        .filter(|&(_, &(range_end, _))| range_end > start)
        .map(|(&range_start, &(range_end, class))| (range_start, range_end, class))
        .collect();
    for (range_start, range_end, class) in overlapping {
        classes.remove(&range_start);
        if range_start < start {
            classes.insert(range_start, (start, class));
        }
        if range_end > end {
            classes.insert(end, (range_end, class));
        }
    }
    let class = Class::of(protect);
    if let Some(class) = class {
        classes.insert(start, (end, class));
    }
    drop(classes);
    events::emit(&Event::Classified {
        va: start as u64,
        bytes: size as u64,
        class,
    });
}

/// The class noted for `address`, if any.
pub(crate) fn class_at(address: usize) -> Option<Class> {
    classes()
        .range(..=address)
        .next_back()
        .filter(|&(_, &(end, _))| address < end)
        .map(|(_, &(_, class))| class)
}

#[cfg(test)]
mod tests {
    use super::{Class, class_at, note};

    /// Pieces of one placeholder keep classes of their own, and a later
    /// note replaces the part it covers.
    #[test]
    fn classes_per_range() {
        let base = 0x7_0000_0000_usize;
        note(base, 0x1b0_0000, 0x8004);
        note(base + 0x1b0_0000, 0x930_0000, 0x2004);
        assert_eq!(
            class_at(base + 0x10),
            Some(Class::ShaderReadOnly {
                write_combined: false
            })
        );
        assert_eq!(
            class_at(base + 0x1b0_0000),
            Some(Class::ShaderWritable {
                write_combined: false
            })
        );
        note(base + 0x10_0000, 0x10_0000, 0x4);
        assert_eq!(class_at(base + 0x10_0000), None);
        assert!(class_at(base).is_some());
        assert!(class_at(base + 0x20_0000).is_some());
    }
}
