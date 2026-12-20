//! Writing views, samplers and targets at descriptor handles. A view or
//! sampler becomes a record naming it, a view's slot whole with its shader
//! words after the record (`super::shader_words`), a texture's shader view
//! naming its view's image handle with `RAVANA_IMAGE_HANDLES=1`
//! (`super::image_handles`) and a buffer's that a card cannot read by
//! address its buffer handle with `RAVANA_BUFFER_HANDLES=1`
//! (`super::buffer_handles`), and the card side of a
//! shader-visible heap holding the handle follows; a placed shader view of
//! a buffer has its staged view made there at once with
//! `RAVANA_VIEWS_AHEAD` (`super::staged::ahead`), but one whose record
//! reads by address while programs read buffers through their records,
//! which no list makes a view of. Each record written is
//! told to the records' census while it is taken (`super::census`). A view
//! slot whose bytes the write changed is marked in its heap's image
//! (`super::heap_image`), its bytes read before the write to tell. A
//! render-target or depth view becomes a target record of 40 bytes: tag,
//! whether the title described it, the resource and the six description
//! words; targets have no card side of their own. Handle 0 writes nothing.

use std::ffi::c_void;

use super::heap;
use super::heap_image;
use super::record::{self, DEPTH_TAG, TARGET_TAG, VIEW_TAG};
use super::shader_words;
use super::table;
use super::view::{TitleView, placed_address};
use crate::resource::tokens;

/// A target record as it lies at its handle.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TargetRecord {
    /// The render-target or depth tag.
    pub tag: u32,
    /// 1 when the title described the view.
    pub described: u32,
    /// The resource object.
    pub resource: u64,
    /// The view's description in the PC's layout; zeros when not given.
    pub words: [u32; 6],
}

/// The bytes of the view slot at `handle` before a write, where the heaps
/// have images and `view` is no sampler, whose slot is 16 bytes.
///
/// # Safety
///
/// `handle` is a descriptor slot of `view`'s kind.
unsafe fn before(handle: usize, view: &TitleView) -> Option<[u8; 32]> {
    if !heap_image::on() || matches!(view, TitleView::PcSampler(_) | TitleView::ConsoleSampler(_)) {
        return None;
    }
    Some(unsafe { heap_image::slot_bytes(handle) })
}

/// Writes at `handle` the record naming `view`, a view's with the slot's
/// shader words: where slots name image handles, a texture's shader view
/// naming its view's handle (`super::image_handles`); where slots name
/// buffer handles, a shader view of a buffer a card cannot read by address
/// naming its view's handle (`super::buffer_handles`); any other view
/// naming none, a sampler's slot left to its record. The record's words.
///
/// # Safety
///
/// `handle` is a descriptor slot.
unsafe fn record_slot(handle: usize, view: TitleView) -> (u32, u32) {
    let images = super::image_handles::active();
    if let Some(images) = images
        && let Some(image) = super::image_handles::image_of(&view)
    {
        let words = table::encode(view.clone());
        unsafe { images.write(handle, words, &image, &view) };
        return words;
    }
    let sampler = matches!(view, TitleView::PcSampler(_) | TitleView::ConsoleSampler(_));
    let shader = shader_words::of(&view);
    let buffers = super::buffer_handles::active();
    if let Some(buffers) = buffers
        && let Some(descriptor) = shader_words::handled(&view, shader)
    {
        let words = table::encode(view.clone());
        unsafe { buffers.write(handle, words, descriptor, &view) };
        return words;
    }
    let words = table::encode(view);
    match (images, buffers) {
        (Some(images), _) if !sampler => unsafe { images.write_unnamed(handle, words, shader) },
        (None, Some(buffers)) if !sampler => unsafe {
            buffers.write_unnamed(handle, words, shader);
        },
        _ => unsafe { shader_words::put(handle, words, shader) },
    }
    words
}

/// Writes the record naming `view` at `handle`, a view's with the slot's
/// shader words, told to the records' census while it is taken, and makes
/// the card side follow, the image marked where the slot's bytes changed;
/// nothing for handle 0.
///
/// # Safety
///
/// `handle` is 0 or a descriptor slot.
unsafe fn put(handle: usize, view: TitleView) {
    if handle == 0 {
        return;
    }
    let before = unsafe { before(handle, &view) };
    let words = unsafe { record_slot(handle, view) };
    if super::census::on() {
        super::census::written(words);
    }
    heap::follow(handle);
    if let Some(before) = before {
        unsafe { heap_image::device_wrote(handle, before) };
    }
}

