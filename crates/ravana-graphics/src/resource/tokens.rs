//! Streamed levels held on the card under tokens. Where the title's mip
//! streaming asked its pager for a range of title memory, a whole level set
//! or a texture's in-place memory, it is handed a token: bit 62, a 16-bit
//! generation and a 24-bit index, a value no canonical address has, so any
//! of the title's dereferences of it faults at once. The title's storage
//! reads of the levels land in transient buffers of the layer's; once every
//! byte of a buffer has landed, the worker that brought the last bytes
//! detiles the levels it holds into upload memory and queues their upload
//! into a texture made for that change, made there and then while the
//! card has room unless `RAVANA_LEVELS_AHEAD=0`, else by the drain that
//! sends the upload; at the change's completion card
//! copies bring over the levels it keeps from the token's texture, and the
//! token shows the new texture from the drain that sends its copies. A
//! change that drops levels, reading nothing, has its texture made by a
//! thread of its own unless `RAVANA_DROPS_AHEAD=0`, so the drain only
//! records its copy. The
//! title's streaming decisions, stamps, lists and pool count stay its own.
//!
//! A token is one range of the title's: a level set read whole into a range
//! of its own, one token per load, or a texture's in-place memory, one token
//! from its first residency to its release with its level set changing
//! under it. A piece of a range is named by its offset from the value the
//! title's memory field held for the range. A released index goes to the
//! back of a queue and its generation moves on, never to 0: a token used
//! after its release names nothing, nor ever one of generation 0.
//!
//! Locks: the layer's state, then the op queue's, never the other way;
//! detiling holds neither. Nothing here calls into the title. What the
//! design takes from the title and could be wrong is counted and said once
//! per kind.

mod buffers;
mod change;
mod detile;
mod drain;
mod drops;
mod kept;
mod line;
mod loaded;
mod ops;
mod record;
mod views;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use ravana_core::switches::{Flag, Rule};

pub use buffers::{Destination, Hold};
pub use detile::{Image, Levels, Shape, Staging, shape, shifted};
pub use drain::{Drained, RESTING, record_ahead, send, send_from, settle};
pub use drops::counts as drop_counts;
pub use kept::Figures;
pub use line::speak;
pub use loaded::take_placed;
pub use ops::{Op, Showing, ahead_of_readers};
pub use record::{Content, Kind, Range};
pub use views::{clamp_word, moved_view};

use buffers::{Buffer, Memory, cover};
use detile::{Detile, Detiled, Read};
use kept::Store;
use ops::Queue;
use record::{Name, Record};

use super::pool::Spot;
use crate::host::Host;

/// `RAVANA_KEPT_LEVELS`: `0` lets a token's texture go as soon as nothing
/// shows it; else complete textures are kept while the card has room.
static KEPT_LEVELS: Flag = Flag::new("RAVANA_KEPT_LEVELS", Rule::OnUnlessZero);

/// `RAVANA_KEPT_CHECK`: `1` still reads and detiles the levels a kept
/// texture answered, comparing them with it piece by piece.
static KEPT_CHECK: Flag = Flag::new("RAVANA_KEPT_CHECK", Rule::OnlyIfOne);

/// `RAVANA_KEPT_LET_GO`, on unless `0`: a texture whose users go while the
/// card's memory leaves no room for it goes at once rather than being kept
/// to be dropped at the next trim.
static KEPT_LET_GO: Flag = Flag::new("RAVANA_KEPT_LET_GO", Rule::OnUnlessZero);

/// `RAVANA_KEPT_UNDER_TARGET`, on unless `0`: a texture whose users go
/// while the card's use stands over the kept textures' target goes at once,
/// as the trim would drop it within the second.
static KEPT_UNDER_TARGET: Flag = Flag::new("RAVANA_KEPT_UNDER_TARGET", Rule::OnUnlessZero);

/// `RAVANA_WHOLE_LEVELS_STAY`, on unless `0`: a change that misses pieces
/// of its levels never takes the place of a complete texture a token
/// shows.
static WHOLE_LEVELS_STAY: Flag = Flag::new("RAVANA_WHOLE_LEVELS_STAY", Rule::OnUnlessZero);

/// `RAVANA_LEVELS_AHEAD`, on unless `0`: the texture a token's levels are
/// uploaded into is made on the worker that detiled them, while the card has room,
/// so the drain on the submitting thread only records copies and barriers;
/// the drain still makes any it finds unmade.
static LEVELS_AHEAD: Flag = Flag::new("RAVANA_LEVELS_AHEAD", Rule::OnUnlessZero);

/// The bit every token has set and no canonical address has.
pub const TOKEN_BIT: u64 = 1 << 62;

/// The bits of a token's index.
const INDEX_BITS: u32 = 24;

/// The bits of a token a view's record carries in place of an address:
/// the index and the generation above it.
pub const RECORD_BITS: u32 = INDEX_BITS + 16;

/// The mask of a token's index.
const INDEX_MASK: u64 = (1 << INDEX_BITS) - 1;

/// The mask of the bits a view's record carries.
const RECORD_MASK: u64 = (1 << RECORD_BITS) - 1;

/// Whether `value`, read where the title keeps a texture's memory, is a
/// token, of this layer's making or not.
pub const fn is_token(value: u64) -> bool {
    value & TOKEN_BIT != 0
}

/// The token of `index` and `generation`.
fn token_of(index: u32, generation: u16) -> u64 {
    TOKEN_BIT | u64::from(generation) << INDEX_BITS | u64::from(index)
}

/// The generation an index's next token takes after one of `generation`:
/// the next, past the largest back to 1, never 0.
const fn next_generation(generation: u16) -> u16 {
    let next = generation.wrapping_add(1);
    if next == 0 { 1 } else { next }
}

/// The index and generation of `value`, when it has a token's shape: bit
/// 62 and the record's bits, no other.
fn parts(value: u64) -> Option<(u32, u16)> {
    if !is_token(value) || value & !(TOKEN_BIT | RECORD_MASK) != 0 {
        return None;
    }
    let index = u32::try_from(value & INDEX_MASK).ok()?;
    let generation = u16::try_from(value >> INDEX_BITS & 0xFFFF).ok()?;
    Some((index, generation))
}

/// The bits a view's record carries for `value`, a token where a view's
/// address was: a value of another shape is carried with generation 0,
/// which names nothing.
pub fn record_bits(value: u64) -> u64 {
    match parts(value) {
        Some(_) => value & RECORD_MASK,
        None => value & INDEX_MASK,
    }
}

/// The token a view's record names by the bits [`record_bits`] gave.
pub const fn from_record(bits: u64) -> u64 {
    TOKEN_BIT | bits & RECORD_MASK
}

