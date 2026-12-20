//! Buffer handles at the game's view writes, `RAVANA_BUFFER_HANDLES=1`. A
//! handle let go is retired only once the lists that may read it have run:
//! a list binding a shader that reads records is live in the registry's
//! order from that bind (`crate::draw::images::begin`). Every view slot
//! holding a shader-resource view of a buffer that a card reading the
//! records cannot read by address, one read through a format or one whose
//! range is not exact (`super::shader_words::handled`), names the handle of
//! its record's view in the registry the image handles share
//! (`super::handles`): its kind word the buffer handle kind with the
//! handle's number, dwords 4 to 7 the console's descriptor as before, slot
//! and naming changed under one lock. The device methods name the slots
//! they write, a descriptor copy and a fill of a table in a heap of its own
//! the slots they changed, and a round the slots of a placed heap whose
//! record it found new; a word naming a handle other than its record's, as
//! a copy of bytes may carry after the handle it named was retired, is
//! written again. Where every handle is taken a slot keeps the kind of a
//! buffer not exact. A slot the game's pool takes back, or of a heap that
//! goes, names nothing.
//!
//! A handle assigned at a write shows the null of its kind, a raw buffer's
//! or a typed one of its format's class, then its view is made from its
//! record on the writing thread, over the copy of title memory holding the
//! buffer, as a slot the title heap mirrors is made; one that cannot be
//! made keeps the null. A view is made again where the memory table's
//! answers moved over its buffer meanwhile. It is made again in place, a
//! repoint, where the copy it shows gives way: a buffer object's copy that
//! left its class, or any move of the answers over the buffer's range,
//! looked at before each submission's lists run.
//!
//! A line a second tells the views made, those left null, those made again
//! for their memory, the words written again and the slots refused a
//! handle, and the handles whose memory is followed.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use ravana_core::switches::{Flag, Rule};

use super::handles::{Class, Handle, Named, Null, Reading, Registry};
use super::heap::DescriptorHeap;
use super::image_handles::{class_of, put_shader, slot_words};
use super::pc::{self, BufferView, Held, Making};
use super::record::{self, Kind, VIEW_TAG, kind_word};
use super::shader_words::{self, Decoded};
use super::view::TitleView;
use super::{heap_image, table};
use crate::host::Host;

/// Whether slots name buffer handles: `RAVANA_BUFFER_HANDLES`, only with 1.
static BUFFER_HANDLES: Flag = Flag::new("RAVANA_BUFFER_HANDLES", Rule::OnlyIfOne);

/// What a test on a thread names slots with.
#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub(crate) enum Tested {
    /// The process's handles, as the switch says.
    Switch,
    /// None.
    Off,
    /// A test's own.
    With(&'static Buffers),
}

#[cfg(test)]
thread_local! {
    /// What a test on this thread names slots with.
    pub(crate) static TESTED: std::cell::Cell<Tested> = const { std::cell::Cell::new(Tested::Switch) };
}

/// Whether slots name buffer handles: `RAVANA_BUFFER_HANDLES=1`, with the
/// shader words and the heap images on.
pub fn on() -> bool {
    BUFFER_HANDLES.on() && shader_words::on() && heap_image::on()
}

/// The process's buffer handles, made once its registry is.
static BUFFERS: OnceLock<Buffers> = OnceLock::new();

/// The buffer handles slots are named with: the process's, where slots
/// name them and its registry was made with the first view heap; a test's
/// own on its thread.
pub fn active() -> Option<&'static Buffers> {
    #[cfg(test)]
    match TESTED.get() {
        Tested::Switch => {}
        Tested::Off => return None,
        Tested::With(buffers) => return Some(buffers),
    }
    if !on() {
        return None;
    }
    if let Some(buffers) = BUFFERS.get() {
        return Some(buffers);
    }
    let registry = super::handles::registry()?;
    Some(BUFFERS.get_or_init(|| {
        crate::output::meter::add_speaker(speak);
        Buffers::new(registry)
    }))
}

/// A buffer, as a view's dimension.
const BUFFER: u32 = 1;

/// The null of a raw buffer view for reading.
const RAW_NULL: Null = Null {
    unordered: false,
    dimension: BUFFER,
    class: Class::Float,
    raw: true,
};

/// The namings of a found slot whose record moved meanwhile, at most.
const FOUND_TRIES: u32 = 3;

