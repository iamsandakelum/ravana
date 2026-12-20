//! The made-up title memory a form reading buffers through their records
//! reads: each buffer view for reading of the made-up heap given a place in
//! it by turns, in the fed graphics heap, in pages of a buffer object's own,
//! in half of a split page whose other half another copy answers, or where
//! its record is not exact and only its view reads it; the image of the
//! view heap, each such slot's record the console's buffer descriptor of
//! the view's place, of the same bytes, records and stride the view shows,
//! a structured view's where the entry's binding gives its elements a
//! stride, as the device methods write one for the structured view the game
//! makes there, and the kind word its place gives; the copies run, the
//! memory directory and its split slots the records are read through; and
//! the fault list a page reached without a copy lands in.

use std::collections::BTreeMap;

use ravana_d3d::{Buffer, BufferView, D3dResult, DescriptorHeap, Gpu};
use ravana_graphics::descriptor::shader_words;
use ravana_programs::emit::binding::{
    BY_ADDRESS, DESCRIPTOR_BYTE, DIRECTORY_PAGES, FAULT_DWORDS, FED_START_SHIFT, FED_VALUE,
    KIND_BYTE, NOT_EXACT, SPLIT_ENTRIES, SPLIT_SLOT_BYTES, SUB_PAGES, VIEW_DESCRIPTOR_BYTES,
    split_first,
};
use ravana_programs::lower::reads::ViewNeed;

use crate::lowering::ADDRESS_RUN;

/// The first byte of the fed graphics heap, a game run's.
const FED_START: u64 = 0xE000_0000;

/// The first page of the buffer objects', past 4 GiB.
const OBJECTS: u64 = 0x2_4000_0000;

/// The first split page.
const SPLITS: u64 = 0x3_8000_0000;

/// The first page of the buffers whose records are not exact.
const INEXACT: u64 = 0x4_C000_0000;

/// The bytes of a page of title memory.
const PAGE: u64 = 1 << 16;

/// The bytes from a page's start to a buffer's base, so that no base
/// starts a page and a buffer of a page's bytes reaches the next.
const INTO_PAGE: u64 = 0x100;

/// The bytes from the start of half a split page to its buffer's base.
const INTO_HALF: u64 = 0x40;

/// The bytes of a buffer in half a split page, short of the half's end.
pub(super) const PART_BYTES: u64 = 0x7000;

/// The tag a record starts with.
const TAG: u32 = u32::from_le_bytes(*b"Rv:v");

/// The bit of a directory entry that marks a copy only for reading.
const READ_ONLY: u32 = 1 << 31;

/// The DXGI format of the made-up typed views: four 32-bit floats.
const TYPED_FORMAT: u32 = 2;

/// The bytes of an element of the made-up typed views.
const TYPED_BYTES: u32 = 16;

/// The component mapping that reads each channel as itself.
const IDENTITY_MAPPING: u32 = 0x1688;

/// The dword every byte of a decoy holds.
pub(super) const DECOY: u32 = 0xDEAD_BEEF;

/// Why a program reading more buffers through records than the copies
/// run holds is left out.
const TOO_MANY_COPIES: &str = "more buffers read through records than the check's copies hold";

/// Where a buffer read through its record lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Class {
    /// In the fed graphics heap, read through its view in the copies run.
    Fed,
    /// In pages of its own, a buffer object's, read through the copy the
    /// directory gives them.
    Object,
    /// In half of a page whose other half another copy answers, read
    /// through the copy its sub-pages name.
    Split,
    /// Anywhere, its record not exact, read through its view.
    Inexact,
}

impl Class {
    /// Every class, in the turns buffers take them.
    pub(super) const ALL: [Self; 4] = [Self::Fed, Self::Object, Self::Split, Self::Inexact];

    /// The class `text` names; none for another word.
    pub(super) fn named(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|class| class.name() == text)
    }

    /// Its name.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Fed => "fed",
            Self::Object => "object",
            Self::Split => "split",
            Self::Inexact => "inexact",
        }
    }

    /// Whether its record reads by address.
    pub(super) const fn by_address(self) -> bool {
        !matches!(self, Self::Inexact)
    }
}

/// The buffer a key names: the view at a slot of its own, or the one
/// shown at a run of picked slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Key {
    /// The view at this slot.
    Slot(u32),
    /// The view the run at this place among the picked runs shows.
    Run(usize),
}

