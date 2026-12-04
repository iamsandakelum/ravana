//! Ravana's runtime library. The prepared game executable imports
//! [`rv_bootstrap`] and enters through it: the runtime binds the game's
//! original imports, runs its TLS callbacks and then calls its real entry
//! point. Threads the game or its libraries start are told to them as they
//! start, and every thread as it ends.

mod bind;
mod cpu;
mod crash;
mod image;
mod library;
mod output;
mod stacks;
mod stubs;
mod threads;
mod watchdog;

use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ravana_core::logging::{Lines, LogOptions};
use ravana_core::relay;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemServices::{
    DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH, DLL_THREAD_ATTACH, DLL_THREAD_DETACH,
};
use windows::Win32::System::Threading::ExitProcess;

use crate::image::LoadedImage;

/// A TLS callback of the game's executable.
type TlsCallback = unsafe extern "system" fn(*mut c_void, u32, *mut c_void);

/// The game's TLS callbacks, once bootstrap has bound its imports.
static TLS_CALLBACKS: OnceLock<(usize, Vec<usize>)> = OnceLock::new();

/// How long the launcher's relay is given to take the last events before
/// the process ends.
const RELAY_DEADLINE: Duration = Duration::from_millis(500);

/// Entry of the prepared game executable: binds its imports, runs its TLS
/// callbacks and calls its original entry point, then ends the process with
/// the game's exit code.
#[unsafe(no_mangle)]
pub extern "system" fn rv_bootstrap() -> u32 {
    let code = match bootstrap() {
        Ok(code) => code,
        Err(message) => {
            tracing::error!("bootstrap failed: {message}");
            1
        }
    };
    relay::flush(RELAY_DEADLINE);
    unsafe { ExitProcess(code) }
}

/// Runs the game. Returns its exit code.
///
/// # Errors
///
/// Returns a message when the game's image cannot be read or bound.
fn bootstrap() -> Result<u32, String> {
    init_logging();
    let console = std::env::var("RAVANA_CONSOLE")
        .ok()
        .and_then(|key| key.parse::<ravana_core::Console>().ok())
        .unwrap_or_default();
    ravana_hle::configure(console);
    ravana_hle::on_graphics_memory(ravana_gpu::memory_event);
    ravana_input::on_press(left_start_screen);
    ravana_gpu::configure(console);
    if let Ok(spec) = std::env::var("RAVANA_WARM") {
        return Ok(ravana_gpu::warm(&spec));
    }
    let (alloc, free) = ravana_hle::game_allocator();
    ravana_gpu::use_allocator(alloc, free);
    ravana_gpu::use_game_memory(ravana_hle::memory_held);
    ravana_hle::on_window(window_made);
    ravana_gpu::on_rate(ravana_hle::show_rate);
    ravana_hle::on_window_message(ravana_input::window_message);
    tracing::info!(console = console.name(), "runtime started");
    mount_drives();
    crash::install();
    cpu::install();
    ravana_sys::probe::install();
    run_ahead();
    stacks::schedule();
    let module = unsafe { GetModuleHandleW(None) }.map_err(|error| error.to_string())?;
    let image = LoadedImage::new(module.0.cast::<u8>().cast_const());
    let boot = image.boot_record()?;
    tracing::info!(
        base = format_args!("{:#x}", image.base_address()),
        entry = format_args!("{:#x}", boot.entry),
        "the game's executable is mapped; binding imports"
    );
    let libraries = library::load(image, boot.imports)?;
    let report = bind::bind_imports(image, boot.imports, &libraries)?;
    stubs::seal()?;
    let build = std::env::var("RAVANA_BUILD").ok();
    ravana_input::install(image.base_address(), build.as_deref());
    ravana_prompts::install(image.base_address(), build.as_deref());
    tracing::info!(
        ravana = report.ravana,
        libraries = report.libraries,
        host = report.host,
        stubbed = report.stubbed,
        "imports bound; running TLS callbacks"
    );
    library::start();
    output::apply(image, console);
    watchdog::quiet(image);
    threads::know(
        std::iter::once(image.span())
            .chain(library::spans())
            .collect(),
    );
    let callbacks = image.tls_callbacks(&boot)?;
    let _ = TLS_CALLBACKS.set((image.base_address(), callbacks.clone()));
    run_tls_callbacks(image.base_address(), &callbacks, DLL_PROCESS_ATTACH);
    tracing::info!("entering the game");
    let entry = image.address(boot.entry);
    Ok(call_entry(entry))
}

