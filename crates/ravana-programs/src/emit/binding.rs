//! The binding contract: what the host binds for a translated program and
//! where the program finds it. User data arrives as root constants read
//! as the constant buffer `b0` of space 0, immediate samplers as static
//! samplers of space 0, and the title's root views, with the slots Ravana
//! reserves for itself, in space 1. Descriptors come from the heaps by
//! index. A graphics stage on an NVIDIA card reads its user data at rows
//! a word the host sets to 0 hides from the driver ([`HostWord::Zero`]).

/// The register space of the user data and the immediate samplers.
pub const USER_SPACE: u32 = 0;

/// The register space of the title's root views and the reserved slots.
pub const ROOT_SPACE: u32 = 1;

/// The root SRV of the strides table.
pub const STRIDES_SLOT: u32 = 255;

/// The root SRV of the memory directory.
pub const DIRECTORY_SLOT: u32 = 254;

/// The root UAV of the memory faults.
pub const FAULTS_SLOT: u32 = 253;

/// The root SRV of the strides table for programs that only inspect views
/// reached through descriptor tables.
pub const TABLE_STRIDES_SLOT: u32 = 252;

/// The root SRV register, in the root views' space, of the descriptor
/// tables' lists: a dword for each entry of each table a call reads through
/// its list, the heap slot of the entry's view, a table's list starting at
/// the place its [`HostWord::TableList`] word gives in steps of 32.
pub const LISTS_SLOT: u32 = 247;

/// The root SRV register, in the root views' space, of the image of the
/// title's view heap a call binds: its bytes as the title's slots hold
/// them from slot 0, 32 a slot, each slot's record then its shader words,
/// a table's slots from the byte its [`HostWord::TableRecords`] word gives,
/// [`HostWord::ImageSlots`] of them.
pub const IMAGE_SLOT: u32 = 246;

/// The byte of a view slot its kind word lies at.
pub const KIND_BYTE: u32 = 12;

/// The byte of a view slot the console's buffer descriptor starts at, its
/// four dwords in order.
pub const DESCRIPTOR_BYTE: u32 = 16;

/// The kind word of a buffer whose descriptor's whole range reads by
/// address: the mark `0x52` in the top byte, kind 1 in bits 20 to 23, no
/// heap index.
pub const BY_ADDRESS: u32 = 0x5210_0000;

/// The kind word of a buffer read through the view at the heap index in
/// its low 20 bits: kind 2.
pub const BY_HANDLE: u32 = 0x5220_0000;

/// The kind word of a buffer whose descriptor's range cannot be read by
/// address as it stands: kind 4.
pub const NOT_EXACT: u32 = 0x5240_0000;

/// The kind word of a texture read through the view of the image handle
/// whose number is in its low 20 bits: kind 3, the view at the handles'
/// first slot plus the number.
pub const IMAGE_KIND: u32 = 0x5230_0000;

/// The kind word of a slot whose view no record names: kind 0, its view
/// read through its table's list or title slot as before.
pub const NO_KIND: u32 = 0x5200_0000;

/// The classes of channels each texture dimension has a null of past the
/// image handles: float, unsigned and signed.
const NULL_CLASSES: u32 = 3;

/// The place among the nulls past the image handles of the null of a view
/// for reading of a texture of the DXIL resource kind `kind`, its channels
/// of class `class`, 0 float, 1 unsigned and 2 signed: by D3D12's number of
/// such a view's dimension, from 1D, then by class, as the host lays the
/// nulls out. A kind of no texture takes a 2D texture's.
pub const fn texture_null(kind: u32, class: u32) -> u32 {
    let dimension = match kind {
        1 => 2,
        6 => 3,
        7 => 5,
        3 => 6,
        8 => 7,
        4 => 8,
        5 => 9,
        9 => 10,
        _ => 4,
    };
    (dimension - 2) * NULL_CLASSES + class % NULL_CLASSES
}

