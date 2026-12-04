//! Rewrites a copy of the game's executable so the operating system loads
//! Ravana's runtime first and enters it instead of the game's entry point.
//!
//! Two sections are appended: `.rvcode` with a jump through the runtime's
//! import slot, and `.rvdata` with the boot record, an empty TLS callback
//! array, a one-entry import directory and a rebuilt export directory. A
//! third, `.rsrc`, files Ravana's icon as the image's resources, their
//! directory at the section's start, where Windows looks for it when it
//! reads the file without mapping it. The entry point moves to the jump,
//! the original TLS callbacks are detached, address randomisation is turned
//! off so the image loads at its preferred base as on the console, and
//! nothing of the original image is moved.

use ravana_pe::{ExportTarget, Image};

use crate::boot::{BOOT_SIZE, BootRecord};
use crate::bytes::{
    align_up, read_u16, read_u32, read_u64, write, write_u16, write_u32, write_u64,
};
use crate::icon;
use crate::{LoaderError, LoaderResult};

/// The runtime library a prepared executable binds itself to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    /// The runtime the game has run on so far, `ravana_rt.dll`.
    Old,
    /// The fresh runtime, `ravana_runtime.dll`, while it is written.
    Fresh,
}

impl Runtime {
    /// The runtime library's file name.
    pub const fn library(self) -> &'static str {
        match self {
            Self::Old => "ravana_rt.dll",
            Self::Fresh => "ravana_runtime.dll",
        }
    }

    /// The version of the prepared image's layout for this runtime, which
    /// names its folder in the cache, so the two never share prepared
    /// images; bump it whenever preparation changes.
    pub const fn format(self) -> u32 {
        match self {
            Self::Old => 5,
            Self::Fresh => 6,
        }
    }
}

/// Export of the runtime the prepared image enters through.
pub const RUNTIME_ENTRY: &str = "rv_bootstrap";

/// Driver hints exported by the prepared image, each a 32-bit 1.
const DRIVER_HINTS: [&str; 2] = [
    "AmdPowerXpressRequestHighPerformance",
    "NvOptimusEnablement",
];

/// Offset of `DllCharacteristics` in the optional header.
const DLL_CHARACTERISTICS: usize = 70;

/// `DllCharacteristics` bits of address randomisation: dynamic base and
/// high-entropy addresses.
const RANDOMISED_BASE: u16 = 0x0040 | 0x0020;

/// Size of one section header.
const SECTION_HEADER: usize = 40;

/// Data directory index of the export table.
const DIR_EXPORT: usize = 0;

/// Data directory index of the import table.
const DIR_IMPORT: usize = 1;

/// Data directory index of the resource directory.
const DIR_RESOURCE: usize = 2;

/// Data directory index of the TLS directory.
const DIR_TLS: usize = 9;

/// Data directory index of the bound import table.
const DIR_BOUND_IMPORT: usize = 11;

/// Data directory index of the import address table.
const DIR_IAT: usize = 12;

/// Section flags of `.rvcode`: code, readable, executable.
const CODE_FLAGS: u32 = 0x6000_0020;

/// Section flags of `.rvdata`: initialised data, readable, writable.
const DATA_FLAGS: u32 = 0xC000_0040;

/// Section flags of `.rsrc`: initialised data, readable.
const RESOURCE_FLAGS: u32 = 0x4000_0040;

/// Bytes reserved for the entry jump.
const CODE_SIZE: u32 = 16;

/// One entry of the section table.
#[derive(Debug, Clone, Copy)]
struct SectionEntry {
    /// RVA of the first byte.
    virtual_address: u32,
    /// Size in memory.
    virtual_size: u32,
    /// File offset of the raw data.
    raw_offset: u32,
    /// Size of the raw data.
    raw_size: u32,
}

/// Header offsets and fields of the image being prepared.
#[derive(Debug)]
struct Headers {
    /// File offset of the optional header.
    optional: usize,
    /// File offset of the section table.
    table: usize,
    /// Number of sections.
    count: usize,
    /// Section alignment in memory.
    section_alignment: u32,
    /// Section alignment in the file.
    file_alignment: u32,
    /// Size of the headers in the file.
    header_size: u32,
    /// Preferred image base.
    image_base: u64,
    /// The section table.
    sections: Vec<SectionEntry>,
}