/// The words of a description of the title's as tokens key it: its two
/// padding words, 1 and 13, cleared.
pub fn key_of(description: &[u32; 14]) -> [u32; 14] {
    let mut key = *description;
    key[1] = 0;
    key[13] = 0;
    key
}

/// The levels a texture of description `key` has; 0 where no shape takes
/// it.
fn levels_of(key: &[u32; 14]) -> u32 {
    shape(key, 0).map_or(0, |shape| shape.layout().desc.mips)
}

/// What the layer counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    /// Whole tokens handed out.
    HandedWhole,
    /// In-place tokens handed out.
    HandedInPlace,
    /// Level sets grown.
    Grown,
    /// Level sets dropped to fewer levels.
    Shrunk,
    /// Tokens released.
    Released,
    /// Reads asked for.
    Reads,
    /// Their bytes.
    ReadBytes,
    /// Bytes detiled.
    DetiledBytes,
    /// Buffers left for a drain as the host had no upload memory.
    NoUpload,
    /// Pieces the layout could not detile.
    NotDetiled,
    /// Subresources copied on the card for the levels changes keep.
    CardCopies,
    /// Their bytes.
    CardBytes,
    /// Textures exchanged.
    Exchanged,
    /// Changes the store answered with a texture a token shows.
    FromShown,
    /// Changes the store answered with a kept texture.
    FromKept,
    /// Changes the store did not answer.
    NotFound,
    /// Reads not made for answered changes.
    ReadsSaved,
    /// Their bytes.
    ReadBytesSaved,
    /// Textures kept.
    KeptEntered,
    /// Kept textures dropped for the card's budget.
    Dropped,
    /// Their bytes.
    DroppedBytes,
    /// Kept textures that gave way to a newer one of their name.
    Superseded,
    /// Complete textures not indexed, another of their name having users.
    NotIndexed,
    /// Views of tokens the title wrote.
    Viewed,
    /// Drains that sent a list.
    Drains,
    /// Subresources uploaded by drains.
    Uploads,
    /// Textures whose slots were made again once the textures after them
    /// were ahead of every reader.
    Remade,
    /// Textures made by the worker that detiled the levels uploaded into
    /// them, `RAVANA_LEVELS_AHEAD`.
    MadeAhead,
    /// Ops the drains' thread recorded ahead of the drain that sends them,
    /// `RAVANA_DRAINS_AHEAD`.
    OpsAhead,
    /// Ops the drain recorded itself on the submitting thread.
    OpsAtDrain,
    /// Textures a drain made, finding them unmade.
    MadeByDrain,
    /// Resource objects asked for at a token, none made.
    ObjectsAsked,
    /// Pieces read again for a texture the store answered that matched it.
    KeptSame,
    /// Pieces read again for a texture the store answered that did not.
    KeptDifferent,
    /// Loaded tokens handed out.
    HandedLoaded,
    /// Loaded textures left on title memory: no shape, a host texture
    /// starting past level 0, or no upload memory.
    LoadedRefused,
    /// Bytes detiled at loaded textures' placements.
    LoadedBytes,
    /// Resource objects made at loaded tokens.
    LoadedObjects,
    /// Loaded tokens gone, named by neither field nor object.
    LoadedReleased,
    /// Level images taken from upload memory.
    ImagesStaged,
    /// Level images read back from the card.
    ImagesRead,
    /// Milliseconds readers waited for the card's.
    ImagesWaitedMs,
    /// Loaded tokens their memory field did not name when made, and no
    /// object either.
    NamedByNothing,
    /// Bytes of title pages given up whose contents the system may drop.
    PagesDiscarded,
    /// Bytes of title pages given up by being reset.
    PagesReset,
    /// Bytes of loaded textures' memory outside the arena, kept.
    PagesOutside,
    /// Textures tokens show moved out of blocks leaving the card.
    Moved,
    /// Their bytes.
    MovedBytes,
    /// Textures to move that found no room in the blocks that stay.
    MoveRefused,
    /// Textures to move left for a later sweep, the sweep's time for moves
    /// spent.
    MoveDeferred,
    /// Kept textures dropped as their blocks leave the card.
    KeptLeft,
    /// Their bytes.
    KeptLeftBytes,
    /// Textures let go as their users went, the card's memory leaving no
    /// room to keep them.
    LetGo,
    /// Their bytes.
    LetGoBytes,
    /// Of those, the ones let go as the card's use stood over the target.
    LetGoOver,
    /// Changes missing pieces of their levels that left the complete
    /// texture shown, `RAVANA_WHOLE_LEVELS_STAY`.
    KeptBack,
}

/// How many counts there are.
const COUNTS: usize = Count::KeptBack as usize + 1;

/// What the design takes from the title and could be wrong, counted and
/// said once each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Premise {
    /// A value of no token's shape, or a token never handed out.
    Unknown,
    /// A token used after its release.
    Stale,
    /// A view of another description than its token's.
    OtherDescription,
    /// Bytes past a buffer, at a token, straddling a buffer or landing
    /// twice.
    Outside,
    /// Reads not landed: a failed read, a release with reads to land, a
    /// view of levels whose reads have not landed.
    Unlanded,
    /// A piece the layout puts elsewhere than a read brought it, or none.
    Misplaced,
    /// A read or issue with no change open.
    NoChange,
    /// A streamed texture with no name: its textures are not kept.
    Unnamed,
    /// A name found with another description.
    KeptOtherDescription,
    /// A read made for a change the store answered.
    KeptRead,
    /// No budget known for the card's memory.
    NoBudget,
    /// A processor read of a texture whose memory is a token.
    ProcessorRead,
    /// Pieces read again for a texture the store answered differ from it.
    KeptDiffers,
    /// A loaded token used as a streamed one, or the other way.
    KindsMixed,
    /// A level of a loaded token the card did not give back.
    NotReadBack,
    /// A resource object at a loaded token made in a layout that writes,
    /// written through a view, or mapped for the processor.
    LoadedObject,
}

/// How many premises there are.
const PREMISES: usize = Premise::LoadedObject as usize + 1;

/// Whether each premise was said.
static SAID: [AtomicBool; PREMISES] = [const { AtomicBool::new(false) }; PREMISES];

/// The layer's counts and premises broken.
#[derive(Debug)]
struct Counts {
    /// By [`Count`], since the start.
    counts: [AtomicU64; COUNTS],
    /// By [`Premise`], since the start.
    premises: [AtomicU64; PREMISES],
}

impl Counts {
    /// Nothing counted.
    const fn new() -> Self {
        Self {
            counts: [const { AtomicU64::new(0) }; COUNTS],
            premises: [const { AtomicU64::new(0) }; PREMISES],
        }
    }

