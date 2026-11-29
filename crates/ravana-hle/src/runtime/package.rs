//! The package area (`XPackage`): the game's own installation, as the
//! dump's package layout describes it. A chunk is ready when every file it
//! installs is in the game folder; the installation is complete when all
//! are, and launchable when the chunks up to the launch marker are. No
//! other package, such as an add-on, is installed.

use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ravana_title::layout::{self, Layout};
use ravana_title::manifest::{self, Manifest};

use super::calls::{self, AsyncBlock};
use super::tasks;
use super::{
    Interface, Methods, Object, add_ref, c_string, identity, methods, missing, put, put_text, text,
    token,
};
use crate::com::{E_INVALIDARG, Guid, S_OK};
use crate::vfs;

/// The area's provider.
const PROVIDER: Guid = Guid::new(
    0xaf40_6016,
    0xe850,
    0x4aa8,
    [0xa8, 0x8d, 0x2f, 0x3d, 0xcb, 0x9d, 0xac, 0x7e],
);

/// The area's interface id.
const IID: Guid = Guid::new(
    0x0b9d_556e,
    0xab70,
    0x43f4,
    [0xba, 0xa0, 0x99, 0x99, 0xac, 0x4c, 0xb0, 0x40],
);

/// `E_GAMEPACKAGE_INVALID_SELECTOR`.
const INVALID_SELECTOR: i32 = 0x8924_5203_u32.cast_signed();

/// `E_GAMEPACKAGE_NO_PACKAGE_IDENTIFIER`: no such package.
const NO_PACKAGE: i32 = 0x8924_5208_u32.cast_signed();

/// `XPackageChunkSelectorType::Language`.
const LANGUAGE: u32 = 0;

/// `XPackageChunkSelectorType::Tag`.
const TAG: u32 = 1;

/// `XPackageChunkSelectorType::Chunk`.
const CHUNK: u32 = 2;

/// `XPackageChunkSelectorType::Feature`.
const FEATURE: u32 = 3;

/// `XPackageChunkAvailability::Ready`.
const READY: u32 = 0;

/// `XPackageChunkAvailability::Unavailable`.
const UNAVAILABLE: u32 = 3;

/// `XPackageKind::Game`.
const GAME: u32 = 0;

/// The byte whose address is every installation monitor: all of them
/// watch the same installation, which never changes.
static MONITOR: u8 = 0;

/// The identity of chunk installations.
static INSTALL: u8 = 0;

/// The identity of package mounts.
static MOUNT: u8 = 0;

/// One chunk as the game folder holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Chunk {
    /// The chunk's id.
    id: u32,
    /// Whether every file it installs is present.
    present: bool,
    /// The size of its files that are.
    bytes: u64,
}

/// The package as the game folder holds it.
#[derive(Debug, Default)]
struct Package {
    /// Its identifier: the content id, else the title id.
    identifier: String,
    /// What the manifest says, if it reads.
    manifest: Option<Manifest>,
    /// The game folder.
    folder: PathBuf,
    /// The layout, if it reads.
    layout: Option<Layout>,
    /// The chunks as the folder holds them, in the layout's order, once
    /// measured; none without a layout.
    measured: OnceLock<Vec<Chunk>>,
    /// How many chunks the game needs to start.
    launch: usize,
}

/// `XPackageInstallationProgress`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Progress {
    /// The package's size.
    total: u64,
    /// What of it is installed.
    installed: u64,
    /// What the game needs to start.
    launch: u64,
    /// Whether the game can start.
    launchable: bool,
    /// Whether the installation is complete.
    completed: bool,
}

/// `XPackageChunkSelector`: a kind, then a chunk id or a string.
#[repr(C)]
#[derive(Debug)]
struct Selector {
    /// What it selects by.
    kind: u32,
    /// The chunk id in its low half, or the language, tag or feature.
    value: *const c_char,
}

