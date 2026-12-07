//! Title slots past those a PC view heap shows. Where the title's view
//! heap is larger than the card's, the title slots past the mirrored ones
//! have no slot of their own, and every read of them goes to the null
//! slot: a table reaching them is made afresh, one starting past them that
//! cannot be is read as the null slot, the entries past them of one read
//! where it lies and the views a program picks there by index read the
//! null slot in the translated program. The tables of each kind are
//! counted, by program, and said once a second when there were any, so a
//! play shows whether the game's draws go there and which programs do;
//! and beside them the tables read from the mirrored slots that a heap
//! keeping the scratch the spec keeps on a capped card would not show,
//! the evidence either sizing needs. With `RAVANA_PAST_READS=1` the
//! translated programs also report, by wave, the views they pick from
//! the heap or a table at or past those slots, in a buffer the heaps show
//! below their null slot, and the line gives those reads by program too.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Once, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use ravana_programs::emit::binding::{REPORT_BYTES, REPORTS, SPEC_SCRATCH, title_slots};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAG_RAW, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_UAV_DIMENSION_BUFFER, D3D12_UNORDERED_ACCESS_VIEW_DESC,
    D3D12_UNORDERED_ACCESS_VIEW_DESC_0,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;

use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// What a table reaching title slots past the mirrored ones was made as,
/// or that it reaches those a smaller mirror would not show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Past {
    /// Made afresh in scratch slots, its views made from the title's.
    Afresh,
    /// Read as the null slot, starting past the mirrored slots.
    Null,
    /// Read where it lies across them, its entries past them as the null
    /// slot.
    InPlace,
    /// Read from the mirrored slots, reaching past those a heap keeping
    /// the spec's scratch slots would show.
    Between,
}

/// The kinds of [`Past`].
const KINDS: usize = 4;

/// The counts the line gives a program: its tables of each kind of
/// [`Past`], then the lanes its waves reported reading views at or past
/// the first slot reported and those of them past the title slots kept.
const COUNTS: usize = KINDS + 2;

/// The programs the line names at most.
const NAMED: usize = 8;

/// The notes a thread holds by program before it adds them to the shared
/// counts.
const BATCH: u32 = if cfg!(test) { 1 } else { 64 };

/// How long a thread holds notes by program at most, as long as it notes.
const HOLD: Duration = Duration::from_millis(250);

/// Whether translated programs report the views they pick past the title
/// slots a capped card's heaps keep: `RAVANA_PAST_READS`, only with 1, a
/// diagnostic with no cost while off.
static PAST_READS: Flag = Flag::new("RAVANA_PAST_READS", Rule::OnlyIfOne);

/// The tables of each kind since the last line.
static TOTALS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// The tables of each kind since the last line, by program, as the
/// threads have handed them on.
static BY_PROGRAM: Mutex<Option<HashMap<u64, [u64; KINDS]>>> = Mutex::new(None);

/// The buffer the programs' reports land in, made at the first heap that
/// shows it; none where it could not be had.
static REPORTS_BUFFER: OnceLock<Option<Buffer>> = OnceLock::new();

/// The reports' dwords at the last line, which the reads since are
/// counted from.
static SEEN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Registers the line, once.
static SPEAKING: Once = Once::new();

/// A thread's notes by program not handed on yet, how many and since when.
#[derive(Debug, Default)]
struct Held {
    /// The tables of each kind by program.
    counts: HashMap<u64, [u64; KINDS]>,
    /// The notes held.
    notes: u32,
    /// When the first of them was taken.
    since: Option<Instant>,
}

thread_local! {
    /// This thread's notes by program.
    static HELD: RefCell<Held> = RefCell::new(Held::default());
}

/// Whether translated programs report the views they pick past the title
/// slots kept, as `RAVANA_PAST_READS` says.
pub fn reads_reported() -> bool {
    PAST_READS.on()
}

/// Where the tables of [`Past::Between`] begin on a card whose view heaps
/// have their null slot at `null` and mirror `mirrored` title slots: the
/// slots a heap keeping the spec's scratch slots would show; none on a card
/// that does not cap its heaps, or where that is not below the mirrored
/// slots.
pub fn between_from(null: u32, mirrored: u32) -> Option<u32> {
    let from = title_slots(null, Some(SPEC_SCRATCH));
    (from > 0 && from < mirrored).then_some(from)
}

/// The program named by the short hash `short`, as a number; 0 for none.
fn program_key(short: &str) -> u64 {
    u64::from_str_radix(short, 16).unwrap_or(0)
}

/// Notes a table of the program of short hash `program` that reached
/// title slots past the mirrored ones, or past those a smaller mirror
/// would show, as `kind` says.
pub fn note(program: &str, kind: Past) {
    SPEAKING.call_once(|| crate::output::meter::add_speaker(speak));
    TOTALS[kind as usize].fetch_add(1, Ordering::Relaxed);
    let key = program_key(program);
    HELD.with_borrow_mut(|held| {
        held.counts.entry(key).or_default()[kind as usize] += 1;
        held.notes += 1;
        let since = *held.since.get_or_insert_with(Instant::now);
        if held.notes >= BATCH || since.elapsed() >= HOLD {
            hand_on(held);
        }
    });
}

