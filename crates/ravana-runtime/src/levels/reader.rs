//! The one streamed texture the processor reads, read once in the place of
//! the game's reader. The game copied the texture's memory to its readback
//! item on the card and read it frames later; with tokens there is no such
//! memory, so the token's plain image of level 0, kept when it was
//! detiled, is laid out as the item's plain-image mode reads it and handed
//! to the item, and the game's own texel reader fills its table of 16-byte
//! texels from it. While no image is there the reader returns and the game
//! calls it again.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

use ravana_graphics::resource::tokens::{self, Image, Layer};

use super::game::{memory_of, peek, poke};

/// The game's functions and places the reader uses.
#[derive(Debug, Clone, Copy)]
pub(super) struct ReaderCalls {
    /// `dictionary_ready(id) -> bool`.
    pub(super) dictionary_ready: unsafe extern "system" fn(u64) -> u64,
    /// `texture_by_hash(dictionary, hash) -> texture`.
    pub(super) texture_by_hash: unsafe extern "system" fn(u64, u64) -> u64,
    /// `item_create(texture) -> item`.
    pub(super) item_create: unsafe extern "system" fn(u64) -> u64,
    /// `item_destination_free(item)`.
    pub(super) item_destination_free: unsafe extern "system" fn(u64) -> u64,
    /// `item_destructor(item)`.
    pub(super) item_destructor: unsafe extern "system" fn(u64) -> u64,
    /// `bits(format) -> bits per element`.
    pub(super) bits: unsafe extern "system" fn(u64) -> u64,
    /// The thread's static storage made.
    pub(super) thread_storage: unsafe extern "system" fn() -> u64,
    /// The calling thread's static storage block of the image whose storage
    /// index is given; 0 where it has none.
    pub(super) static_storage: fn(u32) -> usize,
    /// The linear offset function of the game's plain layout objects.
    pub(super) linear_offset: usize,
    /// The readback's globals: the dictionary id, then its done byte, its
    /// texture, its item and its table at +4, +8, +0x10 and +0x20.
    pub(super) readback: usize,
    /// The game's thread-storage index.
    pub(super) thread_index: usize,
    /// The name hash of the texture read.
    pub(super) hash: u64,
}

/// Calls that found no plain image yet.
static NO_IMAGE: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Whether this thread is making the reader's own readback item, whose
    /// sizing reads the texture's token as the reader means it to.
    static READING: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread is making the reader's own readback item.
pub(super) fn reading() -> bool {
    READING.get()
}

/// Runs `make`, which makes a readback item of a texture whose memory is a
/// token, saying meanwhile that this thread is reading back: its result.
pub(super) fn reading_back<T>(make: impl FnOnce() -> T) -> T {
    READING.set(true);
    let item = make();
    READING.set(false);
    item
}

/// The calling thread's static storage made, as the game makes it before
/// it uses a readback item: its block's byte +8 tells whether it is.
fn thread_ready(calls: &ReaderCalls) {
    let index = unsafe { peek::<u32>(calls.thread_index) };
    let block = (calls.static_storage)(index);
    if block != 0 && unsafe { peek::<u8>(block + 8) } == 0 {
        unsafe { (calls.thread_storage)() };
    }
}

/// Whether `format` is block-compressed, as the game tells it.
pub(super) const fn blocks(format: u8) -> bool {
    format.wrapping_sub(70) < 15 || format.wrapping_sub(94) < 6 || format.wrapping_sub(121) < 4
}

/// How the item at `item` reads a plain image: a row's bytes, the rows of
/// a slice, the pitch of rows and of slices; none for a layout object that
/// is not the game's plain one.
pub(super) fn plain_layout(
    calls: &ReaderCalls,
    item: usize,
    (width, height): (u32, u32),
) -> Option<(u32, u32, u64, u64)> {
    let format = unsafe { peek::<u8>(item + 0xF) };
    if blocks(format) {
        let element =
            u32::try_from(unsafe { (calls.bits)(u64::from(format)) } & 0xFFFF_FFFF).ok()?;
        let block = element.wrapping_mul(2) & 0x1FFF_FFFE;
        let (across, down) = (width.div_ceil(4), height.div_ceil(4));
        let row = block.wrapping_mul(across);
        return Some((row, down, u64::from(row), u64::from(row) * u64::from(down)));
    }
    let object = unsafe { peek::<usize>(item + 0x38) };
    if object == 0 {
        return None;
    }
    let table = unsafe { peek::<usize>(object) };
    if unsafe { peek::<usize>(table + 24) } != calls.linear_offset {
        return None;
    }
    let row = unsafe { peek::<u32>(object + 48) }.wrapping_mul(width);
    Some((
        row,
        height,
        u64::from(unsafe { peek::<u32>(object + 32) }),
        u64::from(unsafe { peek::<u32>(object + 36) }),
    ))
}

