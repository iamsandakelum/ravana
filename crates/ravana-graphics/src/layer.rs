//! The D3D12-to-Vulkan layer the compatibility layer runs Direct3D 12 on:
//! whether the host device is one of its devices, and what its Vulkan
//! device is: the card, the Vulkan driver and its version, the device
//! extensions the layer turned on that matter to Ravana, the card's
//! memory, all of it and the part the processor can write, and its queue
//! families that copy only. Asked once as the host device is made, under
//! the compatibility layer only, and logged for the first Linux runs, with
//! a warning where the open-source AMD driver is older than the layer asks
//! for AMD cards, or is a release RDNA 4 cards fault on with ray tracing on
//! the RT cores. Windows' own devices are never asked.

use std::ffi::{CStr, c_char, c_void};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::core::{GUID, HRESULT, Interface};

use crate::host::Host;

/// `RAVANA_LAYER_NO_TILES`: `0` lets Ravana make tiled resources under the
/// compatibility layer on an NVIDIA card.
static NO_TILES: Flag = Flag::new("RAVANA_LAYER_NO_TILES", Rule::OnUnlessZero);

/// Whether no tiled resource is made, where the process runs under the
/// compatibility layer as `layered` says, on an NVIDIA card as `nvidia`
/// says, with the switch as `switch` says.
pub(crate) const fn tiles_left_out(layered: bool, nvidia: bool, switch: bool) -> bool {
    layered && nvidia && switch
}

/// Whether `host` makes no tiled resource: under the compatibility layer
/// on an NVIDIA card, whose driver maps tiles slowly there, unless
/// `RAVANA_LAYER_NO_TILES` is 0.
pub(crate) fn no_tiles(host: &Host) -> bool {
    tiles_left_out(ravana_sys::layer::layered(), host.nvidia(), NO_TILES.on())
}

/// `RAVANA_LAYER_BOUNDED_OFFSETS`: `0` leaves the bytes of raw accesses
/// unbounded under the compatibility layer on an NVIDIA card.
static BOUNDED_OFFSETS: Flag = Flag::new("RAVANA_LAYER_BOUNDED_OFFSETS", Rule::OnUnlessZero);

/// Whether the programs translated for `host` hold the byte of each raw
/// access below 2 GiB: under the compatibility layer on an NVIDIA card,
/// whose driver adds a raw view's byte to the view's address unbounded
/// there, unless `RAVANA_LAYER_BOUNDED_OFFSETS` is 0.
pub(crate) fn bounded_offsets(host: &Host) -> bool {
    tiles_left_out(
        ravana_sys::layer::layered(),
        host.nvidia(),
        BOUNDED_OFFSETS.on(),
    )
}

/// The layer's interop interface on its devices.
const INTEROP: GUID = GUID::from_u128(0x39da_4e09_bd1c_4198_9fae_86bb_e3be_41fd);

/// `VkStructureType` of `VkPhysicalDeviceProperties2`.
const PROPERTIES_2: u32 = 1_000_059_001;

/// `VkStructureType` of `VkPhysicalDeviceDriverProperties`.
const DRIVER_PROPERTIES: u32 = 1_000_196_000;

/// `VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT`.
const DEVICE_LOCAL: u32 = 1;

/// `VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT`.
const HOST_VISIBLE: u32 = 2;

/// `VK_QUEUE_GRAPHICS_BIT`.
const QUEUE_DRAWS: u32 = 1;

/// `VK_QUEUE_COMPUTE_BIT`.
const QUEUE_COMPUTES: u32 = 2;

/// `VK_QUEUE_TRANSFER_BIT`.
const QUEUE_COPIES: u32 = 4;

/// The open-source AMD driver's id among Khronos' Vulkan driver ids.
const OPEN_AMD_DRIVER: u32 = 3;

/// The oldest release of the open-source AMD driver the D3D12-to-Vulkan
/// layer asks for on AMD cards.
const OPEN_AMD_LEAST: (u32, u32) = (26, 1);

/// The release of the open-source AMD driver whose ray tracing faults on
/// RDNA 4 cards; the next one mends it.
const RDNA_4_FAULTS: (u32, u32) = (26, 2);

/// The device ids of RDNA 4 cards.
const RDNA_4: [u32; 2] = [0x7550, 0x7590];

