//! The made-up inputs of a comparison and its runs on the card: a view heap
//! holding at each place a program's tables name a buffer or texture of
//! known contents, every slot picked from at places it computes a view of
//! the kind it picks there, or where it takes the index from a root
//! constant or a constant buffer it names outright, a number planted there
//! that sends it to a slot of its own holding a view of that kind, each
//! table's start in its user data, its root
//! views and constant buffers as tables of one view, Ravana's strides table,
//! the tables' lists, each word the slot it lies at, so that a table's list
//! starting at the table's start names the slots of its views, and what a
//! run leaves in the views it writes. A pair whose forms read buffers
//! through their records gets the title memory those records describe
//! (`super::title`), the same bytes as each view shows, and a form's view of
//! an entry it reads only through a record that reads by address shows a
//! decoy, so that only a read by address reads the buffer's bytes. Every
//! resource lives until the run that shows it has ended.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use ravana_d3d::{
    Buffer, BufferView, ComputeProgram, D3dResult, DescriptorHeap, Gpu, MemoryKind, RootParameter,
    RootView, SamplerHeap, SamplerState, StaticSampler as HostSampler, TexelFormat, Texture,
    TextureView, Timestamps, sign_dxil,
};
use ravana_programs::emit::binding::{
    DIRECTORY_SLOT, EVENT_BYTES, EVENTS, FAULTS_SLOT, HostWord, IMAGE_SLOT, LISTS_SLOT, ROOT_SPACE,
    STRIDES_SLOT, TABLE_STRIDES_SLOT, WordKind, events_slot,
};
use ravana_programs::emit::translate::HostProgram;
use ravana_programs::lower::reads::{IndexSource, PickedRead, Reads, TableRead, ViewNeed};

use super::title::{self, Class, DECOY, Key, Places, Title, laid_out, recorded};

/// The views of the made-up view heap.
const HEAP_SLOTS: u32 = 8192;

/// The samplers of the made-up sampler heap.
const SAMPLER_SLOTS: u32 = 2048;

/// The heap's last slot, a view of nothing, which a translation made for
/// the check sends every index past the heap to.
pub(super) const NULL_SLOT: u32 = HEAP_SLOTS - 1;

/// The slot of the view of the strides table, before the view of nothing.
const STRIDES_VIEW: u32 = NULL_SLOT - 1;

/// The slot of the view of the tables' lists, below the strides table's
/// and the events' view two below the view of nothing.
const LISTS_VIEW: u32 = NULL_SLOT - 3;

/// The slot of the view of the image of the view heap, below the tables'
/// lists'.
const IMAGE_VIEW: u32 = NULL_SLOT - 4;

/// The slot of the view of the memory directory, below the image's.
const DIRECTORY_VIEW: u32 = NULL_SLOT - 5;

/// The slot of the view of the fault list, below the directory's.
const FAULTS_VIEW: u32 = NULL_SLOT - 6;

/// The first slot of the copies run, past the root views'.
const COPIES_BASE: u32 = 7680;

/// The values of the copies run: half the slots up to the fault list's
/// view, their twins for reading in the other half.
pub(super) const COPIES: u32 = (FAULTS_VIEW - COPIES_BASE) / 2;

/// Where the views a form reading records binds lie in the heap.
const PLACES: Places = Places {
    image: IMAGE_VIEW,
    directory: DIRECTORY_VIEW,
    faults: FAULTS_VIEW,
    copies: COPIES_BASE,
    twins: COPIES,
};

/// The dispatches a form's card time is the median of.
pub(super) const TIMED_RUNS: usize = 7;

/// The name of the written view the programs' events land in, where they
/// report them.
pub(super) const EVENTS_VIEW: &str = "events";

/// The first slot of the tables' places, past those programs name in the
/// heap itself.
const FIRST_TABLE: u32 = 1024;

/// The slots each table's place takes.
const TABLE_SLOTS: u32 = 256;

/// The first sampler slot of the sampler tables' places.
const FIRST_SAMPLER_TABLE: u32 = 1024;

/// The sampler slots each sampler table's place takes.
const SAMPLER_TABLE_SLOTS: u32 = 64;

/// The slot of the first view behind a root view or root constant buffer.
const FIRST_ROOT_VIEW: u32 = 7168;

/// The first slot of the views planted indices send picks to, before the
/// root views' and past the tables'.
const FIRST_PLANTED: u32 = 6912;

/// The bytes a table's place in user data counts a view by.
const VIEW_BYTES: u32 = 32;

/// The bytes a sampler table's place counts a sampler by.
const SAMPLER_BYTES: u32 = 16;

/// The bytes of a made-up buffer, but one in half a split page.
const BUFFER_BYTES: u64 = 1 << 16;

/// The texels across and down a made-up texture, and its slices.
const TEXTURE_SIZE: u32 = 16;

/// The texels of a side of a made-up volume.
const VOLUME_SIZE: u32 = 8;

/// The resource kind of a row of texels.
const ROW: u32 = 1;

/// The resource kind of a texture of one layer.
const SINGLE: u32 = 2;

/// The resource kind of a volume of slices.
const VOLUME: u32 = 4;

/// The resource kind of a cube.
const CUBE: u32 = 5;

/// The resource kind of an array of rows.
const ROWS: u32 = 6;

/// The resource kind of an array of layers.
const LAYERS: u32 = 7;

/// The resource kind of an array of cubes.
const CUBES: u32 = 9;

/// The groups a run dispatches, along X and Y.
const GROUPS: [u32; 2] = [2, 2];

/// The seed of the contents of the first view shown at picked slots, past
/// every slot's.
const FILL_SEED: u32 = 1 << 16;

/// The seed of the contents of a root constant buffer, past every slot's.
const CONSTANTS_SEED: u32 = 1 << 20;

/// Why a program whose views pass the made-up heap is left out.
const TOO_MANY: &str = "more tables or views than the check's heap holds";

/// Why a program reading one slot two ways is left out.
const TWO_NEEDS: &str = "two kinds of view at one slot";

/// Why a program picking views of two kinds at one slot is left out.
const TWO_PICKED: &str = "views of two kinds picked at one slot";

/// The slots from the one the last picked view's constant byte names that
/// show its kind, where a table picks views of more than one kind.
const HOME_SLOTS: u32 = 32;

/// The seed of contents that are zeros.
const ZEROS: u32 = u32::MAX;

/// The salt of the inputs runs make: 0 for the made-up ones, else the seed
/// of random ones.
static SALT: AtomicU32 = AtomicU32::new(0);

/// Whether the made-up buffers lie in video memory the CPU writes, as
/// while a form's runs are timed, rather than in system memory.
static VIDEO: AtomicBool = AtomicBool::new(false);

/// The memory the made-up buffers lie in: video memory the CPU writes while
/// a form's runs are timed, so that reads wait on the card's memory as a
/// game run's do, else system memory.
pub(super) fn memory() -> MemoryKind {
    if VIDEO.load(Ordering::Relaxed) {
        MemoryKind::VideoMapped
    } else {
        MemoryKind::System
    }
}

/// Has the runs from now on make inputs salted `salt`: 0 for the made-up
/// ones, else random ones of that seed ([`random_word`]).
pub(super) fn salted(salt: u32) {
    SALT.store(salt, Ordering::Relaxed);
}

