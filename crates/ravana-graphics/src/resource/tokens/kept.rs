//! The store of token textures: every complete one on the card by its name,
//! with its users, the tokens that show it and the open changes that took
//! it. One whose users are gone is kept while the card's budget leaves room
//! for it under the line copies of title memory are kept under, least
//! recently kept first to go; a later change of the same name
//! takes it back with no read, detile, upload or card copy. The title's
//! pool count never holds a kept texture. With `RAVANA_KEPT_LET_GO` (on
//! unless 0) one whose users go while the last look at the card's memory
//! leaves no room for it, so that the next trim would drop it with every
//! texture kept before it, goes at once rather than being kept to be
//! dropped; the store then looks at the card's memory every
//! [`FIGURES_FRAMES`] frames even while it keeps nothing. With
//! `RAVANA_KEPT_UNDER_TARGET` (on unless 0) nothing enters the store while
//! the card's use stands over the target either: there the trim asks the
//! blocks for the reserve and all the use past the target, the next
//! textures take the room as it frees, and what entered is dropped within
//! the second, each detail step's old levels in their thousands. While the
//! caches on the card give way (`crate::memory::way`, the texture detail
//! `larp mode`), the store keeps nothing past the kept levels' line, three
//! quarters of the reserve under the target: the trim drops every texture
//! kept, and one whose users go goes at once, each counted as given way.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

use super::super::pool::Spot;
use super::detile::Levels;
use super::record::{Hashes, Name};
use super::{Count, Counts, Premise};
use crate::memory::way::{self, Cache};

/// Frames after a drop during which its bytes count as free space: the
/// slots that showed the texture may keep it for two frames, and its memory
/// goes once the submissions running at the drop have finished.
const GOING_FRAMES: u64 = 3;

/// The least the card keeps free below its budget, and the least room a
/// trim keeps for the next textures.
const LEAST_RESERVE: u64 = 256 << 20;

/// The most room a trim keeps for the next textures.
const MOST_RESERVE: u64 = 1 << 30;

/// The frames after which a store that lets textures go at once looks at
/// the card's memory again while it keeps nothing, so what it lets go is
/// judged by figures no older.
pub(super) const FIGURES_FRAMES: u64 = 30;

/// A texture of the store.
#[derive(Debug)]
struct Stored {
    /// The texture.
    levels: Arc<Levels>,
    /// The description it is of: a name asked for with another is not
    /// found.
    key: [u32; 14],
    /// The tokens showing it and the open changes that took it; none while
    /// it is kept.
    users: u32,
    /// When it was kept, its place in line.
    since: u64,
    /// Its bytes while kept.
    bytes: u64,
    /// With the store's check, the hashes of its pieces.
    hashes: Arc<Hashes>,
}

/// Bytes dropped that the card may count still.
#[derive(Debug, Clone, Copy)]
struct Going {
    /// The submissions started at the drop.
    started: u64,
    /// The frame of the drop.
    frame: u64,
    /// The bytes dropped.
    bytes: u64,
}

/// What a trim goes by, read where the store is trimmed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Figures {
    /// What the process uses of the card's own memory.
    pub used: u64,
    /// What it may use of it.
    pub budget: u64,
    /// The line copies of title memory are kept under on the card; 0 for
    /// none known.
    pub line: u64,
    /// The bytes lying free in the blocks textures are cut from.
    pub free: u64,
    /// The submissions started so far.
    pub started: u64,
    /// The last submission the card finished.
    pub finished: u64,
    /// The frame now.
    pub frame: u64,
}

impl Figures {
    /// The use the store keeps the card under: the budget less the larger
    /// of a sixteenth of it and 256 MiB, and no higher than the line copies
    /// of title memory are kept under, where they are refused the card's
    /// room, so that textures no token shows never take it from them.
    pub fn target(&self) -> u64 {
        let target = self
            .budget
            .saturating_sub((self.budget / 16).max(LEAST_RESERVE));
        if self.line == 0 {
            target
        } else {
            target.min(self.line)
        }
    }

    /// The room kept for the next textures: a sixteenth of the budget, held
    /// to 256 MiB to 1 GiB.
    pub fn reserve(&self) -> u64 {
        (self.budget / 16).clamp(LEAST_RESERVE, MOST_RESERVE)
    }

