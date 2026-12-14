//! Loaded textures on the card: with `RAVANA_LOADED_ON_CARD=1`, beside the
//! card levels, the textures the game places from a streamed resource's
//! memory are detiled at their placement into textures of the card's and
//! made at loaded tokens, so that their memory is the card's alone and,
//! with the arena, the pages that held them are given up at the
//! placement's end: those in their maps' processor chunks on every PC,
//! those in the card chunks, where they lie, on a PC of 16 GiB or less or
//! with `RAVANA_LOADED_PAGES=1` (`0` keeps them all). Every function
//! that would read such a texture's memory on the processor is taken over
//! with the place, all or none, every start checked first: the eight fills
//! of the sampler views, the block and wind readback caches, the rows of
//! words, and the colour ramp's two calls; the texture release is watched,
//! to tell the token layer its memory field names the token no more.

mod caches;
mod place;
mod ramp;
mod rows;
mod views;

use std::sync::OnceLock;

use ravana_core::switches::{Flag, Rule, Text};
use ravana_graphics::resource::tokens;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::Hooks;

use super::card::function;
use super::reader::ReaderCalls;
use caches::CacheCalls;
use place::PlaceCalls;
use ramp::RampCalls;
use rows::RowsCalls;
use views::{Fill, Fills, Pick, Source};

/// `RAVANA_LOADED_ON_CARD`: on unless `0`, with the card levels, loaded
/// textures held on the card under tokens.
static LOADED_ON_CARD: Flag = Flag::new("RAVANA_LOADED_ON_CARD", Rule::OnUnlessZero);

/// Whether loaded textures on the card are asked for.
pub(super) fn asked() -> bool {
    LOADED_ON_CARD.on()
}

/// `RAVANA_LOADED_PAGES`: `0` keeps the pages loaded textures were placed
/// in with their contents; `1` gives up those in their maps' card chunks
/// too on every PC; unset, those in the processor chunks on every PC and
/// in the card chunks as the PC's memory tier asks.
static LOADED_PAGES: Text = Text::new("RAVANA_LOADED_PAGES");

/// What the loaded textures' replacements reach.
#[derive(Debug)]
struct Loaded {
    /// The place's calls.
    place: PlaceCalls,
    /// What every fill reaches.
    fills: Fills,
    /// The fills, in the game's order.
    fill: [Fill; 8],
    /// The caches' calls.
    caches: CacheCalls,
    /// The rows reader's calls.
    rows: RowsCalls,
    /// The colour ramp's calls.
    ramp: RampCalls,
    /// The one readback's calls, whose plain layouts the caches' items
    /// share.
    reading: &'static ReaderCalls,
}

/// The loaded textures, once placed.
static LOADED: OnceLock<Loaded> = OnceLock::new();

/// Whether the pages loaded textures were placed in are given up at each
/// placement's end: placed with the arena in the pager's place, which ends
/// each placement where they are given up, and not kept by
/// `RAVANA_LOADED_PAGES=0`.
pub(crate) fn pages_given_up() -> bool {
    LOADED.get().is_some() && LOADED_PAGES.get() != Some("0") && crate::pager::arena_placed()
}

/// Whether the pages given up are those in the maps' card chunks too,
/// where loaded textures lie: with `RAVANA_LOADED_PAGES=1`, or unset on a
/// PC of 16 GiB or less, as its memory tier asks.
pub(crate) fn card_pages_given_up() -> bool {
    card_pages(
        LOADED_PAGES.get(),
        ravana_sys::memory::tiered().loaded_card_pages,
    )
}

/// Whether card chunks' pages are given up with the switch set to `set`
/// and the memory tier asking `tiered`.
fn card_pages(set: Option<&str>, tiered: bool) -> bool {
    match set {
        Some("1") => true,
        Some("0") => false,
        _ => tiered,
    }
}