impl Headers {
    /// Reads the headers of a PE32+ image.
    fn read(data: &[u8]) -> LoaderResult<Self> {
        let pe = usize::try_from(read_u32(data, 0x3C)?)
            .map_err(|_| LoaderError::Layout("bad offset"))?;
        let count = usize::from(read_u16(data, pe + 6)?);
        let optional = pe + 24;
        let table = optional + usize::from(read_u16(data, pe + 20)?);
        let sections = (0..count)
            .map(|index| {
                let entry = table + index * SECTION_HEADER;
                Ok(SectionEntry {
                    virtual_size: read_u32(data, entry + 8)?,
                    virtual_address: read_u32(data, entry + 12)?,
                    raw_size: read_u32(data, entry + 16)?,
                    raw_offset: read_u32(data, entry + 20)?,
                })
            })
            .collect::<LoaderResult<Vec<_>>>()?;
        Ok(Self {
            optional,
            table,
            count,
            section_alignment: read_u32(data, optional + 32)?,
            file_alignment: read_u32(data, optional + 36)?,
            header_size: read_u32(data, optional + 60)?,
            image_base: read_u64(data, optional + 24)?,
            sections,
        })
    }

    /// File offset of data directory entry `index`.
    fn directory(&self, index: usize) -> usize {
        self.optional + 112 + index * 8
    }

    /// The file offset holding `rva`.
    fn offset_of(&self, rva: u32) -> LoaderResult<usize> {
        self.sections
            .iter()
            .find(|section| {
                rva >= section.virtual_address
                    && rva - section.virtual_address < section.virtual_size.max(section.raw_size)
            })
            .and_then(|section| {
                usize::try_from(section.raw_offset + (rva - section.virtual_address)).ok()
            })
            .ok_or(LoaderError::Layout("address outside every section"))
    }

    /// The first RVA past every section, aligned for a new section.
    fn next_rva(&self) -> LoaderResult<u32> {
        let end = self
            .sections
            .iter()
            .map(|section| section.virtual_address + section.virtual_size.max(section.raw_size))
            .max()
            .ok_or(LoaderError::Layout("no sections"))?;
        align_up(end, self.section_alignment)
    }

    /// Whether `more` section headers fit before the first section's data.
    fn has_room_for(&self, more: usize) -> bool {
        let first_raw = self
            .sections
            .iter()
            .filter(|section| section.raw_offset > 0)
            .map(|section| section.raw_offset)
            .min()
            .unwrap_or(self.header_size)
            .min(self.header_size);
        let needed = self.table + (self.count + more) * SECTION_HEADER;
        usize::try_from(first_raw).is_ok_and(|first| needed <= first)
    }
}

/// A byte buffer laid out at a known RVA.
#[derive(Debug)]
struct Layout {
    /// RVA of the first byte.
    base: u32,
    /// The bytes so far.
    bytes: Vec<u8>,
}

impl Layout {
    /// Starts an empty buffer at `base`.
    fn new(base: u32) -> Self {
        Self {
            base,
            bytes: Vec::new(),
        }
    }

    /// RVA of the next byte.
    fn rva(&self) -> LoaderResult<u32> {
        u32::try_from(self.bytes.len())
            .ok()
            .and_then(|length| self.base.checked_add(length))
            .ok_or(LoaderError::Layout("section too large"))
    }

    /// Appends `data` and returns its RVA.
    fn put(&mut self, data: &[u8]) -> LoaderResult<u32> {
        let rva = self.rva()?;
        self.bytes.extend_from_slice(data);
        Ok(rva)
    }

    /// Appends `count` zero bytes and returns their RVA.
    fn zeros(&mut self, count: usize) -> LoaderResult<u32> {
        let rva = self.rva()?;
        self.bytes.resize(self.bytes.len() + count, 0);
        Ok(rva)
    }

    /// Appends a NUL-terminated string and returns its RVA.
    fn string(&mut self, text: &str) -> LoaderResult<u32> {
        let rva = self.put(text.as_bytes())?;
        self.bytes.push(0);
        Ok(rva)
    }

