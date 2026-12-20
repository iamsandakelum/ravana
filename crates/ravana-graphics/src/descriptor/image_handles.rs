//! Image handles at the game's view writes: with programs reading textures
//! through their records (`RAVANA_IMAGE_RECORDS`, `crate::draw::images`),
//! or alone with `RAVANA_IMAGE_HANDLES=1`. A handle let go is retired only
//! once the lists live then have run, a list being live from its first
//! bind of a program reading textures through records. Every view slot
//! holding a shader-resource view of a texture names the handle of its
//! record's view in the registry (`super::handles`): its kind word the
//! image kind with the handle's number, its image fields the handle's
//! generation, slot and naming changed under one lock. The device methods
//! name the slots they write, a descriptor copy and a fill of a table in a
//! heap of its own the slots they changed, and a round the slots of a
//! placed heap whose record it found new; a word found naming a handle
//! other than its record's, as a copy of bytes may carry after the handle
//! it named was retired, is written again. Any other view written lets go
//! of what the slot named. Where every handle is taken a slot gets the kind
//! of none.
//!
//! A handle assigned at a write first shows the view the slot showed
//! before, where the two read alike as a rewritten slot keeps what it
//! showed (`super::kin`), else its kind's null; then its view is made from
//! its record on the writing thread, as a slot the title heap mirrors is
//! made at the write (`super::pc`). Where it cannot be shown yet it keeps
//! what it shows: held for a copy not on the card for every list that may
//! read it (`RAVANA_SHOW_AFTER`, the texture events), made again once it
//! is, gone or held 120 frames, or, showing nothing, as the submission whose
//! lead-in carries the copy's first upload goes to the card; waiting for a
//! texture with no copy yet or a token with no texture ahead of its
//! readers, made again once it has one, a held or waiting view of its own
//! of the same placed texture kept while that texture's new copy is not
//! on the card (`RAVANA_TEXTURE_HOLDS`). A handle made before is made
//! again in place, a repoint, where the copy it shows gives way, as the
//! slots showing it are made again: a token's texture exchanged, a copy
//! taken out or replaced by filled levels. A slot the game's pool takes
//! back, once no list in flight may read it (`super::freed`), names
//! nothing and gets the kind of none; the slots of a heap that goes name
//! nothing. Where no draw readies the textures handles show, they are kept
//! by events of their own (`textures`).
//!
//! A line a second tells the views made, those that first showed the view
//! their slot showed before, those held for a copy, the handles waiting
//! for a texture now, the words written again and the handles made null.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::D3D12_CPU_DESCRIPTOR_HANDLE;

use super::handles::{Class, Handle, Named, Null, Reading, Registry};
use super::heap::DescriptorHeap;
use super::pc::{self, Held, Making};
use super::record::{self, Kind, VIEW_TAG, kind_word};
use super::shader_words::{self, ImageFields};
use super::view::{TitleView, placed_address};
use super::{heap_image, kin, table};
use crate::host::Host;
use crate::list::host::HostList;
use crate::resource::copies::{self, Ask, PcTexture};
use crate::resource::tokens;

/// What a test on a thread names slots with.
#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub(crate) enum Tested {
    /// The process's handles, as the switch says.
    Switch,
    /// None.
    Off,
    /// A test's own.
    With(&'static Images),
}

#[cfg(test)]
thread_local! {
    /// What a test on this thread names slots with.
    pub(crate) static TESTED: std::cell::Cell<Tested> = const { std::cell::Cell::new(Tested::Switch) };
}

/// Whether slots name image handles with no program reading them:
/// `RAVANA_IMAGE_HANDLES`, only with 1.
static IMAGE_HANDLES: Flag = Flag::new("RAVANA_IMAGE_HANDLES", Rule::OnlyIfOne);

/// Whether slots name image handles: with programs reading textures
/// through their records (`crate::draw::images::on`), or alone with
/// `RAVANA_IMAGE_HANDLES=1`; with the shader words and the heap images on.
pub fn on() -> bool {
    (crate::draw::images::on() || IMAGE_HANDLES.on()) && shader_words::on() && heap_image::on()
}

/// The process's handles, made once its registry is.
static IMAGES: OnceLock<Images> = OnceLock::new();

/// The handles slots are named with: the process's, where slots name them
/// and its registry was made with the first view heap; a test's own on
/// its thread.
pub fn active() -> Option<&'static Images> {
    #[cfg(test)]
    match TESTED.get() {
        Tested::Switch => {}
        Tested::Off => return None,
        Tested::With(images) => return Some(images),
    }
    if !on() {
        return None;
    }
    if let Some(images) = IMAGES.get() {
        return Some(images);
    }
    let registry = super::handles::registry()?;
    Some(IMAGES.get_or_init(|| {
        crate::output::meter::add_speaker(speak);
        Images::new(registry)
    }))
}

/// A buffer, as a resource's or a view's dimension.
const BUFFER: u32 = 1;

/// The first texture dimension a shader-resource view takes, 1D.
const FIRST_TEXTURE: u32 = 2;

/// The last, a cube array.
const LAST_TEXTURE: u32 = 10;

