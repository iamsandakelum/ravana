//! The settings Ravana hands the D3D12-to-Vulkan layer and the card's Linux
//! driver under the compatibility layer that runs Windows programs on
//! Linux. They go into the launcher's own environment before it makes any
//! device, so its own devices, the game's process and the warm's take them
//! alike. Each is set only where the player set none, but the layer's
//! options, which gain the pipeline library's mode. The names of the
//! layer's and the open-source AMD driver's settings are found in their own
//! libraries by length and hash (`ravana_sys::layer`). On Windows nothing
//! is set.
//!
//! - The D3D12-to-Vulkan layer (`RAVANA_LAYER_D3D12_SETTINGS`): its
//!   pipeline library mode, which keeps compiled pipelines in Ravana's own
//!   library, where the layer would otherwise keep names only and compile
//!   each pipeline again; and its shader cache's folder in Ravana's home,
//!   as it would otherwise write the cache where the process starts, the
//!   game's folder.
//! - On an NVIDIA card: the layer leaves the Vulkan extension of raw access
//!   chains unused (`RAVANA_LAYER_RAW_ACCESS_OFF`), which reads 4 GiB past a
//!   buffer where a 32-bit offset wraps; its options gain the mode that
//!   leaves its descriptor heaps' path off (`RAVANA_LAYER_DESCRIPTOR_HEAP_OFF`);
//!   and NVIDIA's driver keeps its
//!   shader disk cache in Ravana's home, up to 4 GB and never cleared
//!   (`RAVANA_LAYER_NVIDIA_CACHE`).
//! - On an AMD card: the open-source driver is chosen where AMD's own is
//!   installed beside it (`RAVANA_LAYER_OPEN_AMD`), and its copy queue is
//!   turned on (`RAVANA_LAYER_AMD_COPY_QUEUE`).

use std::path::Path;

use ravana_core::switches::{Flag, Rule};
use ravana_d3d::probe::Vendor;
use ravana_sys::layer::{D3d12Names, OpenAmd};

/// `RAVANA_LAYER_D3D12_SETTINGS`: `0` leaves the D3D12-to-Vulkan layer's
/// options and its shader cache's folder as the player set them.
static D3D12_SETTINGS: Flag = Flag::new("RAVANA_LAYER_D3D12_SETTINGS", Rule::OnUnlessZero);

/// `RAVANA_LAYER_RAW_ACCESS_OFF`: `0` leaves the Vulkan extension of raw
/// access chains to the layer on an NVIDIA card.
static RAW_ACCESS_OFF: Flag = Flag::new("RAVANA_LAYER_RAW_ACCESS_OFF", Rule::OnUnlessZero);

/// `RAVANA_LAYER_DESCRIPTOR_HEAP_OFF`: `0` leaves the layer's path of
/// descriptor heaps to the layer on an NVIDIA card.
static DESCRIPTOR_HEAP_OFF: Flag =
    Flag::new("RAVANA_LAYER_DESCRIPTOR_HEAP_OFF", Rule::OnUnlessZero);

/// `RAVANA_LAYER_NVIDIA_CACHE`: `0` leaves NVIDIA's shader disk cache as
/// its driver keeps it.
static NVIDIA_CACHE: Flag = Flag::new("RAVANA_LAYER_NVIDIA_CACHE", Rule::OnUnlessZero);

/// `RAVANA_LAYER_OPEN_AMD`: `0` leaves the choice of AMD's Vulkan driver
/// to the system.
static OPEN_AMD: Flag = Flag::new("RAVANA_LAYER_OPEN_AMD", Rule::OnUnlessZero);

/// `RAVANA_LAYER_AMD_COPY_QUEUE`: `0` leaves the open-source AMD driver's
/// copy queue off.
static AMD_COPY_QUEUE: Flag = Flag::new("RAVANA_LAYER_AMD_COPY_QUEUE", Rule::OnUnlessZero);

/// The layer's option that keeps compiled pipelines in the application's
/// pipeline library.
const PIPELINE_LIBRARY_MODE: &str = "pipeline_library_app_cache";

/// The Vulkan extension of raw access chains.
const RAW_ACCESS: &str = "VK_NV_raw_access_chains";

/// The layer's option that leaves its path of Vulkan descriptor heaps off,
/// so it keeps descriptors in descriptor buffers.
const NO_DESCRIPTOR_HEAP: &str = "no_descriptor_heap";