/// The device extensions whose being on or off the log names: what the
/// card's programs, ray tracing, latency and Ravana's memory lean on.
const NOTED: [&str; 9] = [
    "VK_NV_raw_access_chains",
    "VK_EXT_descriptor_heap",
    "VK_EXT_descriptor_buffer",
    "VK_NV_low_latency2",
    "VK_EXT_mesh_shader",
    "VK_KHR_ray_query",
    "VK_KHR_acceleration_structure",
    "VK_EXT_memory_budget",
    "VK_EXT_external_memory_host",
];

/// The interop interface's functions, up to the last one called.
#[repr(C)]
struct InteropTable {
    /// `IUnknown::QueryInterface`.
    query_interface: usize,
    /// `IUnknown::AddRef`.
    add_ref: usize,
    /// `IUnknown::Release`.
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    /// `GetDXGIAdapter`.
    dxgi_adapter: usize,
    /// `GetInstanceExtensions`.
    instance_extensions: usize,
    /// `GetDeviceExtensions`: the count, then the names into an array of
    /// that many.
    device_extensions:
        unsafe extern "system" fn(*mut c_void, *mut u32, *mut *const c_char) -> HRESULT,
    /// `GetDeviceFeatures`.
    device_features: usize,
    /// `GetVulkanHandles`: the instance, the physical device and the
    /// device.
    vulkan_handles:
        unsafe extern "system" fn(*mut c_void, *mut usize, *mut usize, *mut usize) -> HRESULT,
}

/// `vkGetInstanceProcAddr`.
type InstanceProcedure = unsafe extern "system" fn(usize, *const c_char) -> usize;

/// `vkGetPhysicalDeviceProperties2`.
type Properties2 = unsafe extern "system" fn(usize, *mut PropertiesBlock);

/// `vkGetPhysicalDeviceMemoryProperties`.
type MemoryProperties = unsafe extern "system" fn(usize, *mut MemoryBlock);

/// `vkGetPhysicalDeviceQueueFamilyProperties`.
type QueueFamilies = unsafe extern "system" fn(usize, *mut u32, *mut QueueFamily);

/// `VkQueueFamilyProperties`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct QueueFamily {
    /// What its queues do.
    flags: u32,
    /// How many queues it has.
    count: u32,
    /// The bits of its timestamps.
    timestamps: u32,
    /// The smallest copy of an image it makes, as a width, height and depth.
    granularity: [u32; 3],
}

/// `VkPhysicalDeviceDriverProperties`.
#[repr(C)]
struct DriverBlock {
    /// [`DRIVER_PROPERTIES`].
    kind: u32,
    /// The next structure, none.
    next: *mut c_void,
    /// `VkDriverId`.
    id: u32,
    /// The driver's name.
    name: [c_char; 256],
    /// What the driver says of its build.
    info: [c_char; 256],
    /// The conformance version.
    conformance: [u8; 4],
}

/// `VkPhysicalDeviceProperties2` with `VkPhysicalDeviceProperties`
/// read as far as the card's name, the rest kept as bytes.
#[repr(C)]
struct PropertiesBlock {
    /// [`PROPERTIES_2`].
    kind: u32,
    /// The driver properties.
    next: *mut c_void,
    /// The Vulkan version the device gives.
    api_version: u32,
    /// The driver's version, in the driver's own numbering.
    driver_version: u32,
    /// The card's maker.
    vendor: u32,
    /// The card.
    device: u32,
    /// `VkPhysicalDeviceType`.
    device_type: u32,
    /// The card's name.
    name: [c_char; 256],
    /// The rest: the pipeline cache's id, the limits and the sparse
    /// properties.
    rest: [u64; 128],
}

/// `VkMemoryType`.
#[repr(C)]
#[derive(Clone, Copy)]
struct MemoryType {
    /// Its property flags.
    flags: u32,
    /// The heap it takes memory from.
    heap: u32,
}

/// `VkMemoryHeap`.
#[repr(C)]
#[derive(Clone, Copy)]
struct MemoryHeap {
    /// Its size in bytes.
    size: u64,
    /// Its flags.
    flags: u32,
}

