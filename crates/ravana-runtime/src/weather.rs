//! The weather a test asks for, test tools off by default. With
//! `RAVANA_WEATHER` the game holds one weather type, named, given by its
//! hash or the wettest it has, through the forced type its own cycle
//! applies every frame; with `RAVANA_WETNESS` the wetness and puddles
//! overrides the game's scripts set hold that level, so roads are wet from
//! the first frame rather than after the game's rise; with `RAVANA_RAIN`
//! the card's rain system's intensity override holds that level. Nothing
//! is written before the game has its weather types, then everything asked
//! is written again each second, as a load starts the weather manager
//! over; a level below 0 leaves the game its own. The types are told once,
//! with their hashes and levels, and a line each second tells the weather.
//! The fixes of the game's own weather cycle, on by default, are
//! [`cycle`]'s.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ravana_core::switches::Text;
use ravana_sys::patch;

pub(crate) mod cycle;
use ravana_title::hooks::{
    WEATHER_DATA_RAIN as DATA_RAIN, WEATHER_DATA_SECOND as DATA_SECOND,
    WEATHER_TYPE_BYTES as TYPE_BYTES, WEATHER_TYPE_DATA as TYPE_DATA, Weather,
};

/// `RAVANA_WEATHER`: the weather type to hold, by name, as `0x` and its
/// hash, or `wettest`.
static WEATHER: Text = Text::new("RAVANA_WEATHER");

/// `RAVANA_WETNESS`: the wetness and puddles to hold, 0 to 1.
static WETNESS: Text = Text::new("RAVANA_WETNESS");

/// `RAVANA_RAIN`: the rain intensity to hold, 0 to 1.
static RAIN: Text = Text::new("RAVANA_RAIN");

/// The weather manager's globals, once the weather is followed.
static TABLE: OnceLock<Weather> = OnceLock::new();

/// The image's base, once the weather is followed.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// Whether the types were told.
static TOLD: AtomicBool = AtomicBool::new(false);

/// Whether a type asked for that the game lacks was said.
static MISSING_SAID: AtomicBool = AtomicBool::new(false);

/// The most weather types read.
const MOST_TYPES: u32 = 256;

/// The most aliases read.
const MOST_ALIASES: u32 = 1024;

/// The names the game's base weather types answer to, in the order of its
/// list, its first fifteen but the three no plain name was found for: the
/// names `RAVANA_WEATHER` offers and the types' line tells.
const NAMES: [&str; 13] = [
    "sunny",
    "misty",
    "fog",
    "clouds",
    "overcast",
    "drizzle",
    "rain",
    "thunder",
    "thunderstorm",
    "hurricane",
    "shower",
    "hail",
    "sandstorm",
];

/// The name among [`NAMES`] whose hash is `hash`; none for any other.
fn name_of(hash: u32) -> Option<&'static str> {
    NAMES.into_iter().find(|name| name_hash(name) == hash)
}

/// A weather type asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// The type whose name hashes to this, after the aliases.
    Hash(u32),
    /// The type with the most rain.
    Wettest,
}

/// A weather type as the game has it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Kind {
    /// Its name's hash.
    hash: u32,
    /// Its rain level.
    rain: f32,
    /// Its second precipitation level.
    second: f32,
}

/// The hash the game gives a name: one at a time over its bytes in lower
/// case.
fn name_hash(name: &str) -> u32 {
    let mut hash: u32 = 0;
    for byte in name.bytes() {
        hash = hash.wrapping_add(u32::from(byte.to_ascii_lowercase()));
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

/// The type `text` asks for: `wettest`, `0x` and a hash, or a name; none
/// for nothing.
fn asked_of(text: &str) -> Option<Asked> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.eq_ignore_ascii_case("wettest") {
        return Some(Asked::Wettest);
    }
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).ok().map(Asked::Hash);
    }
    Some(Asked::Hash(name_hash(text)))
}

/// The level `text` asks for, at most 1; none for one below 0, which leaves
/// the game its own, and for anything but a number.
fn level_of(text: &str) -> Option<f32> {
    let level = text.trim().parse::<f32>().ok()?;
    (level.is_finite() && level >= 0.0).then_some(level.min(1.0))
}

/// The index among `kinds` of the type `asked` names: a hash first taken
/// through every pair of `aliases` in order, as the game's lookup does, the
/// wettest the first with the most rain; none where no type has it.
fn index_of(asked: Asked, kinds: &[Kind], aliases: &[(u32, u32)]) -> Option<usize> {
    match asked {
        Asked::Hash(hash) => {
            let hash = aliases.iter().fold(
                hash,
                |hash, &(name, other)| if name == hash { other } else { hash },
            );
            kinds.iter().position(|kind| kind.hash == hash)
        }
        Asked::Wettest => kinds
            .iter()
            .enumerate()
            .filter(|(_, kind)| kind.rain.is_finite())
            .fold(
                None,
                |best: Option<(usize, f32)>, (index, kind)| match best {
                    Some((_, most)) if most >= kind.rain => best,
                    _ => Some((index, kind.rain)),
                },
            )
            .map(|(index, _)| index),
    }
}