/// The copies run's value of the fed graphics heap's first 512 MiB, its
/// view at the copies' base plus this.
pub const FED_VALUE: u32 = 1;

/// The bits [`HostWord::FedStart`] counts the fed heap's start in: units
/// of 256 bytes.
pub const FED_START_SHIFT: u32 = 8;

/// The place among the nulls past the handles of the null of a raw buffer
/// view for reading, past every texture's null.
pub const RAW_BUFFER_NULL: u32 = 42;

/// The place among the nulls past the handles of the null of a typed
/// buffer view for reading of floats, of unsigned words one past it.
pub const TYPED_BUFFER_NULL: u32 = 43;

/// The bytes of a split page's slot in the memory directory: its entries,
/// then a nibble for each sub-page.
pub const SPLIT_SLOT_BYTES: u32 = SPLIT_ENTRIES * 8 + SUB_PAGES / 2;

/// The entries of a split page's slot, entry 0 naming nothing.
pub const SPLIT_ENTRIES: u32 = 16;

/// The bytes of a sub-page of a split page, as a shift.
pub const SUB_PAGE_SHIFT: u32 = 4;

/// The sub-pages of a 64 KiB page.
pub const SUB_PAGES: u32 = 1 << (16 - SUB_PAGE_SHIFT);

/// The first split value of a copies run of `run` views: its last
/// eighth's.
pub const fn split_first(run: u32) -> u32 {
    run - run / 8
}

/// The views of the copies run `asked` asks for: 16,384 where it asks
/// nothing a view count can be, held to 4,096 to 131,072, rounded down to a
/// multiple of 64.
pub fn copies_run(asked: Option<i64>) -> u32 {
    asked
        .and_then(|views| u32::try_from(views).ok())
        .unwrap_or(16_384)
        .clamp(4_096, 1 << 17)
        / 64
        * 64
}

/// The first root CBV register, in the root views' space, of the constant
/// buffers a program reads from its tables' entries as root constant views
/// (`HostFacts::lists_by_address`): the program's `k`-th such entry, as
/// `LowerOutput::listed` names it, at `TABLE_CBVS + k`, past every title
/// root parameter's register and below the host's own.
pub const TABLE_CBVS: u32 = 128;

/// The most table entries a program reads as root constant views; any past
/// them it reads through their lists' views.
pub const MOST_TABLE_CBVS: u32 = 32;

/// The root SRV register, in the root views' space, of the host top level
/// of a program's first structure view, the one its ray queries trace.
pub const FIRST_STRUCTURE: u32 = 248;

/// The structure views a program's ray queries may trace, each its host top
/// level bound at its own register from [`FIRST_STRUCTURE`].
pub const STRUCTURE_VIEWS: u32 = 4;

/// The root UAV register, in the root views' space, of the instance array
/// of the host top level of a program's first structure view, each view's
/// at its own register from it: for each instance, the pool offset of the
/// host's copy of its bottom level's triangles.
pub const FIRST_ARRAY: u32 = 240;

/// The root UAV register, in the root views' space, of the pool of the
/// host's copies of its bottom levels' triangles, which lifted programs
/// read the committed hit's corners from.
pub const COPIES_POOL: u32 = 244;

/// The dwords of a strides table: one for each slot of the view heap.
pub const STRIDES_DWORDS: u32 = 1 << 21;

/// The bits of a strides table dword holding the stride.
pub const STRIDE_BITS: u32 = (1 << 30) - 1;

/// The bit of a strides table dword marking an integer format, whose
/// 16-bit typed accesses pass bits through.
pub const INTEGER_FORMAT: u32 = 1 << 31;

/// The bit of a strides table dword marking a signed integer format.
pub const SIGNED_FORMAT: u32 = 1 << 30;

/// The entries of the memory directory: one for each 64 KiB of title
/// address space, 128 GiB in all.
pub const DIRECTORY_PAGES: u32 = 1 << 21;

/// The dwords of the fault list, the first a sink.
pub const FAULT_DWORDS: u32 = 4096;

