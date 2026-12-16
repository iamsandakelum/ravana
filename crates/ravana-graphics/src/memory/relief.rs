//! What the card's side lets go at once when Windows refuses the game a
//! commit for its commit limit: the spare scratch chunks no list holds, the
//! pooled upload buffers, the pooled lists past the pool's floor and the
//! kept snapshot buffers, none of which anything waits on; and the card's
//! spares give way for the next five seconds of sweeps (`super::way`), as
//! every byte the card's memory holds counts in the process's commit too.

/// What the card's side let go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Given {
    /// Bytes of spare scratch chunks.
    pub scratch: u64,
    /// Bytes of pooled upload buffers.
    pub uploads: u64,
    /// Pooled lists.
    pub lists: u64,
    /// Bytes of kept snapshot buffers.
    pub snapshots: u64,
}

/// Lets go of what the card's side holds that nothing waits on, and has the
/// card's spares give way for five seconds: what went.
pub fn give() -> Given {
    super::way::press();
    Given {
        scratch: crate::draw::scratch::give_spare(),
        uploads: super::factory::trim_uploads(0),
        lists: u64::try_from(crate::list::host::give_pool()).unwrap_or(u64::MAX),
        snapshots: u64::try_from(super::back::give_snapshots()).unwrap_or(u64::MAX),
    }
}

#[cfg(test)]
mod tests;