/// `VkPhysicalDeviceMemoryProperties`.
#[repr(C)]
struct MemoryBlock {
    /// The memory types in use.
    type_count: u32,
    /// The memory types.
    types: [MemoryType; 32],
    /// The heaps in use.
    heap_count: u32,
    /// The heaps.
    heaps: [MemoryHeap; 16],
}

/// What the layer's Vulkan device is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    /// The card's name, as Vulkan gives it.
    pub(crate) card: String,
    /// The card's maker's id for it.
    pub(crate) device_id: u32,
    /// The Vulkan version the device gives, as major, minor and patch.
    pub(crate) api: (u32, u32, u32),
    /// The Vulkan driver's id, as Khronos numbers drivers.
    pub(crate) driver_id: u32,
    /// The Vulkan driver's name.
    pub(crate) driver: String,
    /// What the Vulkan driver says of its build.
    pub(crate) driver_info: String,
    /// How many device extensions the layer turned on.
    pub(crate) extensions: usize,
    /// Those of [`NOTED`] it turned on.
    pub(crate) noted_on: Vec<&'static str>,
    /// The bytes of the card's largest heap of its own memory.
    pub(crate) card_memory: u64,
    /// The bytes of the card's memory the processor can write, the
    /// largest heap of it: all of it with resizable BAR, none or 256 MiB
    /// without.
    pub(crate) writable_memory: u64,
    /// The queue families that copy and do nothing else.
    pub(crate) copy_families: usize,
}

/// The interop interface of `device`, added to; none where the device is
/// not the layer's.
fn interop(device: &ID3D12Device) -> Option<*mut c_void> {
    let mut raw: *mut c_void = std::ptr::null_mut();
    let found = unsafe { device.query(&INTEROP, &raw mut raw) };
    (found.is_ok() && !raw.is_null()).then_some(raw)
}

/// The function table of the interop interface at `interop`.
///
/// # Safety
///
/// `interop` is a live interop interface.
unsafe fn table<'a>(interop: *mut c_void) -> &'a InteropTable {
    let table = unsafe { interop.cast::<*const InteropTable>().read() };
    unsafe { &*table }
}

