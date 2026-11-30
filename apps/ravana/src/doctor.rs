//! `ravana doctor`: read-only checks of the PC and the game dump.

use std::fmt::Write as _;
use std::path::Path;

use ravana_core::Config;
use ravana_d3d::D3dResult;
use ravana_d3d::probe::{self, Adapter, Capabilities, Vendor};
use ravana_formats::bcpack::{TABLES_FILE, TABLES_SHA256};
use ravana_sys::cpu::{self, Extension};
use ravana_sys::power::{self, PowerSource};
use ravana_sys::{memory, os, registry};
use ravana_title::dump::TITLE_ID;
use ravana_title::{identity, manifest};
use sha2::{Digest, Sha256};

use crate::report::{Report, Section, Status};
use crate::units::gib;

/// The lowest shader model the translated shaders need, as `(major, minor)`.
const MIN_SHADER_MODEL: (u8, u8) = (6, 7);

/// The first Windows 11 build.
const WINDOWS_11_FIRST_BUILD: u32 = 22_000;

/// The registry key holding the hardware-accelerated GPU scheduling switch.
const GRAPHICS_DRIVERS_KEY: &str = r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers";

/// The process memory Ravana budgets for the title and itself together.
const RAM_BUDGET: u64 = 12 << 30;

/// Installed memory below which a warning is given: what Windows reports
/// of a 32 GB machine, after the hardware's own reservations.
const RAM_COMFORTABLE: u64 = 30 << 30;

/// Installed memory below which the game and Windows do not fit together:
/// what Windows reports of a 24 GB machine. The game uses about 14 GB on
/// Ravana today.
const RAM_MINIMUM: u64 = 22 << 30;

/// The mesh shader tier value of tier 1.
const MESH_SHADER_TIER_1: i32 = 10;

/// The resource binding tier that allows directly indexed descriptor heaps.
const RESOURCE_BINDING_TIER_3: i32 = 3;

/// Runs every check and returns the report.
pub(crate) fn run(config: &Config) -> Report {
    let mut report = Report::default();
    let adapters = probe::adapters();
    system(report.section("System"));
    graphics(report.section("Graphics"), &adapters);
    displays(report.section("Displays"), &adapters);
    game(report.section("Game dump"), config);
    home(report.section("Ravana home"), config);
    report
}

/// Windows, the processor, memory and power.
fn system(section: &mut Section) {
    let version = os::version();
    let status = if version.build >= WINDOWS_11_FIRST_BUILD {
        Status::Pass
    } else {
        Status::Warn
    };
    section.add(
        status,
        "Windows",
        format!(
            "{} {} (build {}.{})",
            version.product, version.display_version, version.build, version.revision
        ),
    );
    processor(section);
    extensions(section);
    memory_status(section);
    power_source(section);
    sound(section);
}

/// The processor's name and core layout.
fn processor(section: &mut Section) {
    let name = cpu::brand().unwrap_or_else(|| String::from("unknown processor"));
    match cpu::core_layout() {
        Ok(layout) if layout.is_hybrid() => section.add(
            Status::Info,
            "Processor",
            format!(
                "{name}: {} logical processors, {} on performance cores and {} on efficiency \
                 cores; the title's hot threads are kept on performance cores",
                layout.logical, layout.performance, layout.efficiency
            ),
        ),
        Ok(layout) => section.add(
            Status::Info,
            "Processor",
            format!("{name}: {} logical processors", layout.logical),
        ),
        Err(error) => section.add(
            Status::Warn,
            "Processor",
            format!("{name}: core layout unknown ({error})"),
        ),
    }
}

/// The instruction-set extensions console code needs, and the AMD-only ones.
fn extensions(section: &mut Section) {
    let names = |list: &[Extension]| {
        list.iter()
            .map(|extension| extension.name())
            .collect::<Vec<_>>()
    };
    let missing: Vec<Extension> = Extension::REQUIRED
        .into_iter()
        .filter(|extension| !extension.is_supported())
        .collect();
    if missing.is_empty() {
        section.add(
            Status::Pass,
            "Required instructions",
            names(&Extension::REQUIRED).join(", "),
        );
    } else {
        section.add(
            Status::Fail,
            "Required instructions",
            format!("missing {}", names(&missing).join(", ")),
        );
    }
    let absent: Vec<Extension> = Extension::AMD_ONLY
        .into_iter()
        .filter(|extension| !extension.is_supported())
        .collect();
    let detail = if absent.is_empty() {
        String::from("all present; nothing to patch")
    } else {
        format!(
            "{} absent; Ravana patches each such instruction once, where it first faults",
            names(&absent).join(", ")
        )
    };
    section.add(Status::Info, "AMD-only instructions", detail);
}

