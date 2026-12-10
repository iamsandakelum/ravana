//! The pad in use for F2. Once a second this reads the input crate's pad,
//! its model and whether it is wireless, or the keyboard and mouse while
//! they are in use, and hands it to the panels.

use ravana_graphics::output::overlay::{Pad, pad_told};
use ravana_input::device::{self, Device, Model};

/// Adds the once-a-second report of the pad in use.
pub(crate) fn install() {
    ravana_graphics::output::meter::add_speaker(speak);
}

/// Hands the panels the pad in use: the keyboard and mouse while they are,
/// else the input crate's pad and whether it is wireless; nothing while no
/// pad is known.
fn speak(_frames: u64, _long: bool) {
    if device::current() == Device::Keyboard {
        pad_told(Pad::Keyboard, false);
        return;
    }
    if let Some(pad) = device::gamepad() {
        pad_told(shown(pad.model), pad.wireless);
    }
}

/// The panels' name for a pad of `model`.
const fn shown(model: Model) -> Pad {
    match model {
        Model::Xbox => Pad::Xbox,
        Model::DualShock4 => Pad::DualShock4,
        Model::DualSense => Pad::DualSense,
    }
}
