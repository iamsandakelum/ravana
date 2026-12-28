//! The runtime library. The prepared game executable imports
//! [`rv_bootstrap`] and enters through it. The runtime first keeps address
//! space below
//! 4 GiB for the title's 32-bit requests, before the graphics driver and
//! its libraries can take it; then it finds the title's record and drives,
//! puts its fault handlers and hooks in place, maps and binds the title's
//! own libraries and its executable through the platform's table, writes
//! the changes the run asks for over the executable, attaches the
//! libraries and runs the executable's TLS callbacks, then calls its entry
//! point. Threads are told to the title's images as they start, by main's
//! rule, and as they end; the title's own exit detaches them. With
//! `RAVANA_WARM` set the process runs no title: it builds the pipelines of
//! the book `ravana warm` asks for and ends, spec 09 3.17.

mod allocator;
mod allotted;
mod audio;
mod bind;
mod blur;
mod book;
mod calibration;
mod camera;
mod caps;
mod changes;
mod cold;
mod combined;
mod constant_heap;
mod constants;
mod copy_back;
mod cpu;
mod crash;
mod die_key;
mod driver_threads;
mod effects;
mod exit;
mod exposure_cuts;
mod first_person;
mod frame_loop;
mod frame_watch;
mod game_clock;
mod glass;
mod graph;
mod graphics_pool;
mod heap;
mod image;
mod interface_movies;
mod intro;
mod join_wake;
mod keyboard;
mod levels;
mod libraries;
mod lock;
mod map;
mod menus;
mod mods;
mod notices;
mod output;
mod pad_effects;
mod pad_shown;
mod pager;
mod phases;
mod phone;
mod play_samples;
mod pools;
mod press_trigger;
mod private;
mod process_heaps;
mod rain_range;
mod ram;
mod rays;
mod record_pool;
mod recording;
mod records;
mod releases;
mod settings;
mod shape;
mod slots;
mod split;
mod stacks;
mod streamed;
mod structures;
mod stubs;
mod subscriptions;
mod tables;
mod text_entry;
mod threads;
mod title_jobs;
mod title_pace;
mod title_sync;
mod trees;
mod turn_limit;
mod unbuilt;
mod upscaler;
mod vehicle_pool;
mod video;
mod views;
mod waits;
mod watchdog;
mod weather;
mod world_freeze;

#[cfg(test)]
mod tests;

/// Where Ravana's own Rust allocations go, spec 02 3.10: mimalloc unless
/// `RAVANA_ALLOCATOR=system`, kept apart from the process heap the title
/// uses.
#[global_allocator]
static ALLOCATOR: allocator::Chosen = allocator::Chosen;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ravana_core::Console;
use ravana_core::logging::{Lines, LogOptions};
use ravana_core::relay;
use ravana_core::switches::Text;
use ravana_platform::files::drives::{self, Access};
use ravana_platform::process::{manifest, record};
use ravana_platform::{lifecycle, loader, window};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{ExitProcess, GetCurrentProcess, TerminateProcess};

use crate::image::LoadedImage;
use crate::libraries::Places;
use crate::notices::Attached;
use crate::stubs::Policy;

/// How long the launcher's relay is given to take the last lines before
/// the process ends.
const RELAY_DEADLINE: Duration = Duration::from_millis(500);

/// The exit code of a start that failed.
const FAILED: u32 = 1;

/// The console to imitate, by its key.
static CONSOLE: Text = Text::new("RAVANA_CONSOLE");

/// The game's build, the hash of its executable, as the launcher found it.
static BUILD: Text = Text::new("RAVANA_BUILD");

/// The pipelines of the book `ravana warm` asks this process to build.
static WARM: Text = Text::new("RAVANA_WARM");

/// Entry of the prepared game executable: runs the title and ends the
/// process with its exit code, a build instrumented for profile-guided
/// optimisation writing its path counts last.
#[unsafe(no_mangle)]
pub extern "system" fn rv_bootstrap() -> u32 {
    let code = bootstrap().unwrap_or_else(|message| {
        tracing::error!(target: "host", "the title cannot start: {message}");
        FAILED
    });
    ravana_core::pgo::finish();
    relay::flush(RELAY_DEADLINE);
    unsafe { ExitProcess(code) }
}