    /// The use past which a store giving way keeps nothing: the kept
    /// levels' line, three quarters of the reserve under the target
    /// ([`way::line`]).
    pub fn kept_line(&self) -> u64 {
        way::line(Cache::Kept, (self.target(), self.reserve()))
    }
}

/// Every complete token texture on the card by its name.
#[derive(Debug, Default)]
pub(super) struct Store {
    /// The textures, by name.
    by_name: HashMap<Name, Stored>,
    /// The kept ones, least recently kept first: by when, the name.
    kept: BTreeMap<u64, Name>,
    /// The last place in line given.
    tick: u64,
    /// The bytes kept.
    kept_bytes: u64,
    /// Bytes dropped that the card may count still.
    going: VecDeque<Going>,
    /// The frame of the last look at the card's memory, plus one; 0 before.
    looked: u64,
    /// The figures of the last look; none before, or when there were none.
    figures: Option<Figures>,
    /// Whether a texture whose users go is let go at once while the last
    /// figures leave no room for it.
    let_go: bool,
    /// Whether a texture whose users go is let go at once while the last
    /// figures have the card's use over the target.
    under_target: bool,
    /// Whether the store gives way while the caches on the card do: past
    /// the kept levels' line it keeps nothing.
    giving_way: bool,
}

impl Store {
    /// The texture of `name` for a change of a token of description `key`,
    /// one more user of it from now on; none when it is not in the store,
    /// is of another description (said), or the host had no memory for it.
    pub(super) fn find(
        &mut self,
        name: Name,
        key: &[u32; 14],
        counts: &Counts,
    ) -> Option<Arc<Levels>> {
        let Some(stored) = self.by_name.get_mut(&name) else {
            counts.add(Count::NotFound, 1);
            return None;
        };
        if stored.key != *key {
            let other = stored.key;
            counts.premise(Premise::KeptOtherDescription, || {
                format!(
                    "{name:?} asked for with description {key:x?}; the store's is of {other:x?}"
                )
            });
            counts.add(Count::NotFound, 1);
            return None;
        }
        if stored.levels.unmade() {
            counts.add(Count::NotFound, 1);
            return None;
        }
        if stored.users == 0 {
            self.kept.remove(&stored.since);
            self.kept_bytes = self.kept_bytes.saturating_sub(stored.bytes);
            counts.add(Count::FromKept, 1);
        } else {
            counts.add(Count::FromShown, 1);
        }
        stored.users += 1;
        Some(Arc::clone(&stored.levels))
    }

    /// `levels`, a complete texture of `name` of description `key` a token
    /// shows from now on, made by a change not found: the store's with that
    /// token its user, unless a texture of the name has users already, when
    /// it is shown but not indexed. A kept one of the name gives way to it.
    /// With the check, `hashes` are its pieces'. Whether it is the store's.
    pub(super) fn enter(
        &mut self,
        name: Name,
        key: [u32; 14],
        levels: &Arc<Levels>,
        hashes: Arc<Hashes>,
        counts: &Counts,
    ) -> bool {
        if let Some(stored) = self.by_name.get(&name) {
            if stored.users > 0 {
                counts.add(Count::NotIndexed, 1);
                return false;
            }
            self.kept.remove(&stored.since);
            self.kept_bytes = self.kept_bytes.saturating_sub(stored.bytes);
            counts.add(Count::Superseded, 1);
        }
        self.by_name.insert(
            name,
            Stored {
                levels: Arc::clone(levels),
                key,
                users: 1,
                since: 0,
                bytes: 0,
                hashes,
            },
        );
        true
    }

    /// The hashes of the pieces of the store's texture of `name`; none
    /// when it has none of that name.
    pub(super) fn hashes(&self, name: Name) -> Option<Arc<Hashes>> {
        self.by_name
            .get(&name)
            .map(|stored| Arc::clone(&stored.hashes))
    }

    /// Whether a trim in frame `frame` would look at the card's memory: the
    /// store was not looked at in that frame and a texture is kept, or the
    /// store lets textures go at once or gives way and its last look is
    /// [`FIGURES_FRAMES`] old.
    pub(super) fn due(&self, frame: u64) -> bool {
        self.looked != frame + 1
            && (!self.kept.is_empty()
                || ((self.let_go || self.under_target || self.giving_way)
                    && frame + 1 >= self.looked.saturating_add(FIGURES_FRAMES)))
    }

