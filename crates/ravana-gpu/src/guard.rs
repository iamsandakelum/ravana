//! Writes the game's CPU makes into memory that lives on the card
//! ([`crate::title::Title::live_on_card`]). Shaders reach that memory in its
//! mirror on the card, so what the CPU writes must go up before the GPU
//! reads it. The game's views of it are made read-only a 4 KiB page at a
//! time; the first write to a page faults into Ravana's handler, which
//! notes the page written and makes every view of it writable again, as a
//! write through one view changes what all of them show. At each
//! submission the written pages are made read-only once more, then copied
//! into upload memory and up into the mirror ahead of the submission's
//! work. Ravana's own view of the memory is never guarded: what Ravana
//! writes for the game is noted as written instead.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, Once, PoisonError};

use windows::Win32::Foundation::STATUS_ACCESS_VIOLATION;
use windows::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH,
    EXCEPTION_POINTERS,
};
use windows::Win32::System::Memory::MEM_COMMIT;

use crate::arena::Arena;

/// The bits of a guarded page's offset.
const PAGE_BITS: u32 = 12;

/// Bytes of a guarded page, the PC's own.
pub(crate) const PAGE: u64 = 1 << PAGE_BITS;

/// Guarded pages the game's addresses span: 128 GiB, the directory's reach.
const PAGES: usize = 1 << 25;

/// The game's pages made read-only by the guards, a bit each, which the
/// handler looks at before it takes a lock.
static PROTECTED: [AtomicU64; PAGES / 64] = [const { AtomicU64::new(0) }; PAGES / 64];

/// The read-only page protection.
const READ_ONLY: u32 = 0x02;

/// The read-write page protection.
const READ_WRITE: u32 = 0x04;

/// Pages written and sent up, faults taken, and sends, since the start.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// One of the game's views of memory living on the card.
#[derive(Debug, Clone, Copy)]
struct View {
    /// The address just past it.
    end: u64,
    /// The arena it shows.
    arena: &'static Arena,
    /// The arena's byte its first address shows.
    offset: u64,
}

/// What the guards hold.
#[derive(Debug, Default)]
struct Guards {
    /// The game's views of arenas that live on the card, by first address.
    views: BTreeMap<u64, View>,
    /// Per arena living on the card, the arena and the pages of it written
    /// since they were last sent up, by their offset in it.
    written: HashMap<u64, (&'static Arena, BTreeSet<u64>)>,
    /// Arenas whose whole memory goes up at the next send, as they have just
    /// come to live on the card.
    whole: Vec<&'static Arena>,
}

/// The guards.
static GUARDS: Mutex<Option<Guards>> = Mutex::new(None);

/// Locks the guards.
fn guards() -> MutexGuard<'static, Option<Guards>> {
    GUARDS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the game's page `page` is guarded now.
fn protected(page: u64) -> bool {
    usize::try_from(page >> 6)
        .ok()
        .and_then(|word| PROTECTED.get(word))
        .is_some_and(|word| word.load(Ordering::Acquire) >> (page & 63) & 1 != 0)
}

/// Notes page `page` guarded when `on`, else not.
fn mark(page: u64, on: bool) {
    let Some(word) = usize::try_from(page >> 6)
        .ok()
        .and_then(|word| PROTECTED.get(word))
    else {
        return;
    };
    let bit = 1 << (page & 63);
    if on {
        word.fetch_or(bit, Ordering::AcqRel);
    } else {
        word.fetch_and(!bit, Ordering::AcqRel);
    }
}

/// Sets the protection of the game's pages `[first, last)` to `protection`,
/// leaving alone pages whose protection is neither read-only nor
/// read-write (not the guards' to change); whether it did.
fn set(first: u64, last: u64, protection: u32) -> bool {
    let (Ok(at), Ok(bytes)) = (
        usize::try_from(first << PAGE_BITS),
        usize::try_from((last - first) << PAGE_BITS),
    ) else {
        return false;
    };
    let Ok(old) = (unsafe { ravana_sys::vm::protect(at, bytes, protection) }) else {
        return false;
    };
    if old == READ_ONLY || old == READ_WRITE {
        return true;
    }
    let _ = unsafe { ravana_sys::vm::protect(at, bytes, old) };
    false
}

impl Guards {
    /// The game's pages showing page `offset` of `arena`, as runs of the
    /// game's pages.
    fn showing(&self, arena: &Arena, offset: u64, pages: u64) -> Vec<(u64, u64)> {
        let end = offset + (pages << PAGE_BITS);
        self.views
            .iter()
            .filter(|(_, view)| view.arena.id() == arena.id())
            .filter_map(|(&va, view)| {
                let shown = view.offset..view.offset + (view.end - va);
                let from = offset.max(shown.start);
                let to = end.min(shown.end);
                (from < to).then(|| {
                    let first = (va + (from - view.offset)) >> PAGE_BITS;
                    (first, first + ((to - from) >> PAGE_BITS))
                })
            })
            .collect()
    }