/// Where a buffer read through its record lies in title memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Laid {
    /// Its class.
    pub(super) class: Class,
    /// Its base.
    pub(super) address: u64,
    /// Its bytes.
    pub(super) bytes: u64,
    /// The bytes of its elements its entry's binding gives: a structured
    /// view's past one, a raw one's at 0 or 1.
    stride: u32,
    /// The copies run's value of its copy: the fed heap's in the fed heap,
    /// 0 where none answers it.
    value: u32,
    /// In a split page, the page's split slot and the value of the copy of
    /// its other half.
    split: Option<(u32, u32)>,
}

/// The made-up title memory of a program's buffers read through records.
#[derive(Debug, Clone, Default)]
pub(super) struct Title {
    /// Each buffer's place, by what shows it.
    pub(super) laid: BTreeMap<Key, Laid>,
    /// The bytes of the fed heap's copy.
    fed_bytes: u64,
    /// The copies run's values past the fed heap's in use.
    values: u32,
    /// The split pages.
    splits: u32,
}

/// Whether a view of `need` gets a record: a buffer for reading.
pub(super) const fn recorded(need: ViewNeed) -> bool {
    matches!(
        need,
        ViewNeed::Raw { writable: false }
            | ViewNeed::Structured {
                writable: false,
                ..
            }
            | ViewNeed::Typed { writable: false }
    )
}

/// The title memory of `buffers`, each by its key with its binding's
/// stride, the class its turn gives from `rotation`, or `forced` where
/// given, of `bytes` bytes where it lies in a page of its own, the copies
/// run's values up to `copies`; each buffer whose binding gives a stride of
/// more than a byte cut to a whole number of its elements, so the records
/// its descriptor counts reach every byte its view shows.
///
/// # Errors
///
/// Refuses more buffers than the copies run holds.
pub(super) fn laid_out(
    buffers: impl IntoIterator<Item = (Key, u32)>,
    (rotation, forced): (usize, Option<Class>),
    (bytes, copies): (u64, u32),
) -> Result<Title, &'static str> {
    let mut title = Title::default();
    let (mut fed, mut objects, mut inexact) = (INTO_PAGE, 0, 0);
    for (turn, (key, stride)) in buffers.into_iter().enumerate() {
        let class = forced.unwrap_or(Class::ALL[(rotation + turn) % Class::ALL.len()]);
        let whole = |bytes: u64| match u64::from(stride) {
            stride if stride > 1 && stride <= bytes => bytes - bytes % stride,
            _ => bytes,
        };
        let laid = match class {
            Class::Fed => {
                let bytes = whole(bytes);
                let address = FED_START + fed;
                fed += bytes + INTO_PAGE;
                title.fed_bytes = address + bytes - FED_START;
                Laid {
                    class,
                    address,
                    bytes,
                    stride,
                    value: FED_VALUE,
                    split: None,
                }
            }
            Class::Object => {
                let value = title.next_value(1, copies)?;
                let address = OBJECTS + objects * 2 * PAGE + INTO_PAGE;
                objects += 1;
                Laid {
                    class,
                    address,
                    bytes: whole(bytes),
                    stride,
                    value,
                    split: None,
                }
            }
            Class::Split => {
                let value = title.next_value(2, copies)?;
                let near = title.splits % 2 == 0;
                let half = if near { 0 } else { PAGE / 2 };
                let address = SPLITS + u64::from(title.splits) * PAGE + half + INTO_HALF;
                let laid = Laid {
                    class,
                    address,
                    bytes: whole(PART_BYTES),
                    stride,
                    value,
                    split: Some((title.splits, value + 1)),
                };
                title.splits += 1;
                laid
            }
            Class::Inexact => {
                let address = INEXACT + inexact * 2 * PAGE + INTO_PAGE;
                inexact += 1;
                Laid {
                    class,
                    address,
                    bytes: whole(bytes),
                    stride,
                    value: 0,
                    split: None,
                }
            }
        };
        title.laid.insert(key, laid);
    }
    Ok(title)
}