    /// The store, letting a texture whose users go go at once while the
    /// last figures leave no room for it when `let_go`.
    pub(super) const fn letting_go(&mut self, let_go: bool) {
        self.let_go = let_go;
    }

    /// The store, keeping a texture whose users go only while the last
    /// figures have the card's use at or under the target when
    /// `under_target`.
    pub(super) const fn keeping_under_target(&mut self, under_target: bool) {
        self.under_target = under_target;
    }

    /// The store, keeping nothing past the kept levels' line when
    /// `giving_way`, as the caches on the card give way.
    pub(super) const fn giving_way(&mut self, giving_way: bool) {
        self.giving_way = giving_way;
    }

    /// Whether the store keeps nothing by `figures`: it gives way and the
    /// card's use stands past the kept levels' line ([`Figures::kept_line`]).
    fn gives_way(&self, figures: &Figures) -> bool {
        self.giving_way && figures.used > figures.kept_line()
    }

    /// Whether a texture whose users go is let go at once by `figures`, and
    /// if so whether for the card's use over the target: while the store
    /// keeps only under the target and the use stands over it, while it
    /// gives way past the kept levels' line, or while it lets textures go
    /// with no room for them and [`Store::short`] says so; none when it is
    /// kept.
    fn lets_go(&self, figures: &Figures) -> Option<bool> {
        if self.under_target && figures.used > figures.target() {
            return Some(true);
        }
        (self.gives_way(figures) || (self.let_go && self.short(figures))).then_some(false)
    }

    /// Whether a trim by `figures` would drop every texture kept now and
    /// one more: the room in the blocks with the bytes going and those kept
    /// short of what the use past the target and the reserve ask.
    fn short(&self, figures: &Figures) -> bool {
        let asked = (figures.used + figures.reserve()).saturating_sub(figures.target());
        let going: u64 = self.going.iter().map(|going| going.bytes).sum();
        figures
            .free
            .saturating_add(going)
            .saturating_add(self.kept_bytes)
            < asked
    }

    /// The figures of the last look at the card's memory.
    pub(super) const fn figures(&self) -> Option<Figures> {
        self.figures
    }

    /// One user of `name`'s texture `levels` lets it go. With none left it
    /// is kept, last in line, if the host made it; else it leaves the
    /// store. A store that lets textures go at once has it go, counted, its
    /// bytes going as of the last look, while that look's figures leave no
    /// room for it, have the card over the target, or past the kept levels'
    /// line while the store gives way, counted as given way then
    /// ([`Store::lets_go`]).
    pub(super) fn release(&mut self, name: Name, levels: &Arc<Levels>, counts: &Counts) {
        let Some(stored) = self
            .by_name
            .get_mut(&name)
            .filter(|stored| Arc::ptr_eq(&stored.levels, levels))
        else {
            return;
        };
        stored.users = stored.users.saturating_sub(1);
        if stored.users > 0 {
            return;
        }
        let Some(bytes) = stored.levels.bytes() else {
            self.by_name.remove(&name);
            return;
        };
        if let Some((figures, over)) = self
            .figures
            .and_then(|figures| self.lets_go(&figures).map(|over| (figures, over)))
        {
            self.by_name.remove(&name);
            self.going.push_back(Going {
                started: figures.started,
                frame: figures.frame,
                bytes,
            });
            counts.add(Count::LetGo, 1);
            counts.add(Count::LetGoBytes, bytes);
            counts.add(Count::LetGoOver, u64::from(over));
            if self.gives_way(&figures) {
                way::gave(Cache::Kept, 1, bytes);
            }
            return;
        }
        let Some(stored) = self.by_name.get_mut(&name) else {
            return;
        };
        self.tick += 1;
        stored.since = self.tick;
        stored.bytes = bytes;
        self.kept.insert(self.tick, name);
        self.kept_bytes += bytes;
        counts.add(Count::KeptEntered, 1);
    }

