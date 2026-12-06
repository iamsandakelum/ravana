//! The PC itself as its firmware names it: maker, family, model and the kind
//! of case, as Windows copies them from the SMBIOS tables, and the memory
//! modules fitted, read from the tables themselves.

use windows::Win32::System::SystemInformation::{GetSystemFirmwareTable, RSMB};

use crate::registry::{read_dword, read_string};

/// Where Windows keeps the firmware's description of the PC.
const FIRMWARE: &str = r"HARDWARE\DESCRIPTION\System\BIOS";

/// SMBIOS chassis types of cases with a display of their own: portable,
/// laptop, notebook, hand-held, all-in-one, sub-notebook, tablet,
/// convertible and detachable.
const WITH_PANEL: [u32; 9] = [8, 9, 10, 11, 13, 14, 30, 31, 32];

/// The bytes before the tables in what Windows returns for them: how they
/// were read, the SMBIOS version and their length.
const TABLES_AFTER: usize = 8;

/// The SMBIOS type of a memory device.
const MEMORY_DEVICE: u8 = 17;

/// The SMBIOS type that ends the tables.
const END_OF_TABLES: u8 = 127;

/// A memory device's size or speed that says it is not known.
const UNKNOWN: u16 = 0xFFFF;

/// A memory device's size that says its size is in the extended field.
const SIZE_EXTENDED: u16 = 0x7FFF;

/// The bit of a memory device's size that says it counts kilobytes.
const SIZE_IN_KILOBYTES: u16 = 0x8000;

/// The PC as its firmware names it; what the firmware leaves out is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Machine {
    /// The maker, such as `ASUSTeK COMPUTER INC.`.
    pub maker: String,
    /// The product family, such as `ROG Strix G16`.
    pub family: String,
    /// The product name, such as `ROG Strix G16 G615JPR_G615JPR`.
    pub product: String,
    /// The SMBIOS chassis type, such as 10 for a notebook.
    pub chassis: Option<u32>,
}

impl Machine {
    /// Whether its case has a display of its own.
    pub fn has_panel(&self) -> bool {
        self.chassis
            .is_some_and(|chassis| WITH_PANEL.contains(&chassis))
    }
}

/// The memory modules the firmware lists as fitted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modules {
    /// The modules fitted.
    pub count: usize,
    /// Their memory in all, in bytes, of those whose size is stated.
    pub bytes: u64,
    /// The speed they run at in megatransfers a second, the slowest
    /// fitted's; none when no module states it.
    pub speed: Option<u32>,
}

/// The memory modules fitted in this PC, from the firmware's SMBIOS tables;
/// none when Windows does not give the tables or they list no module.
pub fn memory_modules() -> Option<Modules> {
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, None) };
    let mut tables = vec![0_u8; usize::try_from(size).ok().filter(|&size| size > 0)?];
    let read = unsafe { GetSystemFirmwareTable(RSMB, 0, Some(&mut tables)) };
    let read = usize::try_from(read).ok().filter(|&read| read > 0)?;
    modules_in(tables.get(TABLES_AFTER..read.min(tables.len()))?)
}