/// The last sampler heap index a program reaches.
pub const LAST_SAMPLER: u32 = 2047;

/// The fewest slots a view heap keeps past the title's for the host's
/// own: the tables it makes afresh for draws, and on a capped card the
/// view of nothing that ends the title's slots.
pub const LEAST_SCRATCH: u32 = 262_144;

/// The views a view heap holds on a card that caps heaps; a null slot at
/// or past it is a larger heap's, on a card that does not.
pub const CAPPED_HEAP: u32 = 1_000_000;

/// The slots a view heap on a capped card whose null slot is `null_slot`
/// keeps past the title's, the first a view of nothing and the rest
/// scratch: `asked` where `RAVANA_DYNAMIC_SLOTS` gives them, between the
/// least and half its views and even, else the least.
pub fn capped_scratch(null_slot: u32, asked: Option<u32>) -> u32 {
    let most = (null_slot / 2).max(LEAST_SCRATCH);
    (asked.unwrap_or(LEAST_SCRATCH).clamp(LEAST_SCRATCH, most) & !1).min(null_slot)
}

/// The slots, from 0, a view heap whose null slot is `null_slot` keeps for
/// the title's own on a capped card: all but those [`capped_scratch`]
/// gives, which lie past them whatever the title's heap, so a title slot
/// at or past them has no slot of its own and a program computing a view
/// index of one reads a view of nothing instead, the one at the first slot
/// past them or the null slot; 0 on a card that does not cap its heaps,
/// where the title's heap is shown whole and the scratch follows it.
pub fn title_slots(null_slot: u32, asked: Option<u32>) -> u32 {
    if null_slot >= CAPPED_HEAP {
        return 0;
    }
    null_slot - capped_scratch(null_slot, asked)
}

/// The scratch slots the spec keeps on a capped card, where a view heap
/// shows the title slots below 606,783 alone.
pub const SPEC_SCRATCH: u32 = 393_216;

/// The reports kept apart, one a program: a program reports at its key's
/// place among them, its key taken modulo their number.
pub const REPORTS: u32 = 4096;

/// The bytes of a program's report: the lanes that picked a view at or
/// past the first title slot reported, those of them past the title slots
/// kept, and the program's key, its short hash, low dword then high.
pub const REPORT_BYTES: u32 = 16;

/// The view heap slot of the raw view the programs' reports land in: the
/// one below the null slot, which a capped card's heaps keep out of their
/// scratch while programs report.
pub const fn report_slot(null_slot: u32) -> u32 {
    null_slot.saturating_sub(1)
}

/// The events kept apart, one a program: a program reports its events at
/// its key's place among them, its key taken modulo their number.
pub const EVENTS: u32 = 4096;

/// The bytes of a program's events: the lanes cut off at a loop's limit,
/// the meetings of a console wave's halves given up, the program's key,
/// its short hash, low dword then high, the stepped walks capped, and the
/// lanes whose float stores held a value not finite, one of
/// [`BRIGHT_FLOOR`] or more, and one at [`HALF_TOP`] or past it.
pub const EVENT_BYTES: u32 = 32;

/// The byte of a program's events that counts the lanes cut off at a
/// loop's limit.
pub const CUT_OFF: u32 = 0;

/// The byte of a program's events that counts the meetings given up.
pub const GIVEN_UP: u32 = 4;

/// The byte of a program's events where its key begins.
pub const EVENT_KEY: u32 = 8;

/// The byte of a program's events that counts the walks that reached
/// their cap: the stepped walks that showed their bodies as many candidates
/// as they may and took the nearest triangle whatever it was, and the walks
/// of candidates that ended their queries at 65,535 of them.
pub const STEPS_CAPPED: u32 = 16;

/// The byte of a program's events that counts the lanes whose float
/// stores or colour exports held a NaN or an infinity, each such store
/// once.
pub const NOT_FINITE: u32 = 20;

