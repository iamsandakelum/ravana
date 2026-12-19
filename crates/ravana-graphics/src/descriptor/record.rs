//! Slot records, what Ravana writes at a descriptor handle: twelve bytes,
//! a tag marking a record, then words `i` and `g`. The two bits at the top
//! of `g` say what the 62 bits below hold: an entry of the view table at a
//! generation, a whole constant view by address and size code, a view of
//! placed memory by address and pattern number, or under the last kind a
//! view of a token's texture by the token's 40 bits a record carries and
//! pattern number, a payload of 0 there being nothing.
//!
//! A view slot is 32 bytes, as the console's are. Past the record it holds
//! the slot's shader words where they are written
//! (`super::shader_words`): dword 3 the kind word, [`MAGIC`] in its top
//! byte, its [`Kind`] in bits 20 to 23 and a heap index in its low 20 bits
//! for the kinds read through a view made once; dwords 4 to 7 the
//! console's buffer descriptor or an image's fields. Where none are
//! written the rest of the slot keeps what was there, as a sampler's slot
//! of 16 bytes always does.

/// The tag of a view or sampler record.
pub const VIEW_TAG: u32 = u32::from_le_bytes(*b"Rv:v");

/// The tag of a render-target record.
pub const TARGET_TAG: u32 = u32::from_le_bytes(*b"Rv:t");

/// The tag of a depth record.
pub const DEPTH_TAG: u32 = u32::from_le_bytes(*b"Rv:d");

/// The bits below the kind in `g`.
pub const LOW_30: u32 = 0x3FFF_FFFF;

/// The bits of a constant view's address.
const CONSTANT_ADDRESS_BITS: u32 = 47;

/// The bits of a placed view's address.
const PLACED_ADDRESS_BITS: u32 = 40;

/// Sizes below this are given in bytes.
const IN_BYTES_BELOW: u64 = 1 << 14;

/// The flag of a size given in units.
const IN_UNITS: u64 = 1 << 14;

/// The bytes of a size unit.
const UNIT: u64 = 256;

/// How many placed patterns there can be.
pub const MOST_PATTERNS: u32 = 1 << 22;

/// The dwords of a view slot.
pub const SLOT_DWORDS: usize = 8;

/// The dword of a view slot holding the kind word, after the record's.
pub const KIND_DWORD: usize = 3;

/// The top byte of a kind word, `R`. No descriptor of the console's has it
/// in its dword 3: a buffer's top two bits are 0 there and an image's top
/// four bits 8 to 15.
pub const MAGIC: u32 = 0x52;

/// Where a kind word's magic starts.
const MAGIC_SHIFT: u32 = 24;

/// Where a kind word's kind starts.
const KIND_SHIFT: u32 = 20;

/// The bits of a kind word's heap index.
pub const INDEX_MASK: u32 = (1 << KIND_SHIFT) - 1;

/// What a view slot's shader words say of its record, as its kind word
/// gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// No descriptor: a texture's view, an unordered view, or a view of
    /// no buffer.
    None = 0,
    /// A buffer whose descriptor's whole range the card reads by address.
    ByAddress = 1,
    /// A buffer read through the view at the word's heap index.
    ByHandle = 2,
    /// An image read through the view at the word's heap index.
    Image = 3,
    /// A buffer whose descriptor's range cannot be read by address as it
    /// stands.
    Inexact = 4,
}

impl Kind {
    /// The kind numbered `number` in a kind word; none for a number no kind
    /// has.
    pub const fn numbered(number: u32) -> Option<Self> {
        match number {
            0 => Some(Self::None),
            1 => Some(Self::ByAddress),
            2 => Some(Self::ByHandle),
            3 => Some(Self::Image),
            4 => Some(Self::Inexact),
            _ => None,
        }
    }

    /// Whether a word of this kind carries a heap index.
    pub const fn indexed(self) -> bool {
        matches!(self, Self::ByHandle | Self::Image)
    }
}

/// The kind word of `kind`, with heap index `index` held to 20 bits for
/// the kinds that carry one and 0 for the others.
pub const fn kind_word(kind: Kind, index: u32) -> u32 {
    let index = if kind.indexed() {
        index & INDEX_MASK
    } else {
        0
    };
    MAGIC << MAGIC_SHIFT | (kind as u32) << KIND_SHIFT | index
}

/// Whether `word` is a kind word: its top byte the magic.
pub const fn marked(word: u32) -> bool {
    word >> MAGIC_SHIFT == MAGIC
}

/// The kind and heap index the kind word `word` gives; none for a word
/// without the magic or of a kind there is none of.
pub const fn kind_of(word: u32) -> Option<(Kind, u32)> {
    if !marked(word) {
        return None;
    }
    match Kind::numbered(word >> KIND_SHIFT & 0xF) {
        Some(kind) => Some((kind, word & INDEX_MASK)),
        None => None,
    }
}

/// What a record names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    /// Entry `index` of the view table at `generation`.
    Entry {
        /// The entry.
        index: u32,
        /// Its generation, 1 to 2^30 - 1.
        generation: u32,
    },
    /// A whole constant view.
    Constant {
        /// Its address.
        address: u64,
        /// Its bytes.
        size: u64,
    },
    /// A view of placed memory.
    Placed {
        /// Its address.
        address: u64,
        /// Its pattern's number.
        pattern: u32,
    },
    /// A view of a token's texture.
    Token {
        /// The token's bits a record carries, never 0.
        bits: u64,
        /// Its pattern's number.
        pattern: u32,
    },
    /// Nothing.
    Nothing,
}