/// Installed memory and commit headroom against Ravana's budget.
fn memory_status(section: &mut Section) {
    let figures = match memory::status() {
        Ok(figures) => figures,
        Err(error) => {
            section.add(Status::Warn, "Memory", error.to_string());
            return;
        }
    };
    let status = match figures.total_physical {
        total if total >= RAM_COMFORTABLE => Status::Pass,
        total if total >= RAM_MINIMUM => Status::Warn,
        _ => Status::Fail,
    };
    section.add(
        status,
        "Memory",
        format!(
            "{} installed, {} available; Ravana's budget is {} for the title and itself",
            gib(figures.total_physical),
            gib(figures.available_physical),
            gib(RAM_BUDGET)
        ),
    );
    let status = if figures.commit_available >= RAM_BUDGET {
        Status::Pass
    } else {
        Status::Warn
    };
    section.add(
        status,
        "Commit",
        format!(
            "{} limit, {} available",
            gib(figures.commit_limit),
            gib(figures.commit_available)
        ),
    );
}

/// Mains or battery: a laptop on battery throttles the processor and GPU.
fn power_source(section: &mut Section) {
    match power::source() {
        PowerSource::Mains => section.add(Status::Pass, "Power", "on mains power"),
        PowerSource::Battery => section.add(
            Status::Warn,
            "Power",
            "on battery: the processor and GPU are throttled; plug in for full performance",
        ),
        PowerSource::Unknown => section.add(Status::Info, "Power", "power source unknown"),
    }
}

/// The playback device the game's sound goes to: without one the game
/// waits for ever at its story load.
fn sound(section: &mut Section) {
    match ravana_sys::audio::default_playback() {
        Ok(Some(name)) if !name.is_empty() => {
            section.add(Status::Pass, "Sound", format!("plays through {name}"));
        }
        Ok(Some(_)) => section.add(Status::Pass, "Sound", "a playback device is on"),
        Ok(None) => section.add(
            Status::Fail,
            "Sound",
            "no playback device: the game stops at its story load without one; turn one on in Windows' Sound settings (a virtual one will do)",
        ),
        Err(error) => section.add(
            Status::Info,
            "Sound",
            format!("Windows could not say which device plays: {error}"),
        ),
    }
}

/// The adapters and what the preferred one supports.
fn graphics(section: &mut Section, adapters: &D3dResult<Vec<Adapter>>) {
    let adapters = match adapters {
        Ok(adapters) => adapters,
        Err(error) => {
            section.add(Status::Fail, "Adapters", error.to_string());
            return;
        }
    };
    for adapter in adapters {
        section.add(
            Status::Info,
            format!("Adapter {}", adapter.preference),
            describe(adapter),
        );
    }
    match preferred(adapters) {
        Some((adapter, capabilities)) => device(section, adapter, capabilities),
        None => section.add(
            Status::Fail,
            "Direct3D 12 device",
            "no hardware adapter can create a feature level 12.0 device",
        ),
    }
    scheduling(section);
}

/// One line describing an adapter.
fn describe(adapter: &Adapter) -> String {
    let mut text = format!(
        "{} ({}), {} video memory",
        adapter.name,
        adapter.vendor,
        gib(adapter.dedicated_video_memory)
    );
    if let Some(driver) = adapter.driver {
        let _ = write!(text, ", driver {driver}");
        if adapter.vendor == Vendor::Nvidia {
            let _ = write!(text, " (release {})", driver.nvidia_release());
        }
    }
    if adapter.software {
        text.push_str(", software");
    }
    text
}