/// The makings of a view whose buffer the memory table's answers moved
/// over while it was made, at most.
const MAKE_TRIES: u32 = 3;

/// The changed slots a round's helper names at a time.
const ROUND_BATCH: usize = 256;

/// What the line counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Views made and shown.
    Made = 0,
    /// Views that could not be made, their handles showing their nulls.
    Nulled = 1,
    /// Views made again as the memory table's answers moved over them.
    Moved = 2,
    /// Words written again, naming a handle other than their record's.
    Rewritten = 3,
    /// Slots refused a handle, every one taken or waiting.
    Refused = 4,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 5;

/// What was counted since the line last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Counts one of `what`.
fn count(what: Counted) {
    COUNTS[what as usize].fetch_add(1, Ordering::Relaxed);
}

/// `mutex` locked, its poison ignored.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The null a handle of `view` shows while its view cannot be: a typed
/// buffer's of its format's class for a view read through a format, else
/// a raw buffer's.
fn null_of(view: &TitleView) -> Null {
    let format = view.buffer_read().and_then(|(_, words)| {
        let read = BufferView::of(&words, false);
        (!read.raw && read.stride == 0).then_some(read.format)
    });
    format.map_or(RAW_NULL, |format| Null {
        class: class_of(format),
        raw: false,
        ..RAW_NULL
    })
}

/// The shader words of a slot holding the record of a buffer of
/// `descriptor` that names `named`'s handle: the buffer handle kind with
/// its number, or the kind of a buffer not exact where none was named, then
/// the descriptor.
fn words_naming(named: Option<Named>, descriptor: [u32; 4]) -> [u32; 5] {
    let kind = named.map_or(kind_word(Kind::Inexact, 0), |named| {
        kind_word(Kind::ByHandle, named.handle.number)
    });
    let [first, second, third, fourth] = descriptor;
    [kind, first, second, third, fourth]
}

/// The number of the buffer handle a slot's `words` name: a record whose
/// kind word is the buffer handle kind; none for any other slot.
fn number_in(words: &[u32; 8]) -> Option<u32> {
    if words[0] != VIEW_TAG {
        return None;
    }
    match record::kind_of(words[record::KIND_DWORD])? {
        (Kind::ByHandle, number) => Some(number),
        _ => None,
    }
}

/// Whether a slot's `words` name a buffer handle while slots name them, so
/// the image handles leave the slot to [`Buffers::copied`] and the rest.
pub fn claims(words: &[u32; 8]) -> bool {
    number_in(words).is_some() && active().is_some()
}

/// Writes `word` as the kind word of the view slot at `slot`, the rest of
/// the slot left.
///
/// # Safety
///
/// `slot` is a view slot: 32 writable bytes.
unsafe fn put_kind(slot: usize, word: u32) {
    let at = std::ptr::with_exposed_provenance_mut::<u32>(slot + 4 * record::KIND_DWORD);
    unsafe { at.write_unaligned(word) };
}

/// The title memory a handle's view shows and the handle's generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    /// The handle's generation.
    generation: u16,
    /// The memory's first byte.
    start: u64,
    /// The byte past its last.
    end: u64,
}

impl Span {
    /// Whether it meets the `bytes` bytes from `start`.
    const fn meets(&self, start: u64, bytes: u64) -> bool {
        start < self.end && start.saturating_add(if bytes == 0 { 1 } else { bytes }) > self.start
    }

    /// Its bytes, at least 1.
    const fn bytes(&self) -> u64 {
        let bytes = self.end.saturating_sub(self.start);
        if bytes == 0 { 1 } else { bytes }
    }
}

/// The copy of title memory a handle's view was made over, for a
/// submission to keep current (`crate::memory::address::kept`): the
/// handle's generation, the copy, not kept alive by this, and the title
/// memory the view reaches.
#[derive(Debug)]
struct Shown {
    /// The handle's generation.
    generation: u16,
    /// The copy.
    copy: Weak<crate::memory::copy::Copy>,
    /// The memory's first byte.
    start: u64,
    /// The byte past its last.
    end: u64,
}

/// The handles of `spans` whose memory any of the ranges `moved` meets, as
/// `(start, bytes)`, at the generations noted; every one where the ranges
/// are not known.
fn due(spans: &BTreeMap<u32, Span>, moved: Option<&[(u64, u64)]>) -> Vec<Handle> {
    spans
        .iter()
        .filter(|(_, span)| {
            moved.is_none_or(|ranges| {
                ranges
                    .iter()
                    .any(|&(start, bytes)| span.meets(start, bytes))
            })
        })
        .map(|(&number, span)| Handle {
            number,
            generation: span.generation,
        })
        .collect()
}

