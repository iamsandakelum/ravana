//! `xg_xs.dll`, the console's texture layout library: the suggested
//! swizzle mode and the texture computer, both the graphics crate's.

/// The texture layout library's entry points.
pub fn exports() -> Vec<(&'static str, usize)> {
    vec![
        (
            "XGSuggestSwizzleMode",
            ravana_graphics::xg::suggest_swizzle_mode as *const () as usize,
        ),
        (
            "XGCreateTextureComputer",
            ravana_graphics::xg::create_texture_computer as *const () as usize,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use crate::imports;

    /// Both entry points the title imports from `xg_xs.dll` bind to the
    /// graphics crate's.
    #[test]
    fn the_title_finds_both() {
        for name in ["XGSuggestSwizzleMode", "XGCreateTextureComputer"] {
            assert!(imports::ravana("xg_xs.dll", name).is_some(), "{name}");
        }
    }
}