/// `image` laid out at the item's `pitch` of rows and `slice` of slices,
/// `rows` rows of `row` bytes, `depth` slices.
pub(super) fn laid_out(
    image: &Image,
    (row, rows, pitch, slice): (u32, u32, u64, u64),
    depth: u32,
) -> Vec<u8> {
    let copied = usize::try_from(image.row_bytes.min(row)).unwrap_or(0);
    let pitch = usize::try_from(pitch).unwrap_or(0);
    let slice = usize::try_from(slice).unwrap_or(0);
    let rows_kept = usize::try_from(rows.min(image.rows)).unwrap_or(0);
    let depth = usize::try_from(depth.max(1)).unwrap_or(1);
    let length = slice * (depth - 1)
        + pitch * (usize::try_from(rows.max(1)).unwrap_or(1) - 1)
        + usize::try_from(row).unwrap_or(0);
    let mut plain = vec![0_u8; length];
    let image_row = usize::try_from(image.row_bytes).unwrap_or(0);
    let image_rows = usize::try_from(image.rows).unwrap_or(0);
    for z in 0..depth {
        for y in 0..rows_kept {
            let from = (z * image_rows + y) * image_row;
            let to = slice * z + pitch * y;
            if let (Some(source), Some(target)) = (
                image.bytes.get(from..from + copied),
                plain.get_mut(to..to + copied),
            ) {
                target.copy_from_slice(source);
            }
        }
    }
    plain
}

/// In the place of the game's reader: once its dictionary is ready and its
/// texture there with a plain image of its level 0, the image handed to a
/// readback item of the texture in its plain-image mode, every texel read
/// through the item's own reader into the game's table, then the item let
/// go and the reader done.
pub(super) fn read_once(calls: &ReaderCalls, tokens_layer: &Layer) {
    let done = calls.readback + 4;
    if unsafe { peek::<u8>(done) } != 0 {
        return;
    }
    let dictionary = u64::from(unsafe { peek::<u32>(calls.readback) });
    if unsafe { (calls.dictionary_ready)(dictionary) }.to_le_bytes()[0] == 0 {
        return;
    }
    let texture = unsafe { (calls.texture_by_hash)(dictionary, calls.hash) };
    unsafe { poke::<u64>(calls.readback + 8, texture) };
    if texture == 0 {
        return;
    }
    let token = memory_of(texture);
    if !tokens::is_token(token) {
        super::premise("the processor's streamed texture has memory that is no token");
        return;
    }
    let Some(image) = tokens_layer.cpu_image(token) else {
        NO_IMAGE.fetch_add(1, Ordering::Relaxed);
        return;
    };
    hand_over(calls, texture, &image);
}

/// `image`, the plain level 0 of the texture at `texture`, handed to a
/// readback item of the texture in its plain-image mode, the game's context
/// told so, every texel read through the item's own reader into the game's
/// table, then the item let go and the reader done; with no item made, the
/// reader asked again.
pub(super) fn hand_over(calls: &ReaderCalls, texture: u64, image: &Image) {
    let made = reading_back(|| unsafe { (calls.item_create)(texture) });
    let item = usize::try_from(made).unwrap_or(0);
    unsafe { poke::<u64>(calls.readback + 0x10, item as u64) };
    if item == 0 {
        return;
    }
    thread_ready(calls);
    let width = u32::from(unsafe { peek::<u16>(item + 8) });
    let height = u32::from(unsafe { peek::<u16>(item + 0xA) });
    let depth = if unsafe { peek::<u8>(item + 0xE) } == 3 {
        u32::from(unsafe { peek::<u16>(item + 0xC) }).max(1)
    } else {
        1
    };
    let fits = (image.width, image.height, image.depth) == (width, height, depth);
    let Some(layout) = plain_layout(calls, item, (width, height)).filter(|_| fits) else {
        super::premise("the processor's streamed texture's image fits not its readback item");
        finish(calls, item);
        return;
    };
    let plain = laid_out(image, layout, depth);
    unsafe { poke::<u64>(item + 0x18, plain.as_ptr().addr() as u64) };
    unsafe { poke::<u8>(item + 0x4A, 1) };
    let index = unsafe { peek::<u32>(calls.thread_index) };
    let block = (calls.static_storage)(index);
    if block != 0 {
        let context = unsafe { peek::<usize>(block + 0x12A8) };
        if context != 0 {
            unsafe { poke::<u8>(context + 0x121A4, 1) };
        }
    }
    read_texels(item, calls.readback + 0x20, (width, height));
    finish(calls, item);
    drop(plain);
}

/// Every texel of the item at `item`, `width` by `height`, read through its
/// reader, its table's first function, into the 16-byte texels of the
/// table at `table`, column by column.
fn read_texels(item: usize, table: usize, (width, height): (u32, u32)) {
    let functions = unsafe { peek::<usize>(item) };
    let reader = unsafe { peek::<usize>(functions) };
    let reader = unsafe {
        std::mem::transmute::<
            usize,
            unsafe extern "system" fn(usize, usize, u64, u64, u64, u64, u64, u64, u64) -> u64,
        >(reader)
    };
    let mut texel = [0_u8; 16];
    let mut at = table;
    for x in 0..width {
        for y in 0..height {
            unsafe {
                reader(
                    item,
                    texel.as_mut_ptr().addr(),
                    u64::from(x),
                    u64::from(y),
                    0,
                    0,
                    0,
                    2,
                    0,
                )
            };
            unsafe { poke::<[u8; 16]>(at, texel) };
            at += 16;
        }
    }
}

/// The reader's item let go, its copy's destination first, and the reader
/// done.
fn finish(calls: &ReaderCalls, item: usize) {
    thread_ready(calls);
    unsafe { (calls.item_destination_free)(item as u64) };
    unsafe { (calls.item_destructor)(item as u64) };
    unsafe { poke::<u64>(calls.readback + 0x10, 0) };
    unsafe { poke::<u8>(calls.readback + 4, 1) };
}

/// Calls of the reader that found no plain image yet.
pub(super) fn waited() -> u64 {
    NO_IMAGE.load(Ordering::Relaxed)
}