/// The buffer handles of a registry: the memory each handle's view shows,
/// by number, and the copy it was made over, whether any is noted, and
/// where the memory table's answers stood when they were last looked at.
#[derive(Debug)]
pub struct Buffers {
    /// The registry.
    registry: &'static Arc<Registry<Held>>,
    /// The memory each buffer handle's view shows, by number.
    spans: Mutex<BTreeMap<u32, Span>>,
    /// The copy each buffer handle's view was made over, by number.
    shown: Mutex<BTreeMap<u32, Shown>>,
    /// Whether any is noted, read with no lock.
    any: AtomicBool,
    /// The memory table's answers when they were last looked at.
    kept: AtomicU64,
}

impl Buffers {
    /// The buffer handles of `registry`, none noted, the answers as they
    /// stand.
    fn new(registry: &'static Arc<Registry<Held>>) -> Self {
        Self {
            registry,
            spans: Mutex::new(BTreeMap::new()),
            shown: Mutex::new(BTreeMap::new()),
            any: AtomicBool::new(false),
            kept: AtomicU64::new(crate::memory::table::answers()),
        }
    }

    /// The buffer handles of a test's own registry, kept for the process.
    #[cfg(test)]
    pub(crate) fn of(registry: &'static Arc<Registry<Held>>) -> &'static Self {
        Box::leak(Box::new(Self::new(registry)))
    }

    /// The registry.
    pub fn registry(&self) -> &'static Registry<Held> {
        self.registry
    }

    /// Makes `reading`, a list's place in the registry's order, live before
    /// the list's first read of a handle, unless it is already.
    pub fn begin(&self, reading: &mut Reading) {
        self.registry.begin(reading);
    }

    /// Writes at `slot` the record of words `words` of `view`, whose
    /// descriptor is `descriptor`, its shader words naming the handle of
    /// its view, the slot named under the registry's lock: a handle
    /// assigned now shows its kind's null, and its view is made after. The
    /// kind of a buffer not exact where every handle is taken, counted.
    ///
    /// # Safety
    ///
    /// `slot` is a view slot: 32 writable bytes.
    pub unsafe fn write(
        &self,
        slot: usize,
        words: (u32, u32),
        descriptor: [u32; 4],
        view: &TitleView,
    ) {
        let key = super::handles::key(words.0, words.1);
        let named = self.registry.name_with(slot, key, |named| {
            if let Some(named) = named.filter(|named| named.fresh) {
                self.registry.show_null(named.handle, null_of(view));
            }
            let shader = words_naming(named, descriptor);
            unsafe { shader_words::put(slot, words, Some(shader)) };
            named
        });
        match named {
            Some(named) if named.fresh => {
                if let Some(host) = crate::host::made() {
                    self.make(host, named.handle, view);
                }
            }
            Some(_) => {}
            None => count(Counted::Refused),
        }
    }

    /// Writes at `slot` the record of words `words` and the shader words
    /// `shader`, of a view that takes no handle, the slot naming none from
    /// then on.
    ///
    /// # Safety
    ///
    /// `slot` is twelve writable bytes, a view slot's 32 where `shader` is
    /// some.
    pub unsafe fn write_unnamed(&self, slot: usize, words: (u32, u32), shader: Option<[u32; 5]>) {
        self.registry.name_with(slot, 0, |_| unsafe {
            shader_words::put(slot, words, shader);
        });
    }