    /// Pads to a multiple of `alignment` bytes.
    fn align(&mut self, alignment: usize) {
        let length = self.bytes.len().next_multiple_of(alignment);
        self.bytes.resize(length, 0);
    }

    /// Writes a `u32` at `rva`, which must already be laid out.
    fn set_u32(&mut self, rva: u32, value: u32) -> LoaderResult<()> {
        let offset =
            usize::try_from(rva - self.base).map_err(|_| LoaderError::Layout("bad offset"))?;
        write_u32(&mut self.bytes, offset, value)
    }

    /// Writes a `u64` at `rva`, which must already be laid out.
    fn set_u64(&mut self, rva: u32, value: u64) -> LoaderResult<()> {
        let offset =
            usize::try_from(rva - self.base).map_err(|_| LoaderError::Layout("bad offset"))?;
        write_u64(&mut self.bytes, offset, value)
    }
}

/// Where the parts of `.rvdata` ended up.
#[derive(Debug)]
struct DataParts {
    /// RVA of the empty TLS callback array.
    empty_callbacks: u32,
    /// RVA of the import descriptors.
    import_descriptors: u32,
    /// RVA of the import address table.
    iat: u32,
    /// RVA of the export directory.
    export_directory: u32,
    /// Size of the export data.
    export_size: u32,
}

/// The sections appended to the image: where each starts and its bytes.
#[derive(Debug)]
struct Appended<'a> {
    /// RVA of `.rvcode`.
    code_rva: u32,
    /// The bytes of `.rvcode`.
    code: &'a [u8],
    /// RVA of `.rvdata`.
    data_rva: u32,
    /// The bytes of `.rvdata`.
    data: &'a [u8],
    /// RVA and bytes of `.rsrc`, when the icon is filed.
    resources: Option<(u32, &'a [u8])>,
}

/// Returns a prepared copy of the executable `original` named `module`,
/// bound to `runtime`, with the icon file `icon` filed as its resources
/// unless it has resources of its own or no room for a third section
/// header, and the boot record stored in it.
///
/// # Errors
///
/// Returns an error when the image is not a valid PE32+ executable, has no
/// room for two more section headers, exports by forwarding, or `icon` is
/// not a Windows icon file.
pub fn prepare_executable(
    original: &[u8],
    module: &str,
    runtime: Runtime,
    icon: Option<&[u8]>,
) -> LoaderResult<(Vec<u8>, BootRecord)> {
    let image = Image::parse(original)?;
    let headers = Headers::read(original)?;
    if !headers.has_room_for(2) {
        return Err(LoaderError::Layout("no room for two more section headers"));
    }
    let tls_field = tls_callback_field(original, &headers)?;
    let boot = BootRecord {
        entry: read_u32(original, headers.optional + 16)?,
        imports: read_u32(original, headers.directory(DIR_IMPORT))?,
        imports_size: read_u32(original, headers.directory(DIR_IMPORT) + 4)?,
        tls_callbacks: match tls_field {
            Some(offset) => read_u64(original, offset)?,
            None => 0,
        },
        image_base: headers.image_base,
    };
    let code_rva = headers.next_rva()?;
    let data_rva = align_up(code_rva + CODE_SIZE, headers.section_alignment)?;
    let exports = named_exports(&image)?;
    let mut data = Layout::new(data_rva);
    let parts = build_data(&mut data, &boot, &exports, module, runtime)?;
    let code = entry_jump(code_rva, parts.iat)?;
    let own_resources = read_u32(original, headers.directory(DIR_RESOURCE))? != 0;
    let resources = match icon.filter(|_| !own_resources && headers.has_room_for(3)) {
        Some(icon) => {
            let rva = align_up(data.rva()?, headers.section_alignment)?;
            Some((rva, icon::resources(icon, rva)?))
        }
        None => None,
    };
    let appended = Appended {
        code_rva,
        code: &code,
        data_rva,
        data: &data.bytes,
        resources: resources
            .as_ref()
            .map(|(rva, tree)| (*rva, tree.as_slice())),
    };
    let mut out = original.to_vec();
    append_sections(&mut out, &headers, &appended)?;
    rewrite_headers(&mut out, &headers, &appended, &parts)?;
    if let (Some(offset), true) = (tls_field, boot.tls_callbacks != 0) {
        write_u64(
            &mut out,
            offset,
            headers.image_base + u64::from(parts.empty_callbacks),
        )?;
    }
    Ok((out, boot))
}

