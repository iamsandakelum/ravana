//! Telling the title's images of the process and its threads. The
//! prepared images have neither an entry point nor TLS callbacks Windows
//! knows of, so Ravana calls them: when an image is attached, when a
//! thread starts or ends, and when the image or the process goes. On the
//! console only the title's own threads run in its process; on the PC the
//! graphics driver, Windows and Ravana start threads of their own, and the
//! title's thread-start code is not meant for them. So a thread's start is
//! told only when its start routine lies in a title image, while every
//! thread's end is told, as Windows tells every module, so the destructors
//! of thread-local data made on first use run. From main's `threads.rs`
//! and `library.rs`.

use std::ffi::c_void;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_platform::process::record;
use windows::Wdk::System::Threading::{NtQueryInformationThread, ThreadQuerySetWin32StartAddress};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::GetCurrentThread;

use crate::image::LoadedImage;

/// `DLL_PROCESS_DETACH`.
pub(crate) const PROCESS_DETACH: u32 = 0;

/// `DLL_PROCESS_ATTACH`.
pub(crate) const PROCESS_ATTACH: u32 = 1;

/// `DLL_THREAD_ATTACH`.
pub(crate) const THREAD_ATTACH: u32 = 2;

/// `DLL_THREAD_DETACH`.
pub(crate) const THREAD_DETACH: u32 = 3;

/// A TLS callback or a DLL's entry point: module, reason, reserved.
type Entry = unsafe extern "system" fn(*mut c_void, u32, *mut c_void) -> i32;

/// A title image as notices see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Attached {
    /// Its lowercase file name.
    pub(crate) name: String,
    /// Where it is mapped.
    pub(crate) base: usize,
    /// The addresses it spans.
    pub(crate) span: Range<usize>,
    /// Whether the original image is a DLL.
    pub(crate) dll: bool,
    /// Its entry point, for a DLL that has one.
    pub(crate) entry: Option<usize>,
    /// Its TLS callbacks.
    pub(crate) callbacks: Vec<usize>,
    /// Whether it has static TLS, which keeps its thread notices on.
    pub(crate) static_tls: bool,
    /// Whether the title turned its entry point's thread notices off.
    pub(crate) quiet: bool,
}

/// The attached images, in initialisation order.
static ATTACHED: Mutex<Vec<Attached>> = Mutex::new(Vec::new());

/// Whether the process is ending: no more thread notices.
static EXITING: AtomicBool = AtomicBool::new(false);

/// Title images that turned their thread notices off while they started,
/// before they were attached.
static QUIET_AT_START: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Calls `address`, an entry point or TLS callback of the image at `base`,
/// with `reason` and `reserved`; whether it answered other than 0.
///
/// # Safety
///
/// `address` must be an entry point or TLS callback of that image, bound.
unsafe fn call(address: usize, base: usize, reason: u32, reserved: usize) -> bool {
    let entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
    let module = std::ptr::with_exposed_provenance_mut(base);
    let reserved = std::ptr::with_exposed_provenance_mut(reserved);
    unsafe { entry(module, reason, reserved) != 0 }
}

/// Tells `image` of `reason` with `reserved`: its TLS callbacks, then its
/// entry point, unless this is a thread notice and the image is quiet.
fn tell(image: &Attached, reason: u32, reserved: usize) -> bool {
    for &callback in &image.callbacks {
        unsafe { call(callback, image.base, reason, reserved) };
    }
    let thread = reason == THREAD_ATTACH || reason == THREAD_DETACH;
    match image.entry {
        Some(entry) if !(thread && image.quiet) => unsafe {
            call(entry, image.base, reason, reserved)
        },
        _ => true,
    }
}

/// Tells `image` the process attaches it; whether its entry point agreed.
/// It hears of threads only once it is [`attached`].
pub(crate) fn process_attach(image: &Attached) -> bool {
    tell(image, PROCESS_ATTACH, 0)
}