/// `XPackageDetails`.
#[repr(C)]
#[derive(Debug)]
struct Details {
    /// The package's identifier.
    identifier: *const c_char,
    /// Its version, major first.
    version: [u16; 4],
    /// Its kind.
    kind: u32,
    /// Its display name.
    display_name: *const c_char,
    /// Its description.
    description: *const c_char,
    /// Its publisher.
    publisher: *const c_char,
    /// Its store id.
    store_id: *const c_char,
    /// Whether it is still installing.
    installing: bool,
    /// Its index among the packages reported.
    index: u32,
    /// How many are reported.
    count: u32,
    /// Whether it is age restricted.
    age_restricted: bool,
    /// The title id it belongs to.
    title_id: *const c_char,
}

/// The game's callback for each package: `(context, details)`, false to
/// stop.
type EnumerationCallback = unsafe extern "system" fn(*mut c_void, *const Details) -> u8;

/// Whether every one of `files` is in `folder`, and the size of those
/// that are. Patterns are taken as present.
fn measure(folder: &Path, files: &[String]) -> (bool, u64) {
    files.iter().fold((true, 0), |(present, bytes), file| {
        if file.contains(['*', '?']) {
            return (present, bytes);
        }
        match std::fs::metadata(folder.join(file)) {
            Ok(metadata) => (present, bytes + metadata.len()),
            Err(_) => (false, bytes),
        }
    })
}

/// A version such as `1.0.2.1`, major first.
fn version(text: &str) -> [u16; 4] {
    let mut parts = text.split('.').map(|part| part.trim().parse().unwrap_or(0));
    [(); 4].map(|()| parts.next().unwrap_or(0))
}

impl Package {
    /// The package in `folder`, read only.
    fn read(folder: &Path) -> Self {
        let manifest = manifest::read(folder)
            .inspect_err(
                |error| tracing::warn!(target: "runtime", %error, "the package has no manifest"),
            )
            .ok();
        let layout = layout::read(folder)
            .inspect_err(|error| tracing::warn!(target: "runtime", %error, "every chunk counts as installed"))
            .ok();
        let identifier = layout
            .as_ref()
            .map(|layout| layout.content_id.clone())
            .filter(|id| !id.is_empty())
            .or_else(|| manifest.as_ref().map(|manifest| manifest.title_id.clone()))
            .unwrap_or_default();
        let launch = layout.as_ref().map_or(0, |layout| {
            layout
                .chunks
                .iter()
                .position(|chunk| chunk.launch)
                .map_or(layout.chunks.len(), |at| at + 1)
        });
        Self {
            identifier,
            manifest,
            folder: folder.to_path_buf(),
            layout,
            measured: OnceLock::new(),
            launch,
        }
    }

    /// The chunks as the folder holds them, measured the first time.
    fn chunks(&self) -> &[Chunk] {
        self.measured.get_or_init(|| {
            let chunks: Vec<Chunk> = self.layout.as_ref().map_or_else(Vec::new, |layout| {
                layout
                    .chunks
                    .iter()
                    .map(|chunk| {
                        let (present, bytes) = measure(&self.folder, &chunk.files);
                        Chunk {
                            id: chunk.id,
                            present,
                            bytes,
                        }
                    })
                    .collect()
            });
            let missing: Vec<u32> = chunks
                .iter()
                .filter(|chunk| !chunk.present)
                .map(|chunk| chunk.id)
                .collect();
            if !missing.is_empty() {
                tracing::warn!(target: "runtime", chunks = ?missing, "parts of the game are missing from its folder");
            }
            chunks
        })
    }

    /// Whether every chunk is present.
    fn complete(&self) -> bool {
        self.chunks().iter().all(|chunk| chunk.present)
    }

    /// The availability of the whole package.
    fn whole(&self) -> u32 {
        if self.complete() { READY } else { UNAVAILABLE }
    }

    /// The installation's progress, which is over.
    fn progress(&self) -> Progress {
        let installed = self.chunks().iter().map(|chunk| chunk.bytes).sum();
        let needed = self.chunks().iter().take(self.launch);
        Progress {
            total: installed,
            installed,
            launch: needed.clone().map(|chunk| chunk.bytes).sum(),
            launchable: needed.clone().all(|chunk| chunk.present),
            completed: self.complete(),
        }
    }