/// File offset of the TLS directory's callback-array field, if there is a
/// TLS directory.
fn tls_callback_field(original: &[u8], headers: &Headers) -> LoaderResult<Option<usize>> {
    let rva = read_u32(original, headers.directory(DIR_TLS))?;
    if rva == 0 {
        return Ok(None);
    }
    Ok(Some(headers.offset_of(rva)? + 24))
}

/// The image's named exports as `(name, rva)`.
fn named_exports(image: &Image<'_>) -> LoaderResult<Vec<(String, u32)>> {
    image
        .exports()?
        .into_iter()
        .map(|export| match (export.name, export.target) {
            (Some(name), ExportTarget::Rva(rva)) => Ok((name, rva)),
            _ => Err(LoaderError::Layout(
                "only named, non-forwarded exports are supported",
            )),
        })
        .collect()
}

/// Lays out `.rvdata`: boot record, empty TLS callbacks, the import of
/// `runtime`'s entry, driver hints and the merged export directory.
fn build_data(
    data: &mut Layout,
    boot: &BootRecord,
    exports: &[(String, u32)],
    module: &str,
    runtime: Runtime,
) -> LoaderResult<DataParts> {
    data.put(&boot.encode()?)?;
    debug_assert_eq!(data.bytes.len(), BOOT_SIZE);
    let empty_callbacks = data.zeros(16)?;
    let import_descriptors = data.zeros(40)?;
    let lookup = data.zeros(16)?;
    let iat = data.zeros(16)?;
    let hint_name = data.put(&[0, 0])?;
    data.string(RUNTIME_ENTRY)?;
    data.align(2);
    let dll_name = data.string(runtime.library())?;
    data.align(4);
    data.set_u32(import_descriptors, lookup)?;
    data.set_u32(import_descriptors + 12, dll_name)?;
    data.set_u32(import_descriptors + 16, iat)?;
    data.set_u64(lookup, u64::from(hint_name))?;
    data.set_u64(iat, u64::from(hint_name))?;
    let mut entries: Vec<(String, u32)> = exports.to_vec();
    for hint in DRIVER_HINTS {
        let rva = data.put(&1_u32.to_le_bytes())?;
        entries.push((hint.to_owned(), rva));
    }
    entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let (export_directory, export_size) = build_exports(data, &entries, module)?;
    Ok(DataParts {
        empty_callbacks,
        import_descriptors,
        iat,
        export_directory,
        export_size,
    })
}

/// Lays out an export directory for `entries`, sorted by name, and returns
/// its RVA and size.
fn build_exports(
    data: &mut Layout,
    entries: &[(String, u32)],
    module: &str,
) -> LoaderResult<(u32, u32)> {
    let count =
        u32::try_from(entries.len()).map_err(|_| LoaderError::Layout("too many exports"))?;
    let directory = data.zeros(40)?;
    let functions = data.zeros(entries.len() * 4)?;
    let names = data.zeros(entries.len() * 4)?;
    let ordinals = data.zeros(entries.len() * 2)?;
    data.align(4);
    for (index, (name, rva)) in (0_u32..).zip(entries) {
        let name_rva = data.string(name)?;
        data.set_u32(functions + index * 4, *rva)?;
        data.set_u32(names + index * 4, name_rva)?;
        let ordinal = u16::try_from(index).map_err(|_| LoaderError::Layout("too many exports"))?;
        let offset = usize::try_from(ordinals + index * 2 - data.base)
            .map_err(|_| LoaderError::Layout("bad offset"))?;
        write_u16(&mut data.bytes, offset, ordinal)?;
    }
    let module_name = data.string(module)?;
    data.align(4);
    data.set_u32(directory + 12, module_name)?;
    data.set_u32(directory + 16, 1)?;
    data.set_u32(directory + 20, count)?;
    data.set_u32(directory + 24, count)?;
    data.set_u32(directory + 28, functions)?;
    data.set_u32(directory + 32, names)?;
    data.set_u32(directory + 36, ordinals)?;
    Ok((directory, data.rva()? - directory))
}