/// The most first level an image's fields hold.
const MOST_FIRST: u32 = 15;

/// The most clamp an image's fields hold, in 256ths of a level.
const MOST_CLAMP: f32 = 4_095.0;

/// The formats reading one plane of a depth format: depth or stencil.
const PLANES: [u32; 4] = [21, 22, 46, 47];

/// The formats read as unsigned integers.
const UNSIGNED: [u32; 13] = [3, 7, 12, 17, 22, 25, 30, 36, 42, 47, 50, 57, 62];

/// The formats read as signed integers.
const SIGNED: [u32; 10] = [4, 8, 14, 18, 32, 38, 43, 52, 59, 64];

/// The shader words of a slot naming no handle: the kind of none.
const NONE_WORDS: [u32; 5] = [kind_word(Kind::None, 0), 0, 0, 0, 0];

/// What a slot naming a handle carries of its view: the null of its kind
/// and its fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Image {
    /// The null of its kind, which its handle shows while its view cannot
    /// be.
    pub null: Null,
    /// Its fields, the generation left to the handle.
    pub fields: ImageFields,
}

impl Image {
    /// The shader words of a slot naming `named`'s handle: the image kind
    /// word with its number and the fields with its generation; the kind
    /// of none where none was named.
    pub fn shader_words(&self, named: Option<Named>) -> [u32; 5] {
        named.map_or(NONE_WORDS, |named| {
            let fields = ImageFields {
                generation: u32::from(named.handle.generation),
                ..self.fields
            };
            let [fourth, fifth, sixth, seventh] = fields.words();
            let kind = kind_word(Kind::Image, named.handle.number);
            [kind, fourth, fifth, sixth, seventh]
        })
    }
}

/// The class `format`'s channels are read as.
pub(super) fn class_of(format: u32) -> Class {
    if UNSIGNED.contains(&format) {
        Class::Unsigned
    } else if SIGNED.contains(&format) {
        Class::Signed
    } else {
        Class::Float
    }
}

/// Whether a view of `dimension` counts levels: none of the multisampled.
const fn has_levels(dimension: u32) -> bool {
    matches!(dimension, 2..=5 | 8..=10)
}

/// The clamp `least` on the level of detail above `first`, in 256ths of a
/// level, held to 4,095; 0 at or below it.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a clamp held between 0 and 4,095"
)]
fn relative_clamp(least: f32, first: u32) -> u32 {
    let above = (least - f32::from(u16::try_from(first).unwrap_or(u16::MAX))) * 256.0;
    if above.is_nan() || above <= 0.0 {
        0
    } else {
        above.min(MOST_CLAMP) as u32
    }
}

/// The image of a view of `dimension` read in `format` from level `first`
/// clamped at `clamp`.
fn image(dimension: u32, format: u32, first: u32, clamp: u32) -> Image {
    let class = class_of(format);
    Image {
        null: Null {
            unordered: false,
            dimension,
            class,
            raw: false,
        },
        fields: ImageFields {
            dimension,
            class: class as u32,
            unordered: false,
            plane: PLANES.contains(&format),
            clamp,
            first_level: first,
            generation: 0,
        },
    }
}

/// The image of a shader-resource view described by `words`, the PC's
/// layout, its format `format_else` gives where the words name none; none
/// for a view of no texture dimension.
fn described(words: &[u32; 10], format_else: impl FnOnce() -> u32) -> Option<Image> {
    let dimension = words[1];
    if !(FIRST_TEXTURE..=LAST_TEXTURE).contains(&dimension) {
        return None;
    }
    let format = if words[0] == 0 {
        format_else()
    } else {
        words[0]
    };
    let first = if has_levels(dimension) {
        words[4].min(MOST_FIRST)
    } else {
        0
    };
    let clamp = tokens::clamp_word(dimension)
        .and_then(|at| words.get(at))
        .map_or(0, |&word| relative_clamp(f32::from_bits(word), first));
    Some(image(dimension, format, first, clamp))
}

/// The image of an undescribed shader-resource view of the texture object
/// at `resource`: its whole texture, the dimension its description gives;
/// none for a buffer or no object.
fn undescribed(resource: usize) -> Option<Image> {
    let title = unsafe { crate::resource::objects::description_at(resource) }?;
    let slices = title.depth_or_array > 1;
    let multisampled = title.samples > 1;
    let dimension = match (title.dimension, slices, multisampled) {
        (2, false, _) => 2,
        (2, true, _) => 3,
        (3, false, false) => 4,
        (3, true, false) => 5,
        (3, false, true) => 6,
        (3, true, true) => 7,
        (4, _, false) => 8,
        _ => return None,
    };
    Some(image(dimension, title.format, 0, 0))
}

