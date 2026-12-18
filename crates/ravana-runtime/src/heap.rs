//! The game's statements that a range of its graphics heap is written,
//! heard for the heap fed on the card, `ravana_graphics::memory::feed`:
//! code put in the place of each function the build's table names turns the
//! call's arguments into ranges of title memory and tells the feed, then
//! runs the function as it was. Every read of the game's structures goes
//! through the guarded copy, so an offset that is wrong reads zeros rather
//! than faulting. Without every function in place the heap is not fed.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering, fence};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_graphics::memory::feed::{self, Event};
use ravana_title::hooks::{Function, HeapEvents};

/// Whether the hooks read the game's bytes, words and pointers with one
/// guarded load each, where each was a guarded copy, whose string move
/// costs more to start than the load: `RAVANA_SAFE_LOADS`, on unless 0.
static SAFE_LOADS: Flag = Flag::new("RAVANA_SAFE_LOADS", Rule::OnUnlessZero);

/// The build's table and the image's base, set before the first function
/// is taken over.
static TABLE: OnceLock<(HeapEvents, usize)> = OnceLock::new();

/// The functions as they were, one per hook, by the places below.
static ORIGINALS: [AtomicUsize; 17] = [const { AtomicUsize::new(0) }; 17];

/// Where [`ORIGINALS`] keeps each function.
#[derive(Debug, Clone, Copy)]
enum Hook {
    /// The write-back of cached memory.
    WriteBack,
    /// The frame heaps' flip.
    Flip,
    /// The graphics queue's enqueue.
    EnqueueLists,
    /// The compute queues' enqueue.
    EnqueueBatch,
    /// The discard of a batch never run.
    DiscardBatch,
    /// A graphics context's kick.
    Kick,
    /// An asynchronous context's kick.
    KickAsync,
    /// A context's end of phase.
    EndPhase,
    /// A material's making.
    MaterialCreate,
    /// A material's parameter set.
    MaterialSetParam,
    /// A material's parameter copied.
    MaterialCopyParam,
    /// A material's texture index set.
    MaterialSetTexture,
    /// A material's texture table rebuilt.
    MaterialRebuildTextures,
    /// A material's bind.
    MaterialBind,
    /// A record of the record pool rebuilt.
    RecordRebuild,
    /// A draw record built.
    DrawRecord,
    /// A view's finish.
    ViewFinish,
}

/// What the code in place saw that the game's code was read never to do,
/// since the start: walks of a chain longer than the pool has pages,
/// pages or cursors outside the pool, marks of a page's earlier life, the
/// bytes a cursor fell below its trim at a kick's and at an end of phase's
/// nested enqueue, transient bytes taken inside an asynchronous kick, and
/// binds ended while a material's setter ran, of which those that waited.
static SEEN: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// Where [`SEEN`] counts walks stopped.
const WALK_STOPPED: usize = 0;

/// Where it counts pages or cursors outside the pool.
const OUTSIDE: usize = 1;

/// Where it counts stale marks.
const STALE_MARK: usize = 2;

/// Where it counts the bytes below a kick's trim.
const KICK_BELOW_TRIM: usize = 3;

/// Where it counts the bytes below an end of phase's trim.
const PHASE_BELOW_TRIM: usize = 4;

/// Where it counts bytes taken inside an asynchronous kick.
const ASYNC_TAKEN: usize = 5;

/// Where it counts binds ended while a setter ran.
const BIND_WHILE_SETTING: usize = 6;

/// Where it counts binds that waited for a setter.
const BIND_WAITED: usize = 7;

/// The flips between two lines of [`SEEN`].
const FLIPS_PER_LINE: u64 = 300;

/// The flips so far.
static FLIPS: AtomicU64 = AtomicU64::new(0);

/// A walk's bound where the game gives none: a guard against a wrong
/// offset, far above what a batch holds.
const WALK_GUARD: usize = 1 << 16;

/// Counts `amount` at `at` of [`SEEN`].
fn seen(at: usize, amount: u64) {
    SEEN[at].fetch_add(amount, Ordering::Relaxed);
}

/// The `N` bytes at `address`, read through the guarded copy; zeros where
/// they cannot be read.
fn bytes<const N: usize>(address: usize) -> [u8; N] {
    let mut out = [0_u8; N];
    if address == 0 || !ravana_sys::safe::read(address, &mut out) {
        return [0; N];
    }
    out
}

/// What `load` reads at `address` with one guarded load, with
/// `RAVANA_SAFE_LOADS`: the default at address 0 or where it cannot be
/// read, as [`bytes`] gives zeros; none without the switch.
fn loaded<T: Default>(address: usize, load: fn(usize) -> Option<T>) -> Option<T> {
    SAFE_LOADS.on().then(|| {
        (address != 0)
            .then(|| load(address))
            .flatten()
            .unwrap_or_default()
    })
}

/// The byte at `address`.
fn byte(address: usize) -> u8 {
    loaded(address, ravana_sys::safe::load_u8).unwrap_or_else(|| bytes::<1>(address)[0])
}

/// The two-byte word at `address`.
fn word(address: usize) -> u16 {
    loaded(address, ravana_sys::safe::load_u16)
        .unwrap_or_else(|| u16::from_le_bytes(bytes(address)))
}

/// The four-byte word at `address`.
fn dword(address: usize) -> u32 {
    loaded(address, ravana_sys::safe::load_u32)
        .unwrap_or_else(|| u32::from_le_bytes(bytes(address)))
}

