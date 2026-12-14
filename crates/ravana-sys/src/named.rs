//! Names for the allocations of the process's memory, by their base, for
//! a walk over the address space to tell Ravana's own large allocations
//! from the driver's and the libraries'. A name is given once, when the
//! allocation is made or first seen, and found by the base the walk
//! reads.

use std::sync::{Mutex, PoisonError};

/// The names given, each with its allocation's base, the newest last.
static NAMES: Mutex<Vec<(usize, &'static str)>> = Mutex::new(Vec::new());

/// The most names kept; past it, the oldest go first.
const MOST: usize = 256;

/// Names the allocation that starts at `base` `name`, in place of a name
/// given it before.
pub fn name_base(base: usize, name: &'static str) {
    let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    names.retain(|&(known, _)| known != base);
    if names.len() >= MOST {
        names.remove(0);
    }
    names.push((base, name));
}

/// Names the allocation that holds `address` `name`, by the base the
/// system gives it; nothing where the system knows no allocation there.
pub fn name_holder(address: usize, name: &'static str) {
    if let Ok(region) = crate::vm::query(address)
        && region.allocation_base != 0
    {
        name_base(region.allocation_base, name);
    }
}

/// The name given to the allocation that starts at `base`, if any.
pub fn name_of(base: usize) -> Option<&'static str> {
    NAMES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .rev()
        .find(|&&(known, _)| known == base)
        .map(|&(_, name)| name)
}

/// Every name given, each with its allocation's base, the newest last.
pub fn all() -> Vec<(usize, &'static str)> {
    NAMES.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

#[cfg(test)]
mod tests {
    use super::{all, name_base, name_holder, name_of};

    /// A base named takes its latest name; an allocation is named by any
    /// address it holds, its base found as the system gives it; a base
    /// never named has no name.
    #[test]
    fn names_allocations_by_their_base() {
        name_base(0x7000_1000_0000, "first");
        name_base(0x7000_1000_0000, "second");
        assert_eq!(name_of(0x7000_1000_0000), Some("second"));
        let block = vec![7_u8; 3 << 20];
        let inside = block.as_ptr().addr() + (1 << 20);
        name_holder(inside, "probe");
        let base = crate::vm::query(inside).unwrap().allocation_base;
        assert_eq!(name_of(base), Some("probe"));
        assert_eq!(name_of(0x10), None);
        let every = all();
        assert!(every.contains(&(base, "probe")));
        assert!(every.contains(&(0x7000_1000_0000, "second")));
        assert!(!every.contains(&(0x7000_1000_0000, "first")));
    }
}
