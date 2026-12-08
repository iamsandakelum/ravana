//! Stand-ins for textures not filled yet, spec 05 3.20. Two kinds of slot
//! show a texel of mid grey at half cover for a copy no lead-in has
//! recorded a first upload for: one the texture pass makes for a texture
//! whose upload it asks, and the slot of a table made afresh a draw reads,
//! made in place for programs that pick it by index, when its copy was
//! made within the last second. Each is kept unbuilt, so its next asking
//! makes it again, and waits until its copy is filled, or the submission
//! of the list asking the upload has run, or the upload ahead of the lists
//! has landed, having filled the copy; then it is made again from its
//! record before the next submission's lists run. A copy whose memory is
//! not all there is made again from the coarser levels that are, so its
//! upload comes; with `RAVANA_PARTIAL_UPLOADS` set the slot is made again
//! once its wait is over whatever the copy holds, as before. Every other slot shows its
//! copy at once: a draw's own, read at a dword of a table or a scratch
//! slot of a table made afresh, as its list asks for the upload in its
//! own submission, a bake's, and those the title's writes and the rounds
//! make. Integer and multisampled views show the copy as before, as grey
//! means nothing to them. The runtime turns stand-ins on as it starts
//! unless `RAVANA_SHOW_AFTER=0`; until then, as in tests, views show their
//! copies at once. A line a second tells the views made as stand-ins and
//! the slots made again.

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE1D, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_DIMENSION_TEXTURE3D, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use super::pc::{self, SHADER_READ};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Kind};
use crate::resource::copies::{self, PcTexture, transition};

/// Whether new textures show after their uploads: `RAVANA_SHOW_AFTER`, on
/// unless 0.
static SHOW_AFTER: Flag = Flag::new("RAVANA_SHOW_AFTER", Rule::OnUnlessZero);

/// Whether stand-ins are shown, as the runtime set them.
static ON: AtomicBool = AtomicBool::new(false);

/// The stand-ins' format: 8-bit RGBA.
const FORMAT: u32 = 28;

/// A stand-in texel: mid grey at half cover, so a card the title blends
/// by its texture's cover shows as a faint grey, not a solid one.
const GREY: [u8; 4] = [128, 128, 128, 128];

/// The slices of the 2D stand-in, enough for a cube.
const SLICES: u16 = 6;

/// A shader view's dimensions, in the PC's numbering.
const TEXTURE_1D: u32 = 2;
/// A 1D array view.
const TEXTURE_1D_ARRAY: u32 = 3;
/// A 2D view.
const TEXTURE_2D: u32 = 4;
/// A 2D array view.
const TEXTURE_2D_ARRAY: u32 = 5;
/// A 3D view.
const TEXTURE_3D: u32 = 8;
/// A cube view.
const TEXTURE_CUBE: u32 = 9;
/// A cube array view.
const TEXTURE_CUBE_ARRAY: u32 = 10;

/// The formats whose views read integers, which a grey stand-in cannot
/// stand for: unsigned and signed formats and the stencil planes.
const INTEGER: [u32; 23] = [
    3, 4, 7, 8, 12, 14, 17, 18, 21, 25, 30, 32, 36, 38, 42, 43, 47, 50, 52, 57, 59, 62, 64,
];

/// The stand-in textures: 1D, 2D of six slices, and 3D, each one texel of
/// [`GREY`] a slice, in the shader-read states.
struct Textures {
    /// The 1D one.
    one: ID3D12Resource,
    /// The 2D one, of [`SLICES`] slices.
    two: ID3D12Resource,
    /// The 3D one.
    three: ID3D12Resource,
}

/// The stand-in textures, made on the process's host the first time one is
/// asked for; none where the card refused them.
static TEXTURES: OnceLock<Option<Textures>> = OnceLock::new();

/// What a stand-in waits for besides its copy's fill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    /// The submission of the list with this number, which asks the
    /// upload, has run.
    List(u64),
    /// The copy's upload ahead of the lists has landed.
    Ahead,
}

/// A slot showing a stand-in.
#[derive(Debug)]
struct Waiting {
    /// Its title handle.
    handle: usize,
    /// The copy it stands in for.
    copy: Weak<PcTexture>,
    /// What it waits for besides the copy's fill.
    until: Until,
    /// Whether that has come.
    due: bool,
}