/// The NUL-ended text in `bytes`, lossily.
fn text(bytes: &[c_char]) -> String {
    let bytes: Vec<u8> = bytes
        .iter()
        .map(|&byte| byte.cast_unsigned())
        .take_while(|&byte| byte != 0)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A Vulkan version's major, minor and patch.
const fn version(packed: u32) -> (u32, u32, u32) {
    (
        (packed >> 22) & 0x7F,
        (packed >> 12) & 0x3FF,
        packed & 0xFFF,
    )
}

/// The names of the device extensions the layer turned on, through the
/// interop interface at `interop`; none where it does not say.
///
/// # Safety
///
/// `interop` is a live interop interface.
unsafe fn extension_names(interop: *mut c_void) -> Option<Vec<String>> {
    let table = unsafe { table(interop) };
    let mut count = 0_u32;
    let counted =
        unsafe { (table.device_extensions)(interop, &raw mut count, std::ptr::null_mut()) };
    if counted.is_err() {
        return None;
    }
    let mut names = vec![std::ptr::null::<c_char>(); usize::try_from(count).ok()?];
    let listed = unsafe { (table.device_extensions)(interop, &raw mut count, names.as_mut_ptr()) };
    if listed.is_err() {
        return None;
    }
    names.truncate(usize::try_from(count).ok()?);
    Some(
        names
            .into_iter()
            .filter(|name| !name.is_null())
            .map(|name| {
                unsafe { CStr::from_ptr(name) }
                    .to_string_lossy()
                    .into_owned()
            })
            .collect(),
    )
}

/// The Vulkan instance and physical device the layer made the device on,
/// through the interop interface at `interop`.
///
/// # Safety
///
/// `interop` is a live interop interface.
unsafe fn handles(interop: *mut c_void) -> Option<(usize, usize)> {
    let table = unsafe { table(interop) };
    let (mut instance, mut physical, mut device) = (0, 0, 0);
    let got = unsafe {
        (table.vulkan_handles)(
            interop,
            &raw mut instance,
            &raw mut physical,
            &raw mut device,
        )
    };
    (got.is_ok() && instance != 0 && physical != 0).then_some((instance, physical))
}

/// `vkGetInstanceProcAddr` of Windows' Vulkan library, which under the
/// compatibility layer is the layer's own, as the D3D12-to-Vulkan layer
/// uses it.
fn instance_procedure() -> Option<InstanceProcedure> {
    let module = ravana_sys::library::loaded("vulkan-1.dll")
        .or_else(|| ravana_sys::library::load_system32("vulkan-1.dll"))?;
    let function = ravana_sys::library::procedure(module, "vkGetInstanceProcAddr")?;
    Some(unsafe { std::mem::transmute::<usize, InstanceProcedure>(function) })
}

/// The function `name` of the Vulkan instance `instance`.
fn instance_function(procedure: InstanceProcedure, instance: usize, name: &CStr) -> Option<usize> {
    Some(unsafe { procedure(instance, name.as_ptr()) }).filter(|&function| function != 0)
}

/// The facts of the Vulkan physical device `physical` of `instance`, with
/// `extensions` the layer turned on.
fn read(instance: usize, physical: usize, extensions: &[String]) -> Option<Facts> {
    let procedure = instance_procedure()?;
    let properties = instance_function(procedure, instance, c"vkGetPhysicalDeviceProperties2")?;
    let properties: Properties2 = unsafe { std::mem::transmute::<usize, Properties2>(properties) };
    let memory = instance_function(procedure, instance, c"vkGetPhysicalDeviceMemoryProperties")?;
    let memory: MemoryProperties =
        unsafe { std::mem::transmute::<usize, MemoryProperties>(memory) };
    let families = instance_function(
        procedure,
        instance,
        c"vkGetPhysicalDeviceQueueFamilyProperties",
    )?;
    let families: QueueFamilies = unsafe { std::mem::transmute::<usize, QueueFamilies>(families) };
    let mut driver = DriverBlock {
        kind: DRIVER_PROPERTIES,
        next: std::ptr::null_mut(),
        id: 0,
        name: [0; 256],
        info: [0; 256],
        conformance: [0; 4],
    };
    let mut block = PropertiesBlock {
        kind: PROPERTIES_2,
        next: (&raw mut driver).cast(),
        api_version: 0,
        driver_version: 0,
        vendor: 0,
        device: 0,
        device_type: 0,
        name: [0; 256],
        rest: [0; 128],
    };
    unsafe { properties(physical, &raw mut block) };
    let mut heaps = MemoryBlock {
        type_count: 0,
        types: [MemoryType { flags: 0, heap: 0 }; 32],
        heap_count: 0,
        heaps: [MemoryHeap { size: 0, flags: 0 }; 16],
    };
    unsafe { memory(physical, &raw mut heaps) };
    let (card_memory, writable_memory) = card_heaps(&heaps);
    let mut count = 0_u32;
    unsafe { families(physical, &raw mut count, std::ptr::null_mut()) };
    let mut listed = vec![QueueFamily::default(); usize::try_from(count).unwrap_or(0)];
    unsafe { families(physical, &raw mut count, listed.as_mut_ptr()) };
    listed.truncate(usize::try_from(count).unwrap_or(0));
    Some(Facts {
        card: text(&block.name),
        device_id: block.device,
        api: version(block.api_version),
        driver_id: driver.id,
        driver: text(&driver.name),
        driver_info: text(&driver.info),
        extensions: extensions.len(),
        noted_on: NOTED
            .into_iter()
            .filter(|noted| extensions.iter().any(|name| name == noted))
            .collect(),
        card_memory,
        writable_memory,
        copy_families: copy_only(&listed),
    })
}

/// How many of `families` copy and do nothing else.
fn copy_only(families: &[QueueFamily]) -> usize {
    families
        .iter()
        .filter(|family| {
            family.flags & QUEUE_COPIES != 0 && family.flags & (QUEUE_DRAWS | QUEUE_COMPUTES) == 0
        })
        .count()
}

/// The first release number in `info`, what a driver says of its build:
/// the first word of numbers between dots, as major and minor.
fn release(info: &str) -> Option<(u32, u32)> {
    info.split_whitespace().find_map(|word| {
        let mut parts = word.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        Some((major, minor))
    })
}

/// What Ravana warns of the Vulkan driver `facts` tell, with `rays` on the
/// RT cores: the open-source AMD driver older than the D3D12-to-Vulkan
/// layer asks for AMD cards, and its release whose ray tracing faults on
/// RDNA 4 cards.
fn warnings(facts: &Facts, rays: bool) -> Vec<&'static str> {
    let mut said = Vec::new();
    if facts.driver_id != OPEN_AMD_DRIVER {
        return said;
    }
    let Some(made) = release(&facts.driver_info) else {
        return said;
    };
    if made < OPEN_AMD_LEAST {
        said.push("the open-source AMD driver is older than 26.1, which the D3D12-to-Vulkan layer asks for on AMD cards: update it");
    }
    if rays && made == RDNA_4_FAULTS && RDNA_4.contains(&facts.device_id) {
        said.push("ray tracing on the RT cores faults on RDNA 4 cards with the open-source AMD driver 26.2: update it to 26.3, or turn ray tracing off");
    }
    said
}

