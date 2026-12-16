//! The search of an image's code for the console's instructions, and how
//! each one found is rewritten. Bytes that may start one are found first.
//! Then the run of code holding them is decoded from its start, a function
//! of the image's exception table or the code between two of them, and a
//! site counts only where an instruction of that decoding starts, so bytes
//! inside another instruction are never taken for one.
//!
//! A site becomes a five-byte jump to its stub. A site that long or longer
//! is replaced alone; a shorter one takes the instructions after it into
//! its stub, up to the jump's end; a `CLZERO` that heads its own loop
//! takes the whole loop. Instructions are taken only out of a function
//! with no computed jump and no exception handler, and only where no
//! branch, table or pointer of the image may enter one of them.

use iced_x86::{
    Code, Decoder, DecoderOptions, FlowControl, Instruction, OpKind, Register, RflagsBits,
};
use ravana_sys::cpu::Extension;
use ravana_sys::patch::rel32;

use crate::cpu::sse4a::{self, Sse4a};

/// The bytes of the jump a site becomes.
pub(super) const JUMP: u32 = 5;

/// The longest instruction.
const LONGEST: usize = 15;

/// The farthest a short branch reaches either way, and a little more.
const SHORT_REACH: u32 = 130;

/// The flags arithmetic writes: overflow, sign, zero, adjust, carry and
/// parity.
const ARITHMETIC: u32 = RflagsBits::OF
    | RflagsBits::SF
    | RflagsBits::ZF
    | RflagsBits::AF
    | RflagsBits::CF
    | RflagsBits::PF;

/// Unwind data's flags for an exception handler and a termination handler.
const HANDLERS: u8 = 0x3;

/// Unwind data's flag for data chained to another function's.
const CHAINED: u8 = 0x4;

/// The most links of chained unwind data followed.
const CHAIN_LINKS: usize = 32;

/// The bit of an exception table entry's unwind address that makes it the
/// address of another entry.
const INDIRECT: u32 = 1;

/// The bytes of an exception table entry.
const ENTRY: usize = 12;

/// A relocation's type for a 64-bit pointer.
const POINTER: u16 = 10;

/// `IMAGE_SCN_MEM_EXECUTE`.
const EXECUTE: u32 = 0x2000_0000;

/// `IMAGE_SCN_MEM_READ`.
const READ: u32 = 0x4000_0000;

/// The data directory of the exception table.
const EXCEPTIONS: usize = 3;

/// The data directory of the relocations.
const RELOCATIONS: usize = 5;

/// The optional header's magic of a 64-bit image.
const IMAGE_64: u16 = 0x20B;

/// A section as an image's headers describe it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SectionHeader {
    /// Its address from the image's base.
    pub(super) rva: u32,
    /// The bytes of it the file holds, past which it is zero: its virtual
    /// size, cut to its raw data.
    pub(super) length: u32,
    /// Where its raw data starts in the file.
    pub(super) file_at: u32,
    /// Whether it may be read.
    pub(super) readable: bool,
    /// Whether it holds code.
    pub(super) code: bool,
}

/// What the search reads of an image's headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Headers {
    /// The base its file's pointers are made for.
    pub(super) preferred: u64,
    /// Its sections.
    pub(super) sections: Vec<SectionHeader>,
    /// The address and size of its exception table.
    pub(super) exceptions: (u32, u32),
    /// The address and size of its relocations.
    pub(super) relocations: (u32, u32),
}

/// The `u16` at `at` in `bytes`.
fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// The `u32` at `at` in `bytes`.
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// The `u64` at `at` in `bytes`.
fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// The section whose header is at `at` in `bytes`.
fn section_header(bytes: &[u8], at: usize) -> Option<SectionHeader> {
    let virtual_size = u32_at(bytes, at + 8)?;
    let raw = u32_at(bytes, at + 16)?;
    let characteristics = u32_at(bytes, at + 36)?;
    Some(SectionHeader {
        rva: u32_at(bytes, at + 12)?,
        length: if virtual_size == 0 {
            raw
        } else {
            virtual_size.min(raw)
        },
        file_at: u32_at(bytes, at + 20)?,
        readable: characteristics & READ != 0,
        code: characteristics & EXECUTE != 0,
    })
}

