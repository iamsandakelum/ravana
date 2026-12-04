//! The kinds of the live queues: each queue's address with the type of
//! list it runs. Work for a queue may be sent later, on another thread,
//! after the title let the queue go, so it is found by address here and
//! not through the queue.

use std::sync::{Mutex, PoisonError};

/// Every live queue's address and list type.
static KINDS: Mutex<Vec<(usize, u32)>> = Mutex::new(Vec::new());

/// Notes the queue at `address` runs lists of type `list_type`, in place
/// of any entry an earlier queue at that address left.
pub fn note(address: usize, list_type: u32) {
    let mut kinds = KINDS.lock().unwrap_or_else(PoisonError::into_inner);
    kinds.retain(|&(owner, _)| owner != address);
    kinds.push((address, list_type));
}

/// Forgets the queue at `address`, let go.
pub fn forget(address: usize) {
    KINDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|&(owner, _)| owner != address);
}

/// The list type of the live queue at `address`.
pub fn kind(address: usize) -> Option<u32> {
    KINDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|&&(owner, _)| owner == address)
        .map(|&(_, list_type)| list_type)
}
