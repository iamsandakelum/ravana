//! The game's registries of subscribers. A registry keeps two lists of
//! entries, each under a lock word of its own, with two arrays of records
//! keyed by each subscription; an entry names the registry it is listed
//! in. An unsubscribe reads that name without the lock, then takes the
//! list's lock, walks the list and the arrays and clears the entry. The
//! registry's destructor takes each list out under its lock, clearing every
//! entry's name, then frees the arrays without the locks, so an unsubscribe
//! that read the name before the destructor's turn and takes the lock after
//! it walks arrays being freed. Each list's unsubscribe is listed with its
//! first instructions up to the join, where its wait for a busy lock comes
//! back with the lock taken.

/// One list's unsubscribe, `fn(registry, entry)`, which its callers call
/// with the registry the entry has just named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsubscribe {
    /// Its offset from the image's base.
    pub offset: usize,
    /// Its bytes from its start to the join: the push of `rax` whose slot
    /// its wait counts in, the lock's operand, the take, and the branch to
    /// the wait when the lock word reads 1.
    pub start: &'static [u8],
    /// The bytes of `start` a jump written at its start covers, whole
    /// instructions: the push and the lock's operand.
    pub covered: usize,
    /// Where the list's lock word lies in a registry.
    pub lock_at: usize,
}

impl Unsubscribe {
    /// The join's offset from the image's base: the list's walk, which
    /// expects the lock taken and the pushed slot on the stack.
    pub fn join(&self) -> usize {
        self.offset + self.start.len()
    }
}

/// The two lists' unsubscribes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsubscribes {
    /// The first list's, under the lock word at +0x4C.
    pub first: Unsubscribe,
    /// The second list's, under the lock word at +0x7C.
    pub second: Unsubscribe,
    /// Where an entry names the registry it is listed in, eight bytes:
    /// written when it is listed, cleared under the list's lock when an
    /// unsubscribe or the destructor takes it out.
    pub registry_at: usize,
}

impl Unsubscribes {
    /// Both unsubscribes, each with its name for the log.
    pub fn functions(&self) -> [(&'static str, Unsubscribe); 2] {
        [
            ("first list's unsubscribe", self.first),
            ("second list's unsubscribe", self.second),
        ]
    }
}

/// Build 1.0.2.1's: `push rax; mov r8d, 1; xor eax, eax; lock cmpxchg
/// [rcx + lock], r8d; cmp eax, 1; je wait`, the joins at +0x18.
pub(super) const UNSUBSCRIBES_1_0_2_1: Unsubscribes = Unsubscribes {
    first: Unsubscribe {
        offset: 0x507_F850,
        start: &[
            0x50, 0x41, 0xB8, 0x01, 0x00, 0x00, 0x00, 0x31, 0xC0, 0xF0, 0x44, 0x0F, 0xB1, 0x41,
            0x4C, 0x83, 0xF8, 0x01, 0x0F, 0x84, 0xD9, 0x00, 0x00, 0x00,
        ],
        covered: 7,
        lock_at: 0x4C,
    },
    second: Unsubscribe {
        offset: 0x540_25C0,
        start: &[
            0x50, 0x41, 0xB8, 0x01, 0x00, 0x00, 0x00, 0x31, 0xC0, 0xF0, 0x44, 0x0F, 0xB1, 0x41,
            0x7C, 0x83, 0xF8, 0x01, 0x0F, 0x84, 0xDD, 0x00, 0x00, 0x00,
        ],
        covered: 7,
        lock_at: 0x7C,
    },
    registry_at: 8,
};

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};
    use std::path::{Path, PathBuf};

    use super::UNSUBSCRIBES_1_0_2_1;

    /// The end of build 1.0.2.1's code, as an offset from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// The push of `rax` and `mov r8d, 1`, the bytes a jump covers.
    const COVERED: [u8; 7] = [0x50, 0x41, 0xB8, 0x01, 0x00, 0x00, 0x00];

    /// `lock cmpxchg [rcx + disp8], r8d` up to its displacement.
    const TAKE: [u8; 5] = [0xF0, 0x44, 0x0F, 0xB1, 0x41];

    /// The `length` bytes at `rva` of the executable at `path`, read
    /// through its section table.
    fn file_bytes(path: &Path, rva: usize, length: usize) -> Vec<u8> {
        let mut file = File::open(path).unwrap();
        let mut head = vec![0_u8; 0x1000];
        file.read_exact(&mut head).unwrap();
        let word = |at: usize| {
            usize::try_from(u32::from_le_bytes(head[at..at + 4].try_into().unwrap())).unwrap()
        };
        let half =
            |at: usize| usize::from(u16::from_le_bytes(head[at..at + 2].try_into().unwrap()));
        let header = word(0x3C);
        let table = header + 24 + half(header + 20);
        let start = (0..half(header + 6))
            .map(|index| table + 40 * index)
            .find_map(|row| {
                let (address, raw, pointer) = (word(row + 12), word(row + 16), word(row + 20));
                (address..address + raw)
                    .contains(&rva)
                    .then(|| pointer + rva - address)
            })
            .unwrap();
        let mut bytes = vec![0_u8; length];
        file.seek(SeekFrom::Start(u64::try_from(start).unwrap()))
            .unwrap();
        file.read_exact(&mut bytes).unwrap();
        bytes
    }

    /// Each unsubscribe lies in the code, a jump fits in the push and the
    /// lock's operand it covers, the take names the list's own lock word,
    /// one a byte's displacement reaches, the branch to the wait ends the
    /// start, and the entry's registry lies past its link.
    #[test]
    fn the_unsubscribes_lie_where_they_belong() {
        let table = UNSUBSCRIBES_1_0_2_1;
        for (_, unsubscribe) in table.functions() {
            assert!(unsubscribe.join() < CODE_END);
            assert_eq!(unsubscribe.covered, COVERED.len());
            assert_eq!(&unsubscribe.start[..COVERED.len()], &COVERED);
            assert_eq!(&unsubscribe.start[9..14], &TAKE);
            assert_eq!(usize::from(unsubscribe.start[14]), unsubscribe.lock_at);
            assert!(unsubscribe.lock_at < 0x80);
            assert_eq!(&unsubscribe.start[18..20], &[0x0F, 0x84]);
            assert_eq!(unsubscribe.join(), unsubscribe.offset + 0x18);
        }
        assert_eq!(table.first.lock_at + 0x30, table.second.lock_at);
        assert_eq!(table.registry_at, 8);
    }

    /// With the game's folder in `RAVANA_GAME_DIR`, each unsubscribe's
    /// start, up to its join, is the executable's own, read without
    /// writing.
    #[test]
    fn each_start_is_the_executable_s_own() {
        let Some(folder) = std::env::var_os("RAVANA_GAME_DIR").map(PathBuf::from) else {
            return;
        };
        let manifest = crate::dump::check(&folder).unwrap();
        let executable = folder.join(&manifest.executable);
        for (name, unsubscribe) in UNSUBSCRIBES_1_0_2_1.functions() {
            let found = file_bytes(&executable, unsubscribe.offset, unsubscribe.start.len());
            assert_eq!(found, unsubscribe.start, "{name}");
        }
    }
}
