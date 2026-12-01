//! Indirect execution: commands whose arguments, and maybe their count,
//! the GPU reads from the game's buffers in place, through the arenas
//! holding them, once the state a draw or dispatch needs is applied as for
//! a direct one. Signatures that change root arguments are not run, since
//! contexts are made on the CPU, and neither are arguments outside the
//! arenas; both are counted.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandSignature, ID3D12GraphicsCommandList7};

use super::Recorder;
use super::draw::Dropped;
use crate::title::Resolved;

/// A command signature's argument types: draws and indexed draws.
const DRAWS: [u32; 2] = [0, 1];

impl Recorder {
    /// `ExecuteIndirect(signature, most, arguments, offset, counts,
    /// count offset)`.
    ///
    /// # Safety
    ///
    /// `signature` is null or a command signature of Ravana's; both
    /// buffers are null or resources of Ravana's.
    pub(crate) unsafe fn execute_indirect(
        &mut self,
        signature: *const c_void,
        most: u32,
        arguments: *mut c_void,
        offset: u64,
        counts: *mut c_void,
        count_offset: u64,
    ) {
        if most == 0 {
            return;
        }
        let Some((pc, kind, stride)) =
            (unsafe { crate::pipeline::command_signature_of(signature) })
        else {
            Dropped::Signature.count();
            return;
        };
        let bytes = u64::from(most) * u64::from(stride.max(1));
        let Some(read) = (unsafe { in_arena(arguments, offset, bytes) }) else {
            Dropped::Arguments.count();
            return;
        };
        if let Some(frame) = crate::trace::frame() {
            unsafe { log_arguments(frame, arguments, offset, bytes, counts, count_offset) };
        }
        let count = if counts.is_null() {
            None
        } else {
            let Some(count) = (unsafe { in_arena(counts, count_offset, 4) }) else {
                Dropped::Arguments.count();
                return;
            };
            Some(count)
        };
        let ready = match kind {
            kind if DRAWS.contains(&kind) => Self::ready_graphics,
            crate::pipeline::DISPATCH_MESH => Self::ready_mesh,
            _ => Self::ready_compute,
        };
        let name = match kind {
            kind if DRAWS.contains(&kind) => "execute_indirect",
            crate::pipeline::DISPATCH_MESH => "execute_indirect_mesh",
            _ => "dispatch",
        };
        let call = (
            name,
            [
                i64::from(most),
                i64::from(kind),
                i64::from(stride),
                i64::from(count.is_some()),
                0,
            ],
        );
        self.record_draw(call, ready, |list| {
            execute(list, &pc, most, read, count);
        });
    }

    /// `DispatchMeshX` with its group counts at title address `arguments`:
    /// one indirect mesh dispatch read from there.
    pub(crate) fn dispatch_mesh_at(&mut self, arguments: u64) {
        let Some(pc) = crate::pipeline::mesh_signature() else {
            Dropped::Signature.count();
            return;
        };
        let Some(read) = crate::title::title().resolve_opened(arguments, 12) else {
            Dropped::Arguments.count();
            return;
        };
        let call = ("execute_indirect_mesh", [1, 10, 12, 0, 0]);
        self.record_draw(call, Self::ready_mesh, |list| {
            execute(list, &pc, 1, read, None);
        });
    }
}

/// Most bytes of an indirect call's arguments a traced frame logs.
const LOGGED_BYTES: u64 = 64;

/// The words `bytes` from byte `offset` of console buffer `buffer` hold
/// now, at most [`LOGGED_BYTES`] of them, when the CPU may read them.
///
/// # Safety
///
/// `buffer` is null or a resource of Ravana's.
unsafe fn words_at(buffer: *mut c_void, offset: u64, bytes: u64) -> Option<Vec<u32>> {
    let address = unsafe { crate::resource::buffer_address(buffer) }?.checked_add(offset)?;
    let bytes = bytes.min(LOGGED_BYTES) & !3;
    let readable = usize::try_from(address)
        .is_ok_and(|at| ravana_sys::vm::readable(at, usize::try_from(bytes).unwrap_or(0)));
    (readable && bytes > 0).then(|| {
        (0..bytes / 4)
            .map(|index| unsafe {
                std::ptr::with_exposed_provenance::<u32>(
                    usize::try_from(address + index * 4).unwrap_or(0),
                )
                .read_unaligned()
            })
            .collect()
    })
}

/// Logs, in traced frame `frame`, what an indirect call's arguments and
/// count hold as it is recorded: what the GPU last left there, before this
/// frame's own work writes them again.
///
/// # Safety
///
/// Both buffers are null or resources of Ravana's.
#[cold]
unsafe fn log_arguments(
    frame: u64,
    arguments: *mut c_void,
    offset: u64,
    bytes: u64,
    counts: *mut c_void,
    count_offset: u64,
) {
    let words = unsafe { words_at(arguments, offset, bytes) };
    let count = if counts.is_null() {
        None
    } else {
        unsafe { words_at(counts, count_offset, 4) }
    };
    tracing::info!(
        target: "d3d12",
        frame,
        ?words,
        ?count,
        "an indirect call's arguments hold"
    );
}

/// Where `bytes` from byte `offset` of console buffer `buffer` are for the
/// GPU's fixed-function work, if they lie in one open arena.
///
/// # Safety
///
/// `buffer` is null or a resource of Ravana's.
unsafe fn in_arena(buffer: *mut c_void, offset: u64, bytes: u64) -> Option<Resolved> {
    let start = unsafe { crate::resource::buffer_address(buffer) }?.checked_add(offset)?;
    crate::title::title().resolve_opened(start, bytes)
}

/// Whether each indirect call also waits for all the work before it and
/// sees its writes before its arguments are fetched (`RAVANA_INDIRECT_WAIT=1`):
/// the game's own barriers name that fetch already
/// ([`super::barriers`]), and a wait before every call keeps the card from
/// running any two of the thousands a frame makes together.
fn wait_before() -> bool {
    static WAIT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WAIT.get_or_init(|| std::env::var_os("RAVANA_INDIRECT_WAIT").is_some_and(|value| value == "1"))
}

/// Records into `list` up to `most` commands of `signature` read from
/// `arguments`, as many as the count at `count` says when there is one.
fn execute(
    list: &ID3D12GraphicsCommandList7,
    signature: &ID3D12CommandSignature,
    most: u32,
    arguments: Resolved,
    count: Option<Resolved>,
) {
    if wait_before() {
        super::barriers::indirect_barrier(list);
    }
    unsafe {
        list.ExecuteIndirect(
            signature,
            most,
            arguments.buffer,
            arguments.offset,
            count.map(|count| count.buffer),
            count.map_or(0, |count| count.offset),
        );
    }
}