/// The eight-byte word at `address`.
fn qword(address: usize) -> u64 {
    loaded(address, ravana_sys::safe::load_u64)
        .unwrap_or_else(|| u64::from_le_bytes(bytes(address)))
}

/// The address stored at `address`.
fn pointer(address: usize) -> usize {
    usize::try_from(qword(address)).unwrap_or(0)
}

/// The function a hook took the place of, as stored at `hook`.
fn original(hook: Hook) -> usize {
    ORIGINALS[hook as usize].load(Ordering::Acquire)
}

/// Calls the function at `at`, which takes no argument.
fn call0(at: usize) -> u64 {
    let function = unsafe { std::mem::transmute::<usize, extern "system" fn() -> u64>(at) };
    function()
}

/// Calls the function at `at` with `first`.
fn call1(at: usize, first: usize) -> u64 {
    let function = unsafe { std::mem::transmute::<usize, extern "system" fn(usize) -> u64>(at) };
    function(first)
}

/// Calls the function at `at` with `first` and `second`.
fn call2(at: usize, (first, second): (usize, usize)) -> u64 {
    let function =
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize) -> u64>(at) };
    function(first, second)
}

/// Calls the function at `at` with three arguments.
fn call3(at: usize, (first, second, third): (usize, usize, usize)) -> u64 {
    let function =
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize, usize) -> u64>(at) };
    function(first, second, third)
}

/// Calls the function at `at` with four arguments.
fn call4(at: usize, (first, second, third, fourth): (usize, usize, usize, usize)) -> u64 {
    let function = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, usize, usize, usize) -> u64>(at)
    };
    function(first, second, third, fourth)
}

/// Calls the function at `at` with five arguments, the fifth on the stack.
fn call5(at: usize, (first, second, third, fourth, fifth): (usize, usize, u64, u64, u64)) -> u64 {
    let function = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, usize, u64, u64, u64) -> u64>(at)
    };
    function(first, second, third, fourth, fifth)
}

/// The transient pool as its making left it, and per page the cursor its
/// holder had at its last kick, 0 for none since its last release.
#[derive(Debug)]
struct Pool {
    /// The pool's first byte.
    base: usize,
    /// A page's bytes.
    page: usize,
    /// The pages' marks.
    marks: Box<[AtomicUsize]>,
}

impl Pool {
    /// The mark of the page at `memory`, when it is a page of the pool.
    fn mark(&self, memory: usize) -> Option<&AtomicUsize> {
        let offset = memory.wrapping_sub(self.base);
        if !offset.is_multiple_of(self.page) {
            return None;
        }
        self.marks.get(offset / self.page)
    }
}

/// How far each frame heap's write-back went since the last flip, the base
/// it wrote back from and the end of its range, and the pool's marks.
#[derive(Debug)]
struct Marks {
    /// Per written-back heap, its base and the end of its write-back.
    heaps: Mutex<[(usize, usize); 3]>,
    /// The transient pool, once the game made it.
    pool: OnceLock<Pool>,
}

/// The marks.
static MARKS: Marks = Marks {
    heaps: Mutex::new([(0, 0); 3]),
    pool: OnceLock::new(),
};

impl Marks {
    /// The write-back of heap `index` reached `end` from `base`.
    fn wrote(&self, index: usize, base: usize, end: usize) {
        self.heaps.lock().unwrap_or_else(PoisonError::into_inner)[index] = (base, end);
    }

    /// Where the write-back of heap `index` ended, when it was of the
    /// buffer at `base`; forgotten either way, as the flip moves the heap.
    fn written_to(&self, index: usize, base: usize) -> Option<usize> {
        let (of, end) =
            std::mem::take(&mut self.heaps.lock().unwrap_or_else(PoisonError::into_inner)[index]);
        (of == base && base != 0).then_some(end)
    }

    /// The transient pool of the image at `image` as `table` places it,
    /// once the game made it.
    fn pool(&self, table: &HeapEvents, image: usize) -> Option<&Pool> {
        if let Some(pool) = self.pool.get() {
            return Some(pool);
        }
        let pages = &table.transient;
        let base = pointer(image + pages.pool_base);
        let page = usize::try_from(dword(image + pages.page_size)).unwrap_or(0);
        let count = usize::try_from(dword(image + pages.page_count)).unwrap_or(0);
        if base == 0 || page == 0 || count == 0 {
            return None;
        }
        let marks = (0..count).map(|_| AtomicUsize::new(0)).collect();
        let _ = self.pool.set(Pool { base, page, marks });
        self.pool.get()
    }
}

/// In place of the write-back of `[address, address + length)`: the range
/// is final; one from the current base of a heap the job writes back is
/// the job's, and its end that heap's mark. Then the function.
extern "system" fn written_back(address: usize, length: usize) -> u64 {
    if feed::on()
        && let Some((table, image)) = TABLE.get()
    {
        if length > 0 {
            feed::written(address, length, Event::WriteBack);
        }
        let heaps = &table.frame_heaps;
        for (index, &heap) in heaps.written_back.iter().enumerate() {
            let base = pointer(image + heaps.base + 8 * heap);
            if base != 0 && base == address {
                MARKS.wrote(index, base, address + length);
            }
        }
    }
    call2(original(Hook::WriteBack), (address, length))
}