    /// Forgets what the views show of `[va, end)`, keeping their parts
    /// outside it; its pages are guarded no more.
    fn cut(&mut self, va: u64, end: u64) {
        let starts: Vec<u64> = self
            .views
            .range(..end)
            .filter(|(_, view)| view.end > va)
            .map(|(&start, _)| start)
            .collect();
        for start in starts {
            let Some(view) = self.views.remove(&start) else {
                continue;
            };
            if start < va {
                self.views.insert(start, View { end: va, ..view });
            }
            if view.end > end {
                self.views.insert(
                    end,
                    View {
                        offset: view.offset + (end - start),
                        ..view
                    },
                );
            }
        }
        ((va >> PAGE_BITS)..end.div_ceil(PAGE)).for_each(|page| mark(page, false));
    }

    /// The view holding the game's address `va`, and the arena's byte it
    /// shows there.
    fn view_at(&self, va: u64) -> Option<(View, u64)> {
        let (&start, view) = self.views.range(..=va).next_back()?;
        (va < view.end).then(|| (*view, view.offset + (va - start)))
    }

    /// Notes the arena's pages `[offset, offset + bytes)` written.
    fn note_written(&mut self, arena: &'static Arena, offset: u64, bytes: u64) {
        let first = offset >> PAGE_BITS;
        let last = (offset + bytes).div_ceil(PAGE);
        let (_, pages) = self
            .written
            .entry(arena.id())
            .or_insert_with(|| (arena, BTreeSet::new()));
        pages.extend(first..last);
    }

    /// Makes writable every view of the arena's page holding the game's
    /// address `va`, and notes the page written; whether `va` is in a view.
    fn open(&mut self, va: u64) -> bool {
        let Some((view, offset)) = self.view_at(va) else {
            return false;
        };
        let page = offset & !(PAGE - 1);
        for (first, last) in self.showing(view.arena, page, 1) {
            if (first..last).any(protected) {
                set(first, last, READ_WRITE);
                (first..last).for_each(|page| mark(page, false));
            }
        }
        self.note_written(view.arena, page, PAGE);
        true
    }
}

/// Whether the game's address `va` is committed and writable now.
fn writable(va: u64) -> bool {
    let Ok(at) = usize::try_from(va) else {
        return false;
    };
    ravana_sys::vm::query(at).is_ok_and(|region| {
        region.state == MEM_COMMIT.0 && matches!(region.protect & 0xFF, 0x04 | 0x08 | 0x40 | 0x80)
    })
}

/// Takes a write fault on a guarded page: the page is opened and noted
/// written, and the write made again. A page another thread opened between
/// this thread's fault and its look is writable already: the write is made
/// again too.
unsafe extern "system" fn on_write(info: *mut EXCEPTION_POINTERS) -> i32 {
    let Some(record) =
        (unsafe { info.as_ref() }).and_then(|info| unsafe { info.ExceptionRecord.as_ref() })
    else {
        return EXCEPTION_CONTINUE_SEARCH;
    };
    if record.ExceptionCode != STATUS_ACCESS_VIOLATION
        || record.NumberParameters < 2
        || record.ExceptionInformation[0] != 1
    {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let va = record.ExceptionInformation[1] as u64;
    let mut guards = guards();
    let Some(guards) = guards.as_mut() else {
        return EXCEPTION_CONTINUE_SEARCH;
    };
    if guards.view_at(va).is_none() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    if protected(va >> PAGE_BITS) && guards.open(va) {
        COUNTS[1].fetch_add(1, Ordering::Relaxed);
        return EXCEPTION_CONTINUE_EXECUTION;
    }
    if writable(va) {
        return EXCEPTION_CONTINUE_EXECUTION;
    }
    EXCEPTION_CONTINUE_SEARCH
}

/// Puts the handler in place, once, ahead of Ravana's others.
fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = unsafe { AddVectoredExceptionHandler(1, Some(on_write)) };
    });
}

