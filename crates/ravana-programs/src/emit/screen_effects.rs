//! The screen effects a player may leave out of the game's picture: the
//! vignette, the depth of field, the heat haze and the dark edges, each
//! left out where its switch is `0`. The programs that draw each are
//! listed by the length and FNV-1a 64 hash of their code, with the words
//! of code leaving it out changes. A program the table lists for an effect
//! left out has those words changed before it is readied, but only where
//! every word to change holds the console's word the table gives; else it
//! is translated as the console has it, which its translation notes. The
//! cache keeps a translation with effects left out apart from the plain
//! one, by the effects left out its program draws, so leaving one out
//! translates again only the programs that draw it.

use std::fmt;

use crate::emit::named::{Word, fnv1a64, put_word, word_at};
use crate::native;

mod table;

#[cfg(test)]
mod tests;

/// A set of screen effects, one bit each.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ScreenEffects(u8);

impl ScreenEffects {
    /// No effect.
    pub const NONE: Self = Self(0);
    /// The darkening of the picture's corners.
    pub const VIGNETTE: Self = Self(1);
    /// The blur of what lies out of the camera's focus.
    pub const DEPTH_OF_FIELD: Self = Self(2);
    /// The shimmer of the air over hot ground and exhausts.
    pub const HEAT_HAZE: Self = Self(4);
    /// The darkening of the picture's edges.
    pub const DARK_EDGES: Self = Self(8);
    /// Every effect.
    pub const ALL: Self = Self(15);

    /// Each effect with the switch that leaves it out and its name.
    pub const EACH: [(Self, &'static str, &'static str); 4] = [
        (Self::VIGNETTE, "RAVANA_VIGNETTE", "vignette"),
        (
            Self::DEPTH_OF_FIELD,
            "RAVANA_DEPTH_OF_FIELD",
            "depth of field",
        ),
        (Self::HEAT_HAZE, "RAVANA_HEAT_HAZE", "heat haze"),
        (Self::DARK_EDGES, "RAVANA_DARK_EDGES", "dark edges"),
    ];

    /// The effects `read` gives the switches of as left out: each whose
    /// switch's text is `0`, spaces around it ignored.
    pub fn left_out(read: impl Fn(&str) -> Option<String>) -> Self {
        Self::EACH
            .iter()
            .filter(|(_, switch, _)| read(switch).as_deref().map(str::trim) == Some("0"))
            .fold(Self::NONE, |out, &(effect, _, _)| out.union(effect))
    }

    /// Whether `name` is an effect's switch.
    pub fn switch(name: &str) -> bool {
        Self::EACH.iter().any(|&(_, switch, _)| switch == name)
    }

    /// The set of `bits`; none where a bit names no effect.
    pub const fn of_bits(bits: u8) -> Option<Self> {
        if bits & !Self::ALL.0 == 0 {
            Some(Self(bits))
        } else {
            None
        }
    }

    /// Its bits.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Whether it holds no effect.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether it holds every effect of `effects`.
    pub const fn contains(self, effects: Self) -> bool {
        self.0 & effects.0 == effects.0
    }

    /// The effects of this set and of `effects`.
    #[must_use]
    pub const fn union(self, effects: Self) -> Self {
        Self(self.0 | effects.0)
    }

    /// The effects of this set that `effects` holds too.
    #[must_use]
    pub const fn intersection(self, effects: Self) -> Self {
        Self(self.0 & effects.0)
    }
}

/// The effects' names, a comma between two; `none` for no effect.
impl fmt::Display for ScreenEffects {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return out.write_str("none");
        }
        let names: Vec<&str> = Self::EACH
            .iter()
            .filter(|&&(effect, _, _)| self.contains(effect))
            .map(|&(_, _, name)| name)
            .collect();
        out.write_str(&names.join(", "))
    }
}