/// `.rvcode`: `jmp qword ptr [rip + disp32]` through the runtime's IAT slot,
/// padded with `int3`.
fn entry_jump(code_rva: u32, iat_rva: u32) -> LoaderResult<Vec<u8>> {
    let next = i64::from(code_rva) + 6;
    let displacement = i32::try_from(i64::from(iat_rva) - next)
        .map_err(|_| LoaderError::Layout("jump target out of range"))?;
    let mut code = vec![0xFF, 0x25];
    code.extend_from_slice(&displacement.to_le_bytes());
    code.resize(usize::try_from(CODE_SIZE).unwrap_or(16), 0xCC);
    Ok(code)
}

/// Appends the new sections' raw data and their section headers.
fn append_sections(
    out: &mut Vec<u8>,
    headers: &Headers,
    appended: &Appended<'_>,
) -> LoaderResult<()> {
    let Appended {
        code_rva,
        code,
        data_rva,
        data,
        resources,
    } = *appended;
    append_section(out, headers, 0, *b".rvcode\0", code_rva, code, CODE_FLAGS)?;
    append_section(out, headers, 1, *b".rvdata\0", data_rva, data, DATA_FLAGS)?;
    if let Some((rva, tree)) = resources {
        append_section(out, headers, 2, *b".rsrc\0\0\0", rva, tree, RESOURCE_FLAGS)?;
    }
    Ok(())
}

/// Appends one section's raw data at the end of `out`, file-aligned, and
/// its header as the `slot`th new entry of the section table.
fn append_section(
    out: &mut Vec<u8>,
    headers: &Headers,
    slot: usize,
    name: [u8; 8],
    rva: u32,
    data: &[u8],
    flags: u32,
) -> LoaderResult<()> {
    let file_end = u32::try_from(out.len()).map_err(|_| LoaderError::Layout("file too large"))?;
    let offset = align_up(file_end, headers.file_alignment)?;
    let length = u32::try_from(data.len()).map_err(|_| LoaderError::Layout("data too large"))?;
    let raw = align_up(length, headers.file_alignment)?;
    let entry = headers.table + (headers.count + slot) * SECTION_HEADER;
    write_section_header(out, entry, name, [length, rva, raw, offset], flags)?;
    let start = usize::try_from(offset).map_err(|_| LoaderError::Layout("file too large"))?;
    out.resize(start, 0);
    out.extend_from_slice(data);
    out.resize(start + usize::try_from(raw).unwrap_or(data.len()), 0);
    Ok(())
}

/// Returns a prepared copy of the library `original` and the boot record
/// stored in it. One more section holds the record and an empty TLS
/// callback array; the import directories, the entry point and the TLS
/// callbacks are detached, so Windows maps and relocates the library but
/// runs none of its code and binds none of its imports. It keeps address
/// randomisation: libraries load wherever there is room.
///
/// # Errors
///
/// Returns an error when the image is not a valid PE32+ image or has no
/// room for one more section header.
pub fn prepare_library(original: &[u8]) -> LoaderResult<(Vec<u8>, BootRecord)> {
    let headers = Headers::read(original)?;
    if !headers.has_room_for(1) {
        return Err(LoaderError::Layout("no room for one more section header"));
    }
    let tls_field = tls_callback_field(original, &headers)?;
    let boot = BootRecord {
        entry: read_u32(original, headers.optional + 16)?,
        imports: read_u32(original, headers.directory(DIR_IMPORT))?,
        imports_size: read_u32(original, headers.directory(DIR_IMPORT) + 4)?,
        tls_callbacks: match tls_field {
            Some(offset) => read_u64(original, offset)?,
            None => 0,
        },
        image_base: headers.image_base,
    };
    let data_rva = headers.next_rva()?;
    let mut data = Layout::new(data_rva);
    data.put(&boot.encode()?)?;
    let empty_callbacks = data.zeros(16)?;
    let mut out = original.to_vec();
    append_section(
        &mut out,
        &headers,
        0,
        *b".rvdata\0",
        data_rva,
        &data.bytes,
        DATA_FLAGS,
    )?;
    let optional = headers.optional;
    let count =
        u16::try_from(headers.count + 1).map_err(|_| LoaderError::Layout("too many sections"))?;
    write_u16(&mut out, optional - 20 + 2, count)?;
    write_u32(&mut out, optional + 16, 0)?;
    let data_len =
        u32::try_from(data.bytes.len()).map_err(|_| LoaderError::Layout("data too large"))?;
    write_u32(
        &mut out,
        optional + 56,
        align_up(data_rva + data_len, headers.section_alignment)?,
    )?;
    write_u32(&mut out, optional + 64, 0)?;
    for directory in [DIR_IMPORT, DIR_BOUND_IMPORT, DIR_IAT] {
        write_u32(&mut out, headers.directory(directory), 0)?;
        write_u32(&mut out, headers.directory(directory) + 4, 0)?;
    }
    if let (Some(offset), true) = (tls_field, boot.tls_callbacks != 0) {
        write_u64(
            &mut out,
            offset,
            headers.image_base + u64::from(empty_callbacks),
        )?;
    }
    Ok((out, boot))
}