/// The runtime library's own notices from Windows: a thread's start or
/// end is told to the title's images.
#[unsafe(no_mangle)]
pub extern "system" fn DllMain(_module: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    notices::thread(reason);
    1
}

/// Ends a run that recorded the book once the book is recorded: the last
/// lines handed to the launcher, then the process ended with 0 at once,
/// the title told nothing, as nothing of it is kept.
fn end_recording() {
    recording::end();
    ravana_core::pgo::finish();
    relay::flush(RELAY_DEADLINE);
    let process = unsafe { GetCurrentProcess() };
    let _ = unsafe { TerminateProcess(process, 0) };
}

/// Starts logging to the file the launcher named, if any, and to the
/// launcher's live panel through the pipe it handed down, else to the
/// console, in colour when the launcher asks.
fn init_logging() {
    let start = Instant::now();
    let file = std::env::var_os("RAVANA_LOG_FILE").map(PathBuf::from);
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

/// Logs, once and only under the compatibility layer that runs Windows
/// programs on Linux, what the layer and the Linux under it tell of
/// themselves: the layer's version and build, the kernel, the memory map
/// limit, the synchronisation device, the fast cores, the power profile,
/// the processor's governor and preference, and NVIDIA's driver; any
/// function the runtime imports that the layer leaves unimplemented, as a
/// call of one ends the process; and the D3D12-to-Vulkan layer's settings
/// as the launcher left them.
fn tell_layer() {
    let Some(facts) = ravana_sys::layer::facts() else {
        return;
    };
    let stubs = ravana_sys::process::module_at(tell_layer as *const () as usize)
        .map_or_else(Vec::new, |(_, base)| {
            ravana_sys::library::unimplemented_imports(base)
        });
    if !stubs.is_empty() {
        tracing::warn!(target: "host", ?stubs, "the compatibility layer leaves these functions the runtime imports unimplemented; a call of one ends the process");
    }
    if let Some(names) = ravana_sys::layer::d3d12_names() {
        let read = |name: &Option<String>| {
            name.as_deref()
                .and_then(|name| std::env::var(name).ok())
                .unwrap_or_else(|| String::from("-"))
        };
        tracing::info!(target: "host", options = %read(&names.options), cache_folder = %read(&names.cache_folder), unused_extensions = %read(&names.unused_extensions), "the D3D12-to-Vulkan layer's settings");
    }
    tracing::info!(
        target: "host",
        version = facts.version.as_deref().unwrap_or("?"),
        build = facts.build.as_deref().unwrap_or("?"),
        system = facts.system.as_deref().unwrap_or("?"),
        release = facts.release.as_deref().unwrap_or("?"),
        map_count = ?facts.map_count,
        sync_device = facts.sync_device,
        fast_cores = facts.fast_cores.as_deref().unwrap_or("-"),
        profile = facts.profile.as_deref().unwrap_or("-"),
        governor = facts.governor.as_deref().unwrap_or("-"),
        preference = facts.preference.as_deref().unwrap_or("-"),
        nvidia = facts.nvidia.as_deref().unwrap_or("-"),
        "the game runs under the compatibility layer on Linux"
    );
}

/// The game folder and Ravana's home, as the launcher named them.
///
/// # Errors
///
/// A message when the launcher named either not.
fn folders() -> Result<(PathBuf, PathBuf), String> {
    let game = std::env::var_os("RAVANA_GAME_DIR")
        .map(PathBuf::from)
        .ok_or("RAVANA_GAME_DIR does not say where the game is")?;
    let home = std::env::var_os("RAVANA_HOME")
        .map(PathBuf::from)
        .ok_or("RAVANA_HOME does not say where Ravana's home is")?;
    Ok((game, home))
}

/// The console the launcher asked to imitate; a Series X unless it named
/// another.
fn console() -> Console {
    CONSOLE
        .get()
        .and_then(|key| key.parse::<Console>().ok())
        .unwrap_or_default()
}

/// The title's record from `MicrosoftGame.config` in `game`, its storage
/// folder made under `RAVANA_SAVES`, or else under the home's data folder,
/// its system settings file starting the renderer with its async compute
/// queue ([`settings::start`]).
///
/// # Errors
///
/// A message when the storage folder cannot be made.
fn title_record(game: &Path, home: &Path) -> Result<record::Record, String> {
    let text = libraries::find(game, "MicrosoftGame.config")
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let read = manifest::read(&text);
    let root = record::data_root(std::env::var_os("RAVANA_SAVES"), &home.join("data"));
    let storage = record::storage_folder(&root, read.title_id);
    std::fs::create_dir_all(&storage)
        .map_err(|error| format!("{} cannot be made: {error}", storage.display()))?;
    tracing::info!(target: "host", title = format_args!("{:08X}", read.title_id), storage = %storage.display(), "the title's record is read");
    settings::start::mend(&storage, game);
    Ok(record::Record {
        title_id: read.title_id,
        store_id: read.store_id,
        storage,
        quota: read.quota,
    })
}

/// Mounts the game folder as `G:`, read only, and a scratch folder of the
/// home's cache as `T:`.
///
/// # Errors
///
/// A message when the scratch folder cannot be made.
fn mount(game: &Path, home: &Path) -> Result<(), String> {
    drives::mount_at('G', game, Access::ReadOnly);
    let temp = home.join("cache").join("temp");
    ravana_core::guard::create_dir_guarded(&temp, Some(game))
        .map_err(|error| format!("{} cannot be made: {error}", temp.display()))?;
    drives::mount_at('T', &temp, Access::Writable);
    Ok(())
}

/// Puts the fault handlers in the order the plan gives (the write
/// tracking first, the instruction emulation next, the crash reporter
/// last) and the platform's hooks into the runtime.
fn install_handlers(home: &Path) {
    crash::install(home.join("logs").join("crashes.log"));
    cpu::install();
    ravana_watch::fault::install();
    ravana_sys::probe::install();
    loader::install(loader::Hooks {
        stop_thread_notices: |base| notices::quiet(base).unwrap_or(false),
        title_output: crash::title_output,
        crash_note: crash::note,
        crash: crash::unhandled,
        heap_give_back: || allocator::give_back(true),
    });
}

/// Tells the presenter and the input system of the title's window.
fn window_made(window: usize) {
    ravana_graphics::output::present::use_window(window);
    ravana_input::use_window(window);
}

/// The frame line's figures for a second of `frames` frames, each a frame
/// since the second before: the title's draws, from its draw calls, and
/// the calls dropped, with those dropped as their pipeline was still being
/// made.
#[expect(
    clippy::cast_precision_loss,
    reason = "draws and frames in a second are far below 2^52"
)]
fn figures(frames: u64) -> ravana_graphics::output::meter::Figures {
    static LAST: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
    let per_frame = |total: u64, last: &AtomicU64| {
        let since = total.saturating_sub(last.swap(total, Ordering::Relaxed));
        if frames == 0 {
            0.0
        } else {
            since as f64 / frames as f64
        }
    };
    let (draws, _) = ravana_graphics::list::state::called();
    let (_, dropped) = ravana_graphics::draw::run::counts();
    let being_made = ravana_graphics::pipeline::build_queue::dropped_being_made();
    ravana_graphics::output::meter::Figures {
        draws: per_frame(draws, &LAST[0]),
        dropped: (
            per_frame(dropped, &LAST[1]),
            per_frame(being_made, &LAST[2]),
        ),
        ..Default::default()
    }
}