/// Tells the logo on the start screen of each press of A the game takes,
/// which leaves that screen. Y would pick an account on the console; with
/// one offline user the screen stays, and so does the logo.
fn left_start_screen(buttons: u32) {
    if buttons & ravana_input::pad::A != 0 {
        ravana_gpu::start_screen_left();
    }
}

/// Gives the game's window Ravana's icon, filed in the prepared
/// executable, and tells whoever presents frames and the input system of
/// it.
fn window_made(window: usize) {
    let _ = ravana_sys::window::set_icon(window, ravana_loader::ICON_GROUP);
    ravana_gpu::use_window(window);
    ravana_input::use_window(window);
}

/// Puts the process ahead of ordinary programs before the game's first
/// thread: above normal priority, never slowed by Windows while its window
/// is behind another, and timers of one millisecond. A busy program at
/// normal priority otherwise starves the game's streaming thread, and its
/// short waits round up to ticks of 15.6 ms.
fn run_ahead() {
    let above = ravana_sys::process::run_above_normal().is_ok();
    let full_speed = ravana_sys::process::keep_full_speed().is_ok();
    let timers = ravana_sys::process::fine_timers();
    tracing::info!(
        above_normal = above,
        full_speed,
        one_ms_timers = timers,
        "the game runs ahead of other programs"
    );
}

/// Maps the console's drives: `G:` to the game folder the launcher named and
/// `T:` to a temporary folder in Ravana's home, where saves and local
/// storage also go, under `data`. The log says where the launcher found the
/// game folder.
fn mount_drives() {
    let game = std::env::var_os("RAVANA_GAME_DIR").map(std::path::PathBuf::from);
    let home = std::env::var_os("RAVANA_HOME").map(std::path::PathBuf::from);
    let (Some(game), Some(home)) = (game, home) else {
        tracing::warn!(
            "the launcher named no game folder or home; drives G: and T: are not mapped"
        );
        return;
    };
    let from = std::env::var("RAVANA_GAME_FROM").unwrap_or_else(|_| String::from("not said"));
    tracing::info!(target: "files", folder = %game.display(), from = %from, "the game folder");
    let temp = home.join("cache").join("temp");
    if let Err(error) = ravana_core::guard::create_dir_guarded(&temp, Some(&game)) {
        tracing::warn!(%error, "no temporary folder for drive T:");
    }
    ravana_hle::mount(&game, &temp, &home.join("data"));
}

/// Starts logging to the file the launcher named, if any, and to the
/// launcher's live panel through the pipe it handed down, else to the
/// console, in colour when the launcher asks.
fn init_logging() {
    let start = Instant::now();
    let file = std::env::var_os("RAVANA_LOG_FILE").map(std::path::PathBuf::from);
    let lines = match std::env::var(relay::ENV) {
        Ok(value) => value
            .parse()
            .ok()
            .and_then(ravana_sys::process::inherited_pipe)
            .and_then(|pipe| relay::start(pipe, start))
            .map_or(Lines::Nowhere, Lines::Relay),
        Err(_) => Lines::Console,
    };
    let _ = ravana_core::logging::init(&LogOptions {
        default_filter: "info",
        file: file.as_deref(),
        lines,
        colour: ravana_core::logging::colour_asked(),
        start,
    });
}

/// Calls every TLS callback at the addresses in `callbacks` with `reason`.
///
/// # Safety
///
/// The addresses must be TLS callbacks of the image at `base`, which must be
/// fully bound.
fn run_tls_callbacks(base: usize, callbacks: &[usize], reason: u32) {
    for &address in callbacks {
        let callback: TlsCallback = unsafe { std::mem::transmute::<usize, TlsCallback>(address) };
        unsafe { callback(base as *mut c_void, reason, std::ptr::null_mut()) };
    }
}

/// Calls the game's original entry point and returns its exit code.
///
/// # Safety
///
/// `entry` must be the bound game's entry point.
fn call_entry(entry: usize) -> u32 {
    let start: unsafe extern "system" fn() -> u32 =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn() -> u32>(entry) };
    unsafe { start() }
}

/// Forwards thread notices to the game's libraries and TLS callbacks, which
/// the prepared images detached from the operating system's loader: a
/// thread's start when the game or one of its libraries started it, and
/// every thread's end.
#[unsafe(no_mangle)]
pub extern "system" fn DllMain(_module: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_DETACH {
        ravana_gpu::release_waits();
    }
    let told = match reason {
        DLL_THREAD_ATTACH => threads::started_by_game(),
        DLL_THREAD_DETACH => true,
        _ => false,
    };
    if told && let Some((base, callbacks)) = TLS_CALLBACKS.get() {
        library::thread_notice(reason);
        run_tls_callbacks(*base, callbacks, reason);
    }
    1
}