/// The largest heap of the card's own memory, and the largest of those a
/// memory type both of the card and writable by the processor takes from.
fn card_heaps(block: &MemoryBlock) -> (u64, u64) {
    let heaps = &block.heaps[..usize::try_from(block.heap_count).unwrap_or(0).min(16)];
    let types = &block.types[..usize::try_from(block.type_count).unwrap_or(0).min(32)];
    let own = heaps
        .iter()
        .filter(|heap| heap.flags & DEVICE_LOCAL != 0)
        .map(|heap| heap.size)
        .max()
        .unwrap_or(0);
    let writable = types
        .iter()
        .filter(|kind| kind.flags & (DEVICE_LOCAL | HOST_VISIBLE) == DEVICE_LOCAL | HOST_VISIBLE)
        .filter_map(|kind| heaps.get(usize::try_from(kind.heap).ok()?))
        .map(|heap| heap.size)
        .max()
        .unwrap_or(0);
    (own, writable)
}

/// What the D3D12-to-Vulkan layer's device under `device` is; none on
/// Windows' own devices, which are never asked, and where the layer does
/// not answer.
pub(crate) fn facts(device: &ID3D12Device) -> Option<Facts> {
    if !ravana_sys::layer::layered() {
        return None;
    }
    let interop = interop(device)?;
    let extensions = unsafe { extension_names(interop) }.unwrap_or_default();
    let handles = unsafe { handles(interop) };
    let release = unsafe { table(interop) }.release;
    unsafe { release(interop) };
    let (instance, physical) = handles?;
    read(instance, physical, &extensions)
}

