//! The files module of Ravana's import table: the console's drives over
//! host folders, the game's calls to Windows and to the C runtime that
//! take paths, rewritten through them, and its reads into memory the
//! guards watch. Nothing the game calls may change the game folder: once
//! drives are mounted, a call that could write anywhere but the folder of
//! a writable drive is refused.

/// Windows' own function `$name` of `$dll` as `$type`, looked up in
/// System32 once; a missing one ends the process at its first call.
macro_rules! system {
    ($dll:expr, $name:expr, $type:ty) => {{
        static ADDRESS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let address = *ADDRESS.get_or_init(|| crate::host::procedure($dll, $name).unwrap_or(0));
        if address == 0 {
            crate::files::missing($dll, $name);
        }
        unsafe { std::mem::transmute::<usize, $type>(address) }
    }};
}

pub mod calls;
pub mod crt;
pub mod drives;
pub mod reads;

#[cfg(test)]
mod tests;

/// Ends the process: Windows lacks a function the game's files need.
pub(crate) fn missing(dll: &str, name: &str) -> ! {
    tracing::error!(target: "files", dll, name, "Windows lacks a function the game's files need");
    std::process::abort()
}

/// The module's exports, by name.
pub fn exports() -> Vec<(&'static str, usize)> {
    let mut exports = calls::exports();
    exports.extend(crt::exports());
    exports.extend(reads::exports());
    exports
}