/// The `N` bytes at `address`, read through the guarded copy; none at no
/// address or where they cannot be read.
fn bytes<const N: usize>(address: usize) -> Option<[u8; N]> {
    let mut out = [0_u8; N];
    (address != 0 && ravana_sys::safe::read(address, &mut out)).then_some(out)
}

/// The four-byte word at `address`.
fn word(address: usize) -> Option<u32> {
    bytes::<4>(address).map(u32::from_le_bytes)
}

/// The float at `address`.
fn float(address: usize) -> Option<f32> {
    word(address).map(f32::from_bits)
}

/// The address held at `address`.
fn held(address: usize) -> Option<usize> {
    bytes::<8>(address)
        .map(u64::from_le_bytes)
        .and_then(|value| usize::try_from(value).ok())
}

/// The weather types the game has, of the image at `base` with `table`;
/// none before it has any.
fn kinds(base: usize, table: &Weather) -> Option<Vec<Kind>> {
    let count = word(base + table.type_count)?.min(MOST_TYPES);
    let types = held(base + table.types)?;
    if count == 0 || types == 0 {
        return None;
    }
    (0..count)
        .map(|index| {
            let at = types + usize::try_from(index).ok()? * TYPE_BYTES;
            let data = held(at + TYPE_DATA)?;
            let level = |offset: usize| {
                if data == 0 {
                    Some(0.0)
                } else {
                    float(data + offset)
                }
            };
            Some(Kind {
                hash: word(at)?,
                rain: level(DATA_RAIN)?,
                second: level(DATA_SECOND)?,
            })
        })
        .collect()
}

/// The name aliases the game has, of the image at `base` with `table`.
fn aliases(base: usize, table: &Weather) -> Vec<(u32, u32)> {
    let count = word(base + table.alias_count)
        .unwrap_or(0)
        .min(MOST_ALIASES);
    let Some(pairs) = held(base + table.aliases).filter(|&pairs| pairs != 0) else {
        return Vec::new();
    };
    (0..count)
        .filter_map(|index| {
            let at = pairs + usize::try_from(index).ok()? * 8;
            Some((word(at)?, word(at + 4)?))
        })
        .collect()
}

/// Each meter second once the game has its weather types: the types told
/// once, everything asked written, and the weather told.
fn speak(_frames: u64, _long: bool) {
    let base = BASE.load(Ordering::Acquire);
    let Some(table) = TABLE.get().filter(|_| base != 0) else {
        return;
    };
    let Some(kinds) = kinds(base, table) else {
        return;
    };
    if !TOLD.swap(true, Ordering::Relaxed) {
        let listed: Vec<String> = kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| {
                format!(
                    "{index} {:#010x}{} rain {:.2} second {:.2}",
                    kind.hash,
                    name_of(kind.hash).map_or_else(String::new, |name| format!(" {name}")),
                    kind.rain,
                    kind.second
                )
            })
            .collect();
        tracing::info!(target: "host", types = %listed.join("; "), "the game's weather types (RAVANA_WEATHER)");
    }
    if let Some(asked) = WEATHER.get().and_then(asked_of) {
        let index = index_of(asked, &kinds, &aliases(base, table))
            .and_then(|index| i32::try_from(index).ok());
        match index {
            Some(index) => {
                let _ = ravana_sys::safe::write(base + table.forced, &index.to_le_bytes());
            }
            None => {
                if !MISSING_SAID.swap(true, Ordering::Relaxed) {
                    tracing::warn!(target: "host", asked = WEATHER.get().unwrap_or(""), names = %NAMES.join(", "), "the game has no such weather type; its weather is its own (RAVANA_WEATHER)");
                }
            }
        }
    }
    if let Some(level) = WETNESS.get().and_then(level_of) {
        for offset in [table.wetness_override, table.puddles_override] {
            let _ = ravana_sys::safe::write(base + offset, &level.to_le_bytes());
        }
    }
    if let Some(level) = RAIN.get().and_then(level_of) {
        let _ = ravana_sys::safe::write(base + table.rain_override, &level.to_le_bytes());
    }
    tell(base, table);
}

/// The weather's line: the previous and next types and the blend, the
/// forced type, rain, wetness, puddles and dust, and the rain override.
fn tell(base: usize, table: &Weather) {
    let at = |offset: usize| float(base + offset).unwrap_or(f32::NAN);
    let index = |offset: usize| word(base + offset).map_or(-1, u32::cast_signed);
    tracing::info!(
        target: "host",
        previous = index(table.previous),
        next = index(table.previous + 4),
        blend = format_args!("{:.2}", at(table.previous + 8)),
        forced = index(table.forced),
        rain = format_args!("{:.2}", at(table.rain)),
        wetness = format_args!("{:.2}", at(table.wetness)),
        puddles = format_args!("{:.2}", at(table.puddles)),
        dust = format_args!("{:.2}", at(table.dust)),
        rain_override = format_args!("{:.2}", at(table.rain_override)),
        "the weather, a second (RAVANA_WEATHER, RAVANA_WETNESS, RAVANA_RAIN)"
    );
}