/// What the loaded textures reach in the image at `base` by `hooks`, the
/// one readback's calls `reading` beside.
fn loaded_of(base: usize, hooks: &Hooks, reading: &'static ReaderCalls) -> Loaded {
    let t = &hooks.loaded_textures;
    let (c, g) = (&t.calls, &t.globals);
    let getter =
        |index: usize| -> unsafe extern "system" fn() -> u64 { function(base, c.getters[index]) };
    Loaded {
        place: PlaceCalls {
            place_base: function(base, c.place_base),
            needs_state_track: function(base, c.needs_state_track),
            alloc_state_track: function(base, c.alloc_state_track),
            plain_size: function(base, c.plain_size),
            create: function(base, c.create),
            view_init: function(base, c.view_init),
            view_clamp: function(base, c.view_clamp),
            view_writer: function(base, c.view_writer),
            d3d_description: function(base, hooks.mip_levels.calls.d3d_description),
            vtable: base + g.vtable,
            view_params: base + g.view_params,
        },
        fills: Fills {
            layouts: base + g.layouts,
            cpu_address: function(base, c.cpu_address),
        },
        fill: [
            Fill {
                view: base + g.views[0],
                source: Source::Global(base + g.textures[0]),
                pick: Pick::Fixed(8),
            },
            Fill {
                view: base + g.views[1],
                source: Source::Thrice(getter(0)),
                pick: Pick::Fixed(0),
            },
            Fill {
                view: base + g.views[2],
                source: Source::Thrice(getter(1)),
                pick: Pick::Fixed(2),
            },
            Fill {
                view: base + g.views[3],
                source: Source::Thrice(getter(2)),
                pick: Pick::Fixed(3),
            },
            Fill {
                view: base + g.views[4],
                source: Source::Global(base + g.textures[1]),
                pick: Pick::Fixed(9),
            },
            Fill {
                view: base + g.views[5],
                source: Source::Once(getter(3)),
                pick: Pick::ByHeight(2112, 0, 5),
            },
            Fill {
                view: base + g.views[6],
                source: Source::Once(getter(4)),
                pick: Pick::ByHeight(2112, 1, 6),
            },
            Fill {
                view: base + g.views[7],
                source: Source::Once(getter(5)),
                pick: Pick::ByHeight(1056, 4, 7),
            },
        ],
        caches: CacheCalls {
            new16: function(base, c.new16),
            readback_level: function(base, c.readback_level),
            item_level: function(base, c.item_level),
            array_reserve: function(base, c.array_reserve),
        },
        rows: RowsCalls {
            drawable: function(base, c.drawable),
            alloc: function(base, c.alloc),
            free: function(base, c.free),
            default_view: base + g.default_view,
        },
        ramp: RampCalls {
            cpu_address: function(base, c.cpu_address),
            layout_create: function(base, c.layout_create),
        },
        reading,
    }
}

/// Unless `RAVANA_LOADED_ON_CARD=0`, once the card levels are placed, takes
/// over the loaded textures' functions in the image at `base` by `hooks`,
/// all or none: nothing is placed when a start differs; a refusal after the
/// first replacement ends the run, as a token would reach code that takes
/// it for an address. Whether they are placed.
pub(super) fn install(base: usize, hooks: &Hooks) -> bool {
    if !LOADED_ON_CARD.on() {
        return false;
    }
    let Some(reading) = super::card::reader_calls() else {
        tracing::warn!(target: "d3d12", "loaded textures stay in the game's memory: the card levels are not placed");
        return false;
    };
    let loaded = &hooks.loaded_textures;
    if let Some(offset) = loaded.verify(base, patch::holds) {
        tracing::warn!(target: "d3d12", function = format_args!("{offset:#x}"), "a function of the game's loaded textures differs from the known build's; they stay in its memory");
        return false;
    }
    if LOADED.set(loaded_of(base, hooks, reading)).is_err() {
        return true;
    }
    let replaced = [
        (loaded.init, place_entry as *const () as usize),
        (loaded.fills[0], fill_0 as *const () as usize),
        (loaded.fills[1], fill_1 as *const () as usize),
        (loaded.fills[2], fill_2 as *const () as usize),
        (loaded.fills[3], fill_3 as *const () as usize),
        (loaded.fills[4], fill_4 as *const () as usize),
        (loaded.fills[5], fill_5 as *const () as usize),
        (loaded.fills[6], fill_6 as *const () as usize),
        (loaded.fills[7], fill_7 as *const () as usize),
        (loaded.bc_cache, bc_cache_entry as *const () as usize),
        (loaded.wind_readbacks, wind_entry as *const () as usize),
        (loaded.rows, rows_entry as *const () as usize),
    ];
    for (index, (site, hook)) in replaced.into_iter().enumerate() {
        if let Err(error) = unsafe { detour::replace(base + site.offset, site.start, hook) } {
            if index == 0 {
                tracing::warn!(target: "d3d12", %error, "the loaded textures' place could not be taken over; they stay in the game's memory");
                return false;
            }
            ravana_graphics::failure::fail(&format!(
                "a reader of loaded textures at {:#x} could not be taken over after their place was: {error}",
                site.offset
            ));
        }
    }
    let stubs = [
        (
            loaded.ramp_address,
            ramp_address_entry as *const () as usize,
        ),
        (loaded.ramp_layout, ramp_layout_entry as *const () as usize),
    ];
    for (site, hook) in stubs {
        let code = patch::stub(hook as u64);
        if let Err(error) = unsafe { detour::call_stub(base + site.offset, site.start, &code) } {
            ravana_graphics::failure::fail(&format!(
                "the colour ramp's call at {:#x} could not be taken after the loaded textures' place was: {error}",
                site.offset
            ));
        }
    }
    let release = loaded.release;
    if let Err(error) = unsafe {
        detour::detour(
            base + release.offset,
            release.start,
            release.moved,
            release_entry as *const () as usize,
            place::release_original(),
        )
    } {
        ravana_graphics::failure::fail(&format!(
            "the texture release could not be watched after the loaded textures' place was taken over: {error}"
        ));
    }
    tracing::info!(target: "d3d12", pages = LOADED_PAGES.get() != Some("0"), card_pages = card_pages_given_up(), "loaded textures are held on the card under tokens (RAVANA_LOADED_ON_CARD=1)");
    true
}