/// The image of `view` where its record takes a handle: a shader-resource
/// view of a texture, of a resource object, described or not, or of placed
/// memory, a token's among them; none for buffers, unordered views,
/// constants, samplers and views of no resource.
pub fn image_of(view: &TitleView) -> Option<Image> {
    match view {
        &TitleView::Resource {
            resource,
            description,
        } if resource != 0 => match description {
            Some(words) => described(&words, || {
                unsafe { crate::resource::objects::description_at(resource) }
                    .map_or(0, |title| title.format)
            }),
            None => undescribed(resource),
        },
        TitleView::Placed {
            unordered: false,
            resource,
            view,
        } if resource[0] != BUFFER => {
            let words: [u32; 10] = std::array::from_fn(|at| view[at]);
            described(&words, || resource[8])
        }
        _ => None,
    }
}

/// The eight words of the view slot at `slot`.
///
/// # Safety
///
/// `slot` is a view slot: 32 readable bytes.
pub(super) unsafe fn slot_words(slot: usize) -> [u32; 8] {
    unsafe { std::ptr::with_exposed_provenance::<[u32; 8]>(slot).read_unaligned() }
}

/// Writes the shader words `shader` of the view slot at `slot`, its record
/// left.
///
/// # Safety
///
/// `slot` is a view slot: 32 writable bytes.
pub(super) unsafe fn put_shader(slot: usize, shader: [u32; 5]) {
    let at = std::ptr::with_exposed_provenance_mut::<[u32; 5]>(slot + 4 * record::KIND_DWORD);
    unsafe { at.write_unaligned(shader) };
}

/// The handle a slot's `words` name: a record whose kind word is the
/// image kind, with the number it carries and the generation its fields
/// carry; none for any other slot.
fn handle_in(words: &[u32; 8]) -> Option<Handle> {
    if words[0] != VIEW_TAG {
        return None;
    }
    let (Kind::Image, number) = record::kind_of(words[record::KIND_DWORD])? else {
        return None;
    };
    let fields = ImageFields::of([words[4], words[5], words[6], words[7]]);
    Some(Handle {
        number,
        generation: u16::try_from(fields.generation).unwrap_or(0),
    })
}

/// The null of the kind an image slot's fields `words` name.
fn null_in(words: &[u32; 8]) -> Null {
    let fields = ImageFields::of([words[4], words[5], words[6], words[7]]);
    let class = match fields.class {
        1 => Class::Unsigned,
        2 => Class::Signed,
        _ => Class::Float,
    };
    Null {
        unordered: false,
        dimension: fields.dimension,
        class,
        raw: false,
    }
}

/// The texture object or token a handle's view of `view` waits for while
/// it cannot be made: the object of a resource view, the placed texture's
/// object, or the token; none for any other.
fn waited_for(view: &TitleView) -> Option<usize> {
    match view {
        TitleView::Placed {
            unordered: false,
            resource,
            view,
        } if resource[0] != BUFFER => {
            let address = placed_address(view);
            if tokens::is_token(address) {
                usize::try_from(address).ok()
            } else {
                crate::resource::placed::placed_texture(address, resource)
            }
        }
        &TitleView::Resource { resource, .. } if resource != 0 => Some(resource),
        _ => None,
    }
}

/// How a handle's view is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct How {
    /// For a draw: its texture's copy made where it has none.
    for_draw: bool,
    /// Readied by the list this thread records, which carries its copy's
    /// upload.
    readied: bool,
    /// Whether it may keep what it shows where a slot rewritten would keep
    /// what it showed; not where the copy it shows gave way, as a slot
    /// made again for that is made as never made.
    keeps: bool,
}

/// A view the game wrote, copied or filled, made as a slot the title heap
/// mirrors is made at the write.
const WRITTEN: How = How {
    for_draw: false,
    readied: false,
    keeps: true,
};

/// A view made again for draws, as a held or waiting slot is.
const AGAIN: How = How {
    for_draw: true,
    readied: false,
    keeps: true,
};

/// A view made again for draws as the copy it shows gave way: a repoint.
const REPOINT: How = How {
    for_draw: true,
    readied: false,
    keeps: false,
};

/// A view made again readied by the lists going to the card, behind the
/// lead-in carrying its copy's first upload.
const READIED: How = How {
    for_draw: true,
    readied: true,
    keeps: true,
};

/// A handle shows its kind's null.
const NOTHING: u32 = 0;

/// A handle shows a view of its own record.
const OWN: u32 = 1;

/// A handle shows the view the slot it was first named by showed before,
/// until its own may be shown.
const KEPT: u32 = 2;

/// The most frames a handle is held before it is made again whatever its
/// copy holds.
const HOLD_FRAMES: u64 = 120;

/// A handle kept on what it shows while the copy its view waits for goes
/// up to the card.
#[derive(Debug)]
struct Hold {
    /// The handle.
    handle: Handle,
    /// The copy.
    copy: Weak<PcTexture>,
    /// The frame the hold began in.
    frame: u64,
    /// Whether it shows nothing meanwhile.
    blank: bool,
}

/// What the line counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Views made and shown.
    Made = 0,
    /// Handles assigned that first showed the view their slot showed.
    Kept = 1,
    /// Makings held for a copy not on the card.
    Held = 2,
    /// Words written again, naming a handle other than their record's.
    Rewritten = 3,
    /// Handles made to show their null.
    Nulled = 4,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 5;