impl Headers {
    /// The headers at the start of `bytes`, an image's first page or its
    /// file; `None` when they are not a 64-bit image's.
    pub(super) fn read(bytes: &[u8]) -> Option<Self> {
        let pe = usize::try_from(u32_at(bytes, 0x3C)?).ok()?;
        if bytes.get(pe..pe + 4)? != b"PE\0\0" {
            return None;
        }
        let optional = pe + 24;
        if u16_at(bytes, optional)? != IMAGE_64 {
            return None;
        }
        let count = usize::from(u16_at(bytes, pe + 6)?);
        let table = optional + usize::from(u16_at(bytes, pe + 20)?);
        let directories = usize::try_from(u32_at(bytes, optional + 108)?).ok()?;
        let directory = |index: usize| {
            let at = optional + 112 + 8 * index;
            (index < directories)
                .then(|| Some((u32_at(bytes, at)?, u32_at(bytes, at + 4)?)))
                .flatten()
                .unwrap_or((0, 0))
        };
        let sections = (0..count)
            .map(|index| section_header(bytes, table + 40 * index))
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            preferred: u64_at(bytes, optional + 24)?,
            sections,
            exceptions: directory(EXCEPTIONS),
            relocations: directory(RELOCATIONS),
        })
    }
}

/// A readable section of an image.
#[derive(Debug, Clone, Copy)]
pub(super) struct Section<'a> {
    /// Its address from the image's base.
    pub(super) rva: u32,
    /// Its bytes.
    pub(super) bytes: &'a [u8],
    /// Whether it holds code.
    pub(super) code: bool,
}

impl Section<'_> {
    /// The address past its last byte.
    fn end(&self) -> u32 {
        let length = u32::try_from(self.bytes.len()).unwrap_or(u32::MAX);
        self.rva.saturating_add(length)
    }
}

/// A function of an image's exception table, as addresses from its base.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Function {
    /// Its first byte.
    pub(super) start: u32,
    /// Past its last byte.
    pub(super) end: u32,
    /// Its unwind data.
    pub(super) unwind: u32,
}

/// An image as the search reads it.
#[derive(Debug)]
pub(super) struct Image<'a> {
    /// The address its own pointers hold it at.
    pub(super) base: u64,
    /// Its readable sections.
    pub(super) sections: Vec<Section<'a>>,
    /// The functions of its exception table, by start.
    pub(super) functions: Vec<Function>,
    /// The addresses from the base of the 64-bit pointers its relocations
    /// name.
    pub(super) pointers: Vec<u32>,
}

impl<'a> Image<'a> {
    /// The image at `base` whose readable sections are `sections`, with
    /// the exception table and relocations `headers` names.
    pub(super) fn new(base: u64, sections: Vec<Section<'a>>, headers: &Headers) -> Self {
        let mut image = Self {
            base,
            sections,
            functions: Vec::new(),
            pointers: Vec::new(),
        };
        image.functions = image.read_functions(headers.exceptions);
        image.pointers = image.read_pointers(headers.relocations);
        image
    }