/// In the place of a loaded texture's place, for the texture at `texture`;
/// the pages it was placed in noted for no give-up when they are kept.
unsafe extern "system" fn place_entry(texture: u64, _map: u64) -> u64 {
    let Some(loaded) = LOADED.get() else {
        return texture;
    };
    let layer = tokens::layer();
    let placed = place::place(
        &loaded.place,
        layer,
        usize::try_from(texture).unwrap_or(0),
        true,
    );
    if !pages_given_up() {
        let kept: usize = tokens::take_placed().iter().map(|(_, bytes)| bytes).sum();
        layer.pages_given(0, 0, u64::try_from(kept).unwrap_or(0));
    }
    placed as u64
}

/// In the place of fill `index`.
fn run_fill(index: usize) {
    if let Some(loaded) = LOADED.get()
        && let Some(fill) = loaded.fill.get(index)
    {
        views::fill(&loaded.fills, tokens::layer(), fill);
    }
}

/// In the place of the first fill.
unsafe extern "system" fn fill_0() -> u64 {
    run_fill(0);
    0
}

/// In the place of the second fill.
unsafe extern "system" fn fill_1() -> u64 {
    run_fill(1);
    0
}

/// In the place of the third fill.
unsafe extern "system" fn fill_2() -> u64 {
    run_fill(2);
    0
}

/// In the place of the fourth fill.
unsafe extern "system" fn fill_3() -> u64 {
    run_fill(3);
    0
}

/// In the place of the fifth fill.
unsafe extern "system" fn fill_4() -> u64 {
    run_fill(4);
    0
}

/// In the place of the sixth fill.
unsafe extern "system" fn fill_5() -> u64 {
    run_fill(5);
    0
}

/// In the place of the seventh fill.
unsafe extern "system" fn fill_6() -> u64 {
    run_fill(6);
    0
}

/// In the place of the eighth fill.
unsafe extern "system" fn fill_7() -> u64 {
    run_fill(7);
    0
}

/// In the place of the block level-0 cache.
unsafe extern "system" fn bc_cache_entry(texture: u64) -> u64 {
    LOADED.get().map_or(0, |loaded| {
        caches::bc_cache(
            &loaded.caches,
            loaded.reading,
            tokens::layer(),
            usize::try_from(texture).unwrap_or(0),
        )
    })
}

/// In the place of the wind level caches.
unsafe extern "system" fn wind_entry(entry: u64) -> u64 {
    if let Some(loaded) = LOADED.get() {
        caches::wind_caches(
            &loaded.caches,
            loaded.reading,
            tokens::layer(),
            usize::try_from(entry).unwrap_or(0),
        );
    }
    0
}

/// In the place of the rows of words.
unsafe extern "system" fn rows_entry(object: u64) -> u64 {
    if let Some(loaded) = LOADED.get() {
        rows::read(
            &loaded.rows,
            tokens::layer(),
            usize::try_from(object).unwrap_or(0),
        );
    }
    0
}

/// In the place of the colour ramp's address call.
unsafe extern "system" fn ramp_address_entry(memory: u64, object: u64) -> u64 {
    LOADED.get().map_or(0, |loaded| {
        ramp::address(&loaded.ramp, tokens::layer(), memory, object)
    })
}

/// In the place of the colour ramp's layout call.
unsafe extern "system" fn ramp_layout_entry(key: u64) -> u64 {
    LOADED
        .get()
        .map_or(0, |loaded| ramp::layout(&loaded.ramp, key))
}

/// In the place of the texture release: as it was, then the layer told.
unsafe extern "system" fn release_entry(texture: u64) -> u64 {
    place::release(tokens::layer(), texture)
}

#[cfg(test)]
mod tests;