    /// How available what `selector` picks is. The layout names chunks
    /// only, so a language the game ships, a tag or a feature picks them
    /// all.
    ///
    /// # Safety
    ///
    /// A selector by string carries a NUL-terminated string.
    unsafe fn availability(&self, selector: &Selector) -> Result<u32, i32> {
        match selector.kind {
            CHUNK if self.chunks().is_empty() => Ok(READY),
            CHUNK => {
                let id = u32::try_from(selector.value.addr() & 0xFFFF_FFFF).unwrap_or(u32::MAX);
                let chunk = self
                    .chunks()
                    .iter()
                    .find(|chunk| chunk.id == id)
                    .ok_or(INVALID_SELECTOR)?;
                Ok(if chunk.present { READY } else { UNAVAILABLE })
            }
            LANGUAGE => {
                let language = unsafe { text(selector.value) }.ok_or(E_INVALIDARG)?;
                let languages = self
                    .manifest
                    .as_ref()
                    .map_or(&[][..], |manifest| manifest.languages.as_slice());
                let shipped = languages.is_empty()
                    || languages
                        .iter()
                        .any(|known| known.eq_ignore_ascii_case(&language));
                if shipped {
                    Ok(self.whole())
                } else {
                    Err(INVALID_SELECTOR)
                }
            }
            TAG | FEATURE => Ok(self.whole()),
            _ => Err(E_INVALIDARG),
        }
    }
}

/// The package, read from the game folder the first time; its files are
/// measured on the thread pool meanwhile.
fn package() -> &'static Package {
    static PACKAGE: OnceLock<Package> = OnceLock::new();
    PACKAGE.get_or_init(|| {
        tasks::spawn(|| {
            let _ = package().chunks();
        });
        vfs::game_folder().map_or_else(Package::default, |folder| Package::read(&folder))
    })
}

/// The game's package identifier; empty when unknown.
pub(super) fn identifier() -> &'static str {
    &package().identifier
}

/// Whether `id` names the game's package.
pub(super) fn is_identifier(id: &str) -> bool {
    let ours = identifier();
    !ours.is_empty() && id.eq_ignore_ascii_case(ours)
}

/// Whether the game's string `id` names its package.
///
/// # Safety
///
/// `id` is null or a NUL-terminated string.
unsafe fn is_ours(id: *const c_char) -> bool {
    unsafe { text(id) }.is_some_and(|id| is_identifier(&id))
}

/// The `count` selectors at `selectors`.
///
/// # Safety
///
/// `selectors` is null or `count` selectors.
unsafe fn selectors<'a>(selectors: *const Selector, count: u32) -> &'a [Selector] {
    if selectors.is_null() || count == 0 {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(selectors, usize::try_from(count).unwrap_or(0)) }
}

/// `XPackageGetCurrentProcessPackageIdentifier(size, buffer)`.
///
/// # Safety
///
/// `buffer` is null or `size` bytes.
unsafe extern "system" fn current_identifier(
    _this: *const Object,
    size: usize,
    buffer: *mut u8,
) -> i32 {
    let identifier = &package().identifier;
    if identifier.is_empty() {
        return NO_PACKAGE;
    }
    unsafe { put_text(identifier, size, buffer, std::ptr::null_mut()) }
}

/// `XPackageIsPackagedProcess()`.
extern "system" fn is_packaged(_this: *const Object) -> bool {
    true
}

/// `XPackageCreateInstallationMonitor(id, count, selectors, interval,
/// queue, monitor out)`.
///
/// # Safety
///
/// `id` is null or a NUL-terminated string; `out` is null or room for a
/// handle.
unsafe extern "system" fn create_monitor(
    _this: *const Object,
    id: *const c_char,
    _count: u32,
    _selectors: *const Selector,
    _interval_ms: u32,
    _queue: *const c_void,
    out: *mut *const c_void,
) -> i32 {
    if !unsafe { is_ours(id) } {
        return NO_PACKAGE;
    }
    unsafe { put(out, (&raw const MONITOR).cast()) }
}

/// `XPackageCloseInstallationMonitorHandle(monitor)`.
extern "system" fn close_monitor(_this: *const Object, _monitor: *const c_void) {}