/// Adds what `held` holds to the shared counts by program, holding none.
fn hand_on(held: &mut Held) {
    let mut shared = BY_PROGRAM.lock().unwrap_or_else(PoisonError::into_inner);
    let counts = shared.get_or_insert_with(HashMap::new);
    for (key, kinds) in held.counts.drain() {
        let total = counts.entry(key).or_default();
        for (into, count) in total.iter_mut().zip(kinds) {
            *into += count;
        }
    }
    held.notes = 0;
    held.since = None;
}

/// Makes at the PC view heap slot at processor handle `at` the raw view
/// of the buffer the programs' reports land in, made zeroed on `host` the
/// first time; nothing where the buffer cannot be had. The line starts
/// with the first.
pub fn report_view(host: &Host, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    let made = REPORTS_BUFFER.get_or_init(|| {
        let buffer = factory::make(host, Kind::Shared, u64::from(REPORTS * REPORT_BYTES))?;
        if buffer.cpu != 0 {
            let bytes = usize::try_from(buffer.size).unwrap_or(0);
            unsafe {
                std::ptr::write_bytes(
                    std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu),
                    0,
                    bytes,
                );
            }
        }
        Some(buffer)
    });
    let Some(buffer) = made else {
        return;
    };
    let description = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: 0,
                NumElements: REPORTS * REPORT_BYTES / 4,
                StructureByteStride: 0,
                CounterOffsetInBytes: 0,
                Flags: D3D12_BUFFER_UAV_FLAG_RAW,
            },
        },
    };
    unsafe {
        host.device().CreateUnorderedAccessView(
            &buffer.resource,
            None,
            Some(&raw const description),
            at,
        );
    }
    SPEAKING.call_once(|| crate::output::meter::add_speaker(speak));
}

/// The reads each program reported since `seen`, the reports' dwords at
/// the last look, from `reports`, their dwords now: by the program's short
/// hash, the lanes that read views at or past the first slot reported and
/// those of them past the title slots kept, for each place whose count
/// moved; `seen` takes the dwords now.
pub fn reported(reports: &[u32], seen: &mut Vec<u32>) -> Vec<(u64, [u64; 2])> {
    let dwords = usize::try_from(REPORT_BYTES / 4).unwrap_or(4);
    let read = |words: &[u32], at: usize| words.get(at).copied().unwrap_or(0);
    let mut moved = Vec::new();
    for (place, report) in reports.chunks_exact(dwords).enumerate() {
        let at = place * dwords;
        let lanes = report[0].wrapping_sub(read(seen, at));
        let past = report[1].wrapping_sub(read(seen, at + 1));
        if lanes == 0 && past == 0 {
            continue;
        }
        let key = u64::from(report[2]) | u64::from(report[3]) << 32;
        moved.push((key, [u64::from(lanes), u64::from(past)]));
    }
    seen.clear();
    seen.extend_from_slice(reports);
    moved
}

/// The reports' dwords now; none without the buffer.
fn reports_now() -> Option<Vec<u32>> {
    let buffer = REPORTS_BUFFER
        .get()?
        .as_ref()
        .filter(|buffer| buffer.cpu != 0)?;
    let dwords = usize::try_from(REPORTS * REPORT_BYTES / 4).ok()?;
    Some(
        (0..dwords)
            .map(|dword| {
                let at = std::ptr::with_exposed_provenance::<u32>(buffer.cpu + dword * 4);
                unsafe { at.read_volatile() }
            })
            .collect(),
    )
}

/// The tables of each kind since the last taking, and the programs that
/// made the most of them, most first, eight at most; the counts begin
/// again.
pub fn take() -> ([u64; KINDS], Vec<(u64, [u64; KINDS])>) {
    let totals = TOTALS
        .each_ref()
        .map(|total| total.swap(0, Ordering::Relaxed));
    let mut programs: Vec<(u64, [u64; KINDS])> = BY_PROGRAM
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .map_or_else(Vec::new, |counts| counts.into_iter().collect());
    programs
        .sort_unstable_by_key(|&(key, kinds)| (std::cmp::Reverse(kinds.iter().sum::<u64>()), key));
    programs.truncate(NAMED);
    (totals, programs)
}

/// `tables`, the tables of each kind by program, and `reads`, the reads
/// programs reported, as one count of each by program, most first, eight
/// at most.
fn joined(tables: &[(u64, [u64; KINDS])], reads: &[(u64, [u64; 2])]) -> Vec<(u64, [u64; COUNTS])> {
    let mut counts: HashMap<u64, [u64; COUNTS]> = HashMap::new();
    for &(key, kinds) in tables {
        counts.entry(key).or_default()[..KINDS].copy_from_slice(&kinds);
    }
    for &(key, [lanes, past]) in reads {
        let count = counts.entry(key).or_default();
        count[KINDS] += lanes;
        count[KINDS + 1] += past;
    }
    let mut programs: Vec<(u64, [u64; COUNTS])> = counts.into_iter().collect();
    programs
        .sort_unstable_by_key(|&(key, kinds)| (std::cmp::Reverse(kinds.iter().sum::<u64>()), key));
    programs.truncate(NAMED);
    programs
}