    /// Adds `by` to `count`.
    pub(super) fn add(&self, count: Count, by: u64) {
        self.counts[count as usize].fetch_add(by, Ordering::Relaxed);
    }

    /// Counts `premise` broken, said once with `what` happened.
    pub(super) fn premise(&self, premise: Premise, what: impl FnOnce() -> String) {
        self.premises[premise as usize].fetch_add(1, Ordering::Relaxed);
        if !SAID[premise as usize].swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", ?premise, what = what(), "a premise of the streamed levels on the card broke (said once; counted)");
        }
    }
}

/// What a change's opening and completion reach besides its record.
struct Reach<'a> {
    /// The store.
    pub(super) store: &'a mut Store,
    /// The op queue.
    queue: &'a Mutex<Queue>,
    /// The counts.
    pub(super) counts: &'a Counts,
    /// Whether textures are kept.
    pub(super) keep: bool,
    /// Whether the levels a texture of the store answered are still read
    /// and compared with it.
    pub(super) check: bool,
    /// Whether a level drop's texture is made by the drops' thread.
    pub(super) drops: bool,
    /// What a change missing pieces of its levels does to a complete
    /// texture the token shows.
    pub(super) missing: Missing,
}

/// What a change missing pieces of its levels does to a complete texture
/// its token shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Missing {
    /// It takes the texture's place, as any change does.
    Shown,
    /// It leaves the texture shown, `RAVANA_WHOLE_LEVELS_STAY`.
    LeftBack,
}

impl Reach<'_> {
    /// The op queue, locked.
    pub(super) fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// An index of tokens: the generation its next token takes, and its record.
#[derive(Debug)]
struct Slot {
    /// The generation of its token.
    generation: u16,
    /// The record, while its token lives.
    record: Option<Record>,
}

/// A texture to move out of a block leaving: its levels, its name in the
/// store, the tokens showing it and the slot it was found at.
type Moving = (Arc<Levels>, Option<Name>, Vec<u64>, usize);

/// The tokens, their buffers and the store, under the layer's lock.
#[derive(Debug, Default)]
struct State {
    /// The tokens' slots, by index.
    slots: Vec<Slot>,
    /// Indexes free, in the order they were freed.
    free: VecDeque<u32>,
    /// The transient buffers, by the address of their bytes.
    buffers: BTreeMap<usize, Buffer>,
    /// The store.
    store: Store,
    /// The slot the next move out of blocks leaving looks at first: the
    /// one after the last texture the move before stopped at.
    leave_from: usize,
}

/// A buffer whose every byte has landed, with what its detiling needs.
#[derive(Debug)]
struct Work {
    /// Its token.
    token: u64,
    /// Its change.
    change: u64,
    /// The change's texture.
    levels: Arc<Levels>,
    /// The levels the change brings.
    new: (u32, u32),
    /// Whether level 0 is kept as a plain image.
    cpu: bool,
    /// For a whole cube range from a first level past 0, the shape whose
    /// layout its bytes are in, and that first level.
    image: Option<(Arc<Shape>, u32)>,
    /// Where its bytes lie in the range's image.
    offset: u64,
    /// Its bytes.
    memory: Arc<Memory>,
    /// Whether the store answered its change: its pieces are compared with
    /// the store's texture, never uploaded.
    found: bool,
}

/// The record of `token` in `slots`, or the premise its use breaks.
fn record_in(slots: &mut [Slot], token: u64) -> Result<&mut Record, Premise> {
    let (index, generation) = parts(token).ok_or(Premise::Unknown)?;
    let slot = usize::try_from(index)
        .ok()
        .and_then(|index| slots.get_mut(index))
        .ok_or(Premise::Unknown)?;
    if generation == 0 {
        return Err(Premise::Unknown);
    }
    if slot.generation != generation {
        return Err(Premise::Stale);
    }
    slot.record.as_mut().ok_or(Premise::Stale)
}

/// The streamed levels' tokens, their buffers, changes and store, the op
/// queue and the tokens' entries.
#[derive(Debug)]
pub struct Layer {
    /// The tokens, buffers and store.
    state: Mutex<State>,
    /// The ops and entries.
    queue: Mutex<Queue>,
    /// Buffers landed whole that wait for upload memory.
    deferred: Mutex<Vec<Work>>,
    /// Buffers registered and not landed: with none, a storage request's
    /// destination is title memory with no look at them.
    live: AtomicU64,
    /// Its counts.
    counts: Counts,
    /// Whether complete textures are kept in the store.
    keep: bool,
    /// Whether the levels a texture of the store answered are still read,
    /// detiled and compared with it.
    check: bool,
    /// Which textures are made ahead of the drain.
    ahead: Ahead,
    /// What a change missing pieces of its levels does to a complete
    /// texture a token shows.
    missing: Missing,
    /// The ops recorded ahead of the next drain into the list it sends.
    recorded: Mutex<drain::Recorded>,
}

/// Which of a layer's textures are made ahead of the drain that sends
/// their copies.
#[derive(Debug, Clone, Copy, Default)]
struct Ahead {
    /// The texture levels are uploaded into, by the worker that detiled
    /// them.
    upgrades: bool,
    /// A level drop's texture, by the drops' thread.
    drops: bool,
}

impl Layer {
    /// A layer with no token, keeping complete textures with `keep`.
    pub fn new(keep: bool) -> Self {
        Self {
            state: Mutex::new(State::default()),
            queue: Mutex::new(Queue::default()),
            deferred: Mutex::new(Vec::new()),
            live: AtomicU64::new(0),
            counts: Counts::new(),
            keep,
            check: false,
            ahead: Ahead::default(),
            missing: Missing::Shown,
            recorded: Mutex::new(drain::Recorded::default()),
        }
    }

    /// The layer, a change missing pieces of its levels leaving the
    /// complete texture a token shows when `stays`.
    #[must_use]
    pub fn staying_whole(mut self, stays: bool) -> Self {
        self.missing = if stays {
            Missing::LeftBack
        } else {
            Missing::Shown
        };
        self
    }

    /// The layer, the levels a texture of the store answered still read,
    /// detiled and compared with it piece by piece when `check`.
    #[must_use]
    pub fn checking(mut self, check: bool) -> Self {
        self.check = check;
        self
    }

    /// The layer, the texture levels are uploaded into made by the worker
    /// that detiled them when `ahead`, as `Layer::make_ahead` makes them.
    #[must_use]
    pub fn making_ahead(mut self, ahead: bool) -> Self {
        self.ahead.upgrades = ahead;
        self
    }