impl Title {
    /// The first of `count` copies run values past those in use, taken,
    /// below `copies`.
    ///
    /// # Errors
    ///
    /// Refuses values past `copies`.
    fn next_value(&mut self, count: u32, copies: u32) -> Result<u32, &'static str> {
        let first = FED_VALUE + 1 + self.values;
        if first + count > copies {
            return Err(TOO_MANY_COPIES);
        }
        self.values += count;
        Ok(first)
    }

    /// The host word giving the fed heap's start, in its units.
    pub(super) fn fed_start() -> u32 {
        u32::try_from(FED_START >> FED_START_SHIFT).unwrap_or(0)
    }

    /// The host word giving the fed heap's bytes.
    pub(super) fn fed_length(&self) -> u32 {
        u32::try_from(self.fed_bytes).unwrap_or(0)
    }

    /// The image of a view heap of `slots` slots holding, at each slot
    /// `shown` gives with the buffer of the key it names, its record: the
    /// tag, the kind word its class gives and the console's descriptor of
    /// its place taken as `need`; zeros at every other slot.
    pub(super) fn image(
        &self,
        slots: u32,
        shown: impl IntoIterator<Item = (u32, ViewNeed, Key)>,
    ) -> Vec<u32> {
        let per_slot = (VIEW_DESCRIPTOR_BYTES / 4) as usize;
        let mut image = vec![0; slots as usize * per_slot];
        for (slot, need, key) in shown {
            let Some(laid) = self.laid.get(&key) else {
                continue;
            };
            let Some(dwords) =
                image.get_mut(slot as usize * per_slot..(slot as usize + 1) * per_slot)
            else {
                continue;
            };
            let kind = if laid.class.by_address() {
                BY_ADDRESS
            } else {
                NOT_EXACT
            };
            dwords[0] = TAG;
            dwords[(KIND_BYTE / 4) as usize] = kind;
            let first = (DESCRIPTOR_BYTE / 4) as usize;
            dwords[first..first + 4].copy_from_slice(&descriptor(need, laid));
        }
        image
    }

    /// The memory directory's entries this memory sets, each a page's and
    /// its two dwords: an object's pages its copy, from the byte each page
    /// starts at there; a split page its split slot's value.
    fn pages(&self) -> Vec<(u64, [u32; 2])> {
        let first_split = split_first(ADDRESS_RUN);
        let mut pages = Vec::new();
        for laid in self.laid.values() {
            match (laid.class, laid.split) {
                (Class::Object, _) => {
                    let last = (laid.address + laid.bytes - 1) / PAGE;
                    for page in laid.address / PAGE..=last {
                        let start = low(page * PAGE).wrapping_sub(low(laid.address));
                        pages.push((page, [laid.value | READ_ONLY, start]));
                    }
                }
                (Class::Split, Some((slot, _))) => {
                    pages.push((laid.address / PAGE, [(first_split + slot) | READ_ONLY, 0]));
                }
                _ => {}
            }
        }
        pages
    }

    /// The dwords of the split slots past the directory's page entries:
    /// each split page's two halves' copies at entries 1 and 2, the near
    /// half's and the far half's, each from the byte the page starts at in
    /// it, and each sub-page's nibble naming the entry of its half.
    fn split_slots(&self) -> Vec<u32> {
        let slot_dwords = (SPLIT_SLOT_BYTES / 4) as usize;
        let mut dwords = vec![0; self.splits as usize * slot_dwords];
        for laid in self.laid.values() {
            let Some((slot, other)) = laid.split else {
                continue;
            };
            let near = laid.address % PAGE < PAGE / 2;
            let (near_value, far_value) = if near {
                (laid.value, other)
            } else {
                (other, laid.value)
            };
            let Some(at) =
                dwords.get_mut(slot as usize * slot_dwords..(slot as usize + 1) * slot_dwords)
            else {
                continue;
            };
            let starts =
                [INTO_HALF, PAGE / 2 + INTO_HALF].map(|into| 0_u32.wrapping_sub(low(into)));
            at[2..4].copy_from_slice(&[near_value | READ_ONLY, starts[0]]);
            at[4..6].copy_from_slice(&[far_value | READ_ONLY, starts[1]]);
            let nibbles = &mut at[(SPLIT_ENTRIES * 2) as usize..];
            for (dword, word) in nibbles.iter_mut().enumerate() {
                let sub = u32::try_from(dword * 8).unwrap_or(u32::MAX);
                let entry: u32 = if sub < SUB_PAGES / 2 { 1 } else { 2 };
                *word = (0..8).fold(0, |word, place| word | entry << (4 * place));
            }
        }
        dwords
    }
}

