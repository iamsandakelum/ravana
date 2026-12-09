//! Mesh records made whole, unless `RAVANA_MESH_RECORDS=0`. A console mesh
//! record names only its X, its Y and Z often 0, which the card would run
//! as no groups, so the clamp writes every mesh record as X by one by one
//! before it runs. With the switch, the translation of the tessellation
//! pass stores its records as X by one by one itself, and the records it
//! stores run as made: each time a call binds that pass, the title memory
//! its table's record view covers is noted, and an execution of one mesh
//! record with no count lying there runs from the record where it lies.
//! Every other writer stores X by one by one itself, so its records run as
//! made too where `RAVANA_CLAMP_MADE` runs mesh dispatches so, its default;
//! with `RAVANA_CLAMP_MADE=1` they are clamped as before. With
//! `RAVANA_MESH_RECORDS_CENSUS=1`, each view a call binds through a table
//! that covers such records, by any program but the pass, is counted, the
//! first few and each count that doubles told by the program's short hash,
//! so a run shows whether anything reads what the records' Y, Z and fourth
//! word now hold.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::plan::SlotPlan;
use crate::descriptor::pc::BufferView;
use crate::descriptor::view::{TitleView, placed_address};
use crate::descriptor::write::view_at;
use crate::resource::objects::buffer_memory_at;

/// Whether the tessellation pass's mesh records are made whole and run as
/// made: `RAVANA_MESH_RECORDS`, on unless 0.
static RECORDS: Flag = Flag::new("RAVANA_MESH_RECORDS", Rule::OnUnlessZero);

/// Whether the views other programs bind over the records are counted:
/// `RAVANA_MESH_RECORDS_CENSUS`, only at 1, as it decodes every entry of
/// every table a call binds.
static CENSUS: Flag = Flag::new("RAVANA_MESH_RECORDS_CENSUS", Rule::OnlyIfOne);

/// The tessellation pass's short hash.
const WRITER: &str = "792af18f4ca4c474";

/// The dword of the pass's table at which its record view lies.
const RECORD_DWORD: u32 = 16;

/// The bytes of a mesh record an execution reads: X, Y and Z.
const RECORD_BYTES: u64 = 12;

/// The most spans of records kept.
const MOST_SPANS: usize = 64;

/// The views told before only each doubling of the count is.
const TOLD_FIRST: u64 = 8;

/// A view's or a buffer's dimension: a buffer.
const BUFFER: u32 = 1;

/// The first bytes of the spans of title memory the pass's record views
/// cover, the first [`NOTED`] of them noted.
static FIRSTS: [AtomicU64; MOST_SPANS] = [const { AtomicU64::new(0) }; MOST_SPANS];

/// The bytes of those spans, by place.
static LENGTHS: [AtomicU64; MOST_SPANS] = [const { AtomicU64::new(0) }; MOST_SPANS];

/// How many spans are noted; each is written before this counts it.
static NOTED: AtomicUsize = AtomicUsize::new(0);

/// Held while a span is noted, so two calls never take one place.
static NOTING: Mutex<()> = Mutex::new(());

/// The views bound through tables, by programs other than the pass, found
/// covering its records.
static READERS: AtomicU64 = AtomicU64::new(0);

/// Whether the switch is on.
pub fn on() -> bool {
    RECORDS.on()
}

/// Notes what a call binding `program` reads through the table at title
/// handle `table`, its entries as `slot` plans them: where it is the pass
/// and the table holds its record view, the span that view covers; and,
/// for any other program once a span is noted and with the census on, each
/// entry's view covering one, counted and told. Nothing with the switch
/// off.
pub fn tabled(program: &str, table: u64, slot: &SlotPlan) {
    if !on() {
        return;
    }
    let at = |dword: u32| usize::try_from(table.checked_add(u64::from(dword) * 4)?).ok();
    if program == WRITER {
        if slot
            .entries
            .iter()
            .any(|entry| entry.offset == RECORD_DWORD)
            && let Some(handle) = at(RECORD_DWORD)
            && let Some(span) = unsafe { span_at(handle) }
        {
            note(span);
        }
        return;
    }
    if !CENSUS.on() || NOTED.load(Ordering::Acquire) == 0 {
        return;
    }
    for entry in &slot.entries {
        let Some(handle) = at(entry.offset) else {
            continue;
        };
        if let Some(span) = unsafe { span_at(handle) }
            && any_span(|noted| overlaps(noted, span))
        {
            told(program, handle, span);
        }
    }
}

/// Whether the mesh record at title `arguments` is one the pass stored
/// whole, with the switch on: it lies in a span noted.
pub fn whole(arguments: u64) -> bool {
    on() && any_span(|noted| lies_in(noted, arguments))
}

