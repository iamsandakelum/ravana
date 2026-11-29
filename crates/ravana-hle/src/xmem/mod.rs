//! `xmem.dll`: the console's memory manager. Virtual memory with console
//! page sizes and address limits, the game's general allocator, physical
//! pages and the memory budget.

pub(crate) mod budget;
pub(crate) mod classes;
pub(crate) mod events;
pub(crate) mod graphics;
mod heap;
pub(crate) mod physical;
pub(crate) mod region;

/// `XMemAlloc` and `XMemFree`.
pub(crate) fn allocator() -> (
    unsafe extern "system" fn(usize, u64) -> *mut std::ffi::c_void,
    unsafe extern "system" fn(*mut std::ffi::c_void, u64),
) {
    (heap::alloc, heap::free)
}

/// Ravana's implementation of the `xmem.dll` export `name`, if any.
pub(crate) fn find(name: &str) -> Option<*const ()> {
    let function = match name {
        "XMemAlloc" => heap::alloc as *const (),
        "XMemFree" => heap::free as *const (),
        "XMemAllocDefault" => heap::alloc_default as *const (),
        "XMemFreeDefault" => heap::free_default as *const (),
        "XMemVirtualAlloc" => region::virtual_alloc as *const (),
        "XMemVirtualQuery" => region::virtual_query as *const (),
        "XMemAllocatePhysicalPages" => physical::allocate_pages as *const (),
        "XMemFreePhysicalPages" => physical::free_pages as *const (),
        "XMemMapPhysicalPages" => physical::map_pages as *const (),
        "XMemMapPhysicalPagesScatter" => physical::map_pages_scatter as *const (),
        "XMemGetWorkingSetStatistics" => budget::working_set as *const (),
        "XMemTransferMemory" => budget::transfer as *const (),
        "XMemIsToolsMemAvailable" => budget::tools_available as *const (),
        "XMemGetAllocationHysteresis" => heap::hysteresis as *const (),
        "XMemSetAllocationHysteresis" => heap::set_hysteresis as *const (),
        _ => return None,
    };
    Some(function)
}