/// [`put`] for a view `RAVANA_VIEWS_AHEAD` makes at the write: the record
/// and its shader words written, the record told to the census as [`put`]
/// tells it, then the card side follows and the view's staged view is made
/// in one look at the heaps ([`super::staged::ahead::written`]), but for a
/// record read by address, left to records, whose card side follows alone
/// ([`super::staged::ahead::left_to_records`]); the image marked as [`put`]
/// marks it; nothing for handle 0.
///
/// # Safety
///
/// `handle` is 0 or a descriptor slot.
unsafe fn put_ahead(handle: usize, view: TitleView) {
    if handle == 0 {
        return;
    }
    let before = unsafe { before(handle, &view) };
    let words = unsafe { record_slot(handle, view) };
    if super::census::on() {
        super::census::written(words);
    }
    let kind = shader_words::on().then(|| unsafe { crate::draw::records::kind_at(handle) });
    if super::staged::ahead::left_to_records(kind) {
        heap::follow(handle);
    } else {
        super::staged::ahead::written(handle);
    }
    if let Some(before) = before {
        unsafe { heap_image::device_wrote(handle, before) };
    }
}

/// The `N` words at `words`, when it is not null.
///
/// # Safety
///
/// `words` is null or `N` readable words.
unsafe fn given<const N: usize>(words: *const [u32; N]) -> Option<[u32; N]> {
    (!words.is_null()).then(|| unsafe { words.read_unaligned() })
}

/// `CreateConstantBufferView(description, handle)`, device slot 0x88: a
/// whole constant view of the address and size the description gives, at
/// the allotment while the game makes a streamed buffer with one at that
/// address (`crate::memory::allotted::making`); nothing without one.
///
/// # Safety
///
/// `description` is null or four words; `handle` is 0 or a slot.
pub unsafe extern "system" fn constant(
    _device: *mut c_void,
    description: *const [u32; 4],
    handle: usize,
) {
    let Some(words) = (unsafe { given(description) }) else {
        return;
    };
    let view = TitleView::Constant {
        address: crate::memory::allotted::named(u64::from(words[1]) << 32 | u64::from(words[0])),
        size: words[2],
    };
    unsafe { put(handle, view) };
}

/// `CreateShaderResourceView(resource, description, handle)`, device slot
/// 0x90: the resource may be none and the description absent.
///
/// # Safety
///
/// `description` is null or ten words; `handle` is 0 or a slot.
pub unsafe extern "system" fn shader_resource(
    _device: *mut c_void,
    resource: *mut c_void,
    description: *const [u32; 10],
    handle: usize,
) {
    if unsafe { at_token(false, resource.expose_provenance(), description, handle) } {
        return;
    }
    let view = TitleView::Resource {
        resource: resource.expose_provenance(),
        description: unsafe { given(description) },
    };
    unsafe { put(handle, view) };
}

/// `CreateUnorderedAccessView(resource, counter, description, handle)`,
/// device slot 0x98.
///
/// # Safety
///
/// `description` is null or ten words; `handle` is 0 or a slot.
pub unsafe extern "system" fn unordered(
    _device: *mut c_void,
    resource: *mut c_void,
    counter: *mut c_void,
    description: *const [u32; 10],
    handle: usize,
) {
    if unsafe { at_token(true, resource.expose_provenance(), description, handle) } {
        return;
    }
    let view = TitleView::Unordered {
        resource: resource.expose_provenance(),
        counter: counter.expose_provenance(),
        description: unsafe { given(description) },
    };
    unsafe { put(handle, view) };
}

/// `CreateSampler(description, handle)`, device slot 0xb0: a sampler in
/// the PC's description; nothing without one.
///
/// # Safety
///
/// `description` is null or thirteen words; `handle` is 0 or a slot.
pub unsafe extern "system" fn sampler(
    _device: *mut c_void,
    description: *const [u32; 13],
    handle: usize,
) {
    if let Some(words) = unsafe { given(description) } {
        unsafe { put(handle, TitleView::PcSampler(words)) };
    }
}

/// `CreateSamplerX(description, handle)`, device slot 0x1e8: a sampler in
/// the console's description; nothing without one.
///
/// # Safety
///
/// `description` is null or 27 words; `handle` is 0 or a slot.
pub unsafe extern "system" fn console_sampler(
    _device: *mut c_void,
    description: *const [u32; 27],
    handle: usize,
) {
    if let Some(words) = unsafe { given(description) } {
        unsafe { put(handle, TitleView::ConsoleSampler(words)) };
    }
}

/// A view of placed memory, unordered when `unordered`, an event of the
/// title's for the texture events once written; nothing when either
/// description is absent. A view of a token's texture is no event: it is
/// told to the tokens, which count a description other than the token's.
///
/// # Safety
///
/// `resource` is null or 14 words; `description` is null or 16 words;
/// `handle` is 0 or a slot.
unsafe fn placed(
    unordered: bool,
    resource: *const [u32; 14],
    description: *const [u32; 16],
    handle: usize,
) {
    let (Some(resource), Some(view)) = (unsafe { given(resource) }, unsafe { given(description) })
    else {
        return;
    };
    let token = placed_address(&view);
    let first = first_shown(&view);
    let view = TitleView::Placed {
        unordered,
        resource,
        view,
    };
    if tokens::is_token(token) {
        unsafe { put(handle, view) };
        tokens::layer().viewed(token, &resource, first);
        return;
    }
    let event = view.clone();
    let registered = crate::resource::events::placing::event(&event);
    if super::staged::ahead::wanted(&event) {
        unsafe { put_ahead(handle, view) };
    } else {
        unsafe { put(handle, view) };
    }
    if registered {
        crate::resource::events::placing::written(handle);
    }
    crate::resource::events::placed(&event, handle);
}