/// What was counted since the line last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Counts one of `what`.
fn count(what: Counted) {
    COUNTS[what as usize].fetch_add(1, Ordering::Relaxed);
}

/// `mutex` locked, its poison ignored.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The image handles of a registry: what each handle's view shows, with
/// the null of its kind, the handles waiting for a texture's copy or a
/// token's texture, by texture object or token, and those kept on what
/// they show while a copy goes up to the card.
#[derive(Debug)]
pub struct Images {
    /// The registry.
    registry: &'static Arc<Registry<Held>>,
    /// Per handle: its generation in the top 16 bits, the place of its
    /// kind's null in the next 8 and what it shows in the low 8.
    shows: Box<[AtomicU32]>,
    /// The handles waiting, by texture object or token.
    waiting: Mutex<HashMap<usize, Vec<Handle>>>,
    /// Whether any handle may wait, read with no lock.
    any_waiting: AtomicBool,
    /// The handles held.
    held: Mutex<Vec<Hold>>,
    /// Whether any handle may be held, read with no lock.
    any_held: AtomicBool,
    /// The textures the handles show, kept with no draw readying them.
    textures: textures::Textures,
}

impl Images {
    /// The handles of `registry`, each showing nothing.
    fn new(registry: &'static Arc<Registry<Held>>) -> Self {
        Self {
            registry,
            shows: (0..registry.layout().handles)
                .map(|_| AtomicU32::new(NOTHING))
                .collect(),
            waiting: Mutex::new(HashMap::new()),
            any_waiting: AtomicBool::new(false),
            held: Mutex::new(Vec::new()),
            any_held: AtomicBool::new(false),
            textures: textures::Textures::default(),
        }
    }

    /// The handles of a test's own registry, kept for the process.
    #[cfg(test)]
    pub(crate) fn of(registry: &'static Arc<Registry<Held>>) -> &'static Self {
        Box::leak(Box::new(Self::new(registry)))
    }

    /// The registry.
    pub fn registry(&self) -> &'static Registry<Held> {
        self.registry
    }

    /// Makes `reading`, a list's place in the registry's order, live before
    /// the list's first read of a handle, unless it is already.
    pub fn begin(&self, reading: &mut Reading) {
        self.registry.begin(reading);
    }

    /// The place of `handle`'s note of what it shows.
    fn place(&self, handle: Handle) -> Option<&AtomicU32> {
        self.shows.get(usize::try_from(handle.number).ok()?)
    }

    /// What `handle` shows, [`NOTHING`] where its note is another
    /// generation's.
    fn shows(&self, handle: Handle) -> u32 {
        self.place(handle).map_or(NOTHING, |place| {
            let note = place.load(Ordering::Acquire);
            if note >> 16 == u32::from(handle.generation) {
                note & 0xFF
            } else {
                NOTHING
            }
        })
    }

    /// The null of `handle`'s kind as its note has it; the plain null for a
    /// note of another generation.
    fn null_of(&self, handle: Handle) -> Null {
        let note = self
            .place(handle)
            .map_or(0, |place| place.load(Ordering::Acquire));
        if note >> 16 != u32::from(handle.generation) {
            return Null::PLAIN;
        }
        let number = note >> 8 & 0xFF;
        Null::all()
            .find(|null| null.number() == number)
            .unwrap_or(Null::PLAIN)
    }

    /// Notes that `handle` shows `what`, its kind's null `null`.
    fn note(&self, handle: Handle, what: u32, null: Null) {
        if let Some(place) = self.place(handle) {
            let note = u32::from(handle.generation) << 16 | (null.number() & 0xFF) << 8 | what;
            place.store(note, Ordering::Release);
        }
    }

    /// Shows at `handle` the view made at `at`, which keeps `held` alive,
    /// its kind's null `null`, noted as `what`; `held` let go of where the
    /// handle is not live at its generation. Whether it was shown.
    fn show(
        &self,
        handle: Handle,
        (null, what): (Null, u32),
        at: D3D12_CPU_DESCRIPTOR_HANDLE,
        held: Held,
    ) -> bool {
        match self.registry.show(handle, null, Some(at), held) {
            Ok(_) => {
                self.note(handle, what, null);
                true
            }
            Err(held) => {
                pc::let_go(held);
                false
            }
        }
    }

    /// Makes `handle` show its kind's null `null`: whether it is live at its
    /// generation.
    fn blank(&self, handle: Handle, null: Null) -> bool {
        let live = self.registry.show_null(handle, null);
        if live {
            self.note(handle, NOTHING, null);
        }
        live
    }

    /// [`Images::blank`] for a view that could not be made, counted.
    fn null(&self, handle: Handle, null: Null) {
        if self.blank(handle, null) {
            count(Counted::Nulled);
        }
    }