/// The slots that show a stand-in.
static WAITING: Mutex<Vec<Waiting>> = Mutex::new(Vec::new());

/// Stand-ins shown, and slots made again once their waits were over.
static COUNTS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// What [`COUNTS`] held when the line last told them.
static TOLD: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

thread_local! {
    /// The copy the view this thread made last stood in for, if it showed
    /// a stand-in.
    static NOTED: RefCell<Option<Weak<PcTexture>>> = const { RefCell::new(None) };

    /// What the stand-ins of the views this thread makes now wait for,
    /// and whether only copies made within the last second take one; none
    /// while views show their copies at once.
    static AFTER: Cell<Option<(Until, bool)>> = const { Cell::new(None) };
}

/// Makes a texture of `shape` in the card's memory, in copy-dest.
fn texture(device: &ID3D12Device, shape: &D3D12_RESOURCE_DESC) -> Option<ID3D12Resource> {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            std::ptr::from_ref(shape),
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &raw mut made,
        )
    }
    .ok()?;
    made
}

/// The shape of a stand-in texture of `dimension`, `width` texels wide and
/// `slices` deep or slices.
fn shape(dimension: i32, slices: u16) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION(dimension),
        Alignment: 0,
        Width: 1,
        Height: 1,
        DepthOrArraySize: slices,
        MipLevels: 1,
        Format: DXGI_FORMAT(FORMAT.cast_signed()),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_NONE,
    }
}

/// Fills every subresource of `textures` with [`GREY`] on `host` and moves
/// them to the shader-read states, waited for.
fn fill(host: &Host, textures: &[&ID3D12Resource]) -> Option<()> {
    let device = host.device();
    let mut places: Vec<(ID3D12Resource, u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> = Vec::new();
    let mut total = 0_u64;
    for &texture in textures {
        let shape = unsafe { texture.GetDesc() };
        let count = if shape.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
            1
        } else {
            u32::from(shape.DepthOrArraySize)
        };
        for index in 0..count {
            let mut place = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut bytes = 0_u64;
            unsafe {
                device.GetCopyableFootprints(
                    &raw const shape,
                    index,
                    1,
                    total,
                    Some(&raw mut place),
                    None,
                    None,
                    Some(&raw mut bytes),
                );
            }
            total = (place.Offset + bytes).next_multiple_of(512);
            places.push((texture.clone(), index, place));
        }
    }
    let staging = factory::make(host, Kind::Upload, total)?;
    if staging.cpu == 0 {
        return None;
    }
    for (_, _, place) in &places {
        let at = staging.cpu + usize::try_from(place.Offset).ok()?;
        let texel = std::ptr::with_exposed_provenance_mut::<[u8; 4]>(at);
        unsafe { texel.write_unaligned(GREY) };
    }
    let mut list = HostList::fresh(host).ok()?;
    for (texture, index, place) in &places {
        let target = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(texture.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: *index,
            },
        };
        let source = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(staging.resource.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: *place,
            },
        };
        unsafe {
            list.list()
                .CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None);
        }
        drop(ManuallyDrop::into_inner(target.pResource));
        drop(ManuallyDrop::into_inner(source.pResource));
    }
    for &texture in textures {
        transition(
            list.list(),
            texture,
            D3D12_RESOURCE_STATE_COPY_DEST.0.cast_unsigned(),
            SHADER_READ,
        );
    }
    list.close().ok()?;
    let ran = host.run_now(&[list.command_list()]).ok();
    list.recycle();
    drop(staging);
    ran
}

/// The stand-in textures, made and filled the first time; none without a
/// host or where the card refused them, said once.
fn textures() -> Option<&'static Textures> {
    TEXTURES
        .get_or_init(|| {
            let host = crate::host::host()?;
            let device = host.device();
            let made = Textures {
                one: texture(device, &shape(D3D12_RESOURCE_DIMENSION_TEXTURE1D.0, 1))?,
                two: texture(device, &shape(D3D12_RESOURCE_DIMENSION_TEXTURE2D.0, SLICES))?,
                three: texture(device, &shape(D3D12_RESOURCE_DIMENSION_TEXTURE3D.0, 1))?,
            };
            if fill(host, &[&made.one, &made.two, &made.three]).is_none() {
                tracing::warn!(target: "d3d12", "the stand-ins for textures not filled yet could not be made: slots show their copies at once");
                return None;
            }
            Some(made)
        })
        .as_ref()
}