/// In place of the frame heaps' flip: the in-game tick's frame is built
/// for the render thread, for NVIDIA Reflex's frame numbers
/// (`ravana_graphics::reflex`); then, before the flip, the ranges of heaps
/// 1 to 3 the write-back left, from its mark or the base to the bottom
/// cursor, and the buffers of the card's heap told as the card's own.
extern "system" fn flipping() -> u64 {
    ravana_graphics::reflex::frame_built();
    if feed::on()
        && let Some((table, image)) = TABLE.get()
    {
        flip_ranges(table, *image);
        let flips = FLIPS.fetch_add(1, Ordering::Relaxed) + 1;
        if flips.is_multiple_of(FLIPS_PER_LINE) {
            tell_seen();
        }
    }
    call0(original(Hook::Flip))
}

/// What the flip finds of `table`'s frame heaps in the image at `image`.
fn flip_ranges(table: &HeapEvents, image: usize) {
    let heaps = &table.frame_heaps;
    for (index, &heap) in heaps.written_back.iter().enumerate() {
        let base = pointer(image + heaps.base + 8 * heap);
        let state = qword(image + heaps.state + 8 * heap);
        let start = MARKS.written_to(index, base).unwrap_or(base);
        let end = base + usize::try_from(state & 0xFFFF_FFFF).unwrap_or(0);
        if base != 0 && end > start {
            feed::written(start, end - start, Event::Flip);
        }
    }
    let mut cards = Vec::with_capacity(heaps.cards.len() * heaps.buffer_slots);
    for &heap in &heaps.cards {
        let count = usize::try_from(dword(image + heaps.counts + 4 * heap))
            .unwrap_or(0)
            .min(heaps.buffer_slots);
        let size = usize::try_from(dword(image + heaps.sizes + 4 * heap)).unwrap_or(0);
        for slot in 0..count {
            let buffer = pointer(image + heaps.buffers + heaps.buffer_stride * heap + 8 * slot);
            if buffer != 0 && size != 0 {
                cards.push((buffer, buffer + size));
            }
        }
    }
    feed::cards_own(&cards);
}

/// Tells what the code in place saw that the game's code was read never to
/// do, since the start.
fn tell_seen() {
    let [stopped, outside, stale, kick, phase, taken, binds, waited] =
        SEEN.each_ref().map(|count| count.load(Ordering::Relaxed));
    tracing::info!(target: "d3d12", walks_stopped = stopped, outside_the_pool = outside, stale_marks = stale, below_a_kicks_trim = kick, below_a_phases_trim = phase, taken_in_async_kicks = taken, binds_while_setting = binds, binds_waited = waited, "the graphics heap's statements since the start: what the game's code was read never to do");
}

/// Calls `each` with the pool, each page's memory and the page's bytes,
/// for the pages on one chain of each entry of `batch`: the chain headed at
/// `head_at` of an entry and linked at `next_at` of a page record.
fn walk_pages(
    (table, image): (&HeapEvents, usize),
    batch: usize,
    (head_at, next_at): (usize, usize),
    mut each: impl FnMut(Option<&Pool>, usize, usize),
) {
    let pages = &table.transient;
    let pool = MARKS.pool(table, image);
    let page = pool.map_or_else(
        || usize::try_from(dword(image + pages.page_size)).unwrap_or(0),
        |pool| pool.page,
    );
    if batch == 0 || page == 0 {
        return;
    }
    let most = pool.map_or(WALK_GUARD, |pool| pool.marks.len());
    let (mut entries, mut walked) = (0, 0);
    let mut entry = pointer(batch + pages.batch_entries_at);
    while entry != 0 {
        entries += 1;
        if entries > WALK_GUARD {
            seen(WALK_STOPPED, 1);
            return;
        }
        let mut record = pointer(entry + head_at);
        while record != 0 {
            walked += 1;
            if walked > most {
                seen(WALK_STOPPED, 1);
                return;
            }
            each(pool, pointer(record + pages.page_memory_at), page);
            record = pointer(record + next_at);
        }
        entry = pointer(entry + pages.entry_next_at);
    }
}

/// The pages on the freed chains of `batch`'s entries, as [`walk_pages`].
fn walk_freed(
    found: (&HeapEvents, usize),
    batch: usize,
    each: impl FnMut(Option<&Pool>, usize, usize),
) {
    let pages = &found.0.transient;
    walk_pages(
        found,
        batch,
        (pages.entry_freed_at, pages.page_next_at),
        each,
    );
}

/// One page given back at `memory`, `page` bytes: final up to its mark, or
/// whole without one, the mark forgotten.
fn release_page(pool: Option<&Pool>, memory: usize, page: usize) {
    if memory == 0 {
        seen(OUTSIDE, 1);
        return;
    }
    let end = memory + page;
    let mark = if let Some(mark) = pool.and_then(|pool| pool.mark(memory)) {
        mark.swap(0, Ordering::AcqRel)
    } else {
        seen(OUTSIDE, 1);
        0
    };
    let top = match mark {
        0 => end,
        mark if (memory..=end).contains(&mark) => mark,
        _ => {
            seen(STALE_MARK, 1);
            end
        }
    };
    if top > memory {
        feed::written(memory, top - memory, Event::TransientRelease);
    }
}

/// What a keep-enqueue's context holds at its nested enqueue: its kept
/// page's memory, 0 for none, and the page it kept at its keep-enqueue
/// before with its cursor there, when it has left that page since.
#[derive(Debug, Clone, Copy, Default)]
struct Held {
    /// The kept page's memory.
    kept: usize,
    /// The page left since the keep-enqueue before, with its cursor.
    left: Option<(usize, usize)>,
}

/// Per context, by its page state's address, the page it kept at its last
/// keep-enqueue of the graphics queue and its cursor there.
static LAST_KEPT: Mutex<BTreeMap<usize, (usize, usize)>> = Mutex::new(BTreeMap::new());