/// Why a program reading views and samplers from one table is left out.
const MIXED: &str = "views and samplers in one table";

/// Whether the check makes the view `need` asks for: every buffer, and
/// textures of a row, of rows, of one layer, of layers or of slices, and
/// cubes for reading.
pub(super) const fn makes(need: ViewNeed) -> bool {
    match need {
        ViewNeed::Texture { kind, writable, .. } => matches!(
            (kind, writable),
            (ROW | ROWS | SINGLE | LAYERS | VOLUME, _) | (CUBE | CUBES, false)
        ),
        _ => true,
    }
}

/// The made-up heaps' contents: each table's place, the need of each slot
/// a program reads, and the slots picked from.
pub(super) struct Views {
    /// Each table's user word value, by its root parameter.
    tables: BTreeMap<u32, u32>,
    /// What each view slot holds.
    slots: BTreeMap<u32, ViewNeed>,
    /// What each sampler slot holds: whether it compares.
    samplers: BTreeMap<u32, bool>,
    /// The runs of slots picked from.
    fills: Fills,
    /// The numbers planted where picked indices come from.
    plants: Plants,
    /// The strides table's word, in bytes, of each slot a check sets it for.
    strides: BTreeMap<u32, u32>,
    /// The title memory the buffers read through records lie in, where a
    /// form reads records.
    title: Option<Title>,
    /// The table and byte each view at a slot of its own was read at.
    origins: Origins,
}

/// The table and byte each view at a slot of its own was read at, by its
/// slot: its table's root parameter and the byte past its start, where a
/// table holds it.
type Origins = BTreeMap<u32, (u32, u32)>;

/// The numbers a check plants where programs take the indices of views
/// they pick.
#[derive(Default)]
struct Plants {
    /// By the slot of a buffer view, the number for each dword planted: a
    /// constant buffer's where a pick's index comes from it, or any buffer's
    /// a poke names.
    constants: BTreeMap<u32, BTreeMap<u32, u32>>,
    /// By a root constant's root parameter and dword, its number.
    roots: BTreeMap<(u32, u32), u32>,
}

impl Views {
    /// The seed of the contents of a view seeded `seed`: zeros where the
    /// inputs are.
    const fn seed(&self, seed: u32) -> u32 {
        if self.fills.zeros { ZEROS } else { seed }
    }

    /// Whether the inputs are zeros.
    pub(super) const fn zeros(&self) -> bool {
        self.fills.zeros
    }

    /// Sets the dwords `pokes` name in place of the made-up ones, in the
    /// buffer views of the tables the program reads, over any planted
    /// there; a dword past a view's end is not set.
    pub(super) fn poke(&mut self, pokes: &[Poke]) {
        for poke in pokes {
            let Some(&start) = self.tables.get(&poke.table) else {
                continue;
            };
            let slot = start.wrapping_add(poke.byte) / VIEW_BYTES;
            let set = self.plants.constants.entry(slot).or_default();
            for dword in (0..poke.count)
                .filter_map(|at| at.checked_mul(poke.stride)?.checked_add(poke.dword))
                .filter(|&dword| u64::from(dword) < BUFFER_BYTES / 4)
            {
                set.insert(dword, poke.value);
            }
        }
    }

    /// Gives the buffer views `strides` names, of the tables the program
    /// reads, their strides in the strides table.
    pub(super) fn strided(&mut self, strides: &[Stride]) {
        for stride in strides {
            if let Some(&start) = self.tables.get(&stride.table) {
                let slot = start.wrapping_add(stride.byte) / VIEW_BYTES;
                self.strides.insert(slot, stride.bytes);
            }
        }
    }

    /// Lays the buffer views for reading out in title memory, for forms
    /// that read them through their records: each view at a slot of its
    /// own, then each picked run's, the class its turn from `rotation`
    /// gives, or `forced` where given, each of the stride `stride` gives
    /// the table and byte it was read at, 0 for one no table holds.
    ///
    /// # Errors
    ///
    /// Refuses more buffers than the copies run holds.
    pub(super) fn titled(
        &mut self,
        (rotation, forced): (usize, Option<Class>),
        stride: impl Fn((u32, u32)) -> u32,
    ) -> Result<(), &'static str> {
        let named = self
            .slots
            .iter()
            .filter(|&(_, &need)| recorded(need))
            .map(|(&slot, _)| {
                let origin = self.origins.get(&slot).copied();
                (Key::Slot(slot), origin.map_or(0, &stride))
            });
        let runs = (0..)
            .zip(self.fills.views.iter().zip(&self.fills.origins))
            .filter(|&(_, (&(_, need), _))| recorded(need))
            .map(|(at, (_, origin))| (Key::Run(at), origin.map_or(0, &stride)));
        let title = laid_out(
            named.chain(runs),
            (rotation, forced),
            (BUFFER_BYTES, COPIES),
        )?;
        self.title = Some(title);
        Ok(())
    }

    /// The buffers read through records, a line each: where the view lies,
    /// what it is read as, its class and its base; none without records.
    pub(super) fn records_told(&self) -> Vec<String> {
        let Some(title) = &self.title else {
            return Vec::new();
        };
        title
            .laid
            .iter()
            .map(|(key, laid)| {
                let (place, need) = match *key {
                    Key::Slot(slot) => (format!("slot {slot}"), self.slots.get(&slot).copied()),
                    Key::Run(at) => {
                        let run = self.fills.views.get(at);
                        (
                            format!("slots {:?}", run.map(|(run, _)| run.clone())),
                            run.map(|&(_, need)| need),
                        )
                    }
                };
                format!(
                    "{place} {need:?} {} at {:#x}",
                    laid.class.name(),
                    laid.address
                )
            })
            .collect()
    }

    /// The slots of the heap whose views the entries `program` reads only
    /// through their records lie at, where those records read by address:
    /// their views show decoys.
    fn decoyed(&self, program: &HostProgram) -> BTreeSet<u32> {
        let Some(title) = &self.title else {
            return BTreeSet::new();
        };
        program
            .record_reads
            .iter()
            .filter_map(|&(table, entry)| {
                let start = self.tables.get(&u32::from(table))?;
                let slot = start.checked_add(entry.checked_mul(VIEW_BYTES)?)? / VIEW_BYTES;
                let laid = title.laid.get(&Key::Slot(slot))?;
                laid.class.by_address().then_some(slot)
            })
            .collect()
    }

    /// The image of the made-up view heap `title` gives: each buffer's
    /// record at each slot that shows it.
    fn image(&self, title: &Title) -> Vec<u32> {
        let named = self
            .slots
            .iter()
            .map(|(&slot, &need)| (slot, need, Key::Slot(slot)));
        let runs = (0..).zip(&self.fills.views).flat_map(|(at, (run, need))| {
            run.clone()
                .filter(|slot| !self.slots.contains_key(slot))
                .map(move |slot| (slot, *need, Key::Run(at)))
        });
        title.image(HEAP_SLOTS, named.chain(runs))
    }
}

/// Dwords a check sets in a made-up buffer view a table holds, in place of
/// the made-up ones: `count` of them, `stride` dwords apart, from `dword`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Poke {
    /// The title's root parameter of the table.
    pub(super) table: u32,
    /// The view's byte past the table's start.
    pub(super) byte: u32,
    /// The first dword set.
    pub(super) dword: u32,
    /// The dwords from one set to the next.
    pub(super) stride: u32,
    /// How many are set.
    pub(super) count: u32,
    /// The value each is set to.
    pub(super) value: u32,
}