/// `XPackageGetInstallationProgress(monitor, progress out)`.
///
/// # Safety
///
/// `out` is null or room for the progress.
unsafe extern "system" fn progress(
    _this: *const Object,
    _monitor: *const c_void,
    out: *mut Progress,
) {
    let _ = unsafe { put(out, package().progress()) };
}

/// `XPackageRegisterInstallationProgressChanged(monitor, context, callback,
/// token out)`: the installation is over, so the callback never runs.
///
/// # Safety
///
/// `out` is null or room for a token.
unsafe extern "system" fn register_progress(
    _this: *const Object,
    _monitor: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    unsafe { put(out, token()) }
}

/// `XPackageFindChunkAvailability(id, count, selectors, availability
/// out)`: the least available of what the selectors pick, or of the whole
/// package for none.
///
/// # Safety
///
/// `id` is null or a NUL-terminated string; `selectors` is null or `count`
/// selectors; `out` is null or room for an availability.
unsafe extern "system" fn find_availability(
    _this: *const Object,
    id: *const c_char,
    count: u32,
    selectors: *const Selector,
    out: *mut u32,
) -> i32 {
    if !unsafe { is_ours(id) } {
        return NO_PACKAGE;
    }
    let package = package();
    let picked = unsafe { self::selectors(selectors, count) };
    let mut least = if picked.is_empty() {
        package.whole()
    } else {
        READY
    };
    for selector in picked {
        match unsafe { package.availability(selector) } {
            Ok(availability) => least = least.max(availability),
            Err(failure) => return failure,
        }
    }
    unsafe { put(out, least) }
}

/// `XPackageChangeChunkInstallOrder(id, count, selectors)`: nothing waits
/// to install.
///
/// # Safety
///
/// `id` is null or a NUL-terminated string.
unsafe extern "system" fn change_order(
    _this: *const Object,
    id: *const c_char,
    _count: u32,
    _selectors: *const Selector,
) -> i32 {
    if unsafe { is_ours(id) } {
        S_OK
    } else {
        NO_PACKAGE
    }
}

/// `XPackageInstallChunksAsync(id, count, selectors, interval, suppress
/// confirmation, block)`: there is nothing to install, so the result is a
/// monitor of the installation as it is.
///
/// # Safety
///
/// `id` is null or a NUL-terminated string; `block` is null or an async
/// block.
unsafe extern "system" fn install_async(
    _this: *const Object,
    id: *const c_char,
    _count: u32,
    _selectors: *const Selector,
    _interval_ms: u32,
    _suppress_confirmation: u8,
    block: *mut AsyncBlock,
) -> i32 {
    if !unsafe { is_ours(id) } {
        return NO_PACKAGE;
    }
    let monitor: *const c_void = (&raw const MONITOR).cast();
    calls::finish(block, identity(&INSTALL), Ok(calls::payload(&monitor)))
}

/// `XPackageInstallChunksResult(block, monitor out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a handle.
unsafe extern "system" fn install_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut *const c_void,
) -> i32 {
    unsafe { calls::take(block, identity(&INSTALL), out) }
}

/// `XPackageEstimateDownloadSize(id, count, selectors, size out, confirm
/// out)`: nothing to download.
///
/// # Safety
///
/// `id` is null or a NUL-terminated string; `size` and `confirm` are null
/// or room for their values.
unsafe extern "system" fn estimate_download(
    _this: *const Object,
    id: *const c_char,
    _count: u32,
    _selectors: *const Selector,
    size: *mut u64,
    confirm: *mut bool,
) -> i32 {
    if !unsafe { is_ours(id) } {
        return NO_PACKAGE;
    }
    if !confirm.is_null() {
        unsafe { confirm.write_unaligned(false) };
    }
    unsafe { put(size, 0) }
}