    /// Writes at `slot` the record of words `words` of `view`, of image
    /// `image`, its shader words naming the handle of its view, the slot
    /// named under the registry's lock: a handle assigned now first shows
    /// the view the slot showed before where the two read alike, else its
    /// kind's null, and its view is made after. The kind of none where
    /// every handle is taken.
    ///
    /// # Safety
    ///
    /// `slot` is a view slot: 32 writable bytes.
    pub unsafe fn write(&self, slot: usize, words: (u32, u32), image: &Image, view: &TitleView) {
        let key = super::handles::key(words.0, words.1);
        let named = self.registry.name_with(slot, key, |named| {
            if let Some(named) = named.filter(|named| named.fresh) {
                self.first_shown(named.handle, image.null, slot, view);
            }
            unsafe { shader_words::put(slot, words, Some(image.shader_words(named))) };
            named
        });
        if let Some(named) = named.filter(|named| named.fresh)
            && let Some(host) = crate::host::made()
        {
            self.make(host, named.handle, view, WRITTEN);
        }
    }

    /// Writes at `slot` the record of words `words` and the shader words
    /// `shader`, of a view that takes no handle, the slot naming none from
    /// then on.
    ///
    /// # Safety
    ///
    /// `slot` is twelve writable bytes, a view slot's 32 where `shader` is
    /// some.
    pub unsafe fn write_unnamed(&self, slot: usize, words: (u32, u32), shader: Option<[u32; 5]>) {
        self.registry.name_with(slot, 0, |_| unsafe {
            shader_words::put(slot, words, shader);
        });
    }

    /// What `handle`, assigned at a write of `view` at `slot`, shows first,
    /// under the lock of the slot's naming: the view of the handle the slot
    /// named before where the two read alike, as a rewritten slot keeps
    /// what it showed, else its kind's null `null`.
    fn first_shown(&self, handle: Handle, null: Null, slot: usize, view: &TitleView) {
        let kept = crate::host::made()
            .and_then(|host| pc::staging_view(host.device()))
            .and_then(|at| {
                let before = Self::named_before(slot, view)?;
                Some((at, self.registry.shown_into(before, at)?))
            });
        match kept {
            Some((at, held)) => {
                self.show(handle, (null, KEPT), at, held);
                count(Counted::Kept);
            }
            None => {
                self.blank(handle, null);
            }
        }
    }

    /// The handle the slot at `slot` names before a write of `view`, where
    /// its record's view reads alike enough for `view` to keep showing it
    /// (`super::kin`), a streamed texture's only for the same texture.
    fn named_before(slot: usize, view: &TitleView) -> Option<Handle> {
        let words = unsafe { slot_words(slot) };
        let before = handle_in(&words)?;
        let old = table::decode(words[1], words[2])?;
        (kin::keeps(&old, view) && pc::streamed_alike(&old, view)).then_some(before)
    }

    /// Makes `handle`'s view of `view` on `host` as `how` says, a repoint
    /// where it showed a view of its own, as a slot the title heap mirrors
    /// is made: shown where it may be; kept on what it shows, held, where
    /// its copy is not on the card for the lists that may read it, and,
    /// where `how` keeps, for a view of its own of the same placed texture
    /// over a copy the title fills not on the card yet; where none can be
    /// made, kept on what it shows where a rewritten slot would keep it,
    /// else its kind's null or, showing nothing, a token's newest texture,
    /// waiting for its texture or token either way.
    fn make(&self, host: &Host, handle: Handle, view: &TitleView, how: How) {
        let Some(image) = image_of(view) else {
            self.null(handle, Null::PLAIN);
            return;
        };
        let Some(at) = pc::staging_view(host.device()) else {
            return;
        };
        let shows = self.shows(handle);
        let making = if how.readied {
            pc::readied_by_list(|| pc::make_for_handle(host, at, view, how.for_draw))
        } else {
            pc::make_for_handle(host, at, view, how.for_draw)
        };
        match making {
            Making::Made(Some(held)) => {
                if let Held::Texture(copy) = &held
                    && how.keeps
                    && shows == OWN
                    && kin::kin(view, view) == kin::Kin::Same
                    && pc::holds_for(copy)
                {
                    self.hold(handle, copy, false);
                    pc::let_go(held);
                    return;
                }
                let copy = match &held {
                    Held::Texture(copy) => Some(Arc::clone(copy)),
                    _ => None,
                };
                if self.show(handle, (image.null, OWN), at, held)
                    && let Some(copy) = copy
                {
                    self.textures.shown(handle, view, &copy);
                }
                count(Counted::Made);
            }
            Making::Made(None) => self.null(handle, image.null),
            Making::Waits(copy) => {
                self.hold(handle, &copy, shows == NOTHING);
                pc::let_go(Held::Texture(copy));
            }
            Making::Unmade => self.unmade(host, (handle, shows), view, (image.null, at, how)),
        }
    }