/// What runs just before the process ends once the title is suspended:
/// the session's frame time lows are said and the play samples of the
/// whole run told, then the pipeline library is saved, and a build
/// instrumented for profile-guided optimisation writes its path counts.
fn end_of_run() {
    ravana_graphics::output::meter::say_lows();
    play_samples::finish();
    ravana_graphics::pipeline::build_queue::save_now();
    ravana_core::pgo::finish();
}

/// Tells the logo on the start screen of each press of A the title takes,
/// which leaves that screen.
fn left_start_screen(buttons: u32) {
    if buttons & ravana_input::pad::A != 0 {
        ravana_graphics::output::start_screen_left();
    }
}

/// Hands a press of Ravana's panel key F`number`, 1 to 4, to the panels.
fn panel_key(number: u8) {
    use ravana_graphics::output::overlay::{Key, pressed};
    let key = match number {
        1 => Key::Counter,
        2 => Key::Status,
        3 => Key::Extended,
        _ => Key::Menu,
    };
    pressed(key);
}

/// Gives Ravana's panels and menu their keys and the input's presses, the
/// panels the size the settings file sets, the menu the book of Ravana's
/// own settings, and the frames kept in a burst the presses' clock.
fn wire_panels() {
    ravana_input::on_panel_key(panel_key);
    ravana_graphics::output::capture::time_bursts_by(ravana_input::press::since_opened);
    let known = BUILD
        .get()
        .and_then(ravana_title::identity::identify)
        .is_some();
    ravana_graphics::output::overlay::menu::set_book(Box::new(book::Settings::new(known)));
    if let Some(size) = std::env::var_os("RAVANA_CONFIG")
        .and_then(|file| ravana_core::overlay::size_in(Path::new(&file)))
    {
        ravana_graphics::output::overlay::set_size(size);
    }
    ravana_input::on_menu(ravana_input::menu::Listener {
        open: ravana_graphics::output::overlay::menu_open,
        press: menu_press,
        texting: ravana_graphics::output::overlay::menu::texting,
    });
    text_entry::install();
}