/// Writes at `at` on `device` a shader view of a stand-in in place of the
/// title's view `words` (ten words in the PC's layout, its format and
/// dimension first), of the same dimension over the stand-in's one level,
/// 2D arrays at most six slices and cube arrays one cube; false, writing
/// nothing, for a view of integers, a multisampled or buffer view, or
/// without stand-ins.
pub fn show(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE, words: &[u32; 10]) -> bool {
    if INTEGER.contains(&words[0]) {
        return false;
    }
    let Some(textures) = textures() else {
        return false;
    };
    let mut view = [0_u32; 10];
    view[0] = FORMAT;
    view[1] = words[1];
    view[2] = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
    view[5] = 1;
    let texture = match words[1] {
        TEXTURE_1D => &textures.one,
        TEXTURE_3D => &textures.three,
        TEXTURE_2D | TEXTURE_CUBE => &textures.two,
        TEXTURE_1D_ARRAY => {
            view[7] = 1;
            &textures.one
        }
        TEXTURE_2D_ARRAY => {
            view[7] = words[7].clamp(1, u32::from(SLICES));
            &textures.two
        }
        TEXTURE_CUBE_ARRAY => {
            view[7] = 1;
            &textures.two
        }
        _ => return false,
    };
    let described: D3D12_SHADER_RESOURCE_VIEW_DESC = unsafe { std::mem::transmute(view) };
    unsafe { device.CreateShaderResourceView(texture, Some(&raw const described), at) };
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    true
}

/// Turns stand-ins on or off for every view made after.
pub fn set_on(on: bool) {
    ON.store(on, Ordering::Release);
}

/// Whether views of copies not filled yet show stand-ins.
pub fn on() -> bool {
    ON.load(Ordering::Acquire)
}

/// Turns stand-ins on as `RAVANA_SHOW_AFTER` says, as the runtime starts,
/// and with them their line a second.
pub fn set_by_switch() {
    let on = SHOW_AFTER.on();
    set_on(on);
    if on {
        crate::output::meter::add_speaker(speak);
    }
}

/// What [`HOLD_COUNTS`] held when the line last told them.
static HOLDS_TOLD: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The slots held when the line last counted them, which no second without
/// a hold begun or ended changes.
static HELD_TOLD: AtomicU64 = AtomicU64::new(0);

/// Tells the holds of the last second when there were any: slots held,
/// those made again once their copies were filled, those made again as
/// their time ran out or their copies went, and the slots held now; the
/// slots held handed to Ravana's panels every second while one shows.
fn speak_holds() {
    let [begun, filled, out] = hold_counts();
    let begun = begun.saturating_sub(HOLDS_TOLD[0].swap(begun, Ordering::Relaxed));
    let filled = filled.saturating_sub(HOLDS_TOLD[1].swap(filled, Ordering::Relaxed));
    let out = out.saturating_sub(HOLDS_TOLD[2].swap(out, Ordering::Relaxed));
    let slots = |held: u64| f64::from(u32::try_from(held).unwrap_or(u32::MAX));
    if begun + filled + out == 0 {
        crate::output::overlay::holds_second(slots(HELD_TOLD.load(Ordering::Relaxed)));
        return;
    }
    let held = HELD.lock().unwrap_or_else(PoisonError::into_inner).len();
    let counted = u64::try_from(held).unwrap_or(u64::MAX);
    HELD_TOLD.store(counted, Ordering::Relaxed);
    crate::output::overlay::holds_second(slots(counted));
    tracing::info!(target: "d3d12", begun, filled, given_up = out, held, "slots kept on what they showed while their new copies wait to be filled, in the last second");
}