    /// `handle`'s view of `view` could not be made on `host` as `how` says,
    /// the handle showing `shows`: it waits for its texture or token, and
    /// keeps what it shows where a rewritten slot would, at a making not
    /// for a draw or of a token's view; else a token's showing nothing
    /// shows its newest texture if it has one, made as only lists sent from
    /// now on read it, as none sent before read a handle showing nothing,
    /// or it shows `null`.
    fn unmade(
        &self,
        host: &Host,
        (handle, shows): (Handle, u32),
        view: &TitleView,
        (null, at, how): (Null, D3D12_CPU_DESCRIPTOR_HANDLE, How),
    ) {
        self.wait_for(handle, view);
        let token = pc::is_token_view(view);
        let keeps = how.keeps
            && (!how.for_draw || token)
            && match shows {
                KEPT => true,
                OWN => kin::keeps(view, view) && pc::streamed_alike(view, view),
                _ => false,
            };
        if keeps {
            return;
        }
        if shows == NOTHING && token {
            let newest = super::standin::own(|| pc::make_for_handle(host, at, view, how.for_draw));
            if let Making::Made(Some(held)) = newest {
                self.show(handle, (null, OWN), at, held);
                count(Counted::Made);
                return;
            }
        }
        self.null(handle, null);
    }

    /// Keeps `handle` on what it shows until `copy` is on the card, gone or
    /// 120 frames have passed, or, `blank`, showing nothing, until the
    /// submission whose lead-in carries the copy's first upload goes to the
    /// card; one held for that copy already keeps its frame.
    fn hold(&self, handle: Handle, copy: &Arc<PcTexture>, blank: bool) {
        let entry = Hold {
            handle,
            copy: Arc::downgrade(copy),
            frame: crate::queue::presents(),
            blank,
        };
        let mut held = lock(&self.held);
        match held
            .iter_mut()
            .find(|known| known.handle.number == handle.number)
        {
            Some(known)
                if known.handle == handle
                    && std::ptr::eq(known.copy.as_ptr(), Arc::as_ptr(copy)) => {}
            Some(known) => *known = entry,
            None => held.push(entry),
        }
        self.any_held.store(true, Ordering::Release);
        count(Counted::Held);
    }

    /// Notes that `handle`, whose view of `view` could not be made, waits
    /// for the texture or token it names: a texture with no copy yet, once,
    /// its copy wanted where nothing is readied for handles and the texture
    /// events do not make it; one whose copy was made meanwhile is told made
    /// late again, so the next release makes the handle.
    fn wait_for(&self, handle: Handle, view: &TitleView) {
        let Some(texture) = waited_for(view) else {
            return;
        };
        let token = u64::try_from(texture).is_ok_and(tokens::is_token);
        let copied = || unsafe { copies::copy_of(texture, Ask::Peek) }.is_some();
        if !token && copied() {
            return;
        }
        {
            let mut waiting = lock(&self.waiting);
            let handles = waiting.entry(texture).or_default();
            handles.retain(|known| known.number != handle.number);
            handles.push(handle);
            self.any_waiting.store(true, Ordering::Release);
        }
        if token {
            return;
        }
        if crate::draw::images::unreadied() && !crate::resource::events::takes(view) {
            self.textures.want(texture);
        }
        if copied() {
            super::waits::made(texture);
        }
    }

    /// Makes `handle`'s view again from its record on `host` as `how` says;
    /// its kind's null where its record names nothing any more; nothing for
    /// a handle not live at its generation.
    fn remake(&self, host: &Host, handle: Handle, how: How) {
        let Some(key) = self.registry.key_of(handle) else {
            return;
        };
        let (i, g) = (
            u32::try_from(key & 0xFFFF_FFFF).unwrap_or(0),
            u32::try_from(key >> 32).unwrap_or(0),
        );
        match table::decode(i, g) {
            Some(view) => self.make(host, handle, &view, how),
            None => self.null(handle, self.null_of(handle)),
        }
    }

    /// Names the view slot at `slot` with the handle of the record it holds
    /// where its kind word is the image kind, as a copy, a fill or a round
    /// found it, its words written again where they name another handle,
    /// or the kind of none where every handle is taken; a slot of any
    /// other kind names nothing. A handle assigned now shows its kind's
    /// null, then its view is made as at a write. A slot whose record a
    /// device method wrote between its read and its naming is named again
    /// from its words then, a few times at most, a round after naming any
    /// left.
    fn name_found(&self, slot: usize) {
        for _ in 0..FOUND_TRIES {
            if self.name_once(slot) {
                return;
            }
        }
    }

    /// [`Images::name_found`] once: whether the slot held the record read
    /// until its naming, which stands; else nothing written and the naming
    /// to be done again. A slot naming a buffer handle is left to the
    /// buffer handles where slots name them (`super::buffer_handles`).
    fn name_once(&self, slot: usize) -> bool {
        let words = unsafe { slot_words(slot) };
        if super::buffer_handles::claims(&words) {
            return true;
        }
        let found = handle_in(&words);
        let key = found.map_or(0, |_| super::handles::key(words[1], words[2]));
        let null = null_in(&words);
        let (named, same) = self.registry.name_with(slot, key, |named| {
            let now = unsafe { slot_words(slot) };
            if now[..record::KIND_DWORD] != words[..record::KIND_DWORD]
                || handle_in(&now).is_some() != found.is_some()
            {
                return (named, false);
            }
            if found.is_none() {
                return (named, true);
            }
            if let Some(named) = named.filter(|named| named.fresh) {
                self.blank(named.handle, null);
            }
            if handle_in(&now) != named.map(|named| named.handle) {
                let fields = ImageFields::of([now[4], now[5], now[6], now[7]]);
                let shader = Image { null, fields }.shader_words(named);
                unsafe { put_shader(slot, shader) };
                count(Counted::Rewritten);
            }
            (named, true)
        });
        if !same {
            return false;
        }
        if let Some(named) = named.filter(|named| named.fresh)
            && let Some(host) = crate::host::made()
            && let Some(view) = table::decode(words[1], words[2])
        {
            self.make(host, named.handle, &view, WRITTEN);
        }
        true
    }