/// The low dword of `value`.
fn low(value: u64) -> u32 {
    u32::try_from(value & 0xFFFF_FFFF).unwrap_or(0)
}

/// The console's descriptor of the buffer `laid` places taken as `need`,
/// as the device methods write it: a structured view's of its stride, or
/// of its binding's where that is more than a byte, as today's form counts
/// such a view's records, a typed view's of four floats, else a raw view's
/// of its bytes.
fn descriptor(need: ViewNeed, laid: &Laid) -> [u32; 4] {
    let bytes = u32::try_from(laid.bytes).unwrap_or(0);
    match need {
        ViewNeed::Structured { stride, .. } => {
            shader_words::structured(laid.address, bytes / stride.max(1), stride)
        }
        ViewNeed::Raw { .. } if laid.stride > 1 => {
            shader_words::structured(laid.address, bytes / laid.stride, laid.stride)
        }
        ViewNeed::Typed { .. } => shader_words::typed(
            laid.address,
            bytes / TYPED_BYTES,
            TYPED_BYTES,
            (TYPED_FORMAT, IDENTITY_MAPPING),
        ),
        _ => shader_words::raw(laid.address, bytes),
    }
}

/// The views a form reading records binds, in the made-up heap.
#[derive(Debug, Clone, Copy)]
pub(super) struct Places {
    /// The slot of the image's view.
    pub(super) image: u32,
    /// The slot of the directory's view.
    pub(super) directory: u32,
    /// The slot of the fault list's view.
    pub(super) faults: u32,
    /// The slot of the copies run's value 0.
    pub(super) copies: u32,
    /// The slots from a value's view in the copies run to its twin for
    /// reading.
    pub(super) twins: u32,
}

/// The title memory made on the card: the image, the directory, the fault
/// list and the copies, each kept until the run that reads it has ended.
#[derive(Debug)]
pub(super) struct Made {
    /// The image of the view heap.
    _image: Buffer,
    /// The memory directory.
    _directory: Buffer,
    /// The fault list.
    faults: Buffer,
    /// The copies.
    _copies: Vec<Buffer>,
}

impl Made {
    /// The fault list's dwords past its sink, as the run left them.
    pub(super) fn faults(&self) -> Vec<u32> {
        let mut bytes = vec![0; FAULT_DWORDS as usize * 4];
        self.faults.read(0, &mut bytes);
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .skip(1)
            .map(|&dword| u32::from_le_bytes(dword))
            .collect()
    }
}