/// The byte of a program's events that counts the lanes whose float
/// stores or colour exports held a finite value of [`BRIGHT_FLOOR`] or
/// more, each such store once.
pub const BRIGHT: u32 = 24;

/// The byte of a program's events that counts the lanes whose float
/// stores or colour exports held a finite value of [`HALF_TOP`] or more,
/// each such store once.
pub const AT_TOP: u32 = 28;

/// The least magnitude a float store or a colour export counts as bright
/// at: 1024, ten stops past 1.
pub const BRIGHT_FLOOR: f32 = 1024.0;

/// The least magnitude a float store or a colour export counts as at the
/// top of 16-bit floats at: 65024, the largest the 11-bit and 10-bit
/// floats hold and 480 below the largest half, so a value stored into
/// either kind of target lands at or near its largest.
pub const HALF_TOP: f32 = 65024.0;

/// The view heap slot of the raw view the programs' events land in: two
/// below the null slot, which the host's view heaps keep out of their
/// scratch while programs report events.
pub const fn events_slot(null_slot: u32) -> u32 {
    null_slot.saturating_sub(2)
}

/// The image handles a view heap's region holds unless asked: seven times
/// the live views of resource objects the busy streets keep.
pub const DEFAULT_HANDLES: u32 = 32_768;

/// The most image handles a region holds: half the least scratch a view
/// heap keeps, the rest left to the staged views and the tables made for
/// draws.
pub const MOST_HANDLES: u32 = 1 << 17;

/// The slots of the nulls past a region's handles: a null of every kind of
/// view, then the plain null.
pub const HANDLE_NULLS: u32 = 64;

/// The handles `asked` asks a region to hold, `RAVANA_HANDLE_SLOTS` read as
/// a whole number: [`DEFAULT_HANDLES`] where it gives none, none at or
/// below 0, at most [`MOST_HANDLES`].
pub fn handles_asked(asked: Option<i64>) -> u32 {
    asked.map_or(DEFAULT_HANDLES, |asked| {
        u32::try_from(asked.max(0)).map_or(MOST_HANDLES, |asked| asked.min(MOST_HANDLES))
    })
}

/// The region of `handles` image handles, at most [`MOST_HANDLES`], in the
/// view heaps of a card whose null slot is `null_slot`: the slot of handle
/// 0 and the handles, then [`HANDLE_NULLS`] nulls, ending at the slot of the
/// programs' events, so the region lies at one place in every view heap of
/// the card; none for no handles or a heap too small to hold them.
pub const fn handle_region(null_slot: u32, handles: u32) -> Option<(u32, u32)> {
    if handles == 0 {
        return None;
    }
    let handles = if handles < MOST_HANDLES {
        handles
    } else {
        MOST_HANDLES
    };
    match events_slot(null_slot).checked_sub(HANDLE_NULLS) {
        Some(nulls) => match nulls.checked_sub(handles) {
            Some(base) => Some((base, handles)),
            None => None,
        },
        None => None,
    }
}

/// The first title slot whose reads programs report on a capped card whose
/// view heaps have their null slot at `null_slot` and keep `asked` scratch
/// slots: the first a heap keeping the spec's scratch would not show, or
/// the first past those kept where that is lower; 0 on a card that does
/// not cap its heaps.
pub fn report_from(null_slot: u32, asked: Option<u32>) -> u32 {
    let kept = title_slots(null_slot, asked);
    if kept == 0 {
        return 0;
    }
    kept.min(title_slots(null_slot, Some(SPEC_SCRATCH)))
}

/// The most immediate sampler slots a program has.
pub const SAMPLER_SLOTS: u32 = 64;

/// The bytes the console gives a view descriptor, which a table's user
/// word counts in.
pub const VIEW_DESCRIPTOR_BYTES: u32 = 32;

/// The bytes the console gives a sampler descriptor.
pub const SAMPLER_DESCRIPTOR_BYTES: u32 = 16;

/// The console user-data index a spilled table's parameters start at,
/// subtracted from their user words.
pub const SPILLED_FIRST: u32 = 16;