/// Tells, a frame over the second's `frames`, the views made as stand-ins
/// and the slots made again once their waits were over, and the line of
/// holds; nothing in a second without any.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's views are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    speak_holds();
    let (shown, remade) = counts();
    let shown = shown.saturating_sub(TOLD[0].swap(shown, Ordering::Relaxed));
    let remade = remade.saturating_sub(TOLD[1].swap(remade, Ordering::Relaxed));
    if shown + remade == 0 {
        return;
    }
    let frames = frames.max(1) as f64;
    tracing::info!(
        target: "d3d12",
        shown = format_args!("{:.1}", shown as f64 / frames),
        made_again = format_args!("{:.1}", remade as f64 / frames),
        "texture views standing in for uploads to come, a frame"
    );
}

/// Whether a shader view of `copy` shows a stand-in: stand-ins are on,
/// this thread makes views shown after their uploads, of any copy or only
/// of those made within the last second, and no lead-in has recorded its
/// first upload yet.
pub fn stands_in(copy: &PcTexture) -> bool {
    ON.load(Ordering::Acquire)
        && AFTER.get().is_some_and(|(_, fresh)| !fresh || copy.fresh())
        && !copies::shown_yet(copy)
}

/// Runs `work` with the views it makes showing stand-ins for copies not
/// filled yet, only for those made within the last second when `fresh`,
/// each until its copy is filled or `until` has come.
pub fn after<T>(until: Until, fresh: bool, work: impl FnOnce() -> T) -> T {
    let before = AFTER.replace(Some((until, fresh)));
    let done = work();
    AFTER.set(before);
    done
}

/// Notes that the view this thread made stood in for `copy`.
pub fn note(copy: &Arc<PcTexture>) {
    NOTED.with(|noted| *noted.borrow_mut() = Some(Arc::downgrade(copy)));
}

/// Takes the copy the view this thread made last stood in for, if any.
pub fn take_noted() -> Option<Weak<PcTexture>> {
    NOTED.with(|noted| noted.borrow_mut().take())
}

/// Notes that the slot at title handle `handle` shows a stand-in for
/// `copy`, once, waiting for what this thread's views wait for: it is made
/// again once the copy is filled or that has come.
pub fn wait(handle: usize, copy: Weak<PcTexture>) {
    let Some((until, _)) = AFTER.get() else {
        return;
    };
    let entry = Waiting {
        handle,
        copy,
        until,
        due: false,
    };
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = waiting.iter_mut().find(|known| known.handle == handle) {
        *known = entry;
    } else {
        waiting.push(entry);
    }
}

/// The upload of `copy` went ahead of the lists: its stand-ins waiting for
/// a list's submission wait for that upload to land instead.
pub fn ahead(copy: &PcTexture) {
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    for entry in waiting
        .iter_mut()
        .filter(|entry| std::ptr::eq(entry.copy.as_ptr(), copy))
    {
        entry.until = Until::Ahead;
    }
}

/// The submission of the list numbered `list` has run: the stand-ins
/// waiting for it are made again at the next swap, those whose copies no
/// upload filled kept waiting for one, as an unfilled copy holds black or
/// another texture's bytes; with `RAVANA_PARTIAL_UPLOADS` set, whatever
/// their copies hold, as before.
pub fn landed(list: u64) {
    let any = copies::partial_uploads();
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    for entry in waiting
        .iter_mut()
        .filter(|entry| entry.until == Until::List(list))
    {
        entry.due |= any
            || entry
                .copy
                .upgrade()
                .is_none_or(|copy| copies::shown_yet(&copy));
    }
}

/// The upload of `copy` ahead of the lists has landed and filled it, or
/// its stand-ins may show it as it is: the stand-ins waiting for it are
/// made again at the next swap.
pub fn landed_ahead(copy: &PcTexture) {
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    for entry in waiting
        .iter_mut()
        .filter(|entry| entry.until == Until::Ahead && std::ptr::eq(entry.copy.as_ptr(), copy))
    {
        entry.due = true;
    }
}

/// Whether a slot rewritten with a view of the same texture, or one of its
/// description placed elsewhere or in another size, whose copy no upload
/// has filled yet keeps showing what it showed until that copy is filled,
/// as the reference holds such slots: `RAVANA_TEXTURE_HOLDS`, on unless 0.
static HOLDS: Flag = Flag::new("RAVANA_TEXTURE_HOLDS", Rule::OnUnlessZero);

