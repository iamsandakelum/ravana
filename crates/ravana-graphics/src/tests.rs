//! The graphics crate's tests: the spec's object, device, feature and
//! DXGI cases, each with values of its own.

mod address;
mod aside;
mod bake;
mod binds;
mod clamps;
mod copies;
mod copy_slots;
mod descriptor;
mod device;
mod dxgi;
mod events;
mod features;
mod fence;
mod fill_light;
mod fresh_tables;
mod heap_buffers;
pub(crate) mod host;
mod jobs;
mod landing;
mod levels;
mod line;
mod list;
mod memory;
mod object;
mod own;
mod pacing;
mod pages;
mod pipeline;
mod placed;
mod queue;
mod rays;
mod removal;
mod resource;
mod ring;
mod root_views;
mod rounds;
mod samplers;
mod scratch;
mod standin;
mod starts;
mod steps;
mod targets;
mod tokens;
mod twin_draws;
mod twins;
mod values;
mod view_clears;
mod waits;
mod xg;

use std::ffi::c_void;

use windows::core::GUID;

/// `QueryInterface`, `GetParent` and `GetDevice`: an id in, an object out.
type Query = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;

/// An enumeration: an index in, an object out.
type Enumerate = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;

/// A method that reads no arguments, as every unwritten one.
type Bare = unsafe extern "system" fn() -> i32;

/// The method at byte `offset` of the table of the object at `this`, as
/// the function type `F`.
///
/// # Safety
///
/// `this` is a live object, and `F` is a function pointer type a call of
/// that slot may take.
pub(crate) unsafe fn method<F: Copy>(this: *mut c_void, offset: usize) -> F {
    let table = unsafe { this.cast::<*const *const ()>().read() };
    let slot = unsafe { table.add(offset / 8) };
    let entry = unsafe { slot.read() };
    unsafe { std::mem::transmute_copy(&entry) }
}

/// Asks the object at `this` for `id` through the query at byte `offset`
/// of its table: the result and what came out, null when nothing did.
fn ask(this: *mut c_void, offset: usize, id: &GUID) -> (i32, *mut c_void) {
    let call: Query = unsafe { method(this, offset) };
    let mut out = std::ptr::dangling_mut::<c_void>();
    let result = unsafe { call(this, id, &raw mut out) };
    (result, out)
}