/// The bytes a root CBV is declared with.
pub const ROOT_CBV_BYTES: u32 = 1 << 16;

/// The most root constants the host root signature gives a stage.
pub const ROOT_CONSTANTS: u32 = 64;

/// The register space of the first table of ordered views, past the user
/// data's and the root views'.
pub const ORDERED_FIRST_SPACE: u32 = 2;

/// The most kinds of ordered views a program takes, a register space each.
pub const ORDERED_KINDS: u32 = 16;

/// A table of every view of the view heap that a program reads and writes
/// in the order of the primitives covering each pixel, as views of one
/// kind: the host binds the heap from `u0` of its register space, so the
/// program indexes it by the heap's own slots. The card hangs on such
/// views taken from the heap by index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OrderedTable {
    /// Its register space.
    pub space: u32,
    /// The resource kind code of its views.
    pub kind: u32,
    /// The element its texels are read and written as.
    pub element: u32,
}

/// A structure view a program's ray queries trace: the root SRV register
/// its host top level is bound at, and where the title's view of the
/// structure lies, its table's root parameter and the dword the view's
/// descriptor starts at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StructureView {
    /// The root SRV register, from [`FIRST_STRUCTURE`].
    pub register: u32,
    /// The title's root parameter of the table holding the view.
    pub slot: u32,
    /// The dword of the table the view's descriptor starts at.
    pub dword: u32,
}

/// A word the host works out for a program at bind time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HostWord {
    /// The heap slot of the memory copies' base.
    CopiesBase,
    /// The low 32 bits of the title address of the buffer view at a
    /// table's dword.
    ViewAddressLow,
    /// The high 32 bits of that address.
    ViewAddressHigh,
    /// The bytes, 0 to 15, by which the raw view bound for a root view
    /// begins before the title's address.
    RootViewSkew,
    /// The low 32 bits of the title address in a root view.
    RootAddressLow,
    /// The high 32 bits of that address.
    RootAddressHigh,
    /// The threads along X of a dispatch counted in threads, 0 for all;
    /// the word's dword holds the group width.
    DispatchThreads,
    /// The low 32 bits of the title address where a root slot's table
    /// starts, its heap's start plus its byte offset.
    TableAddressLow,
    /// The high 32 bits of that address.
    TableAddressHigh,
    /// The groups along X a dispatch asked for when the host folded it
    /// into rows of 65,535 groups, the card's most along an axis; 0 for a
    /// dispatch the host did not fold.
    DispatchFold,
    /// The pixels of each 2 by 2 quad a draw keeps, a bit each: bit
    /// `(x & 1) | (y & 1) << 1` for the pixel at render-target column x and
    /// row y. A pixel program's quad-mask form reads it, for the draws the
    /// console limits to some pixels of each quad.
    QuadMask,
    /// The place of a descriptor table's list among the tables' lists the
    /// host binds at root SRV [`LISTS_SLOT`], in steps of 32 as a table
    /// word counts descriptors, for the program's reads of the table at
    /// places it names outright when it reads tables through lists.
    TableList,
    /// A word the host sets to 0, which a vertex, pixel or mesh program
    /// lowered for an NVIDIA card adds to the row of every other user word
    /// it reads, so the driver cannot know the row when it compiles the
    /// program. NVIDIA's drivers give some reads of root constants at a row
    /// the code names an earlier draw's values, in the pixel programs of
    /// mesh pipelines, which draws objects black or flashing; reads at a
    /// row they cannot know are right.
    Zero,
    /// The byte offset of a descriptor table's first descriptor in its
    /// title heap, in the console's descriptor sizes: where its records lie
    /// in the image at root SRV [`IMAGE_SLOT`], whether the table is read
    /// at its place or made afresh.
    TableRecords,
    /// The fed graphics heap's first byte as the copies run's value
    /// [`FED_VALUE`] reads it, in units of 256 bytes.
    FedStart,
    /// The bytes of the fed graphics heap value [`FED_VALUE`] reads from
    /// [`HostWord::FedStart`], at most 512 MiB; 0 where none is.
    FedLength,
    /// The slots of the image at root SRV [`IMAGE_SLOT`]: a record at or
    /// past them is not read, its buffer read as one not by address, the
    /// read taken at slot 0, which the host binds whatever the heap; 0
    /// where the heap has no image.
    ImageSlots,
}

