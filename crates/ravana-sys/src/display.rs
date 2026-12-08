//! The displays the desktop is on, as Windows' display configuration
//! describes them: the mode each shows, its refresh rate as the exact
//! fraction it runs at, how it is connected, down to the output technology
//! Windows gives, the name and maker its EDID gives, and what its EDID says
//! of variable refresh, read from Windows' copy of it in the registry; and
//! whether the PC lets frames go out between refreshes. Nothing is changed.

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_MODE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
    DISPLAYCONFIG_MODE_INFO_TYPE_TARGET, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_OTHER, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes,
    QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, LUID};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_FEATURE_PRESENT_ALLOW_TEARING, IDXGIFactory1, IDXGIFactory5,
};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_FLAGS, ENUM_DISPLAY_SETTINGS_MODE,
    EnumDisplaySettingsExW,
};
use windows::core::{HSTRING, Interface};

use crate::wide::from_wide;

pub mod edid;

/// Reads of the configuration tried while displays come and go between
/// sizing the buffers and filling them.
const TRIES: usize = 3;

/// The bit of a target's name flags set when its EDID's codes are valid.
const EDID_IDS_VALID: u32 = 1 << 2;

/// The bit of a mode's display flags set when it is interlaced,
/// `DM_INTERLACED` of a `DEVMODE`'s `dmDisplayFlags`.
const INTERLACED: u32 = 2;

/// How a display is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// Inside the PC: the panel of a laptop, tablet or all-in-one.
    Internal,
    /// Through a connector or a network: a monitor, television or projector.
    External,
    /// Windows does not say.
    Unknown,
}

/// A display's maker and model as its EDID codes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Product {
    /// The maker's three-letter PNP id, such as `ACR`.
    pub maker: String,
    /// The maker's code for the model.
    pub code: u16,
}

impl Product {
    /// The id Windows knows the model by, such as `ACR091B`.
    pub fn id(&self) -> String {
        format!("{}{:04X}", self.maker, self.code)
    }
}

/// An active display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The desktop's width and height on it, in pixels.
    pub size: (u32, u32),
    /// Its refresh rate in hertz as a numerator and a denominator; zeros
    /// when unknown.
    pub refresh: (u32, u32),
    /// How it is connected.
    pub link: Link,
    /// The name Windows gives it, from its EDID; empty when it has none.
    pub name: String,
    /// Its maker and model, when its EDID gives them.
    pub product: Option<Product>,
    /// The output technology Windows gives for its connection
    /// (`DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY`), as Windows gives it.
    pub technology: u32,
    /// What its EDID says, when Windows keeps a copy.
    pub edid: Option<edid::Edid>,
    /// Its monitor device path, such as
    /// `\\?\DISPLAY#ACR091B#5&34be242&1&UID4352#{...}`; empty when Windows
    /// does not say.
    pub path: String,
}

/// A mode a display can show: its size in pixels and its refresh rate in
/// whole hertz, as Windows' display settings list it, and whether the
/// desktop shows it now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// Its refresh rate in whole hertz.
    pub hertz: u32,
    /// Whether the desktop shows it now.
    pub desktop: bool,
}

/// A mode as Windows' display settings list it, before [`tidy`]: its size,
/// whole hertz, colour depth in bits and whether it is interlaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listed {
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// Its refresh rate in whole hertz.
    pub hertz: u32,
    /// Its colour depth in bits a pixel.
    pub bits: u32,
    /// Whether it is interlaced.
    pub interlaced: bool,
}

/// The modes the display Windows calls `device`, such as `\\.\DISPLAY1`,
/// can show, as its display settings list them, tidied by [`tidy`] with
/// the desktop's own marked; none when Windows lists none.
pub fn modes(device: &str) -> Vec<Mode> {
    let name = HSTRING::from(device);
    let listed = (0..).map_while(|index| setting(&name, ENUM_DISPLAY_SETTINGS_MODE(index)));
    let desktop =
        setting(&name, ENUM_CURRENT_SETTINGS).map(|mode| (mode.width, mode.height, mode.hertz));
    tidy(listed, desktop)
}

