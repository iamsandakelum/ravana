//! The events translated programs report, `RAVANA_SHADER_EVENTS=1`, off by
//! default: each lane a program cut off at a loop's limit, which then
//! returns and loses what it would have stored after the loop, and each
//! meeting of a console wave's halves that one host wave gave up waiting
//! for the other. The translations are told to report them
//! (`HostFacts::events`), so turning the switch on translates every program
//! again. Each program adds its events at its place in a raw view that the
//! view heaps keep two below their null slot, over a buffer the processor
//! reads. A line a second tells the lanes cut off and the meetings given up
//! in the second, and the programs with the most, by short hash.

use std::sync::{Mutex, Once, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_programs::emit::binding::{CUT_OFF, EVENT_BYTES, EVENT_KEY, EVENTS, GIVEN_UP};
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

/// The events each program reported since `seen`, the events' dwords at
/// the last look, from `events`, their dwords now: by the program's short
/// hash, the lanes cut off at a loop's limit and the meetings given up,
/// for each place whose counts moved, wrapping past 2^32, most first;
/// `seen` takes the dwords now.
pub fn moved(events: &[u32], seen: &mut Vec<u32>) -> Vec<(u64, [u64; 2])> {
    let dwords = usize::try_from(EVENT_BYTES / 4).unwrap_or(4);
    let [cut_off, given_up, key] =
        [CUT_OFF, GIVEN_UP, EVENT_KEY].map(|byte| usize::try_from(byte / 4).unwrap_or(0));
    let read = |words: &[u32], at: usize| words.get(at).copied().unwrap_or(0);
    let mut programs = Vec::new();
    for (place, entry) in events.chunks_exact(dwords).enumerate() {
        let at = place * dwords;
        let lanes = read(entry, cut_off).wrapping_sub(read(seen, at + cut_off));
        let meetings = read(entry, given_up).wrapping_sub(read(seen, at + given_up));
        if lanes == 0 && meetings == 0 {
            continue;
        }
        let program = u64::from(read(entry, key)) | u64::from(read(entry, key + 1)) << 32;
        programs.push((program, [u64::from(lanes), u64::from(meetings)]));
    }
    programs.sort_unstable_by_key(|&(program, [lanes, meetings])| {
        (std::cmp::Reverse(lanes + meetings), program)
    });
    seen.clear();
    seen.extend_from_slice(events);
    programs
}

/// Says, once a meter second with any, the lanes cut off at a loop's limit
/// and the meetings given up in the second, and the programs with the
/// most, by short hash, lanes then meetings.
fn speak(_frames: u64, _long: bool) {
    let Some(now) = tallies::now(&EVENTS_BUFFER, EVENTS * EVENT_BYTES) else {
        return;
    };
    let programs = moved(
        &now,
        &mut SEEN.lock().unwrap_or_else(PoisonError::into_inner),
    );
    let [lanes, meetings] = programs
        .iter()
        .fold([0, 0], |[lanes, meetings], &(_, [cut, given])| {
            [lanes + cut, meetings + given]
        });
    if lanes + meetings == 0 {
        return;
    }
    let named = programs
        .iter()
        .take(NAMED)
        .map(|&(program, [cut, given])| format!("{program:016x} {cut}/{given}"))
        .collect::<Vec<String>>()
        .join(", ");
    tracing::info!(target: "d3d12", lanes_cut_off = lanes, meetings_given_up = meetings, programs = named, "translated programs' events in the last second: lanes cut off at a loop's limit, which return and lose their later stores, and meetings of a console wave's halves given up; by program, most first, lanes/meetings (RAVANA_SHADER_EVENTS)");
}

#[cfg(test)]
mod tests {
    use super::moved;

    /// Each place whose counts moved since the last look gives its program
    /// and what moved, wrapping past 2^32, most first; a place that did not
    /// move gives nothing, and the look is kept for the next.
    #[test]
    fn tells_what_moved_by_program() {
        let mut now = vec![0; 12];
        now[..4].copy_from_slice(&[3, 0, 0xAB, 0x12]);
        now[4..8].copy_from_slice(&[0, 1, 0xCD, 0]);
        let mut seen = Vec::new();
        assert_eq!(
            moved(&now, &mut seen),
            [(0x12_0000_00AB, [3, 0]), (0xCD, [0, 1])]
        );
        assert_eq!(seen, now);
        now[0] = 4;
        now[9] = 2;
        now[10] = 0xEF;
        assert_eq!(
            moved(&now, &mut seen),
            [(0xEF, [0, 2]), (0x12_0000_00AB, [1, 0])]
        );
        assert_eq!(moved(&now, &mut seen), []);
        now[0] = 1;
        assert_eq!(
            moved(&now, &mut seen),
            [(0x12_0000_00AB, [u64::from(1_u32.wrapping_sub(4)), 0])]
        );
    }
}