    /// Makes `handle`'s view of `view` on `host`, or makes it again over
    /// what it shows, a repoint: shown where it can be made over the copy of
    /// title memory holding the buffer, else its kind's null; made again
    /// where the memory table's answers moved over the buffer while it was
    /// made. The memory it shows is noted for [`Buffers::keep`], and the
    /// copy it was made over for the submissions that keep it current.
    fn make(&self, host: &Host, handle: Handle, view: &TitleView) {
        let null = null_of(view);
        let span = self.note(handle, view);
        let Some(at) = pc::staging_view(host.device()) else {
            return;
        };
        for _ in 0..MAKE_TRIES {
            let before = crate::memory::table::answers();
            match pc::make_for_handle(host, at, view, true) {
                Making::Made(Some(held)) => {
                    let copy = match &held {
                        Held::Memory(copy) => Some(Arc::downgrade(copy)),
                        Held::Texture(_) | Held::Registry(_) => None,
                    };
                    match self.registry.show(handle, null, Some(at), held) {
                        Ok(_) => {
                            count(Counted::Made);
                            self.shows(handle, copy, span);
                        }
                        Err(held) => {
                            pc::let_go(held);
                            return;
                        }
                    }
                }
                Making::Waits(copy) => {
                    pc::let_go(Held::Texture(copy));
                    self.null(handle, null);
                }
                Making::Made(None) | Making::Unmade => self.null(handle, null),
            }
            let stood = span.is_none_or(|span| {
                crate::memory::table::answers_over(span.start, span.bytes()) <= before
            });
            if stood {
                return;
            }
        }
    }

    /// Makes `handle` show its kind's null `null`, counted where it is live
    /// at its generation, the copy it showed forgotten.
    fn null(&self, handle: Handle, null: Null) {
        self.forget_shown(handle);
        if self.registry.show_null(handle, null) {
            count(Counted::Nulled);
        }
    }

    /// Notes the title memory `handle`'s view of `view` shows, the range
    /// its descriptor reaches, for [`Buffers::keep`]: the span noted; none
    /// for a view with no descriptor.
    fn note(&self, handle: Handle, view: &TitleView) -> Option<Span> {
        let decoded = Decoded::of(shader_words::descriptor(view)?);
        let span = Span {
            generation: handle.generation,
            start: decoded.base,
            end: decoded.base.saturating_add(decoded.reach().max(1)),
        };
        lock(&self.spans).insert(handle.number, span);
        self.any.store(true, Ordering::Release);
        Some(span)
    }

    /// Makes `handle`'s view again from its record on `host`, a repoint,
    /// the raw null where its record names nothing any more; whether it was
    /// live at its generation. One that is not forgets its memory.
    fn remake(&self, host: &Host, handle: Handle) -> bool {
        let Some(key) = self.registry.key_of(handle) else {
            let mut spans = lock(&self.spans);
            if spans
                .get(&handle.number)
                .is_some_and(|span| span.generation == handle.generation)
            {
                spans.remove(&handle.number);
            }
            drop(spans);
            self.forget_shown(handle);
            return false;
        };
        let (i, g) = (
            u32::try_from(key & 0xFFFF_FFFF).unwrap_or(0),
            u32::try_from(key >> 32).unwrap_or(0),
        );
        match table::decode(i, g) {
            Some(view) => self.make(host, handle, &view),
            None => self.null(handle, RAW_NULL),
        }
        true
    }

    /// Makes again on `host` the views of the handles whose memory the
    /// memory table's answers moved over since they were last looked at,
    /// each a repoint, every noted one where the moves kept are too few to
    /// tell; nothing where no handle's memory is noted or the answers stood
    /// still.
    fn keep(&self, host: &Host) {
        if !self.any.load(Ordering::Acquire) {
            return;
        }
        let now = crate::memory::table::answers();
        let since = self.kept.fetch_max(now, Ordering::AcqRel);
        if since >= now {
            return;
        }
        let (moved, _) = crate::memory::table::moves_since(since);
        let handles = due(&lock(&self.spans), moved.as_deref());
        for handle in handles {
            if self.remake(host, handle) {
                count(Counted::Moved);
            }
        }
    }

    /// Names the view slot at `slot` with the handle of the record it holds
    /// where its kind word is the buffer handle kind, as a copy, a fill or a
    /// round found it, its kind word written again where it names another
    /// handle, or the kind of a buffer not exact where every handle is
    /// taken; a slot of any other kind names nothing, unless the image
    /// handles name slots, which name it then. A handle assigned now shows
    /// the raw null, then its view is made as at a write. A slot whose
    /// record a device method wrote between its read and its naming is
    /// named again from its words then, a few times at most.
    fn name_found(&self, slot: usize) {
        for _ in 0..FOUND_TRIES {
            if self.name_once(slot) {
                return;
            }
        }
    }

