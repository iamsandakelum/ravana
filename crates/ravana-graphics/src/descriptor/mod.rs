//! Descriptors: the title's descriptor heaps, the records Ravana writes in
//! their slots with the shader words after them, the table of views those
//! records name, render-target and depth records, descriptor copies, root
//! and command signatures, and samplers. The card's side of a
//! shader-visible heap is made the first time something asks for it, and
//! the slots written follow it, those the title copies as bytes into its
//! placed heaps through rounds run on a thread of their own. Each
//! shader-visible view heap's bytes have an image on the card, and every
//! view heap of the card a region of image handles, views made once and
//! named by number, which the slots holding views of textures name with
//! `RAVANA_IMAGE_HANDLES=1` and those holding views of buffers a card
//! cannot read by address with `RAVANA_BUFFER_HANDLES=1`.

pub mod aside;
pub mod buffer_handles;
pub mod census;
pub mod copy;
pub mod fills;
pub mod fit;
pub mod freed;
pub mod handles;
pub mod heap;
pub mod heap_image;
pub mod helpers;
pub mod image_handles;
pub mod kept;
pub mod kin;
pub mod pc;
pub mod record;
pub mod round;
pub mod sampler;
pub mod scratch;
pub mod shader_words;
pub mod signature;
pub mod staged;
pub mod standin;
pub mod table;
pub mod view;
pub mod waits;
pub mod write;

/// The switches that read the game's descriptor records on the card, each
/// asked for at `1`; the diagnostic comparing the heap images too.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests say themselves what reads the records")
)]
const RECORD_READERS: [&str; 5] = [
    "RAVANA_BUFFER_RECORDS",
    "RAVANA_IMAGE_RECORDS",
    "RAVANA_BUFFER_HANDLES",
    "RAVANA_IMAGE_HANDLES",
    "RAVANA_HEAP_IMAGE_CHECK",
];

/// Whether anything reads the game's descriptor records on the card: one of
/// the switches `RECORD_READERS` names at `1`, read once; in tests always,
/// as each test says what it turns on. The shader words and the heap images are kept only
/// then, as they cost every view write and every frame and nothing else
/// reads them.
pub fn records_read() -> bool {
    #[cfg(test)]
    {
        true
    }
    #[cfg(not(test))]
    {
        static READ: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *READ.get_or_init(|| {
            RECORD_READERS
                .iter()
                .any(|name| std::env::var(name).as_deref() == Ok("1"))
        })
    }
}

/// A heap of shader views.
pub const VIEWS: u32 = 0;

/// A heap of samplers.
pub const SAMPLERS: u32 = 1;

/// A heap of render-target views.
pub const TARGETS: u32 = 2;

/// A heap of depth views.
pub const DEPTHS: u32 = 3;

/// The bytes between slots of a heap of `kind`: 0 for a kind there is no
/// heap of.
pub const fn increment(kind: u32) -> u32 {
    match kind {
        VIEWS => 32,
        SAMPLERS => 16,
        TARGETS | DEPTHS => 128,
        _ => 0,
    }
}

/// `GetDescriptorHandleIncrementSize(kind)`, device slot 0x78.
pub extern "system" fn increment_size(_device: *mut std::ffi::c_void, kind: u32) -> u32 {
    increment(kind)
}