    /// The layer, the texture of a change dropping levels made by the drops'
    /// thread when `drops`, ahead of the drain.
    #[must_use]
    pub fn making_drops_ahead(mut self, drops: bool) -> Self {
        self.ahead.drops = drops;
        self
    }

    /// The layer, a texture of its store whose users go let go at once
    /// while the card's memory leaves no room for it when `let_go`.
    #[must_use]
    pub fn letting_go(mut self, let_go: bool) -> Self {
        self.state
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .store
            .letting_go(let_go);
        self
    }

    /// The layer, its store keeping a texture whose users go only while the
    /// card's use stands at or under the target when `under_target`.
    #[must_use]
    pub fn keeping_under_target(mut self, under_target: bool) -> Self {
        self.state
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .store
            .keeping_under_target(under_target);
        self
    }

    /// The layer, its store giving way with the caches on the card when
    /// `giving_way` (`crate::memory::way`): past the kept levels' line it
    /// drops every texture kept and lets one whose users go go at once.
    #[must_use]
    pub fn giving_way(mut self, giving_way: bool) -> Self {
        self.state
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .store
            .giving_way(giving_way);
        self
    }

    /// Makes on this thread, which detiled levels to upload into `levels`,
    /// the texture they go into, while the layer makes them ahead, the card
    /// has room and a host device is there, so the drain on the submitting
    /// thread finds it made and only records its copies and barriers:
    /// counted when made. Left to the drain, which trims the kept textures
    /// first, while the card has no room.
    fn make_ahead(&self, levels: &Levels) {
        if !self.ahead.upgrades
            || levels.made().is_some()
            || levels.unmade()
            || !crate::resource::room::has_room()
        {
            return;
        }
        let Some(host) = crate::host::made() else {
            return;
        };
        if levels.texture(host).is_some() {
            self.counts.add(Count::MadeAhead, 1);
        }
    }

    /// Whether complete textures are kept.
    pub fn keeps(&self) -> bool {
        self.keep
    }

    /// The state, locked.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The op queue, locked.
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What changes reach, with `store`.
    fn reach<'a>(&'a self, store: &'a mut Store) -> Reach<'a> {
        Reach {
            store,
            queue: &self.queue,
            counts: &self.counts,
            keep: self.keep,
            check: self.check,
            drops: self.ahead.drops,
            missing: self.missing,
        }
    }

    /// A token for `range`, its first change open until [`Layer::issued`];
    /// never 0, and [`TOKEN_BIT`] alone, naming nothing, when every index
    /// is in use.
    pub fn hand_out(&self, range: &Range) -> u64 {
        let handed = match range.kind {
            Kind::Whole => Count::HandedWhole,
            Kind::InPlace => Count::HandedInPlace,
            Kind::Loaded => {
                let texinfo = range.texinfo;
                self.counts.premise(Premise::KindsMixed, || {
                    format!("texinfo {texinfo:#x} was handed out streamed with the loaded kind")
                });
                Count::HandedLoaded
            }
        };
        self.counts.add(handed, 1);
        let key = key_of(&range.description);
        if range.content.is_none() && !range.cpu_read {
            let texinfo = range.texinfo;
            self.counts.premise(Premise::Unnamed, || {
                format!(
                    "texinfo {texinfo:#x} was handed out with no name: its textures are not kept"
                )
            });
        }
        let mut record = Record::new(range, key);
        let levels = levels_of(&key);
        let mut state = self.state();
        change::open(
            &mut record,
            &mut self.reach(&mut state.store),
            range.first,
            (range.first, levels.max(range.first)),
        );
        self.insert(&mut state, record)
    }

    /// `record` under a token of its own: [`TOKEN_BIT`] alone when every
    /// index is in use (said).
    fn insert(&self, state: &mut State, record: Record) -> u64 {
        let index = match state.free.pop_front() {
            Some(index) => index,
            None if state.slots.len() < 1 << INDEX_BITS => {
                state.slots.push(Slot {
                    generation: 1,
                    record: None,
                });
                u32::try_from(state.slots.len() - 1).unwrap_or(0)
            }
            None => {
                self.counts.premise(Premise::Unknown, || {
                    String::from(
                        "every token index is in use: a token naming nothing was handed out",
                    )
                });
                change::let_go(&record, &mut self.reach(&mut state.store));
                return TOKEN_BIT;
            }
        };
        let Some(slot) = usize::try_from(index)
            .ok()
            .and_then(|index| state.slots.get_mut(index))
        else {
            return TOKEN_BIT;
        };
        slot.record = Some(record);
        token_of(index, slot.generation)
    }

    /// The in-place `token`'s level set becomes the levels from `first` on:
    /// fewer than it holds a growth, whose reads follow; more a drop, with
    /// no read. It shows its levels as before until the change completes,
    /// in its turn after the changes opened before it.
    pub fn set_levels(&self, token: u64, first: u32) {
        let mut state = self.state();
        let State { slots, store, .. } = &mut *state;
        let record = match record_in(slots, token) {
            Ok(record) if record.loaded.is_some() => {
                self.counts.premise(Premise::KindsMixed, || {
                    format!("levels from {first} set on the loaded token {token:#x}")
                });
                return;
            }
            Ok(record) => record,
            Err(premise) => {
                self.counts
                    .premise(premise, || format!("levels from {first} set on {token:#x}"));
                return;
            }
        };
        let before = record.target;
        let changed = if first < before {
            Count::Grown
        } else {
            Count::Shrunk
        };
        self.counts.add(changed, 1);
        change::open(
            record,
            &mut self.reach(store),
            first,
            (first, before.max(first)),
        );
    }

    /// Whether the storage reads of `token`'s open change are to be made:
    /// not for one the store answered. A token not known reads, as the
    /// read counts it.
    pub fn wants_reads(&self, token: u64) -> bool {
        let mut state = self.state();
        match record_in(&mut state.slots, token) {
            Ok(record) => {
                self.check
                    || !record
                        .changes
                        .back()
                        .is_some_and(|change| !change.issued && change.found)
            }
            Err(_) => true,
        }
    }

    /// No read of `bytes` was made for a change the store answered.
    pub fn not_read(&self, bytes: u64) {
        self.counts.add(Count::ReadsSaved, 1);
        self.counts.add(Count::ReadBytesSaved, bytes);
    }