/// The pages `batch` names at its enqueue: its freed pages are final, and
/// so are the pages its context retired and still holds, each whole or
/// below its mark, which are on the chains of pages taken since the enqueue
/// before and neither freed nor the kept page; and the page kept at the
/// keep-enqueue before, left since and not given back with the batch.
fn enqueue_pages(found: (&HeapEvents, usize), batch: usize, held: Held) {
    let (table, image) = found;
    let pages = &table.transient;
    let mut freed = Vec::new();
    walk_freed(found, batch, |pool, memory, page| {
        freed.push(memory);
        release_page(pool, memory, page);
    });
    walk_pages(
        found,
        batch,
        (pages.entry_taken_at, pages.page_next_taken_at),
        |_, memory, page| {
            if memory != 0 && memory != held.kept && !freed.contains(&memory) {
                feed::written(memory, page, Event::TransientRetired);
            }
        },
    );
    if let Some((memory, cursor)) = held.left
        && cursor > memory
        && let Some(mark) = MARKS.pool(table, image).and_then(|pool| pool.mark(memory))
        && mark.load(Ordering::Acquire) == cursor
    {
        feed::written(memory, cursor - memory, Event::TransientRetired);
    }
}

/// A context's page state as it stands.
#[derive(Debug, Clone, Copy)]
struct PageState {
    /// The page record, 0 for none.
    record: usize,
    /// The page's memory.
    memory: usize,
    /// The cursor.
    cursor: usize,
    /// The bytes left below the cursor.
    left: usize,
}

/// The page state of the context whose state lies at `lists`.
fn page_state(table: &HeapEvents, lists: usize) -> PageState {
    let pages = &table.transient;
    let record = pointer(lists + pages.page_at);
    PageState {
        record,
        memory: if record == 0 {
            0
        } else {
            pointer(record + pages.page_memory_at)
        },
        cursor: pointer(lists + pages.cursor_at),
        left: usize::try_from(dword(lists + pages.left_at)).unwrap_or(0),
    }
}

/// Where a cursor stands after the trim before a keep-enqueue.
fn trimmed(table: &HeapEvents, state: PageState) -> usize {
    state.cursor - (state.cursor % table.transient.trim.max(1)).min(state.left)
}

/// The kept page of the context at `lists` as it stands: from its cursor
/// to its mark, or to its end without one, is final, and the mark moves to
/// the cursor. The state read, when the context has a page in the pool.
fn kept((table, image): (&HeapEvents, usize), lists: usize) -> Option<PageState> {
    let state = page_state(table, lists);
    if state.record == 0 {
        return None;
    }
    let pool = MARKS.pool(table, image)?;
    let end = state.memory + pool.page;
    if state.memory == 0 || !(state.memory..=end).contains(&state.cursor) {
        seen(OUTSIDE, 1);
        return None;
    }
    let previous = if let Some(mark) = pool.mark(state.memory) {
        mark.swap(state.cursor, Ordering::AcqRel)
    } else {
        seen(OUTSIDE, 1);
        0
    };
    let top = match previous {
        0 => end,
        mark if (state.cursor..=end).contains(&mark) => mark,
        _ => {
            seen(STALE_MARK, 1);
            end
        }
    };
    if top > state.cursor {
        feed::written(state.cursor, top - state.cursor, Event::TransientKick);
    }
    Some(state)
}

/// A keep-enqueue of the graphics queue running on this thread: its
/// context's page state's address, that state at the outer function's
/// start, and where [`SEEN`] counts the cursor's fall below its trim.
#[derive(Debug, Clone, Copy)]
struct Keeping {
    /// The context's page state's address.
    lists: usize,
    /// The state at the outer function's start.
    entry: PageState,
    /// Where the fall below the trim is counted.
    below_trim: usize,
}

thread_local! {
    /// The keep-enqueue this thread is in, until the nested enqueue takes
    /// it or the outer function returns.
    static KEEPING: Cell<Option<Keeping>> = const { Cell::new(None) };
}

/// The note of a keep-enqueue, put back as it was when the outer function
/// returns.
#[derive(Debug)]
struct KeepNote(Option<Keeping>);

impl KeepNote {
    /// Notes the keep-enqueue of the context at `lists`, its fall below the
    /// trim counted at `below_trim`.
    fn new(table: &HeapEvents, lists: usize, below_trim: usize) -> Self {
        Self(KEEPING.replace(Some(Keeping {
            lists,
            entry: page_state(table, lists),
            below_trim,
        })))
    }
}

impl Drop for KeepNote {
    /// Puts the note before back.
    fn drop(&mut self) {
        KEEPING.set(self.0);
    }
}

/// At the nested enqueue of the keep-enqueue `keeping` on this thread: the
/// kept page from the cursor as it stands now, and how far the cursor fell
/// below the trim since the outer start on the same page. What the context
/// holds, for [`enqueue_pages`].
fn kept_at_enqueue(found: (&HeapEvents, usize), keeping: Keeping) -> Held {
    let now = kept(found, keeping.lists);
    let mut last = LAST_KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(now) = now else {
        last.remove(&keeping.lists);
        return Held::default();
    };
    let before = last.insert(keeping.lists, (now.memory, now.cursor));
    drop(last);
    if now.record == keeping.entry.record {
        let expected = trimmed(found.0, keeping.entry);
        if now.cursor < expected {
            seen(
                keeping.below_trim,
                u64::try_from(expected - now.cursor).unwrap_or(0),
            );
        }
    }
    Held {
        kept: now.memory,
        left: before.filter(|&(memory, _)| memory != now.memory),
    }
}