/// Hands the settings menu a press the input made, by a pad when `by_pad`.
fn menu_press(press: ravana_input::menu::Press, by_pad: bool) {
    use ravana_graphics::output::overlay::menu::Press as Menu;
    use ravana_input::menu::Press as Input;
    let press = match press {
        Input::Up => Menu::Up,
        Input::Down => Menu::Down,
        Input::Left => Menu::Left,
        Input::Right => Menu::Right,
        Input::PageUp => Menu::PageUp,
        Input::PageDown => Menu::PageDown,
        Input::Home => Menu::Home,
        Input::End => Menu::End,
        Input::Accept => Menu::Accept,
        Input::Back => Menu::Back,
        Input::NextPage => Menu::NextPage,
        Input::PreviousPage => Menu::PreviousPage,
        Input::Erase => Menu::Erase,
        Input::Search => Menu::Search,
        Input::Letter(letter) => Menu::Letter(letter),
        Input::Typed(letter) => Menu::Typed(letter),
        Input::Point(x, y) => Menu::Point(x, y),
        Input::Click(x, y) => Menu::Click(x, y),
        Input::Wheel(turn) => Menu::Wheel(turn),
    };
    ravana_graphics::output::overlay::menu_press(press, by_pad);
}

/// The folder the prepared executable was started from, where the
/// launcher prepares the title's libraries too.
///
/// # Errors
///
/// A message when Windows does not say.
fn images_folder() -> Result<PathBuf, String> {
    let own = std::env::current_exe().map_err(|error| error.to_string())?;
    own.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| String::from("the prepared executable has no folder"))
}

/// Starts the title's executable `main` as its libraries were started,
/// then loads the player's mods from the folders under `home`, the last
/// step before the title's own code runs.
fn attach_main(main: Attached, home: &Path) {
    notices::process_attach(&main);
    notices::attached(main);
    mods::load(home);
}

/// The notice record of the executable `image`.
///
/// # Errors
///
/// A message when its TLS callbacks cannot be read.
fn executable(image: LoadedImage, boot: &ravana_loader::BootRecord) -> Result<Attached, String> {
    Ok(Attached {
        name: String::from("the executable"),
        base: image.base_address(),
        span: image.span(),
        dll: false,
        entry: None,
        callbacks: image.tls_callbacks(boot)?,
        static_tls: image.has_static_tls(),
        quiet: false,
    })
}