/// The game shows `bytes` of `arena` from `offset` at `va`, in place of
/// whatever it showed there: guarded too once the arena lives on the card,
/// its pages sent up at the next send.
pub(crate) fn shown(va: u64, bytes: u64, arena: &'static Arena, offset: u64) {
    let mut guards = guards();
    let guards = guards.get_or_insert_with(Guards::default);
    guards.cut(va, va + bytes);
    guards.views.insert(
        va,
        View {
            end: va + bytes,
            arena,
            offset,
        },
    );
    if arena.on_card() {
        guards.note_written(arena, offset, bytes);
    }
}

/// Nothing of the game's shows at `[va, va + bytes)` any more.
pub(crate) fn unshown(va: u64, bytes: u64) {
    let mut guards = guards();
    let Some(guards) = guards.as_mut() else {
        return;
    };
    guards.cut(va, va + bytes);
}

/// `arena` has come to live on the card: its whole memory goes up at the
/// next send, and its views are guarded from then on.
pub(crate) fn on_card(arena: &'static Arena) {
    install();
    let mut guards = guards();
    let guards = guards.get_or_insert_with(Guards::default);
    guards.whole.push(arena);
}

/// Notes `[offset, offset + bytes)` of `arena` written, its pages to go up
/// at the next send from the section as it is: memory that has just come
/// to have card memory behind it. The game's views stay as they are.
pub(crate) fn note(arena: &'static Arena, offset: u64, bytes: u64) {
    let mut guards = guards();
    let guards = guards.get_or_insert_with(Guards::default);
    guards.note_written(arena, offset, bytes);
}

/// Ravana wrote `[va, va + bytes)` for the game through a view of its own,
/// or the kernel is about to write it: noted written where it lives on the
/// card, its pages opened first so the kernel's write does not fail.
pub(crate) fn writing(va: u64, bytes: u64) {
    let mut guards = guards();
    let Some(guards) = guards.as_mut() else {
        return;
    };
    let mut at = va & !(PAGE - 1);
    while at < va + bytes {
        guards.open(at);
        at += PAGE;
    }
}

/// What goes up at one send: per arena living on the card, its whole
/// memory, or runs of written bytes as `(offset, bytes)`.
#[derive(Debug, Default)]
pub(crate) struct Send {
    /// Arenas whose whole memory goes up, from their place in the PC's
    /// memory.
    pub(crate) whole: Vec<&'static Arena>,
    /// Per arena, runs of written bytes, guarded again before this returns.
    pub(crate) runs: Vec<(&'static Arena, Vec<(u64, u64)>)>,
}

/// Takes what is to go up at a submission: the pages written since the last
/// send are made read-only again first, so a write after this faults and
/// goes up at the next one.
pub(crate) fn take() -> Send {
    let mut guards = guards();
    let Some(guards) = guards.as_mut() else {
        return Send::default();
    };
    let whole = std::mem::take(&mut guards.whole);
    let written = std::mem::take(&mut guards.written);
    let mut send = Send {
        whole: whole.clone(),
        runs: Vec::new(),
    };
    let whole_ids: BTreeSet<u64> = whole.iter().map(|arena| arena.id()).collect();
    for arena in &whole {
        for (first, last) in guards.showing(arena, 0, arena.bytes() >> PAGE_BITS) {
            if set(first, last, READ_ONLY) {
                (first..last).for_each(|page| mark(page, true));
            }
        }
    }
    for (_, (arena, pages)) in written {
        if whole_ids.contains(&arena.id()) {
            continue;
        }
        let mut runs: Vec<(u64, u64)> = Vec::new();
        for page in pages {
            match runs.last_mut() {
                Some((first, count)) if *first + *count == page => *count += 1,
                _ => runs.push((page, 1)),
            }
        }
        for &(page, count) in &runs {
            for (first, last) in guards.showing(arena, page << PAGE_BITS, count) {
                if set(first, last, READ_ONLY) {
                    (first..last).for_each(|page| mark(page, true));
                }
            }
        }
        COUNTS[0].fetch_add(
            runs.iter().map(|&(_, count)| count).sum(),
            Ordering::Relaxed,
        );
        send.runs.push((
            arena,
            runs.into_iter()
                .map(|(page, count)| (page << PAGE_BITS, count << PAGE_BITS))
                .collect(),
        ));
    }
    if !send.whole.is_empty() || !send.runs.is_empty() {
        COUNTS[2].fetch_add(1, Ordering::Relaxed);
    }
    send
}

/// Pages written and sent up, faults taken, and sends, since the start.
pub(crate) fn counts() -> [u64; 3] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use ravana_sys::section::Section;