/// The programs `programs` as the line names them: each short hash with
/// its tables of each kind in [`Past`]'s order, then its reads.
fn named(programs: &[(u64, [u64; COUNTS])]) -> String {
    programs
        .iter()
        .map(|&(key, [afresh, null, in_place, between, reads, past])| {
            format!("{key:016x} {afresh}/{null}/{in_place}/{between} {reads}/{past}")
        })
        .collect::<Vec<String>>()
        .join(", ")
}

/// Says, once a meter second with any, the tables of each kind, the reads
/// the programs reported, and the programs that made the most of them.
fn speak(_frames: u64, _long: bool) {
    let ([afresh, null, in_place, between], tables) = take();
    let reads = reports_now().map_or_else(Vec::new, |now| {
        reported(
            &now,
            &mut SEEN.lock().unwrap_or_else(PoisonError::into_inner),
        )
    });
    let [lanes, past] = reads
        .iter()
        .fold([0, 0], |[lanes, past], &(_, [more, beyond])| {
            [lanes + more, past + beyond]
        });
    if afresh + null + in_place + between + lanes == 0 {
        return;
    }
    let programs = named(&joined(&tables, &reads));
    tracing::info!(target: "d3d12", afresh, null, in_place, between, reads = lanes, reads_past = past, programs, "tables and reads at title slots past those the view heap shows, in the last second: tables made afresh, read as the null slot, and read where they lie with their entries past them read as the null slot, and those read from the mirrored slots past the 606,783 a heap keeping 393,216 scratch slots would show; then, with RAVANA_PAST_READS=1, the lanes that picked views at or past 606,783 and those of them past the title slots kept, read as the null slot; by program, most first, afresh/null/in place/between reads/past");
}

#[cfg(test)]
mod tests {
    use super::{Past, between_from, joined, named, note, reported, take};

    /// Tables are counted by kind and by program, each program named by
    /// its short hash with its counts, most first; a taking begins the
    /// counts again.
    #[test]
    fn counts_tables_by_kind_and_program() {
        note("00000000000000a1", Past::Afresh);
        note("00000000000000a1", Past::Afresh);
        note("00000000000000a1", Past::Null);
        note("00000000000000b2", Past::InPlace);
        note("00000000000000b2", Past::Between);
        let (totals, programs) = take();
        assert!(
            totals
                .iter()
                .zip([2, 1, 1, 1])
                .all(|(&total, least)| total >= least)
        );
        let mine: Vec<(u64, [u64; 4])> = programs
            .iter()
            .filter(|&&(key, _)| key == 0xA1 || key == 0xB2)
            .copied()
            .collect();
        assert_eq!(mine, [(0xA1, [2, 1, 0, 0]), (0xB2, [0, 0, 1, 1])]);
        assert_eq!(
            named(&joined(&mine, &[(0xB2, [7, 3])])),
            "00000000000000b2 0/0/1/1 7/3, 00000000000000a1 2/1/0/0 0/0"
        );
        let (_, again) = take();
        assert!(again.iter().all(|&(key, _)| key != 0xA1 && key != 0xB2));
    }

    /// The tables between the two sizings begin at the 606,783 slots a
    /// capped card's heap keeping the spec's scratch would show, below the
    /// 737,855 it mirrors; there are none where the mirror is no larger,
    /// nor on an uncapped card.
    #[test]
    fn between_the_two_sizings() {
        assert_eq!(between_from(999_999, 737_855), Some(606_783));
        assert_eq!(between_from(999_999, 606_783), None);
        assert_eq!(between_from(2_097_151, 1_835_007), None);
    }

    /// The reads a program reported since the last look are the moves of
    /// its place's two counts, wrapping past 2^32, with its short hash from
    /// the place's last two dwords; a place that did not move is left out,
    /// and the dwords now are kept for the next look.
    #[test]
    fn reads_are_counted_from_the_last_look() {
        let key: u64 = 0x0123_4567_89AB_CDEF;
        let low = u32::try_from(key & 0xFFFF_FFFF).unwrap();
        let high = u32::try_from(key >> 32).unwrap();
        let mut seen = Vec::new();
        let first = [32, 8, low, high, 0, 0, 0, 0];
        assert_eq!(reported(&first, &mut seen), [(key, [32, 8])]);
        assert_eq!(seen, first);
        let second = [32, 8, low, high, 5, 0, 7, 0];
        assert_eq!(reported(&second, &mut seen), [(7, [5, 0])]);
        let wrapped = [3, 8, low, high, 5, 0, 7, 0];
        assert_eq!(
            reported(&wrapped, &mut seen),
            [(key, [u64::from(3_u32.wrapping_sub(32)), 0])]
        );
    }
}