/// The stride a check gives the buffer view a table holds, in place of the
/// made-up one: the bytes from one element to the next where the program
/// indexes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stride {
    /// The title's root parameter of the table.
    pub(super) table: u32,
    /// The view's byte past the table's start.
    pub(super) byte: u32,
    /// The bytes from one element to the next.
    pub(super) bytes: u32,
}

/// The runs of slots a program picks from at places it computes.
struct Fills {
    /// The runs of view slots, each with the view its slots not otherwise
    /// held show.
    views: Vec<(Range<u32>, ViewNeed)>,
    /// The table and constant byte each run of view slots was made for,
    /// its first pick's, where a table holds it.
    origins: Vec<Option<(u32, u32)>>,
    /// The runs of sampler slots, each with whether its samplers compare.
    samplers: Vec<(Range<u32>, bool)>,
    /// Whether the views' contents and the root constants are zeros, so
    /// that a place computed from them is the constant byte's: where a
    /// table picks views of more than one kind.
    zeros: bool,
}

/// The places of the views `reads` name, both forms' together: each table
/// a place of its own, views' and samplers' apart, the slots read at named
/// places what they are read as, and those picked from at computed places
/// the view picked there, every slot of the heap where only one kind is
/// picked.
///
/// # Errors
///
/// Refuses two needs at one slot, two kinds picked at slots that meet,
/// views and samplers in one table, and more tables or views than the heap
/// holds.
pub(super) fn placed(reads: &[&Reads]) -> Result<Views, &'static str> {
    let named: BTreeSet<TableRead> = reads
        .iter()
        .flat_map(|reads| reads.tables.iter().copied())
        .collect();
    let picked: BTreeSet<PickedRead> = reads
        .iter()
        .flat_map(|reads| reads.picked.iter().copied())
        .collect();
    let mut kinds: BTreeMap<u32, (bool, bool)> = BTreeMap::new();
    for (table, need) in named
        .iter()
        .map(|read| (read.table, read.need))
        .chain(picked.iter().map(|read| (read.table, read.need)))
    {
        if let Some(table) = table {
            let kind = kinds.entry(table).or_default();
            if matches!(need, ViewNeed::Sampler { .. }) {
                kind.1 = true;
            } else {
                kind.0 = true;
            }
        }
    }
    let places = table_places(&kinds)?;
    let firsts: BTreeMap<u32, u32> = places
        .iter()
        .map(|(&table, &(first, _))| (table, first))
        .collect();
    let tables: BTreeMap<u32, u32> = places
        .iter()
        .map(|(&table, &(_, start))| (table, start))
        .collect();
    let mut slots = BTreeMap::new();
    let mut origins = BTreeMap::new();
    let mut samplers = BTreeMap::new();
    for read in named {
        let start = read
            .table
            .and_then(|table| tables.get(&table))
            .copied()
            .unwrap_or(0);
        let byte = start.checked_add(read.byte).ok_or(TOO_MANY)?;
        if let ViewNeed::Sampler { comparison } = read.need {
            let slot = byte / SAMPLER_BYTES;
            if slot >= SAMPLER_SLOTS || (read.table.is_none() && slot >= FIRST_SAMPLER_TABLE) {
                return Err(TOO_MANY);
            }
            if samplers
                .insert(slot, comparison)
                .is_some_and(|was| was != comparison)
            {
                return Err(TWO_NEEDS);
            }
        } else {
            let slot = byte / VIEW_BYTES;
            if slot >= FIRST_ROOT_VIEW || (read.table.is_none() && slot >= FIRST_TABLE) {
                return Err(TOO_MANY);
            }
            let need = made_need(read.need);
            let held = match slots.get(&slot) {
                Some(&was) => joined(was, need).ok_or(TWO_NEEDS)?,
                None => need,
            };
            slots.insert(slot, held);
            if let Some(table) = read.table {
                origins.entry(slot).or_insert((table, read.byte));
            }
        }
    }
    let (plants, unplanted) = planted(&picked, &tables, (&mut slots, &mut origins))?;
    Ok(Views {
        tables,
        slots,
        samplers,
        fills: filled(&unplanted, &firsts)?,
        plants,
        strides: BTreeMap::new(),
        title: None,
        origins,
    })
}

/// The numbers to plant for the views `picked` whose index comes from a
/// root constant or from a dword of a constant buffer `slots` holds, each
/// table's start in bytes by `tables`, with the views they send to put in
/// `slots` and the table and byte each was picked at in `origins`; and the
/// picks no number places. One number a source: the first
/// pick from it sends to the next slot from [`FIRST_PLANTED`] its shift
/// lets it reach, and every other pick from it lands where that number
/// takes it.
///
/// # Errors
///
/// Refuses two kinds of view a planted number sends to one slot.
fn planted(
    picked: &BTreeSet<PickedRead>,
    tables: &BTreeMap<u32, u32>,
    (slots, origins): (&mut BTreeMap<u32, ViewNeed>, &mut Origins),
) -> Result<(Plants, BTreeSet<PickedRead>), &'static str> {
    let mut plants = Plants::default();
    let mut numbers: BTreeMap<IndexSource, u32> = BTreeMap::new();
    let mut unplanted = BTreeSet::new();
    let mut next = FIRST_PLANTED;
    let start = |table: Option<u32>| {
        table
            .and_then(|table| tables.get(&table))
            .copied()
            .unwrap_or(0)
    };
    for read in picked {
        let Some(index) = read
            .index
            .filter(|_| !matches!(read.need, ViewNeed::Sampler { .. }))
        else {
            unplanted.insert(*read);
            continue;
        };
        let held = match index.source {
            IndexSource::Constants { table, byte, .. } => {
                let at = start(table).wrapping_add(byte) / VIEW_BYTES;
                slots.get(&at) == Some(&ViewNeed::Constant)
            }
            IndexSource::Root { .. } => true,
        };
        let base = start(read.table).wrapping_add(read.byte);
        let number = match numbers.get(&index.source) {
            Some(&number) => Some(number),
            None if held => reach(base, index.shift, &mut next),
            None => None,
        };
        let Some(number) = number else {
            unplanted.insert(*read);
            continue;
        };
        numbers.insert(index.source, number);
        let slot = number
            .checked_shl(index.shift)
            .and_then(|moved| base.checked_add(moved))
            .map_or(u32::MAX, |byte| byte / VIEW_BYTES);
        if slot >= FIRST_ROOT_VIEW {
            unplanted.insert(*read);
            continue;
        }
        let need = made_need(read.need);
        let held = match slots.get(&slot) {
            Some(&was) => joined(was, need).ok_or(TWO_PICKED)?,
            None => need,
        };
        slots.insert(slot, held);
        if let Some(table) = read.table {
            origins.entry(slot).or_insert((table, read.byte));
        }
    }
    for (source, number) in numbers {
        match source {
            IndexSource::Root { parameter, dword } => {
                plants.roots.insert((parameter, dword), number);
            }
            IndexSource::Constants { table, byte, dword } => {
                let at = start(table).wrapping_add(byte) / VIEW_BYTES;
                plants
                    .constants
                    .entry(at)
                    .or_default()
                    .insert(dword, number);
            }
        }
    }
    Ok((plants, unplanted))
}

