//! The game's interface composite read out: the one draw of a known pair
//! of programs (`crate::upscale::hudless::COMPOSITE_PROGRAMS`) that lays
//! its interface stage onto its interface target. At its first draw, and
//! whenever what it draws with changes, it is told with the target's size,
//! the viewport and scissor set, the eight floats from 64 bytes into each
//! constant buffer bound as a root view, where a projection of a 3840 by
//! 2160 canvas keeps 2/3840 and -2/2160, and the first two floats of each
//! of its three vertices. Whether that projection follows a stage of
//! another shape, and where the draw's vertices lie, decide how such a
//! stage is drawn onto its target. At most one line a second is told, and
//! at most [`MOST_TOLD`] in all; a draw that changes nothing costs its
//! reads, a hash and one atomic step, and after the last line none.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::list::host::HostList;
use crate::list::record::Recorded;
use crate::list::state::{DrawState, Root};

/// The floats read from each constant buffer.
const FLOATS: usize = 8;

/// Where they start in it.
const CONSTANTS_AT: u64 = 64;

/// The draw's vertices.
const VERTICES: u64 = 3;

/// The most lines told.
pub const MOST_TOLD: u32 = 40;

/// The least time between two lines told.
const APART: Duration = Duration::from_secs(1);

/// What the composite drew with, floats kept as their bits.
#[derive(Debug, Clone, PartialEq, Eq, Default, Hash)]
struct Drew {
    /// The target's width and height.
    target: Option<(u64, u32)>,
    /// The first viewport: left, top, width and height.
    viewport: Option<[u32; 4]>,
    /// The first scissor: left, top, right and bottom.
    scissor: Option<[i32; 4]>,
    /// Each root view's floats, by its root parameter.
    constants: Vec<(usize, [u32; FLOATS])>,
    /// The first two floats of each vertex, where the first vertex buffer
    /// holds them.
    vertices: Option<Vec<[u32; 2]>>,
}

/// When the last line was told, and the lines told so far; none before
/// the first.
static TOLD: Mutex<Option<(Instant, u32)>> = Mutex::new(None);

/// The draw told last, folded into a word that is never 0; 0 before the
/// first.
static LAST: AtomicU64 = AtomicU64::new(0);

/// Whether the last line was told.
static DONE: AtomicBool = AtomicBool::new(false);

/// Tells the draw about to be recorded into `pc` with `state` and the
/// list's `recorded` viewports and scissors, when its pipeline is the
/// interface composite, `composite`.
pub(crate) fn tell(pc: &HostList, state: &DrawState, recorded: &Recorded, composite: bool) {
    if !composite || DONE.load(Ordering::Relaxed) {
        return;
    }
    let drew = Drew {
        target: pc.targets.sole_colour().map(|copy| {
            let description = unsafe { copy.texture().GetDesc() };
            (description.Width, description.Height)
        }),
        viewport: recorded.viewports.first().map(|viewport| {
            [
                viewport.TopLeftX.to_bits(),
                viewport.TopLeftY.to_bits(),
                viewport.Width.to_bits(),
                viewport.Height.to_bits(),
            ]
        }),
        scissor: recorded
            .scissors
            .first()
            .map(|scissor| [scissor.left, scissor.top, scissor.right, scissor.bottom]),
        constants: state
            .graphics
            .iter()
            .enumerate()
            .filter_map(|(at, root)| match root {
                Root::View(address) => Some((at, floats(address.checked_add(CONSTANTS_AT)?)?)),
                Root::None | Root::Table(_) | Root::Constants(_) => None,
            })
            .collect(),
        vertices: vertices(state.vertex_buffers[0]),
    };
    let mut hasher = DefaultHasher::new();
    drew.hash(&mut hasher);
    let key = hasher.finish() | 1;
    if LAST.load(Ordering::Relaxed) == key {
        return;
    }
    let now = Instant::now();
    let mut told = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
    let lines = match *told {
        Some((at, _)) if now.duration_since(at) < APART => return,
        Some((_, lines)) => lines + 1,
        None => 1,
    };
    *told = Some((now, lines));
    LAST.store(key, Ordering::Relaxed);
    DONE.store(lines >= MOST_TOLD, Ordering::Relaxed);
    drop(told);
    let shown = |bits: &[u32]| {
        bits.iter()
            .map(|&word| f32::from_bits(word))
            .collect::<Vec<_>>()
    };
    tracing::info!(
        target: "d3d12",
        target_size = ?drew.target,
        viewport = ?drew.viewport.map(|bits| shown(&bits)),
        scissor = ?drew.scissor,
        constants = ?drew.constants.iter().map(|(at, bits)| (at, shown(bits))).collect::<Vec<_>>(),
        vertices = ?drew.vertices.map(|all| all.iter().map(|pair| shown(pair)).collect::<Vec<_>>()),
        "the game's interface composite draws its stage onto its target with this"
    );
}