/// The open-source AMD driver's option that gives it a copy queue.
const COPY_QUEUE: &str = "transfer_queue";

/// The variable that chooses among AMD's Vulkan drivers.
const AMD_DRIVER_CHOICE: &str = "AMD_VULKAN_ICD";

/// NVIDIA's driver's shader disk cache: on, its folder, never cleared,
/// and its most bytes, held under the 4 GiB a larger figure is read as
/// nothing past.
const NVIDIA_DISK_CACHE: [&str; 4] = [
    "__GL_SHADER_DISK_CACHE",
    "__GL_SHADER_DISK_CACHE_PATH",
    "__GL_SHADER_DISK_CACHE_SKIP_CLEANUP",
    "__GL_SHADER_DISK_CACHE_SIZE",
];

/// The most bytes NVIDIA's shader disk cache is given.
const NVIDIA_CACHE_BYTES: &str = "4000000000";

/// The card Ravana runs on, as the settings see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Card {
    /// An NVIDIA card.
    Nvidia,
    /// An AMD card.
    Amd,
    /// Another, or none known.
    Other,
}

/// Which settings the switches allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one switch each, as FLAGS.md lists them"
)]
pub(crate) struct Allowed {
    /// The D3D12-to-Vulkan layer's options and cache folder.
    pub(crate) d3d12: bool,
    /// Raw access chains left unused on an NVIDIA card.
    pub(crate) raw_access_off: bool,
    /// The layer's path of descriptor heaps left off on an NVIDIA card.
    pub(crate) descriptor_heap_off: bool,
    /// NVIDIA's shader disk cache.
    pub(crate) nvidia_cache: bool,
    /// The open-source AMD driver chosen.
    pub(crate) open_amd: bool,
    /// The open-source AMD driver's copy queue.
    pub(crate) copy_queue: bool,
}

impl Allowed {
    /// The settings the switches allow, all of them unless one is `0`.
    fn switched() -> Self {
        Self {
            d3d12: D3D12_SETTINGS.on(),
            raw_access_off: RAW_ACCESS_OFF.on(),
            descriptor_heap_off: DESCRIPTOR_HEAP_OFF.on(),
            nvidia_cache: NVIDIA_CACHE.on(),
            open_amd: OPEN_AMD.on(),
            copy_queue: AMD_COPY_QUEUE.on(),
        }
    }
}

/// What the settings are made from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Inputs<'a> {
    /// The names of the D3D12-to-Vulkan layer's settings, where found.
    pub(crate) names: Option<&'a D3d12Names>,
    /// The open-source AMD driver's names, where it is installed.
    pub(crate) amd: Option<&'a OpenAmd>,
    /// The card.
    pub(crate) card: Card,
    /// The Windows path of the layer's shader cache's folder.
    pub(crate) layer_cache: &'a str,
    /// The Linux path of NVIDIA's shader disk cache's folder, where known.
    pub(crate) nvidia_cache: Option<&'a str>,
    /// Which settings the switches allow.
    pub(crate) allowed: Allowed,
}

/// `list`, the player's, with `item` added after a comma; none where it
/// already holds the item, in a list split by commas or semicolons.
fn joined(list: Option<&str>, item: &str) -> Option<String> {
    match list.map(str::trim).filter(|list| !list.is_empty()) {
        Some(list) if list.split([',', ';']).any(|held| held.trim() == item) => None,
        Some(list) => Some(format!("{list},{item}")),
        None => Some(item.to_owned()),
    }
}

/// `list`, the player's, with each of `items` it lacks added after a
/// comma, in order; none where it holds them all.
fn joined_all(list: Option<&str>, items: &[&str]) -> Option<String> {
    let mut value: Option<String> = None;
    for item in items {
        if let Some(next) = joined(value.as_deref().or(list), item) {
            value = Some(next);
        }
    }
    value
}