    /// Names the `count` view slots from `first` a descriptor copy changed.
    pub fn copied(&self, first: usize, count: usize) {
        for index in 0..count {
            self.name_found(first + index * 32);
        }
    }

    /// Names the slots of `title` a round found with a new record, each
    /// with its key, 0 for none, over the threads kept for rounds.
    pub fn round_changed(&self, title: &DescriptorHeap, changed: &[(u32, u64)]) {
        let batches: Vec<&[(u32, u64)]> = changed.chunks(ROUND_BATCH).collect();
        super::helpers::each(batches.len(), &|batch| {
            for &(slot, _) in batches.get(batch).copied().unwrap_or_default() {
                if let Some(at) = title.handle(slot) {
                    self.name_found(at);
                }
            }
        });
    }

    /// The slot at `slot`, which the game's pool takes back, names nothing
    /// and gets the kind of none where it named a handle.
    ///
    /// # Safety
    ///
    /// `slot` is a view slot: 32 writable bytes.
    unsafe fn let_go_of(&self, slot: usize) {
        self.registry.name_with(slot, 0, |_| {
            let words = unsafe { slot_words(slot) };
            if record::kind_of(words[record::KIND_DWORD]).is_some_and(|(kind, _)| kind.indexed()) {
                unsafe { put_shader(slot, NONE_WORDS) };
            }
        });
    }

    /// Makes `host` show again the views of the held handles whose copies
    /// are on the card, gone or held 120 frames, each hold taken once.
    fn swap_held(&self, host: &Host) {
        if !self.any_held.load(Ordering::Acquire) {
            return;
        }
        let frame = crate::queue::presents();
        let over: Vec<Handle> = {
            let mut held = lock(&self.held);
            let mut over = Vec::new();
            held.retain(|entry| {
                let there = entry.copy.upgrade().map(|copy| copies::on_card(&copy));
                let late = frame >= entry.frame + HOLD_FRAMES;
                let done = there != Some(false) || late;
                if done {
                    over.push(entry.handle);
                }
                !done
            });
            self.any_held.store(!held.is_empty(), Ordering::Release);
            over
        };
        for handle in over {
            self.remake(host, handle, AGAIN);
        }
    }

    /// Makes on `host` the views of the handles held showing nothing whose
    /// copies are among `sent`, those whose first upload the lead-ins of the
    /// submission going to the card carry, readied by its lists.
    fn sent_held(&self, sent: &[Arc<PcTexture>], host: &Host) {
        if sent.is_empty() || !self.any_held.load(Ordering::Acquire) {
            return;
        }
        let ready: Vec<Handle> = {
            let mut held = lock(&self.held);
            let mut ready = Vec::new();
            held.retain(|entry| {
                let carried = entry.blank
                    && entry
                        .copy
                        .upgrade()
                        .is_some_and(|copy| sent.iter().any(|going| Arc::ptr_eq(going, &copy)));
                if carried {
                    ready.push(entry.handle);
                }
                !carried
            });
            self.any_held.store(!held.is_empty(), Ordering::Release);
            ready
        };
        for handle in ready {
            self.remake(host, handle, READIED);
        }
    }

    /// Makes on `host` the views of the handles waiting for the textures
    /// and tokens `late`, whose copies or textures came since.
    fn made_late_in(&self, host: &Host, late: &[usize]) {
        if !self.any_waiting.load(Ordering::Acquire) {
            return;
        }
        let due: Vec<Handle> = {
            let mut waiting = lock(&self.waiting);
            let due = late
                .iter()
                .filter_map(|texture| waiting.remove(texture))
                .flatten()
                .collect();
            self.any_waiting
                .store(!waiting.is_empty(), Ordering::Release);
            due
        };
        for handle in due {
            self.remake(host, handle, AGAIN);
        }
    }

    /// The handles waiting for a texture or token now.
    fn waiting_now(&self) -> usize {
        lock(&self.waiting).values().map(Vec::len).sum()
    }
}

/// The changed slots a round's helper names at a time.
const ROUND_BATCH: usize = 256;

/// The namings of a found slot whose record moved meanwhile, at most.
const FOUND_TRIES: u32 = 3;

/// Names, where slots name image handles, the slots of the table at
/// `table` the game filled as the layout at `layout` lays it out, in a view
/// heap the rounds do not read it in: one in Ravana's own memory, or any
/// while rounds cut the tables the fills told.
pub fn filled(table: u64, layout: u64) {
    let Some(images) = active() else {
        return;
    };
    let (Ok(at), Some(count)) = (usize::try_from(table), super::fills::slots(layout)) else {
        return;
    };
    let read = super::round::fills_read();
    let ours = super::heap::holding(at, |heap, _| {
        heap.kind() == super::VIEWS && !(read && heap.placed())
    });
    if ours != Some(true) {
        return;
    }
    images.copied(at, usize::try_from(count).unwrap_or(0));
}