    /// [`Buffers::name_found`] once: whether the slot held the record read
    /// until its naming, which stands; else nothing written and the naming
    /// to be done again.
    fn name_once(&self, slot: usize) -> bool {
        let words = unsafe { slot_words(slot) };
        let found = number_in(&words);
        if found.is_none() && super::image_handles::active().is_some() {
            return true;
        }
        let key = found.map_or(0, |_| super::handles::key(words[1], words[2]));
        let (named, same) = self.registry.name_with(slot, key, |named| {
            let now = unsafe { slot_words(slot) };
            if now[..record::KIND_DWORD] != words[..record::KIND_DWORD]
                || number_in(&now).is_some() != found.is_some()
            {
                return (named, false);
            }
            if found.is_none() {
                return (named, true);
            }
            if let Some(named) = named.filter(|named| named.fresh) {
                self.registry.show_null(named.handle, RAW_NULL);
            }
            if number_in(&now) != named.map(|named| named.handle.number) {
                let [kind, ..] = words_naming(named, [0; 4]);
                unsafe { put_kind(slot, kind) };
                count(Counted::Rewritten);
            }
            (named, true)
        });
        if !same {
            return false;
        }
        if found.is_some() && named.is_none() {
            count(Counted::Refused);
        }
        if let Some(named) = named.filter(|named| named.fresh)
            && let Some(host) = crate::host::made()
            && let Some(view) = table::decode(words[1], words[2])
        {
            self.make(host, named.handle, &view);
        }
        true
    }

    /// Names the `count` view slots from `first` a descriptor copy changed.
    pub fn copied(&self, first: usize, count: usize) {
        for index in 0..count {
            self.name_found(first + index * 32);
        }
    }

    /// Names the slots of `title` a round found with a new record, each
    /// with its key, 0 for none, over the threads kept for rounds.
    pub fn round_changed(&self, title: &DescriptorHeap, changed: &[(u32, u64)]) {
        let batches: Vec<&[(u32, u64)]> = changed.chunks(ROUND_BATCH).collect();
        super::helpers::each(batches.len(), &|batch| {
            for &(slot, _) in batches.get(batch).copied().unwrap_or_default() {
                if let Some(at) = title.handle(slot) {
                    self.name_found(at);
                }
            }
        });
    }

    /// The slot at `slot`, which the game's pool takes back, names nothing
    /// and gets the kind of none where it named a handle.
    ///
    /// # Safety
    ///
    /// `slot` is a view slot: 32 writable bytes.
    unsafe fn let_go_of(&self, slot: usize) {
        self.registry.name_with(slot, 0, |_| {
            let words = unsafe { slot_words(slot) };
            if record::kind_of(words[record::KIND_DWORD]).is_some_and(|(kind, _)| kind.indexed()) {
                unsafe { put_shader(slot, [kind_word(Kind::None, 0), 0, 0, 0, 0]) };
            }
        });
    }

    /// The handles whose memory is followed now.
    fn followed(&self) -> usize {
        lock(&self.spans).len()
    }

    /// Notes that `handle`'s view shows `copy` over the memory of `span`,
    /// in place of what it showed; where either is unknown, that it shows
    /// no copy.
    fn shows(
        &self,
        handle: Handle,
        copy: Option<Weak<crate::memory::copy::Copy>>,
        span: Option<Span>,
    ) {
        let mut shown = lock(&self.shown);
        match (copy, span) {
            (Some(copy), Some(span)) => {
                shown.insert(
                    handle.number,
                    Shown {
                        generation: handle.generation,
                        copy,
                        start: span.start,
                        end: span.end,
                    },
                );
            }
            _ => {
                shown.remove(&handle.number);
            }
        }
    }

    /// Notes, for a test, that `handle`'s view shows `copy` over the title
    /// memory from `start` to `end`, as a view made over it is noted.
    #[cfg(test)]
    pub(crate) fn shows_tested(
        &self,
        handle: Handle,
        copy: &Arc<crate::memory::copy::Copy>,
        (start, end): (u64, u64),
    ) {
        let span = Span {
            generation: handle.generation,
            start,
            end,
        };
        self.shows(handle, Some(Arc::downgrade(copy)), Some(span));
    }

    /// Forgets the copy `handle`'s view showed, where it is the one noted
    /// at its generation.
    fn forget_shown(&self, handle: Handle) {
        let mut shown = lock(&self.shown);
        if shown
            .get(&handle.number)
            .is_some_and(|held| held.generation == handle.generation)
        {
            shown.remove(&handle.number);
        }
    }

