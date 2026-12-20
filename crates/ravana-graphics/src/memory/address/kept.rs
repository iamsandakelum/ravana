//! The address map's places kept current at each submission, with no
//! readying per draw, `RAVANA_ADDRESS_KEPT`. A program reading a buffer
//! through its descriptor record by address names no entry to the binder,
//! so nothing readies the copy it reads for each draw. Most copies stay
//! current by themselves: the fed heap by the game's announcements, buffer
//! objects the processor writes by their uploads at first use and at each
//! close of a write lock, takes and the owned pool as the card's own,
//! allotments by their uploads at making and at vertex fills. Two need
//! each submission:
//!
//! - **Copies the write log keeps**: windows and the copies of other
//!   buffer objects. The map tells what each page reads through before
//!   its entry is stored and after ([`reads`]), so the runs of such copies
//!   it names are known before a record can read them exactly. A
//!   submission asks the write log about every run, in its standing
//!   question where one stands, and brings each up to date. A window stays
//!   named while records naming it are written or faults hit it; unused
//!   for 30 seconds, the map lets it go.
//! - **Buffer objects under an open write lock.** Once the listing begins,
//!   an object is listed as its first write lock opens, and a submission
//!   takes the listed objects whose lock is open still and whose copies
//!   the map names, but those a list of the submission noted, which go up
//!   as before, to send them up ahead of its lists.
//!
//! The copies the buffer handles' views show are kept so too
//! (`crate::descriptor::buffer_handles::shown`): a program reads such a
//! buffer through its handle, and its list gives the entry no word, so no
//! draw readies the copy either. A window's or another copy's run the view
//! reaches is asked and brought up with the map's, and a buffer object
//! under an open write lock a view shows is sent as one the map names.
//!
//! A submission keeps the places current where one of its lists bound the
//! map for programs that read descriptor records by address
//! ([`super::bind_records`]); the first such bind of the run begins the
//! listing, the objects under an open lock then listed at once. With
//! `RAVANA_ADDRESS_KEPT=1` every submission keeps them current, the
//! listing running from the start; with `0` none does and nothing is held
//! or listed. The map's line tells the submissions that kept them and, a
//! submission, the windows and other copies asked, the KiB brought up, the
//! objects sent and the microseconds.

use std::collections::BTreeMap;
#[cfg(not(test))]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Instant;

use ravana_core::switches::Text;

use super::PAGE;
use crate::list::host::HostList;
use crate::memory::copy::{self, Copy};
use crate::memory::finals;
use crate::memory::uploaded::{self, Object};
use crate::output::costs::{self, Part};

/// Which submissions keep the map's places current: `RAVANA_ADDRESS_KEPT`.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests keep places current as each test says")
)]
static SWITCH: Text = Text::new("RAVANA_ADDRESS_KEPT");

/// The most runs dropped under one hold of the write log ahead of their
/// bringing up, as a flush drops its spans.
const ONE_HOLD: usize = 256;

/// Which submissions keep the map's places current.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Those with a list that bound the map for programs reading records
    /// by address: unset.
    Records,
    /// Every submission: `1`.
    Every,
    /// None: `0`.
    Never,
}

