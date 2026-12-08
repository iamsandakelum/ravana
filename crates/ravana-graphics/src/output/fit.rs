//! Where a picture goes on the screen: scaled to fit, centred, the rest
//! of the screen black (spec 04 3.11.5); and where a plane of another
//! shape goes over it: at its own shape, centred in the picture's place.

/// A rectangle of the screen, in pixels from its top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// Pixels from the screen's left edge.
    pub left: u32,
    /// Pixels from the screen's top edge.
    pub top: u32,
    /// Its width.
    pub width: u32,
    /// Its height.
    pub height: u32,
}

/// A picture of `picture` (width, height) fitted into a screen of
/// `screen`: the largest size of the picture's shape the screen holds,
/// each side rounded and kept within 1 and the screen's, centred; a
/// picture with a side of 0 takes the whole screen.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a fitted side lies between 1 and the screen's side, a u32"
)]
pub fn fit(picture: (u32, u32), screen: (u32, u32)) -> Place {
    let (width, height) = picture;
    let (across, down) = screen;
    if width == 0 || height == 0 {
        return Place {
            left: 0,
            top: 0,
            width: across,
            height: down,
        };
    }
    let scale = (f64::from(across) / f64::from(width)).min(f64::from(down) / f64::from(height));
    let side =
        |length: u32, room: u32| ((f64::from(length) * scale).round() as u32).clamp(1, room.max(1));
    let (fitted_width, fitted_height) = (side(width, across), side(height, down));
    Place {
        left: across.saturating_sub(fitted_width) / 2,
        top: down.saturating_sub(fitted_height) / 2,
        width: fitted_width,
        height: fitted_height,
    }
}

/// The thousandths of each side of the picture's place a plane's own
/// place must cover for the plane to take the picture's place instead:
/// all but one per cent, so shapes only rounded apart show as before.
const SAME_SHAPE: u64 = 990;

/// Where a plane of `size` (width, height) goes over a picture shown at
/// `place`: at its own shape, the largest `place` holds, centred in it;
/// `place` itself where that place covers all but one per cent of its
/// width and of its height, as a plane of the picture's shape does at any
/// size, or where a side of the plane is 0.
pub fn within(size: (u32, u32), place: Place) -> Place {
    let own = fit(size, (place.width, place.height));
    let covers = |part: u32, whole: u32| u64::from(part) * 1000 >= u64::from(whole) * SAME_SHAPE;
    if covers(own.width, place.width) && covers(own.height, place.height) {
        return place;
    }
    Place {
        left: place.left + own.left,
        top: place.top + own.top,
        width: own.width,
        height: own.height,
    }
}

/// Whether a picture of `picture` shown at `place` on a screen of `screen`
/// is shown whole: the place is the picture's own size at the corner and
/// the picture is the screen's size, so it is copied as it is.
pub fn whole(picture: (u32, u32), screen: (u32, u32), place: Place) -> bool {
    picture == screen
        && place
            == Place {
                left: 0,
                top: 0,
                width: picture.0,
                height: picture.1,
            }
}