/// Whether `test` holds for a span noted.
fn any_span(test: impl Fn((u64, u64)) -> bool) -> bool {
    let noted = NOTED.load(Ordering::Acquire).min(MOST_SPANS);
    (0..noted).any(|place| {
        test((
            FIRSTS[place].load(Ordering::Relaxed),
            LENGTHS[place].load(Ordering::Relaxed),
        ))
    })
}

/// Notes `span` among the record spans, unless it is there or they are
/// full.
fn note(span: (u64, u64)) {
    let _held = NOTING.lock().unwrap_or_else(PoisonError::into_inner);
    let noted = NOTED.load(Ordering::Acquire);
    if noted >= MOST_SPANS || any_span(|known| known == span) {
        return;
    }
    FIRSTS[noted].store(span.0, Ordering::Relaxed);
    LENGTHS[noted].store(span.1, Ordering::Relaxed);
    NOTED.store(noted + 1, Ordering::Release);
}

/// Whether a record at `arguments` lies wholly in the span of first byte
/// `first` and `bytes` bytes.
fn lies_in((first, bytes): (u64, u64), arguments: u64) -> bool {
    arguments
        .checked_add(RECORD_BYTES)
        .is_some_and(|end| first <= arguments && end <= first.saturating_add(bytes))
}

/// Whether the spans `noted` and `span` share a byte.
fn overlaps((start, length): (u64, u64), (first, bytes): (u64, u64)) -> bool {
    first < start.saturating_add(length) && start < first.saturating_add(bytes)
}

/// Counts a view at title handle `handle`, covering `span`, that `program`
/// binds over the pass's records, telling the first few and each count
/// that doubles.
fn told(program: &str, handle: usize, (first, bytes): (u64, u64)) {
    let count = READERS.fetch_add(1, Ordering::Relaxed) + 1;
    if count <= TOLD_FIRST || count.is_power_of_two() {
        tracing::info!(target: "d3d12", program, handle = format_args!("{handle:#x}"), first = format_args!("{first:#x}"), bytes, count, "a view a call binds covers mesh records the tessellation pass made whole");
    }
}

/// The title memory the view recorded at title handle `handle` covers, its
/// first byte and its bytes: a constant view's, a buffer view's elements,
/// a placed buffer's whole; none for another view or no record.
///
/// # Safety
///
/// `handle` is 0 or a descriptor slot.
unsafe fn span_at(handle: usize) -> Option<(u64, u64)> {
    match unsafe { view_at(handle) }? {
        TitleView::Constant { address, size } => Some((address, u64::from(size))),
        TitleView::Placed { resource, view, .. } if resource[0] == BUFFER => {
            Some((placed_address(&view), u64::from(resource[4])))
        }
        TitleView::Resource {
            resource,
            description: Some(words),
        } => unsafe { buffer_span(resource, &words, false) },
        TitleView::Unordered {
            resource,
            description: Some(words),
            ..
        } => unsafe { buffer_span(resource, &words, true) },
        _ => None,
    }
}

/// The title memory the buffer view of description `words` over the
/// buffer object at `resource` covers, an unordered one where `unordered`:
/// its elements from its first; none for a view of something else.
///
/// # Safety
///
/// `resource` is 0 or a resource object's address.
unsafe fn buffer_span(resource: usize, words: &[u32; 10], unordered: bool) -> Option<(u64, u64)> {
    if words[1] != BUFFER {
        return None;
    }
    let (address, _) = unsafe { buffer_memory_at(resource) }?;
    let view = BufferView::of(words, unordered);
    let element = view.element();
    Some((
        address.checked_add(view.first.checked_mul(element)?)?,
        u64::from(view.count).checked_mul(element)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::{RECORD_BYTES, lies_in, overlaps};

    /// A record lies in a span only where all its 12 bytes do; an address
    /// at the top of memory lies nowhere.
    #[test]
    fn records_lie_wholly_in_a_span() {
        let span = (0x1000, 0x40);
        assert!(lies_in(span, 0x1000));
        assert!(lies_in(span, 0x1000 + 0x40 - RECORD_BYTES));
        assert!(!lies_in(span, 0x1000 + 0x40 - RECORD_BYTES + 4));
        assert!(!lies_in(span, 0x0FFC));
        assert!(lies_in((0x8000, 12), 0x8000));
        assert!(!lies_in((0x8000, 8), 0x8000));
        assert!(!lies_in((u64::MAX - 8, 8), u64::MAX - 4));
    }

    /// A view covers records where it shares a byte with a span, and not
    /// where it only touches one at either end.
    #[test]
    fn views_cover_records_sharing_a_byte() {
        let span = (0x1000, 0x40);
        assert!(overlaps(span, (0x0FF0, 0x11)));
        assert!(overlaps(span, (0x103C, 0x100)));
        assert!(overlaps(span, (0x0F00, 0x1000)));
        assert!(!overlaps(span, (0x0FF0, 0x10)));
        assert!(!overlaps(span, (0x1040, 0x10)));
    }
}