/// The mode Windows' display settings list for the display `name` at
/// `index`, or the desktop's own at `ENUM_CURRENT_SETTINGS`.
fn setting(name: &HSTRING, index: ENUM_DISPLAY_SETTINGS_MODE) -> Option<Listed> {
    let mut mode = DEVMODEW {
        dmSize: u16::try_from(size_of::<DEVMODEW>()).ok()?,
        ..Default::default()
    };
    let found = unsafe {
        EnumDisplaySettingsExW(name, index, &raw mut mode, ENUM_DISPLAY_SETTINGS_FLAGS(0))
    };
    found.as_bool().then_some(Listed {
        width: mode.dmPelsWidth,
        height: mode.dmPelsHeight,
        hertz: mode.dmDisplayFrequency,
        bits: mode.dmBitsPerPel,
        interlaced: unsafe { mode.Anonymous2.dmDisplayFlags } & INTERLACED != 0,
    })
}

/// Of the modes `listed`, those in 32-bit colour and not interlaced, each
/// size and rate once, the largest first and the fastest first within a
/// size; the one `desktop` names by its width, height and whole hertz is
/// marked.
pub fn tidy(
    listed: impl IntoIterator<Item = Listed>,
    desktop: Option<(u32, u32, u32)>,
) -> Vec<Mode> {
    let mut modes: Vec<Mode> = listed
        .into_iter()
        .filter(|mode| mode.bits == 32 && !mode.interlaced && mode.width > 0 && mode.height > 0)
        .map(|mode| Mode {
            width: mode.width,
            height: mode.height,
            hertz: mode.hertz,
            desktop: desktop == Some((mode.width, mode.height, mode.hertz)),
        })
        .collect();
    modes.sort_by_key(|mode| {
        std::cmp::Reverse((
            u64::from(mode.width) * u64::from(mode.height),
            mode.width,
            mode.hertz,
        ))
    });
    modes.dedup_by_key(|mode| (mode.width, mode.height, mode.hertz));
    modes
}

impl Target {
    /// Its refresh rate in hertz, when known.
    pub fn hertz(&self) -> Option<f64> {
        let (numerator, denominator) = self.refresh;
        (numerator != 0 && denominator != 0).then(|| f64::from(numerator) / f64::from(denominator))
    }

    /// How it is wired, as variable refresh cares.
    pub const fn connector(&self) -> edid::Connector {
        edid::Connector::of(self.technology)
    }

    /// Every refresh range its EDID gives, strongest evidence first; none
    /// without an EDID.
    pub fn evidence(&self) -> Vec<edid::Found> {
        self.edid
            .as_ref()
            .map_or_else(Vec::new, edid::Edid::evidence)
    }

    /// What variable refresh it has over its connector when a card of PCI
    /// vendor `vendor` draws it, as [`edid::Verdict::of`] judges.
    pub fn verdict(&self, vendor: u32) -> edid::Verdict {
        edid::Verdict::of(&self.evidence(), self.connector(), vendor)
    }
}

/// Whether the PC lets swap chains show frames between refreshes, which
/// variable refresh needs: DXGI's tearing support, false when DXGI does not
/// answer.
pub fn tearing() -> bool {
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return false;
    };
    let Ok(factory) = factory.cast::<IDXGIFactory5>() else {
        return false;
    };
    let mut allowed = windows::core::BOOL::default();
    let size = u32::try_from(size_of::<windows::core::BOOL>()).unwrap_or(0);
    let answered = unsafe {
        factory.CheckFeatureSupport(
            DXGI_FEATURE_PRESENT_ALLOW_TEARING,
            (&raw mut allowed).cast(),
            size,
        )
    };
    answered.is_ok() && allowed.as_bool()
}