    /// The section holding `rva`.
    fn section(&self, rva: u32) -> Option<&Section<'a>> {
        self.sections
            .iter()
            .find(|section| section.rva <= rva && rva < section.end())
    }

    /// The `length` bytes at `rva`, all in one section.
    pub(super) fn bytes(&self, rva: u32, length: usize) -> Option<&'a [u8]> {
        let section = self.section(rva)?;
        let at = usize::try_from(rva - section.rva).ok()?;
        section.bytes.get(at..at.checked_add(length)?)
    }

    /// Up to `length` bytes at `rva`, cut at its section's end.
    pub(super) fn bytes_upto(&self, rva: u32, length: usize) -> &'a [u8] {
        let Some(section) = self.section(rva) else {
            return &[];
        };
        let at = usize::try_from(rva - section.rva).unwrap_or(usize::MAX);
        let end = at.saturating_add(length).min(section.bytes.len());
        section.bytes.get(at..end).unwrap_or(&[])
    }

    /// The `u32` at `rva`.
    fn word(&self, rva: u32) -> Option<u32> {
        Some(u32::from_le_bytes(*self.bytes(rva, 4)?.first_chunk()?))
    }

    /// The functions of the exception table at `table`, its address and
    /// size, by start; an entry naming another entry takes that one's
    /// unwind data.
    fn read_functions(&self, (rva, size): (u32, u32)) -> Vec<Function> {
        let Some(entries) = self.bytes(rva, usize::try_from(size).unwrap_or(0)) else {
            return Vec::new();
        };
        let mut functions: Vec<Function> = entries
            .as_chunks::<ENTRY>()
            .0
            .iter()
            .filter_map(|entry| {
                let start = u32_at(entry, 0)?;
                let end = u32_at(entry, 4)?;
                let mut unwind = u32_at(entry, 8)?;
                if unwind & INDIRECT != 0 {
                    unwind = self.word((unwind - INDIRECT).checked_add(8)?)?;
                }
                (start < end).then_some(Function { start, end, unwind })
            })
            .collect();
        functions.sort_unstable();
        functions
    }

    /// The addresses of the 64-bit pointers the relocations at `blocks`,
    /// their address and size, name.
    fn read_pointers(&self, (rva, size): (u32, u32)) -> Vec<u32> {
        let Some(blocks) = self.bytes(rva, usize::try_from(size).unwrap_or(0)) else {
            return Vec::new();
        };
        let mut pointers = Vec::new();
        let mut at = 0;
        while let (Some(page), Some(length)) = (u32_at(blocks, at), u32_at(blocks, at + 4)) {
            let length = usize::try_from(length).unwrap_or(0);
            if length < 8 {
                break;
            }
            let entries = blocks.get(at + 8..at + length).unwrap_or(&[]);
            for &entry in entries.as_chunks::<2>().0 {
                let entry = u16::from_le_bytes(entry);
                if entry >> 12 == POINTER {
                    pointers.push(page + u32::from(entry & 0xFFF));
                }
            }
            at += length;
        }
        pointers
    }
}

/// A console instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// `CLZERO`: zeroes the 64-byte line holding the address in `rax`, or
    /// in `eax` after an address-size prefix.
    Clzero {
        /// Whether the address is `eax`'s.
        narrow: bool,
    },
    /// `MONITORX`: arms the monitor on the line holding the address in
    /// `rax`, or in `eax`.
    Monitorx {
        /// Whether the address is `eax`'s.
        narrow: bool,
    },
    /// `MWAITX`: waits for the armed line to be written, or for the ticks
    /// in `ebx` where `ecx` asks.
    Mwaitx,
    /// `RDPRU`: reads the processor's counter `ecx` names into `edx:eax`.
    Rdpru,
    /// An SSE4a bit-field instruction, `EXTRQ` or `INSERTQ`.
    Sse4a(Sse4a),
}

impl Kind {
    /// The extension a processor runs it with.
    pub(super) const fn extension(self) -> Extension {
        match self {
            Self::Clzero { .. } => Extension::Clzero,
            Self::Monitorx { .. } | Self::Mwaitx => Extension::MonitorX,
            Self::Rdpru => Extension::Rdpru,
            Self::Sse4a(_) => Extension::Sse4a,
        }
    }

    /// Its name in the log.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Clzero { .. } => "CLZERO",
            Self::Monitorx { .. } => "MONITORX",
            Self::Mwaitx => "MWAITX",
            Self::Rdpru => "RDPRU",
            Self::Sse4a(Sse4a::Extract { .. }) => "EXTRQ",
            Self::Sse4a(_) => "INSERTQ",
        }
    }
}

/// A run of code decoded from its start: a function of the exception
/// table, or the code between two of them.
#[derive(Debug)]
pub(super) struct Run {
    /// Its first byte's address from the image's base.
    pub(super) start: u32,
    /// The function's unwind data, for a function of the exception table.
    pub(super) unwind: Option<u32>,
    /// Its instructions, in order.
    pub(super) code: Vec<Instruction>,
}

impl Run {
    /// The place among its instructions of the one starting at `rva`.
    pub(super) fn at(&self, rva: u32) -> Option<usize> {
        self.code
            .binary_search_by_key(&u64::from(rva), Instruction::ip)
            .ok()
    }
}

/// A console instruction where the decoding of its run starts one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Site {
    /// Its address from the image's base.
    pub(super) rva: u32,
    /// Its bytes.
    pub(super) length: u32,
    /// What it is.
    pub(super) kind: Kind,
    /// Its run, by its place among the search's runs.
    pub(super) run: usize,
}

/// The sites of an image and the runs of code holding them.
#[derive(Debug, Default)]
pub(super) struct Found {
    /// The sites, by address.
    pub(super) sites: Vec<Site>,
    /// The runs holding them.
    pub(super) runs: Vec<Run>,
}

