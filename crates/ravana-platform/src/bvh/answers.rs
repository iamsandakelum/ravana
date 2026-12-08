//! The sizes the null builder tells the game, spec 15 3.3.2: the host's
//! answer for a structure's shape where the host device answers DXR, else
//! a formula larger than the console's format needs, remembered by shape
//! so that a structure's prebuild and its builds agree. The scratch told
//! for a build and for an update is the host's own where it answers, so
//! the game's own batching of builds by the scratch it holds paces them as
//! against a builder that needs it; Ravana builds with scratch of its own
//! either way, and `RAVANA_RT_HOST_SCRATCH=0` tells 256 bytes as before.
//! The sizes a build is asked for go into the game's memory at once, as
//! Ravana's own writes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_graphics::rays::{self, Geometry, Holds, HostSizes, Shape};

use super::layout::{
    ARRAY, BoxGeometry, Geometry as Described, Inputs, Postbuild, TOP_LEVEL, TRIANGLES,
};

/// The shapes remembered before the book starts again.
const SHAPES: usize = 4_096;

/// Bytes a triangle or a box takes in the formula.
const PRIMITIVE_BYTES: u64 = 128;

/// Bytes an instance takes in the formula.
const INSTANCE_BYTES: u64 = 192;

/// Bytes every structure takes besides, in the formula.
const STRUCTURE_BYTES: u64 = 4 << 10;

/// Bytes the serialized size adds to the told size.
const SERIALIZED_HEADER: u64 = 64;

/// Scratch told for a build and for an update where the host answers
/// none, or with `RAVANA_RT_HOST_SCRATCH=0`: the host uses its own.
pub const SCRATCH: u64 = 256;

/// Whether the scratch told is the host's own where it answers:
/// `RAVANA_RT_HOST_SCRATCH`, on unless 0.
static HOST_SCRATCH: Flag = Flag::new("RAVANA_RT_HOST_SCRATCH", Rule::OnUnlessZero);

/// The sizes told, by shape.
static TOLD: Mutex<Option<HashMap<Shape, HostSizes>>> = Mutex::new(None);

/// Size writes into the game's memory that failed, for the warnings.
static LOST: AtomicU64 = AtomicU64::new(0);

/// The shape of the structure `inputs` describes, read from the game's
/// memory: a top level's instances, or a bottom level's geometries, a
/// null pointer in an array of pointers keeping its place empty.
///
/// # Safety
///
/// For a bottom level, `inputs.descriptions` points at `inputs.count`
/// geometry descriptions, or at as many pointers to them, as the game
/// passes them.
pub unsafe fn shape(inputs: &Inputs) -> Shape {
    let holds = if inputs.kind == TOP_LEVEL {
        Holds::Instances(inputs.count)
    } else {
        Holds::Geometries(
            (0..inputs.count)
                .map(|index| unsafe { geometry(inputs, index) })
                .collect(),
        )
    };
    Shape {
        flags: inputs.flags,
        holds,
    }
}

/// Geometry `index` of the bottom level `inputs` describes; none where an
/// array of pointers holds a null one.
///
/// # Safety
///
/// As [`shape`].
unsafe fn geometry(inputs: &Inputs, index: u32) -> Option<Geometry> {
    let index = usize::try_from(index).ok()?;
    let base = usize::try_from(inputs.descriptions).ok()?;
    let address = if inputs.layout == ARRAY {
        base.checked_add(index.checked_mul(size_of::<Described>())?)?
    } else {
        let pointer = base.checked_add(index.checked_mul(size_of::<u64>())?)?;
        let read = unsafe { std::ptr::with_exposed_provenance::<u64>(pointer).read_unaligned() };
        usize::try_from(read).ok()?
    };
    if address == 0 {
        return None;
    }
    let described =
        unsafe { std::ptr::with_exposed_provenance::<Described>(address).read_unaligned() };
    if described.kind == TRIANGLES {
        let triangles = described.triangles;
        return Some(Geometry::Triangles {
            indices: if triangles.index_format == 0 {
                0
            } else {
                triangles.index_count
            },
            vertices: triangles.vertex_count,
        });
    }
    let boxes =
        unsafe { std::ptr::with_exposed_provenance::<BoxGeometry>(address).read_unaligned() };
    Some(Geometry::Boxes(boxes.boxes.count))
}