impl HostWord {
    /// Every host word, by code.
    pub const ALL: [Self; 17] = [
        Self::CopiesBase,
        Self::ViewAddressLow,
        Self::ViewAddressHigh,
        Self::RootViewSkew,
        Self::RootAddressLow,
        Self::RootAddressHigh,
        Self::DispatchThreads,
        Self::TableAddressLow,
        Self::TableAddressHigh,
        Self::DispatchFold,
        Self::QuadMask,
        Self::TableList,
        Self::Zero,
        Self::TableRecords,
        Self::FedStart,
        Self::FedLength,
        Self::ImageSlots,
    ];

    /// Its code.
    pub const fn code(self) -> u32 {
        0x100 + self as u32
    }

    /// The host word of `code`.
    pub fn of(code: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|word| word.code() == code)
    }
}

/// What a user word holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum WordKind {
    /// One of the title's 32-bit root constants.
    Constants,
    /// The byte offset of a descriptor table's first descriptor in its
    /// heap, in the console's descriptor sizes.
    Table,
    /// A word the host works out.
    Host(HostWord),
}

/// A word of the user data a program reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UserWord {
    /// Its index in the user data.
    pub index: u32,
    /// The title's root parameter it comes from.
    pub slot: u32,
    /// What it holds.
    pub kind: WordKind,
    /// The dword within the parameter, or the host word's argument.
    pub dword: u32,
}

/// The dwords of user data `words` need: past the highest index, rounded
/// up to a multiple of 4, none without words.
pub fn user_dwords(words: &[UserWord]) -> u32 {
    words
        .iter()
        .map(|word| (word.index + 1).next_multiple_of(4))
        .max()
        .unwrap_or(0)
}

/// The user word of console user-data `index` and `dword` of a program,
/// counted from the spilled table's start when it has one.
pub const fn word_index(index: u32, dword: u32, spilled: bool) -> u32 {
    let word = index + dword;
    if spilled {
        word.saturating_sub(SPILLED_FIRST)
    } else {
        word
    }
}

/// The user word of a descriptor table starting at heap descriptor
/// `first`: its byte offset in the console's descriptor sizes.
pub const fn table_offset(first: u32, samplers: bool) -> u32 {
    let bytes = if samplers {
        SAMPLER_DESCRIPTOR_BYTES
    } else {
        VIEW_DESCRIPTOR_BYTES
    };
    first.wrapping_mul(bytes)
}

#[cfg(test)]
mod tests {
    use super::{HostWord, UserWord, WordKind, table_offset, user_dwords, word_index};

    /// Host words keep their codes from 0x100 and read back from them.
    #[test]
    fn numbers_host_words() {
        let codes: Vec<u32> = HostWord::ALL.iter().map(|word| word.code()).collect();
        assert_eq!(codes, (0x100..=0x110).collect::<Vec<_>>());
        for word in HostWord::ALL {
            assert_eq!(HostWord::of(word.code()), Some(word));
        }
        assert_eq!(HostWord::Zero.code(), 0x10C);
        assert_eq!(HostWord::TableRecords.code(), 0x10D);
        assert_eq!(HostWord::ImageSlots.code(), 0x110);
        assert_eq!(HostWord::of(0x111), None);
        assert_eq!(HostWord::of(0xFF), None);
    }