/// The offsets in `bytes` where a console instruction may start: `0F 01`
/// then `FA` to `FD`, alone or after an address-size prefix, and `0F 78`
/// or `0F 79` after `66` or `F2`, a REX prefix between or not.
fn candidates(bytes: &[u8]) -> Vec<usize> {
    let mut found = Vec::new();
    for at in memchr::memchr_iter(0x0F, bytes) {
        if at + 2 >= bytes.len() {
            break;
        }
        let before = |back: usize| at.checked_sub(back).map(|place| (place, bytes[place]));
        match (bytes[at + 1], bytes[at + 2]) {
            (0x01, 0xFA..=0xFD) => {
                found.push(at);
                found.extend(
                    before(1)
                        .filter(|&(_, byte)| byte == 0x67)
                        .map(|(place, _)| place),
                );
            }
            (0x78 | 0x79, _) => {
                let prefix = |byte: u8| byte == 0x66 || byte == 0xF2;
                found.extend(
                    before(1)
                        .filter(|&(_, byte)| prefix(byte))
                        .map(|(place, _)| place),
                );
                let rex = before(1).is_some_and(|(_, byte)| (0x40..=0x4F).contains(&byte));
                if rex {
                    found.extend(
                        before(2)
                            .filter(|&(_, byte)| prefix(byte))
                            .map(|(place, _)| place),
                    );
                }
            }
            _ => {}
        }
    }
    found
}

/// The instruction at `rva`; `None` where it does not decode.
fn decode_at(image: &Image<'_>, rva: u32) -> Option<Instruction> {
    let bytes = image.bytes_upto(rva, LONGEST);
    let instruction = Decoder::with_ip(64, bytes, u64::from(rva), DecoderOptions::NONE).decode();
    (!instruction.is_invalid()).then_some(instruction)
}

/// What console instruction `instruction` is, `bytes` from its first; an
/// SSE4a instruction only where Ravana's own decoding of it agrees.
fn classify(instruction: &Instruction, bytes: &[u8]) -> Option<Kind> {
    Some(match instruction.code() {
        Code::Clzeroq => Kind::Clzero { narrow: false },
        Code::Clzerod => Kind::Clzero { narrow: true },
        Code::Monitorxq => Kind::Monitorx { narrow: false },
        Code::Monitorxd => Kind::Monitorx { narrow: true },
        Code::Mwaitx => Kind::Mwaitx,
        Code::Rdpru => Kind::Rdpru,
        Code::Insertq_xmm_xmm_imm8_imm8
        | Code::Insertq_xmm_xmm
        | Code::Extrq_xmm_imm8_imm8
        | Code::Extrq_xmm_xmm => {
            let mut code = [0_u8; 16];
            for (slot, &byte) in code.iter_mut().zip(bytes) {
                *slot = byte;
            }
            let (decoded, length) = sse4a::decode(&code)?;
            if usize::from(length) != instruction.len() {
                return None;
            }
            Kind::Sse4a(decoded)
        }
        _ => return None,
    })
}

/// The run holding `rva` in `section`: the function of the exception table
/// holding it, with its unwind data, or else the code between the
/// functions around it; its start and end.
fn bounds(image: &Image<'_>, section: &Section<'_>, rva: u32) -> (u32, u32, Option<u32>) {
    let after = image
        .functions
        .partition_point(|function| function.start <= rva);
    let before = after
        .checked_sub(1)
        .and_then(|index| image.functions.get(index));
    if let Some(function) = before.filter(|function| rva < function.end) {
        let start = function.start.max(section.rva);
        return (
            start,
            function.end.min(section.end()),
            Some(function.unwind),
        );
    }
    let start = before
        .map_or(section.rva, |function| function.end)
        .max(section.rva);
    let end = image
        .functions
        .get(after)
        .map_or(section.end(), |function| function.start)
        .min(section.end());
    (start, end, None)
}

/// The run from `start` to `end`, decoded.
fn decode_run(image: &Image<'_>, start: u32, end: u32, unwind: Option<u32>) -> Run {
    let length = usize::try_from(end.saturating_sub(start)).unwrap_or(0);
    let bytes = image.bytes_upto(start, length);
    let mut decoder = Decoder::with_ip(64, bytes, u64::from(start), DecoderOptions::NONE);
    let mut code = Vec::new();
    let mut instruction = Instruction::default();
    while decoder.can_decode() {
        decoder.decode_out(&mut instruction);
        code.push(instruction);
    }
    Run {
        start,
        unwind,
        code,
    }
}

