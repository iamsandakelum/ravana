//! The xmem module of Ravana's import table: the console's memory
//! manager. Console memory is host memory at the address the game got,
//! so a GPU address is a CPU address. Here: virtual memory placed
//! bottom-up from 4 GiB within the width the game asks for; its general
//! allocator, through the game's own hooks when it has them; the budget
//! the console gives it; physical pages as pagefile sections whose views
//! the game maps where it likes; copies of those mappings for the GPU;
//! DirectStorage's writes into pages by number; and the arena that takes
//! the place of the game's streaming pager. Every mapping change
//! holds the write watch's mapping lock, so no reader of game memory in
//! place sees a page go from under it. A commit Windows refuses for its
//! commit limit is asked again after Ravana gives memory back ([`again`]).

use ravana_core::switches::{Flag, Rule, Text};

pub mod again;
pub mod alloc;
pub mod arrange;
pub mod books;
pub mod budget;
pub mod costs;
pub mod groups;
pub mod low;
pub mod map;
pub mod pager;
pub mod pages;
pub mod refused;
pub mod views;
pub mod virt;
pub mod write;

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod map_tests;

#[cfg(test)]
mod books_tests;

#[cfg(test)]
mod low_tests;

#[cfg(test)]
mod again_tests;

/// The console's page: 64 KiB.
pub const PAGE: usize = 0x1_0000;

/// `RAVANA_SOFT_VIEWS`, read as the import table is built: any value but
/// `0`, unset included, puts the game's `VirtualQuery` and
/// `VirtualProtect` behind Ravana's.
static SOFT_VIEWS: Text = Text::new("RAVANA_SOFT_VIEWS");

/// `RAVANA_MAP_LEAN`: `0` gives every view a split and a commit of its
/// own, as before lean mapping.
static MAP_LEAN: Flag = Flag::new("RAVANA_MAP_LEAN", Rule::OnUnlessZero);

/// Whether mapping skips the split and commit it knows it does not need.
pub(crate) fn lean() -> bool {
    MAP_LEAN.on()
}

/// Whether the process runs under the compatibility layer that runs
/// Windows programs on Linux, whose sections are committed whole.
pub(crate) fn layered() -> bool {
    ravana_sys::layer::layered()
}

/// The module's exports, by name; under the compatibility layer the line
/// of mapping costs starts with them, `RAVANA_LAYER_COSTS`.
pub fn exports() -> Vec<(&'static str, usize)> {
    costs::layer_line();
    let mut exports = Vec::new();
    if SOFT_VIEWS.get() != Some("0") {
        exports.push(("VirtualQuery", virt::virtual_query as *const () as usize));
        exports.push((
            "VirtualProtect",
            virt::virtual_protect as *const () as usize,
        ));
    }
    exports.extend([
        ("VirtualFree", virt::virtual_free as *const () as usize),
        ("XMemAlloc", alloc::alloc as *const () as usize),
        ("XMemFree", alloc::free as *const () as usize),
        (
            "XMemAllocDefault",
            alloc::alloc_default as *const () as usize,
        ),
        ("XMemFreeDefault", alloc::free_default as *const () as usize),
        (
            "XMemIsToolsMemAvailable",
            budget::tools_memory_available as *const () as usize,
        ),
        (
            "XMemAllocatePhysicalPages",
            pages::allocate_physical_pages as *const () as usize,
        ),
        (
            "XMemFreePhysicalPages",
            pages::free_physical_pages as *const () as usize,
        ),
        (
            "XMemMapPhysicalPages",
            map::map_physical_pages as *const () as usize,
        ),
        (
            "XMemMapPhysicalPagesScatter",
            map::map_physical_pages_scatter as *const () as usize,
        ),
        (
            "XMemVirtualAlloc",
            virt::virtual_alloc as *const () as usize,
        ),
        (
            "XMemVirtualQuery",
            virt::virtual_query_console as *const () as usize,
        ),
        (
            "XMemGetWorkingSetStatistics",
            budget::working_set_statistics as *const () as usize,
        ),
        (
            "XMemTransferMemory",
            budget::transfer_memory as *const () as usize,
        ),
    ]);
    exports
}