/// The first adapter in high-performance order that created a device.
fn preferred(adapters: &[Adapter]) -> Option<(&Adapter, &Capabilities)> {
    adapters.iter().find_map(|adapter| {
        adapter
            .capabilities
            .as_ref()
            .map(|capabilities| (adapter, capabilities))
    })
}

/// The preferred adapter's capabilities against Ravana's needs.
fn device(section: &mut Section, adapter: &Adapter, capabilities: &Capabilities) {
    let vendor_status = if adapter.vendor == Vendor::Nvidia {
        Status::Pass
    } else {
        Status::Warn
    };
    section.add(vendor_status, "Render adapter", adapter.name.clone());
    let (major, minor) = capabilities.shader_model;
    section.add(
        pass_or(capabilities.shader_model >= MIN_SHADER_MODEL, Status::Fail),
        "Shader model",
        format!("{major}.{minor} (translated shaders need 6.7)"),
    );
    section.add(
        pass_or(
            capabilities.mesh_shader_tier >= MESH_SHADER_TIER_1,
            Status::Fail,
        ),
        "Mesh shaders",
        format!(
            "tier value {} (the world is drawn with mesh shaders)",
            capabilities.mesh_shader_tier
        ),
    );
    section.add(
        pass_or(
            capabilities.resource_binding_tier >= RESOURCE_BINDING_TIER_3,
            Status::Fail,
        ),
        "Resource binding",
        format!(
            "tier {} (directly indexed descriptor heaps need 3)",
            capabilities.resource_binding_tier
        ),
    );
    section.add(
        Status::Info,
        "Wave size",
        format!(
            "{}-{} lanes; console programs written for 64 lanes are lowered",
            capabilities.wave_lanes_min, capabilities.wave_lanes_max
        ),
    );
    memory_paths(section, adapter, capabilities);
}

/// The capabilities Ravana's unified-memory design rests on.
fn memory_paths(section: &mut Section, adapter: &Adapter, capabilities: &Capabilities) {
    section.add(
        pass_or(capabilities.existing_heap_from_file_mapping, Status::Fail),
        "Heaps over file mappings",
        "the title's graphics memory is opened as GPU heaps in place (ID3D12Device3)",
    );
    section.add(
        pass_or(capabilities.existing_heap_from_address_range, Status::Warn),
        "Heaps over address ranges",
        "finer-grained in-place heaps (ID3D12Device13)",
    );
    section.add(
        pass_or(capabilities.gpu_upload_heap, Status::Warn),
        "Resizable BAR",
        if capabilities.gpu_upload_heap {
            "usable: the CPU writes video memory directly (GPU upload heaps)"
        } else {
            "not usable by Direct3D: enable Resizable BAR in the firmware for faster uploads"
        },
    );
    section.add(
        pass_or(capabilities.enhanced_barriers, Status::Warn),
        "Enhanced barriers",
        if capabilities.enhanced_barriers {
            "supported"
        } else {
            "not supported"
        },
    );
    if let Some(budget) = adapter.local_budget {
        section.add(
            Status::Info,
            "Video memory budget",
            format!(
                "{} of {} granted to this process (Ravana keeps the title within it)",
                gib(budget),
                gib(adapter.dedicated_video_memory)
            ),
        );
    }
}

/// Hardware-accelerated GPU scheduling, which frame generation needs.
fn scheduling(section: &mut Section) {
    match registry::read_dword(GRAPHICS_DRIVERS_KEY, "HwSchMode") {
        Some(2) => section.add(
            Status::Pass,
            "GPU scheduling",
            "hardware-accelerated scheduling on",
        ),
        Some(1) => section.add(
            Status::Warn,
            "GPU scheduling",
            "hardware-accelerated scheduling off; optional DLSS frame generation needs it",
        ),
        _ => section.add(
            Status::Info,
            "GPU scheduling",
            "not set explicitly; Windows' default for this driver applies",
        ),
    }
}

