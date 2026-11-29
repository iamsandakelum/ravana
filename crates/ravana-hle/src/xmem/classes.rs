//! What the game declares each range of its memory to be for the GPU. The
//! console's `PAGE_GRAPHICS_*` protection bits say whether shaders only
//! read a range or also write it; one placeholder can hold pieces of
//! different classes under one buffer, so classes are kept per range. The
//! graphics layer places memory and clips shader writes by these classes.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// `PAGE_WRITECOMBINE`: the CPU writes and does not read.
const WRITE_COMBINE: u32 = 0x400;

/// `PAGE_GRAPHICS_NOACCESS`.
const GRAPHICS_NOACCESS: u32 = 0x800;

/// `PAGE_GRAPHICS_READONLY`, `PAGE_GRAPHICS_EXECUTE` and
/// `PAGE_GRAPHICS_EXECUTE_READ`.
const GRAPHICS_READ: u32 = 0x1000 | 0x4000 | 0x8000;

/// `PAGE_GRAPHICS_READWRITE` and `PAGE_GRAPHICS_EXECUTE_READWRITE`.
const GRAPHICS_WRITE: u32 = 0x2000 | 0x1_0000;

/// The classes of the game's memory, by range start: end and class.
static CLASSES: Mutex<BTreeMap<usize, (usize, Class)>> = Mutex::new(BTreeMap::new());

/// What shaders do with a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// Shaders read it and the CPU writes it.
    ShaderReadOnly {
        /// The CPU writes it write-combined and never reads it.
        write_combined: bool,
    },
    /// Shaders write it.
    ShaderWritable {
        /// The CPU writes it write-combined and never reads it.
        write_combined: bool,
    },
    /// Only the GPU reaches it; the CPU has no access.
    DeviceOnly,
}

impl Class {
    /// The class console protection `protect` declares, if any.
    pub(crate) fn of(protect: u32) -> Option<Self> {
        let write_combined = protect & WRITE_COMBINE != 0;
        if protect & GRAPHICS_WRITE != 0 {
            Some(Self::ShaderWritable { write_combined })
        } else if protect & GRAPHICS_READ != 0 {
            Some(Self::ShaderReadOnly { write_combined })
        } else if protect & GRAPHICS_NOACCESS != 0 {
            Some(Self::DeviceOnly)
        } else {
            None
        }
    }
}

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
    if let Some(class) = Class::of(protect) {
        classes.insert(start, (end, class));
    }
}

/// The class noted for `address`, if any.
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "the graphics layer reads classes")
)]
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
        assert_eq!(
            Class::of(0x2404),
            Some(Class::ShaderWritable {
                write_combined: true
            })
        );
        assert_eq!(Class::of(0x801), Some(Class::DeviceOnly));
    }
}
