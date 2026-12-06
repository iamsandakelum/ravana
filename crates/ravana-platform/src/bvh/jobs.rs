//! The builds the game asks of the builder read as host structures' jobs,
//! at the call, as the game laid them out: a bottom level's triangles,
//! each transform's bytes with them, or a top level's instances, where
//! they lie one after another by their address, which the card reads as
//! the list runs, and where they lie apart as their bytes, and the
//! bytes the game gave the structure: the size the prebuild told for its
//! shape, or for a rehydrate, whose structure was laid in streamed memory
//! before the game ran, the least a structure takes.

use ravana_graphics::rays;
use ravana_graphics::structures::{
    Inputs as Read, Instances, Job, Refusal, Triangles as Described,
};

use super::answers;
use super::layout::{ARRAY, Build, Geometry, Inputs, TOP_LEVEL, TRIANGLES};

/// The most geometries of a bottom level or instances of a top level a
/// job reads.
const MOST: u32 = 1 << 20;

/// The bits of the console's stride word that hold the stride.
const STRIDE: u64 = 0x7FFF;

/// The bit of the console's stride word that swaps corners 0 and 2 of a
/// packed index buffer's triangles.
const SWAP: u64 = 0x8000;

/// The job of `build`, read now: a rehydrate's when `rehydrate`.
///
/// # Safety
///
/// For a bottom level, `build.inputs.descriptions` points at its geometry
/// descriptions, or at as many pointers to them, as the game passes them.
pub unsafe fn job(build: &Build, rehydrate: bool) -> Job {
    let span = if rehydrate {
        rays::ALIGNMENT
    } else {
        answers::told(&unsafe { answers::shape(&build.inputs) })
    };
    Job {
        destination: build.destination,
        span,
        flags: build.inputs.flags,
        source: build.source,
        inputs: read(&build.inputs),
    }
}

/// What `inputs` builds from, read from the game's memory now: of a top
/// level's instances laid one after another, only where they lie.
///
/// # Errors
///
/// [`Refusal::Boxes`] for a geometry of boxes, and
/// [`Refusal::Unreadable`] where the game's memory does not give the
/// descriptions, a transform, or a place among pointers.
pub fn read(inputs: &Inputs) -> Result<Read, Refusal> {
    let count = inputs.count.min(MOST);
    if count == 0 {
        return Ok(if inputs.kind == TOP_LEVEL {
            Read::Top(Instances::default())
        } else {
            Read::Bottom(Vec::new())
        });
    }
    if inputs.kind == TOP_LEVEL {
        if inputs.layout == ARRAY {
            if inputs.descriptions == 0 {
                return Err(Refusal::Unreadable);
            }
            return Ok(Read::Top(Instances {
                at: inputs.descriptions,
                count,
                read: Vec::new(),
            }));
        }
        let mut read = vec![[0_u8; 64]; usize::try_from(count).unwrap_or(0)];
        for (index, instance) in (0..count).zip(read.iter_mut()) {
            let at = item_at(inputs, index, 64).ok_or(Refusal::Unreadable)?;
            if !bytes_at(at, instance) {
                return Err(Refusal::Unreadable);
            }
        }
        return Ok(Read::Top(Instances { at: 0, count, read }));
    }
    let geometry_bytes = u64::try_from(size_of::<Geometry>()).unwrap_or(0);
    (0..count)
        .map(|index| {
            let at = item_at(inputs, index, geometry_bytes).ok_or(Refusal::Unreadable)?;
            triangles_at(at)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Read::Bottom)
}

/// The address of item `index` of `inputs`, laid out one after another
/// `bytes` apart, or as pointers to them; none for a pointer that cannot
/// be read, and for a null one, which leaves its place empty.
fn item_at(inputs: &Inputs, index: u32, bytes: u64) -> Option<u64> {
    let index = u64::from(index);
    let at = if inputs.layout == ARRAY {
        inputs.descriptions.checked_add(index.checked_mul(bytes)?)?
    } else {
        let mut pointer = [0_u8; 8];
        let place = inputs.descriptions.checked_add(index.checked_mul(8)?)?;
        if !bytes_at(place, &mut pointer) {
            return None;
        }
        u64::from_le_bytes(pointer)
    };
    (at != 0).then_some(at)
}

/// The triangles the geometry description at `at` holds, their transform's
/// bytes read with them; refused for boxes and for memory that cannot be
/// read.
fn triangles_at(at: u64) -> Result<Described, Refusal> {
    let mut geometry = [0_u8; size_of::<Geometry>()];
    if !bytes_at(at, &mut geometry) {
        return Err(Refusal::Unreadable);
    }
    let geometry = unsafe { geometry.as_ptr().cast::<Geometry>().read_unaligned() };
    if geometry.kind != TRIANGLES {
        return Err(Refusal::Boxes);
    }
    let triangles = geometry.triangles;
    let transform = if triangles.transform == 0 {
        None
    } else {
        let mut bytes = [0_u8; 48];
        if !bytes_at(triangles.transform, &mut bytes) {
            return Err(Refusal::Unreadable);
        }
        Some(bytes)
    };
    Ok(Described {
        flags: geometry.flags,
        transform,
        index_format: triangles.index_format,
        vertex_format: triangles.vertex_format,
        indices: triangles.index_count,
        vertices: triangles.vertex_count,
        index_buffer: triangles.index_buffer,
        vertex_buffer: triangles.vertex_buffer,
        stride: triangles.stride & STRIDE,
        swap: triangles.stride & SWAP != 0,
    })
}

/// Reads `out.len()` bytes of the game's memory at `at` into `out`;
/// whether all could be.
fn bytes_at(at: u64, out: &mut [u8]) -> bool {
    usize::try_from(at).is_ok_and(|at| at != 0 && ravana_sys::safe::read(at, out))
}