/// Adds `image` at the end of the attached list, quiet if it asked to be
/// while it started.
pub(crate) fn attached(mut image: Attached) {
    let mut asked = QUIET_AT_START
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(at) = asked.iter().position(|&base| base == image.base) {
        asked.remove(at);
        image.quiet = true;
    }
    drop(asked);
    ATTACHED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(image);
}

/// Takes the image at `base` out of the attached list, if it is there.
pub(crate) fn forget(base: usize) -> Option<Attached> {
    let mut list = ATTACHED.lock().unwrap_or_else(PoisonError::into_inner);
    let at = list.iter().position(|image| image.base == base)?;
    Some(list.remove(at))
}

/// Tells `image` the process detaches it, with `reserved` 1 when the
/// process ends and 0 when the image alone goes.
pub(crate) fn process_detach(image: &Attached, reserved: usize) {
    tell(image, PROCESS_DETACH, reserved);
}

/// Takes every attached image out of the list, last attached first, and
/// stops thread notices: the process is ending.
pub(crate) fn take_all_for_exit() -> Vec<Attached> {
    EXITING.store(true, Ordering::SeqCst);
    let mut list = std::mem::take(&mut *ATTACHED.lock().unwrap_or_else(PoisonError::into_inner));
    list.reverse();
    list
}

/// `DisableThreadLibraryCalls` for the title image at `base`: refused for
/// an image with static TLS, as Windows refuses it, else its entry point
/// hears of no more threads, from now on or, while it is still starting,
/// from when it is attached.
///
/// # Errors
///
/// A message when no title image is mapped at `base`.
pub(crate) fn quiet(base: usize) -> Result<bool, &'static str> {
    let mut list = ATTACHED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(image) = list.iter_mut().find(|image| image.base == base) {
        if image.static_tls {
            return Ok(false);
        }
        image.quiet = true;
        return Ok(true);
    }
    drop(list);
    if !record::is_image(base) {
        return Err("no title image is mapped there");
    }
    if LoadedImage::new(base).has_static_tls() {
        return Ok(false);
    }
    QUIET_AT_START
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(base);
    Ok(true)
}

/// The start routine of `thread`, as it was handed to `CreateThread`.
pub(crate) fn start_routine_of(thread: HANDLE) -> Option<usize> {
    let mut start = 0_usize;
    let length = u32::try_from(size_of::<usize>()).ok()?;
    let status = unsafe {
        NtQueryInformationThread(
            thread,
            ThreadQuerySetWin32StartAddress,
            (&raw mut start).cast::<c_void>(),
            length,
            std::ptr::null_mut(),
        )
    };
    status.is_ok().then_some(start)
}

/// Whether the calling thread's start routine lies in one of `images`.
fn started_in(images: &[Attached]) -> bool {
    start_routine_of(unsafe { GetCurrentThread() })
        .is_some_and(|start| images.iter().any(|image| image.span.contains(&start)))
}

/// A thread's start (`DLL_THREAD_ATTACH`) or end (`DLL_THREAD_DETACH`) as
/// Windows tells the runtime library: a start goes to the attached images
/// in initialisation order when one of them started the thread, which is
/// placed first as one of the game's (`ravana_platform::kernel::placing`);
/// an end goes to all of them, in reverse, and the thread is no longer one
/// of the game's.
pub(crate) fn thread(reason: u32) {
    if EXITING.load(Ordering::SeqCst) || (reason != THREAD_ATTACH && reason != THREAD_DETACH) {
        return;
    }
    let images = ATTACHED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if images.is_empty() {
        return;
    }
    if reason == THREAD_ATTACH {
        if started_in(&images) {
            ravana_platform::kernel::placing::started();
            for image in &images {
                tell(image, reason, 0);
            }
        }
    } else {
        ravana_platform::kernel::placing::ended();
        for image in images.iter().rev() {
            tell(image, reason, 0);
        }
    }
}