/// Follows the weather asked for in the image at `base` whose executable
/// hashes to `build`, when any of the three switches is set: the code
/// checked first and nothing written where it differs. Called before the
/// game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if WEATHER.get().is_none() && WETNESS.get().is_none() && RAIN.get().is_none() {
        return;
    }
    let Some(table) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.weather)
    else {
        tracing::info!(target: "host", "this build is unknown to Ravana; its weather is its own (RAVANA_WEATHER)");
        return;
    };
    if let Some(offset) = table.verify(base, patch::holds) {
        tracing::warn!(target: "host", offset = format_args!("{offset:#x}"), "the game's weather manager differs from the known build's; its weather is its own");
        return;
    }
    let _ = TABLE.set(table);
    BASE.store(base, Ordering::Release);
    ravana_graphics::output::meter::add_speaker(speak);
    tracing::info!(
        target: "host",
        weather = WEATHER.get().unwrap_or("the game's"),
        wetness = WETNESS.get().unwrap_or("the game's"),
        rain = RAIN.get().unwrap_or("the game's"),
        "the weather asked for is held once the game has its weather types (RAVANA_WEATHER, RAVANA_WETNESS, RAVANA_RAIN)"
    );
}

#[cfg(test)]
mod tests {
    use super::{Asked, Kind, NAMES, asked_of, index_of, level_of, name_hash, name_of};

    /// A type of hash `hash` and rain `rain`.
    const fn kind(hash: u32, rain: f32) -> Kind {
        Kind {
            hash,
            rain,
            second: 0.0,
        }
    }

    /// Names hash as the game's do, in any case: the hash of its thunder
    /// type is in its code.
    #[test]
    fn names_hash_as_the_game_hashes_them() {
        assert_eq!(name_hash("thunder"), 0xB677_829F);
        assert_eq!(name_hash("THUNDER"), 0xB677_829F);
        assert_ne!(name_hash("rain"), name_hash("clear"));
    }

    /// The names offered hash to the game's types of those names, as its
    /// list in build 1.0.2.1 shows them, each to a type of its own, and
    /// a type is told by its name.
    #[test]
    fn the_names_offered_are_the_games() {
        assert_eq!(name_hash("sunny"), 0x614A_1F91);
        assert_eq!(name_hash("hail"), 0x75A9_E268);
        assert_eq!(name_hash("sandstorm"), 0xB17F_6111);
        let mut hashes: Vec<u32> = NAMES.iter().map(|name| name_hash(name)).collect();
        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), NAMES.len());
        assert_eq!(name_of(0x614A_1F91), Some("sunny"));
        assert_eq!(name_of(0x1234_5678), None);
    }

    /// The switches read as a name, a hash or the wettest, and as levels
    /// from 0 to at most 1; a level below 0 and anything else ask nothing.
    #[test]
    fn the_switches_read_what_they_ask() {
        assert_eq!(asked_of("wettest"), Some(Asked::Wettest));
        assert_eq!(asked_of(" 0xb677829f "), Some(Asked::Hash(0xB677_829F)));
        assert_eq!(asked_of("Thunder"), Some(Asked::Hash(0xB677_829F)));
        assert_eq!(asked_of(""), None);
        assert_eq!(asked_of("0xzz"), None);
        assert_eq!(level_of("1"), Some(1.0));
        assert_eq!(level_of(" 0.5 "), Some(0.5));
        assert_eq!(level_of("2"), Some(1.0));
        assert_eq!(level_of("-1"), None);
        assert_eq!(level_of("wet"), None);
    }

    /// A hash goes through every alias in order before the types are
    /// looked at, as the game's lookup goes, so aliases chain; the wettest
    /// is the first with the most rain, a level that is no number left
    /// out; a type the game lacks is none.
    #[test]
    fn types_are_found_as_the_game_finds_them() {
        let kinds = [
            kind(0x10, 0.0),
            kind(0x20, 0.8),
            kind(0x30, 0.8),
            kind(0x40, f32::NAN),
        ];
        let aliases = [(0x99, 0x30), (0x30, 0x20)];
        assert_eq!(index_of(Asked::Hash(0x10), &kinds, &aliases), Some(0));
        assert_eq!(index_of(Asked::Hash(0x99), &kinds, &aliases), Some(1));
        assert_eq!(index_of(Asked::Hash(0x30), &kinds, &[]), Some(2));
        assert_eq!(index_of(Asked::Wettest, &kinds, &aliases), Some(1));
        assert_eq!(index_of(Asked::Hash(0x77), &kinds, &aliases), None);
        assert_eq!(index_of(Asked::Wettest, &[], &[]), None);
    }
}