/// The active display Windows calls `device`, such as `\\.\DISPLAY1`. Of
/// displays showing the same desktop, as when it is duplicated, the one
/// named `name`, else one connected from outside, else the first.
pub fn target(device: &str, name: &str) -> Option<Target> {
    let (paths, modes) = active()?;
    let showing = paths
        .iter()
        .filter(|path| source_name(path).is_some_and(|source| source.eq_ignore_ascii_case(device)))
        .map(|path| describe(path, &modes))
        .collect();
    pick(showing, name)
}

/// Of `showing`, displays showing one desktop, the one named `name`, else
/// the first connected from outside, else the first.
fn pick(showing: Vec<Target>, name: &str) -> Option<Target> {
    let name = name.trim();
    let index = showing
        .iter()
        .position(|target| !name.is_empty() && target.name.eq_ignore_ascii_case(name))
        .or_else(|| {
            showing
                .iter()
                .position(|target| target.link == Link::External)
        })
        .unwrap_or(0);
    showing.into_iter().nth(index)
}

/// Every active path from a desktop source to a display, and the modes the
/// paths name.
fn active() -> Option<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    for _ in 0..TRIES {
        let (mut path_count, mut mode_count) = (0_u32, 0_u32);
        let sized = unsafe {
            GetDisplayConfigBufferSizes(
                QDC_ONLY_ACTIVE_PATHS,
                &raw mut path_count,
                &raw mut mode_count,
            )
        };
        sized.ok().ok()?;
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); usize::try_from(path_count).ok()?];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); usize::try_from(mode_count).ok()?];
        let read = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &raw mut path_count,
                paths.as_mut_ptr(),
                &raw mut mode_count,
                modes.as_mut_ptr(),
                None,
            )
        };
        if read == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        read.ok().ok()?;
        paths.truncate(usize::try_from(path_count).ok()?);
        modes.truncate(usize::try_from(mode_count).ok()?);
        return Some((paths, modes));
    }
    None
}

/// The header of a request of `kind` about source or target `id` of
/// adapter `adapter`, for an answer of type `T`.
fn header<T>(
    kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    adapter: LUID,
    id: u32,
) -> Option<DISPLAYCONFIG_DEVICE_INFO_HEADER> {
    Some(DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: u32::try_from(size_of::<T>()).ok()?,
        adapterId: adapter,
        id,
    })
}

/// The name Windows gives the desktop source of `path`.
fn source_name(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            path.sourceInfo.adapterId,
            path.sourceInfo.id,
        )?,
        ..Default::default()
    };
    let status = unsafe { DisplayConfigGetDeviceInfo((&raw mut name).cast()) };
    (status == 0).then(|| from_wide(&name.viewGdiDeviceName))
}

/// What Windows knows of the display at the end of `path`.
fn target_name(path: &DISPLAYCONFIG_PATH_INFO) -> Option<DISPLAYCONFIG_TARGET_DEVICE_NAME> {
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            path.targetInfo.adapterId,
            path.targetInfo.id,
        )?,
        ..Default::default()
    };
    let status = unsafe { DisplayConfigGetDeviceInfo((&raw mut name).cast()) };
    (status == 0).then_some(name)
}

/// The mode at `index` of `modes`, when it is of `kind`.
fn mode(
    modes: &[DISPLAYCONFIG_MODE_INFO],
    index: u32,
    kind: DISPLAYCONFIG_MODE_INFO_TYPE,
) -> Option<&DISPLAYCONFIG_MODE_INFO> {
    modes
        .get(usize::try_from(index).ok()?)
        .filter(|mode| mode.infoType == kind)
}

