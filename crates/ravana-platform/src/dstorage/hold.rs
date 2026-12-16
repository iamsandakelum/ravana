//! The file each queued read takes its bytes from, held through it,
//! `RAVANA_DS_FILE_HOLD`: a read takes a reference to its file object as
//! the game enqueues it and lets it go once it has run, or is dropped unrun
//! as its queue closes, so a file the game lets go of while its reads wait
//! is still open when they run. Without, a read finds its file only as it
//! runs, freed if the game let go of it meanwhile.

use std::num::NonZeroUsize;

use ravana_core::switches::{Flag, Rule};

use super::FileState;
use super::request::{KNOWN_OPTIONS, Request};
use crate::com;

/// `RAVANA_DS_FILE_HOLD`: `0` takes no hold on a queued read's file.
static HOLD: Flag = Flag::new("RAVANA_DS_FILE_HOLD", Rule::OnUnlessZero);

/// A reference to the file object a queued read takes its bytes from, by
/// its address, let go when dropped; none for a read of memory, or with
/// the switch off.
#[derive(Debug)]
pub struct FileHold(Option<NonZeroUsize>);

impl FileHold {
    /// No hold.
    pub const NONE: Self = Self(None);

    /// The hold `request` takes on its file as the game enqueues it, as
    /// `RAVANA_DS_FILE_HOLD` has it.
    pub fn of(request: &Request) -> Self {
        Self::taken(request, HOLD.on())
    }

    /// The hold `request` takes on its file when `hold`: a reference to its
    /// file object, unless it reads memory, names no file, or asks for
    /// options a read refuses unrun.
    pub fn taken(request: &Request, hold: bool) -> Self {
        if !hold || request.memory_source() || request.options & !KNOWN_OPTIONS != 0 {
            return Self::NONE;
        }
        let Some(file) = NonZeroUsize::new(request.source.expose_provenance()) else {
            return Self::NONE;
        };
        unsafe { com::add_ref::<FileState>(request.source) };
        Self(Some(file))
    }

    /// Whether a file is held.
    #[cfg(test)]
    pub(crate) fn holds(&self) -> bool {
        self.0.is_some()
    }
}

impl Drop for FileHold {
    /// Lets go of the file, which closes with its last reference.
    fn drop(&mut self) {
        if let Some(file) = self.0.take() {
            let file = std::ptr::with_exposed_provenance_mut(file.get());
            let _ = unsafe { com::release::<FileState>(file) };
        }
    }
}
