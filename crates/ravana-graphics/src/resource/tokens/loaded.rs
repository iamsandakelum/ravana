//! Loaded textures under tokens: a texture the title places from a
//! streamed resource's memory is detiled whole at its placement into
//! upload memory, uploaded by the next drain and shown from then on, its
//! level set never changing. The title's memory field and the resource
//! objects made at it name its token; once none does, the token goes. The
//! title's processor readers of such a texture get plain images of its
//! levels, taken from the upload memory while no drain has sent it and
//! read back from the card after, the asking thread waiting, kept with the
//! token while it lives; and the start of its memory laid out again from
//! them. The title memory each thread's placements were detiled from is
//! noted, for its pages to be given up at the placement's end.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use super::super::copies;
use super::super::sizes::{Footprint, Placed};
use super::detile::{self, Detile, Image, Levels, Read, Staging};
use super::drain::{self, RESTING};
use super::ops::Op;
use super::record::{Kind, Range, Record};
use super::{Count, Layer, Premise, State, change, key_of, record_in};
use crate::list::host::HostList;
use crate::memory::factory;

/// The copy-source state.
const COPY_SOURCE: u32 = 0x800;

/// Upload memory a texture was detiled into, with each host subresource's
/// footprint in it.
type Staged = (Arc<Staging>, Vec<(u32, Placed)>);

/// What a loaded token holds beside a streamed token's record.
#[derive(Debug)]
pub(super) struct Loaded {
    /// The upload memory its texture was detiled into, with each host
    /// subresource's footprint in it, until a drain sends the texture.
    pub(super) staging: Option<Staged>,
    /// Whether the title's memory field names it.
    pub(super) field: bool,
    /// Whether the field was told of since the hand-out.
    pub(super) told: bool,
    /// The resource objects made at it that live.
    pub(super) objects: u32,
    /// The plain images of its levels handed to the title's readers, by
    /// level and slice.
    pub(super) images: HashMap<(u32, u32), Image>,
}

thread_local! {
    /// The title memory this thread's loaded tokens were detiled from since
    /// the last look: each range's start and bytes.
    static PLACED: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
}

/// The title memory the calling thread's loaded tokens were detiled from
/// since the last call, taken: each range's start and bytes.
pub fn take_placed() -> Vec<(usize, usize)> {
    PLACED.with(|placed| std::mem::take(&mut *placed.borrow_mut()))
}

/// `len` bytes of title memory at `memory`.
///
/// # Safety
///
/// The bytes are readable and nothing writes them while the slice lives.
unsafe fn title_bytes<'a>(memory: usize, len: u64) -> Option<&'a [u8]> {
    let len = usize::try_from(len).ok()?;
    let start = std::ptr::with_exposed_provenance::<u8>(memory);
    (memory != 0).then(|| unsafe { std::slice::from_raw_parts(start, len) })
}

/// The tight rows of the footprint `placed` of `footprint`'s rows and depth
/// in `bytes`; none when they run past them.
fn rows(bytes: &[u8], placed: &Placed, footprint: &Footprint) -> Option<Vec<u8>> {
    let start = usize::try_from(placed.offset).ok()?;
    let pitch = usize::try_from(placed.pitch).ok()?;
    let row = usize::try_from(footprint.row_size).ok()?;
    let count =
        usize::try_from(footprint.rows).ok()? * usize::try_from(placed.depth.max(1)).ok()?;
    let mut tight = Vec::with_capacity(row * count);
    for index in 0..count {
        let at = start + index * pitch;
        tight.extend_from_slice(bytes.get(at..at + row)?);
    }
    Some(tight)
}