impl Mode {
    /// The mode the switch's text `text` gives: `1` every submission, `0`
    /// none, anything else or unset those whose lists read records.
    fn of(text: Option<&str>) -> Self {
        match text {
            Some("1") => Self::Every,
            Some("0") => Self::Never,
            _ => Self::Records,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The mode of the submissions prepared on this test thread.
    pub(crate) static MODE_TESTED: std::cell::Cell<Mode> = const { std::cell::Cell::new(Mode::Records) };

    /// Whether a list on this test thread bound the map for records.
    static RECORDS_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// What this test thread's submissions kept, as the map's line counts
    /// it.
    static COUNTED_TESTED: std::cell::Cell<[u64; COUNTED]> = const { std::cell::Cell::new([0; COUNTED]) };
}

/// Which submissions keep the map's places current, the switch read once;
/// in tests as the test on the thread says, those of lists reading
/// records unless it says otherwise.
fn mode() -> Mode {
    #[cfg(test)]
    {
        MODE_TESTED.get()
    }
    #[cfg(not(test))]
    {
        static MODE: OnceLock<Mode> = OnceLock::new();
        *MODE.get_or_init(|| Mode::of(SWITCH.get()))
    }
}

/// Whether a list bound the map for programs reading records by address
/// since the start.
#[cfg(not(test))]
static RECORDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a list bound the map for programs reading records by address
/// since the start; in tests, on this test thread.
fn records_seen() -> bool {
    #[cfg(test)]
    {
        RECORDS_TESTED.get()
    }
    #[cfg(not(test))]
    {
        RECORDS.load(Ordering::SeqCst)
    }
}

/// Notes that a list bound the map for programs reading records by
/// address: whether none had before.
fn see_records() -> bool {
    #[cfg(test)]
    {
        !RECORDS_TESTED.replace(true)
    }
    #[cfg(not(test))]
    {
        !RECORDS.swap(true, Ordering::SeqCst)
    }
}

/// A list bound the map for programs reading records by address: the
/// first of the run begins the listing of buffer objects under an open
/// write lock, those open now listed at once, so a submission finds the
/// locks opened before it too.
pub(super) fn records_bound() {
    if !records_seen() && see_records() && listing() {
        uploaded::note_open_now();
    }
}

/// Whether buffer objects under an open write lock are listed as their
/// locks open: from the start where every submission keeps the map's
/// places current, else once a list bound the map for records, and never
/// with `RAVANA_ADDRESS_KEPT=0`.
pub(super) fn listing() -> bool {
    match mode() {
        Mode::Every => true,
        Mode::Never => false,
        Mode::Records => records_seen(),
    }
}

/// Whether a submission of `lists` keeps the map's places current: with
/// the map on, where one of its lists bound the map for programs reading
/// records by address; every submission with `RAVANA_ADDRESS_KEPT=1` and
/// none with `0`.
fn keeps(lists: &[&HostList]) -> bool {
    super::on()
        && match mode() {
            Mode::Every => true,
            Mode::Never => false,
            Mode::Records => lists.iter().any(|list| list.address.reads_records()),
        }
}

/// A piece of a page the map names, of a copy the write log keeps.
#[derive(Debug, Clone)]
struct Held<W = Weak<Copy>> {
    /// Its copy, not kept alive by this.
    copy: W,
    /// The copy's serial.
    serial: u64,
    /// Its first title address.
    from: u64,
    /// The title address past it.
    to: u64,
}

impl<W> Held<W> {
    /// Whether it holds the same bytes of the same copy as `other`.
    fn same(&self, other: &Self) -> bool {
        (self.serial, self.from, self.to) == (other.serial, other.from, other.to)
    }
}

/// What a page reads through that submissions keep current.
#[derive(Debug)]
struct Read<W = Weak<Copy>> {
    /// The pieces of copies the write log keeps.
    logged: Vec<Held<W>>,
    /// The serials of buffer objects' copies, each once.
    objects: Vec<u64>,
}

/// The runs of title memory of copies the write log keeps: each copy, a
/// run's first title address and the address past it.
type Runs<W> = Vec<(W, u64, u64)>;

/// The map's pages as submissions keep them current.
#[derive(Debug)]
struct Pages<W = Weak<Copy>> {
    /// By page, the pieces of copies the write log keeps it reads through.
    logged: BTreeMap<u64, Vec<Held<W>>>,
    /// By page, the serials of buffer objects' copies it reads through.
    objects: BTreeMap<u64, Vec<u64>>,
    /// By the serial of a buffer object's copy, the pages reading through
    /// it.
    named: BTreeMap<u64, u32>,
    /// The pieces of `logged` joined into runs, made again after a change;
    /// none until then.
    runs: Option<Arc<Runs<W>>>,
}

impl<W: Clone> Pages<W> {
    /// None read.
    const fn new() -> Self {
        Self {
            logged: BTreeMap::new(),
            objects: BTreeMap::new(),
            named: BTreeMap::new(),
            runs: None,
        }
    }

    /// Adds `read`, what page `page` will read, to what it reads, so both
    /// stand until it is set.
    fn add(&mut self, page: u64, read: Read<W>) {
        if !read.logged.is_empty() {
            let known = self.logged.entry(page).or_default();
            let before = known.len();
            for piece in read.logged {
                if !known.iter().any(|kept| kept.same(&piece)) {
                    known.push(piece);
                }
            }
            if known.len() != before {
                self.runs = None;
            }
        }
        if !read.objects.is_empty() {
            let known = self.objects.entry(page).or_default();
            for serial in read.objects {
                if !known.contains(&serial) {
                    known.push(serial);
                    *self.named.entry(serial).or_default() += 1;
                }
            }
        }
    }

    /// Sets what page `page` reads to `read`.
    fn set(&mut self, page: u64, read: Read<W>) {
        let Read { logged, objects } = read;
        let alike = self.logged.get(&page).map_or(logged.is_empty(), |known| {
            known.len() == logged.len() && known.iter().zip(&logged).all(|(a, b)| a.same(b))
        });
        if !alike {
            self.runs = None;
            if logged.is_empty() {
                self.logged.remove(&page);
            } else {
                self.logged.insert(page, logged);
            }
        }
        let old = self.objects.remove(&page).unwrap_or_default();
        for &serial in old.iter().filter(|serial| !objects.contains(serial)) {
            if let Some(pages) = self.named.get_mut(&serial) {
                *pages -= 1;
                if *pages == 0 {
                    self.named.remove(&serial);
                }
            }
        }
        for &serial in objects.iter().filter(|serial| !old.contains(serial)) {
            *self.named.entry(serial).or_default() += 1;
        }
        if !objects.is_empty() {
            self.objects.insert(page, objects);
        }
    }

    /// The runs of the copies the write log keeps that pages read through,
    /// joined once after each change.
    fn runs(&mut self) -> Arc<Runs<W>> {
        if let Some(runs) = &self.runs {
            return Arc::clone(runs);
        }
        let runs = Arc::new(join(self.logged.values().flatten()));
        self.runs = Some(Arc::clone(&runs));
        runs
    }

    /// Whether a page reads through the buffer object's copy of serial
    /// `serial`.
    fn names(&self, serial: u64) -> bool {
        self.named.contains_key(&serial)
    }
}

/// The map's pages.
static PAGES: Mutex<Pages> = Mutex::new(Pages::new());

/// The map's pages locked.
fn pages() -> MutexGuard<'static, Pages> {
    PAGES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Page `page` reads through `pieces`, each a copy with its first byte and
/// end in the page: before its entry is stored, what it will read, added
/// to what it read, so both stand meanwhile; once `stored`, what it reads,
/// in their place. Only the pieces of copies the write log keeps and the
/// serials of buffer objects' copies are held; nothing with
/// `RAVANA_ADDRESS_KEPT=0`.
pub(super) fn reads(page: u64, pieces: &[(Arc<Copy>, u32, u32)], stored: bool) {
    if mode() == Mode::Never {
        return;
    }
    let read = read_of(page, pieces);
    if !stored && read.logged.is_empty() && read.objects.is_empty() {
        return;
    }
    let mut pages = pages();
    if stored {
        pages.set(page, read);
    } else {
        pages.add(page, read);
    }
}

/// What page `page` reads through `pieces` that submissions keep current:
/// the pieces of copies the write log keeps, and the serials of buffer
/// objects' copies; nothing of any other copy.
fn read_of(page: u64, pieces: &[(Arc<Copy>, u32, u32)]) -> Read {
    let start = page * PAGE;
    let mut read = Read {
        logged: Vec::new(),
        objects: Vec::new(),
    };
    for (copy, from, to) in pieces {
        match keeping(copy) {
            Keeping::Logged => read.logged.push(Held {
                copy: Arc::downgrade(copy),
                serial: copy.serial(),
                from: start + u64::from(*from),
                to: start + u64::from(*to),
            }),
            Keeping::Object if !read.objects.contains(&copy.serial()) => {
                read.objects.push(copy.serial());
            }
            Keeping::Object | Keeping::Itself => {}
        }
    }
    read
}

/// What keeping a copy current asks of a submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keeping {
    /// A copy the write log keeps, a window or another buffer's: its runs
    /// asked of the write log and brought up.
    Logged,
    /// A buffer object's copy: sent while a write lock on it is open.
    Object,
    /// Current by itself, as the fed heap is.
    Itself,
}

/// What keeping `copy` current asks of a submission.
fn keeping(copy: &Copy) -> Keeping {
    if !copy.is_fed() {
        Keeping::Logged
    } else if copy.has_object() {
        Keeping::Object
    } else {
        Keeping::Itself
    }
}

/// The runs of `held`, every page's pieces of copies the write log keeps:
/// each copy's pieces joined where they meet or touch, in order of copy
/// and address.
fn join<'a, W: Clone + 'a>(held: impl IntoIterator<Item = &'a Held<W>>) -> Runs<W> {
    let mut pieces: Vec<&Held<W>> = held.into_iter().collect();
    pieces.sort_unstable_by_key(|piece| (piece.serial, piece.from));
    let mut runs: Vec<(u64, W, u64, u64)> = Vec::new();
    for piece in pieces {
        match runs.last_mut() {
            Some(last) if last.0 == piece.serial && piece.from <= last.3 => {
                last.3 = last.3.max(piece.to);
            }
            _ => runs.push((piece.serial, piece.copy.clone(), piece.from, piece.to)),
        }
    }
    runs.into_iter()
        .map(|(_, copy, from, to)| (copy, from, to))
        .collect()
}

/// Whether a page of the map reads through the buffer object's copy of
/// serial `serial`.
fn names_object(serial: u64) -> bool {
    pages().names(serial)
}

/// The runs a submission keeps current, those of the map's pages `paged`
/// and those of the copies the buffer handles' views show, `shown`, each
/// with the title memory a view reaches, `of` giving a copy's serial and
/// what keeping it asks ([`keeping`]): the copies the write log keeps among
/// `shown` taken as the pages' pieces are and joined with `paged` where
/// they meet; and the serials of the buffer objects' copies among them,
/// each once, sent while a write lock on them is open as those the map
/// names are. A copy current by itself asks nothing.
fn with_shown<W: Clone>(
    paged: impl Iterator<Item = (W, u64, u64)>,
    shown: Vec<(W, u64, u64)>,
    of: impl Fn(&W) -> (u64, Keeping),
) -> (Runs<W>, Vec<u64>) {
    if shown.is_empty() {
        return (paged.collect(), Vec::new());
    }
    let mut pieces: Vec<Held<W>> = paged
        .map(|(copy, from, to)| Held {
            serial: of(&copy).0,
            copy,
            from,
            to,
        })
        .collect();
    let mut objects = Vec::new();
    for (copy, from, to) in shown {
        match of(&copy) {
            (serial, Keeping::Logged) => pieces.push(Held {
                copy,
                serial,
                from,
                to,
            }),
            (serial, Keeping::Object) if !objects.contains(&serial) => objects.push(serial),
            (_, Keeping::Object | Keeping::Itself) => {}
        }
    }
    (join(&pieces), objects)
}

/// Keeps the map's places current for a submission of `lists`, where
/// `keeps` says it does: every run of a copy the write log keeps that
/// the map or a buffer handle's view names asked of the write log and
/// brought up to date, and the buffer objects under an open write lock
/// whose copies the map or a buffer handle's view names taken to go up
/// ahead of its lists, but those its lists noted, which go up as before;
/// the time counted as the refreshes' part of preparing. Called after its
/// lists' steps, while its question to the write log stands. The bytes
/// brought up.
pub fn keep(lists: &[&HostList]) -> u64 {
    if !keeps(lists) {
        return 0;
    }
    let began = Instant::now();
    let joined = pages().runs();
    let paged = joined
        .iter()
        .filter_map(|(copy, from, to)| Some((copy.upgrade()?, *from, *to)));
    let (runs, objects) = with_shown(
        paged,
        crate::descriptor::buffer_handles::shown(),
        |copy: &Arc<Copy>| (copy.serial(), keeping(copy)),
    );
    ask(&runs);
    let bytes = bring_up(&runs);
    let open: Vec<Arc<Object>> =
        uploaded::open_named(|serial| objects.contains(&serial) || names_object(serial))
            .into_iter()
            .filter(|object| !noted(lists, object))
            .collect();
    if !open.is_empty() {
        uploaded::submitting(&open);
    }
    tally(&runs, bytes, open.len(), began);
    costs::add_part(Part::Refresh, began.elapsed());
    bytes
}

/// Whether a list of `lists` noted `object` as read under an open write
/// lock, so it goes up as before.
fn noted(lists: &[&HostList], object: &Arc<Object>) -> bool {
    lists.iter().any(|list| {
        list.open_uses()
            .iter()
            .any(|used| Arc::ptr_eq(used, object))
    })
}

/// Asks the write log about `runs` as a submission asks about its lists'
/// refreshes: the parts of copies it answers for that no final range
/// holds, but memory views show with light refresh, added to the standing
/// question, and the runs views show guarded in one batch.
fn ask(runs: &[(Arc<Copy>, u64, u64)]) {
    let light = copy::light();
    let mut asked = Vec::new();
    let mut guarded = Vec::new();
    for (copy, from, to) in runs {
        let (Ok(from), Ok(to)) = (usize::try_from(*from), usize::try_from(*to)) else {
            continue;
        };
        if copy.on_views() {
            guarded.push((from, to));
        }
        if copy.watched() && !(light && copy.on_views()) {
            asked.extend(finals::outside(from, to).unwrap_or_else(|| vec![(from, to)]));
        }
    }
    if !asked.is_empty() {
        ravana_watch::ask::more(&asked);
    }
    if !guarded.is_empty() {
        ravana_watch::guards::guard_batch(&guarded);
    }
}

/// Brings `runs` up to date as a flush brings its spans: with light
/// refresh and 256 runs or fewer, those whose copies know nothing is new
/// dropped first under one hold of the write log. The bytes taken.
fn bring_up(runs: &[(Arc<Copy>, u64, u64)]) -> u64 {
    if !copy::light() || runs.len() > ONE_HOLD {
        return runs
            .iter()
            .map(|(copy, from, to)| copy.refresh(*from, to.saturating_sub(*from)))
            .sum();
    }
    let stale: Vec<&(Arc<Copy>, u64, u64)> = {
        let reading = ravana_watch::reading();
        runs.iter()
            .filter(|(copy, from, to)| !copy.knows_nothing_new(&reading, *from, *to))
            .collect()
    };
    stale
        .iter()
        .map(|(copy, from, to)| copy.refresh_checked(*from, to.saturating_sub(*from)))
        .sum()
}

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Submissions that kept the places current.
    Submissions = 0,
    /// Windows asked.
    Windows = 1,
    /// Other copies the write log keeps asked.
    Buffers = 2,
    /// Bytes brought up.
    Bytes = 3,
    /// Buffer objects under an open write lock sent.
    Open = 4,
    /// Microseconds spent.
    Micros = 5,
}

