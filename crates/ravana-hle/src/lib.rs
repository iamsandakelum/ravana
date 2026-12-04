//! Ravana's own implementations of the console system libraries the game
//! imports. The runtime binds every import found here before it looks at
//! the host's libraries, so these also replace host functions whose console
//! behaviour differs.

mod caption;
mod com;
mod crt;
mod d3d12;
mod debug;
mod dstorage;
mod files;
mod library;
mod lifecycle;
mod memory;
mod net;
mod registry;
mod runtime;
mod system;
mod vfs;
mod window;
mod xmem;

use std::sync::OnceLock;

use ravana_core::Console;

pub use caption::show_rate;
pub use vfs::mount;
pub use window::{full_screen, on_window, on_window_message};
pub use xmem::events::on_graphics_memory;

/// Win32 `TRUE`.
const TRUE: i32 = 1;

/// Win32 `FALSE`.
const FALSE: i32 = 0;

/// The console the game is told it runs on, once configured.
static CONSOLE: OnceLock<Console> = OnceLock::new();

/// Sets the console the game is told it runs on, and lets Ctrl+C end the
/// game properly. Only the first call counts; without one the game sees a
/// Series X.
pub fn configure(console: Console) {
    let _ = CONSOLE.set(console);
    lifecycle::watch_console();
}

/// The console the game is told it runs on.
fn console() -> Console {
    CONSOLE.get().copied().unwrap_or_default()
}

/// The game's `XMemAlloc` and `XMemFree`, which go through the allocation
/// hooks it exports. The console's own libraries take memory from them.
pub fn game_allocator() -> (
    unsafe extern "system" fn(usize, u64) -> *mut std::ffi::c_void,
    unsafe extern "system" fn(*mut std::ffi::c_void, u64),
) {
    xmem::allocator()
}

/// The address of Ravana's implementation of `name` imported from `dll`
/// (lowercase, with or without `.dll`), if Ravana has one.
pub fn find(dll: &str, name: &str) -> Option<usize> {
    let module = dll.strip_suffix(".dll").unwrap_or(dll);
    let function = match module {
        "xmem" => xmem::find(name),
        "d3d12_xs" => d3d12::find(name),
        "xcrdapi" => dstorage::find(name),
        "ucrtbase" => crt::find(name),
        "ws2_32" => net::find_socket(name),
        "winhttp" => net::find_http(name),
        "advapi32" => registry::find(name),
        "kernel32" | "kernelbase" => memory::find(name)
            .or_else(|| files::find(name))
            .or_else(|| system::find(name))
            .or_else(|| debug::find(name))
            .or_else(|| library::find(name))
            .or_else(|| registry::find(name))
            .or_else(|| lifecycle::find(name)),
        "user32" => window::find(name),
        _ if module.starts_with("api-ms-win-core-libraryloader-") => library::find(name),
        _ if module.starts_with("api-ms-win-core-debug-") => debug::find(name),
        _ if module.starts_with("api-ms-win-core-registry-") => registry::find(name),
        _ if module.starts_with("api-ms-win-core-psm-appnotify-") => lifecycle::find(name),
        _ if module.starts_with("ext-ms-win-rtcore-ntuser-window") => window::find(name),
        _ if module.starts_with("api-ms-win-core-memory-") => memory::find(name),
        _ if module.starts_with("api-ms-win-core-file-") => files::find(name),
        _ if module.starts_with("api-ms-win-core-sysinfo-") => system::find(name),
        _ if module.starts_with("api-ms-win-crt-stdio-")
            || module.starts_with("api-ms-win-crt-filesystem-") =>
        {
            crt::find(name)
        }
        _ => None,
    }?;
    Some(function.addr())
}

/// The address of Ravana's implementation of the export with `ordinal`
/// imported from `dll`, if Ravana has one.
pub fn find_ordinal(dll: &str, ordinal: u16) -> Option<usize> {
    let module = dll.strip_suffix(".dll").unwrap_or(dll);
    let function = match module {
        "ws2_32" => net::find_socket_ordinal(ordinal),
        _ => None,
    }?;
    Some(function.addr())
}

/// Memory held on the game's side, in bytes: what the game committed
/// through Ravana, its physical pages and the blocks of its general
/// allocator, then the buffers the storage workers keep between reads.
#[must_use]
pub fn memory_held() -> [usize; 4] {
    let [committed, physical, heap] = xmem::budget::parts();
    [committed, physical, heap, dstorage::scratch_kept()]
}

#[cfg(test)]
mod tests {
    use super::{find, find_ordinal};

    /// Console libraries and the memory API sets resolve; others do not.
    #[test]
    fn resolves_by_module_family() {
        assert!(find("xmem.dll", "XMemVirtualAlloc").is_some());
        assert!(find("xmem", "XMemAlloc").is_some());
        assert!(find("d3d12_xs.dll", "D3D12ConfigureVirtualMemoryX").is_some());
        assert!(find("api-ms-win-core-memory-l1-1-0.dll", "VirtualFree").is_some());
        assert!(find("kernel32.dll", "VirtualAlloc").is_some());
        assert!(find("kernel32.dll", "CreateFileW").is_some());
        assert!(find("kernel32.dll", "Sleep").is_none());
        assert!(find("user32.dll", "VirtualFree").is_none());
        assert!(find("user32.dll", "SetWindowTextW").is_some());
        assert!(find("api-ms-win-core-file-l1-1-0.dll", "CreateFileW").is_some());
        assert!(find("api-ms-win-crt-stdio-l1-1-0.dll", "_wfopen").is_some());
        assert!(find("api-ms-win-core-sysinfo-l1-1-0.dll", "GlobalMemoryStatusEx").is_some());
        assert!(find("xcrdapi.dll", "DStorageGetFactory").is_some());
        assert!(find("winhttp.dll", "WinHttpSendRequest").is_some());
        assert!(find_ordinal("ws2_32.dll", 4).is_some());
        assert!(find("advapi32.dll", "RegQueryValueExW").is_some());
        assert!(
            find(
                "ext-ms-win-rtcore-ntuser-window-ansi-l1-1-0.dll",
                "CreateWindowExA"
            )
            .is_some()
        );
        assert!(
            find(
                "api-ms-win-core-psm-appnotify-l1-1-1.dll",
                "RegisterAppConstrainedChangeNotification"
            )
            .is_some()
        );
        assert!(find("api-ms-win-core-registry-l1-1-0.dll", "RegOpenKeyExW").is_some());
    }
}