/// The size spec 15 3.3.2 tells where the host answers no DXR: 128 bytes a
/// triangle or box and 4 KiB for a bottom level, 192 bytes an instance and
/// 4 KiB for a top level, up to a multiple of 256, more than the
/// console's format needs.
pub fn formula(shape: &Shape) -> u64 {
    let body = match &shape.holds {
        Holds::Instances(instances) => u64::from(*instances).saturating_mul(INSTANCE_BYTES),
        Holds::Geometries(geometries) => geometries
            .iter()
            .flatten()
            .map(|geometry| geometry.primitives())
            .fold(0_u64, u64::saturating_add)
            .saturating_mul(PRIMITIVE_BYTES),
    };
    rays::aligned(body.saturating_add(STRUCTURE_BYTES))
}

/// The host's sizes for `shape`; this crate's own tests take no host
/// device and answer as one without DXR does.
fn host_sizes(shape: &Shape) -> Option<HostSizes> {
    if cfg!(test) {
        None
    } else {
        rays::host_sizes(shape)
    }
}

/// Runs `with` on the book of sizes told.
fn with_book<R>(with: impl FnOnce(&mut HashMap<Shape, HostSizes>) -> R) -> R {
    let mut book = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
    with(book.get_or_insert_with(HashMap::new))
}

/// The size told for `shape`, as [`told_sizes`] tells it.
pub fn told(shape: &Shape) -> u64 {
    told_sizes(shape).result
}

/// The sizes told for `shape`: as told before, else the host's answer,
/// else [`formula`]'s size with [`SCRATCH`] for a build and an update,
/// then remembered.
pub fn told_sizes(shape: &Shape) -> HostSizes {
    told_by(shape, host_sizes)
}

/// [`told_sizes`] with the host's answers from `host`.
pub fn told_by(shape: &Shape, host: impl FnOnce(&Shape) -> Option<HostSizes>) -> HostSizes {
    if let Some(sizes) = with_book(|book| book.get(shape).copied()) {
        return sizes;
    }
    let sizes = host(shape).unwrap_or_else(|| HostSizes {
        result: formula(shape),
        scratch: SCRATCH,
        update: SCRATCH,
    });
    with_book(|book| {
        if book.len() >= SHAPES && !book.contains_key(shape) {
            book.clear();
        }
        *book.entry(shape.clone()).or_insert(sizes)
    })
}

/// The scratch told for a build and for an update of the structure told
/// `sizes`: its own, as the host answered it, with `RAVANA_RT_HOST_SCRATCH`
/// on; else [`SCRATCH`] for both.
pub fn scratch_told(sizes: HostSizes) -> (u64, u64) {
    if HOST_SCRATCH.on() {
        (sizes.scratch, sizes.update)
    } else {
        (SCRATCH, SCRATCH)
    }
}

/// Answers at once the sizes `asked` of a build of `inputs`, spec 15 3.3.2
/// step 3: the compacted, current and tools' sizes the told size, the
/// serialized size 64 bytes more with no bottom levels; other kinds are
/// left.
///
/// # Safety
///
/// As [`shape`] for `inputs`.
pub unsafe fn answer(inputs: &Inputs, asked: &[Postbuild]) {
    if asked.is_empty() {
        return;
    }
    let size = told(&unsafe { shape(inputs) });
    for slot in asked {
        match slot.kind {
            0 | 1 | 3 => put(slot.destination, &size.to_le_bytes()),
            2 => {
                let mut serialized = [0_u8; 16];
                serialized[..8]
                    .copy_from_slice(&size.saturating_add(SERIALIZED_HEADER).to_le_bytes());
                put(slot.destination, &serialized);
            }
            _ => {}
        }
    }
}

/// Writes `bytes` into the game's memory at `at` as Ravana's own write:
/// the watch told first, so the write neither faults nor counts as the
/// game's and copies of the page on the card take it again, and told of
/// it after for a query that stands meanwhile. A write that fails is
/// warned of the first 16 times.
fn put(at: u64, bytes: &[u8]) {
    let Ok(at) = usize::try_from(at) else {
        return;
    };
    if at == 0 {
        return;
    }
    ravana_watch::kernel::our_write_coming(at, bytes.len());
    let written = ravana_sys::safe::write(at, bytes);
    ravana_watch::ask::our_writes(at, bytes.len());
    if !written {
        let count = LOST.fetch_add(1, Ordering::Relaxed) + 1;
        if count <= 16 {
            tracing::warn!(target: "d3d12", address = format_args!("{at:#x}"), count, "a structure's size could not be written where the game asked for it");
        }
    }
}