    use super::{PAGE, mark, on_card, protected, shown, take, unshown};
    use crate::arena::Arena;

    /// Held by the tests that send, one at a time: what goes up is the
    /// whole process's.
    static SENDING: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A write through a guarded view of memory living on the card faults
    /// into the handler, goes on, and its page goes up at the next send;
    /// a view mapped over part of another one replaces it there, and the
    /// rest of the old view stays guarded and writable through faults.
    #[test]
    fn writes_through_guarded_views_are_taken_and_sent() {
        let _one = SENDING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let bytes = 16 * PAGE;
        let section = Section::new(usize::try_from(bytes).unwrap()).unwrap();
        let view = section
            .map_within(ravana_sys::vm::Placement {
                lowest: 1 << 34,
                highest: (1 << 37) - 1,
                alignment: 0,
                top_down: false,
            })
            .unwrap();
        let arena: &'static Arena = Box::leak(Box::new(
            Arena::new(
                0x6A_0001,
                Section::duplicate(section.raw_handle(), usize::try_from(bytes).unwrap()).unwrap(),
                bytes,
                900,
            )
            .unwrap(),
        ));
        let va = view.as_ptr() as u64;
        shown(va, bytes, arena, 0);
        shown(va + 4 * PAGE, PAGE, arena, 4 * PAGE);
        on_card(arena);
        let send = take();
        assert_eq!(send.whole.len(), 1);
        assert!(protected(va >> 12));
        assert!(protected((va + 9 * PAGE) >> 12));
        let base = view.as_ptr();
        let far = base.wrapping_add(usize::try_from(9 * PAGE + 24).unwrap());
        let near = base.wrapping_add(usize::try_from(4 * PAGE + 8).unwrap());
        unsafe { far.write_volatile(0x5A) };
        unsafe { near.write_volatile(0x3C) };
        assert!(!protected((va + 9 * PAGE) >> 12));
        let send = take();
        let runs: Vec<(u64, u64)> = send
            .runs
            .iter()
            .flat_map(|(_, runs)| runs.iter().copied())
            .collect();
        assert_eq!(runs, [(4 * PAGE, PAGE), (9 * PAGE, PAGE)]);
        assert!(protected((va + 9 * PAGE) >> 12));
        unshown(va, bytes);
        assert!(!protected((va + 9 * PAGE) >> 12));
        let (at, size) = (
            usize::try_from(va).unwrap(),
            usize::try_from(bytes).unwrap(),
        );
        unsafe { ravana_sys::vm::protect(at, size, 0x04) }.unwrap();
    }

    /// Threads writing the same guarded pages at once all go on: a page one
    /// thread's fault opened while another's fault on it was on its way is
    /// writable, and that write is made again rather than taken for a crash.
    #[test]
    fn threads_writing_one_page_at_once_all_go_on() {
        let _one = SENDING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let bytes = 8 * PAGE;
        let size = usize::try_from(bytes).unwrap();
        let section = Section::new(size).unwrap();
        let view = section
            .map_within(ravana_sys::vm::Placement {
                lowest: 1 << 35,
                highest: (1 << 37) - 1,
                alignment: 0,
                top_down: false,
            })
            .unwrap();
        let duplicate = Section::duplicate(section.raw_handle(), size).unwrap();
        let arena: &'static Arena = Box::leak(Box::new(
            Arena::new(0x6A_0002, duplicate, bytes, 904).unwrap(),
        ));
        let va = view.as_ptr() as u64;
        shown(va, bytes, arena, 0);
        on_card(arena);
        let base = view.as_ptr() as usize;
        for round in 0..40_usize {
            let _ = take();
            std::thread::scope(|scope| {
                for thread in 0..8_usize {
                    scope.spawn(move || {
                        for step in 0..32_usize {
                            let at = base + (round % 4) * 4096 + thread * 64 + step;
                            unsafe { (at as *mut u8).write_volatile(1) };
                        }
                    });
                }
            });
        }
        let _ = take();
        unshown(va, bytes);
        unsafe { ravana_sys::vm::protect(base, size, 0x04) }.unwrap();
    }

    /// Pages are marked and unmarked one bit each, and pages past the
    /// directory's reach are never guarded.
    #[test]
    fn pages_are_marked_one_by_one() {
        let page = 0x12_3456;
        assert!(!protected(page));
        mark(page, true);
        assert!(protected(page));
        assert!(!protected(page + 1));
        mark(page, false);
        assert!(!protected(page));
        mark(u64::MAX / PAGE, true);
        assert!(!protected(u64::MAX / PAGE));
    }
}