/// `title` made on `gpu` with its views written into `heap` at `places`:
/// the image `image`, a raw view; the directory, its page entries and its
/// split slots past them, a raw view of every page's entry; the fault list
/// of zeros, a raw view for writing; and the copies run, value 0 a view of
/// nothing, the fed heap's copy holding each buffer the fed heap holds at
/// its place, and each other copy its buffer's bytes or a split page's
/// other half's, the decoy's, every copy a raw view for writing with its
/// twin for reading `places.twins` slots past it, which the translation
/// reads. `contents` gives each buffer's bytes by its key.
///
/// # Errors
///
/// Returns the card's error.
pub(super) fn made(
    gpu: &Gpu,
    (heap, places): (&DescriptorHeap, Places),
    title: &Title,
    image: &[u32],
    contents: &BTreeMap<Key, Vec<u8>>,
) -> D3dResult<Made> {
    let image_bytes: Vec<u8> = image.iter().flat_map(|dword| dword.to_le_bytes()).collect();
    let imaged = filled(gpu, &image_bytes, false)?;
    heap.buffer_view(gpu, places.image, &imaged, BufferView::Raw, false)?;
    let entries = u64::from(DIRECTORY_PAGES) * 8;
    let split_slots = title.split_slots();
    let size = entries + 4 * split_slots.len() as u64;
    let directory = Buffer::committed(gpu, super::views::memory(), size, false)?;
    for (page, entry) in title.pages() {
        let at = usize::try_from(page * 8).unwrap_or(usize::MAX);
        let bytes: Vec<u8> = entry.iter().flat_map(|dword| dword.to_le_bytes()).collect();
        directory.write(at, &bytes);
    }
    let slots: Vec<u8> = split_slots
        .iter()
        .flat_map(|dword| dword.to_le_bytes())
        .collect();
    directory.write(usize::try_from(entries).unwrap_or(usize::MAX), &slots);
    heap.buffer_view(gpu, places.directory, &directory, BufferView::Raw, false)?;
    let faults = filled(gpu, &vec![0; FAULT_DWORDS as usize * 4], true)?;
    heap.raw_view(gpu, places.faults, Some(&faults))?;
    heap.raw_view(gpu, places.copies, None)?;
    let nothing = filled(gpu, &[0; 4], false)?;
    heap.buffer_view(
        gpu,
        places.copies + places.twins,
        &nothing,
        BufferView::Raw,
        false,
    )?;
    let mut fed = vec![0; usize::try_from(title.fed_bytes.max(4)).unwrap_or(0)];
    let mut copies = Vec::new();
    let decoy: Vec<u8> = (0..PART_BYTES / 4)
        .flat_map(|_| DECOY.to_le_bytes())
        .collect();
    for (key, laid) in &title.laid {
        let bytes = contents.get(key).map_or(&[][..], Vec::as_slice);
        match laid.class {
            Class::Fed => {
                let at = usize::try_from(laid.address - FED_START).unwrap_or(usize::MAX);
                if let Some(place) = fed.get_mut(at..at + bytes.len()) {
                    place.copy_from_slice(bytes);
                }
            }
            Class::Object | Class::Split => {
                let copy = filled(gpu, bytes, true)?;
                copied(gpu, (heap, places), laid.value, &copy)?;
                copies.push(copy);
                if let Some((_, other)) = laid.split {
                    let copy = filled(gpu, &decoy, true)?;
                    copied(gpu, (heap, places), other, &copy)?;
                    copies.push(copy);
                }
            }
            Class::Inexact => {}
        }
    }
    let fed = filled(gpu, &fed, true)?;
    copied(gpu, (heap, places), FED_VALUE, &fed)?;
    copies.push(fed);
    copies.push(nothing);
    Ok(Made {
        _image: imaged,
        _directory: directory,
        faults,
        _copies: copies,
    })
}

/// Writes value `value`'s views of `copy` into `heap` at `places`: a raw
/// view for writing in the copies run and its twin for reading.
///
/// # Errors
///
/// Returns the card's error.
fn copied(
    gpu: &Gpu,
    (heap, places): (&DescriptorHeap, Places),
    value: u32,
    copy: &Buffer,
) -> D3dResult<()> {
    heap.raw_view(gpu, places.copies + value, Some(copy))?;
    heap.buffer_view(
        gpu,
        places.copies + places.twins + value,
        copy,
        BufferView::Raw,
        false,
    )
}

