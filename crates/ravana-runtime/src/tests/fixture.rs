//! Stand-in title libraries for the tests: small x64 DLLs written byte by
//! byte. Each export named `call_<symbol>` jumps through the address slot
//! of that import, regular or delay-loaded, so a call reaches whatever the
//! slot was bound to; other exports answer a constant. A counting image
//! also has static TLS, a TLS callback and an entry point, each counting
//! the notices it gets by reason, and an export to start threads in.

/// The base the images are linked for.
const BASE: u64 = 0x1_8000_0000;

/// Where each section starts, and the file offset of its bytes.
const TEXT: u32 = 0x1000;

/// The read-only data's section.
const RDATA: u32 = 0x2000;

/// The writable data's section.
const DATA: u32 = 0x3000;

/// The base relocations' section.
const RELOC: u32 = 0x4000;

/// One page.
const PAGE: usize = 0x1000;

/// What a stand-in title library holds.
#[derive(Debug, Clone, Default)]
pub(super) struct Title {
    /// Its imports by name: DLL and symbol.
    pub(super) imports: Vec<(String, String)>,
    /// Its delay-loaded imports by name: DLL and symbol.
    pub(super) delayed: Vec<(String, String)>,
    /// Exports that answer a constant: name and value.
    pub(super) answers: Vec<(String, u32)>,
    /// Whether it counts its notices, with static TLS, a TLS callback and
    /// an entry point.
    pub(super) counting: bool,
    /// Whether its entry point refuses the process's attach.
    pub(super) refuses: bool,
}

/// A section being written.
#[derive(Debug)]
struct Section {
    /// Its RVA.
    rva: u32,
    /// Its bytes.
    bytes: Vec<u8>,
}

impl Section {
    /// An empty section at `rva`.
    fn new(rva: u32) -> Self {
        Self {
            rva,
            bytes: Vec::new(),
        }
    }

    /// The RVA of the next byte.
    fn next(&self) -> u32 {
        self.rva + u32::try_from(self.bytes.len()).unwrap()
    }

    /// Pads to a multiple of `alignment`.
    fn align(&mut self, alignment: usize) {
        while !self.bytes.len().is_multiple_of(alignment) {
            self.bytes.push(0);
        }
    }

    /// Appends `bytes`; their RVA.
    fn put(&mut self, bytes: &[u8]) -> u32 {
        let at = self.next();
        self.bytes.extend_from_slice(bytes);
        at
    }

    /// Writes `bytes` at `rva`, inside the section.
    fn set(&mut self, rva: u32, bytes: &[u8]) {
        let at = usize::try_from(rva - self.rva).unwrap();
        self.bytes[at..at + bytes.len()].copy_from_slice(bytes);
    }
}

/// A group of imports from one DLL: its name and symbols, with the RVAs
/// of their slots once laid out.
#[derive(Debug)]
struct Group {
    /// The DLL.
    dll: String,
    /// Its symbols.
    symbols: Vec<String>,
    /// The first slot's RVA.
    slots: u32,
}

/// `imports` grouped by DLL in first-seen order.
fn groups(imports: &[(String, String)]) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for (dll, symbol) in imports {
        match groups.iter_mut().find(|group| &group.dll == dll) {
            Some(group) => group.symbols.push(symbol.clone()),
            None => groups.push(Group {
                dll: dll.clone(),
                symbols: vec![symbol.clone()],
                slots: 0,
            }),
        }
    }
    groups
}

/// Lays out the address slots of `groups` in `data`, 8 bytes each and a
/// zero after each group.
fn lay_slots(data: &mut Section, groups: &mut [Group]) {
    for group in groups {
        data.align(8);
        group.slots = data.next();
        data.put(&vec![0; 8 * (group.symbols.len() + 1)]);
    }
}

/// The RVA of the slot of `symbol` of `dll` in `groups`.
fn slot_of(groups: &[Group], dll: &str, symbol: &str) -> Option<u32> {
    groups
        .iter()
        .find(|group| group.dll == dll)
        .and_then(|group| {
            let index = group.symbols.iter().position(|known| known == symbol)?;
            Some(group.slots + 8 * u32::try_from(index).ok()?)
        })
}

