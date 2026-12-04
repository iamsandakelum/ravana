//! What draws ask of the PC copies of title memory, D4's buffer copies:
//! the copy holding an address, brought up to date over what a draw reads,
//! at its card address, with the bytes from the address to the copy's end,
//! the end of its buffer object or, outside buffer objects, of its window.

use super::buffers::Copies;
use crate::host::Host;
use crate::memory::table;

/// The PC copies of title memory on a host.
#[derive(Debug, Clone, Copy)]
pub struct CardCopies<'a> {
    /// The host the copies are made on.
    pub host: &'a Host,
}

/// The bytes from title `address` to the end of the buffer object holding
/// it, or of the window holding it outside buffer objects.
pub fn rest_of(address: u64) -> Option<u64> {
    let end = if let Some((_, end, _)) = table::containing(address, 1) {
        end
    } else {
        let (from, length) = table::window_of(address, address.checked_add(1)?);
        from.checked_add(length)?
    };
    end.checked_sub(address).filter(|&rest| rest > 0)
}

impl Copies for CardCopies<'_> {
    fn find(&self, address: u64, length: u64) -> Option<(u64, u64)> {
        let copy = table::find(self.host, address, 1)?;
        let rest = rest_of(address)?;
        copy.refresh(address, length.min(rest));
        Some((copy.gpu_at(address)?, rest))
    }
}