/// Logs what the D3D12-to-Vulkan layer's device under `device` is, under
/// the compatibility layer, with what it warns of when `rays` run on the
/// RT cores; says when the device is not the layer's.
pub(crate) fn tell(device: &ID3D12Device, rays: bool) {
    if !ravana_sys::layer::layered() {
        return;
    }
    let Some(facts) = facts(device) else {
        tracing::info!(target: "d3d12", "the device is not the D3D12-to-Vulkan layer's, or it does not say what it is");
        return;
    };
    let (major, minor, patch) = facts.api;
    tracing::info!(
        target: "d3d12",
        card = %facts.card,
        vulkan = format_args!("{major}.{minor}.{patch}"),
        driver_id = facts.driver_id,
        driver = %facts.driver,
        driver_info = %facts.driver_info,
        extensions = facts.extensions,
        noted_on = ?facts.noted_on,
        card_mib = facts.card_memory >> 20,
        writable_mib = facts.writable_memory >> 20,
        copy_families = facts.copy_families,
        "the D3D12-to-Vulkan layer's device"
    );
    for warning in warnings(&facts, rays) {
        tracing::warn!(target: "d3d12", "{warning}");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DEVICE_LOCAL, Facts, HOST_VISIBLE, MemoryBlock, MemoryHeap, MemoryType, OPEN_AMD_DRIVER,
        QueueFamily, card_heaps, copy_only, release, text, version, warnings,
    };

    /// A block of `heaps` heaps, sizes and flags, and `types`, flags and
    /// heap.
    fn block(heaps: &[(u64, u32)], types: &[(u32, u32)]) -> MemoryBlock {
        let mut block = MemoryBlock {
            type_count: u32::try_from(types.len()).unwrap(),
            types: [MemoryType { flags: 0, heap: 0 }; 32],
            heap_count: u32::try_from(heaps.len()).unwrap(),
            heaps: [MemoryHeap { size: 0, flags: 0 }; 16],
        };
        for (slot, &(size, flags)) in block.heaps.iter_mut().zip(heaps) {
            *slot = MemoryHeap { size, flags };
        }
        for (slot, &(flags, heap)) in block.types.iter_mut().zip(types) {
            *slot = MemoryType { flags, heap };
        }
        block
    }

    /// The card's memory is its largest own heap; the writable part is
    /// the largest heap an own and processor-visible type takes from: all
    /// of it with resizable BAR, 256 MiB without, none on a card that
    /// gives the processor none.
    #[test]
    fn reads_card_heaps() {
        let card = 8 << 30;
        let system = 32 << 30;
        let window = 256 << 20;
        let both = DEVICE_LOCAL | HOST_VISIBLE;
        let rebar = block(
            &[(card, 1), (system, 0)],
            &[(DEVICE_LOCAL, 0), (HOST_VISIBLE, 1), (both, 0)],
        );
        assert_eq!(card_heaps(&rebar), (card, card));
        let small = block(
            &[(card, 1), (system, 0), (window, 1)],
            &[(DEVICE_LOCAL, 0), (HOST_VISIBLE, 1), (both, 2)],
        );
        assert_eq!(card_heaps(&small), (card, window));
        let none = block(
            &[(card, 1), (system, 0)],
            &[(DEVICE_LOCAL, 0), (HOST_VISIBLE, 1)],
        );
        assert_eq!(card_heaps(&none), (card, 0));
        let empty = block(&[], &[]);
        assert_eq!(card_heaps(&empty), (0, 0));
    }

    /// Vulkan versions unpack into major, minor and patch; names end at
    /// their NUL.
    #[test]
    fn reads_versions_and_names() {
        assert_eq!(version((1 << 22) | (4 << 12) | 0x155), (1, 4, 341));
        let mut name = [0_i8; 8];
        for (slot, byte) in name.iter_mut().zip(b"llvm\0xx") {
            *slot = byte.cast_signed();
        }
        assert_eq!(text(&name), "llvm");
    }

    /// Families that copy and nothing else are counted; those that also
    /// draw or compute are not.
    #[test]
    fn counts_copy_families() {
        let family = |flags| QueueFamily {
            flags,
            ..QueueFamily::default()
        };
        assert_eq!(
            copy_only(&[family(7), family(6), family(4), family(4 | 8)]),
            2
        );
        assert_eq!(copy_only(&[]), 0);
    }

    /// A driver's release is its first dotted number; the open-source AMD
    /// driver older than 26.1 is warned of, and 26.2 on RDNA 4 with ray
    /// tracing on the RT cores; other drivers, releases and cards are not.
    #[test]
    fn warns_of_open_amd_releases() {
        assert_eq!(release("driver 26.0.3"), Some((26, 0)));
        assert_eq!(release("26.2.1 (git-1a2b3c)"), Some((26, 2)));
        assert_eq!(release("no release"), None);
        let facts = |id, info: &str, device| Facts {
            driver_id: id,
            driver_info: info.to_owned(),
            device_id: device,
            ..Facts::default()
        };
        assert_eq!(
            warnings(&facts(OPEN_AMD_DRIVER, "x 26.0.3", 0x73FF), false).len(),
            1
        );
        assert_eq!(
            warnings(&facts(OPEN_AMD_DRIVER, "x 26.1.0", 0x73FF), true),
            Vec::<&str>::new()
        );
        assert_eq!(
            warnings(&facts(OPEN_AMD_DRIVER, "x 26.2.1", 0x7550), true).len(),
            1
        );
        assert_eq!(
            warnings(&facts(OPEN_AMD_DRIVER, "x 26.2.1", 0x7550), false),
            Vec::<&str>::new()
        );
        assert_eq!(
            warnings(&facts(OPEN_AMD_DRIVER, "x 26.3.0", 0x7590), true),
            Vec::<&str>::new()
        );
        assert_eq!(
            warnings(&facts(4, "590.44.01", 0x2C58), true),
            Vec::<&str>::new()
        );
    }
}