/// Rewrites the console's instructions in the title's executable `image`,
/// then puts Ravana's hooks into it, for the build it is: input, prompts,
/// the pager, streamed levels, heaps,
/// combined passes, rays, settings, render phases, the rain's height
/// range, structures, the pager's releases, the mouse's camera, map and
/// menus, the game's keyboard device, the reader of the game's camera for
/// frame generation, the weather a test asks for and the fixes of the
/// game's weather cycle, the readout of the shape the game draws for, the
/// interface movies' 16:9 box and lines, the check in front of the game's
/// unsubscribes, the size of its pool of draw records, its constant
/// heap's overflow, the lock held across its vehicle updates, the
/// scene kept behind glass seen from under water, the exposure kept
/// easing as the phone comes up, the saved HDR calibration held for the
/// renderer's listeners, the game's own skip of the depth of field and
/// heat haze left out and the trees' detail kept further out.
///
/// # Errors
///
/// A message when the pager's hooks cannot go in.
fn install_hooks(image: LoadedImage) -> Result<(), String> {
    cpu::rewrite(image);
    let base = image.base_address();
    ravana_input::install(base, BUILD.get());
    ravana_prompts::install(base, BUILD.get());
    pager::install(base, BUILD.get())?;
    levels::install(base, BUILD.get());
    heap::install(base, BUILD.get());
    combined::install(base, BUILD.get());
    constants::install(base, BUILD.get());
    rays::install(base, BUILD.get());
    blur::install(BUILD.get());
    settings::install(base, BUILD.get());
    phases::install(base, BUILD.get());
    rain_range::install(base, BUILD.get());
    weather::install(base, BUILD.get());
    weather::cycle::install(base, BUILD.get());
    structures::install(base, BUILD.get());
    releases::install(base, BUILD.get());
    streamed::install(base, BUILD.get());
    allotted::install(base, BUILD.get());
    tables::install(base, BUILD.get());
    waits::install(base, BUILD.get());
    unbuilt::install(base, BUILD.get());
    slots::install(base, BUILD.get());
    video::install(base, BUILD.get());
    die_key::install(base, BUILD.get());
    records::install(base, BUILD.get());
    title_pace::install(base, BUILD.get());
    title_sync::install(base, BUILD.get());
    copy_back::install(base, BUILD.get());
    camera::install(base, BUILD.get());
    map::install(base, BUILD.get());
    menus::install(base, BUILD.get());
    keyboard::install(base, BUILD.get());
    pad_effects::install(base, BUILD.get());
    first_person::install(base, BUILD.get());
    pools::install(base, BUILD.get());
    record_pool::install(base, BUILD.get());
    constant_heap::install(base, BUILD.get());
    vehicle_pool::install(base, BUILD.get());
    glass::install(base, BUILD.get());
    phone::install(base, BUILD.get());
    calibration::install(base, BUILD.get());
    effects::install(base, BUILD.get());
    trees::install(base, BUILD.get());
    join_wake::install(base, BUILD.get());
    title_jobs::install(base, BUILD.get());
    frame_watch::install(base, BUILD.get());
    turn_limit::install(base, BUILD.get());
    game_clock::install(base, BUILD.get());
    press_trigger::install();
    world_freeze::install(base, BUILD.get());
    views::install(base, BUILD.get());
    graph::install(base, BUILD.get());
    shape::install(base, BUILD.get());
    interface_movies::install(base, BUILD.get());
    subscriptions::install(base, BUILD.get());
    frame_loop::install(base, BUILD.get());
    Ok(())
}

/// Starts what watches the process's threads: the stack reports asked
/// for, the stall reports, the driver's background threads' placement and
/// the play samples asked for.
fn watch_threads() {
    stacks::schedule();
    stacks::report_stalls();
    driver_threads::schedule();
    play_samples::start();
}

