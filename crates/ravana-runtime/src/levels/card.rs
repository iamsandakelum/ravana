//! The card levels: with `RAVANA_CARD_LEVELS=1` the game's mip streaming's
//! functions that put levels into its memory, give that memory back or
//! read it are taken over whole, all or none, every start checked first:
//! the residency update, the release after a swap, the two questions
//! before a release and a drop, the swap, a slot's memory freed, the one
//! readback and the view rewrite; and the address getter, which gives a
//! texture's card address, is watched, the tokens it hands out counted:
//! its callers make descriptors and resource objects at that address,
//! which take tokens, free owned memory, which holds none, or copy memory
//! on the card, where a token reads as zeros and the title copies say so.
//! Streamed levels then live under tokens on the card and never in the
//! game's memory.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_graphics::resource::tokens;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{Hooks, READ_BACK_HASH};

use super::game::{Calls, Entry, Game};
use super::reader::{self, ReaderCalls};
use super::views::{self, ViewCalls};
use super::{residency, swap};

/// `RAVANA_CARD_LEVELS`: on unless `0`, streamed levels held on the card.
static CARD_LEVELS: Flag = Flag::new("RAVANA_CARD_LEVELS", Rule::OnUnlessZero);

/// What the taken-over functions reach.
#[derive(Debug)]
struct Card {
    /// The game's streaming.
    game: Game,
    /// The view rewrite's calls.
    views: ViewCalls,
    /// The reader's calls.
    reader: ReaderCalls,
}

/// The card levels, once placed.
static CARD: OnceLock<Card> = OnceLock::new();

/// The address getter as it was.
static ADDRESS: AtomicUsize = AtomicUsize::new(0);

/// Addresses the getter gave that were tokens.
static ADDRESSES_OF_TOKENS: AtomicU64 = AtomicU64::new(0);

/// Whether the card levels are asked for.
pub(super) fn asked() -> bool {
    CARD_LEVELS.on()
}

/// The card levels; none before they are placed.
fn card() -> Option<&'static Card> {
    CARD.get()
}

/// The one readback's calls, once the card levels are placed.
pub(super) fn reader_calls() -> Option<&'static ReaderCalls> {
    card().map(|card| &card.reader)
}

/// The game function at `offset` from `base` as `F`, a function pointer
/// type whose calls are unsafe, every call of it in an unsafe block of its
/// own.
pub(super) fn function<F: Copy>(base: usize, offset: usize) -> F {
    let at = base + offset;
    unsafe { std::mem::transmute_copy::<usize, F>(&at) }
}

/// What the card levels reach in the image at `base` by `hooks`.
fn card_of(base: usize, hooks: &Hooks) -> Card {
    let levels = &hooks.mip_levels;
    let (c, g) = (&levels.calls, &levels.globals);
    let calls = {
        Calls {
            pool_release: function(base, c.pool_release),
            round_size: function(base, c.round_size),
            file_offset: function(base, c.file_offset),
            file_object: function(base, c.file_object),
            read: function(base, c.read_to_address),
            issued_seq: function(base, c.issued_seq),
            create: function(base, c.create),
            name_hash: function(base, c.name_hash),
            take_storage: function(base, c.take_storage),
            release_ref: function(base, c.release_ref),
            set_min_mip: function(base, c.set_min_mip),
            slot_set_min_mip: function(base, c.slot_set_min_mip),
            class_level_bytes: function(base, c.class_level_bytes),
            requested_bytes: function(base, c.requested_bytes),
            push_free: function(base, c.push_free),
            d3d_description: function(base, c.d3d_description),
        }
    };
    let game = Game {
        calls,
        classes: base + g.classes,
        slots: base + g.slots,
        jobs_pending: base + g.jobs_pending,
        jobs_reading: base + g.jobs_reading,
        jobs_tail: base + g.jobs_reading_tail,
        files: base + g.files,
        tokens: tokens::layer(),
    };
    let views = {
        ViewCalls {
            create_srv: function(base, c.create_srv),
            view_words: function(base, c.view_words),
            create_placed: function(base, c.create_placed_srv),
            tracked: base + g.tracked,
        }
    };
    let reader = {
        ReaderCalls {
            dictionary_ready: function(base, c.dictionary_ready),
            texture_by_hash: function(base, c.texture_by_hash),
            item_create: function(base, c.item_create),
            item_destination_free: function(base, c.item_destination_free),
            item_destructor: function(base, c.item_destructor),
            bits: function(base, c.bits),
            thread_storage: function(base, c.thread_storage),
            static_storage: ravana_sys::process::static_storage,
            linear_offset: base + c.linear_offset,
            readback: base + g.readback,
            thread_index: base + g.thread_index,
            hash: READ_BACK_HASH,
        }
    };
    Card {
        game,
        views,
        reader,
    }
}

