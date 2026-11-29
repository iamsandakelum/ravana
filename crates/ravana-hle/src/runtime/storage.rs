//! The persistent local storage area: a folder of the game's own in
//! Ravana's data folder, with the room the game's manifest asks for, which
//! the game sees as the drive `S:`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::{Interface, Methods, Object, add_ref, methods, missing, put, put_text, title};
use crate::com::{E_FAIL, Guid};
use crate::vfs;

/// The area's provider.
const PROVIDER: Guid = Guid::new(
    0xf4fa_f4d4,
    0x2d04,
    0x4fce,
    [0xb3, 0xe0, 0x47, 0x4a, 0x71, 0x3a, 0x3e, 0x84],
);

/// The area's interface id.
const IID: Guid = Guid::new(
    0x41a4_e10c,
    0x5a7e,
    0x41d9,
    [0x8c, 0x37, 0x37, 0xbd, 0xe6, 0x2a, 0x07, 0xd6],
);

/// `HRESULT_FROM_WIN32(ERROR_NOT_SUPPORTED)`: the game asked for no
/// storage.
const NOT_SUPPORTED: i32 = 0x8007_0032_u32.cast_signed();

/// The path the game is given: the root of its storage drive.
const ROOT: &str = "S:\\";

/// `XPersistentLocalStorageSpaceInfo`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SpaceInfo {
    /// What can be written now.
    available_free: u64,
    /// What is left of the quota.
    total_free: u64,
    /// What is used.
    used: u64,
    /// The quota.
    total: u64,
}

/// The storage folder and its quota in bytes, made and mapped the first
/// time; `None` when the game asks for no storage.
fn storage() -> Option<&'static (PathBuf, u64)> {
    static STORAGE: OnceLock<Option<(PathBuf, u64)>> = OnceLock::new();
    STORAGE
        .get_or_init(|| {
            let quota = title::manifest()?.local_storage_mib? << 20;
            let folder = vfs::data_folder()?
                .join("storage")
                .join(format!("{:08X}", title::title()?));
            if let Err(error) = ravana_core::guard::create_dir_guarded(&folder, vfs::game_folder().as_deref()) {
                tracing::warn!(target: "runtime", folder = %folder.display(), %error, "no folder for local storage");
                return None;
            }
            vfs::mount_storage(&folder);
            Some((folder, quota))
        })
        .as_ref()
}

/// The size of every file under `folder`, links not followed.
fn used(folder: &Path) -> u64 {
    let mut bytes = 0_u64;
    let mut pending = vec![folder.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if metadata.is_dir() {
                pending.push(entry.path());
            } else if metadata.is_file() {
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }
    bytes
}

/// The space in `folder` under `quota`, or less when the disk is fuller.
fn space(folder: &Path, quota: u64) -> SpaceInfo {
    let used = used(folder);
    let total_free = quota.saturating_sub(used);
    SpaceInfo {
        available_free: total_free.min(super::saves::disk_free(folder)),
        total_free,
        used,
        total: quota,
    }
}

/// `XPersistentLocalStorageGetPath(size, buffer, used out)`: a buffer too
/// small fails with `E_FAIL`, as on the console.
///
/// # Safety
///
/// `buffer` is null or `size` bytes; `used` is null or room for a size.
unsafe extern "system" fn path(
    _this: *const Object,
    size: usize,
    buffer: *mut u8,
    used: *mut usize,
) -> i32 {
    if storage().is_none() {
        return NOT_SUPPORTED;
    }
    if size <= ROOT.len() {
        return E_FAIL;
    }
    unsafe { put_text(ROOT, size, buffer, used) }
}

/// `XPersistentLocalStorageGetSpaceInfo(info out)`.
///
/// # Safety
///
/// `out` is null or room for the information.
unsafe extern "system" fn space_info(_this: *const Object, out: *mut SpaceInfo) -> i32 {
    let Some((folder, quota)) = storage() else {
        return NOT_SUPPORTED;
    };
    unsafe { put(out, space(folder, *quota)) }
}

/// The area's methods.
static METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),
    path as *const (),
    space_info as *const (),
]);

/// The area's object.
static OBJECT: Object = Object::new("local storage", &METHODS);

/// The area's interfaces.
pub(super) static INTERFACES: &[Interface] = &[(PROVIDER, IID, &OBJECT)];

#[cfg(test)]
mod tests {
    use super::{space, used};

    /// Space counts every file below the folder against the quota.
    #[test]
    fn space_follows_the_folder() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a"), [0_u8; 300]).unwrap();
        std::fs::create_dir(folder.path().join("deeper")).unwrap();
        std::fs::write(folder.path().join("deeper").join("b"), [0_u8; 200]).unwrap();
        assert_eq!(used(folder.path()), 500);
        let info = space(folder.path(), 1000);
        assert_eq!((info.used, info.total_free, info.total), (500, 500, 1000));
        assert!(info.available_free <= 500);
    }
}