/// How many kinds [`COUNTS`] counts.
pub(super) const COUNTED: usize = 6;

/// What submissions keeping the places current did since the map's line
/// last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Counts a submission that kept the places current: the windows and the
/// other copies among `runs`, the `bytes` brought up, the `open` objects
/// sent, and the time since `began`.
fn tally(runs: &[(Arc<Copy>, u64, u64)], bytes: u64, open: usize, began: Instant) {
    let mut amounts = [0_u64; COUNTED];
    let mut last = None;
    for (copy, ..) in runs {
        if last == Some(copy.serial()) {
            continue;
        }
        last = Some(copy.serial());
        let kind = if copy.is_window() {
            Counted::Windows
        } else {
            Counted::Buffers
        };
        amounts[kind as usize] += 1;
    }
    amounts[Counted::Submissions as usize] = 1;
    amounts[Counted::Bytes as usize] = bytes;
    amounts[Counted::Open as usize] = u64::try_from(open).unwrap_or(u64::MAX);
    amounts[Counted::Micros as usize] =
        u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
    for (count, amount) in COUNTS.iter().zip(amounts) {
        count.fetch_add(amount, Ordering::Relaxed);
    }
    #[cfg(test)]
    COUNTED_TESTED.with(|counted| {
        let mut now = counted.get();
        for (total, amount) in now.iter_mut().zip(amounts) {
            *total += amount;
        }
        counted.set(now);
    });
}