/// `XPackageUninstallChunks(id, count, selectors)`: accepted, but the game
/// folder is the user's and read only, so the chunks stay.
///
/// # Safety
///
/// `id` is null or a NUL-terminated string.
unsafe extern "system" fn uninstall_chunks(
    _this: *const Object,
    id: *const c_char,
    _count: u32,
    _selectors: *const Selector,
) -> i32 {
    if !unsafe { is_ours(id) } {
        return NO_PACKAGE;
    }
    tracing::info!(target: "runtime", "the game asked to remove parts of itself; the game folder stays as it is");
    S_OK
}

/// `XPackageGetMountPath(mount, size, path)`: no package is mounted.
extern "system" fn mount_path(
    _this: *const Object,
    _mount: *const c_void,
    _size: usize,
    _path: *mut u8,
) -> i32 {
    E_INVALIDARG
}

/// `XPackageCloseMountHandle(mount)`.
extern "system" fn close_mount(_this: *const Object, _mount: *const c_void) {}

/// `XPackageUninstallPackage(id)`: no other package is installed, and this
/// one stays.
///
/// # Safety
///
/// `id` is null or a NUL-terminated string.
unsafe extern "system" fn uninstall_package(_this: *const Object, id: *const c_char) -> bool {
    let id = unsafe { text(id) }.unwrap_or_default();
    tracing::info!(target: "runtime", id, "the game asked to uninstall a package; it stays");
    false
}

/// `XPackageMountWithUiAsync(id, block)`: no add-on is installed.
///
/// # Safety
///
/// `id` is null or a NUL-terminated string; `block` is null or an async
/// block.
unsafe extern "system" fn mount_async(
    _this: *const Object,
    id: *const c_char,
    block: *mut AsyncBlock,
) -> i32 {
    let id = unsafe { text(id) }.unwrap_or_default();
    tracing::info!(target: "runtime", id, "the game asked to mount a package that is not installed");
    calls::finish(block, identity(&MOUNT), Err(NO_PACKAGE))
}

/// `XPackageMountWithUiResult(block, mount out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a handle.
unsafe extern "system" fn mount_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut *const c_void,
) -> i32 {
    unsafe { calls::take(block, identity(&MOUNT), out) }
}

/// `XPackageEnumeratePackages(kind, scope, context, callback)`: the game's
/// own package for the game kind; no other is installed.
extern "system" fn enumerate(
    _this: *const Object,
    kind: u32,
    _scope: u32,
    context: *mut c_void,
    callback: Option<EnumerationCallback>,
) -> i32 {
    let Some(callback) = callback else {
        return E_INVALIDARG;
    };
    let package = package();
    if kind != GAME || package.identifier.is_empty() {
        return S_OK;
    }
    let manifest = package.manifest.as_ref();
    let field = |value: fn(&Manifest) -> &str| c_string(manifest.map_or("", value));
    let identifier = c_string(&package.identifier);
    let display_name = field(|manifest| &manifest.display_name);
    let description = field(|manifest| &manifest.description);
    let publisher = field(|manifest| &manifest.publisher);
    let store_id = field(|manifest| &manifest.store_id);
    let title_id = field(|manifest| &manifest.title_id);
    let details = Details {
        identifier: identifier.as_ptr(),
        version: manifest.map_or([0; 4], |manifest| version(&manifest.version)),
        kind: GAME,
        display_name: display_name.as_ptr(),
        description: description.as_ptr(),
        publisher: publisher.as_ptr(),
        store_id: store_id.as_ptr(),
        installing: false,
        index: 0,
        count: 1,
        age_restricted: false,
        title_id: title_id.as_ptr(),
    };
    let _ = unsafe { callback(context, &raw const details) };
    S_OK
}

/// The area's methods.
static METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    current_identifier as *const (),
    is_packaged as *const (),
    create_monitor as *const (),
    close_monitor as *const (),
    progress as *const (),
    missing::<8> as *const (),
    register_progress as *const (),
    missing::<10> as *const (),
    missing::<11> as *const (),
    find_availability as *const (),
    missing::<13> as *const (),
    change_order as *const (),
    missing::<15> as *const (),
    install_async as *const (),
    install_result as *const (),
    estimate_download as *const (),
    uninstall_chunks as *const (),
    missing::<20> as *const (),
    missing::<21> as *const (),
    missing::<22> as *const (),
    missing::<23> as *const (),
    missing::<24> as *const (),
    mount_path as *const (),
    close_mount as *const (),
    missing::<27> as *const (),
    missing::<28> as *const (),
    missing::<29> as *const (),
    missing::<30> as *const (),
    missing::<31> as *const (),
    missing::<32> as *const (),
    missing::<33> as *const (),
    uninstall_package as *const (),
    missing::<35> as *const (),
    missing::<36> as *const (),
    mount_async as *const (),
    mount_result as *const (),
    enumerate as *const (),
]);

