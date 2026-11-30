//! Which threads the game is told of as they start. On the console only
//! the title's own threads run in its process; on the PC the graphics
//! driver, Windows and Ravana start threads of their own, some while the
//! game is still starting, and the game's thread-start code is not meant to
//! run on them. So a thread's start is told to the game and its libraries
//! only when its start routine lies in the game's image or one of its
//! libraries'. The game builds a thread's thread-local data on first use
//! where its start was not told, so a thread of Ravana's that runs a game
//! callback later gets it then. Every thread's end is told, as Windows tells
//! every module, so destructors of thread-local data made on first use run.

use std::ffi::c_void;
use std::ops::Range;
use std::sync::OnceLock;

use windows::Wdk::System::Threading::{NtQueryInformationThread, ThreadQuerySetWin32StartAddress};
use windows::Win32::System::Threading::GetCurrentThread;

/// The addresses of the game's image and its libraries' images.
static IMAGES: OnceLock<Vec<Range<usize>>> = OnceLock::new();

/// Names `images`, the addresses of the game's image and its libraries',
/// whose threads are told of as they start. Only the first call counts.
pub(crate) fn know(images: Vec<Range<usize>>) {
    let _ = IMAGES.set(images);
}

/// Whether the calling thread's start is told to the game: the game or one
/// of its libraries started it.
pub(crate) fn started_by_game() -> bool {
    IMAGES.get().is_some_and(|images| started_in(images))
}

/// Whether the calling thread's start routine lies in one of `images`.
fn started_in(images: &[Range<usize>]) -> bool {
    start_routine().is_some_and(|start| images.iter().any(|image| image.contains(&start)))
}

/// The calling thread's start routine, as it was given to `CreateThread`.
fn start_routine() -> Option<usize> {
    let mut start = 0_usize;
    let length = u32::try_from(size_of::<usize>()).ok()?;
    let thread = unsafe { GetCurrentThread() };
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

#[cfg(test)]
mod tests {
    use super::{start_routine, started_in};
    use crate::image::LoadedImage;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;

    /// A thread this program starts has its start routine in the program's
    /// image, and in no other range.
    #[test]
    fn knows_where_a_thread_started() {
        let module = unsafe { GetModuleHandleW(None) }.unwrap();
        let image = LoadedImage::new(module.0.cast::<u8>().cast_const()).span();
        let (own, elsewhere, start) = std::thread::spawn(move || {
            (
                started_in(std::slice::from_ref(&image)),
                started_in(&[0..0x1000, 0x1_0000..0x2_0000]),
                start_routine(),
            )
        })
        .join()
        .unwrap();
        assert!(start.is_some());
        assert!(own);
        assert!(!elsewhere);
    }
}