/// The [`FLOATS`] words at title address `at`; none where they cannot be
/// read.
fn floats(at: u64) -> Option<[u32; FLOATS]> {
    let mut bytes = [0_u8; FLOATS * 4];
    let address = usize::try_from(at).ok()?;
    ravana_sys::safe::read(address, &mut bytes).then(|| {
        std::array::from_fn(|index| {
            let start = index * 4;
            u32::from_le_bytes([
                bytes[start],
                bytes[start + 1],
                bytes[start + 2],
                bytes[start + 3],
            ])
        })
    })
}

/// The first two words of each of the draw's three vertices in the vertex
/// buffer `view` (address low and high, size, stride); none where it holds
/// no three vertices of two words or they cannot be read.
fn vertices(view: [u32; 4]) -> Option<Vec<[u32; 2]>> {
    let address = u64::from(view[1]) << 32 | u64::from(view[0]);
    let (size, stride) = (u64::from(view[2]), u64::from(view[3]));
    if address == 0 || stride < 8 || size < stride * VERTICES {
        return None;
    }
    (0..VERTICES)
        .map(|vertex| {
            let mut bytes = [0_u8; 8];
            let at = usize::try_from(address + vertex * stride).ok()?;
            ravana_sys::safe::read(at, &mut bytes).then(|| {
                [
                    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
                    u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
                ]
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{floats, vertices};

    /// The view words of a vertex buffer at `address` of `size` bytes with
    /// `stride`.
    fn view(address: usize, size: u32, stride: u32) -> [u32; 4] {
        let address = address as u64;
        [
            u32::try_from(address & 0xFFFF_FFFF).unwrap(),
            u32::try_from(address >> 32).unwrap(),
            size,
            stride,
        ]
    }

    /// The composite's three vertices read as their first two floats each
    /// from a buffer of 16-byte vertices; a buffer too small, a stride
    /// under two floats or no address read none; a constant buffer's eight
    /// floats read where they can be.
    #[test]
    fn reads_the_draws_vertices_and_constants() {
        ravana_sys::safe::install();
        let corners = [[0.0_f32, 0.0], [5160.0, 0.0], [0.0, 4320.0]];
        let mut buffer = [0_u8; 48];
        for (vertex, corner) in corners.iter().enumerate() {
            for (at, value) in corner.iter().enumerate() {
                let start = vertex * 16 + at * 4;
                buffer[start..start + 4].copy_from_slice(&value.to_bits().to_le_bytes());
            }
        }
        let at = buffer.as_ptr().addr();
        let read = vertices(view(at, 48, 16)).unwrap();
        assert_eq!(
            read,
            corners.map(|corner| corner.map(f32::to_bits)).to_vec()
        );
        assert_eq!(vertices(view(at, 32, 16)), None);
        assert_eq!(vertices(view(at, 48, 4)), None);
        assert_eq!(vertices(view(0, 48, 16)), None);
        let constants: Vec<u8> = (0..8_u32)
            .flat_map(|index| {
                (2.0_f32 / (3840.0 + 100.0 * f32::from(u16::try_from(index).unwrap())))
                    .to_bits()
                    .to_le_bytes()
            })
            .collect();
        let found = floats(constants.as_ptr().addr() as u64).unwrap();
        assert_eq!(
            f32::from_bits(found[0]).to_bits(),
            (2.0_f32 / 3840.0).to_bits()
        );
        assert_eq!(floats(0x10), None);
    }
}