/// Which adapters drive the displays, and what that means for the MUX.
fn displays(section: &mut Section, adapters: &D3dResult<Vec<Adapter>>) {
    let Ok(adapters) = adapters else {
        return;
    };
    for adapter in adapters.iter().filter(|adapter| !adapter.software) {
        for output in &adapter.outputs {
            section.add(
                Status::Info,
                output.device_name.clone(),
                format!(
                    "{}x{} driven by {}",
                    output.width, output.height, adapter.name
                ),
            );
        }
    }
    let Some((discrete, _)) = preferred(adapters) else {
        return;
    };
    if discrete
        .outputs
        .iter()
        .any(|output| output.attached_to_desktop)
    {
        section.add(
            Status::Pass,
            "Display path",
            format!(
                "{} drives a display directly (MUX on the discrete GPU)",
                discrete.name
            ),
        );
    } else {
        section.add(
            Status::Info,
            "Display path",
            format!(
                "hybrid mode: the panel is driven through another adapter; Ravana's true \
                 fullscreen lets Advanced Optimus switch the MUX to {}",
                discrete.name
            ),
        );
    }
}

/// The game folder and where it came from, its manifest and the identity of
/// its executable.
fn game(section: &mut Section, config: &Config) {
    let Some(directory) = config.game_dir.as_deref() else {
        section.add(
            Status::Warn,
            "Game folder",
            "none found: put ravana.exe in the game's folder, or name the folder with \
             --game-dir, RAVANA_GAME_DIR, or [paths] game_dir in ravana.toml",
        );
        return;
    };
    let from = crate::locate::origin(config);
    if !directory.is_dir() {
        section.add(
            Status::Fail,
            "Game folder",
            format!("{} ({from}) does not exist", directory.display()),
        );
        return;
    }
    section.add(
        Status::Info,
        "Game folder",
        format!(
            "{} ({from}; read-only: Ravana never writes here)",
            directory.display()
        ),
    );
    match manifest::read(directory) {
        Ok(found) => {
            let status = pass_or(found.title_id.eq_ignore_ascii_case(TITLE_ID), Status::Fail);
            section.add(
                status,
                "Title",
                format!(
                    "{} (title id {}, version {})",
                    found.display_name, found.title_id, found.version
                ),
            );
            executable(section, &directory.join(&found.executable));
        }
        Err(error) => section.add(Status::Fail, "Manifest", error.to_string()),
    }
}

/// The executable's build identity, by its BLAKE3 hash.
fn executable(section: &mut Section, path: &Path) {
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    match identity::hash_file(path) {
        Ok(hash) => match identity::identify(&hash) {
            Some(build) => section.add(
                Status::Pass,
                "Executable",
                format!("{name}: {} {}", build.label, build.version),
            ),
            None => section.add(
                Status::Warn,
                "Executable",
                format!("{name}: unknown build (BLAKE3 {hash}); build-specific patches stay off"),
            ),
        },
        Err(error) => section.add(
            Status::Fail,
            "Executable",
            format!("cannot read {name}: {error}"),
        ),
    }
}

/// Ravana's home and the separately supplied BCPack tables.
fn home(section: &mut Section, config: &Config) {
    match ravana_core::guard::ensure_writable(&config.home, config.game_dir.as_deref()) {
        Ok(()) => section.add(
            Status::Pass,
            "Home",
            format!("{} (caches, saves and logs go here)", config.home.display()),
        ),
        Err(error) => section.add(Status::Fail, "Home", error.to_string()),
    }
    bcpack_tables(section, &config.data_dir().join(TABLES_FILE));
}

/// Whether the BCPack decoder tables are imported and unaltered.
fn bcpack_tables(section: &mut Section, path: &Path) {
    let Ok(bytes) = std::fs::read(path) else {
        section.add(
            Status::Warn,
            "BCPack tables",
            format!(
                "not imported at {}; streamed textures need them: ravana get bcpack FILE",
                path.display()
            ),
        );
        return;
    };
    let digest = Sha256::digest(&bytes)
        .iter()
        .fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        });
    if digest.eq_ignore_ascii_case(TABLES_SHA256) {
        section.add(Status::Pass, "BCPack tables", "imported and verified");
    } else {
        section.add(
            Status::Fail,
            "BCPack tables",
            format!("unexpected contents (SHA-256 {digest})"),
        );
    }
}

/// [`Status::Pass`] when `ok`, else `otherwise`.
fn pass_or(ok: bool, otherwise: Status) -> Status {
    if ok { Status::Pass } else { otherwise }
}