    /// The destination of one read of `token`'s open change: zeroed memory
    /// of `len` bytes for the bytes its range holds from `offset`, which
    /// the title's read is issued with. Never 0: for a token not known, or
    /// with no change open, the bytes are dropped once they have landed
    /// (said).
    pub fn read_into(&self, token: u64, offset: u64, len: u64) -> usize {
        if len == 0 {
            return std::ptr::NonNull::<u8>::dangling().as_ptr().addr();
        }
        self.counts.add(Count::Reads, 1);
        self.counts.add(Count::ReadBytes, len);
        let memory = Memory::zeroed(usize::try_from(len).unwrap_or(0));
        let at = memory.at();
        let mut state = self.state();
        let change = self.change_read(&mut state.slots, token, (offset, len));
        state
            .buffers
            .insert(at, Buffer::new(token, change, offset, memory));
        self.live.fetch_add(1, Ordering::AcqRel);
        at
    }

    /// The change of `token` a read of `len` bytes from `offset` is for, one
    /// more buffer of it open; none, said, for a token not known, a change
    /// the store answered, or none open. A read past the range is said.
    fn change_read(
        &self,
        slots: &mut [Slot],
        token: u64,
        (offset, len): (u64, u64),
    ) -> Option<u64> {
        let record = match record_in(slots, token) {
            Ok(record) => record,
            Err(premise) => {
                self.counts.premise(premise, || {
                    format!("a read of {len:#x} bytes at {offset:#x} into {token:#x}")
                });
                return None;
            }
        };
        if offset.saturating_add(len) > record.range.size {
            let size = record.range.size;
            self.counts.premise(Premise::Outside, || {
                format!("a read of {len:#x} bytes at {offset:#x} into {token:#x} runs past its range of {size:#x}")
            });
        }
        match record.changes.back_mut().filter(|change| !change.issued) {
            Some(change) if change.found && !self.check => {
                self.counts.premise(Premise::KeptRead, || {
                    format!("a read into {token:#x} for a change the store answered")
                });
                None
            }
            Some(change) => {
                change.open += 1;
                Some(change.id)
            }
            None => {
                self.counts.premise(Premise::NoChange, || {
                    format!("a read into {token:#x} with no change open")
                });
                None
            }
        }
    }

    /// Every read of `token`'s open change was asked for: it completes once
    /// they have all landed, at once with none.
    pub fn issued(&self, token: u64) {
        let mut state = self.state();
        let State { slots, store, .. } = &mut *state;
        let record = match record_in(slots, token) {
            Ok(record) => record,
            Err(premise) => {
                self.counts
                    .premise(premise, || format!("{token:#x} issued"));
                return;
            }
        };
        let Some(open) = record
            .changes
            .iter_mut()
            .rev()
            .find(|change| !change.issued)
        else {
            self.counts.premise(Premise::NoChange, || {
                format!("{token:#x} issued with no change open")
            });
            return;
        };
        open.issued = true;
        change::advance(token, record, &mut self.reach(store));
    }

    /// Whether a read into `token` is still to land.
    pub fn reads_pending(&self, token: u64) -> bool {
        let mut state = self.state();
        match record_in(&mut state.slots, token) {
            Ok(record) => record.reads_pending(),
            Err(premise) => {
                self.counts
                    .premise(premise, || format!("reads pending asked of {token:#x}"));
                false
            }
        }
    }

    /// `token` is the title's no longer: its record goes, its index is
    /// free, and its entry leaves. Its buffers still to land are dropped as
    /// they land (said).
    pub fn release(&self, token: u64) {
        let mut state = self.state();
        {
            let State { slots, store, .. } = &mut *state;
            let record = match record_in(slots, token) {
                Ok(record) => record,
                Err(premise) => {
                    self.counts
                        .premise(premise, || format!("{token:#x} released"));
                    return;
                }
            };
            if record.reads_pending() {
                self.counts.premise(Premise::Unlanded, || {
                    format!("{token:#x} released with reads still to land: dropped as they land")
                });
            }
            change::let_go(record, &mut self.reach(store));
        }
        self.counts.add(Count::Released, 1);
        self.free(&mut state, token);
    }

    /// `token`'s record goes and its index is free, its generation moved on;
    /// its entry leaves with it.
    fn free(&self, state: &mut State, token: u64) {
        let Some((index, _)) = parts(token) else {
            return;
        };
        let Some(slot) = usize::try_from(index)
            .ok()
            .and_then(|index| state.slots.get_mut(index))
        else {
            return;
        };
        slot.record = None;
        slot.generation = next_generation(slot.generation);
        state.free.push_back(index);
        self.queue().released(token);
    }

    /// Where a storage request writing `len` bytes at `at` writes them,
    /// asked at its enqueue and kept with it to its end: title memory with
    /// no buffer registered, one atomic load; a buffer holding them whole,
    /// held from now on; refused at a token or straddling a buffer (said).
    pub fn destination(&self, at: usize, len: usize) -> Destination {
        if is_token(u64::try_from(at).unwrap_or(0)) {
            self.counts.premise(Premise::Outside, || {
                format!("a read names {at:#x}, a token, as its destination")
            });
            return Destination::Refused;
        }
        if self.live.load(Ordering::Acquire) == 0 {
            return Destination::Title;
        }
        let end = at.saturating_add(len);
        let state = self.state();
        let before = state
            .buffers
            .range(..=at)
            .next_back()
            .filter(|(start, buffer)| **start + buffer.memory.size() > at);
        let after = (end > at + 1)
            .then(|| state.buffers.range(at + 1..end).next())
            .flatten();
        match (before, after) {
            (Some((start, buffer)), None) if end <= start + buffer.memory.size() => {
                Destination::Buffer(Hold::new(Arc::clone(&buffer.memory), at - start, len))
            }
            (None, None) => Destination::Title,
            _ => {
                self.counts.premise(Premise::Outside, || {
                    format!("a read into {at:#x}+{len:#x} straddles a token's buffer")
                });
                Destination::Refused
            }
        }
    }

    /// A storage request into `destination` ended, `ok` or failed, on its
    /// worker, before the status entry after it is written: the bytes it
    /// names in a buffer have landed; a buffer whose every byte has then
    /// landed is detiled here, its upload queued and the changes it
    /// completes completed. The request's hold goes at the end.
    pub fn landed(&self, destination: Destination, ok: bool) {
        self.landed_with(destination, ok, &Staging::upload);
    }

    /// [`Layer::landed`], upload memory taken from `staging`.
    fn landed_with(
        &self,
        destination: Destination,
        ok: bool,
        staging: &dyn Fn(u64) -> Option<Staging>,
    ) {
        let Destination::Buffer(hold) = destination else {
            return;
        };
        if hold.bytes().1 == 0 {
            return;
        }
        if let Some(work) = self.land(&hold, ok) {
            drop(hold);
            self.detile_work(work, staging);
        }
    }