impl Found {
    /// Adds the site at `rva` in `section`, thought to be `kind`, where the
    /// decoding of its run starts an instruction there of that kind.
    fn add(&mut self, image: &Image<'_>, section: &Section<'_>, rva: u32, kind: Kind) {
        let (start, end, unwind) = bounds(image, section, rva);
        let run = if let Some(known) = self.runs.iter().position(|run| run.start == start) {
            known
        } else {
            self.runs.push(decode_run(image, start, end, unwind));
            self.runs.len() - 1
        };
        let Some(instruction) = self.runs[run]
            .at(rva)
            .map(|index| self.runs[run].code[index])
        else {
            return;
        };
        let bytes = image.bytes_upto(rva, LONGEST);
        let repeated = self.sites.iter().any(|site| site.rva == rva);
        let Ok(length) = u32::try_from(instruction.len()) else {
            return;
        };
        if classify(&instruction, bytes) == Some(kind) && !repeated {
            self.sites.push(Site {
                rva,
                length,
                kind,
                run,
            });
        }
    }

    /// Whether a site follows right at `rva`.
    fn site_at(&self, rva: u32) -> bool {
        self.sites
            .binary_search_by_key(&rva, |site| site.rva)
            .is_ok()
    }
}

/// The sites in the code sections of `image`, by address.
pub(super) fn find(image: &Image<'_>) -> Found {
    let mut found = Found::default();
    for section in image.sections.iter().filter(|section| section.code) {
        for offset in candidates(section.bytes) {
            let Some(rva) = u32::try_from(offset)
                .ok()
                .and_then(|offset| section.rva.checked_add(offset))
            else {
                continue;
            };
            let bytes = image.bytes_upto(rva, LONGEST);
            let kind = decode_at(image, rva).and_then(|instruction| classify(&instruction, bytes));
            if let Some(kind) = kind {
                found.add(image, section, rva, kind);
            }
        }
    }
    found.sites.sort_unstable_by_key(|site| site.rva);
    found
}

/// How a site is rewritten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Plan {
    /// The instruction alone, five bytes or more, becomes the jump.
    Alone,
    /// A `CLZERO` loop, `clzero`, `add rax, 64`, `cmp rax, limit` and `jb`
    /// back to it, becomes the jump to a stub that runs it whole.
    Loop {
        /// The register the loop compares `rax` with.
        limit: u8,
        /// The address after the loop.
        end: u32,
    },
    /// The instruction and the instructions after it up to `end` become
    /// the jump; those after it run, moved, in the stub.
    Moved {
        /// The addresses of the instructions moved.
        moved: Vec<u32>,
        /// The address after them.
        end: u32,
        /// Whether the stub keeps the flags: the instruction after a
        /// `CLZERO` reads one or leaves one as it was.
        keep_flags: bool,
    },
    /// A `MONITORX` whose wait arms nothing becomes a no-op of its length.
    Nothing,
    /// An `RDPRU` becomes `rdtsc` and a `nop`: the time-stamp counter
    /// stands in for every counter, as the handler gives it.
    Clock,
}

impl Plan {
    /// The address after the bytes the site's jump covers.
    pub(super) fn end(&self, site: &Site) -> u32 {
        match self {
            Self::Alone | Self::Nothing | Self::Clock => site.rva + site.length,
            Self::Loop { end, .. } | Self::Moved { end, .. } => *end,
        }
    }

    /// The addresses of the instructions moved into the stub.
    pub(super) fn moved(&self) -> &[u32] {
        match self {
            Self::Moved { moved, .. } => moved,
            _ => &[],
        }
    }

    /// The instructions after the site that its jump covers, which no
    /// branch may enter.
    pub(super) fn covered(&self, site: &Site, run: &Run) -> Vec<u32> {
        match self {
            Self::Alone | Self::Nothing | Self::Clock => Vec::new(),
            Self::Moved { moved, .. } => moved.clone(),
            Self::Loop { end, .. } => run.at(site.rva).map_or_else(Vec::new, |index| {
                run.code
                    .iter()
                    .skip(index + 1)
                    .take_while(|instruction| instruction.ip() < u64::from(*end))
                    .filter_map(|instruction| u32::try_from(instruction.ip()).ok())
                    .collect()
            }),
        }
    }
}

