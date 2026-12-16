//! The kernel module of Ravana's import table: module handles, paths,
//! procedures and library loads; debug output, exits and the unhandled-
//! exception filter; thread priorities and wake boosts, the processors
//! threads are placed on and the argument list; the waits on one object,
//! asked before they block. Every export is bound for every DLL the module
//! serves.

pub mod exits;
pub mod modules;
pub mod placing;
pub mod threads;
pub mod waits;

/// The module's exports, by name.
pub fn exports() -> Vec<(&'static str, usize)> {
    vec![
        (
            "GetModuleHandleW",
            modules::get_module_handle_w as *const () as usize,
        ),
        (
            "GetModuleHandleA",
            modules::get_module_handle_a as *const () as usize,
        ),
        (
            "GetModuleFileNameW",
            modules::get_module_file_name_w as *const () as usize,
        ),
        (
            "GetModuleFileNameA",
            modules::get_module_file_name_a as *const () as usize,
        ),
        (
            "LoadLibraryExW",
            modules::load_library_ex_w as *const () as usize,
        ),
        (
            "LoadLibraryExA",
            modules::load_library_ex_a as *const () as usize,
        ),
        (
            "LoadLibraryW",
            modules::load_library_w as *const () as usize,
        ),
        (
            "LoadLibraryA",
            modules::load_library_a as *const () as usize,
        ),
        (
            "GetProcAddress",
            modules::get_proc_address as *const () as usize,
        ),
        ("FreeLibrary", modules::free_library as *const () as usize),
        (
            "DisableThreadLibraryCalls",
            modules::disable_thread_library_calls as *const () as usize,
        ),
        (
            "OutputDebugStringA",
            exits::output_debug_string_a as *const () as usize,
        ),
        (
            "OutputDebugStringW",
            exits::output_debug_string_w as *const () as usize,
        ),
        ("exit", exits::exit as *const () as usize),
        ("abort", exits::abort as *const () as usize),
        ("terminate", exits::terminate as *const () as usize),
        (
            "_invalid_parameter_noinfo_noreturn",
            exits::invalid_parameter as *const () as usize,
        ),
        (
            "TerminateProcess",
            exits::terminate_process as *const () as usize,
        ),
        (
            "SetUnhandledExceptionFilter",
            exits::set_unhandled_exception_filter as *const () as usize,
        ),
        (
            "SetThreadPriority",
            threads::set_thread_priority as *const () as usize,
        ),
        (
            "SetThreadGroupAffinity",
            threads::set_thread_group_affinity as *const () as usize,
        ),
        (
            "SetThreadAffinityMask",
            threads::set_thread_affinity_mask as *const () as usize,
        ),
        (
            "SetProcessPriorityBoost",
            threads::set_process_priority_boost as *const () as usize,
        ),
        ("__p___argc", threads::argc_address as *const () as usize),
        ("__p___argv", threads::argv_address as *const () as usize),
        (
            "WaitForSingleObject",
            waits::wait_for_single_object as *const () as usize,
        ),
        (
            "WaitForSingleObjectEx",
            waits::wait_for_single_object_ex as *const () as usize,
        ),
    ]
}
#[cfg(test)]
mod tests;
