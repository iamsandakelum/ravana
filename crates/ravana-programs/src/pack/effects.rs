//! The compact state descriptions the effects of the title's shader
//! databases (`SGD5`) hold, which name many of the states the pipeline
//! pack's records name by hash. Little-endian; `str` is a u8 length with
//! the NUL, the bytes and the NUL:
//!
//! ```text
//! file     "SGD5", u64, u32 n and n of {u32 size, the bytes}, u32 size and
//!          the string table, 6 of {u32 n, n shaders}, u32 n and n effects
//! shader   str name, u8 kind, u32 n and the n bytes of its record, u64
//!          hash, 0x90 bytes, u32 m and m bytes
//! record   u32 0x000DDCE7, u32 n, u32 unpacked size, raw deflate
//! effect   str name, u32 its loaded size, 6 of {u32 n, n u32 shader
//!          indices}, 0x50 bytes, then u32 n and n items each of
//!          rasterisers (16 bytes), depth-stencils (24), blends (68),
//!          samplers (36), techniques (4), passes (24) and more (4), u32
//!          the strings' bytes (0x8000_0000 for the file's table) and
//!          them, twice u32 n and n bytes, u32 n (bits 0 to 23) blocks,
//!          each u32 size and the bytes or 0x8000_0000 and a u32, u32 n
//!          and n bytes of technique names
//! ```
//!
//! The loaded size counts what an effect's lists and blocks take: the
//! check that it read whole.

use memchr::memmem;

use crate::archive::MARKER;

/// The bytes a database starts with.
const MAGIC: &[u8; 4] = b"SGD5";

/// A size or block that names the file's own table.
const SHARED: u32 = 0x8000_0000;

/// The stage slots of a database.
const SLOTS: usize = 6;

/// An effect's compact state descriptions, which its passes pick from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct States<'a> {
    /// Rasterisers, 16 bytes each.
    pub rasterizers: Vec<&'a [u8]>,
    /// Depth-stencils, 24 bytes each.
    pub depth_stencils: Vec<&'a [u8]>,
    /// Blends, 68 bytes each.
    pub blends: Vec<&'a [u8]>,
}

/// The states of every effect of every database of `file` whose tables
/// read whole, in file order.
pub fn states(file: &[u8]) -> Vec<States<'_>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = memmem::find(&file[from..], MAGIC).map(|found| from + found) {
        match database(file, at) {
            Some((effects, end)) => {
                from = end;
                out.extend(effects);
            }
            None => from = at + 1,
        }
    }
    out
}

/// A reader of a database's bytes.
struct Cursor<'a> {
    /// The file.
    file: &'a [u8],
    /// Where it reads next.
    at: usize,
}

impl<'a> Cursor<'a> {
    /// The next `count` bytes.
    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let bytes = self.file.get(self.at..self.at.checked_add(count)?)?;
        self.at += count;
        Some(bytes)
    }

    /// The next byte.
    fn byte(&mut self) -> Option<u8> {
        Some(self.bytes(1)?[0])
    }

    /// The next dword.
    fn dword(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes(4)?.try_into().ok()?))
    }

    /// The next dword as a count.
    fn count(&mut self) -> Option<usize> {
        usize::try_from(self.dword()?).ok()
    }

    /// A string: its length byte, its bytes and their NUL.
    fn text(&mut self) -> Option<&'a [u8]> {
        let len = self.byte()?;
        let (&nul, text) = self.bytes(usize::from(len))?.split_last()?;
        (nul == 0).then_some(text)
    }

    /// A count, then that many items of `size` bytes.
    fn items(&mut self, size: usize) -> Option<Vec<&'a [u8]>> {
        let count = self.count()?;
        Some(
            self.bytes(count.checked_mul(size)?)?
                .chunks_exact(size)
                .collect(),
        )
    }
}

/// The effects' states of the database at `start` of `file` and where it
/// ends, if its tables read whole.
fn database(file: &[u8], start: usize) -> Option<(Vec<States<'_>>, usize)> {
    let mut cursor = Cursor { file, at: start };
    (cursor.bytes(4)? == MAGIC).then_some(())?;
    cursor.bytes(8)?;
    for _ in 0..cursor.dword()? {
        let size = cursor.count()?;
        cursor.bytes(size)?;
    }
    let table = cursor.count()?;
    cursor.bytes(table)?;
    let mut slots = [0_usize; SLOTS];
    for held in &mut slots {
        *held = cursor.count()?;
        for _ in 0..*held {
            shader(&mut cursor)?;
        }
    }
    let mut effects = Vec::new();
    for _ in 0..cursor.dword()? {
        effects.push(effect(&mut cursor, &slots)?);
    }
    Some((effects, cursor.at))
}

/// Reads past the shader object at the cursor, checking its record.
fn shader(cursor: &mut Cursor<'_>) -> Option<()> {
    cursor.text()?;
    cursor.byte()?;
    let len = cursor.count()?;
    let record = cursor.bytes(len)?;
    let marked = record.get(..4)? == MARKER
        && record
            .get(4..8)
            .and_then(|size| usize::try_from(u32::from_le_bytes(size.try_into().ok()?)).ok())
            == Some(len);
    marked.then_some(())?;
    cursor.bytes(8 + 0x90)?;
    let more = cursor.count()?;
    cursor.bytes(more).map(|_| ())
}

/// The effect at the cursor, its shader lists checked against the counts
/// of each slot, `slots`.
fn effect<'a>(cursor: &mut Cursor<'a>, slots: &[usize; SLOTS]) -> Option<States<'a>> {
    cursor.text()?;
    let size = cursor.count()?;
    let mut lists = 0;
    for &held in slots {
        let indices = cursor.items(4)?;
        let fits = indices.iter().all(|index| {
            usize::try_from(u32::from_le_bytes([index[0], index[1], index[2], index[3]]))
                .is_ok_and(|index| index < held)
        });
        fits.then_some(())?;
        lists += indices.len() + 1;
    }
    cursor.bytes(0x50)?;
    let rasterizers = cursor.items(16)?;
    let depth_stencils = cursor.items(24)?;
    let blends = cursor.items(0x44)?;
    cursor.items(0x24)?;
    let techniques = cursor.items(4)?.len();
    let passes = cursor.items(24)?.len();
    let more = cursor.items(4)?.len();
    let mut loaded = lists * 8 + techniques * 8 + passes * 32 + more * 4;
    let strings = cursor.dword()?;
    if strings != SHARED {
        let strings = usize::try_from(strings).ok()?;
        cursor.bytes(strings)?;
        loaded += strings;
    }
    for _ in 0..2 {
        let len = cursor.count()?;
        cursor.bytes(len)?;
        loaded += len;
    }
    let blocks = cursor.dword()? & 0x00FF_FFFF;
    if blocks != 0 {
        loaded = loaded.next_multiple_of(8) + usize::try_from(blocks).ok()? * 8;
    }
    for _ in 0..blocks {
        match cursor.dword()? {
            SHARED => {
                cursor.dword()?;
            }
            len => {
                let len = usize::try_from(len).ok()?;
                cursor.bytes(len)?;
                loaded += len;
            }
        }
    }
    let names = cursor.count()?;
    cursor.bytes(names)?;
    (loaded + names == size).then_some(States {
        rasterizers,
        depth_stencils,
        blends,
    })
}