    /// The copies the handles' views were made over that stand, each with
    /// the title memory a view reaches; those let go since forgotten.
    fn shown_copies(&self) -> Vec<(Arc<crate::memory::copy::Copy>, u64, u64)> {
        let mut copies = Vec::new();
        lock(&self.shown).retain(|_, held| match held.copy.upgrade() {
            Some(copy) => {
                copies.push((copy, held.start, held.end));
                true
            }
            None => false,
        });
        copies
    }
}

/// The copies of title memory the views of the active buffer handles were
/// made over, each with the title memory a view reaches, for a submission
/// whose lists read records to keep current as it keeps the address map's
/// places (`crate::memory::address::keep`): a window's bytes, or a buffer
/// object's under an open write lock, readied for no draw, as a list gives
/// such an entry no word. None where slots name no buffer handles.
pub fn shown() -> Vec<(Arc<crate::memory::copy::Copy>, u64, u64)> {
    active().map_or_else(Vec::new, Buffers::shown_copies)
}

/// Names, where slots name buffer handles, the slots of the table at
/// `table` the game filled as the layout at `layout` lays it out, in a view
/// heap the rounds do not read it in: one in Ravana's own memory, or any
/// while rounds cut the tables the fills told.
pub fn filled(table: u64, layout: u64) {
    let Some(buffers) = active() else {
        return;
    };
    let (Ok(at), Some(count)) = (usize::try_from(table), super::fills::slots(layout)) else {
        return;
    };
    let read = super::round::fills_read();
    let ours = super::heap::holding(at, |heap, _| {
        heap.kind() == super::VIEWS && !(read && heap.placed())
    });
    if ours != Some(true) {
        return;
    }
    buffers.copied(at, usize::try_from(count).unwrap_or(0));
}

/// The slot at `slot`, given back to the game's pool, names nothing and
/// gets the kind of none, its heap's image marked, where slots name buffer
/// handles and the image handles, which do it as well, do not.
///
/// # Safety
///
/// `slot` is a view slot: 32 writable bytes.
pub unsafe fn freed(slot: usize) {
    if super::image_handles::active().is_some() {
        return;
    }
    let Some(buffers) = active() else {
        return;
    };
    let before = heap_image::on().then(|| unsafe { heap_image::slot_bytes(slot) });
    unsafe { buffers.let_go_of(slot) };
    if let Some(before) = before {
        unsafe { heap_image::device_wrote(slot, before) };
    }
}

/// The slots from `start` to `end`, a view heap's that goes, name nothing,
/// where slots name buffer handles and the image handles, which do it as
/// well, do not.
pub fn heap_gone(start: usize, end: usize) {
    if super::image_handles::active().is_some() {
        return;
    }
    if let Some(buffers) = active() {
        buffers.registry.unname_within(start, end);
    }
}

/// Makes again on `host` the views of the buffer handles whose views keep
/// alive what `picked` picks: a repoint, as their copies gave way.
pub fn remake_showing(host: &Host, picked: impl Fn(&Held) -> bool) {
    let Some(buffers) = active() else {
        return;
    };
    for handle in buffers.registry.shown_where(picked) {
        buffers.remake(host, handle);
    }
}

/// Makes again on `host`, before a submission's lists run, the views of the
/// buffer handles whose memory the memory table's answers moved over since
/// the last look.
pub fn keep(host: &Host) {
    if let Some(buffers) = active() {
        buffers.keep(host);
    }
}

/// Tells, in a second when anything was counted, the views made, those
/// left null, those made again as the memory table's answers moved over
/// them, the words written again and the slots refused a handle, in the
/// second, and the handles whose memory is followed now.
fn speak(_frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let Some(buffers) = BUFFERS.get() else {
        return;
    };
    if counts.iter().all(|&count| count == 0) {
        return;
    }
    tracing::info!(
        target: "d3d12",
        made = counts[Counted::Made as usize],
        nulled = counts[Counted::Nulled as usize],
        moved = counts[Counted::Moved as usize],
        rewritten = counts[Counted::Rewritten as usize],
        refused = counts[Counted::Refused as usize],
        followed = buffers.followed(),
        "buffer handles named at the game's view writes: views made, those left null, those made again as the memory table's answers moved over them, words written again and slots refused a handle, in the second, and the handles whose memory is followed now (RAVANA_BUFFER_HANDLES)"
    );
}

#[cfg(test)]
mod tests;