/// The 15-bit code of `size` bytes: below 16 KiB the bytes, else the
/// units flag with 256-byte units below 4 MiB; `None` for a size that
/// has no code.
pub const fn size_code(size: u64) -> Option<u64> {
    if size < IN_BYTES_BELOW {
        Some(size)
    } else if size.is_multiple_of(UNIT) && size / UNIT < IN_BYTES_BELOW {
        Some(IN_UNITS | (size / UNIT))
    } else {
        None
    }
}

/// The bytes the size code `code` stands for.
pub const fn size_of_code(code: u64) -> u64 {
    if code & IN_UNITS == 0 {
        code
    } else {
        (code & (IN_UNITS - 1)) * UNIT
    }
}

/// The words of kind `kind` holding the 62 bits of `payload`.
fn split(kind: u32, payload: u64) -> (u32, u32) {
    let low = u32::try_from(payload & 0xFFFF_FFFF).unwrap_or(0);
    let high = u32::try_from((payload >> 32) & u64::from(LOW_30)).unwrap_or(0);
    (low, high | kind << 30)
}

/// The words `(i, g)` of a record naming `named`; `None` when it does not
/// fit one.
pub fn words(named: Named) -> Option<(u32, u32)> {
    match named {
        Named::Entry { index, generation } => {
            if generation == 0 || generation & !LOW_30 != 0 {
                None
            } else {
                Some((index, generation))
            }
        }
        Named::Constant { address, size } => match size_code(size) {
            Some(code) if address >> CONSTANT_ADDRESS_BITS == 0 => {
                Some(split(1, address | code << CONSTANT_ADDRESS_BITS))
            }
            _ => None,
        },
        Named::Placed { address, pattern } => {
            if address >> PLACED_ADDRESS_BITS != 0 || pattern >= MOST_PATTERNS {
                None
            } else {
                Some(split(
                    2,
                    address | u64::from(pattern) << PLACED_ADDRESS_BITS,
                ))
            }
        }
        Named::Token { bits, pattern } => {
            if bits == 0 || bits >> PLACED_ADDRESS_BITS != 0 || pattern >= MOST_PATTERNS {
                None
            } else {
                Some(split(3, bits | u64::from(pattern) << PLACED_ADDRESS_BITS))
            }
        }
        Named::Nothing => Some(split(3, 0)),
    }
}

/// What the words `(i, g)` of a record name.
pub fn named(i: u32, g: u32) -> Named {
    let payload = u64::from(g & LOW_30) << 32 | u64::from(i);
    match g >> 30 {
        0 => Named::Entry {
            index: i,
            generation: g,
        },
        1 => Named::Constant {
            address: payload & ((1 << CONSTANT_ADDRESS_BITS) - 1),
            size: size_of_code(payload >> CONSTANT_ADDRESS_BITS),
        },
        2 => Named::Placed {
            address: payload & ((1 << PLACED_ADDRESS_BITS) - 1),
            pattern: u32::try_from(payload >> PLACED_ADDRESS_BITS).unwrap_or(u32::MAX),
        },
        _ if payload == 0 => Named::Nothing,
        _ => Named::Token {
            bits: payload & ((1 << PLACED_ADDRESS_BITS) - 1),
            pattern: u32::try_from(payload >> PLACED_ADDRESS_BITS).unwrap_or(u32::MAX),
        },
    }
}

/// The address and size of the constant view that the record words
/// `(i, g)` name, read from the words alone. `None` for any other view.
pub fn named_constant(i: u32, g: u32) -> Option<(u64, u32)> {
    match named(i, g) {
        Named::Constant { address, size } => {
            Some((address, u32::try_from(size).unwrap_or(u32::MAX)))
        }
        _ => None,
    }
}

/// Writes a record with `tag` and the words `(i, g)` at `handle`.
///
/// # Safety
///
/// `handle` is twelve writable bytes.
pub unsafe fn write(handle: usize, tag: u32, (i, g): (u32, u32)) {
    let at = std::ptr::with_exposed_provenance_mut::<[u32; 3]>(handle);
    unsafe { at.write_unaligned([tag, i, g]) };
}

/// Writes a record with `tag` and the words `(i, g)` at `handle` and the
/// shader words `shader` after it, the slot whole in one store.
///
/// # Safety
///
/// `handle` is a view slot: 32 writable bytes.
pub unsafe fn write_slot(handle: usize, tag: u32, (i, g): (u32, u32), shader: [u32; 5]) {
    let [kind, first, second, third, fourth] = shader;
    let at = std::ptr::with_exposed_provenance_mut::<[u32; SLOT_DWORDS]>(handle);
    unsafe { at.write_unaligned([tag, i, g, kind, first, second, third, fourth]) };
}

/// The words of the record at `handle` when it carries `tag`; `None` for
/// handle 0 or another tag.
///
/// # Safety
///
/// `handle` is 0 or twelve readable bytes.
pub unsafe fn read(handle: usize, tag: u32) -> Option<(u32, u32)> {
    if handle == 0 {
        return None;
    }
    let at = std::ptr::with_exposed_provenance::<[u32; 3]>(handle);
    let [found, i, g] = unsafe { at.read_unaligned() };
    (found == tag).then_some((i, g))
}