    /// A split page's slot is 2,176 bytes: 16 entries of eight bytes, then
    /// a nibble for each of a page's 4,096 sub-pages of 16 bytes; the kind
    /// words carry the mark in their top byte and the kind in bits 20 to 23.
    #[test]
    fn lays_out_records_and_split_slots() {
        assert_eq!(super::SPLIT_SLOT_BYTES, 2176);
        assert_eq!(super::SUB_PAGES, 4096);
        assert_eq!(super::BY_ADDRESS >> 24, 0x52);
        assert_eq!(super::BY_ADDRESS >> 20 & 0xF, 1);
        assert_eq!(super::NOT_EXACT >> 20 & 0xF, 4);
        assert_eq!(super::DESCRIPTOR_BYTE, super::KIND_BYTE + 4);
        assert_eq!(super::split_first(16_384), 14_336);
        assert_eq!(super::copies_run(None), 16_384);
        assert_eq!(super::copies_run(Some(4_100)), 4_096);
        assert_eq!(super::copies_run(Some(-1)), 16_384);
        assert_eq!(super::IMAGE_KIND >> 20 & 0xF, 3);
        assert_eq!(super::NO_KIND >> 20 & 0xF, 0);
        assert_eq!(super::NO_KIND >> 24, super::BY_ADDRESS >> 24);
    }

    /// A texture's null lies where the host's handle region lays it, by
    /// D3D12's dimension from 1D, three classes each: a 1D texture's at 0,
    /// a 2D texture's at 6, a 2D array's at 9, a volume's at 18, a cube's
    /// at 21 and a cube array's at 24, the unsigned and signed ones after
    /// each float one; a kind of no texture takes a 2D texture's.
    #[test]
    fn places_texture_nulls_as_the_host_does() {
        let places = [(1, 0), (6, 3), (2, 6), (7, 9), (3, 12), (8, 15), (4, 18)];
        for (kind, place) in places.into_iter().chain([(5, 21), (9, 24)]) {
            assert_eq!(super::texture_null(kind, 0), place, "kind {kind}");
            assert_eq!(super::texture_null(kind, 1), place + 1, "kind {kind}");
            assert_eq!(super::texture_null(kind, 2), place + 2, "kind {kind}");
        }
        assert_eq!(super::texture_null(11, 0), 6);
    }

    /// The user data covers the highest word, in rows of four; spilled
    /// programs count from 16; tables count in descriptor bytes.
    #[test]
    fn lays_out_user_data() {
        let word = |index| UserWord {
            index,
            slot: 0,
            kind: WordKind::Constants,
            dword: 0,
        };
        assert_eq!(user_dwords(&[]), 0);
        assert_eq!(user_dwords(&[word(0)]), 4);
        assert_eq!(user_dwords(&[word(5), word(2)]), 8);
        assert_eq!(user_dwords(&[word(7)]), 8);
        assert_eq!(word_index(18, 1, true), 3);
        assert_eq!(word_index(18, 1, false), 19);
        assert_eq!(table_offset(3, false), 96);
        assert_eq!(table_offset(3, true), 48);
    }

    /// The handle region ends at the events' slot with its nulls before
    /// it: on a capped card's heap of a million views, 32,768 handles from
    /// slot 967,165; at most 131,072; none for none asked or a heap too
    /// small; the handles asked 32,768 unless a number says otherwise.
    #[test]
    fn lays_out_the_handle_region() {
        assert_eq!(
            super::handle_region(999_999, 32_768),
            Some((967_165, 32_768))
        );
        assert_eq!(
            super::handle_region(999_999, 1 << 20),
            Some((999_997 - 64 - (1 << 17), 1 << 17))
        );
        assert_eq!(super::handle_region(999_999, 0), None);
        assert_eq!(super::handle_region(100, 64), None);
        assert_eq!(super::handles_asked(None), 32_768);
        assert_eq!(super::handles_asked(Some(0)), 0);
        assert_eq!(super::handles_asked(Some(-5)), 0);
        assert_eq!(super::handles_asked(Some(4_096)), 4_096);
        assert_eq!(super::handles_asked(Some(i64::MAX)), 1 << 17);
    }
}
