//! The game's own calls to the host's memory functions. Console page size
//! and protection bits are translated as for `XMemVirtualAlloc`, and the
//! game's splits, joins and releases of placeholders go through the books
//! that track its physical pages.

use std::ffi::c_void;

use ravana_sys::vm;

use crate::xmem::{budget, graphics, physical, region};
use crate::{FALSE, TRUE};

/// `VirtualFree`'s flag that joins placeholders.
const MEM_COALESCE_PLACEHOLDERS: u32 = 0x1;

/// `VirtualFree`'s flag that keeps a placeholder: with `MEM_RELEASE`, a
/// split.
const MEM_PRESERVE_PLACEHOLDER: u32 = 0x2;

/// `MEM_DECOMMIT`.
const MEM_DECOMMIT: u32 = 0x4000;

/// `MEM_RELEASE`.
const MEM_RELEASE: u32 = 0x8000;

/// Ravana's replacement for the host memory function `name`, if any.
pub(crate) fn find(name: &str) -> Option<*const ()> {
    let function = match name {
        "VirtualAlloc" => virtual_alloc as *const (),
        "VirtualFree" => virtual_free as *const (),
        _ => return None,
    };
    Some(function)
}

/// The game's `VirtualAlloc`: as `XMemVirtualAlloc` with default flags.
extern "system" fn virtual_alloc(
    base: *mut c_void,
    size: usize,
    kind: u32,
    protect: u32,
) -> *mut c_void {
    region::allocate(base.addr(), size, kind, 0, protect) as *mut c_void
}

/// The game's `VirtualFree`. Graphics memory Ravana mapped from sections
/// goes through its books; splits and joins of placeholders change the
/// physical books alone, and a release of one first takes away the pages
/// shown in it. Everything else goes to the host, with the game's committed
/// bytes counted down.
extern "system" fn virtual_free(address: *mut c_void, size: usize, kind: u32) -> i32 {
    let start = address.addr();
    if let Some(done) = graphics::free(start, size, kind) {
        tracing::trace!(
            target: "xmem",
            start = format_args!("{start:#x}"),
            size = format_args!("{size:#x}"),
            kind = format_args!("{kind:#x}"),
            done,
            "the game freed graphics memory"
        );
        return if done { TRUE } else { FALSE };
    }
    let outcome = match kind {
        _ if kind == MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER => physical::split(start, size),
        _ if kind == MEM_RELEASE | MEM_COALESCE_PLACEHOLDERS => physical::join(start, size),
        MEM_RELEASE => physical::release(start),
        _ => None,
    };
    if let Some(done) = outcome {
        tracing::trace!(
            target: "xmem",
            start = format_args!("{start:#x}"),
            size = format_args!("{size:#x}"),
            kind = format_args!("{kind:#x}"),
            done,
            "the game changed a placeholder"
        );
        return if done { TRUE } else { FALSE };
    }
    let counted = match kind {
        MEM_RELEASE => region::committed_in_allocation(start),
        _ if kind == MEM_DECOMMIT || kind == MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER => {
            region::committed_in(start, start.saturating_add(size))
        }
        _ => 0,
    };
    let freed = unsafe { vm::free(start, size, kind) };
    match freed {
        Ok(()) => {
            budget::decommitted(counted);
            if kind == MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER {
                physical::note_placeholder(start, size);
            }
            TRUE
        }
        Err(error) => {
            tracing::debug!(
                target: "xmem",
                start = format_args!("{start:#x}"),
                size = format_args!("{size:#x}"),
                kind = format_args!("{kind:#x}"),
                %error,
                "the game's VirtualFree failed"
            );
            FALSE
        }
    }
}