/// What leaving screen effects out did to a program the table lists as
/// drawing one of those left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectsLeftOut {
    /// Its code was changed: it draws none of these.
    Changed(ScreenEffects),
    /// A word to change was not the word the table gives: its code is the
    /// console's, and it draws these still.
    Kept(ScreenEffects),
}

/// A program the table lists: the effect it draws, the length and FNV-1a
/// 64 hash of its code, and the words leaving the effect out changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Listed {
    /// The effect.
    pub(crate) effect: ScreenEffects,
    /// The code's bytes.
    pub(crate) length: usize,
    /// The code's FNV-1a 64 hash.
    pub(crate) hash: u64,
    /// The words changed.
    pub(crate) words: &'static [Word],
}

/// The entries of `listed` for the program whose code is `code`: those of
/// its length and hash, the hash worked out only where an entry is of its
/// length.
fn entries<'a>(listed: &'a [Listed], code: &[u8]) -> impl Iterator<Item = &'a Listed> {
    let length = code.len();
    let hash = listed
        .iter()
        .any(|entry| entry.length == length)
        .then(|| fnv1a64(code));
    listed
        .iter()
        .filter(move |entry| entry.length == length && Some(entry.hash) == hash)
}

/// The effects `listed` lists the program whose code is `code` as drawing.
pub(crate) fn drawn_in(listed: &[Listed], code: &[u8]) -> ScreenEffects {
    entries(listed, code).fold(ScreenEffects::NONE, |drawn, entry| {
        drawn.union(entry.effect)
    })
}

/// The effects the table lists the program whose code is `code` as
/// drawing.
pub fn drawn(code: &[u8]) -> ScreenEffects {
    drawn_in(&table::LISTED, code)
}

/// The effects of `out` the program a translation of the container `data`
/// takes draws, as `listed` lists them; none where `out` is empty or the
/// container holds no such program.
pub(crate) fn left_out_of(data: &[u8], out: ScreenEffects, listed: &[Listed]) -> ScreenEffects {
    if out.is_empty() {
        return ScreenEffects::NONE;
    }
    crate::emit::translate::translated_program(data).map_or(ScreenEffects::NONE, |program| {
        drawn_in(listed, &program.code).intersection(out)
    })
}

/// The effects of `out` the program a translation of the container `data`
/// takes draws, as the table lists them: those its translation leaves
/// out, by which the cache keeps it.
pub fn left_out_by(data: &[u8], out: ScreenEffects) -> ScreenEffects {
    left_out_of(data, out, &table::LISTED)
}

/// Leaves the effects of `out` that `listed` lists `program` as drawing out
/// of its code: every word their entries change put in where every one
/// holds the word they give, else none; what was done, none where it draws
/// none of them, its code not hashed where `out` is empty.
pub(crate) fn leave_out_in(
    listed: &[Listed],
    program: &mut native::Program,
    out: ScreenEffects,
) -> Option<EffectsLeftOut> {
    if out.is_empty() {
        return None;
    }
    let chosen: Vec<&Listed> = entries(listed, &program.code)
        .filter(|entry| out.contains(entry.effect))
        .collect();
    let asked = chosen.iter().fold(ScreenEffects::NONE, |asked, entry| {
        asked.union(entry.effect)
    });
    if asked.is_empty() {
        return None;
    }
    let words = || chosen.iter().flat_map(|entry| entry.words);
    if !words().all(|word| word_at(&program.code, word.at) == Some(word.expected)) {
        return Some(EffectsLeftOut::Kept(asked));
    }
    for word in words() {
        put_word(&mut program.code, word.at, word.put);
    }
    Some(EffectsLeftOut::Changed(asked))
}

/// Leaves the effects of `out` the table lists `program` as drawing out of
/// its code, as [`leave_out_in`] does; what was done, none where it draws
/// none of them.
pub fn leave_out(program: &mut native::Program, out: ScreenEffects) -> Option<EffectsLeftOut> {
    leave_out_in(&table::LISTED, program, out)
}
