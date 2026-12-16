//! The events translated programs report, `RAVANA_SHADER_EVENTS=1`, off by
//! default: each lane a program cut off at a loop's limit, which then
//! returns and loses what it would have stored after the loop, each meeting
//! of a console wave's halves that one host wave gave up waiting for the
//! other, each walk that reached its cap, a stepped walk that showed its
//! body as many candidates as it may and took the nearest triangle whatever
//! it was (`RAVANA_RT_STEPS`) or a walk of candidates that ended its query
//! at 65,535 of them (`RAVANA_RT_CANDIDATES`), and each lane whose float
//! store or colour export held a NaN or an infinity, a finite value of 1024
//! or more, or one of 65024 or more, the top of 16-bit floats. The
//! translations are told to report them (`HostFacts::events`), so turning
//! the switch on translates every program again. Each program adds its
//! events at its place in a raw view that the view heaps keep two below
//! their null slot, over a buffer the processor reads. A line a second
//! tells the lanes cut off, the meetings given up and the walks capped in
//! the second, and another the lanes whose stored floats were not finite,
//! bright or at the top, each with the programs that had the most, by short
//! hash.

use std::sync::{Mutex, Once, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_programs::emit::binding::{
    AT_TOP, BRIGHT, CUT_OFF, EVENT_BYTES, EVENT_KEY, EVENTS, GIVEN_UP, NOT_FINITE, STEPS_CAPPED,
};
use windows::Win32::Graphics::Direct3D12::D3D12_CPU_DESCRIPTOR_HANDLE;

use super::tallies;
use crate::host::Host;
use crate::memory::factory::Buffer;

/// Whether translated programs report their events:
/// `RAVANA_SHADER_EVENTS`, only with 1, a diagnostic with no cost while
/// off.
static SHADER_EVENTS: Flag = Flag::new("RAVANA_SHADER_EVENTS", Rule::OnlyIfOne);

/// The buffer the programs' events land in, made at the first view heap
/// that shows it; none where it could not be had.
static EVENTS_BUFFER: OnceLock<Option<Buffer>> = OnceLock::new();

/// The events' dwords at the last line, which the events since are counted
/// from.
static SEEN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Registers the line, once.
static SPEAKING: Once = Once::new();

/// The programs the line names at most.
const NAMED: usize = 8;

/// Whether translated programs report their events, as
/// `RAVANA_SHADER_EVENTS` says.
pub fn on() -> bool {
    SHADER_EVENTS.on()
}

/// Makes at the PC view heap slot at processor handle `at` the raw view of
/// the buffer the programs' events land in, made zeroed on `host` the
/// first time; nothing where the buffer cannot be had. The line starts
/// with the first.
pub fn events_view(host: &Host, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    if tallies::view(host, at, &EVENTS_BUFFER, EVENTS * EVENT_BYTES) {
        SPEAKING.call_once(|| crate::output::meter::add_speaker(speak));
    }
}

/// The kinds of events a program counts, in the order [`moved`] gives
/// them: lanes cut off, meetings given up, walks capped, and
/// lanes whose stored floats were not finite, bright or at the top.
const KINDS: [u32; 6] = [CUT_OFF, GIVEN_UP, STEPS_CAPPED, NOT_FINITE, BRIGHT, AT_TOP];

/// The events each program reported since `seen`, the events' dwords at
/// the last look, from `events`, their dwords now: by the program's short
/// hash, the counts of each kind of event in their order, the lanes cut
/// off, the meetings given up, the walks capped, and the lanes whose stored
/// floats were not finite, bright or at the top, for each place whose counts
/// moved, wrapping past 2^32, most first; `seen` takes the dwords now.
pub fn moved(events: &[u32], seen: &mut Vec<u32>) -> Vec<(u64, [u64; 6])> {
    let dwords = usize::try_from(EVENT_BYTES / 4).unwrap_or(8);
    let kinds = KINDS.map(|byte| usize::try_from(byte / 4).unwrap_or(0));
    let key = usize::try_from(EVENT_KEY / 4).unwrap_or(0);
    let read = |words: &[u32], at: usize| words.get(at).copied().unwrap_or(0);
    let mut programs = Vec::new();
    for (place, entry) in events.chunks_exact(dwords).enumerate() {
        let at = place * dwords;
        let counts =
            kinds.map(|count| u64::from(read(entry, count).wrapping_sub(read(seen, at + count))));
        if counts == [0; 6] {
            continue;
        }
        let program = u64::from(read(entry, key)) | u64::from(read(entry, key + 1)) << 32;
        programs.push((program, counts));
    }
    programs.sort_unstable_by_key(|&(program, counts)| {
        (std::cmp::Reverse(counts.iter().sum::<u64>()), program)
    });
    seen.clear();
    seen.extend_from_slice(events);
    programs
}

/// The sums of the counts `kinds` picks from `programs`, as [`moved`]
/// gives them, and the programs with the most of them, most first, at
/// most [`NAMED`], each by short hash with its counts a slash between.
fn summed(programs: &[(u64, [u64; 6])], kinds: [usize; 3]) -> ([u64; 3], String) {
    let picked = |counts: &[u64; 6]| kinds.map(|kind| counts[kind]);
    let sums = programs.iter().fold([0; 3], |sums, (_, counts)| {
        let counts = picked(counts);
        std::array::from_fn(|at| sums[at] + counts[at])
    });
    let mut most: Vec<(u64, [u64; 3])> = programs
        .iter()
        .map(|(program, counts)| (*program, picked(counts)))
        .filter(|(_, counts)| counts.iter().any(|&count| count > 0))
        .collect();
    most.sort_by_key(|&(program, counts)| (std::cmp::Reverse(counts.iter().sum::<u64>()), program));
    let named = most
        .iter()
        .take(NAMED)
        .map(|&(program, [first, second, third])| {
            format!("{program:016x} {first}/{second}/{third}")
        })
        .collect::<Vec<String>>()
        .join(", ");
    (sums, named)
}

/// Says, once a meter second with any, the lanes cut off at a loop's
/// limit, the meetings given up and the walks capped in the
/// second, and the programs with the most, by short hash, lanes, meetings
/// then walks; and the lanes whose float stores or colour exports held a
/// NaN or an infinity, a value of 1024 or more and one of 65024 or more,
/// and the programs with the most, by short hash, in that order.
fn speak(_frames: u64, _long: bool) {
    let Some(now) = tallies::now(&EVENTS_BUFFER, EVENTS * EVENT_BYTES) else {
        return;
    };
    let programs = moved(
        &now,
        &mut SEEN.lock().unwrap_or_else(PoisonError::into_inner),
    );
    let ([lanes, meetings, capped], named) = summed(&programs, [0, 1, 2]);
    if lanes + meetings + capped > 0 {
        tracing::info!(target: "d3d12", lanes_cut_off = lanes, meetings_given_up = meetings, walks_capped = capped, programs = named, "translated programs' events in the last second: lanes cut off at a loop's limit, which return and lose their later stores, meetings of a console wave's halves given up, and walks that reached their cap: stepped walks that showed their bodies as many candidates as they may and took the nearest triangle whatever it was (RAVANA_RT_STEPS), and walks of candidates that ended their queries at 65,535 of them (RAVANA_RT_CANDIDATES); by program, most first, lanes/meetings/walks (RAVANA_SHADER_EVENTS)");
    }
    let ([not_finite, bright, top], named) = summed(&programs, [3, 4, 5]);
    if not_finite + bright + top > 0 {
        tracing::info!(target: "d3d12", not_finite, bright, top, programs = named, "translated programs' float stores and colour exports in the last second: lanes holding a NaN or an infinity, which RAVANA_NAN_SCRUB stores as 0, a finite value of 1024 or more, and one of 65024 or more, the top of 16-bit floats; by program, most first, not finite/bright/top (RAVANA_SHADER_EVENTS)");
    }
}

#[cfg(test)]
mod tests {
    use super::{moved, summed};

    /// Each place whose counts moved since the last look gives its program
    /// and what moved, wrapping past 2^32, most first, the stored floats'
    /// counts after the walks capped; a place that did not move gives
    /// nothing, and the look is kept for the next.
    #[test]
    fn tells_what_moved_by_program() {
        let mut now = vec![0; 24];
        now[..5].copy_from_slice(&[3, 0, 0xAB, 0x12, 0]);
        now[8..13].copy_from_slice(&[0, 1, 0xCD, 0, 0]);
        let mut seen = Vec::new();
        assert_eq!(
            moved(&now, &mut seen),
            [
                (0x12_0000_00AB, [3, 0, 0, 0, 0, 0]),
                (0xCD, [0, 1, 0, 0, 0, 0])
            ]
        );
        assert_eq!(seen, now);
        now[0] = 4;
        now[17] = 2;
        now[18] = 0xEF;
        now[20] = 5;
        now[21] = 7;
        now[23] = 1;
        assert_eq!(
            moved(&now, &mut seen),
            [
                (0xEF, [0, 2, 5, 7, 0, 1]),
                (0x12_0000_00AB, [1, 0, 0, 0, 0, 0])
            ]
        );
        assert_eq!(moved(&now, &mut seen), []);
        now[0] = 1;
        assert_eq!(
            moved(&now, &mut seen),
            [(
                0x12_0000_00AB,
                [u64::from(1_u32.wrapping_sub(4)), 0, 0, 0, 0, 0]
            )]
        );
    }

    /// Each line sums its own three kinds and names only the programs that
    /// had any of them, most first, with their three counts.
    #[test]
    fn each_line_sums_and_names_its_own_kinds() {
        let programs = [
            (0xA, [2, 0, 0, 0, 0, 0]),
            (0xB, [0, 0, 0, 1, 9, 3]),
            (0xC, [0, 0, 1, 0, 2, 0]),
        ];
        let (walks, named) = summed(&programs, [0, 1, 2]);
        assert_eq!(walks, [2, 0, 1]);
        assert_eq!(named, "000000000000000a 2/0/0, 000000000000000c 0/0/1");
        let (floats, named) = summed(&programs, [3, 4, 5]);
        assert_eq!(floats, [1, 11, 3]);
        assert_eq!(named, "000000000000000b 1/9/3, 000000000000000c 0/2/0");
    }
}
