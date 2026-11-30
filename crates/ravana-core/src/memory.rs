//! The game's memory as the graphics layer follows it: the class each
//! range's protection declares, and the events the console memory manager
//! sends as sections of memory show, go and change at the game's addresses.

/// `PAGE_WRITECOMBINE`: the CPU writes and does not read.
const WRITE_COMBINE: u32 = 0x400;

/// `PAGE_GRAPHICS_NOACCESS`.
const GRAPHICS_NOACCESS: u32 = 0x800;

/// `PAGE_GRAPHICS_READONLY`, `PAGE_GRAPHICS_EXECUTE` and
/// `PAGE_GRAPHICS_EXECUTE_READ`.
const GRAPHICS_READ: u32 = 0x1000 | 0x4000 | 0x8000;

/// `PAGE_GRAPHICS_READWRITE` and `PAGE_GRAPHICS_EXECUTE_READWRITE`.
const GRAPHICS_WRITE: u32 = 0x2000 | 0x1_0000;

/// What shaders do with a range of the game's memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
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
    pub const fn of(protect: u32) -> Option<Self> {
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

/// A committed section holding game memory, as an event names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section {
    /// Its id, never reused while the process runs.
    pub id: u64,
    /// Its handle, valid while the event is delivered; keep a duplicate to
    /// use it later.
    pub handle: usize,
    /// Its size in bytes, a multiple of 64 KiB.
    pub bytes: u64,
}

/// A change to the game's memory that the graphics layer follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// `bytes` of `section` from `offset` now show at `va`, in place of
    /// whatever showed there.
    Mapped {
        /// The first address.
        va: u64,
        /// How many bytes, a multiple of 64 KiB.
        bytes: u64,
        /// The section shown.
        section: Section,
        /// Where in the section the first byte is, a multiple of 64 KiB.
        offset: u64,
        /// The class declared where it shows.
        class: Option<Class>,
    },
    /// Nothing shows at `[va, va + bytes)` any more.
    Unmapped {
        /// The first address.
        va: u64,
        /// How many bytes.
        bytes: u64,
    },
    /// `[va, va + bytes)` is now declared `class`.
    Classified {
        /// The first address.
        va: u64,
        /// How many bytes.
        bytes: u64,
        /// The class, or none for memory shaders do not reach.
        class: Option<Class>,
    },
    /// Ravana wrote `[va, va + bytes)` for the game, as streamed data.
    Written {
        /// The first address.
        va: u64,
        /// How many bytes.
        bytes: u64,
    },
    /// The section with this id is gone: none of it shows anywhere, and
    /// none of it will again.
    Released {
        /// The section's id.
        section: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::Class;

    /// Writable bits win over readable ones; write-combining carries over;
    /// protection without graphics bits declares nothing.
    #[test]
    fn classes_from_protection() {
        assert_eq!(
            Class::of(0x2404),
            Some(Class::ShaderWritable {
                write_combined: true
            })
        );
        assert_eq!(
            Class::of(0x8004),
            Some(Class::ShaderReadOnly {
                write_combined: false
            })
        );
        assert_eq!(Class::of(0x801), Some(Class::DeviceOnly));
        assert_eq!(Class::of(0x4), None);
    }
}
