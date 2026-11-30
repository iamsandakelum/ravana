//! Where the game's frames are shown: the graphics card that draws them and
//! the display they go to, as the presenter finds them.

/// Where the game's frames are shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Screen {
    /// The graphics card's name, such as `NVIDIA GeForce RTX 5070 Laptop GPU`.
    pub card: String,
    /// Windows' name for the display, such as `\\.\DISPLAY1`.
    pub device: String,
    /// The display's name in its EDID; empty when it gives none.
    pub name: String,
    /// The display's width and height, in pixels.
    pub size: (u32, u32),
    /// Its refresh rate in whole hertz; 0 when unknown.
    pub refresh: u32,
}