/// The most frames a slot is held before it is made again whatever its
/// copy holds.
const HOLD_FRAMES: u64 = 120;

/// A slot keeping what it showed until a copy is filled.
#[derive(Debug)]
struct Hold {
    /// Its title handle.
    handle: usize,
    /// The copy its record shows now.
    copy: Weak<PcTexture>,
    /// The frame the hold began in.
    frame: u64,
}

/// The slots held.
static HELD: Mutex<Vec<Hold>> = Mutex::new(Vec::new());

/// Holds begun, and those made again once their copies were filled or
/// their time ran out, so far.
static HOLD_COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Whether slots are held while their new copies wait to be filled.
pub fn holds() -> bool {
    HOLDS.on()
}

/// Notes that the slot at title handle `handle` keeps what it showed while
/// `copy`, the copy its record shows now, waits to be filled: it is made
/// again once that copy is filled, gone, or 120 frames have passed, once.
pub fn hold(handle: usize, copy: &Arc<PcTexture>) {
    let entry = Hold {
        handle,
        copy: Arc::downgrade(copy),
        frame: crate::queue::presents(),
    };
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = held.iter_mut().find(|known| known.handle == handle) {
        if !std::ptr::eq(known.copy.as_ptr(), Arc::as_ptr(copy)) {
            *known = entry;
        }
        return;
    }
    held.push(entry);
    HOLD_COUNTS[0].fetch_add(1, Ordering::Relaxed);
}

/// Holds begun, slots made again once their copies were filled, and those
/// made again as their time ran out or their copies went, so far.
pub fn hold_counts() -> [u64; 3] {
    HOLD_COUNTS
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed))
}

/// The title handles of the held slots whose copies are filled now, gone,
/// or held 120 frames, taken off the holds.
fn holds_over() -> Vec<usize> {
    let frame = crate::queue::presents();
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut over = Vec::new();
    held.retain(|entry| {
        let filled = entry.copy.upgrade().map(|copy| copies::shown_yet(&copy));
        let late = frame >= entry.frame + HOLD_FRAMES;
        match filled {
            Some(false) if !late => true,
            Some(true) => {
                HOLD_COUNTS[1].fetch_add(1, Ordering::Relaxed);
                over.push(entry.handle);
                false
            }
            _ => {
                HOLD_COUNTS[2].fetch_add(1, Ordering::Relaxed);
                over.push(entry.handle);
                false
            }
        }
    });
    over
}

/// Makes again for a draw on `host`, before a submission's lists run, the
/// slots showing a stand-in whose copies are filled now or whose wait has
/// come, and the slots held whose copies are filled now, gone or held too
/// long, from their records, each in the first registered heap holding it
/// while it has its card side; a stand-in's slot whose copy went is
/// forgotten.
pub fn swap(host: &Host) {
    let over = holds_over();
    remake(host, &over);
    let ready: Vec<usize> = {
        let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
        if waiting.is_empty() {
            return;
        }
        let mut ready = Vec::new();
        waiting.retain(|entry| match entry.copy.upgrade() {
            Some(copy) if !entry.due && !copies::shown_yet(&copy) => true,
            Some(_) => {
                ready.push(entry.handle);
                false
            }
            None => false,
        });
        ready
    };
    remake(host, &ready);
}

/// Makes the slots at the title handles `handles` again for a draw on
/// `host`, each in the first registered heap holding it while it has its
/// card side, counted as made again.
fn remake(host: &Host, handles: &[usize]) {
    for &handle in handles {
        super::heap::holding(handle, |heap, slot| {
            if let Some(card) = heap.made_card_side() {
                pc::rebuild_slot(host, &card, heap, slot, true);
                COUNTS[1].fetch_add(1, Ordering::Relaxed);
            }
        });
    }
}

/// Stand-ins shown and slots made again once their waits were over, so far.
pub fn counts() -> (u64, u64) {
    (
        COUNTS[0].load(Ordering::Relaxed),
        COUNTS[1].load(Ordering::Relaxed),
    )
}