/// Runs the title; its exit code.
///
/// # Errors
///
/// A message when the title's images cannot be read, mapped, bound or
/// started.
fn bootstrap() -> Result<u32, String> {
    init_logging();
    tell_layer();
    ram::start();
    ravana_core::pgo::start("runtime");
    ravana_graphics::pipeline::book::end_when_recorded(end_recording);
    recording::start();
    if let Some(spec) = WARM.get() {
        ravana_graphics::set_console(console());
        return Ok(ravana_graphics::pipeline::warm::run(spec));
    }
    ravana_watch::plan_placement();
    ravana_platform::kernel::placing::ready();
    ravana_platform::xmem::low::keep();
    ravana_graphics::list::upload::keep_room();
    if !std::arch::is_x86_feature_detected!("avx2") {
        return Err(String::from(
            "the game's code needs AVX2, which this processor does not have",
        ));
    }
    lifecycle::wait_for_the_one_replaced();
    let (game, home) = folders()?;
    ravana_graphics::aftermath::enable(&home, Some(&game));
    let console = console();
    ravana_platform::xmem::budget::set_console(console);
    ravana_graphics::set_console(console);
    if let Some(known) = BUILD.get().and_then(ravana_title::identity::identify) {
        ravana_graphics::set_build(known.version);
    }
    let (_, upscaling, frames) = ravana_graphics::effective::asked();
    ravana_graphics::upscale::start(&home, upscaling, frames);
    ravana_graphics::effective::start();
    let module = unsafe { GetModuleHandleW(None) }.map_err(|error| error.to_string())?;
    let image = LoadedImage::new(module.0.addr());
    let boot = image.boot_record()?;
    if boot.entry == 0 {
        return Err(String::from("the title's executable has no entry point"));
    }
    let own = std::env::current_exe().map_err(|error| error.to_string())?;
    let original = game.join(own.file_name().unwrap_or_default());
    record::note_main_image(image.base_address(), &original);
    record::set_record(title_record(&game, &home)?);
    mount(&game, &home)?;
    install_handlers(&home);
    lifecycle::watch_console();
    lifecycle::on_end(end_of_run);
    window::on_window(window_made);
    window::on_window_message(ravana_input::window_message);
    wire_panels();
    ravana_input::on_press(left_start_screen);
    ravana_input::before_reading(ravana_graphics::antilag::before_input);
    ravana_graphics::queue::set_output(ravana_graphics::output::present::show_present);
    ravana_graphics::output::meter::set_figures(figures);
    ravana_graphics::output::caption::set_setter(window::set_caption);
    ravana_watch::hooks::listen(ravana_graphics::draw::notices::told);
    ravana_graphics::descriptor::standin::set_by_switch();
    let places = Places {
        game: game.clone(),
        images: images_folder()?,
        policy: Policy::Trap,
    };
    tracing::info!(target: "host", base = format_args!("{:#x}", image.base_address()), "the title's executable is mapped; its libraries are next");
    let libraries = libraries::load(&places, image)?;
    let absent = libraries::missing(image)?;
    if !absent.is_empty() {
        return Err(format!(
            "{} lacks {}, which the title's executable needs; every file of the game's package belongs there",
            game.display(),
            absent.join(", ")
        ));
    }
    let report = bind::bind(image, boot.imports, &libraries::mapped(), places.policy)?;
    tracing::info!(target: "imports", ravana = report.ravana, pc = report.host, game = report.game, missing = report.missing, "the executable's imports are bound");
    install_hooks(image)?;
    output::apply(image, console);
    graphics_pool::apply(image.base_address(), BUILD.get(), console);
    upscaler::apply(image, console);
    changes::write_sites(image);
    changes::frame_rate(image);
    watchdog::quiet(image);
    private::schedule();
    audio::install();
    pad_shown::install();
    ravana_platform::xmem::budget::card_charge_from(ravana_graphics::video::card_charge);
    let paced = ravana_platform::process::pace::pace();
    tracing::info!(target: "host", ?paced, "the process's pace");
    libraries::hook_late_loads(places);
    watch_threads();
    exit::register();
    ravana_platform::kernel::placing::started();
    for library in libraries {
        if !notices::process_attach(&library) {
            return Err(format!("{} refused to start", library.name));
        }
        notices::attached(library);
    }
    attach_main(executable(image, &boot)?, &home);
    tracing::info!(target: "host", "the title starts");
    let entry = image.address(boot.entry);
    let start = unsafe { std::mem::transmute::<usize, unsafe extern "system" fn() -> u32>(entry) };
    Ok(unsafe { start() })
}