/// The little-endian 16-bit word at `at` of `bytes`.
fn word(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

/// The little-endian 32-bit word at `at` of `bytes`.
fn double(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// The bytes of a memory device whose formatted part is `device`: none
/// when it is not fitted; zero when its size is not known.
fn device_bytes(device: &[u8]) -> Option<u64> {
    match word(device, 0x0C)? {
        0 => None,
        UNKNOWN => Some(0),
        SIZE_EXTENDED => {
            let megabytes = double(device, 0x1C).map_or(0, |extended| extended & 0x7FFF_FFFF);
            Some(u64::from(megabytes) << 20)
        }
        size if size & SIZE_IN_KILOBYTES != 0 => Some(u64::from(size & !SIZE_IN_KILOBYTES) << 10),
        size => Some(u64::from(size) << 20),
    }
}

/// The speed a memory device whose formatted part is `device` runs at, in
/// megatransfers a second: the configured speed where the tables give it,
/// else the speed it is rated at; none when neither is stated.
fn device_speed(device: &[u8]) -> Option<u32> {
    let stated = |at: usize| {
        word(device, at)
            .filter(|&speed| speed != 0 && speed != UNKNOWN)
            .map(u32::from)
    };
    stated(0x20).or_else(|| stated(0x15))
}

/// The modules the SMBIOS structures `tables` list as fitted; none when they
/// list none.
fn modules_in(tables: &[u8]) -> Option<Modules> {
    let mut modules = Modules::default();
    let mut at = 0_usize;
    while let (Some(&kind), Some(&length)) = (tables.get(at), tables.get(at + 1)) {
        let length = usize::from(length);
        if kind == END_OF_TABLES || length < 4 {
            break;
        }
        let Some(formatted) = tables.get(at..at + length) else {
            break;
        };
        if kind == MEMORY_DEVICE
            && let Some(bytes) = device_bytes(formatted)
        {
            modules.count += 1;
            modules.bytes += bytes;
            if let Some(speed) = device_speed(formatted) {
                modules.speed = Some(modules.speed.map_or(speed, |slowest| slowest.min(speed)));
            }
        }
        let Some(end) = tables
            .get(at + length..)
            .and_then(|strings| strings.windows(2).position(|pair| pair == [0, 0]))
        else {
            break;
        };
        at += length + end + 2;
    }
    (modules.count > 0).then_some(modules)
}

/// This PC.
pub fn machine() -> Machine {
    let text = |name| read_string(FIRMWARE, name).map_or_default(|value| value.trim().to_owned());
    Machine {
        maker: text("SystemManufacturer"),
        family: text("SystemFamily"),
        product: text("SystemProductName"),
        chassis: read_dword(FIRMWARE, "EnclosureType"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Machine, Modules, machine, memory_modules, modules_in};

    /// A memory device structure fitted with `size` and the speeds at its
    /// rated and configured places, then its strings.
    fn device(size: u16, rated: u16, configured: u16) -> Vec<u8> {
        let mut bytes = vec![0_u8; 0x28];
        bytes[0] = 17;
        bytes[1] = 0x28;
        bytes[0x0C..0x0E].copy_from_slice(&size.to_le_bytes());
        bytes[0x15..0x17].copy_from_slice(&rated.to_le_bytes());
        bytes[0x20..0x22].copy_from_slice(&configured.to_le_bytes());
        bytes.extend_from_slice(b"DIMM 0\0\0");
        bytes
    }

    /// Fitted modules are counted with their sizes, in megabytes, in
    /// kilobytes or in the extended field, and the slowest configured speed,
    /// the rated one where none is configured; an empty slot and the
    /// structures of other types are passed by, and the end stops the walk.
    #[test]
    fn reads_memory_devices() {
        let mut tables = vec![4, 5, 0, 0, 0, 0, 0];
        tables.extend(device(16_384, 5_600, 5_600));
        tables.extend(device(0, 0, 0));
        let extended = tables.len() + 0x1C;
        tables.extend(device(0x7FFF, 6_000, 0));
        tables[extended..extended + 4].copy_from_slice(&16_384_u32.to_le_bytes());
        tables.extend(device(0x8000 | 512, 0, 0));
        tables.extend([127, 4, 0, 0, 0, 0]);
        tables.extend(device(8_192, 3_200, 3_200));
        assert_eq!(
            modules_in(&tables),
            Some(Modules {
                count: 3,
                bytes: (32 << 30) + (512 << 10),
                speed: Some(5_600),
            })
        );
        assert_eq!(modules_in(&[127, 4, 0, 0, 0, 0]), None);
        assert_eq!(modules_in(&[]), None);
    }

    /// This PC's firmware lists its memory: as much as Windows sees at the
    /// least, in one module or more.
    #[test]
    fn lists_this_pcs_memory() {
        let Some(modules) = memory_modules() else {
            return;
        };
        let seen = crate::memory::status().unwrap().total_physical;
        assert!(modules.count >= 1);
        assert!(modules.bytes >= seen, "{modules:?} {seen}");
    }

    /// Laptops, tablets and all-in-ones have a panel; towers and unknown
    /// cases do not.
    #[test]
    fn tells_cases_with_panels() {
        let case = |chassis| Machine {
            chassis,
            ..Machine::default()
        };
        assert!(case(Some(10)).has_panel());
        assert!(case(Some(13)).has_panel());
        assert!(!case(Some(3)).has_panel());
        assert!(!case(None).has_panel());
    }

    /// This PC's firmware names its maker.
    #[test]
    fn names_this_pc() {
        let this = machine();
        assert_ne!(this.maker, "");
        assert_eq!(this.maker, this.maker.trim());
    }
}