/// Writes the lookup table of `group` into `rdata` (hint and name entries
/// first), copying each entry into its slot in `data` too when `fill`;
/// the table's RVA and the DLL name's.
fn lookup_table(rdata: &mut Section, data: &mut Section, group: &Group, fill: bool) -> (u32, u32) {
    let mut entries = Vec::new();
    for symbol in &group.symbols {
        rdata.align(2);
        let mut entry = vec![0, 0];
        entry.extend(symbol.as_bytes());
        entry.push(0);
        entries.push(rdata.put(&entry));
    }
    let name = rdata.put(&[group.dll.as_bytes(), &[0]].concat());
    rdata.align(8);
    let table = rdata.next();
    for (index, entry) in entries.iter().enumerate() {
        let value = u64::from(*entry).to_le_bytes();
        rdata.put(&value);
        if fill {
            data.set(group.slots + 8 * u32::try_from(index).unwrap(), &value);
        }
    }
    rdata.put(&[0; 8]);
    (table, name)
}

/// The code of an export that jumps through the slot at `slot`, placed at
/// `at`.
fn jump_through(at: u32, slot: u32) -> Vec<u8> {
    let distance = i64::from(slot) - i64::from(at + 6);
    let mut code = vec![0xFF, 0x25];
    code.extend(i32::try_from(distance).unwrap().to_le_bytes());
    code
}

