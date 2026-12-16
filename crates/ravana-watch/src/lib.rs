//! What the game writes to its memory, and when. Private memory is watched
//! by the kernel, views of sections by guards (read-only blocks whose first
//! write faults into the one fault handler), and the writes neither can see
//! are told by the platform. Every answer goes into one write log keyed by
//! stamps, which every copy of the game's memory compares with its own.
//! Beside it: the mapping-change lock, the book of views, kernel-write
//! windows, and the notices the platform sends of every change.

pub mod ask;
pub mod beside;
pub mod combined;
pub mod decode;
pub mod fault;
pub mod guards;
pub mod hash;
pub mod held;
pub mod hooks;
pub mod kernel;
mod log;
pub mod mapping;
pub mod merge;
pub mod notices;
mod os;
mod place;
mod quiet;
pub mod reservations;
mod settings;
mod sites;
pub mod trackers;
pub mod views;

#[cfg(test)]
mod tests;

/// Bytes of a block: the unit of guards and of the write log's pages.
pub const BLOCK: usize = quiet::BLOCK;

/// Plans where the run's threads go, once, before the title starts: with
/// `RAVANA_LINE_CORE` (on unless 0) a core of the fast ones is kept for the
/// submission line's thread, every other thread of the process off it.
pub fn plan_placement() {
    place::plan();
}

/// The CPU sets the game's threads at normal priority or above keep to,
/// as the plan read them: the fast cores the line's core leaves, on a
/// processor that mixes core kinds with ten fast logical processors or
/// more there; none before the plan or where they are not placed.
pub fn title_sets() -> &'static [u32] {
    place::title_sets()
}

/// The logical processors the plan leaves beside the fast cores the
/// game's threads keep to and the line's core, which count the threads
/// applying the game's list calls: the efficiency cores of a processor
/// mixing core kinds; none before the plan, where the game's threads are
/// not placed, or where the process may not run on every processor.
pub fn list_room() -> Option<usize> {
    place::list_room()
}

/// The CPU sets the graphics driver's background threads keep to: the
/// last two logical processors the game's threads and the line's core
/// leave, or the last two beside the line's core where the game's take
/// every other; none where the process may not run on every processor.
pub fn parked_sets() -> Vec<ravana_sys::cpu::CpuSet> {
    place::parked()
}

/// Places the calling thread as a helper of Ravana's that a frame waits
/// for one by one: at the helpers' priority and, from `RAVANA_FAST_CORES`
/// 1, on the fast cores, as the write watch's own askers are placed.
pub fn place_helper() {
    place::place(place::Role::Chain);
}

/// Places the calling thread as the submission line's: at highest priority
/// on the core kept for it, or with none kept above normal and, from
/// `RAVANA_FAST_CORES` 1, on the fast cores.
pub fn place_line() {
    place::place(place::Role::Line);
}

/// Places the calling thread as a record round's, as the line's.
pub fn place_round() {
    place::place(place::Role::Round);
}

/// Places the calling thread as one of a pool sharing the line's, a
/// landing's or a round's work: at the helpers' priority and, from
/// `RAVANA_FAST_CORES` 2, on the fast cores.
pub fn place_pool() {
    place::place(place::Role::Pool);
}

/// Places the calling thread as one applying the game's list calls: as one
/// of a pool, but one below the helpers' priority with `RAVANA_THIN_YIELDS`
/// and on any processor with `RAVANA_THIN_ANYWHERE`.
pub fn place_list_thread() {
    place::place(place::Role::List);
}

/// Places the calling thread as one doing streaming work: one below the
/// threads applying the game's list calls, the lowest at least, and on the
/// cores outside the fast ones where the processor has them.
pub fn place_streaming() {
    place::place_streaming();
}

/// Whether the submission query stands.
pub fn standing() -> bool {
    log::LOG.standing()
}

/// A shared hold of the write log, for many questions at once: a whole
/// refresh flush asks under one hold.
#[derive(Debug)]
pub struct Reading(std::sync::RwLockReadGuard<'static, log::State>);

/// Takes a shared hold of the write log.
pub fn reading() -> Reading {
    Reading(log::LOG.read())
}

impl Reading {
    /// Whether a copy whose taken stamps for pages `[first, last)` are
    /// `notes` (from the range's first page), and whose latest whole-range
    /// note holding the range is `whole` (0: none), holds every byte written
    /// there: the range is quiet or covered by a query, and nothing was
    /// found written after the copy took it.
    pub fn nothing_new(&self, first: u64, last: u64, notes: &[u64], whole: u64) -> bool {
        self.0.nothing_new(first, last, notes, whole)
    }

    /// The 4 KiB parts of `page` written after a copy took it at `taken`, as
    /// bit `n` for part `n`: all of them where the log does not know which.
    pub fn parts_after(&self, page: u64, taken: u64) -> u16 {
        self.0.parts_after(page, taken)
    }
}

/// Times a reader or writer found the write log's lock taken.
pub fn log_waits() -> u64 {
    log::LOG.waits()
}