    /// Notes the bytes `hold` names in its buffer landed, `ok` or not: the
    /// buffer's work once its every byte has, taken out of the map; none
    /// before, or for a buffer whose bytes are dropped, or one with nothing
    /// to detile, whose change goes on without it.
    fn land(&self, hold: &Hold, ok: bool) -> Option<Work> {
        let mut state = self.state();
        let start = hold.memory().at();
        let (from, len) = hold.bytes();
        let Some(buffer) = state.buffers.get_mut(&start) else {
            self.counts.premise(Premise::Outside, || {
                format!("{len:#x} bytes at {from:#x} of a buffer at {start:#x} landed after all its bytes had")
            });
            return None;
        };
        let size = buffer.memory.size();
        if from.saturating_add(len) > size {
            self.counts.premise(Premise::Outside, || {
                format!("{len:#x} bytes at {from:#x} of a buffer of {size:#x} landed past it")
            });
            return None;
        }
        let (added, twice) = cover(&mut buffer.landed, from, from + len);
        buffer.covered += added;
        buffer.failed |= !ok;
        if twice {
            self.counts.premise(Premise::Outside, || {
                format!("{len:#x} bytes at {from:#x} of a buffer of {size:#x} had landed before: counted once")
            });
        }
        if buffer.covered < size {
            return None;
        }
        let buffer = state.buffers.remove(&start)?;
        self.live.fetch_sub(1, Ordering::AcqRel);
        self.work_of(&mut state, buffer)
    }

    /// The work of `buffer`, whose every byte has landed; none when its
    /// token or change is gone, or when it failed or its change has no
    /// texture, the change then going on without it.
    fn work_of(&self, state: &mut State, buffer: Buffer) -> Option<Work> {
        let token = buffer.token;
        if buffer.failed {
            self.counts.premise(Premise::Unlanded, || {
                format!("a read into {token:#x} failed: its levels are not uploaded")
            });
        }
        let State { slots, store, .. } = state;
        let record = record_in(slots, token).ok()?;
        let id = buffer.change?;
        let (key, shifted, cpu) = (record.key, record.range.shifted, record.range.cpu_read);
        let change = record.changes.iter_mut().find(|change| change.id == id)?;
        if let (Some(levels), false) = (change.levels.clone(), buffer.failed) {
            let image = (shifted && change.first > 0)
                .then(|| self.image_of(&key, change.first, token))
                .flatten();
            return Some(Work {
                token,
                change: id,
                levels,
                new: change.new,
                cpu,
                image,
                offset: buffer.offset,
                memory: buffer.memory,
                found: change.found,
            });
        }
        change.open = change.open.saturating_sub(1);
        change::advance(token, record, &mut self.reach(store));
        None
    }

    /// The shape a whole cube range of `key` from `first` has its bytes in,
    /// with `first`; none, said, when no shape takes it, its bytes then
    /// detiled by the full layout.
    fn image_of(&self, key: &[u32; 14], first: u32, token: u64) -> Option<(Arc<Shape>, u32)> {
        let image = shifted(key, first).map(|shape| (shape, first));
        if image.is_none() {
            self.counts.premise(Premise::Misplaced, || {
                format!("no console layout takes {token:#x}'s description cut to level {first}: its read is detiled by the full one")
            });
        }
        image
    }

    /// Detiles `work`'s bytes into upload memory from `staging`, then
    /// queues its upload and moves its change on; without upload memory it
    /// waits for a drain.
    fn detile_work(&self, work: Work, staging: &dyn Fn(u64) -> Option<Staging>) {
        let outcome = {
            let bytes = unsafe { work.memory.bytes() };
            let read = Read {
                new: work.new,
                offset: work.offset,
                bytes,
                image: work
                    .image
                    .as_ref()
                    .map(|(shape, first)| (shape.layout(), *first)),
                cpu: work.cpu,
                check: self.check,
            };
            let plain: &dyn Fn(u64) -> Option<Staging> = &Staging::plain;
            let staging = if work.found { plain } else { staging };
            detile::detile(work.levels.shape(), &read, staging)
        };
        match outcome {
            Detile::Done(detiled) => {
                if !work.found && detiled.upload.is_some() {
                    self.make_ahead(&work.levels);
                }
                self.finish(work, detiled);
            }
            Detile::NoMemory => {
                self.counts.add(Count::NoUpload, 1);
                self.deferred
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(work);
            }
        }
    }

    /// Queues what detiling `work` made, then notes its pieces done, its
    /// buffer landed and its change moved on, under the layer's lock; a
    /// token released meanwhile drops it.
    fn finish(&self, work: Work, detiled: Detiled) {
        self.counts.add(Count::DetiledBytes, detiled.bytes);
        self.counts.add(Count::NotDetiled, detiled.failed);
        let Work {
            token,
            change,
            levels,
            offset,
            memory,
            found,
            ..
        } = work;
        if detiled.misplaced {
            let size = memory.size();
            self.counts.premise(Premise::Misplaced, || {
                format!("a read of {size:#x} bytes at {offset:#x} into {token:#x} holds not whole the levels it brings where the layout puts them: what it does not hold whole is not uploaded")
            });
        }
        drop(memory);
        let mut state = self.state();
        let State { slots, store, .. } = &mut *state;
        let Ok(record) = record_in(slots, token) else {
            return;
        };
        if !found && let Some((staging, copies)) = detiled.upload {
            self.queue().push(Op::Upload {
                into: Arc::clone(&levels),
                staging: Arc::new(staging),
                copies,
            });
        }
        record.cpu_slices.extend(detiled.cpu);
        if record.range.cpu_read && record.cpu_image.is_none() {
            record.cpu_image = detile::image_of(levels.shape(), &record.cpu_slices);
        }
        let Some(open) = record.changes.iter_mut().find(|open| open.id == change) else {
            return;
        };
        open.done.extend(detiled.done);
        open.hashes.extend(detiled.hashes);
        open.open = open.open.saturating_sub(1);
        change::advance(token, record, &mut self.reach(store));
    }

    /// Detiles again the buffers that waited for upload memory, as a drain
    /// does before it takes the ops: those still without it wait for the
    /// next. How many went.
    pub fn retry(&self) -> usize {
        self.retry_with(&Staging::upload)
    }

    /// [`Layer::retry`], upload memory taken from `staging`.
    fn retry_with(&self, staging: &dyn Fn(u64) -> Option<Staging>) -> usize {
        let waiting =
            std::mem::take(&mut *self.deferred.lock().unwrap_or_else(PoisonError::into_inner));
        let tried = waiting.len();
        for work in waiting {
            self.detile_work(work, staging);
        }
        tried.saturating_sub(
            self.deferred
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .len(),
        )
    }