/// The code at `at` that counts a notice by its reason in the four
/// counters at `counters`, then returns 1 when `answer` (an entry point),
/// or nothing (a TLS callback); `refuse_attach` makes an entry point
/// answer 0 to the process's attach.
fn counter_code(at: u32, counters: u32, answer: bool, refuse_attach: bool) -> Vec<u8> {
    let mut code = vec![0x89, 0xD0, 0x48, 0x8D, 0x0D];
    let distance = i64::from(counters) - i64::from(at + 9);
    code.extend(i32::try_from(distance).unwrap().to_le_bytes());
    code.extend([0xF0, 0xFF, 0x04, 0x81]);
    if answer {
        if refuse_attach {
            code.extend([0x31, 0xC0, 0x83, 0xFA, 0x01, 0x0F, 0x95, 0xC0, 0xC3]);
        } else {
            code.extend([0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);
        }
    } else {
        code.push(0xC3);
    }
    code
}

/// The export directory of the image `name` with `exports` (name, RVA),
/// written into `rdata`; its RVA and size.
fn export_directory(rdata: &mut Section, name: &str, exports: &mut [(String, u32)]) -> (u32, u32) {
    exports.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    rdata.align(4);
    let start = rdata.next();
    let count = u32::try_from(exports.len()).unwrap();
    let directory = rdata.put(&[0; 40]);
    let functions = rdata.next();
    for (_, rva) in exports.iter() {
        rdata.put(&rva.to_le_bytes());
    }
    let ordinals = rdata.next();
    for index in 0..exports.len() {
        rdata.put(&u16::try_from(index).unwrap().to_le_bytes());
    }
    rdata.align(4);
    let names = rdata.next();
    rdata.put(&vec![0; 4 * exports.len()]);
    let mut name_rvas = Vec::new();
    for (export, _) in exports.iter() {
        name_rvas.push(rdata.put(&[export.as_bytes(), &[0]].concat()));
    }
    for (index, rva) in name_rvas.iter().enumerate() {
        rdata.set(
            names + 4 * u32::try_from(index).unwrap(),
            &rva.to_le_bytes(),
        );
    }
    let own_name = rdata.put(&[name.as_bytes(), &[0]].concat());
    let mut header = Vec::new();
    header.extend([0_u8; 12]);
    header.extend(own_name.to_le_bytes());
    header.extend(1_u32.to_le_bytes());
    header.extend(count.to_le_bytes());
    header.extend(count.to_le_bytes());
    header.extend(functions.to_le_bytes());
    header.extend(names.to_le_bytes());
    header.extend(ordinals.to_le_bytes());
    rdata.set(directory, &header);
    (start, rdata.next() - start)
}

/// The image's bytes: headers, the four sections and the data
/// directories `directories` (index, RVA, size), with `entry` as its
/// entry point.
fn assemble(sections: [&Section; 4], directories: &[(usize, u32, u32)], entry: u32) -> Vec<u8> {
    let mut out = vec![0_u8; PAGE];
    out[..2].copy_from_slice(b"MZ");
    out[0x3C..0x40].copy_from_slice(&0x40_u32.to_le_bytes());
    out[0x40..0x44].copy_from_slice(b"PE\0\0");
    let file = 0x44;
    out[file..file + 2].copy_from_slice(&0x8664_u16.to_le_bytes());
    out[file + 2..file + 4].copy_from_slice(&4_u16.to_le_bytes());
    out[file + 16..file + 18].copy_from_slice(&0xF0_u16.to_le_bytes());
    out[file + 18..file + 20].copy_from_slice(&0x2022_u16.to_le_bytes());
    let optional = file + 20;
    let mut header = Vec::new();
    header.extend(0x20B_u16.to_le_bytes());
    header.extend([14, 0]);
    header.extend([0_u8; 12]);
    header.extend(entry.to_le_bytes());
    header.extend(TEXT.to_le_bytes());
    header.extend(BASE.to_le_bytes());
    header.extend(0x1000_u32.to_le_bytes());
    header.extend(0x1000_u32.to_le_bytes());
    header.extend([6, 0, 0, 0, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
    header.extend(0x5000_u32.to_le_bytes());
    header.extend(0x1000_u32.to_le_bytes());
    header.extend(0_u32.to_le_bytes());
    header.extend(2_u16.to_le_bytes());
    header.extend(0x160_u16.to_le_bytes());
    for size in [0x10_0000_u64, 0x1000, 0x10_0000, 0x1000] {
        header.extend(size.to_le_bytes());
    }
    header.extend(0_u32.to_le_bytes());
    header.extend(16_u32.to_le_bytes());
    let mut table = [(0_u32, 0_u32); 16];
    for &(index, rva, size) in directories {
        table[index] = (rva, size);
    }
    for (rva, size) in table {
        header.extend(rva.to_le_bytes());
        header.extend(size.to_le_bytes());
    }
    assert_eq!(header.len(), 0xF0);
    out[optional..optional + 0xF0].copy_from_slice(&header);
    let flags = [0x6000_0020_u32, 0x4000_0040, 0xC000_0040, 0x4200_0040];
    let names = [
        *b".text\0\0\0",
        *b".rdata\0\0",
        *b".data\0\0\0",
        *b".reloc\0\0",
    ];
    for (index, section) in sections.iter().enumerate() {
        let at = optional + 0xF0 + index * 40;
        let length = u32::try_from(section.bytes.len()).unwrap().max(1);
        let raw = length.next_multiple_of(0x1000);
        out[at..at + 8].copy_from_slice(&names[index]);
        out[at + 8..at + 12].copy_from_slice(&length.to_le_bytes());
        out[at + 12..at + 16].copy_from_slice(&section.rva.to_le_bytes());
        out[at + 16..at + 20].copy_from_slice(&raw.to_le_bytes());
        out[at + 20..at + 24].copy_from_slice(&section.rva.to_le_bytes());
        out[at + 36..at + 40].copy_from_slice(&flags[index].to_le_bytes());
        let mut bytes = section.bytes.clone();
        bytes.resize(usize::try_from(raw).unwrap(), 0);
        out.extend(bytes);
    }
    out
}

/// The exports a counting image adds, and the code behind them, written
/// into `text` with its counters and static TLS in `data`; the entry
/// point, the TLS callback's RVA and the TLS template's bounds and index.
fn counting(
    title: &Title,
    text: &mut Section,
    data: &mut Section,
    exports: &mut Vec<(String, u32)>,
) -> (u32, u32, [u32; 3]) {
    data.align(16);
    let main_counts = data.put(&[0; 16]);
    let tls_counts = data.put(&[0; 16]);
    let template = data.put(&[0x5A; 16]);
    let template_end = data.next();
    let index = data.put(&[0; 8]);
    text.align(16);
    let entry = text.next();
    text.put(&counter_code(entry, main_counts, true, title.refuses));
    text.align(16);
    let callback = text.next();
    text.put(&counter_code(callback, tls_counts, false, false));
    text.align(16);
    let thread_start = text.put(&[0x31, 0xC0, 0xC3]);
    exports.push((String::from("MainCounts"), main_counts));
    exports.push((String::from("TlsCounts"), tls_counts));
    exports.push((String::from("ThreadStart"), thread_start));
    (entry, callback, [template, template_end, index])
}

/// The TLS directory over the template `tls` (start, end, index) with
/// the callback at `callback`, written into `rdata`; its RVA and the RVAs
/// of the fields a rebase must move.
fn tls_directory(rdata: &mut Section, tls: [u32; 3], callback: u32) -> (u32, Vec<u32>) {
    rdata.align(8);
    let array = rdata.put(&(BASE + u64::from(callback)).to_le_bytes());
    rdata.put(&[0; 8]);
    let directory = rdata.next();
    for rva in [tls[0], tls[1], tls[2], array] {
        rdata.put(&(BASE + u64::from(rva)).to_le_bytes());
    }
    rdata.put(&[0; 8]);
    let moved = vec![
        array,
        directory,
        directory + 8,
        directory + 16,
        directory + 24,
    ];
    (directory, moved)
}

/// The base relocations of the 64-bit addresses at `fields`, all in one
/// page of `rdata`.
fn relocations(fields: &[u32]) -> Vec<u8> {
    let mut entries: Vec<u16> = fields
        .iter()
        .map(|&field| 0xA000 | u16::try_from(field - RDATA).unwrap())
        .collect();
    if entries.len() % 2 == 1 {
        entries.push(0);
    }
    let mut block = Vec::new();
    block.extend(RDATA.to_le_bytes());
    block.extend(u32::try_from(8 + 2 * entries.len()).unwrap().to_le_bytes());
    for entry in entries {
        block.extend(entry.to_le_bytes());
    }
    block
}

impl Title {
    /// The DLL's bytes, its own name `name`.
    pub(super) fn bytes(&self, name: &str) -> Vec<u8> {
        let mut text = Section::new(TEXT);
        let mut rdata = Section::new(RDATA);
        let mut data = Section::new(DATA);
        let mut regular = groups(&self.imports);
        let mut delayed = groups(&self.delayed);
        lay_slots(&mut data, &mut regular);
        let first_slot = regular.first().map_or(0, |group| group.slots);
        let slot_bytes = data.next() - first_slot;
        lay_slots(&mut data, &mut delayed);
        let handles: Vec<u32> = delayed.iter().map(|_| data.put(&[0; 8])).collect();
        let mut exports = Vec::new();
        for (dll, symbol) in self.imports.iter().chain(&self.delayed) {
            let slot = slot_of(&regular, dll, symbol)
                .or_else(|| slot_of(&delayed, dll, symbol))
                .unwrap();
            text.align(16);
            let at = text.next();
            text.put(&jump_through(at, slot));
            exports.push((format!("call_{symbol}"), at));
        }
        for (export, value) in &self.answers {
            text.align(16);
            let mut code = vec![0xB8];
            code.extend(value.to_le_bytes());
            code.push(0xC3);
            exports.push((export.clone(), text.put(&code)));
        }
        let (entry, tls) = if self.counting {
            let (entry, callback, template) = counting(self, &mut text, &mut data, &mut exports);
            (entry, Some((callback, template)))
        } else {
            (0, None)
        };
        let mut descriptors = Vec::new();
        for group in &regular {
            let (table, dll) = lookup_table(&mut rdata, &mut data, group, true);
            descriptors.push([table, 0, 0, dll, group.slots]);
        }
        let mut delay_descriptors = Vec::new();
        for (group, handle) in delayed.iter().zip(&handles) {
            let (table, dll) = lookup_table(&mut rdata, &mut data, group, false);
            delay_descriptors.push([1, dll, *handle, group.slots, table, 0, 0, 0]);
        }
        rdata.align(4);
        let import_directory = rdata.next();
        for descriptor in descriptors.iter().chain(std::iter::once(&[0; 5])) {
            for field in descriptor {
                rdata.put(&field.to_le_bytes());
            }
        }
        let delay_directory = rdata.next();
        for descriptor in delay_descriptors.iter().chain(std::iter::once(&[0; 8])) {
            for field in descriptor {
                rdata.put(&field.to_le_bytes());
            }
        }
        let (export_rva, export_size) = export_directory(&mut rdata, name, &mut exports);
        let mut directories = vec![(0, export_rva, export_size)];
        if !regular.is_empty() {
            directories.push((
                1,
                import_directory,
                20 * u32::try_from(regular.len() + 1).unwrap(),
            ));
            directories.push((12, first_slot, slot_bytes));
        }
        if !delayed.is_empty() {
            directories.push((
                13,
                delay_directory,
                32 * u32::try_from(delayed.len() + 1).unwrap(),
            ));
        }
        let mut moved = Vec::new();
        if let Some((callback, template)) = tls {
            let (directory, fields) = tls_directory(&mut rdata, template, callback);
            directories.push((9, directory, 40));
            moved = fields;
        }
        let mut reloc = Section::new(RELOC);
        if !moved.is_empty() {
            let block = relocations(&moved);
            directories.push((5, RELOC, u32::try_from(block.len()).unwrap()));
            reloc.put(&block);
        }
        assemble([&text, &rdata, &data, &reloc], &directories, entry)
    }
}