/// Writes one section header: `name`, then virtual size, RVA, raw size and
/// raw offset, then `flags`.
fn write_section_header(
    out: &mut [u8],
    offset: usize,
    name: [u8; 8],
    fields: [u32; 4],
    flags: u32,
) -> LoaderResult<()> {
    write(out, offset, &name)?;
    for (index, value) in fields.iter().enumerate() {
        write_u32(out, offset + 8 + index * 4, *value)?;
    }
    write(out, offset + 24, &[0; 12])?;
    write_u32(out, offset + 36, flags)
}

/// Points the headers at the new sections: section count, entry point,
/// image size, checksum, address randomisation and the data directories.
fn rewrite_headers(
    out: &mut [u8],
    headers: &Headers,
    appended: &Appended<'_>,
    parts: &DataParts,
) -> LoaderResult<()> {
    let optional = headers.optional;
    let added = if appended.resources.is_some() { 3 } else { 2 };
    let count = u16::try_from(headers.count + added)
        .map_err(|_| LoaderError::Layout("too many sections"))?;
    write_u16(out, optional - 20 + 2, count)?;
    write_u32(out, optional + 16, appended.code_rva)?;
    let (last_rva, last) = appended
        .resources
        .unwrap_or((appended.data_rva, appended.data));
    let last_len = u32::try_from(last.len()).map_err(|_| LoaderError::Layout("data too large"))?;
    write_u32(
        out,
        optional + 56,
        align_up(last_rva + last_len, headers.section_alignment)?,
    )?;
    write_u32(out, optional + 64, 0)?;
    let characteristics = read_u16(out, optional + DLL_CHARACTERISTICS)?;
    write_u16(
        out,
        optional + DLL_CHARACTERISTICS,
        characteristics & !RANDOMISED_BASE,
    )?;
    write_u32(out, headers.directory(DIR_IMPORT), parts.import_descriptors)?;
    write_u32(out, headers.directory(DIR_IMPORT) + 4, 40)?;
    write_u32(out, headers.directory(DIR_IAT), parts.iat)?;
    write_u32(out, headers.directory(DIR_IAT) + 4, 16)?;
    write_u32(out, headers.directory(DIR_BOUND_IMPORT), 0)?;
    write_u32(out, headers.directory(DIR_BOUND_IMPORT) + 4, 0)?;
    write_u32(out, headers.directory(DIR_EXPORT), parts.export_directory)?;
    write_u32(out, headers.directory(DIR_EXPORT) + 4, parts.export_size)?;
    if let Some((rva, tree)) = appended.resources {
        let size = u32::try_from(tree.len()).map_err(|_| LoaderError::Layout("data too large"))?;
        write_u32(out, headers.directory(DIR_RESOURCE), rva)?;
        write_u32(out, headers.directory(DIR_RESOURCE) + 4, size)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use ravana_pe::{Image, Symbol};

    use super::{
        DIR_RESOURCE, Headers, RUNTIME_ENTRY, Runtime, prepare_executable, prepare_library,
    };
    use crate::BootRecord;
    use crate::bytes::{read_u32, write_u32};

    /// A Windows icon file of one picture of four bytes.
    const ICON: [u8; 26] = [
        0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0, 4, 0, 0, 0, 22, 0, 0, 0, 1, 2, 3, 4,
    ];

    /// RVA and size of the resource directory of `image`.
    fn resources(image: &[u8]) -> (u32, u32) {
        let entry = Headers::read(image).unwrap().directory(DIR_RESOURCE);
        (
            read_u32(image, entry).unwrap(),
            read_u32(image, entry + 4).unwrap(),
        )
    }

    /// Preparing this test executable gives an image that imports only the
    /// runtime's entry, enters through `.rvcode`, keeps its sections,
    /// exports the driver hints, detaches TLS callbacks and records the
    /// originals.
    #[test]
    fn prepares_this_executable() {
        let original = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let before = Image::parse(&original).unwrap();
        let (prepared, boot) =
            prepare_executable(&original, "test.exe", Runtime::Old, Some(ICON.as_slice())).unwrap();
        let after = Image::parse(&prepared).unwrap();
        let imports = after.imports().unwrap();
        assert_eq!(imports.len(), 1);
        assert_eq!(imports[0].name, Runtime::Old.library());
        let (fresh, _) = prepare_executable(&original, "test.exe", Runtime::Fresh, None).unwrap();
        assert_eq!(resources(&fresh), resources(&original));
        let fresh_imports = Image::parse(&fresh).unwrap().imports().unwrap();
        assert_eq!(fresh_imports[0].name, "ravana_runtime.dll");
        assert_ne!(Runtime::Old.format(), Runtime::Fresh.format());
        assert_eq!(
            imports[0].symbols[0].symbol,
            Symbol::Name(RUNTIME_ENTRY.to_owned())
        );
        let sections = after.sections();
        let filed =
            resources(&original) == (0, 0) && Headers::read(&original).unwrap().has_room_for(3);
        let added = if filed { 3 } else { 2 };
        assert_eq!(sections.len(), before.sections().len() + added);
        let code = sections
            .iter()
            .find(|section| section.name == ".rvcode")
            .unwrap();
        assert_eq!(after.headers().entry_point, code.virtual_address);
        assert_eq!(after.headers().dll_characteristics & 0x60, 0);
        assert_eq!(boot.entry, before.headers().entry_point);
        let exports = after.exports().unwrap();
        assert!(
            exports
                .iter()
                .any(|export| export.name.as_deref() == Some("NvOptimusEnablement"))
        );
        let data = sections
            .iter()
            .find(|section| section.name == ".rvdata")
            .unwrap();
        let stored = BootRecord::decode(after.bytes_at(data.virtual_address).unwrap()).unwrap();
        assert_eq!(stored, boot);
        let (rva, size) = resources(&prepared);
        if filed {
            let tree = sections
                .iter()
                .find(|section| section.name == ".rsrc")
                .unwrap();
            assert_eq!(rva, tree.virtual_address);
            assert_eq!(size, tree.virtual_size);
        } else {
            assert_eq!((rva, size), resources(&original));
        }
        if boot.tls_callbacks != 0 {
            assert_eq!(after.tls().unwrap().unwrap().callbacks, Vec::<u64>::new());
        }
    }

    /// An executable with resources of its own keeps them and is given no
    /// icon.
    #[test]
    fn keeps_resources_of_its_own() {
        let mut original = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let entry = Headers::read(&original).unwrap().directory(DIR_RESOURCE);
        if resources(&original) == (0, 0) {
            write_u32(&mut original, entry, 0x1000).unwrap();
            write_u32(&mut original, entry + 4, 16).unwrap();
        }
        let own = resources(&original);
        let (prepared, _) =
            prepare_executable(&original, "test.exe", Runtime::Old, Some(ICON.as_slice())).unwrap();
        assert_eq!(resources(&prepared), own);
        assert!(
            prepare_executable(
                &original,
                "test.exe",
                Runtime::Old,
                Some(b"no icon".as_slice())
            )
            .is_ok()
        );
        let entry = Headers::read(&original).unwrap().directory(DIR_RESOURCE);
        write_u32(&mut original, entry, 0).unwrap();
        write_u32(&mut original, entry + 4, 0).unwrap();
        assert!(
            prepare_executable(
                &original,
                "test.exe",
                Runtime::Old,
                Some(b"no icon".as_slice())
            )
            .is_err()
        );
    }

    /// Windows reads Ravana's icon from a prepared executable's file, as
    /// Explorer and Task Manager do and as a program reading it without
    /// mapping it does, at each size it is drawn.
    #[test]
    fn windows_reads_the_filed_icon() {
        use std::os::windows::ffi::OsStrExt;

        use windows::Win32::Foundation::{FreeLibrary, HINSTANCE};
        use windows::Win32::System::LibraryLoader::{
            FindResourceW, LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE,
            LoadLibraryExW, LoadResource, LockResource, SizeofResource,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            DestroyIcon, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW,
        };
        use windows::core::PCWSTR;

        let mut original = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let entry = Headers::read(&original).unwrap().directory(DIR_RESOURCE);
        write_u32(&mut original, entry, 0).unwrap();
        write_u32(&mut original, entry + 4, 0).unwrap();
        let icon = include_bytes!("../../../apps/ravana/ravana.ico");
        let (prepared, _) =
            prepare_executable(&original, "test.exe", Runtime::Old, Some(icon.as_slice())).unwrap();
        let path =
            std::env::temp_dir().join(format!("ravana-icon-test-{}.exe", std::process::id()));
        std::fs::write(&path, prepared).unwrap();
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let group = PCWSTR(std::ptr::without_provenance(usize::from(crate::ICON_GROUP)));
        let kind = PCWSTR(std::ptr::without_provenance(14));
        for flags in [
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
            LOAD_LIBRARY_AS_DATAFILE,
        ] {
            let module = unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, flags) }.unwrap();
            let found = unsafe { FindResourceW(Some(module), group, kind) };
            let loaded = unsafe { LoadResource(Some(module), found) }.unwrap();
            let size = unsafe { SizeofResource(Some(module), found) };
            let start = unsafe { LockResource(loaded) };
            let bytes = unsafe {
                std::slice::from_raw_parts(start.cast::<u8>(), usize::try_from(size).unwrap())
            };
            assert_eq!(bytes[..6], icon[..6]);
            for side in [16, 24, 32, 48, 64, 256] {
                let picture = unsafe {
                    LoadImageW(
                        Some(HINSTANCE(module.0)),
                        group,
                        IMAGE_ICON,
                        side,
                        side,
                        LR_DEFAULTCOLOR,
                    )
                }
                .unwrap();
                unsafe { DestroyIcon(HICON(picture.0)) }.unwrap();
            }
            unsafe { FreeLibrary(module) }.unwrap();
        }
        std::fs::remove_file(&path).unwrap();
    }

    /// A prepared library has no imports and no entry point, one more
    /// section holding its boot record, and its originals recorded.
    #[test]
    fn prepares_a_library() {
        let original = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let before = Image::parse(&original).unwrap();
        let (prepared, boot) = prepare_library(&original).unwrap();
        let after = Image::parse(&prepared).unwrap();
        assert_eq!(after.imports().unwrap().len(), 0);
        assert_eq!(after.headers().entry_point, 0);
        assert_eq!(after.sections().len(), before.sections().len() + 1);
        assert_eq!(boot.entry, before.headers().entry_point);
        assert_eq!(
            after.headers().dll_characteristics,
            before.headers().dll_characteristics
        );
        let data = after
            .sections()
            .iter()
            .find(|section| section.name == ".rvdata")
            .unwrap()
            .virtual_address;
        assert_eq!(
            BootRecord::decode(after.bytes_at(data).unwrap()).unwrap(),
            boot
        );
        if boot.tls_callbacks != 0 {
            assert_eq!(after.tls().unwrap().unwrap().callbacks, Vec::<u64>::new());
        }
    }
}