/// Takes over the game's mip streaming in the image at `base` by `hooks`,
/// all or none: nothing is placed when a start differs; a refusal after
/// the first replacement ends the run, as a token would reach code that
/// takes it for an address. Whether the card levels are placed.
pub(super) fn install(base: usize, hooks: &Hooks) -> bool {
    let levels = &hooks.mip_levels;
    if let Some(offset) = levels.verify(base, patch::holds) {
        tracing::warn!(target: "d3d12", function = format_args!("{offset:#x}"), "a function of the game's mip streaming differs from the known build's; streamed levels stay in its memory");
        return false;
    }
    let card = card_of(base, hooks);
    if CARD.set(card).is_err() {
        return true;
    }
    let entries: [usize; 8] = [
        residency_update as *const () as usize,
        release_levels as *const () as usize,
        release_ready as *const () as usize,
        drop_ready as *const () as usize,
        swap_in as *const () as usize,
        slot_free as *const () as usize,
        read_once as *const () as usize,
        rewrite_view as *const () as usize,
    ];
    let replaced = levels.replaced();
    for (index, ((name, site), hook)) in replaced.iter().zip(entries).enumerate() {
        if let Err(error) = unsafe { detour::replace(base + site.offset, site.start, hook) } {
            if index == 0 {
                tracing::warn!(target: "d3d12", %error, name, "the game's mip streaming could not be taken over; streamed levels stay in its memory");
                return false;
            }
            ravana_graphics::failure::fail(&format!(
                "the game's {name} could not be taken over after the card levels began: {error}"
            ));
        }
    }
    let (_, getter) = replaced[8];
    if let Err(error) = unsafe {
        detour::detour(
            base + getter.offset,
            getter.start,
            getter.moved,
            address as *const () as usize,
            &ADDRESS,
        )
    } {
        tracing::warn!(target: "d3d12", %error, "the game's address getter is not watched for tokens");
    }
    ravana_graphics::output::meter::add_speaker(speak);
    ravana_graphics::output::meter::add_speaker(tokens::speak);
    tracing::info!(target: "d3d12", "streamed levels are held on the card under tokens (RAVANA_CARD_LEVELS=1)");
    true
}

/// What the card levels' line last told: addresses of tokens, reader calls
/// with no image, premises broken.
static TOLD: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Tells, once a second when any moved, the addresses the getter gave that
/// were tokens, the reader's calls that found no image yet and the card
/// levels' premises broken, since the start.
fn speak(_frames: u64, _long: bool) {
    let (addresses, waited) = counts();
    let now = [addresses, waited, super::premises()];
    let before = now
        .iter()
        .zip(&TOLD)
        .map(|(&value, told)| told.swap(value, Ordering::Relaxed))
        .collect::<Vec<_>>();
    if before == now {
        return;
    }
    tracing::info!(target: "d3d12", addresses_of_tokens = now[0], reader_without_image = now[1], premises = now[2], "card levels since the start");
}

/// In the place of the residency update.
unsafe extern "system" fn residency_update(job: u64) -> u64 {
    card().map_or(0, |card| {
        residency::update(&card.game, usize::try_from(job).unwrap_or(0))
    })
}

/// In the place of the release after a swap.
unsafe extern "system" fn release_levels(texinfo: u64, entry: u64) -> u64 {
    if let Some(card) = card() {
        swap::release_levels(
            &card.game,
            usize::try_from(texinfo).unwrap_or(0),
            Entry(usize::try_from(entry).unwrap_or(0)),
        );
    }
    0
}

/// In the place of the question before a release.
unsafe extern "system" fn release_ready(key: u64, levels: u64, old: u64) -> u64 {
    card().map_or(1, |card| {
        u64::from(swap::release_ready(
            &card.game,
            u32::try_from(key & 0xFFFF_FFFF).unwrap_or(0),
            levels,
            old,
        ))
    })
}

/// In the place of the question before a drop.
unsafe extern "system" fn drop_ready(texinfo: u64, levels: u64) -> u64 {
    card().map_or(1, |card| {
        u64::from(swap::drop_ready(
            &card.game,
            usize::try_from(texinfo).unwrap_or(0),
            levels,
        ))
    })
}

/// In the place of the swap, counted when the streaming is watched.
unsafe extern "system" fn swap_in(texinfo: u64, entry: u64) -> u64 {
    super::count_swap(texinfo, entry);
    if let Some(card) = card() {
        swap::swap_in(
            &card.game,
            usize::try_from(texinfo).unwrap_or(0),
            Entry(usize::try_from(entry).unwrap_or(0)),
        );
    }
    0
}

/// In the place of a slot's memory freed.
unsafe extern "system" fn slot_free(texinfo: u64, field: u64) -> u64 {
    card().map_or(0, |card| {
        swap::slot_free(
            &card.game,
            usize::try_from(texinfo).unwrap_or(0),
            usize::try_from(field).unwrap_or(0),
        )
    })
}

/// In the place of the one readback.
unsafe extern "system" fn read_once() -> u64 {
    if let Some(card) = card() {
        reader::read_once(&card.reader, card.game.tokens);
    }
    0
}

/// In the place of the view rewrite.
unsafe extern "system" fn rewrite_view(view: u64, first: u64, mode: u64) -> u64 {
    card().map_or(0, |card| {
        views::rewrite(
            &card.game,
            &card.views,
            usize::try_from(view).unwrap_or(0),
            u32::try_from(first & 0xFFFF_FFFF).unwrap_or(0),
            u32::try_from(mode & 0xFFFF_FFFF).unwrap_or(0),
        )
    })
}

/// In the place of the address getter: the address as it was, a token
/// among them counted.
unsafe extern "system" fn address(texture: u64) -> u64 {
    let at = ADDRESS.load(Ordering::Acquire);
    let original =
        unsafe { std::mem::transmute_copy::<usize, unsafe extern "system" fn(u64) -> u64>(&at) };
    let address = unsafe { original(texture) };
    if tokens::is_token(address) {
        ADDRESSES_OF_TOKENS.fetch_add(1, Ordering::Relaxed);
    }
    address
}

/// Addresses the getter gave that were tokens, and calls of the reader
/// that found no image yet, since the start.
pub(super) fn counts() -> (u64, u64) {
    (
        ADDRESSES_OF_TOKENS.load(Ordering::Relaxed),
        reader::waited(),
    )
}

#[cfg(test)]
mod tests;