/// The area's object.
static OBJECT: Object = Object::new("package", &METHODS);

/// The area's interfaces.
pub(super) static INTERFACES: &[Interface] = &[(PROVIDER, IID, &OBJECT)];

#[cfg(test)]
mod tests {
    use super::{
        CHUNK, INVALID_SELECTOR, LANGUAGE, Package, READY, Selector, TAG, UNAVAILABLE, version,
    };

    /// A package folder with a manifest, a layout and one file of two.
    fn folder() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(
            folder.path().join("MicrosoftGame.Config"),
            r#"<Game><TitleId>0000ABCD</TitleId><Identity Name="A" Publisher="CN=A" Version="1.0.2.1" />
            <ExecutableList><Executable Name="game.exe" /></ExecutableList>
            <Resources><Resource Language="en-US" /></Resources></Game>"#,
        )
        .unwrap();
        std::fs::write(
            folder.path().join("layout_0123abcd-0000-4000-8000-00000000beef_xs.xml"),
            r#"<Package><Chunk Id="1000" Marker="Launch"><FileGroup DestinationPath="\" Include="game.exe" /></Chunk>
            <Chunk Id="1001"><FileGroup DestinationPath="\data\" Include="more.pak" /></Chunk></Package>"#,
        )
        .unwrap();
        std::fs::write(folder.path().join("game.exe"), [0_u8; 100]).unwrap();
        folder
    }

    /// A selector by chunk id.
    fn chunk(id: u32) -> Selector {
        Selector {
            kind: CHUNK,
            value: std::ptr::without_provenance(usize::try_from(id).unwrap()),
        }
    }

    /// Chunks are ready when their files are present; the game can start
    /// once the chunks up to the launch marker are.
    #[test]
    fn chunks_follow_the_folder() {
        let folder = folder();
        let package = Package::read(folder.path());
        assert_eq!(package.identifier, "0123ABCD00004000800000000000BEEF");
        assert_eq!(unsafe { package.availability(&chunk(1000)) }, Ok(READY));
        assert_eq!(
            unsafe { package.availability(&chunk(1001)) },
            Ok(UNAVAILABLE)
        );
        assert_eq!(
            unsafe { package.availability(&chunk(9)) },
            Err(INVALID_SELECTOR)
        );
        let english = Selector {
            kind: LANGUAGE,
            value: c"EN-us".as_ptr(),
        };
        assert_eq!(unsafe { package.availability(&english) }, Ok(UNAVAILABLE));
        let french = Selector {
            kind: LANGUAGE,
            value: c"fr-FR".as_ptr(),
        };
        assert_eq!(
            unsafe { package.availability(&french) },
            Err(INVALID_SELECTOR)
        );
        let tag = Selector {
            kind: TAG,
            value: c"story".as_ptr(),
        };
        assert_eq!(unsafe { package.availability(&tag) }, Ok(UNAVAILABLE));
        let progress = package.progress();
        assert_eq!((progress.installed, progress.launch), (100, 100));
        assert!(progress.launchable && !progress.completed);
        std::fs::create_dir(folder.path().join("data")).unwrap();
        std::fs::write(folder.path().join("data").join("more.pak"), [1_u8; 20]).unwrap();
        let package = Package::read(folder.path());
        assert!(package.progress().completed);
        assert_eq!(package.progress().total, 120);
    }

    /// Versions read major first.
    #[test]
    fn versions() {
        assert_eq!(version("1.0.2.1"), [1, 0, 2, 1]);
        assert_eq!(version("3"), [3, 0, 0, 0]);
    }
}