/// The number that, shifted left by `shift` and added to `base`, reaches
/// the first slot from `next` it can, before the root views', moving `next`
/// past it; none where no such slot is left.
fn reach(base: u32, shift: u32, next: &mut u32) -> Option<u32> {
    let step = 1_u32.checked_shl(shift)?;
    for slot in *next..FIRST_ROOT_VIEW {
        let Some(gap) = (slot * VIEW_BYTES).checked_sub(base) else {
            continue;
        };
        if gap.is_multiple_of(step) {
            *next = slot + 1;
            return Some(gap >> shift);
        }
    }
    None
}

/// Each table's first slot and its user word value, by its root
/// parameter, from whether `kinds` says each holds views and samplers: the
/// views' tables from [`FIRST_TABLE`], the samplers' from
/// [`FIRST_SAMPLER_TABLE`].
///
/// # Errors
///
/// Refuses a table of views and samplers both, and more tables than the
/// heaps hold.
fn table_places(
    kinds: &BTreeMap<u32, (bool, bool)>,
) -> Result<BTreeMap<u32, (u32, u32)>, &'static str> {
    let (mut views, mut samplers) = (0, 0);
    let mut places = BTreeMap::new();
    for (&table, &kind) in kinds {
        let (first, start) = match kind {
            (true, true) => return Err(MIXED),
            (false, true) => {
                let first = FIRST_SAMPLER_TABLE + samplers * SAMPLER_TABLE_SLOTS;
                samplers += 1;
                if first + SAMPLER_TABLE_SLOTS > SAMPLER_SLOTS {
                    return Err(TOO_MANY);
                }
                (first, first * SAMPLER_BYTES)
            }
            _ => {
                let first = FIRST_TABLE + views * TABLE_SLOTS;
                views += 1;
                if first + TABLE_SLOTS > FIRST_PLANTED {
                    return Err(TOO_MANY);
                }
                (first, first * VIEW_BYTES)
            }
        };
        places.insert(table, (first, start));
    }
    Ok(places)
}

/// The runs of slots the views `picked` are picked from, each table's
/// first slot by `firsts`, with the view or sampler each run's slots show:
/// the whole heap's where only one kind of view is picked; each table's
/// run where it picks one kind, or with `--one-kind` the first of the kinds
/// it picks; else, the inputs zeros, each picked view's kind from the slot
/// its constant byte names up to the next such slot. Samplers picked from a
/// table compare where every one picked there does.
///
/// # Errors
///
/// Refuses two kinds of view picked at one slot, or at runs that meet.
fn filled(
    picked: &BTreeSet<PickedRead>,
    firsts: &BTreeMap<u32, u32>,
) -> Result<Fills, &'static str> {
    let mut views: BTreeMap<Option<u32>, BTreeSet<(u32, ViewNeed)>> = BTreeMap::new();
    let mut samplers: BTreeMap<Option<u32>, bool> = BTreeMap::new();
    for read in picked {
        if let ViewNeed::Sampler { comparison } = read.need {
            *samplers.entry(read.table).or_insert(true) &= comparison;
        } else {
            views
                .entry(read.table)
                .or_default()
                .insert((read.byte, made_need(read.need)));
        }
    }
    let kinds: BTreeSet<ViewNeed> = views
        .values()
        .flat_map(|reads| reads.iter().map(|&(_, need)| need))
        .collect();
    let mut view_runs = Vec::new();
    let mut origins = Vec::new();
    let mut zeros = false;
    let origin = |table: Option<u32>, byte: u32| table.map(|table| (table, byte));
    if kinds.len() == 1
        && let Some(&need) = kinds.first()
    {
        view_runs.push((0..FIRST_ROOT_VIEW, need));
        origins.push(
            views.iter().find_map(|(&table, reads)| {
                origin(table, reads.first().map_or(0, |&(byte, _)| byte))
            }),
        );
    } else {
        for (&table, reads) in &views {
            let first = table.and_then(|table| firsts.get(&table)).copied();
            let needs: BTreeSet<ViewNeed> = reads.iter().map(|&(_, need)| need).collect();
            if (needs.len() == 1 || one_kind())
                && let Some(&need) = needs.first()
            {
                let run = first.map_or(0..FIRST_TABLE, |first| first..first + TABLE_SLOTS);
                view_runs.push((run, need));
                origins.push(origin(table, reads.first().map_or(0, |&(byte, _)| byte)));
                continue;
            }
            zeros = true;
            let mut homes: Vec<(u32, ViewNeed, u32)> = Vec::new();
            for &(byte, need) in reads {
                let home = first.unwrap_or(0).saturating_add(byte / VIEW_BYTES);
                match homes.last() {
                    Some(&(last, kind, _)) if last == home && kind != need => {
                        return Err(TWO_PICKED);
                    }
                    Some(&(last, ..)) if last == home => {}
                    _ => homes.push((home, need, byte)),
                }
            }
            for (at, &(home, need, byte)) in homes.iter().enumerate() {
                let next = homes
                    .get(at + 1)
                    .map_or(home.saturating_add(HOME_SLOTS), |&(next, ..)| next);
                view_runs.push((home..next.min(FIRST_ROOT_VIEW).max(home), need));
                origins.push(origin(table, byte));
            }
        }
    }
    let meet = view_runs.iter().enumerate().any(|(at, (run, need))| {
        view_runs[at + 1..].iter().any(|(other, other_need)| {
            other_need != need && run.start < other.end && other.start < run.end
        })
    });
    if meet {
        return Err(TWO_PICKED);
    }
    let one_sampler = samplers.values().collect::<BTreeSet<_>>().len() == 1;
    let sampler_runs = samplers
        .into_iter()
        .map(|(table, comparison)| {
            let run = match table.and_then(|table| firsts.get(&table)) {
                _ if one_sampler => 0..SAMPLER_SLOTS,
                Some(&first) => first..first + SAMPLER_TABLE_SLOTS,
                None => 0..FIRST_SAMPLER_TABLE,
            };
            (run, comparison)
        })
        .collect();
    Ok(Fills {
        views: view_runs,
        origins,
        samplers: sampler_runs,
        zeros,
    })
}