    /// The ops waiting for the drain, in their order.
    pub fn take(&self) -> Vec<Op> {
        self.queue().take()
    }

    /// The first ops waiting for the drain, at least `most` where as many
    /// wait and to the end of the last one's exchange, in their order.
    pub fn take_front(&self, most: usize) -> Vec<Op> {
        self.queue().take_front(most)
    }

    /// The list recorded ahead of the next drain, held.
    fn recorded(&self) -> MutexGuard<'_, drain::Recorded> {
        self.recorded.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts `ops`, taken by a drain that could not send them, back ahead of
    /// those queued since.
    pub fn put_back(&self, ops: Vec<Op>) {
        self.queue().put_back(ops);
    }

    /// Whether ops wait for a drain.
    pub fn has_ops(&self) -> bool {
        self.queue().has_ops()
    }

    /// The texture a slot of `token` made now shows, the card having
    /// finished every submission to `finished`: the newest whose copies are
    /// ahead of every list that can read the slot; none while none is.
    pub fn readable(&self, token: u64, finished: u64) -> Option<Showing> {
        self.queue().readable(token, finished)
    }

    /// The texture a slot of `token` read only by lists recorded from now on
    /// shows: its newest, made now on `host` if nothing made it before, whose
    /// copies a drain ahead of those lists sends, or sent already; where the
    /// host has no memory for that one, the newest shown that it made; none
    /// while the token has none.
    pub fn newest(&self, token: u64, host: &Host) -> Option<Showing> {
        let (newest, made) = self.queue().newest(token)?;
        if newest.levels.texture(host).is_some() {
            return Some(newest);
        }
        made
    }

    /// Whether the tokens `shown` and `written` stand for one streamed
    /// texture at two residencies: the same token, or two live tokens of one
    /// texinfo the title streams whole or in place, as a swap's old and new
    /// ranges are. A loaded token's texture is its own, and a released
    /// token's is no other's: the slot its view showed may have gone to
    /// another texture since.
    pub fn same_texture(&self, shown: u64, written: u64) -> bool {
        if shown == written {
            return true;
        }
        let mut state = self.state();
        let mut streamed = |token| {
            record_in(&mut state.slots, token)
                .ok()
                .filter(|record| record.range.kind != Kind::Loaded)
                .map(|record| record.range.texinfo)
        };
        let was = streamed(shown);
        was.is_some() && was == streamed(written)
    }

    /// The tokens whose slots are to be made again now, the card having
    /// finished every submission to `finished`, each with the textures shown
    /// before the one it shows now, which their slots may still show.
    pub fn due(&self, finished: u64) -> Vec<(u64, Vec<Showing>)> {
        self.queue().due(finished)
    }

    /// A resource object was asked for at a token: none is made, counted.
    pub fn object_asked(&self) {
        self.counts.add(Count::ObjectsAsked, 1);
    }

    /// The processor was to read a texture whose memory is `token`, which
    /// no texture read through title memory may be: said.
    pub fn read_of(&self, token: u64) {
        self.counts.premise(Premise::ProcessorRead, || {
            format!("a processor read of a texture whose memory is the token {token:#x}")
        });
    }

    /// The title wrote a view of `token` from first level `first` with the
    /// resource words `resource`: counted, and said when they are of another
    /// description than the token's, or when the view asks levels the token
    /// shows none of while a change bringing them is still open, the title
    /// having swapped them in before their reads landed.
    pub fn viewed(&self, token: u64, resource: &[u32; 14], first: u32) {
        self.counts.add(Count::Viewed, 1);
        let mut state = self.state();
        let record = match record_in(&mut state.slots, token) {
            Ok(record) => record,
            Err(premise) => {
                self.counts
                    .premise(premise, || format!("a view of {token:#x} written"));
                return;
            }
        };
        if key_of(resource) != record.key {
            let (texinfo, key) = (record.range.texinfo, record.key);
            self.counts.premise(Premise::OtherDescription, || {
                format!("a view of {token:#x} (texinfo {texinfo:#x}) with description {resource:x?}, not the token's {key:x?}")
            });
        }
        let early = record
            .shown
            .as_ref()
            .is_some_and(|shown| first < shown.first)
            && record.changes.iter().any(|change| change.first <= first);
        if early {
            self.counts.premise(Premise::Unlanded, || {
                format!("a view of {token:#x} from level {first}, whose reads have not all landed")
            });
        }
    }

    /// A drain sent `levels`' copies ahead of submission `number`'s lists:
    /// noted on it, the first number staying, and waiting behind `token`'s
    /// entry it is the entry from now on. Whether the entry changed.
    pub fn sent(&self, token: u64, levels: &Arc<Levels>, number: u64) -> bool {
        levels.note_sent(number);
        {
            let mut state = self.state();
            if let Ok(record) = record_in(&mut state.slots, token)
                && let Some(loaded) = record.loaded.as_mut()
            {
                loaded.staging = None;
            }
        }
        self.queue().sent(token, levels)
    }

    /// The texture `token`'s slots show.
    pub fn shown(&self, token: u64) -> Option<Showing> {
        self.queue().shown(token)
    }

    /// The plain image of level 0 kept for `token`, handed out with
    /// processor reads; none until level 0 was detiled for it.
    pub fn cpu_image(&self, token: u64) -> Option<Image> {
        let mut state = self.state();
        match record_in(&mut state.slots, token) {
            Ok(record) => record.cpu_image.clone(),
            Err(premise) => {
                self.counts
                    .premise(premise, || format!("the image of {token:#x} asked for"));
                None
            }
        }
    }

    /// Moves the textures tokens show out of the card's blocks leaving,
    /// `spots`, on `host`, `most` of them at most, and drops the kept
    /// textures lying there: a texture moved is made again of its shape in
    /// the free space of the blocks that stay, no block made for it, every
    /// piece it holds copied into it on the card ahead of the submission
    /// that follows, and each token showing it shows the new one once
    /// those copies have run, its slots made again as a change's are; the
    /// store's entry of its name follows it. A loaded token's texture
    /// stays, as does one the store holds for a change not complete yet.
    /// Counted; the textures moved, with their bytes.
    pub fn leave(&self, host: &Host, spots: &[Spot], most: usize) -> (u64, u64) {
        self.leave_while(host, spots, most, || true)
    }

