//! The game's output size, as the launcher asks for it (`RAVANA_OUTPUT`):
//! on a Series X, the known build's changes for a 1440p or 1080p output are
//! written over its mapped image before any of its code runs, once every
//! place has been checked to hold what that build has there. A Series S
//! keeps its own 1080p output, and 2160p is the Series X's own. `auto`
//! follows the monitor the game goes on, at the size its full screen shows.

use std::ffi::c_void;

use ravana_core::switches::Text;
use ravana_core::{Console, Output};
use ravana_title::output::{Patch, patches};
use windows::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows::Win32::System::Memory::{
    PAGE_EXECUTE_READWRITE, PAGE_PROTECTION_FLAGS, VirtualProtect,
};
use windows::Win32::System::Threading::GetCurrentProcess;

use crate::image::LoadedImage;

/// The output size the launcher asks for, by its key.
static OUTPUT: Text = Text::new("RAVANA_OUTPUT");

/// Gives the game in `image` the output the launcher asked for, on
/// `console`, and logs what it makes.
pub(crate) fn apply(image: LoadedImage, console: Console) {
    let Some(output) = OUTPUT.get().and_then(|value| value.parse::<Output>().ok()) else {
        return;
    };
    let output = output.resolve(ravana_platform::window::chosen_size());
    let Some((width, height)) = output.size() else {
        return;
    };
    if console != Console::SeriesX {
        tracing::info!(target: "display", "the game makes the Series S's own output");
        return;
    }
    let Some(changes) = patches((width, height)) else {
        tracing::warn!(target: "display", width, height, "the game has no layout for this output; it makes its own");
        return;
    };
    if let Some(differs) = changes.iter().find(|patch| !holds(image, patch)) {
        tracing::warn!(target: "display", rva = format_args!("{:#x}", differs.rva), "the game's image is not the known build here; it makes its own output");
        return;
    }
    for patch in &changes {
        if let Err(error) = write(image, patch) {
            tracing::error!(target: "display", rva = format_args!("{:#x}", patch.rva), %error, "a change for the output could not be written");
            return;
        }
    }
    tracing::info!(target: "display", width, height, "the game makes an output of this size");
}

/// Whether the image holds `patch`'s stock bytes at its place.
fn holds(image: LoadedImage, patch: &Patch) -> bool {
    let at = std::ptr::with_exposed_provenance::<u8>(image.address(patch.rva));
    let found = unsafe { std::slice::from_raw_parts(at, patch.stock.len()) };
    found == patch.stock.as_slice()
}

/// Writes `patch`'s bytes over its place in the image.
///
/// # Errors
///
/// Returns Windows' error when the place cannot be made writable.
fn write(image: LoadedImage, patch: &Patch) -> windows::core::Result<()> {
    write_bytes(image, patch.rva, &patch.bytes)
}

/// Writes `bytes` over the image at `rva`, the place opened for the write
/// and its code seen anew.
///
/// # Errors
///
/// Returns Windows' error when the place cannot be made writable.
pub(crate) fn write_bytes(image: LoadedImage, rva: u32, bytes: &[u8]) -> windows::core::Result<()> {
    let at = std::ptr::with_exposed_provenance_mut::<u8>(image.address(rva));
    let length = bytes.len();
    let mut previous = PAGE_PROTECTION_FLAGS(0);
    unsafe {
        VirtualProtect(
            at.cast::<c_void>(),
            length,
            PAGE_EXECUTE_READWRITE,
            &raw mut previous,
        )
    }?;
    unsafe { at.copy_from_nonoverlapping(bytes.as_ptr(), length) };
    let mut ignored = PAGE_PROTECTION_FLAGS(0);
    unsafe { VirtualProtect(at.cast::<c_void>(), length, previous, &raw mut ignored) }?;
    let process = unsafe { GetCurrentProcess() };
    unsafe { FlushInstructionCache(process, Some(at.cast::<c_void>().cast_const()), length) }
}