/// The display at the end of `path`, whose modes are among `modes`.
fn describe(path: &DISPLAYCONFIG_PATH_INFO, modes: &[DISPLAYCONFIG_MODE_INFO]) -> Target {
    let source = unsafe { path.sourceInfo.Anonymous.modeInfoIdx };
    let target = unsafe { path.targetInfo.Anonymous.modeInfoIdx };
    let size = mode(modes, source, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE).map_or((0, 0), |mode| {
        let source = unsafe { mode.Anonymous.sourceMode };
        (source.width, source.height)
    });
    let signal = mode(modes, target, DISPLAYCONFIG_MODE_INFO_TYPE_TARGET)
        .map(|mode| unsafe { mode.Anonymous.targetMode }.targetVideoSignalInfo.vSyncFreq);
    let refresh = [signal, Some(path.targetInfo.refreshRate)]
        .into_iter()
        .flatten()
        .map(|rate| (rate.Numerator, rate.Denominator))
        .find(|&(numerator, denominator)| numerator != 0 && denominator != 0)
        .unwrap_or((0, 0));
    let named = target_name(path);
    let technology = named.map_or(path.targetInfo.outputTechnology, |named| {
        named.outputTechnology
    });
    Target {
        size,
        refresh,
        link: link(technology),
        name: named.map_or_default(|named| {
            from_wide(&named.monitorFriendlyDeviceName)
                .trim()
                .to_owned()
        }),
        product: named.as_ref().and_then(product),
        technology: technology.0.cast_unsigned(),
        edid: named.as_ref().and_then(edid_of),
        path: named.map_or_default(|named| from_wide(&named.monitorDevicePath)),
    }
}

/// What the EDID of the display `name` tells of says, from Windows' copy
/// of it in the registry under the monitor's device path.
fn edid_of(name: &DISPLAYCONFIG_TARGET_DEVICE_NAME) -> Option<edid::Edid> {
    let key = edid_key(&from_wide(&name.monitorDevicePath))?;
    let bytes = crate::registry::read_binary(&key, "EDID")?;
    edid::parse(&bytes)
}

/// The registry key holding the EDID of the monitor whose device path is
/// `path`, such as `\\?\DISPLAY#ACR091B#5&34be242&1&UID4352#{...}`: the
/// model and instance under `SYSTEM\CurrentControlSet\Enum\DISPLAY`.
fn edid_key(path: &str) -> Option<String> {
    let mut parts = path.split('#').skip(1);
    let (model, instance) = (parts.next()?, parts.next()?);
    if model.is_empty() || instance.is_empty() || model.contains('\\') || instance.contains('\\') {
        return None;
    }
    Some(format!(
        "SYSTEM\\CurrentControlSet\\Enum\\DISPLAY\\{model}\\{instance}\\Device Parameters"
    ))
}

/// How a display is connected, from the output technology Windows gives.
fn link(technology: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY) -> Link {
    match technology {
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED
        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS => Link::Internal,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_OTHER => Link::Unknown,
        _ => Link::External,
    }
}

/// The maker and model of the display `name` tells of: Windows' copy of
/// its EDID's codes, else the id in its device path.
fn product(name: &DISPLAYCONFIG_TARGET_DEVICE_NAME) -> Option<Product> {
    let flags = unsafe { name.flags.Anonymous.value };
    if flags & EDID_IDS_VALID != 0
        && let Some(maker) = letters(name.edidManufactureId)
    {
        return Some(Product {
            maker,
            code: name.edidProductCodeId,
        });
    }
    from_path(&from_wide(&name.monitorDevicePath))
}

/// The three letters of a PNP id packed five bits each, as an EDID holds
/// them, from the bytes in the order Windows gives them.
fn letters(id: u16) -> Option<String> {
    let id = id.swap_bytes();
    [10_u16, 5, 0]
        .into_iter()
        .map(|shift| {
            let code = u8::try_from((id >> shift) & 0x1F).ok()?;
            (1..=26)
                .contains(&code)
                .then(|| char::from(b'A' + code - 1))
        })
        .collect()
}