    /// Drops kept textures, least recently kept first, until the blocks
    /// textures are cut from have the free space `figures` ask for: the
    /// use past the target plus the reserve, the bytes dropped whose
    /// textures may not have gone yet counted as free; every one while the
    /// store gives way past the kept levels' line, counted as given way.
    /// Looked at once a frame; with no figures, nothing is kept (said).
    pub(super) fn trim(&mut self, figures: Option<&Figures>, frame: u64, counts: &Counts) {
        if !self.due(frame) {
            return;
        }
        self.looked = frame + 1;
        self.figures = figures.copied();
        let Some(figures) = figures else {
            counts.premise(Premise::NoBudget, || {
                String::from("no budget is known for the card's memory: nothing is kept")
            });
            while self.drop_oldest((0, frame), counts).is_some() {}
            return;
        };
        self.going
            .retain(|going| figures.finished < going.started || frame < going.frame + GOING_FRAMES);
        if self.gives_way(figures) {
            let (mut count, mut bytes) = (0, 0);
            while let Some(dropped) = self.drop_oldest((figures.started, frame), counts) {
                count += 1;
                bytes += dropped;
            }
            way::gave(Cache::Kept, count, bytes);
            return;
        }
        let going: u64 = self.going.iter().map(|going| going.bytes).sum();
        let asked = (figures.used + figures.reserve()).saturating_sub(figures.target());
        let mut free = figures.free + going;
        while free < asked {
            let Some(bytes) = self.drop_oldest((figures.started, frame), counts) else {
                break;
            };
            free += bytes;
        }
    }

    /// The least recently kept texture leaves the store, its bytes going as
    /// of the submissions started and frame `at`: those bytes; none with
    /// nothing kept.
    fn drop_oldest(&mut self, (started, frame): (u64, u64), counts: &Counts) -> Option<u64> {
        let (_, name) = self.kept.pop_first()?;
        let stored = self.by_name.remove(&name)?;
        self.kept_bytes = self.kept_bytes.saturating_sub(stored.bytes);
        self.going.push_back(Going {
            started,
            frame,
            bytes: stored.bytes,
        });
        counts.add(Count::Dropped, 1);
        counts.add(Count::DroppedBytes, stored.bytes);
        Some(stored.bytes)
    }

    /// The textures kept and their bytes.
    pub(super) fn kept(&self) -> (usize, u64) {
        (self.kept.len(), self.kept_bytes)
    }

    /// The kept textures lying in `spots`, blocks leaving the card, leave
    /// the store, their bytes going as of the submissions started and frame
    /// `at`, dropped on the releasing thread, counted: how many, and their
    /// bytes.
    pub(super) fn drop_in(
        &mut self,
        spots: &[Spot],
        (started, frame): (u64, u64),
        counts: &Counts,
    ) -> (u64, u64) {
        let lying: Vec<u64> = self
            .kept
            .iter()
            .filter(|(_, name)| {
                self.by_name.get(name).is_some_and(|stored| {
                    stored
                        .levels
                        .made()
                        .and_then(|texture| texture.spot())
                        .is_some_and(|spot| spots.contains(&spot))
                })
            })
            .map(|(&since, _)| since)
            .collect();
        let mut dropped = (0, 0);
        let mut gone = Vec::new();
        for since in lying {
            let Some(name) = self.kept.remove(&since) else {
                continue;
            };
            let Some(stored) = self.by_name.remove(&name) else {
                continue;
            };
            self.kept_bytes = self.kept_bytes.saturating_sub(stored.bytes);
            self.going.push_back(Going {
                started,
                frame,
                bytes: stored.bytes,
            });
            dropped.0 += 1;
            dropped.1 += stored.bytes;
            gone.push(stored);
        }
        if !gone.is_empty() {
            crate::resource::release::elsewhere(gone);
        }
        counts.add(Count::KeptLeft, dropped.0);
        counts.add(Count::KeptLeftBytes, dropped.1);
        dropped
    }

    /// The users of the store's texture of `name`, 0 for none.
    pub(super) fn users(&self, name: Name) -> u32 {
        self.by_name.get(&name).map_or(0, |stored| stored.users)
    }

    /// The store's texture of `name` is `new` from now on where it was
    /// `old`, moved out of a block leaving the card.
    pub(super) fn moved(&mut self, name: Name, old: &Arc<Levels>, new: &Arc<Levels>) {
        if let Some(stored) = self
            .by_name
            .get_mut(&name)
            .filter(|stored| Arc::ptr_eq(&stored.levels, old))
        {
            stored.levels = Arc::clone(new);
        }
    }
}