/// Adds `item` to the items for the list setting `name` in `lists`.
fn add_item(lists: &mut Vec<(String, Vec<&'static str>)>, name: &str, item: &'static str) {
    match lists.iter_mut().find(|(held, _)| held == name) {
        Some((_, items)) => items.push(item),
        None => lists.push((name.to_owned(), vec![item])),
    }
}

/// The settings to put into the environment, each a name and its value,
/// with `existing` the player's own: those `inputs` call for that the
/// player left unset, and the lists with their items added, the layer's
/// options among them, each list once.
pub(crate) fn settings(
    inputs: &Inputs<'_>,
    existing: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let mut wanted: Vec<(String, String)> = Vec::new();
    let mut lists: Vec<(String, Vec<&'static str>)> = Vec::new();
    if let (Some(names), true) = (inputs.names, inputs.allowed.d3d12) {
        if let Some(cache) = &names.cache_folder {
            wanted.push((cache.clone(), inputs.layer_cache.to_owned()));
        }
        if let (Some(unused), Card::Nvidia, true) = (
            &names.unused_extensions,
            inputs.card,
            inputs.allowed.raw_access_off,
        ) {
            wanted.push((unused.clone(), RAW_ACCESS.to_owned()));
        }
    }
    if let (Card::Nvidia, true, Some(folder)) = (
        inputs.card,
        inputs.allowed.nvidia_cache,
        inputs.nvidia_cache,
    ) {
        let values = ["1", folder, "1", NVIDIA_CACHE_BYTES];
        for (name, value) in NVIDIA_DISK_CACHE.into_iter().zip(values) {
            wanted.push((name.to_owned(), value.to_owned()));
        }
    }
    if let (Card::Amd, Some(amd)) = (inputs.card, inputs.amd) {
        if let (Some(name), true) = (&amd.name, inputs.allowed.open_amd) {
            wanted.push((AMD_DRIVER_CHOICE.to_owned(), name.to_ascii_uppercase()));
        }
        if inputs.allowed.copy_queue {
            for list in [&amd.experimental, &amd.tested].into_iter().flatten() {
                add_item(&mut lists, list, COPY_QUEUE);
            }
        }
    }
    if let (Some(options), true) = (
        inputs.names.and_then(|names| names.options.as_ref()),
        inputs.allowed.d3d12,
    ) {
        add_item(&mut lists, options, PIPELINE_LIBRARY_MODE);
        if inputs.card == Card::Nvidia && inputs.allowed.descriptor_heap_off {
            add_item(&mut lists, options, NO_DESCRIPTOR_HEAP);
        }
    }
    let mut set: Vec<(String, String)> = wanted
        .into_iter()
        .filter(|(name, _)| existing(name).is_none())
        .collect();
    set.extend(lists.into_iter().filter_map(|(name, items)| {
        Some((
            name.clone(),
            joined_all(existing(&name).as_deref(), &items)?,
        ))
    }));
    set
}

/// The card the launcher's preferred adapter is, by its maker.
fn card() -> Card {
    match ravana_d3d::probe::preferred_card().map(|card| card.vendor) {
        Ok(Vendor::Nvidia) => Card::Nvidia,
        Ok(Vendor::Amd) => Card::Amd,
        _ => Card::Other,
    }
}

/// Puts the settings into the launcher's own environment, once, under the
/// compatibility layer: the folders of the caches set made in `home`'s
/// cache folder, never in `game`'s. Run before any device is made, as the
/// layer and the drivers read their settings when the first one is.
pub(crate) fn settle(home: &Path, game: Option<&Path>) {
    static SETTLED: std::sync::Once = std::sync::Once::new();
    SETTLED.call_once(|| {
        if !ravana_sys::layer::layered() {
            return;
        }
        let cache = home.join("cache");
        let layer_folder = cache.join("layer");
        let nvidia_folder = cache.join("nvidia");
        let nvidia_linux = ravana_sys::layer::unix_path(&nvidia_folder);
        let layer_cache = layer_folder.to_string_lossy();
        let inputs = Inputs {
            names: ravana_sys::layer::d3d12_names(),
            amd: ravana_sys::layer::open_amd(),
            card: card(),
            layer_cache: &layer_cache,
            nvidia_cache: nvidia_linux.as_deref(),
            allowed: Allowed::switched(),
        };
        let set = settings(&inputs, |name| std::env::var(name).ok());
        for (value, folder) in [
            (Some(layer_cache.as_ref()), &layer_folder),
            (nvidia_linux.as_deref(), &nvidia_folder),
        ] {
            if value.is_some_and(|value| set.iter().any(|(_, held)| held == value)) {
                let _ = ravana_core::guard::create_dir_guarded(folder, game);
            }
        }
        for (name, value) in set {
            let _ = ravana_sys::process::set_variable(&name, std::ffi::OsStr::new(&value));
        }
    });
}

#[cfg(test)]
mod tests {
    use ravana_sys::layer::{D3d12Names, OpenAmd};

    use super::{Allowed, Card, Inputs, joined, joined_all, settings};

    /// Every setting allowed.
    const ALL: Allowed = Allowed {
        d3d12: true,
        raw_access_off: true,
        descriptor_heap_off: true,
        nvidia_cache: true,
        open_amd: true,
        copy_queue: true,
    };

    /// Made-up names for the layer's settings.
    fn names() -> D3d12Names {
        D3d12Names {
            options: Some(String::from("LAYER_OPTIONS")),
            cache_folder: Some(String::from("LAYER_CACHE")),
            unused_extensions: Some(String::from("LAYER_UNUSED")),
        }
    }

    /// Made-up names for the open-source AMD driver.
    fn amd() -> OpenAmd {
        OpenAmd {
            name: Some(String::from("open")),
            experimental: Some(String::from("OPEN_NEW")),
            tested: Some(String::from("OPEN_TRIED")),
        }
    }

    /// The settings for `card` with `allowed`, the player's own `existing`.
    fn made(card: Card, allowed: Allowed, existing: &[(&str, &str)]) -> Vec<(String, String)> {
        let names = names();
        let amd = amd();
        let inputs = Inputs {
            names: Some(&names),
            amd: Some(&amd),
            card,
            layer_cache: r"C:\home\cache\layer",
            nvidia_cache: Some("/home/someone/.local/share/ravana/home/cache/nvidia"),
            allowed,
        };
        settings(&inputs, |name| {
            existing
                .iter()
                .find(|(held, _)| *held == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    /// The value `set` gives `name`.
    fn value<'a>(set: &'a [(String, String)], name: &str) -> Option<&'a str> {
        set.iter()
            .find(|(held, _)| held == name)
            .map(|(_, value)| value.as_str())
    }

    /// A list gains an item after a comma unless it holds it, split by
    /// commas or semicolons; an empty list is the item alone.
    #[test]
    fn joins_lists() {
        assert_eq!(joined(None, "x"), Some(String::from("x")));
        assert_eq!(joined(Some("  "), "x"), Some(String::from("x")));
        assert_eq!(joined(Some("a"), "x"), Some(String::from("a,x")));
        assert_eq!(joined(Some("a; x"), "x"), None);
        assert_eq!(joined(Some("x,b"), "x"), None);
        assert_eq!(
            joined_all(Some("a"), &["x", "y"]),
            Some(String::from("a,x,y"))
        );
        assert_eq!(joined_all(None, &["x", "y"]), Some(String::from("x,y")));
        assert_eq!(
            joined_all(Some("y"), &["x", "y"]),
            Some(String::from("y,x"))
        );
        assert_eq!(joined_all(Some("x;y"), &["x", "y"]), None);
    }

    /// On an NVIDIA card the layer keeps its cache in the home, leaves raw
    /// access chains unused, keeps pipelines in Ravana's library and leaves
    /// its descriptor heaps' path off, the options set once, and the
    /// driver's disk cache is kept in the home; nothing of AMD's is set.
    #[test]
    fn nvidia_cards_get_their_settings() {
        let set = made(Card::Nvidia, ALL, &[]);
        assert_eq!(value(&set, "LAYER_CACHE"), Some(r"C:\home\cache\layer"));
        assert_eq!(value(&set, "LAYER_UNUSED"), Some("VK_NV_raw_access_chains"));
        assert_eq!(
            value(&set, "LAYER_OPTIONS"),
            Some("pipeline_library_app_cache,no_descriptor_heap")
        );
        assert_eq!(
            set.iter()
                .filter(|(name, _)| name == "LAYER_OPTIONS")
                .count(),
            1
        );
        let kept = Allowed {
            descriptor_heap_off: false,
            ..ALL
        };
        assert_eq!(
            value(&made(Card::Nvidia, kept, &[]), "LAYER_OPTIONS"),
            Some("pipeline_library_app_cache")
        );
        assert_eq!(value(&set, "__GL_SHADER_DISK_CACHE"), Some("1"));
        assert_eq!(
            value(&set, "__GL_SHADER_DISK_CACHE_PATH"),
            Some("/home/someone/.local/share/ravana/home/cache/nvidia")
        );
        assert_eq!(
            value(&set, "__GL_SHADER_DISK_CACHE_SKIP_CLEANUP"),
            Some("1")
        );
        assert_eq!(
            value(&set, "__GL_SHADER_DISK_CACHE_SIZE"),
            Some("4000000000")
        );
        assert_eq!(value(&set, "AMD_VULKAN_ICD"), None);
        assert_eq!(value(&set, "OPEN_TRIED"), None);
    }

    /// On an AMD card the open-source driver is chosen by its name in
    /// capitals and its copy queue is added to each of its lists of
    /// features; the layer keeps its cache in the home and pipelines in
    /// Ravana's library, and raw access chains and NVIDIA's cache stay as
    /// they are.
    #[test]
    fn amd_cards_get_their_settings() {
        let set = made(Card::Amd, ALL, &[("OPEN_TRIED", "nggc")]);
        assert_eq!(value(&set, "AMD_VULKAN_ICD"), Some("OPEN"));
        assert_eq!(value(&set, "OPEN_NEW"), Some("transfer_queue"));
        assert_eq!(value(&set, "OPEN_TRIED"), Some("nggc,transfer_queue"));
        assert_eq!(value(&set, "LAYER_CACHE"), Some(r"C:\home\cache\layer"));
        assert_eq!(
            value(&set, "LAYER_OPTIONS"),
            Some("pipeline_library_app_cache")
        );
        assert_eq!(value(&set, "LAYER_UNUSED"), None);
        assert_eq!(value(&set, "__GL_SHADER_DISK_CACHE"), None);
    }

    /// What the player set stays as it is, but the layer's options, which
    /// gain the pipeline library's mode once; each switch at 0 leaves its
    /// settings out.
    #[test]
    fn the_players_own_settings_stay() {
        let set = made(
            Card::Nvidia,
            ALL,
            &[
                ("LAYER_CACHE", "D:\\mine"),
                ("LAYER_OPTIONS", "no_upload_hvv"),
                ("__GL_SHADER_DISK_CACHE_SIZE", "100"),
            ],
        );
        assert_eq!(value(&set, "LAYER_CACHE"), None);
        assert_eq!(value(&set, "__GL_SHADER_DISK_CACHE_SIZE"), None);
        assert_eq!(
            value(&set, "LAYER_OPTIONS"),
            Some("no_upload_hvv,pipeline_library_app_cache,no_descriptor_heap")
        );
        let none = Allowed {
            d3d12: false,
            raw_access_off: false,
            descriptor_heap_off: false,
            nvidia_cache: false,
            open_amd: false,
            copy_queue: false,
        };
        assert_eq!(
            made(Card::Nvidia, none, &[]),
            Vec::<(String, String)>::new()
        );
        assert_eq!(made(Card::Amd, none, &[]), Vec::<(String, String)>::new());
        let other = made(Card::Other, ALL, &[]);
        assert_eq!(value(&other, "LAYER_UNUSED"), None);
        assert_eq!(value(&other, "AMD_VULKAN_ICD"), None);
        assert_eq!(value(&other, "LAYER_CACHE"), Some(r"C:\home\cache\layer"));
    }

    /// The child of [`settling_sets_the_environment`], run only with
    /// `RAVANA_TEST_SETTLE` naming a home: settles in that home and checks
    /// what this process's environment holds under the layer's names.
    #[test]
    fn settle_child() {
        let Some(home) = std::env::var_os("RAVANA_TEST_SETTLE") else {
            return;
        };
        let home = std::path::PathBuf::from(home);
        super::settle(&home, None);
        let names = ravana_sys::layer::d3d12_names().unwrap();
        let read =
            |name: &Option<String>| name.as_deref().and_then(|name| std::env::var(name).ok());
        let folder = home.join("cache").join("layer");
        assert_eq!(
            read(&names.cache_folder),
            Some(folder.to_string_lossy().into_owned())
        );
        assert!(folder.is_dir());
        let options = read(&names.options).unwrap();
        assert!(
            options
                .split(',')
                .any(|item| item == "pipeline_library_app_cache"),
            "{options}"
        );
    }

    /// Under the compatibility layer, as the test lane runs it, settling in
    /// a process of its own puts the layer's cache folder in the home, made
    /// there, and its pipeline library mode into the environment the
    /// processes Ravana starts inherit. On Windows nothing is named, and
    /// nothing is asked.
    #[test]
    fn settling_sets_the_environment() {
        if ravana_sys::layer::d3d12_names().is_none() {
            assert!(!ravana_sys::layer::layered() || std::env::var_os("RAVANA_LANE").is_none());
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "layer_settings::tests::settle_child",
                "--exact",
                "--test-threads=1",
            ])
            .env("RAVANA_TEST_SETTLE", home.path())
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }
}