/// A buffer holding `bytes` on `gpu`, at least a dword, for writing where
/// `unordered`.
///
/// # Errors
///
/// Returns the card's error.
fn filled(gpu: &Gpu, bytes: &[u8], unordered: bool) -> D3dResult<Buffer> {
    let size = u64::try_from(bytes.len().max(4)).unwrap_or(4);
    let buffer = Buffer::committed(gpu, super::views::memory(), size, unordered)?;
    buffer.write(0, bytes);
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::{Class, Key, PAGE, PART_BYTES, SPLITS, Title, laid_out, recorded};
    use ravana_programs::emit::binding::{
        BY_ADDRESS, FED_VALUE, NOT_EXACT, SPLIT_SLOT_BYTES, split_first,
    };
    use ravana_programs::lower::reads::ViewNeed;

    /// The bytes of a made-up buffer in the tests.
    const BYTES: u64 = 1 << 16;

    /// Buffers take the classes by turns from the rotation, or the one
    /// forced: the fed heap's at its start and on, each wholly inside it;
    /// an object's copy by value from 2 with an entry for each page it
    /// reaches, from the byte the page starts at in the copy; a split
    /// page's half with its other half's copy beside it and the page's
    /// entry naming its split slot; an inexact one with neither.
    #[test]
    fn lays_buffers_out_by_turns() {
        let keys = (0..5).map(|slot| (Key::Slot(slot), 0));
        let title = laid_out(keys, (1, None), (BYTES, 64)).unwrap();
        let classes: Vec<Class> = title.laid.values().map(|laid| laid.class).collect();
        assert_eq!(
            classes,
            [
                Class::Object,
                Class::Split,
                Class::Inexact,
                Class::Fed,
                Class::Object
            ]
        );
        let fed = title.laid[&Key::Slot(3)];
        assert_eq!(fed.value, FED_VALUE);
        assert_eq!(
            u64::from(title.fed_length()),
            fed.address + BYTES - 0xE000_0000
        );
        assert_eq!(title.laid[&Key::Slot(0)].value, 2);
        assert_eq!(title.laid[&Key::Slot(1)].split, Some((0, 4)));
        assert_eq!(title.laid[&Key::Slot(4)].value, 5);
        let pages = title.pages();
        let object = title.laid[&Key::Slot(0)];
        assert_eq!(
            pages[..2],
            [
                (object.address / PAGE, [2 | 1 << 31, 0xFFFF_FF00]),
                (object.address / PAGE + 1, [2 | 1 << 31, 0xFF00])
            ]
        );
        assert!(pages.contains(&(SPLITS / PAGE, [split_first(16_384) | 1 << 31, 0])));
        let slots = title.split_slots();
        assert_eq!(u32::try_from(slots.len() * 4).unwrap(), SPLIT_SLOT_BYTES);
        assert_eq!(
            slots[2..6],
            [3 | 1 << 31, 0xFFFF_FFC0, 4 | 1 << 31, 0xFFFF_7FC0]
        );
        assert_eq!(slots[32], 0x1111_1111);
        assert_eq!(slots[32 + 255], 0x1111_1111);
        assert_eq!(slots[32 + 256], 0x2222_2222);
        let three = (0..3).map(|slot| (Key::Slot(slot), 0));
        let forced = laid_out(three, (0, Some(Class::Fed)), (BYTES, 64)).unwrap();
        assert!(forced.laid.values().all(|laid| laid.class == Class::Fed));
        let many = (0..40).map(|slot| (Key::Slot(slot), 0));
        assert!(laid_out(many, (0, Some(Class::Split)), (BYTES, 64)).is_err());
    }

    /// The image holds each shown buffer's record at its slot, the kind
    /// word its class gives and the console's descriptor of the view it is
    /// read as: a raw view's of its bytes, a structured one's records of its
    /// stride, and for one read raw whose binding gives a stride of more
    /// than a byte, a structured one's of that stride; slots shown nothing
    /// laid hold zeros.
    #[test]
    fn images_hold_each_buffers_record() {
        let buffers = [(Key::Slot(1), 1), (Key::Run(0), 0), (Key::Slot(4), 48)];
        let title = laid_out(buffers, (0, None), (BYTES, 64)).unwrap();
        let raw = ViewNeed::Raw { writable: false };
        let structured = ViewNeed::Structured {
            stride: 12,
            writable: false,
        };
        let image = title.image(
            8,
            [
                (1, raw, Key::Slot(1)),
                (2, structured, Key::Run(0)),
                (3, raw, Key::Slot(7)),
                (4, raw, Key::Slot(4)),
            ],
        );
        let fed = title.laid[&Key::Slot(1)];
        assert_eq!(
            image[8..16],
            [
                u32::from_le_bytes(*b"Rv:v"),
                0,
                0,
                BY_ADDRESS,
                u32::try_from(fed.address & 0xFFFF_FFFF).unwrap(),
                0,
                1 << 16,
                0x3101_4FAC
            ]
        );
        let object = title.laid[&Key::Run(0)];
        assert_eq!(image[19], BY_ADDRESS);
        assert_eq!(image[21], 2 | 12 << 16);
        assert_eq!(image[22], u32::try_from(BYTES / 12).unwrap());
        assert_eq!(object.address >> 32, 2);
        assert!(image[24..32].iter().all(|&dword| dword == 0));
        assert_eq!(image[35], BY_ADDRESS);
        assert_eq!(image[37] >> 16, 48);
        assert_eq!(image[38], u32::try_from(PART_BYTES / 48).unwrap());
        assert_eq!(title.laid[&Key::Slot(4)].bytes, PART_BYTES / 48 * 48);
        assert_eq!(image[39] >> 28, 1);
        assert!(image[40..].iter().all(|&dword| dword == 0));
        assert!(recorded(raw) && recorded(structured));
        assert!(!recorded(ViewNeed::Raw { writable: true }));
        assert!(!recorded(ViewNeed::Constant));
        assert_ne!(NOT_EXACT, BY_ADDRESS);
        assert_eq!(Class::named("split"), Some(Class::Split));
        assert_eq!(Title::fed_start(), 0xE000_0000 >> 8);
    }
}
