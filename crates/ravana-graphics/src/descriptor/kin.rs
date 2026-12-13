//! What a slot rewritten with a texture view that cannot be made yet goes
//! on showing, spec 05 3.12: the view it showed, while the new one is of
//! the same placed texture, or with `RAVANA_KEEP_SHOWN` at 1 (the default)
//! of a texture of the same description placed elsewhere or the same
//! format and shape in another size, as a title streams a texture with
//! more or fewer levels; at 2 any view of the same dimension; at 0 none.
//! `RAVANA_KEEP_VIEWS=0` keeps nothing: the slot reads the null until the
//! new view is made. A slot rewritten with a view of a streamed texture,
//! one the card levels hold under a token, keeps what it showed only where
//! that was the same texture at another residency, unless
//! `RAVANA_KEEP_SAME_TEXTURE=0`: the game's pool hands the slot it freed
//! last to the next texture it makes, often one of the same description.

use ravana_core::switches::{Flag, Number, Rule};

use super::view::TitleView;

/// Whether a rewritten slot may keep what it showed: `RAVANA_KEEP_VIEWS`,
/// on unless 0.
static KEEP_VIEWS: Flag = Flag::new("RAVANA_KEEP_VIEWS", Rule::OnUnlessZero);

/// How far a rewritten slot keeps what it showed: `RAVANA_KEEP_SHOWN`,
/// 1 unless set.
static KEEP_SHOWN: Number = Number::new("RAVANA_KEEP_SHOWN");

/// Whether a slot rewritten with a streamed texture's view keeps only the
/// same texture's picture: `RAVANA_KEEP_SAME_TEXTURE`, on unless 0.
static KEEP_SAME_TEXTURE: Flag = Flag::new("RAVANA_KEEP_SAME_TEXTURE", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What a test on this thread takes `RAVANA_KEEP_SAME_TEXTURE` to say,
    /// none for the switch.
    pub(crate) static SAME_TESTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether a slot rewritten with a streamed texture's view keeps what it
/// showed only where that was the same texture at another residency, as
/// `RAVANA_KEEP_SAME_TEXTURE` says, or a test on this thread.
pub fn same_texture_only() -> bool {
    #[cfg(test)]
    if let Some(tested) = SAME_TESTED.get() {
        return tested;
    }
    KEEP_SAME_TEXTURE.on()
}

/// The dimension word of a resource description that is a buffer's.
const BUFFER: u32 = 1;

/// What the texture view a slot is rewritten with has to do with the one
/// it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kin {
    /// A view of the same placed texture.
    Same,
    /// A texture of the same description placed elsewhere.
    Moved,
    /// One of the same format, dimension and shape in another size.
    Sized,
    /// A view of the same dimension, of another texture.
    Other,
    /// A view no shader reading the one can read.
    Unlike,
}

impl Kin {
    /// Whether the slot goes on showing what it shows at keeping `keep`.
    pub const fn kept(self, keep: i64) -> bool {
        match self {
            Self::Same => true,
            Self::Moved | Self::Sized => keep >= 1,
            Self::Other => keep >= 2,
            Self::Unlike => false,
        }
    }
}

/// The [`Kin`] of the view `old`, which a slot shows, and `new`: placed
/// textures by their descriptions, words 2 to 12 of the resource's alike
/// and the view's address too for the same texture, those alike for one
/// placed elsewhere, the view's format, the dimension and the shape's
/// width to height for one in another size; other views by the view's
/// dimension alone.
pub fn kin(old: &TitleView, new: &TitleView) -> Kin {
    if let (
        TitleView::Placed {
            unordered: false,
            resource: was,
            view: shown,
        },
        TitleView::Placed {
            unordered: false,
            resource: now,
            view: asked,
        },
    ) = (old, new)
    {
        if was[0] == BUFFER || now[0] == BUFFER || shown[1] != asked[1] {
            return Kin::Unlike;
        }
        if was[0] == now[0] && was[2..13] == now[2..13] {
            return if shown[10..12] == asked[10..12] {
                Kin::Same
            } else {
                Kin::Moved
            };
        }
        let (wide, high) = (
            [was[4], now[4]].map(u64::from),
            [was[6], now[6]].map(u64::from),
        );
        return if shown[0] == asked[0] && was[0] == now[0] && wide[0] * high[1] == wide[1] * high[0]
        {
            Kin::Sized
        } else {
            Kin::Other
        };
    }
    match (dimension(old), dimension(new)) {
        (Some(was), Some(now)) if was == now => Kin::Other,
        _ => Kin::Unlike,
    }
}

/// The view dimension word of a texture view `view` described, placed or
/// of a resource object; none for a buffer's, another view or none
/// described.
fn dimension(view: &TitleView) -> Option<u32> {
    match view {
        TitleView::Placed {
            unordered: false,
            resource,
            view,
        } if resource[0] != BUFFER => Some(view[1]),
        TitleView::Resource {
            description: Some(description),
            ..
        } if description[1] != BUFFER => Some(description[1]),
        _ => None,
    }
}

/// Whether a slot that shows `old` and is rewritten with `new`, which
/// cannot be made yet, goes on showing `old` until `new` is made.
pub fn keeps(old: &TitleView, new: &TitleView) -> bool {
    KEEP_VIEWS.on() && kin(old, new).kept(KEEP_SHOWN.or(1))
}

#[cfg(test)]
mod tests;