/// What submissions keeping the places current did since this was last
/// asked, the counts starting again: the submissions, the windows and
/// other copies asked, the bytes brought up, the objects sent and the
/// microseconds.
pub(super) fn take_counts() -> [u64; COUNTED] {
    COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// What this test thread's submissions kept so far, in the order of
/// [`take_counts`].
#[cfg(test)]
pub(crate) fn counted_tested() -> [u64; COUNTED] {
    COUNTED_TESTED.get()
}

#[cfg(test)]
mod tests {
    use super::{Held, Keeping, Mode, Pages, Read, join, with_shown};

    /// A piece of copy `serial` over `[from, to)`.
    fn piece(serial: u64, (from, to): (u64, u64)) -> Held<u64> {
        Held {
            copy: serial,
            serial,
            from,
            to,
        }
    }

    /// What a page reads: pieces of copies the write log keeps and the
    /// serials of objects' copies.
    fn read(logged: &[(u64, (u64, u64))], objects: &[u64]) -> Read<u64> {
        Read {
            logged: logged
                .iter()
                .map(|&(serial, range)| piece(serial, range))
                .collect(),
            objects: objects.to_vec(),
        }
    }

    /// The switch with values of our own: `1` every submission, `0` none,
    /// unset and anything else those whose lists read records.
    #[test]
    fn the_switch_names_the_submissions() {
        assert_eq!(Mode::of(None), Mode::Records);
        assert_eq!(Mode::of(Some("1")), Mode::Every);
        assert_eq!(Mode::of(Some("0")), Mode::Never);
        assert_eq!(Mode::of(Some("yes")), Mode::Records);
        assert_eq!(Mode::of(Some(" 1")), Mode::Records);
    }

    /// The pieces of every page joined: a copy's pieces meeting or
    /// touching join into one run, pieces apart stay apart, two copies'
    /// runs never join, in order of copy and address.
    #[test]
    fn pieces_join_into_runs_by_copy() {
        let pieces = [
            piece(7, (0x3_0000, 0x4_0000)),
            piece(5, (0x1_0000, 0x1_8000)),
            piece(7, (0x1_0000, 0x2_0000)),
            piece(7, (0x2_0000, 0x3_0000)),
            piece(5, (0x1_8000, 0x2_0000)),
            piece(5, (0x5_0000, 0x6_0000)),
            piece(7, (0x3_8000, 0x3_9000)),
        ];
        assert_eq!(
            join(&pieces),
            [
                (5, 0x1_0000, 0x2_0000),
                (5, 0x5_0000, 0x6_0000),
                (7, 0x1_0000, 0x4_0000),
            ]
        );
        let none: [Held<u64>; 0] = [];
        assert_eq!(join(&none), []);
    }

    /// A page's new reads stand beside its old ones from before its store
    /// until it is set: a window's run joins across two pages, an object's
    /// copy is named while any page reads through it, and once both pages
    /// are cleared nothing is held.
    #[test]
    fn pages_hold_old_and_new_reads_around_the_store() {
        let mut pages: Pages<u64> = Pages::new();
        pages.add(1, read(&[(4, (0x1_0000, 0x2_0000))], &[9]));
        pages.set(1, read(&[(4, (0x1_0000, 0x2_0000))], &[9]));
        pages.add(2, read(&[(4, (0x2_0000, 0x2_8000))], &[9]));
        pages.set(2, read(&[(4, (0x2_0000, 0x2_8000))], &[9]));
        assert_eq!(*pages.runs(), [(4, 0x1_0000, 0x2_8000)]);
        assert!(pages.names(9) && !pages.names(7));
        pages.add(1, read(&[], &[7]));
        assert!(pages.names(9) && pages.names(7));
        assert_eq!(*pages.runs(), [(4, 0x1_0000, 0x2_8000)]);
        pages.set(1, read(&[], &[7]));
        assert!(pages.names(9) && pages.names(7));
        assert_eq!(*pages.runs(), [(4, 0x2_0000, 0x2_8000)]);
        pages.set(2, read(&[], &[]));
        assert!(!pages.names(9) && pages.names(7));
        pages.set(1, read(&[], &[]));
        assert!(!pages.names(7));
        assert_eq!(*pages.runs(), []);
        assert!(pages.logged.is_empty() && pages.objects.is_empty() && pages.named.is_empty());
    }

    /// The copies buffer handles' views show join the pages' runs: a piece
    /// of a copy the write log keeps meeting a page's run of the same copy
    /// joins it, one apart stays apart, another copy's stands alone; a
    /// buffer object's copy is named once however many views show it, and
    /// a copy current by itself asks nothing; with nothing shown the pages'
    /// runs stand as they are.
    #[test]
    fn shown_copies_join_the_pages_runs() {
        let of = |copy: &u64| {
            let kept = match *copy {
                1..=5 => Keeping::Logged,
                7 | 8 => Keeping::Object,
                _ => Keeping::Itself,
            };
            (*copy, kept)
        };
        let paged = [(4, 0x1_0000, 0x2_0000), (5, 0x8_0000, 0x9_0000)];
        let shown = vec![
            (4, 0x1_8000, 0x2_8000),
            (4, 0x4_0000, 0x4_1000),
            (2, 0x10_0000, 0x10_0100),
            (7, 0, 64),
            (7, 64, 128),
            (9, 0, 64),
        ];
        let (runs, objects) = with_shown(paged.into_iter(), shown, of);
        assert_eq!(
            runs,
            [
                (2, 0x10_0000, 0x10_0100),
                (4, 0x1_0000, 0x2_8000),
                (4, 0x4_0000, 0x4_1000),
                (5, 0x8_0000, 0x9_0000),
            ]
        );
        assert_eq!(objects, [7]);
        let (runs, objects) = with_shown(paged.into_iter(), Vec::new(), of);
        assert_eq!(runs, paged);
        assert_eq!(objects, [0_u64; 0]);
    }
}
