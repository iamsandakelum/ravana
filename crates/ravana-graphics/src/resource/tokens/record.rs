//! A token's record: the range the title asked for, the texture it shows,
//! its open changes, and with the title's processor reads its level 0 as
//! a plain image.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use super::change::Change;
use super::detile::Image;
use super::loaded::Loaded;
use super::ops::Showing;

/// What a token stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A level set read whole into a range of its own: the levels from
    /// the first on, laid out from offset 0; one token per load.
    Whole,
    /// A texture's in-place memory: every level at its place in the full
    /// layout, slice after slice, of which the levels from the first on
    /// are resident; one token from its first residency to its release,
    /// its level set changing under it.
    InPlace,
    /// A loaded texture placed from a streamed resource's memory: every
    /// level, detiled at its placement, its level set never changing; one
    /// token while its memory field or an object made at it names it.
    Loaded,
}

/// What names a streamed texture's content but its first level: the hash
/// of its mip file's path and the texinfo's index in that file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Content {
    /// The hash of the mip file's path.
    pub path: u32,
    /// The texinfo's index in the file.
    pub index: u32,
}

/// A range the title asks for in place of title memory.
#[derive(Debug, Clone, Copy)]
pub struct Range {
    /// What it stands for.
    pub kind: Kind,
    /// The title's texinfo, by address, for what is said of it.
    pub texinfo: usize,
    /// The class key.
    pub class: u64,
    /// The console description of the class's full texture, as the
    /// title's views of the texture carry it.
    pub description: [u32; 14],
    /// The first level it holds once its reads have landed.
    pub first: u32,
    /// The bytes the title asked for.
    pub size: u64,
    /// Whether the title's processor reads its level 0, kept as a plain
    /// image once detiled.
    pub cpu_read: bool,
    /// A whole range whose bytes are the image of the description cut to
    /// start at its first level, not a prefix of the full image: the
    /// title's cube view of a whole range, whose faces lie one such image
    /// apart.
    pub shifted: bool,
    /// What names its content; none where the title had no file record
    /// for the texinfo.
    pub content: Option<Content>,
}

/// What names a token's texture: its content and the first level it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Name {
    /// The hash of the mip file's path.
    pub(super) path: u32,
    /// The texinfo's index in the file.
    pub(super) index: u32,
    /// The first level the texture holds.
    pub(super) first: u32,
}

/// The hashes of a texture's pieces, by title level and slice.
pub(super) type Hashes = BTreeMap<(u32, u32), u64>;

/// A token's record.
#[derive(Debug)]
pub(super) struct Record {
    /// The range asked for.
    pub(super) range: Range,
    /// Its description with the padding words cleared, as views are
    /// compared with it.
    pub(super) key: [u32; 14],
    /// The texture it shows; none before its first change completes.
    pub(super) shown: Option<Showing>,
    /// The name the store has the shown texture under, when it is the
    /// store's and the token one of its users.
    pub(super) shown_name: Option<Name>,
    /// Whether the shown texture holds every piece of its levels.
    pub(super) shown_whole: bool,
    /// With the store's check, the hashes of the shown texture's pieces.
    pub(super) shown_hashes: Arc<Hashes>,
    /// The first level of the last change opened.
    pub(super) target: u32,
    /// Changes not complete, oldest first.
    pub(super) changes: VecDeque<Change>,
    /// The number the next change takes.
    pub(super) next_change: u64,
    /// With processor reads, level 0's slices detiled so far.
    pub(super) cpu_slices: BTreeMap<u32, Vec<u8>>,
    /// With processor reads, level 0 once every slice is in.
    pub(super) cpu_image: Option<Image>,
    /// For a loaded token, what it holds beside.
    pub(super) loaded: Option<Loaded>,
}

impl Record {
    /// The record of `range`, whose description with the padding cleared
    /// is `key`: nothing shown, no change open.
    pub(super) fn new(range: &Range, key: [u32; 14]) -> Self {
        Self {
            range: *range,
            key,
            shown: None,
            shown_name: None,
            shown_whole: false,
            shown_hashes: Arc::default(),
            target: range.first,
            changes: VecDeque::new(),
            next_change: 0,
            cpu_slices: BTreeMap::new(),
            cpu_image: None,
            loaded: None,
        }
    }

    /// Whether a read into it is still to land.
    pub(super) fn reads_pending(&self) -> bool {
        self.changes.iter().any(|change| change.open > 0)
    }
}