/// Whole milliseconds since `started`.
fn milliseconds(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Subresource `index` of the texture of `levels`, of `footprint`, read back
/// from the card: one list copying it into a read-back buffer, run with
/// nothing in flight and waited for, the texture moved from the shader-read
/// states a sent token texture rests in to copy source and back; none
/// without a host, a texture made or the memory.
fn read_back(levels: &Levels, index: u32, footprint: &Footprint) -> Option<Vec<u8>> {
    let host = crate::host::made()?;
    let texture = levels.made()?;
    let size = u64::from(footprint.placed.pitch)
        * u64::from(footprint.rows)
        * u64::from(footprint.placed.depth.max(1));
    let buffer = factory::make(host, factory::Kind::ReadBack, size)?;
    let placed = Placed {
        offset: 0,
        ..footprint.placed
    };
    let mut list = HostList::fresh(host).ok()?;
    list.time_work(
        host,
        crate::output::card_times::Program::Own("token read-backs"),
    );
    copies::transition(list.list(), texture.texture(), RESTING, COPY_SOURCE);
    drain::copy_out(
        list.list(),
        texture.texture(),
        index,
        &buffer.resource,
        &placed,
    );
    copies::transition(list.list(), texture.texture(), COPY_SOURCE, RESTING);
    let ran = list.close().is_ok() && host.run_now(&[list.command_list()]).is_ok();
    list.recycle();
    if !ran || buffer.cpu == 0 {
        return None;
    }
    let length = usize::try_from(size).ok()?;
    let start = std::ptr::with_exposed_provenance::<u8>(buffer.cpu);
    let bytes = unsafe { std::slice::from_raw_parts(start, length) };
    rows(bytes, &placed, footprint)
}

impl Layer {
    /// A loaded token for `range`, of kind [`Kind::Loaded`], whose texture
    /// lies whole in title memory at `memory` as its description lays it
    /// out: detiled now into upload memory, its upload queued and the token
    /// showing the texture from the drain that sends it, its memory noted
    /// for this thread's placement. None, the texture left on title memory,
    /// when no shape takes the description, its host texture starts past
    /// level 0, or the host has no upload memory now.
    pub fn hand_out_loaded(&self, range: &Range, memory: usize) -> Option<u64> {
        self.hand_out_loaded_with(range, memory, &Staging::upload)
    }

    /// [`Layer::hand_out_loaded`], upload memory taken from `staging`.
    pub(super) fn hand_out_loaded_with(
        &self,
        range: &Range,
        memory: usize,
        staging: &dyn Fn(u64) -> Option<Staging>,
    ) -> Option<u64> {
        if range.kind != Kind::Loaded {
            let texinfo = range.texinfo;
            self.counts.premise(Premise::KindsMixed, || {
                format!("texinfo {texinfo:#x} was handed out as loaded with another kind")
            });
            return None;
        }
        let key = key_of(&range.description);
        let Some(shape) = detile::shape(&key, 0).filter(|shape| shape.base() == 0) else {
            self.counts.add(Count::LoadedRefused, 1);
            return None;
        };
        let layout = shape.layout();
        let len = layout.size.min(range.size);
        let bytes = unsafe { title_bytes(memory, len) }?;
        let read = Read {
            new: (0, layout.desc.mips),
            offset: 0,
            bytes,
            image: None,
            cpu: false,
            check: false,
        };
        let Detile::Done(detiled) = detile::detile(&shape, &read, staging) else {
            self.counts.add(Count::LoadedRefused, 1);
            return None;
        };
        let Some((staged, copies)) = detiled.upload else {
            self.counts.add(Count::LoadedRefused, 1);
            return None;
        };
        self.counts.add(Count::HandedLoaded, 1);
        self.counts.add(Count::LoadedBytes, detiled.bytes);
        self.counts.add(Count::NotDetiled, detiled.failed);
        let staged = Arc::new(staged);
        let levels = Levels::new(Arc::clone(&shape));
        let mut record = Record::new(range, key);
        record.loaded = Some(Loaded {
            staging: Some((Arc::clone(&staged), copies.clone())),
            field: true,
            told: false,
            objects: 0,
            images: HashMap::new(),
        });
        change::open_loaded(
            &mut record,
            Arc::clone(&levels),
            (0, layout.desc.mips),
            detiled.done,
        );
        self.queue().push(Op::Upload {
            into: levels,
            staging: staged,
            copies,
        });
        let token = {
            let mut state = self.state();
            let token = self.insert(&mut state, record);
            let State { slots, store, .. } = &mut *state;
            let record = record_in(slots, token).ok()?;
            change::advance(token, record, &mut self.reach(store));
            token
        };
        PLACED.with(|placed| {
            placed
                .borrow_mut()
                .push((memory, usize::try_from(len).unwrap_or(0)));
        });
        Some(token)
    }

    /// The record of loaded token `token` in `slots`; none, said, for one
    /// not known or of another kind, `what` naming the use.
    fn loaded_record<'a>(
        &self,
        slots: &'a mut [super::Slot],
        token: u64,
        what: &str,
    ) -> Option<&'a mut Record> {
        match record_in(slots, token) {
            Ok(record) if record.loaded.is_some() => Some(record),
            Ok(_) => {
                self.counts.premise(Premise::KindsMixed, || {
                    format!("{what} of the streamed token {token:#x}")
                });
                None
            }
            Err(premise) => {
                self.counts
                    .premise(premise, || format!("{what} of {token:#x}"));
                None
            }
        }
    }

    /// Whether the title's memory field names loaded token `token`: once it
    /// does not and no object made at it lives, the token goes.
    pub fn field_names(&self, token: u64, names: bool) {
        let mut state = self.state();
        let Some(record) = self.loaded_record(&mut state.slots, token, "the memory field") else {
            return;
        };
        let Some(loaded) = record.loaded.as_mut() else {
            return;
        };
        if !names && loaded.objects == 0 && !loaded.told {
            self.counts.add(Count::NamedByNothing, 1);
        }
        loaded.field = names;
        loaded.told = true;
        if !names && loaded.objects == 0 {
            self.release_loaded(&mut state, token);
        }
    }

    /// Title pages of loaded textures were given up at a placement's end:
    /// `discarded` bytes whose contents the system may drop, `reset` bytes
    /// reset, and `outside` bytes outside the arena kept.
    pub fn pages_given(&self, discarded: u64, reset: u64, outside: u64) {
        self.counts.add(Count::PagesDiscarded, discarded);
        self.counts.add(Count::PagesReset, reset);
        self.counts.add(Count::PagesOutside, outside);
    }

    /// A resource object was made at loaded token `token`: counted, the
    /// token living while it does; the texture the object stands for, none
    /// for a token not known.
    pub fn object_made(&self, token: u64) -> Option<Arc<Levels>> {
        let mut state = self.state();
        let record = self.loaded_record(&mut state.slots, token, "an object made")?;
        let levels = record.shown.as_ref()?.levels.clone();
        if let Some(loaded) = record.loaded.as_mut() {
            loaded.objects += 1;
        }
        self.counts.add(Count::LoadedObjects, 1);
        Some(levels)
    }

    /// A resource object made at loaded token `token` went: with none left
    /// and the memory field not naming it, the token goes.
    pub fn object_gone(&self, token: u64) {
        let mut state = self.state();
        let Some(record) = self.loaded_record(&mut state.slots, token, "an object gone") else {
            return;
        };
        let Some(loaded) = record.loaded.as_mut() else {
            return;
        };
        loaded.objects = loaded.objects.saturating_sub(1);
        if loaded.objects == 0 && !loaded.field {
            self.release_loaded(&mut state, token);
        }
    }

    /// Whether `token` is a loaded token the layer knows.
    pub fn is_loaded(&self, token: u64) -> bool {
        let mut state = self.state();
        record_in(&mut state.slots, token).is_ok_and(|record| record.loaded.is_some())
    }

    /// The description key of `token`'s texture, the title's words with
    /// the padding cleared; none for a token not known.
    pub fn key(&self, token: u64) -> Option<[u32; 14]> {
        let mut state = self.state();
        record_in(&mut state.slots, token)
            .ok()
            .map(|record| record.key)
    }

    /// A resource object at loaded token `token` was made in a layout that
    /// writes, written through a view, or mapped for the processor, `what`
    /// saying which: no such object may be, as its levels are the card's
    /// alone. Said.
    pub fn object_misused(&self, token: u64, what: &str) {
        self.counts.premise(Premise::LoadedObject, || {
            format!("the object at the loaded token {token:#x} was {what}")
        });
    }

    /// Loaded token `token` goes, with the images kept for its readers.
    fn release_loaded(&self, state: &mut State, token: u64) {
        self.counts.add(Count::LoadedReleased, 1);
        self.free(state, token);
    }

    /// The plain image of level `level` of slice `slice` of loaded token
    /// `token`, tight rows: from the upload memory its texture was detiled
    /// into while no drain has sent it, else read back from the card, the
    /// calling thread waiting; kept with the token for the title's readers
    /// from then on. None for a token not loaded (said), a level its
    /// texture lacks, or one the card did not give back (said).
    pub fn level_image(&self, token: u64, level: u32, slice: u32) -> Option<Image> {
        let image = self.image(token, (level, slice))?;
        let mut state = self.state();
        if let Ok(record) = record_in(&mut state.slots, token)
            && let Some(loaded) = record.loaded.as_mut()
        {
            loaded.images.insert((level, slice), image.clone());
        }
        Some(image)
    }

    /// The plain image of `(level, slice)` of loaded token `token`, from the
    /// images kept, the upload memory while unsent, or the card; not kept.
    fn image(&self, token: u64, (level, slice): (u32, u32)) -> Option<Image> {
        let (levels, staging) = {
            let mut state = self.state();
            let record = self.loaded_record(&mut state.slots, token, "a level image")?;
            let loaded = record.loaded.as_ref()?;
            if let Some(image) = loaded.images.get(&(level, slice)) {
                return Some(image.clone());
            }
            (
                record.shown.as_ref()?.levels.clone(),
                loaded.staging.clone(),
            )
        };
        let shape = levels.shape();
        let index = shape.subresource(level, slice)?;
        let footprint = shape.footprint(index)?;
        let bytes = if let Some((staged, copies)) = staging {
            let placed = copies
                .iter()
                .find(|(at, _)| *at == index)
                .map(|(_, placed)| *placed)?;
            self.counts.add(Count::ImagesStaged, 1);
            rows(staged.bytes(), &placed, &footprint)?
        } else {
            let started = Instant::now();
            let read = read_back(&levels, index, &footprint);
            self.counts.add(Count::ImagesRead, 1);
            self.counts
                .add(Count::ImagesWaitedMs, milliseconds(started));
            let Some(read) = read else {
                self.counts.premise(Premise::NotReadBack, || {
                    format!("level {level} of slice {slice} of {token:#x} was not read back from the card")
                });
                return None;
            };
            read
        };
        let layout = shape.layout();
        Some(Image {
            bytes: bytes.into(),
            width: layout.desc.width.checked_shr(level).unwrap_or(0).max(1),
            height: layout.desc.height.checked_shr(level).unwrap_or(0).max(1),
            depth: footprint.placed.depth.max(1),
            row_bytes: u32::try_from(footprint.row_size).ok()?,
            rows: footprint.rows,
        })
    }

    /// The first `len` bytes of loaded token `token`'s memory as the title
    /// laid them out, made again from its level images: every piece the
    /// range covers tiled back by the description's layout; none for a
    /// token not loaded or a piece not had.
    pub fn memory_start(&self, token: u64, len: usize) -> Option<Vec<u8>> {
        let levels = {
            let mut state = self.state();
            let record = self.loaded_record(&mut state.slots, token, "the memory start")?;
            record.shown.as_ref()?.levels.clone()
        };
        let shape = levels.shape();
        let layout = shape.layout();
        let mut memory = vec![0; usize::try_from(layout.size).ok()?];
        let end = u64::try_from(len).ok()?;
        for level in 0..layout.desc.mips {
            for slice in 0..shape.slices() {
                let Some((start, _)) = detile::place(layout, level, slice) else {
                    continue;
                };
                if start >= end {
                    continue;
                }
                let image = self.image(token, (level, slice))?;
                let row = usize::try_from(image.row_bytes).ok()?;
                let rows = usize::try_from(image.rows).ok()?;
                layout
                    .tile(&mut memory, level, slice, &image.bytes, row, row * rows)
                    .ok()?;
            }
        }
        memory.truncate(len);
        Some(memory)
    }
}