/// The limit register and the address after the loop, when the
/// instructions from `index` in `run` are a `CLZERO` loop: `clzero`, `add
/// rax, 64`, `cmp rax, limit` and `jb` back to the `CLZERO` at `site`.
fn zeroing_loop(run: &Run, index: usize, site: u32) -> Option<(u8, u32)> {
    let [add, compare, back] = run.code.get(index + 1..index + 4)? else {
        return None;
    };
    let adds = matches!(
        add.code(),
        Code::Add_rm64_imm8 | Code::Add_rm64_imm32 | Code::Add_RAX_imm32
    ) && add.op0_kind() == OpKind::Register
        && add.op0_register() == Register::RAX
        && add.try_immediate(1).is_ok_and(|step| step == 64);
    let limit = compare.op1_register();
    let compares = matches!(compare.code(), Code::Cmp_rm64_r64 | Code::Cmp_r64_rm64)
        && compare.op0_kind() == OpKind::Register
        && compare.op1_kind() == OpKind::Register
        && compare.op0_register() == Register::RAX
        && limit.is_gpr64()
        && !matches!(limit, Register::RAX | Register::RSP);
    let loops = matches!(back.code(), Code::Jb_rel8_64 | Code::Jb_rel32_64)
        && back.near_branch_target() == u64::from(site);
    let number = u8::try_from(limit.number()).ok()?;
    let end = u32::try_from(back.next_ip()).ok()?;
    (adds && compares && loops).then_some((number, end))
}

/// Whether `instruction` may run moved into a stub: no call, return or
/// computed jump, and a branch only of a kind that can be aimed again.
fn movable(instruction: &Instruction) -> bool {
    match instruction.flow_control() {
        FlowControl::Next => !instruction.is_invalid(),
        FlowControl::ConditionalBranch => instruction.is_jcc_short_or_near(),
        FlowControl::UnconditionalBranch => instruction.is_jmp_short_or_near(),
        _ => false,
    }
}

/// Whether `next`, the instruction after a site, writes every arithmetic
/// flag and reads none, so the flags before it do not matter.
fn flags_overwritten(next: Option<&Instruction>) -> bool {
    next.is_some_and(|instruction| {
        instruction.rflags_read() & ARITHMETIC == 0
            && instruction.rflags_modified() & ARITHMETIC == ARITHMETIC
    })
}

/// The instructions after `site`, the one at `index` in `run`, that its
/// jump covers, and the address after them.
fn followers(
    found: &Found,
    run: &Run,
    index: usize,
    site: &Site,
) -> Result<(Vec<u32>, u32), &'static str> {
    let mut moved = Vec::new();
    let mut end = site.rva + site.length;
    let mut next = index + 1;
    while end - site.rva < JUMP {
        let instruction = run
            .code
            .get(next)
            .filter(|instruction| instruction.ip() == u64::from(end))
            .ok_or("its code ends before its jump would")?;
        if found.site_at(end) {
            return Err("another site follows it");
        }
        if !movable(instruction) {
            return Err(
                "the instruction after it cannot move: a call, a return or a computed jump",
            );
        }
        let after = u32::try_from(instruction.next_ip()).map_err(|_| "its code is out of range")?;
        if instruction.flow_control() != FlowControl::Next && after - site.rva < JUMP {
            return Err("a branch after it ends before its jump would");
        }
        moved.push(end);
        end = after;
        next += 1;
    }
    Ok((moved, end))
}

/// How `site` is rewritten, or why it cannot be; `armed` when a `MONITORX`
/// must arm its line for the wait after it.
pub(super) fn plan(found: &Found, site: &Site, armed: bool) -> Result<Plan, &'static str> {
    let run = found.runs.get(site.run).ok_or("its code is not decoded")?;
    let index = run.at(site.rva).ok_or("its code is not decoded")?;
    match site.kind {
        Kind::Sse4a(instruction) if sse4a::trampoline(instruction, 0, 0).is_none() => {
            return Err("no stub does its work");
        }
        Kind::Sse4a(_) if site.length >= JUMP => return Ok(Plan::Alone),
        Kind::Monitorx { .. } if !armed => return Ok(Plan::Nothing),
        Kind::Rdpru if site.length == 3 => return Ok(Plan::Clock),
        Kind::Rdpru => return Err("its prefixes are not known"),
        Kind::Clzero { narrow: false } => {
            if let Some((limit, end)) = zeroing_loop(run, index, site.rva) {
                return Ok(Plan::Loop { limit, end });
            }
        }
        _ => {}
    }
    let (moved, end) = followers(found, run, index, site)?;
    let keep_flags =
        matches!(site.kind, Kind::Clzero { .. }) && !flags_overwritten(run.code.get(index + 1));
    Ok(Plan::Moved {
        moved,
        end,
        keep_flags,
    })
}