/// The maker and model in a monitor's device path, such as
/// `\\?\DISPLAY#ACR091B#5&34be242&1&UID4352#{...}`.
fn from_path(path: &str) -> Option<Product> {
    let id = path.split('#').nth(1)?;
    let (maker, code) = (id.get(..3)?, id.get(3..)?);
    if !maker.bytes().all(|byte| byte.is_ascii_uppercase()) || code.len() != 4 {
        return None;
    }
    Some(Product {
        maker: maker.to_owned(),
        code: u16::from_str_radix(code, 16).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_OTHER,
    };

    use super::{
        Link, Listed, Mode, Product, Target, active, edid, edid_key, from_path, letters, link,
        pick, source_name, target, tidy,
    };

    /// A display's modes keep only progressive 32-bit ones, each size and
    /// rate once, the largest first and the fastest first within a size,
    /// with the desktop's own marked.
    #[test]
    fn tidies_modes() {
        let listed = |width, height, hertz, bits, interlaced| Listed {
            width,
            height,
            hertz,
            bits,
            interlaced,
        };
        let modes = tidy(
            [
                listed(1920, 1080, 60, 32, false),
                listed(2560, 1600, 60, 32, false),
                listed(2560, 1600, 240, 32, false),
                listed(2560, 1600, 240, 32, false),
                listed(1920, 1080, 60, 16, false),
                listed(1920, 1080, 120, 32, true),
                listed(3840, 2160, 30, 8, false),
                listed(1920, 1200, 60, 32, false),
            ],
            Some((2560, 1600, 240)),
        );
        let mode = |width, height, hertz, desktop| Mode {
            width,
            height,
            hertz,
            desktop,
        };
        assert_eq!(
            modes,
            [
                mode(2560, 1600, 240, true),
                mode(2560, 1600, 60, false),
                mode(1920, 1200, 60, false),
                mode(1920, 1080, 60, false),
            ]
        );
        assert_eq!(tidy([], None), Vec::<Mode>::new());
    }

    /// PNP ids come out of the codes in the byte order Windows gives.
    #[test]
    fn reads_makers() {
        assert_eq!(letters(0x7204).as_deref(), Some("ACR"));
        assert_eq!(letters(0xE509).as_deref(), Some("BOE"));
        assert_eq!(letters(0), None);
    }

    /// A device path gives the maker and model when the codes are missing.
    #[test]
    fn reads_device_paths() {
        let path =
            r"\\?\DISPLAY#ACR091B#5&34be242&1&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        let product = from_path(path).unwrap();
        assert_eq!(product.id(), "ACR091B");
        assert_eq!(product.code, 0x091B);
        assert_eq!(from_path(r"\\?\DISPLAY#Default_Monitor#1"), None);
        assert_eq!(from_path("nothing"), None);
    }

    /// Embedded connections are the PC's own panel; connectors are not.
    #[test]
    fn tells_links() {
        assert_eq!(
            link(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL),
            Link::Internal
        );
        assert_eq!(link(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI), Link::External);
        assert_eq!(
            link(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL),
            Link::External
        );
        assert_eq!(link(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_OTHER), Link::Unknown);
    }

    /// The refresh rate is the fraction, and unknown without one.
    #[test]
    fn divides_refresh_rates() {
        let mut panel = Target {
            size: (2560, 1600),
            refresh: (117_504_000, 489_600),
            link: Link::Internal,
            name: String::new(),
            product: Some(Product {
                maker: String::from("BOE"),
                code: 0x0CFB,
            }),
            technology: 0x8000_0000,
            edid: None,
            path: String::new(),
        };
        assert!((panel.hertz().unwrap() - 240.0).abs() < 1e-9);
        panel.refresh = (60_000, 1001);
        assert!((panel.hertz().unwrap() - 59.94).abs() < 0.001);
        panel.refresh = (0, 0);
        assert_eq!(panel.hertz(), None);
    }

    /// Of displays showing one desktop, the one named is taken, else one
    /// connected from outside, else the first.
    #[test]
    fn picks_duplicated_displays() {
        let display = |link, name: &str| Target {
            size: (2560, 1600),
            refresh: (240, 1),
            link,
            name: String::from(name),
            product: None,
            technology: 10,
            edid: None,
            path: String::new(),
        };
        let panel = display(Link::Internal, "NE160QDM-NZC");
        let monitor = display(Link::External, "XZ342CU P");
        let both = || vec![panel.clone(), monitor.clone()];
        assert_eq!(pick(both(), "NE160QDM-NZC").as_ref(), Some(&panel));
        assert_eq!(pick(both(), " xz342cu p ").as_ref(), Some(&monitor));
        assert_eq!(pick(both(), "").as_ref(), Some(&monitor));
        assert_eq!(pick(both(), "Another").as_ref(), Some(&monitor));
        assert_eq!(
            pick(vec![panel.clone(), panel.clone()], "").as_ref(),
            Some(&panel)
        );
        assert_eq!(
            pick(vec![panel.clone()], "XZ342CU P").as_ref(),
            Some(&panel)
        );
        assert_eq!(pick(Vec::new(), "XZ342CU P"), None);
    }

    /// Every active display of this PC is found by its own name and shows
    /// a mode; one whose EDID Windows keeps names itself in it or gives a
    /// range, and its verdict on an NVIDIA card is one of its ranges.
    #[test]
    fn finds_this_pcs_displays() {
        let Some((paths, _)) = active() else {
            return;
        };
        for name in paths.iter().filter_map(source_name) {
            let found = target(&name, "").unwrap();
            assert!(found.size.0 > 0 && found.size.1 > 0, "{name}: {found:?}");
            if let Some(read) = &found.edid {
                assert!(
                    !read.name.is_empty() || read.limits.is_some(),
                    "{name}: {read:?}"
                );
            }
            if let Some(variable) = found.verdict(edid::NVIDIA).variable {
                assert!(found.evidence().contains(&variable), "{name}: {variable:?}");
            }
        }
    }

    /// The EDID's key comes out of a monitor's device path, and none out
    /// of a path without a model and an instance.
    #[test]
    fn edid_keys() {
        let path =
            r"\\?\DISPLAY#ACR091B#5&34be242&1&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        assert_eq!(
            edid_key(path).as_deref(),
            Some(
                r"SYSTEM\CurrentControlSet\Enum\DISPLAY\ACR091B\5&34be242&1&UID4352\Device Parameters"
            )
        );
        assert_eq!(edid_key(r"\\?\DISPLAY#ACR091B"), None);
        assert_eq!(edid_key("nothing"), None);
    }

    /// A target's connector comes from its output technology, and its
    /// verdict from its EDID's evidence on that connector: the built-in
    /// panel's continuous range counts on an NVIDIA card, while a FreeSync
    /// monitor over HDMI there has none and is told to use DisplayPort,
    /// which over DisplayPort it has.
    #[test]
    fn judges_targets() {
        let found = |evidence, range| edid::Found { evidence, range };
        let display = |technology, read: edid::Edid| Target {
            size: (2560, 1600),
            refresh: (240, 1),
            link: link(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL),
            name: String::new(),
            product: None,
            technology,
            edid: Some(read),
            path: String::new(),
        };
        let panel = display(
            0x8000_0000,
            edid::Edid {
                limits: Some((48, 240)),
                continuous: true,
                ..edid::Edid::default()
            },
        );
        assert_eq!(panel.connector(), edid::Connector::Panel);
        assert_eq!(
            panel.verdict(edid::NVIDIA).variable,
            Some(found(edid::Evidence::Continuous, (48, 240)))
        );
        let freesync = edid::Edid {
            limits: Some((48, 100)),
            blocks: vec![found(edid::Evidence::FreeSync, (48, 100))],
            ..edid::Edid::default()
        };
        let over_hdmi = display(5, freesync.clone()).verdict(edid::NVIDIA);
        assert_eq!(over_hdmi.variable, None);
        assert!(
            over_hdmi
                .words()
                .is_some_and(|words| words.contains("connect it by DisplayPort"))
        );
        assert_eq!(
            display(10, freesync).verdict(edid::NVIDIA).variable,
            Some(found(edid::Evidence::FreeSync, (48, 100)))
        );
        let mut bare = panel;
        bare.edid = None;
        assert_eq!(bare.verdict(edid::NVIDIA).variable, None);
    }
}
