//! Button prompts for the keyboard and mouse. The game draws every prompt
//! as an icon of one interface movie, picked by number, and has pictures
//! for the controller only. While the keyboard and mouse are in use the
//! game is handed that movie with pictures of keys added, in the style of
//! the game's own icons: white faces, the game's black ring, legends at
//! the height of its button letters, and the signs a keyboard prints for
//! Shift, Enter, Backspace, Tab, Caps Lock and the arrows. Each prompt
//! shows the key of the game's own action it is for, when the game says
//! which of its inputs that is, and the key of its button otherwise. While
//! a PlayStation pad is in use the movie's pictures of its buttons are
//! shown instead of the game's, drawn in the same style.

pub mod art;
pub mod catalogue;
mod font;
mod hook;
pub mod layout;
pub mod legend;
pub mod mouse;
pub mod outline;
mod playstation;
pub mod remap;
pub mod splice;
pub mod symbols;
mod trace;

pub use hook::install;