/// The instructions of the function holding the one at `index` in `run`:
/// the whole run for a function of the exception table, else those
/// between the `int3`s around it.
fn function_of(run: &Run, index: usize) -> &[Instruction] {
    if run.unwind.is_some() {
        return &run.code;
    }
    let pad = |instruction: &Instruction| instruction.code() == Code::Int3;
    let (before, after) = run.code.split_at(index);
    let start = before.iter().rposition(pad).map_or(0, |at| at + 1);
    let end = after
        .iter()
        .position(pad)
        .map_or(run.code.len(), |at| index + at);
    run.code.get(start..end).unwrap_or(&[])
}

/// Whether instructions may be moved out of the function holding `site` in
/// `run`: not when it has a computed jump, which may land on any of them,
/// or an exception handler, which would not know the stub.
pub(super) fn movable_from(image: &Image<'_>, run: &Run, site: u32) -> Result<(), &'static str> {
    let index = run.at(site).ok_or("its code is not decoded")?;
    if function_of(run, index)
        .iter()
        .any(|instruction| instruction.flow_control() == FlowControl::IndirectBranch)
    {
        return Err("its function has a computed jump");
    }
    let mut unwind = run.unwind;
    for _ in 0..CHAIN_LINKS {
        let Some(at) = unwind else {
            return Ok(());
        };
        let Some(&[head, _, codes, _]) = image.bytes(at, 4).and_then(<[u8]>::first_chunk::<4>)
        else {
            return Err("its function's unwind data cannot be read");
        };
        let flags = head >> 3;
        if flags & HANDLERS != 0 {
            return Err("its function has an exception handler");
        }
        if flags & CHAINED == 0 {
            return Ok(());
        }
        let slots = u32::from(codes).next_multiple_of(2) * 2;
        unwind = image.word(at + 4 + slots + 8);
    }
    Err("its function's unwind data chains too far")
}

/// The addresses among `inner`, sorted, that a branch, a table word or a
/// pointer of `image` may lead to: every relative branch's bytes in its
/// code, wherever they start, every aligned word of every section, and
/// every pointer its relocations name.
pub(super) fn entered(image: &Image<'_>, inner: &[u32]) -> Vec<u32> {
    let (Some(&low), Some(&high)) = (inner.first(), inner.last()) else {
        return Vec::new();
    };
    let hit = |target: u64| {
        u32::try_from(target)
            .ok()
            .filter(|target| (low..=high).contains(target) && inner.binary_search(target).is_ok())
    };
    let mut found = Vec::new();
    for section in &image.sections {
        if section.code {
            near_branches_into(section, &hit, &mut found);
            short_branches_into(section, (low, high), &hit, &mut found);
        }
        words_into(section, &hit, &mut found);
    }
    for &at in &image.pointers {
        if let Some(bytes) = image.bytes(at, 8).and_then(<[u8]>::first_chunk::<8>) {
            found.extend(hit(u64::from_le_bytes(*bytes).wrapping_sub(image.base)));
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// The address a branch `length` bytes long at `at` in `section` reaches
/// by `distance`.
fn reached(section: &Section<'_>, at: usize, length: u64, distance: i64) -> Option<u64> {
    let after = u64::from(section.rva) + u64::try_from(at).ok()? + length;
    after.checked_add_signed(distance)
}

/// The 32-bit distance at `at` in `bytes`.
fn far(bytes: &[u8], at: usize) -> Option<i64> {
    let field = bytes.get(at..)?.first_chunk::<4>()?;
    Some(i64::from(i32::from_le_bytes(*field)))
}

/// Adds to `found` the targets `hit` keeps of every near jump, branch and
/// call whose bytes start anywhere in `section`: `E8` and `E9`, and `0F`
/// then `80` to `8F`, each with a 32-bit distance.
fn near_branches_into(
    section: &Section<'_>,
    hit: &impl Fn(u64) -> Option<u32>,
    found: &mut Vec<u32>,
) {
    let bytes = section.bytes;
    for at in memchr::memchr3_iter(0xE8, 0xE9, 0x0F, bytes) {
        let target = match (bytes[at], bytes.get(at + 1)) {
            (0x0F, Some(&second)) if second & 0xF0 == 0x80 => {
                far(bytes, at + 2).and_then(|distance| reached(section, at, 6, distance))
            }
            (0xE8 | 0xE9, _) => {
                far(bytes, at + 1).and_then(|distance| reached(section, at, 5, distance))
            }
            _ => None,
        };
        found.extend(target.and_then(hit));
    }
}

/// Adds to `found` the targets `hit` keeps of every short jump and branch
/// whose bytes start in `section` within a short branch's reach of `low`
/// to `high`: `70` to `7F`, `EB` and `E0` to `E3`, each with an 8-bit
/// distance.
fn short_branches_into(
    section: &Section<'_>,
    (low, high): (u32, u32),
    hit: &impl Fn(u64) -> Option<u32>,
    found: &mut Vec<u32>,
) {
    let first = low.saturating_sub(SHORT_REACH).max(section.rva);
    let last = high.saturating_add(SHORT_REACH).min(section.end());
    for rva in first..last {
        let Ok(at) = usize::try_from(rva - section.rva) else {
            continue;
        };
        let (Some(&opcode), Some(&distance)) = (section.bytes.get(at), section.bytes.get(at + 1))
        else {
            continue;
        };
        if matches!(opcode, 0x70..=0x7F | 0xEB | 0xE0..=0xE3) {
            let target = reached(section, at, 2, i64::from(distance.cast_signed()));
            found.extend(target.and_then(hit));
        }
    }
}

/// Adds to `found` every word of `section` on a four-byte boundary that
/// `hit` keeps, as a table of addresses would hold them.
fn words_into(section: &Section<'_>, hit: &impl Fn(u64) -> Option<u32>, found: &mut Vec<u32>) {
    let skip = usize::try_from((4 - section.rva % 4) % 4).unwrap_or(0);
    for &word in section.bytes.get(skip..).unwrap_or(&[]).as_chunks::<4>().0 {
        if let Some(entry) = hit(u64::from(u32::from_le_bytes(word))) {
            found.push(entry);
        }
    }
}

/// The instruction at `rva` as it runs at `at` in the stub of the site at
/// `site`, which starts at `entry`: a branch made a near one and aimed
/// where it went, at `entry` where that was the site, and a RIP-relative
/// operand aimed at what it addressed; `None` when it does not decode, its
/// operand is relative to a 32-bit `eip`, or a target is out of reach.
pub(super) fn moved_code(
    image: &Image<'_>,
    rva: u32,
    at: u64,
    site: u32,
    entry: u64,
) -> Option<Vec<u8>> {
    let bytes = image.bytes_upto(rva, LONGEST);
    let mut decoder = Decoder::with_ip(64, bytes, u64::from(rva), DecoderOptions::NONE);
    let instruction = decoder.decode();
    if instruction.is_invalid() {
        return None;
    }
    let own = bytes.get(..instruction.len())?;
    let aim = |target: u64| {
        if target == u64::from(site) {
            entry
        } else {
            image.base + target
        }
    };
    if instruction.is_jcc_short_or_near() {
        let back = if instruction.is_jcc_short() { 2 } else { 5 };
        let opcode = own.get(own.len().checked_sub(back)?)?;
        let mut code = vec![0x0F, 0x80 | (opcode & 0x0F)];
        code.extend(rel32(at + 6, aim(instruction.near_branch_target()))?);
        return Some(code);
    }
    if instruction.is_jmp_short_or_near() {
        let mut code = vec![0xE9];
        code.extend(rel32(at + 5, aim(instruction.near_branch_target()))?);
        return Some(code);
    }
    let mut code = own.to_vec();
    if instruction.is_ip_rel_memory_operand() {
        if instruction.memory_base() == Register::EIP {
            return None;
        }
        let offsets = decoder.get_constant_offsets(&instruction);
        if offsets.displacement_size() != 4 {
            return None;
        }
        let field = offsets.displacement_offset();
        let end = at + u64::try_from(code.len()).ok()?;
        let distance = rel32(end, image.base + instruction.ip_rel_memory_address())?;
        code.get_mut(field..field + 4)?.copy_from_slice(&distance);
    }
    Some(code)
}