    /// As [`Layer::leave`], going on to the next texture after each only
    /// while `going` says so, one at the least: the textures left are
    /// counted as left for a later sweep, which looks at the first of them
    /// first, the slots before it after the rest.
    pub fn leave_while(
        &self,
        host: &Host,
        spots: &[Spot],
        most: usize,
        going: impl Fn() -> bool,
    ) -> (u64, u64) {
        if spots.is_empty() {
            return (0, 0);
        }
        let started = crate::host::signalled();
        let frame = crate::queue::presents();
        let mut state = self.state();
        let from = state.leave_from;
        let State { slots, store, .. } = &mut *state;
        store.drop_in(spots, (started, frame), &self.counts);
        let mut groups: Vec<Moving> = Vec::new();
        let mut found: HashMap<usize, usize> = HashMap::new();
        let from = if from < slots.len() { from } else { 0 };
        let order = (from..slots.len()).chain(0..from);
        for (index, slot) in order.map(|index| (index, &slots[index])) {
            let Some(record) = slot
                .record
                .as_ref()
                .filter(|record| record.loaded.is_none())
            else {
                continue;
            };
            let Some(shown) = record.shown.as_ref() else {
                continue;
            };
            let leaving = shown
                .levels
                .made()
                .and_then(|texture| texture.spot())
                .is_some_and(|spot| spots.contains(&spot));
            let Some(index) = u32::try_from(index).ok().filter(|_| leaving) else {
                continue;
            };
            let token = token_of(index, slot.generation);
            let key = Arc::as_ptr(&shown.levels).addr();
            if let Some(&at) = found.get(&key) {
                groups[at].2.push(token);
            } else if groups.len() < most {
                found.insert(key, groups.len());
                let place = usize::try_from(index).unwrap_or(0);
                groups.push((
                    Arc::clone(&shown.levels),
                    record.shown_name,
                    vec![token],
                    place,
                ));
            }
        }
        let reach = self.reach(store);
        let mut moved = (0_u64, 0_u64);
        let total = groups.len();
        let mut next = None;
        for (done, (old, name, tokens, place)) in groups.into_iter().enumerate() {
            if done > 0 && !going() {
                next = Some((place, total - done));
                break;
            }
            let shown_by = u32::try_from(tokens.len()).unwrap_or(u32::MAX);
            if name.is_some_and(|name| reach.store.users(name) != shown_by) {
                continue;
            }
            let levels = Levels::new(Arc::clone(old.shape()));
            if super::copies::in_holes(|| levels.texture(host).is_none()) {
                self.counts.add(Count::MoveRefused, 1);
                continue;
            }
            let mut ops = vec![Op::Copy {
                from: Arc::clone(&old),
                into: Arc::clone(&levels),
                pairs: change::every_piece(old.shape()),
            }];
            for token in tokens {
                if let Ok(record) = record_in(slots, token) {
                    change::show_moved(token, record, &reach, &levels, std::mem::take(&mut ops));
                }
            }
            if let Some(name) = name {
                reach.store.moved(name, &old, &levels);
            }
            moved.0 += 1;
            moved.1 += levels.bytes().unwrap_or(0);
        }
        reach.counts.add(Count::Moved, moved.0);
        reach.counts.add(Count::MovedBytes, moved.1);
        if let Some((_, left)) = next {
            let left = u64::try_from(left).unwrap_or(u64::MAX);
            reach.counts.add(Count::MoveDeferred, left);
        }
        if let Some((place, _)) = next {
            state.leave_from = place;
        }
        moved
    }

    /// Trims the store against `figures`, at most once in frame `frame`.
    pub fn trim(&self, figures: Option<&Figures>, frame: u64) {
        let mut state = self.state();
        state.store.trim(figures, frame, &self.counts);
    }

    /// Trims the store at most once in frame `frame`, against what
    /// `figures` gives, asked with no lock held and only when a texture is
    /// kept and the store was not looked at in that frame.
    pub fn trim_with(&self, frame: u64, figures: impl FnOnce() -> Option<Figures>) {
        if !self.state().store.due(frame) {
            return;
        }
        let figures = figures();
        self.trim(figures.as_ref(), frame);
    }

    /// The figures the store was last trimmed by; none before.
    pub fn figures(&self) -> Option<Figures> {
        self.state().store.figures()
    }

    /// What `count` reached since the start.
    pub fn count(&self, count: Count) -> u64 {
        self.counts.counts[count as usize].load(Ordering::Relaxed)
    }

    /// How often `premise` broke since the start.
    pub fn broken(&self, premise: Premise) -> u64 {
        self.counts.premises[premise as usize].load(Ordering::Relaxed)
    }

    /// Tokens alive, buffers not landed, buffers waiting for upload memory,
    /// textures waiting for their drains, and the textures kept with their
    /// bytes.
    pub fn gauges(&self) -> Gauges {
        let (tokens, kept) = {
            let state = self.state();
            let alive = state
                .slots
                .iter()
                .filter(|slot| slot.record.is_some())
                .count();
            (alive, state.store.kept())
        };
        Gauges {
            tokens,
            buffers: self.live.load(Ordering::Acquire),
            deferred: self
                .deferred
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .len(),
            waiting: self.queue().waiting(),
            kept: kept.0,
            kept_bytes: kept.1,
        }
    }
}

/// What the layer holds now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gauges {
    /// Tokens alive.
    pub tokens: usize,
    /// Buffers not landed.
    pub buffers: u64,
    /// Buffers landed whole waiting for upload memory.
    pub deferred: usize,
    /// Textures waiting for the drains that send their copies.
    pub waiting: usize,
    /// Textures kept.
    pub kept: usize,
    /// Their bytes.
    pub kept_bytes: u64,
}

/// The run's layer, keeping complete textures unless
/// `RAVANA_KEPT_LEVELS=0` and letting one go at once while the card has no
/// room for it unless `RAVANA_KEPT_LET_GO=0`, or stands over the target unless
/// `RAVANA_KEPT_UNDER_TARGET=0`, or past the kept levels' line while the
/// caches on the card give way (`crate::memory::way`), comparing the levels
/// a kept texture answered with it at `RAVANA_KEPT_CHECK=1`, making the
/// textures levels go into
/// where they were detiled unless `RAVANA_LEVELS_AHEAD=0` and those of level
/// drops on the drops' thread unless `RAVANA_DROPS_AHEAD=0`; tokens are
/// handed out only with the card levels.
static LAYER: LazyLock<Layer> = LazyLock::new(|| {
    Layer::new(KEPT_LEVELS.on())
        .letting_go(KEPT_LET_GO.on())
        .keeping_under_target(KEPT_UNDER_TARGET.on())
        .giving_way(crate::memory::way::on())
        .checking(KEPT_CHECK.on())
        .making_ahead(LEVELS_AHEAD.on())
        .making_drops_ahead(drops::switched_on())
        .staying_whole(WHOLE_LEVELS_STAY.on())
});

/// The run's layer.
pub fn layer() -> &'static Layer {
    &LAYER
}

#[cfg(test)]
mod tests;