/// The one view the check makes for a slot read as `was` and as `now`:
/// either where they are one, and of a texture read both ways with elements
/// of two types, the one whose elements are 64 bits, which atomics of 64
/// bits need; with `--one-kind`, of a buffer read raw and typed, the typed
/// view; none for two others.
fn joined(was: ViewNeed, now: ViewNeed) -> Option<ViewNeed> {
    match (was, now) {
        _ if was == now => Some(was),
        (ViewNeed::Raw { writable }, ViewNeed::Typed { writable: other })
        | (ViewNeed::Typed { writable }, ViewNeed::Raw { writable: other })
            if writable == other && one_kind() =>
        {
            Some(ViewNeed::Typed { writable })
        }
        (
            ViewNeed::Texture {
                kind,
                element,
                writable,
            },
            ViewNeed::Texture {
                kind: other_kind,
                element: other_element,
                writable: other_writable,
            },
        ) if kind == other_kind && writable == other_writable => {
            let wide = |element: u32| matches!(element, WIDE_SIGNED | WIDE_UNSIGNED);
            match (wide(element), wide(other_element)) {
                (true, false) => Some(was),
                (false, true) => Some(now),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The component type of elements of a signed 64-bit integer.
const WIDE_SIGNED: u32 = 6;

/// The component type of elements of an unsigned 64-bit integer.
const WIDE_UNSIGNED: u32 = 7;

/// Whether a slot picked or read as views of several kinds shows one of
/// them, as `--one-kind` asks.
fn one_kind() -> bool {
    super::ONE_KIND.load(Ordering::Relaxed)
}

/// The view the check makes for `need`: a texture's by its kind and the
/// type of its elements' components, however many of them a program reads.
const fn made_need(need: ViewNeed) -> ViewNeed {
    match need {
        ViewNeed::Texture {
            kind,
            element,
            writable,
        } => ViewNeed::Texture {
            kind,
            element: element & 0xFF,
            writable,
        },
        need => need,
    }
}

/// A form made on the card: its pipeline and its root parameters' order.
pub(super) struct Made<'a> {
    /// The program.
    program: &'a HostProgram,
    /// The pipeline.
    pipeline: ComputeProgram,
    /// The root parameters, in order.
    roots: Vec<Root>,
}

/// What a root parameter of a made form binds.
#[derive(Debug, Clone, Copy)]
enum Root {
    /// The user data.
    User,
    /// A title root view or constant buffer of `kind` at `slot`, a table of
    /// one view.
    Title(RootView, u32),
    /// One of Ravana's strides tables, a table of one view.
    Strides,
    /// The tables' lists, a table of one view.
    Lists,
    /// The image of the view heap, a table of one view.
    Image,
    /// The memory directory, a table of one view.
    Directory,
    /// The fault list, a table of one view.
    Faults,
}

impl Root {
    /// What the root view of `kind` at register `slot` of space 1 binds:
    /// one of Ravana's own views, or a title root view.
    const fn of(kind: RootView, slot: u32) -> Self {
        match (kind, slot) {
            (RootView::Srv, STRIDES_SLOT | TABLE_STRIDES_SLOT) => Self::Strides,
            (RootView::Srv, LISTS_SLOT) => Self::Lists,
            (RootView::Srv, IMAGE_SLOT) => Self::Image,
            (RootView::Srv, DIRECTORY_SLOT) => Self::Directory,
            (RootView::Uav, FAULTS_SLOT) => Self::Faults,
            _ => Self::Title(kind, slot),
        }
    }
}

/// `program` made on `gpu` under the root signature the host gives it,
/// each root view and root constant buffer a table of one view, so that a
/// read past its end gives zeros; none where the validator or the card
/// refuses it, with the card's word on the error stream.
///
/// # Errors
///
/// Returns why the device was lost.
pub(super) fn made<'a>(gpu: &Gpu, program: &'a HostProgram) -> D3dResult<Option<Made<'a>>> {
    let Some(Ok(signed)) = sign_dxil(&program.finished.container) else {
        return Ok(None);
    };
    let finished = &program.finished;
    let mut parameters = Vec::new();
    let mut roots = Vec::new();
    if finished.user_dwords > 0 {
        parameters.push(RootParameter::Constants {
            register: 0,
            count: finished.user_dwords,
        });
        roots.push(Root::User);
    }
    for (kind, slots) in [
        (RootView::Cbv, &finished.root_cbvs),
        (RootView::Srv, &finished.root_srvs),
        (RootView::Uav, &finished.root_uavs),
    ] {
        for &slot in slots {
            parameters.push(RootParameter::OneView {
                kind,
                register: slot,
                space: ROOT_SPACE,
            });
            roots.push(Root::of(kind, slot));
        }
    }
    let samplers: Vec<HostSampler> = (0..)
        .zip(&program.static_samplers)
        .map(|(register, sampler)| {
            let sampler = sampler.for_host(false);
            HostSampler {
                register,
                filter: sampler.filter,
                address: sampler.address,
                mip_lod_bias: sampler.mip_lod_bias,
                max_anisotropy: sampler.max_anisotropy,
                comparison: sampler.comparison,
                border: sampler.border,
                min_lod: sampler.min_lod,
                max_lod: sampler.max_lod,
            }
        })
        .collect();
    match ComputeProgram::from_dxil_sampled(gpu, &signed, &parameters, &samplers, true) {
        Ok(pipeline) => Ok(Some(Made {
            program,
            pipeline,
            roots,
        })),
        Err(error) => {
            gpu.alive()?;
            eprintln!("    not taken: {error}");
            Ok(None)
        }
    }
}

/// A resource made up for a run, which a run's writes are read back from.
enum Held {
    /// A buffer.
    Buffer(Buffer),
    /// A texture.
    Texture(Texture),
}

/// A resource made up for a run and how a slot sees it.
enum Seen {
    /// A buffer, seen as the view says.
    Buffer(Buffer, BufferView),
    /// A texture, seen as the view says.
    Texture(Texture, TextureView),
}

impl Seen {
    /// The resource, for reading back.
    fn held(self) -> Held {
        match self {
            Self::Buffer(buffer, _) => Held::Buffer(buffer),
            Self::Texture(texture, _) => Held::Texture(texture),
        }
    }
}

/// A view made up for a run: its resource as a slot sees it, whether it is
/// written, and the strides table's word for it.
struct Shown {
    /// The resource as a slot sees it.
    seen: Seen,
    /// Whether the program writes through it.
    writable: bool,
    /// The strides table's word for it.
    stride: u32,
}

/// What a run left in one view it writes.
#[derive(PartialEq, Eq)]
pub(super) struct Written {
    /// The view: its slot of the heap and need, or its title register.
    pub(super) view: String,
    /// Its bytes.
    pub(super) bytes: Vec<u8>,
}

/// The made-up heaps of a run, the resources their views show, and the
/// views it writes.
struct Inputs {
    /// The view heap.
    heap: DescriptorHeap,
    /// The sampler heap.
    samplers: SamplerHeap,
    /// The views the run writes, in slot order, each told by name.
    held: Vec<(String, Held)>,
    /// The resources of the views it only reads, kept until it has run.
    kept: Vec<Held>,
    /// Each slot's word of the strides table.
    strides: Vec<u32>,
    /// The title memory of the buffers read through records, where there
    /// is one.
    title: Option<title::Made>,
}

/// The heaps of a run on `gpu` made afresh from `views`: every slot of the
/// view heap a view of nothing but those `views` holds or fills, and the
/// title memory where `views` lays buffers out in it, the views at the
/// slots `decoys` names showing decoys of their buffers.
///
/// # Errors
///
/// Returns the card's error.
fn inputs(gpu: &mut Gpu, views: &Views, decoys: &BTreeSet<u32>) -> D3dResult<Inputs> {
    let heap = DescriptorHeap::new(gpu, HEAP_SLOTS)?;
    for slot in 0..HEAP_SLOTS {
        heap.raw_view(gpu, slot, None)?;
    }
    let samplers = SamplerHeap::new(gpu, SAMPLER_SLOTS)?;
    let mut compares = vec![false; SAMPLER_SLOTS as usize];
    for (run, comparison) in &views.fills.samplers {
        for slot in run.clone() {
            if let Some(compare) = compares.get_mut(slot as usize) {
                *compare = *comparison;
            }
        }
    }
    for (&slot, &comparison) in &views.samplers {
        if let Some(compare) = compares.get_mut(slot as usize) {
            *compare = comparison;
        }
    }
    for (slot, &compare) in (0..).zip(&compares) {
        let state = SamplerState {
            compare,
            ..SamplerState::default()
        };
        samplers.sampler(gpu, slot, state)?;
    }
    let mut held = Vec::new();
    let mut kept = Vec::new();
    let mut strides = vec![0_u32; HEAP_SLOTS as usize];
    let mut contents = BTreeMap::new();
    let laid = |key: Key| views.title.as_ref().and_then(|title| title.laid.get(&key));
    for (&slot, &need) in &views.slots {
        let planted = views.plants.constants.get(&slot);
        let placed = laid(Key::Slot(slot));
        let size = placed.map_or(BUFFER_BYTES, |placed| placed.bytes);
        let decoy = decoys.contains(&slot);
        let Some((shown, bytes)) = shown(gpu, views.seed(slot), need, (planted, size, decoy))?
        else {
            continue;
        };
        if placed.is_some() {
            contents.insert(Key::Slot(slot), bytes);
        }
        show(gpu, &heap, slot, &shown)?;
        if let Some(word) = strides.get_mut(slot as usize) {
            *word = views.strides.get(&slot).copied().unwrap_or(shown.stride);
        }
        if shown.writable {
            held.push((format!("slot {slot} {need:?}"), shown.seen.held()));
        } else {
            kept.push(shown.seen.held());
        }
    }
    for (at, ((run, need), seed)) in views.fills.views.iter().zip(FILL_SEED..).enumerate() {
        let size = laid(Key::Run(at)).map_or(BUFFER_BYTES, |placed| placed.bytes);
        let Some((shown, bytes)) = shown(gpu, views.seed(seed), *need, (None, size, false))? else {
            continue;
        };
        if laid(Key::Run(at)).is_some() {
            contents.insert(Key::Run(at), bytes);
        }
        for slot in run.clone().filter(|slot| !views.slots.contains_key(slot)) {
            show(gpu, &heap, slot, &shown)?;
            if let Some(word) = strides.get_mut(slot as usize) {
                *word = shown.stride;
            }
        }
        if shown.writable {
            held.push((format!("slots {run:?} picked {need:?}"), shown.seen.held()));
        } else {
            kept.push(shown.seen.held());
        }
    }
    let title = match &views.title {
        Some(title) => Some(title::made(
            gpu,
            (&heap, PLACES),
            title,
            &views.image(title),
            &contents,
        )?),
        None => None,
    };
    Ok(Inputs {
        heap,
        samplers,
        held,
        kept,
        strides,
        title,
    })
}

/// What `made` leaves in the views it writes after one run on `gpu` on
/// inputs made afresh from `views`, in slot order: the writable views of the
/// heap, those picked from, then the title's root views for writing. The
/// title's root views and constant buffers lie in the heap from
/// [`FIRST_ROOT_VIEW`].
///
/// # Errors
///
/// Returns the card's error.
pub(super) fn ran(gpu: &mut Gpu, made: &Made<'_>, views: &Views) -> D3dResult<Vec<Written>> {
    run_on(gpu, made, views, true).map(|(written, _)| written)
}

/// As [`ran`], with the pages the run recorded in the fault list, where it
/// reads records: what it reached by address that no copy answers.
///
/// # Errors
///
/// Returns the card's error.
pub(super) fn ran_faulting(
    gpu: &mut Gpu,
    made: &Made<'_>,
    views: &Views,
) -> D3dResult<(Vec<Written>, Vec<u32>)> {
    run_on(gpu, made, views, true)
}

/// What the views `made` writes hold as inputs made afresh from `views` on
/// `gpu`, nothing run: what a run that writes nothing leaves.
///
/// # Errors
///
/// Returns the card's error.
pub(super) fn unran(gpu: &mut Gpu, made: &Made<'_>, views: &Views) -> D3dResult<Vec<Written>> {
    run_on(gpu, made, views, false).map(|(written, _)| written)
}

/// The card time of one dispatch of `made` on `gpu` over inputs made once
/// from `views`, in video memory where the card gives it, the median of
/// [`TIMED_RUNS`] after a first that is not counted; none where the card
/// gives no time.
///
/// # Errors
///
/// Returns the card's error.
pub(super) fn timed(gpu: &mut Gpu, made: &Made<'_>, views: &Views) -> D3dResult<Option<Duration>> {
    let stamps = Timestamps::new(gpu, 2)?;
    let mut times = Vec::new();
    VIDEO.store(true, Ordering::Relaxed);
    let in_video = bound_inputs(gpu, made, views);
    VIDEO.store(false, Ordering::Relaxed);
    let bound = if let Ok(bound) = in_video {
        bound
    } else {
        gpu.alive()?;
        bound_inputs(gpu, made, views)?
    };
    for run in 0..=TIMED_RUNS {
        gpu.run(|commands| {
            bound.record(commands, made);
            commands.timestamp(&stamps, 0);
            commands.dispatch(GROUPS[0], GROUPS[1], 1);
            commands.timestamp(&stamps, 1);
            commands.resolve(&stamps);
        })?;
        if run > 0
            && let Some(time) = stamps.between(0, 1)
        {
            times.push(time);
        }
    }
    times.sort_unstable();
    Ok(times.get(times.len() / 2).copied())
}

/// Every root view a form binds that is a title's, in the order the made
/// heap holds their views from [`FIRST_ROOT_VIEW`]: its root constant
/// buffers, then its root views for reading and for writing, Ravana's own
/// left out.
fn title_roots(made: &Made<'_>) -> Vec<(RootView, u32)> {
    let finished = &made.program.finished;
    finished
        .root_cbvs
        .iter()
        .map(|&slot| (RootView::Cbv, slot))
        .chain(finished.root_srvs.iter().map(|&slot| (RootView::Srv, slot)))
        .chain(finished.root_uavs.iter().map(|&slot| (RootView::Uav, slot)))
        .filter(|&(kind, slot)| matches!(Root::of(kind, slot), Root::Title(..)))
        .collect()
}

/// The inputs of a run of `made` on `gpu` made afresh from `views`, with
/// the title's root views made, the strides table, the lists, the events'
/// view where asked, and the user data.
struct Bound {
    /// The inputs.
    inputs: Inputs,
    /// The heap slot of each title root view, by its kind and register.
    title_views: BTreeMap<(RootView, u32), u32>,
    /// The strides table and the lists, kept until the run has ended.
    tables: [Buffer; 2],
    /// The user data.
    user: Vec<u32>,
}

impl Bound {
    /// Records into `commands` the heaps, the program `made` and its root
    /// parameters as these inputs bind them.
    fn record(&self, commands: &mut ravana_d3d::Commands<'_>, made: &Made<'_>) {
        let heap = &self.inputs.heap;
        commands.use_heaps(heap, &self.inputs.samplers);
        commands.use_program(&made.pipeline);
        let titled = self.inputs.title.is_some();
        for (index, root) in (0..).zip(&made.roots) {
            let place = match *root {
                Root::User => {
                    commands.root_constants(index, &self.user);
                    continue;
                }
                Root::Title(kind, slot) => self.title_views.get(&(kind, slot)).copied(),
                Root::Strides => Some(STRIDES_VIEW),
                Root::Lists => Some(LISTS_VIEW),
                Root::Image => titled.then_some(IMAGE_VIEW),
                Root::Directory => titled.then_some(DIRECTORY_VIEW),
                Root::Faults => titled.then_some(FAULTS_VIEW),
            };
            if let Some(place) = place {
                commands.root_table(index, heap, place);
            }
        }
    }
}

/// The inputs of a run of `made` on `gpu` made afresh from `views`, as
/// [`Bound`] holds them, the views of the entries the form reads only
/// through records that read by address showing decoys.
///
/// # Errors
///
/// Returns the card's error.
fn bound_inputs(gpu: &mut Gpu, made: &Made<'_>, views: &Views) -> D3dResult<Bound> {
    let mut inputs = inputs(gpu, views, &views.decoyed(made.program))?;
    let mut title_views = BTreeMap::new();
    for (place, (kind, slot)) in (FIRST_ROOT_VIEW..).zip(title_roots(made)) {
        let (seed, view, writable) = match kind {
            RootView::Cbv => (CONSTANTS_SEED | slot, BufferView::Constant, false),
            RootView::Srv => (place, BufferView::Raw, false),
            RootView::Uav => (place, BufferView::Raw, true),
        };
        let buffer = buffer(gpu, views.seed(seed), writable)?;
        inputs
            .heap
            .buffer_view(gpu, place, &buffer, view, writable)?;
        title_views.insert((kind, slot), place);
        if writable {
            inputs
                .held
                .push((format!("title u{slot}"), Held::Buffer(buffer)));
        } else {
            inputs.kept.push(Held::Buffer(buffer));
        }
    }
    let table = slot_words(gpu, &inputs.strides)?;
    inputs
        .heap
        .buffer_view(gpu, STRIDES_VIEW, &table, BufferView::Raw, false)?;
    let slots: Vec<u32> = (0..HEAP_SLOTS).collect();
    let lists = slot_words(gpu, &slots)?;
    inputs
        .heap
        .buffer_view(gpu, LISTS_VIEW, &lists, BufferView::Raw, false)?;
    if super::CUT_OFFS.load(Ordering::Relaxed) {
        let bytes = u64::from(EVENTS * EVENT_BYTES);
        let events = Buffer::committed(gpu, MemoryKind::System, bytes, true)?;
        events.write(0, &vec![0; usize::try_from(bytes).unwrap_or(0)]);
        inputs
            .heap
            .buffer_view(gpu, events_slot(NULL_SLOT), &events, BufferView::Raw, true)?;
        inputs
            .held
            .push((String::from(EVENTS_VIEW), Held::Buffer(events)));
    }
    let user = user_data(made.program, views);
    Ok(Bound {
        inputs,
        title_views,
        tables: [table, lists],
        user,
    })
}

/// [`ran_faulting`] where `dispatch`, else [`unran`] with no fault list.
///
/// # Errors
///
/// Returns the card's error.
fn run_on(
    gpu: &mut Gpu,
    made: &Made<'_>,
    views: &Views,
    dispatch: bool,
) -> D3dResult<(Vec<Written>, Vec<u32>)> {
    let bound = bound_inputs(gpu, made, views)?;
    if dispatch {
        gpu.run(|commands| {
            bound.record(commands, made);
            commands.dispatch(GROUPS[0], GROUPS[1], 1);
        })?;
    }
    let Bound {
        inputs: Inputs {
            held, kept, title, ..
        },
        tables,
        ..
    } = bound;
    drop(kept);
    drop(tables);
    let faults = match &title {
        Some(title) if dispatch => title.faults(),
        _ => Vec::new(),
    };
    let mut left = Vec::new();
    for (label, made_view) in held {
        let bytes = match made_view {
            Held::Buffer(buffer) => {
                let mut bytes = vec![0; usize::try_from(buffer.size()).unwrap_or(0)];
                buffer.read(0, &mut bytes);
                bytes
            }
            Held::Texture(texture) => texture.download(gpu)?,
        };
        left.push(Written { view: label, bytes });
    }
    Ok((left, faults))
}

/// The view `need` asks for made up on `gpu`, a buffer's of `size` bytes,
/// its contents from `seed` with the dwords `planted` gives in place, and
/// those contents; where `decoy`, a buffer's shows a decoy of the same
/// bytes, every dword [`DECOY`], its contents still the made-up ones. None
/// for a view the check does not make; a texture's contents are none.
///
/// # Errors
///
/// Returns the card's error.
fn shown(
    gpu: &mut Gpu,
    seed: u32,
    need: ViewNeed,
    (planted, size, decoy): (Option<&BTreeMap<u32, u32>>, u64, bool),
) -> D3dResult<Option<(Shown, Vec<u8>)>> {
    let writable = need.writable();
    let (view, stride) = match need {
        ViewNeed::Raw { .. } => (BufferView::Raw, 1),
        ViewNeed::Typed { .. } => (BufferView::Typed(TexelFormat::Rgba32Float), 16),
        ViewNeed::Structured { stride, .. } => (BufferView::Structured(stride), stride),
        ViewNeed::Constant => (BufferView::Constant, 0),
        ViewNeed::Texture { kind, element, .. } => {
            let shown = texture_shown(gpu, seed, (kind, element, writable))?;
            return Ok(shown.map(|shown| (shown, Vec::new())));
        }
        ViewNeed::Sampler { .. } => return Ok(None),
    };
    let mut bytes = contents(seed, writable, size);
    for (&dword, &number) in planted.into_iter().flatten() {
        let at = dword as usize * 4;
        if let Some(place) = bytes.get_mut(at..at + 4) {
            place.copy_from_slice(&number.to_le_bytes());
        }
    }
    let made = if decoy {
        let decoyed: Vec<u8> = (0..bytes.len() / 4)
            .flat_map(|_| DECOY.to_le_bytes())
            .collect();
        buffer_of(gpu, &decoyed)?
    } else {
        buffer_of(gpu, &bytes)?
    };
    Ok(Some((
        Shown {
            seen: Seen::Buffer(made, view),
            writable,
            stride,
        },
        bytes,
    )))
}

/// The texture of resource kind `kind` and element `element` made up on
/// `gpu`, for writing where `writable`, its texels from `seed`; none for a
/// kind the check does not make.
///
/// # Errors
///
/// Returns the card's error.
fn texture_shown(
    gpu: &mut Gpu,
    seed: u32,
    (kind, element, writable): (u32, u32, bool),
) -> D3dResult<Option<Shown>> {
    let format = match element & 0xFF {
        8 | 11 | 12 => TexelFormat::Rgba16Float,
        WIDE_SIGNED | WIDE_UNSIGNED => TexelFormat::Rg32Uint,
        3 | 5 => TexelFormat::R32Uint,
        2 | 4 => TexelFormat::R32Sint,
        _ => TexelFormat::Rgba32Float,
    };
    let (size, view) = match (kind, writable) {
        (ROW, _) => ([TEXTURE_SIZE, 1, 1], TextureView::Row),
        (ROWS, _) => ([TEXTURE_SIZE, 1, 4], TextureView::Rows),
        (SINGLE, _) => ([TEXTURE_SIZE, TEXTURE_SIZE, 1], TextureView::Single),
        (LAYERS, _) => ([TEXTURE_SIZE, TEXTURE_SIZE, 4], TextureView::Array),
        (CUBE, false) => ([TEXTURE_SIZE, TEXTURE_SIZE, 6], TextureView::Cube),
        (CUBES, false) => ([TEXTURE_SIZE, TEXTURE_SIZE, 12], TextureView::Cubes),
        (VOLUME, _) => ([VOLUME_SIZE; 3], TextureView::Volume),
        _ => return Ok(None),
    };
    let texture = match view {
        TextureView::Volume => Texture::volume(gpu, format, size, writable)?,
        TextureView::Row | TextureView::Rows => {
            Texture::rows(gpu, format, size[0], size[2], writable)?
        }
        _ => Texture::new(gpu, format, size, writable)?,
    };
    texture.upload(gpu, &texture_bytes(format, size, seed))?;
    Ok(Some(Shown {
        seen: Seen::Texture(texture, view),
        writable,
        stride: 0,
    }))
}

/// Writes the view `shown` at `slot` of `heap` on `gpu`.
///
/// # Errors
///
/// Returns the card's error.
fn show(gpu: &Gpu, heap: &DescriptorHeap, slot: u32, shown: &Shown) -> D3dResult<()> {
    match &shown.seen {
        Seen::Buffer(buffer, view) => heap.buffer_view(gpu, slot, buffer, *view, shown.writable),
        Seen::Texture(texture, view) => {
            heap.texture_view(gpu, slot, texture, *view, shown.writable)
        }
    }
}

/// The made-up texels of a texture of `format` and `size` from `seed`, rows
/// packed and layers in order: each dword from its place, small numbers
/// mostly.
fn texture_bytes(format: TexelFormat, size: [u32; 3], seed: u32) -> Vec<u8> {
    let dwords = size.iter().product::<u32>() * format.bytes() / 4;
    (0..dwords)
        .flat_map(|dword| made_word(seed, dword).to_le_bytes())
        .collect()
}

/// A buffer of [`BUFFER_BYTES`] on `gpu`: its dwords made up from `seed`
/// and their places where it is read, zeros where it is written.
///
/// # Errors
///
/// Returns the card's error.
fn buffer(gpu: &Gpu, seed: u32, writable: bool) -> D3dResult<Buffer> {
    buffer_of(gpu, &contents(seed, writable, BUFFER_BYTES))
}

/// The bytes of a made-up buffer of `size` bytes: its dwords made up from
/// `seed` and their places where it is read, zeros where it is written.
fn contents(seed: u32, writable: bool, size: u64) -> Vec<u8> {
    if writable {
        vec![0; usize::try_from(size).unwrap_or(0)]
    } else {
        (0..u32::try_from(size / 4).unwrap_or(0))
            .flat_map(|dword| made_word(seed, dword).to_le_bytes())
            .collect()
    }
}

/// A buffer holding `bytes` on `gpu`, which a view for writing may show.
///
/// # Errors
///
/// Returns the card's error.
fn buffer_of(gpu: &Gpu, bytes: &[u8]) -> D3dResult<Buffer> {
    let size = u64::try_from(bytes.len()).unwrap_or(0);
    let buffer = Buffer::committed(gpu, memory(), size, true)?;
    buffer.write(0, bytes);
    Ok(buffer)
}

/// A buffer of `words`, one a heap slot, on `gpu`: the strides table, or
/// the tables' lists.
///
/// # Errors
///
/// Returns the card's error.
fn slot_words(gpu: &Gpu, words: &[u32]) -> D3dResult<Buffer> {
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let size = u64::try_from(bytes.len()).unwrap_or(0);
    let buffer = Buffer::committed(gpu, memory(), size, false)?;
    buffer.write(0, &bytes);
    Ok(buffer)
}

/// A made-up dword of the contents of seed `seed`, at dword `dword`: a
/// small whole number, 0 or 1.0 by its place, so that loops over data stay
/// short; with a salt, a random dword of the three ([`random_word`]).
fn made_word(seed: u32, dword: u32) -> u32 {
    if seed == ZEROS {
        return 0;
    }
    let salt = SALT.load(Ordering::Relaxed);
    if salt != 0 {
        return random_word(mixed(salt, seed, dword));
    }
    let mixed = (seed.wrapping_mul(0x9E37_79B1) ^ dword.wrapping_mul(0x85EB_CA77)).rotate_left(13);
    match mixed % 4 {
        0 => 0x3F80_0000,
        1 => mixed >> 28,
        _ => 0,
    }
}

/// The bits the salt `salt`, the contents' seed `seed` and the dword
/// `dword` hash to.
fn mixed(salt: u32, seed: u32, dword: u32) -> u64 {
    let picked = (u64::from(salt) << 32) | u64::from(seed);
    let mut word = picked ^ u64::from(dword).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    word ^= word >> 30;
    word = word.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    word ^= word >> 27;
    word = word.wrapping_mul(0x94D0_49BB_1331_11EB);
    word ^ (word >> 31)
}

/// A random dword of the bits `mixed`, by turns: 0, 1.0, a float from -8
/// to 8, a whole number below 64, a byte, every bit set, or any bits.
fn random_word(mixed: u64) -> u32 {
    let high = u32::try_from(mixed >> 32).unwrap_or(0);
    match mixed % 8 {
        0 => 0,
        1 => 0x3F80_0000,
        2 | 3 => ((f32::from_bits(0x3F80_0000 | (high >> 9)) - 1.5) * 16.0).to_bits(),
        4 => high % 64,
        5 => high & 0xFF,
        6 => u32::MAX,
        _ => high,
    }
}

/// The user data of `program` for a run on `views`: each table's place,
/// and its list's place among the tables' lists and its records' in the
/// image, which are the same; each root constant a small whole number by
/// its index, random below 17 with a salt, or 0 where the inputs are zeros;
/// the copies run's base, the fed heap's start and bytes and the image's
/// slots where the buffers read through records lie in title memory; and
/// the other host words 0.
fn user_data(program: &HostProgram, views: &Views) -> Vec<u32> {
    let salt = SALT.load(Ordering::Relaxed);
    let constant = |index: u32| {
        if views.fills.zeros {
            0
        } else if salt != 0 {
            1 + u32::try_from(mixed(salt, CONSTANTS_SEED, index) % 16).unwrap_or(0)
        } else {
            1 + index % 4
        }
    };
    let mut user = (0..program.finished.user_dwords)
        .map(constant)
        .collect::<Vec<_>>();
    for word in &program.user_words {
        let Some(place) = user.get_mut(word.index as usize) else {
            continue;
        };
        let title = views.title.as_ref();
        *place = match word.kind {
            WordKind::Table | WordKind::Host(HostWord::TableList | HostWord::TableRecords) => {
                views.tables.get(&word.slot).copied().unwrap_or(0)
            }
            WordKind::Host(HostWord::CopiesBase) if title.is_some() => COPIES_BASE,
            WordKind::Host(HostWord::FedStart) if title.is_some() => Title::fed_start(),
            WordKind::Host(HostWord::FedLength) => title.map_or(0, Title::fed_length),
            WordKind::Host(HostWord::ImageSlots) if title.is_some() => HEAP_SLOTS,
            WordKind::Host(_) => 0,
            WordKind::Constants => views
                .plants
                .roots
                .get(&(word.slot, word.dword))
                .copied()
                .unwrap_or_else(|| constant(word.index)),
        };
    }
    user
}