/// In place of the graphics queue's enqueue of `batch`: a keep-enqueue
/// this thread is in tells its kept page; the pages the batch names are
/// final, [`enqueue_pages`]. Then the function.
extern "system" fn enqueueing_lists(batch: usize, second: usize, third: usize) -> u64 {
    if feed::on()
        && let Some((table, image)) = TABLE.get()
    {
        let found = (table, *image);
        let held = KEEPING
            .take()
            .map_or_else(Held::default, |keeping| kept_at_enqueue(found, keeping));
        enqueue_pages(found, batch, held);
    }
    call3(original(Hook::EnqueueLists), (batch, second, third))
}

/// In place of the compute queues' enqueue of `batch`: its freed pages
/// are final. Then the function.
extern "system" fn enqueueing_batch(queue: usize, batch: usize, third: usize) -> u64 {
    if feed::on()
        && let Some((table, image)) = TABLE.get()
    {
        walk_freed((table, *image), batch, release_page);
    }
    call3(original(Hook::EnqueueBatch), (queue, batch, third))
}

/// In place of the discard of `batch`: its freed pages go back unrun,
/// nothing goes up as no list reads them, and their marks are forgotten.
/// Then the function.
extern "system" fn discarding(queue: usize, batch: usize) -> u64 {
    if feed::on()
        && let Some((table, image)) = TABLE.get()
    {
        walk_freed((table, *image), batch, |pool, memory, _| {
            if let Some(mark) = pool.and_then(|pool| pool.mark(memory)) {
                mark.store(0, Ordering::Release);
            }
        });
    }
    call2(original(Hook::DiscardBatch), (queue, batch))
}

/// In place of a graphics context's kick: noted on this thread for the
/// nested enqueue, which tells the kept page after the close and the trim.
/// Then the function.
extern "system" fn kicking(lists: usize, token: usize, context: usize) -> u64 {
    let _note = feed::on()
        .then(|| TABLE.get())
        .flatten()
        .map(|(table, _)| KeepNote::new(table, lists, KICK_BELOW_TRIM));
    call3(original(Hook::Kick), (lists, token, context))
}

/// In place of a context's end of phase: when its flag says it enqueues,
/// as [`kicking`] for its page state. Then the function.
extern "system" fn phase_submitting(context: usize) -> u64 {
    let _note = feed::on()
        .then(|| TABLE.get())
        .flatten()
        .and_then(|(table, _)| {
            let pages = &table.transient;
            (byte(context + pages.submit_flag_at) == pages.submit_flag)
                .then(|| KeepNote::new(table, context + pages.context_lists_at, PHASE_BELOW_TRIM))
        });
    call1(original(Hook::EndPhase), context)
}

/// In place of an asynchronous context's kick: the kept page from its
/// cursor at the start is final, as the batch may be enqueued on another
/// thread before the function returns; then the function, and where the
/// cursor fell below the trim meanwhile on the same page, those bytes too,
/// counted, the mark lowered to the cursor.
extern "system" fn kicking_async(lists: usize, token: usize, context: usize) -> u64 {
    let at = original(Hook::KickAsync);
    let Some((table, image)) = feed::on().then(|| TABLE.get()).flatten() else {
        return call3(at, (lists, token, context));
    };
    let found = (table, *image);
    let entry = kept(found, lists);
    let result = call3(at, (lists, token, context));
    if let Some(entry) = entry {
        let now = page_state(table, lists);
        let expected = trimmed(table, entry);
        if now.record == entry.record && now.cursor < expected {
            feed::written(now.cursor, entry.cursor - now.cursor, Event::TransientKick);
            if let Some(mark) = MARKS
                .pool(table, *image)
                .and_then(|pool| pool.mark(entry.memory))
            {
                mark.store(now.cursor, Ordering::Release);
            }
            seen(
                ASYNC_TAKEN,
                u64::try_from(expected - now.cursor).unwrap_or(0),
            );
        }
    }
    result
}

/// A material's instances as its structures hold them now.
#[derive(Debug, Clone, Copy)]
struct Instances {
    /// Its shader.
    shader: usize,
    /// Its handles, 0 for none.
    handles: usize,
    /// Its blocks.
    blocks: usize,
    /// The texture table's slots.
    slots: usize,
}

/// The instances of the material at `material`, when it has a shader.
fn instances(table: &HeapEvents, material: usize) -> Option<Instances> {
    let materials = &table.materials;
    if material == 0 {
        return None;
    }
    let description = pointer(material);
    let shader = pointer(description);
    if description == 0 || shader == 0 {
        return None;
    }
    Some(Instances {
        shader,
        handles: pointer(material + materials.handles_at),
        blocks: usize::from(byte(shader + materials.block_count_at)),
        slots: usize::from(byte(description + materials.table_slots_at)),
    })
}

/// Handle `index` of `of`.
fn handle(table: &HeapEvents, of: &Instances, index: usize) -> usize {
    of.handles + table.materials.handle * index
}

/// The stamp of handle `index` of `of`.
fn stamp(table: &HeapEvents, of: &Instances, index: usize) -> u64 {
    qword(handle(table, of, index) + table.materials.stamp_at)
}

/// Block `block` of `of` is final.
fn block_written(table: &HeapEvents, of: &Instances, block: usize) {
    if block >= of.blocks {
        return;
    }
    let sizes = pointer(of.shader + table.materials.block_sizes_at);
    if sizes == 0 {
        return;
    }
    let size = usize::from(word(sizes + 2 * block));
    let at = pointer(handle(table, of, block));
    if at != 0 && size != 0 {
        feed::written(at, size, Event::Material);
    }
}