/// The slot at `slot`, given back to the game's pool, names nothing and
/// gets the kind of none, its heap's image marked, where slots name image
/// handles.
///
/// # Safety
///
/// `slot` is a view slot: 32 writable bytes.
pub unsafe fn freed(slot: usize) {
    let Some(images) = active() else {
        return;
    };
    let before = heap_image::on().then(|| unsafe { heap_image::slot_bytes(slot) });
    unsafe { images.let_go_of(slot) };
    if let Some(before) = before {
        unsafe { heap_image::device_wrote(slot, before) };
    }
}

/// The slots from `start` to `end`, a view heap's that goes, name nothing.
pub fn heap_gone(start: usize, end: usize) {
    if let Some(images) = active() {
        images.registry.unname_within(start, end);
    }
}

/// Makes again on `host`, for draws, the views of the handles whose views
/// keep alive what `picked` picks: a repoint, as their copies gave way.
pub fn remake_showing(host: &Host, picked: impl Fn(&Held) -> bool) {
    let Some(images) = active() else {
        return;
    };
    for handle in images.registry.shown_where(picked) {
        images.remake(host, handle, REPOINT);
    }
}

/// Makes the handles whose views keep alive what `picked` picks show
/// their kinds' nulls: what they show goes.
pub fn null_showing(picked: impl Fn(&Held) -> bool) {
    let Some(images) = active() else {
        return;
    };
    for handle in images.registry.shown_where(picked) {
        images.null(handle, images.null_of(handle));
    }
}

/// Makes again on `host`, for draws, the view of the handle the slot at
/// `slot` names, as its slot is made again.
pub fn remake_named(host: &Host, slot: usize) {
    let Some(images) = active() else {
        return;
    };
    if let Some(handle) = images.registry.named_by(slot) {
        images.remake(host, handle, REPOINT);
    }
}

/// Makes again on `host`, before a submission's lists run or as uploads
/// ahead land, the views of the held handles whose copies are on the card
/// now, gone or held too long.
pub fn swap(host: &Host) {
    if let Some(images) = active() {
        images.swap_held(host);
    }
}

/// Makes on `host` the views of the handles held showing nothing whose
/// copies' first uploads the lead-ins of the submission going to the card
/// carry, readied by its lists.
pub fn sent(copies: &[Arc<PcTexture>], host: &Host) {
    if let Some(images) = active() {
        images.sent_held(copies, host);
    }
}

/// Makes on `host` the views of the handles waiting for the textures and
/// tokens `late`, whose copies or textures came since the last release.
pub fn made_late(host: &Host, late: &[usize]) {
    if let Some(images) = active() {
        images.made_late_in(host, late);
    }
}

/// Forgets the handles waiting for the texture object `texture`, and what
/// was kept of it for them, as it goes.
pub fn forget(texture: usize) {
    if let Some(images) = active() {
        lock(&images.waiting).remove(&texture);
        images.textures.forget(texture);
    }
}

/// Keeps on `host` the textures the active handles show, for a submission
/// whose first list reading handles is `list`, where nothing is readied for
/// them (`crate::draw::images::unreadied`): their copies made and uploads
/// asked by their own events (`textures`).
pub fn keep(host: &Host, list: &mut HostList) {
    if !crate::draw::images::unreadied() {
        return;
    }
    if let Some(images) = active() {
        images.textures.keep(images, host, list);
    }
}

/// Tells, in a second when anything was counted, the views made, the
/// handles that first showed the view their slot showed, the makings held
/// for a copy, the handles waiting for a texture now, the words written
/// again and the handles made null, in the second.
fn speak(_frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let Some(images) = IMAGES.get() else {
        return;
    };
    if counts.iter().all(|&count| count == 0) {
        return;
    }
    let waiting = images.waiting_now();
    tracing::info!(
        target: "d3d12",
        made = counts[Counted::Made as usize],
        kept = counts[Counted::Kept as usize],
        held = counts[Counted::Held as usize],
        waiting,
        rewritten = counts[Counted::Rewritten as usize],
        nulled = counts[Counted::Nulled as usize],
        "image handles named at the game's view writes: views made, those first showing what their slot showed, those held for a copy not on the card, those waiting for a texture now, words written again and handles made null, in the second (RAVANA_IMAGE_HANDLES)"
    );
}

mod textures;

#[cfg(test)]
pub(crate) use textures::take_counts as textures_counted;

/// Looks on `host` at `now` at the handles of the active registry showing
/// placed textures for memory away, as a submission does once a frame,
/// for the tests.
#[cfg(test)]
pub(crate) fn look_away_at(host: &Host, now: std::time::Instant) {
    if let Some(images) = active() {
        images.textures.look_away(images, host, now);
    }
}

#[cfg(test)]
mod tests;
