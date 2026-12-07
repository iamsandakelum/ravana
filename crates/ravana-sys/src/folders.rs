//! The user's folders Windows keeps track of, where it says they are,
//! moved or not.

use std::path::PathBuf;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};

/// A folder of the user's that Windows keeps track of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Known {
    /// Where the browser keeps what it downloads.
    Downloads,
    /// The desktop.
    Desktop,
}

/// Where `folder` is for the user Ravana runs as; none when Windows does
/// not say.
pub fn known(folder: Known) -> Option<PathBuf> {
    let id = match folder {
        Known::Downloads => FOLDERID_Downloads,
        Known::Desktop => FOLDERID_Desktop,
    };
    let path = unsafe { SHGetKnownFolderPath(&raw const id, KF_FLAG_DEFAULT, None) }.ok()?;
    let text = unsafe { path.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(path.0.cast_const().cast())) };
    text.map(PathBuf::from)
}