/// The texture table of `of` is final.
fn table_written(table: &HeapEvents, of: &Instances) {
    if of.slots == 0 {
        return;
    }
    let at = pointer(handle(table, of, of.blocks));
    if at != 0 {
        feed::written(at, table.materials.table_slot * of.slots, Event::Material);
    }
}

/// The setters of a material's instances in flight, by the material each
/// was passed, one entry per setter: a bind of a material with a setter in
/// flight ends only once that setter's statement is queued, so what was
/// queued for the bind is whole and the setter's copy goes after it.
#[derive(Debug)]
struct Setters {
    /// The materials being set.
    materials: Mutex<Vec<usize>>,
    /// Told when a setter ends.
    done: Condvar,
}

/// The setters in flight.
static SETTERS: Setters = Setters {
    materials: Mutex::new(Vec::new()),
    done: Condvar::new(),
};

/// How many setters are in flight, read by every bind with no lock.
static SETTING: AtomicUsize = AtomicUsize::new(0);

/// A setter of a material's instances in flight on this thread, from
/// before its function to after its statement.
#[derive(Debug)]
struct Setting(usize);

impl Setting {
    /// Entered before the game's function: the count's increment is a
    /// locked instruction, seen before any store or load of the function.
    fn new(material: usize) -> Self {
        SETTERS
            .materials
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(material);
        SETTING.fetch_add(1, Ordering::SeqCst);
        Self(material)
    }
}

impl Drop for Setting {
    /// Left once the setter's statement is queued.
    fn drop(&mut self) {
        let mut materials = SETTERS
            .materials
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(place) = materials.iter().position(|&material| material == self.0) {
            materials.swap_remove(place);
        }
        SETTING.fetch_sub(1, Ordering::SeqCst);
        drop(materials);
        SETTERS.done.notify_all();
    }
}