/// A view of the resource object at `resource` written at `handle` as a
/// placed view of its loaded token, when it stands at one: the token's
/// description words with the view's ten, none for the whole texture, and
/// the token where the address goes; one that writes is said. Whether it
/// was.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's; `description` is null or ten words; `handle` is 0 or a slot.
unsafe fn at_token(
    unordered: bool,
    resource: usize,
    description: *const [u32; 10],
    handle: usize,
) -> bool {
    let Some(token) = (unsafe { crate::resource::objects::token_of(resource) }) else {
        return false;
    };
    let Some(words) = tokens::layer().key(token) else {
        return false;
    };
    if unordered {
        tokens::layer().object_misused(token, "written through an unordered view");
    }
    let mut view = [0_u32; 16];
    if let Some(given) = unsafe { given(description) } {
        view[..10].copy_from_slice(&given);
    }
    view[10] = u32::try_from(token & 0xFFFF_FFFF).unwrap_or(0);
    view[11] = u32::try_from(token >> 32).unwrap_or(0);
    unsafe { placed(unordered, &raw const words, &raw const view, handle) };
    true
}

/// The first level a view of a texture described by `view` shows, its
/// fifth word for the dimensions with levels, held to 15; 0 for the
/// others.
fn first_shown(view: &[u32; 16]) -> u32 {
    if matches!(view[1], 2 | 3 | 4 | 5 | 8 | 9 | 10) {
        view[4].min(15)
    } else {
        0
    }
}

/// The placed shader-resource view, device slot 0x230.
///
/// # Safety
///
/// `resource` is null or 14 words; `description` is null or 16 words;
/// `handle` is 0 or a slot.
pub unsafe extern "system" fn placed_resource(
    _device: *mut c_void,
    resource: *const [u32; 14],
    description: *const [u32; 16],
    handle: usize,
) {
    unsafe { placed(false, resource, description, handle) };
}

/// The placed unordered-access view, device slot 0x238.
///
/// # Safety
///
/// `resource` is null or 14 words; `description` is null or 16 words;
/// `handle` is 0 or a slot.
pub unsafe extern "system" fn placed_unordered(
    _device: *mut c_void,
    resource: *const [u32; 14],
    description: *const [u32; 16],
    handle: usize,
) {
    unsafe { placed(true, resource, description, handle) };
}

/// Writes a target record with `tag` at `handle`; nothing for handle 0.
///
/// # Safety
///
/// `description` is null or six words; `handle` is 0 or a 40-byte slot.
unsafe fn target(tag: u32, resource: *mut c_void, description: *const [u32; 6], handle: usize) {
    if handle == 0 {
        return;
    }
    let words = unsafe { given(description) };
    let record = TargetRecord {
        tag,
        described: u32::from(words.is_some()),
        resource: resource.expose_provenance() as u64,
        words: words.unwrap_or_default(),
    };
    let at = std::ptr::with_exposed_provenance_mut::<TargetRecord>(handle);
    unsafe { at.write_unaligned(record) };
}

/// `CreateRenderTargetView(resource, description, handle)`, device slot
/// 0xa0.
///
/// # Safety
///
/// `description` is null or six words; `handle` is 0 or a 40-byte slot.
pub unsafe extern "system" fn render_target(
    _device: *mut c_void,
    resource: *mut c_void,
    description: *const [u32; 6],
    handle: usize,
) {
    unsafe { target(TARGET_TAG, resource, description, handle) };
}

/// `CreateDepthStencilView(resource, description, handle)`, device slot
/// 0xa8.
///
/// # Safety
///
/// `description` is null or six words; `handle` is 0 or a 40-byte slot.
pub unsafe extern "system" fn depth(
    _device: *mut c_void,
    resource: *mut c_void,
    description: *const [u32; 6],
    handle: usize,
) {
    unsafe { target(DEPTH_TAG, resource, description, handle) };
}

/// The target record at `handle` with `tag`, when there is one, read
/// without faulting: a handle into memory that cannot be read holds none.
///
/// # Safety
///
/// `handle` is 0 or any address; a fault reading it is recovered by the
/// process's handler of safe copies.
pub unsafe fn target_record(handle: usize, tag: u32) -> Option<TargetRecord> {
    if handle == 0 {
        return None;
    }
    let mut bytes = [0_u8; size_of::<TargetRecord>()];
    if !ravana_sys::safe::read(handle, &mut bytes) {
        return None;
    }
    let record = unsafe { bytes.as_ptr().cast::<TargetRecord>().read_unaligned() };
    (record.tag == tag).then_some(record)
}

/// The view the record at `handle` names, when there is one.
///
/// # Safety
///
/// `handle` is 0 or twelve readable bytes.
pub unsafe fn view_at(handle: usize) -> Option<TitleView> {
    let (i, g) = unsafe { record::read(handle, VIEW_TAG) }?;
    table::decode(i, g)
}
