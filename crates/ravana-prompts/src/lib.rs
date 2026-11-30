//! Button prompts for the keyboard and mouse. The game draws every prompt
//! as an icon of one interface movie, picked by number, and has pictures
//! for the controller only. While the keyboard and mouse are in use the
//! game is handed that movie with each icon redrawn as the keys bound to
//! its controls, in the style of the game's own icons: white faces, the
//! game's black ring, legends at the height of its button letters, and
//! the signs a keyboard prints for Shift, Enter, Backspace, Tab, Caps Lock
//! and the arrows.

pub mod art;
pub mod catalogue;
mod font;
mod hook;
pub mod layout;
pub mod legend;
pub mod mouse;
pub mod outline;
pub mod remap;
pub mod splice;
pub mod symbols;

pub use hook::install;