/// At the end of a bind of `material` with a setter in flight somewhere:
/// waits until no setter of `material` is.
fn setters_done(material: usize) {
    seen(BIND_WHILE_SETTING, 1);
    let mut materials = SETTERS
        .materials
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !materials.contains(&material) {
        return;
    }
    seen(BIND_WAITED, 1);
    while materials.contains(&material) {
        materials = SETTERS
            .done
            .wait(materials)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

/// The instances of the material at `material`, as its writer left them:
/// every block when `blocks`, the table when `textures`.
fn material_written(material: usize, (blocks, textures): (bool, bool)) {
    let Some((table, _)) = TABLE.get() else {
        return;
    };
    let Some(of) = instances(table, material).filter(|of| of.handles != 0) else {
        return;
    };
    if blocks {
        for block in 0..of.blocks {
            block_written(table, &of, block);
        }
    }
    if textures {
        table_written(table, &of);
    }
}

/// The block parameter `param` of the material at `material` names, when
/// it is one, and, when `constants_only`, its kind is a constant's.
fn param_block(material: usize, param: usize, constants_only: bool) -> Option<(usize, Instances)> {
    let (table, _) = TABLE.get()?;
    let param = param & 0xFF;
    if param == 0 {
        return None;
    }
    let materials = &table.materials;
    let of = instances(table, material).filter(|of| of.handles != 0)?;
    let params = pointer(of.shader + materials.params_at);
    if params == 0 {
        return None;
    }
    let record = params + materials.param_stride * (param - 1);
    if constants_only && byte(record + materials.param_kind_at) != materials.param_constant {
        return None;
    }
    Some((usize::from(word(record + materials.param_block_at)), of))
}

/// In place of a material's making: the function, then every block and
/// the table.
extern "system" fn material_created(material: usize) -> u64 {
    let result = call1(original(Hook::MaterialCreate), material);
    if feed::on() {
        material_written(material, (true, true));
    }
    result
}

/// In place of a material's parameter set: the function, then the
/// parameter's block, its handle read after the function, which may have
/// replaced it; a setter in flight from before the function to after the
/// block.
extern "system" fn material_param_set(
    material: usize,
    param: usize,
    source: usize,
    size: usize,
) -> u64 {
    let at = original(Hook::MaterialSetParam);
    if !feed::on() {
        return call4(at, (material, param, source, size));
    }
    let setting = Setting::new(material);
    let result = call4(at, (material, param, source, size));
    if let Some((table, _)) = TABLE.get()
        && let Some((block, of)) = param_block(material, param, false)
    {
        block_written(table, &of, block);
    }
    drop(setting);
    result
}

/// In place of a material's parameter copied from another's: the function,
/// then, for a constant parameter, its block, written whole in place.
extern "system" fn material_param_copied(
    material: usize,
    param: usize,
    source: usize,
    source_param: usize,
) -> u64 {
    let result = call4(
        original(Hook::MaterialCopyParam),
        (material, param, source, source_param),
    );
    if feed::on()
        && let Some((table, _)) = TABLE.get()
        && let Some((block, of)) = param_block(material, param, true)
    {
        block_written(table, &of, block);
    }
    result
}

/// In place of a material's texture index set: the function, then the
/// table, a setter in flight meanwhile.
extern "system" fn material_texture_set(material: usize, slot: usize) -> u64 {
    let at = original(Hook::MaterialSetTexture);
    if !feed::on() {
        return call2(at, (material, slot));
    }
    let setting = Setting::new(material);
    let result = call2(at, (material, slot));
    material_written(material, (false, true));
    drop(setting);
    result
}

/// In place of a material's texture table rebuilt: the function, then the
/// table, a setter in flight meanwhile.
extern "system" fn material_textures_rebuilt(material: usize) -> u64 {
    let at = original(Hook::MaterialRebuildTextures);
    if !feed::on() {
        return call1(at, material);
    }
    let setting = Setting::new(material);
    let result = call1(at, material);
    material_written(material, (false, true));
    drop(setting);
    result
}

/// In place of a material's bind: each handle `descriptor` names whose
/// stamp is 0, bound for the first time since it was written, is final;
/// then the function, which binds and stamps them all; then, while a setter
/// of the material is in flight, the wait for its statement. A full fence
/// keeps the function's stamps before the load of the setters' count.
extern "system" fn material_binding(material: usize, context: usize, descriptor: usize) -> u64 {
    let at = original(Hook::MaterialBind);
    if !feed::on() || descriptor == 0 {
        return call3(at, (material, context, descriptor));
    }
    if let Some((table, _)) = TABLE.get()
        && let Some(of) = instances(table, material).filter(|of| of.handles != 0)
    {
        let materials = &table.materials;
        let root = byte(descriptor + materials.bind_root_at);
        let view = byte(descriptor + materials.bind_view_at);
        if (root != materials.no_root_constant || view != 0)
            && of.slots != 0
            && stamp(table, &of, of.blocks) == 0
        {
            table_written(table, &of);
        }
        let textures = usize::from(byte(descriptor + materials.bind_textures_at));
        let blocks_at = descriptor + materials.bind_textures_at + 1 + textures;
        let named = usize::from(byte(blocks_at));
        for place in 0..named {
            let block = usize::from(byte(blocks_at + 1 + place));
            if block < of.blocks && stamp(table, &of, block) == 0 {
                block_written(table, &of, block);
            }
        }
    }
    let result = call3(at, (material, context, descriptor));
    fence(Ordering::SeqCst);
    if SETTING.load(Ordering::Relaxed) != 0 {
        setters_done(material);
    }
    result
}

/// In place of a record's rebuild: whether it writes a record is read at
/// the start; then the function, and the record it wrote, by the index it
/// gives back.
extern "system" fn record_rebuilt(set: usize) -> u64 {
    let at = original(Hook::RecordRebuild);
    let Some((table, image)) = feed::on().then(|| TABLE.get()).flatten() else {
        return call1(at, set);
    };
    let pool = &table.record_pool;
    let writes = set != 0 && qword(set + pool.rebuild_at) >> 63 == 1;
    let result = call1(at, set);
    if writes {
        let base = pointer(image + pool.pool);
        let records = if base == 0 {
            0
        } else {
            pointer(base + pool.records_at)
        };
        let stride = usize::try_from(dword(base + pool.stride_at)).unwrap_or(0);
        let index = usize::try_from(result & pool.index_mask).unwrap_or(0);
        if records != 0 {
            feed::written(records + index * stride, pool.record, Event::RecordPool);
        }
    }
    result
}

/// In place of a draw record's build: the function, then the item's draw
/// record, which it writes on every path.
extern "system" fn draw_record_built(
    item: usize,
    model: usize,
    third: u64,
    fourth: u64,
    fifth: u64,
) -> u64 {
    let result = call5(
        original(Hook::DrawRecord),
        (item, model, third, fourth, fifth),
    );
    if feed::on()
        && item != 0
        && let Some((table, _)) = TABLE.get()
    {
        let record = pointer(item + table.draw_record_at);
        if record != 0 {
            feed::written(record, table.draw_record, Event::WriteBack);
        }
    }
    result
}

/// The item of `entity` for view `view` with sub-item 0, 0 when it has
/// none.
fn view_item(table: &HeapEvents, entity: usize, view: u32) -> usize {
    let items = &table.view_items;
    let count = usize::try_from(dword(entity + items.item_count_at))
        .unwrap_or(0)
        .min(items.items_most);
    (0..count)
        .map(|place| pointer(entity + items.items_at + 8 * place))
        .find(|&item| {
            let key = dword(item + items.item_key_at);
            item != 0
                && key >> items.view_shift == view
                && (key >> items.sub_shift) & items.sub_mask == 0
        })
        .unwrap_or(0)
}

/// In place of a view's finish: the function, then the per-level instance
/// lists of the items it filled, final now, each list whole as its item's
/// draw record counts it.
extern "system" fn view_finished(view: usize) -> u64 {
    let result = call1(original(Hook::ViewFinish), view);
    if !feed::on() || view == 0 {
        return result;
    }
    let Some((table, image)) = TABLE.get() else {
        return result;
    };
    let items = &table.view_items;
    let index = dword(view + items.view_at);
    if index >> 31 == 1 {
        return result;
    }
    let list = image + items.lists + items.list_stride * usize::try_from(index).unwrap_or(0);
    let count = usize::try_from(dword(list + items.count_at)).unwrap_or(0);
    let entries = pointer(list + items.entries_at);
    if entries == 0 {
        return result;
    }
    let (mut last_entity, mut last_item) = (0, 0);
    for place in 0..count.min(WALK_GUARD) {
        let entity = pointer(entries + items.entry * place + items.entry_entity_at);
        if entity == 0
            || entity == last_entity
            || byte(entity + items.skip_at) & items.skip_bit != 0
        {
            continue;
        }
        last_entity = entity;
        let item = view_item(table, entity, index);
        if item == 0 || item == last_item {
            continue;
        }
        last_item = item;
        let record = pointer(item + table.draw_record_at);
        if record == 0 {
            continue;
        }
        let bytes =
            usize::try_from(dword(record + items.record_count_at)).unwrap_or(0) * items.list_entry;
        for level in 0..items.lods {
            let at = pointer(item + items.lod_lists_at + 8 * level);
            if at != 0 && bytes != 0 {
                feed::written(at, bytes, Event::InstanceLists);
            }
        }
    }
    if count > WALK_GUARD {
        seen(WALK_STOPPED, 1);
    }
    result
}

/// The code put in place of each of `table`'s functions, in the order of
/// its functions, with where its function as it was is kept.
fn hooks_of(table: &HeapEvents) -> [(&'static str, Function, usize, Hook); 17] {
    let code: [(usize, Hook); 17] = [
        (written_back as *const () as usize, Hook::WriteBack),
        (flipping as *const () as usize, Hook::Flip),
        (enqueueing_lists as *const () as usize, Hook::EnqueueLists),
        (enqueueing_batch as *const () as usize, Hook::EnqueueBatch),
        (discarding as *const () as usize, Hook::DiscardBatch),
        (kicking as *const () as usize, Hook::Kick),
        (kicking_async as *const () as usize, Hook::KickAsync),
        (phase_submitting as *const () as usize, Hook::EndPhase),
        (material_created as *const () as usize, Hook::MaterialCreate),
        (
            material_param_set as *const () as usize,
            Hook::MaterialSetParam,
        ),
        (
            material_param_copied as *const () as usize,
            Hook::MaterialCopyParam,
        ),
        (
            material_texture_set as *const () as usize,
            Hook::MaterialSetTexture,
        ),
        (
            material_textures_rebuilt as *const () as usize,
            Hook::MaterialRebuildTextures,
        ),
        (material_binding as *const () as usize, Hook::MaterialBind),
        (record_rebuilt as *const () as usize, Hook::RecordRebuild),
        (draw_record_built as *const () as usize, Hook::DrawRecord),
        (view_finished as *const () as usize, Hook::ViewFinish),
    ];
    let functions = table.functions();
    std::array::from_fn(|place| {
        let (name, function) = functions[place];
        let (hook, row) = code[place];
        (name, function, hook, row)
    })
}

/// Puts code in the place of the game's statements that a range of its
/// graphics heap is written, in the image at `base` whose executable hashes
/// to `build`, when Ravana knows the build and `RAVANA_HEAP_FEED` is not 0,
/// and tells the feed when all are in. Every function's start is checked
/// first, and none is taken over when one differs; one that still cannot
/// be placed leaves the rest out and the heap unfed, said, those placed
/// before it calling the game's functions as they were and nothing more.
/// Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !feed::wanted() {
        tracing::info!(target: "d3d12", "the graphics heap is copied as the rest of the game's memory (RAVANA_HEAP_FEED=0)");
        return;
    }
    let Some(table) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.heap_events)
    else {
        tracing::info!(target: "d3d12", "the graphics heap's statements are unknown for this build; the heap is not fed");
        return;
    };
    let _ = TABLE.set((table, base));
    if let Some(offset) = table.verify(base, |at, bytes| {
        let mut found = vec![0_u8; bytes.len()];
        ravana_sys::safe::read(at, &mut found) && found == bytes
    }) {
        tracing::warn!(target: "d3d12", offset = format_args!("{offset:#x}"), "a function of the graphics heap's statements is not as this build has it; the heap is not fed");
        return;
    }
    for (name, function, hook, row) in hooks_of(&table) {
        let placed = unsafe {
            ravana_sys::patch::detour::detour(
                base + function.offset,
                function.start,
                function.moved,
                hook,
                &ORIGINALS[row as usize],
            )
        };
        if let Err(error) = placed {
            tracing::warn!(target: "d3d12", name, offset = format_args!("{:#x}", function.offset), %error, "a function of the graphics heap's statements could not be taken over; the rest are left as they are and the heap is not fed");
            return;
        }
    }
    feed::hooked();
    tracing::info!(target: "d3d12", "the graphics heap's statements that a range is written are heard, all 17 functions taken over");
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::{PageState, Pool, bytes, trimmed};

    /// A page's mark is found by its memory alone, on the page grid of the
    /// pool, and none off the grid or past the pool.
    #[test]
    fn pages_are_found_on_the_pools_grid() {
        let pool = Pool {
            base: 0x10_0000,
            page: 0x1_0000,
            marks: (0..4).map(|_| AtomicUsize::new(0)).collect(),
        };
        assert!(pool.mark(0x10_0000).is_some() && pool.mark(0x13_0000).is_some());
        assert!(pool.mark(0x10_0040).is_none() && pool.mark(0x14_0000).is_none());
        assert!(pool.mark(0x0F_0000).is_none());
    }

    /// A cursor is trimmed down to the step, by no more than the bytes left
    /// below it; reads that cannot be made give zeros.
    #[test]
    fn cursors_trim_and_unread_bytes_are_zeros() {
        let table = ravana_title::hooks::hooks(ravana_title::identity::KNOWN_BUILDS[0].blake3)
            .map(|hooks| hooks.heap_events)
            .unwrap();
        let state = |cursor, left| PageState {
            record: 1,
            memory: 0,
            cursor,
            left,
        };
        assert_eq!(trimmed(&table, state(0x1_0050, 0x100)), 0x1_0000);
        assert_eq!(trimmed(&table, state(0x1_0050, 0x10)), 0x1_0040);
        assert_eq!(trimmed(&table, state(0x1_0000, 0x100)), 0x1_0000);
        ravana_sys::safe::install();
        assert_eq!(bytes::<8>(0), [0; 8]);
        assert_eq!(bytes::<4>(16), [0; 4]);
    }
}
