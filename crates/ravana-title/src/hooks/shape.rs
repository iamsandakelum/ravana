//! The game's globals that tell the shape it draws for: the screen size
//! its frame resets write, the view class its cameras and culling read and
//! the getter they read it through, the aspect of its interface targets
//! and the class a second rule picks from those targets' size, the output
//! size of its device settings and its interface targets' size, and its
//! pillarbox, which brings a wider picture back to 16:9.

/// The shape globals of one build, as offsets from the image's base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapeGlobals {
    /// The screen size the frame resets write: its width and then its
    /// height, four-byte integers side by side.
    pub screen: usize,
    /// The view class, a float: 16/9 for any screen wider than 3:2 and
    /// 4/3 for any other, as the stock rule picks it.
    pub class: usize,
    /// The view class's getter, a function that takes nothing and gives
    /// the class in `xmm0`, as every camera reads it.
    pub getter: usize,
    /// The interface targets' width over their height, a float.
    pub interface_aspect: usize,
    /// The class the second rule picks from the interface targets' size,
    /// a float.
    pub interface_class: usize,
    /// The output size of its device settings: its width and then its
    /// height, four-byte integers side by side.
    pub output: usize,
    /// The interface targets' size, likewise.
    pub targets: usize,
    /// Whether the pillarbox is on, a byte.
    pub pillarbox: usize,
    /// The pillarbox's bars, two floats: the first, which a cutscene's
    /// letterbox sets, then the share of the width each side gives up.
    pub bars: usize,
}

/// Build 1.0.2.1's.
pub(super) const SHAPE_GLOBALS_1_0_2_1: ShapeGlobals = ShapeGlobals {
    screen: 0x92D_7924,
    class: 0x6C3_2270,
    getter: 0x73_C0D0,
    interface_aspect: 0xA94_3960,
    interface_class: 0x801_3340,
    output: 0xA94_38CC,
    targets: 0x75E_6FE0,
    pillarbox: 0x98C_16D5,
    bars: 0x98C_16D8,
};

#[cfg(test)]
mod tests {
    use super::SHAPE_GLOBALS_1_0_2_1;

    /// The start of build 1.0.2.1's data, as an offset from the image's
    /// base.
    const DATA_START: usize = 0x67E_2000;

    /// Every global lies in the data, none over another, the sizes' two
    /// sides and the bars taking eight bytes and the pillarbox one; the
    /// getter lies in the code before them.
    #[test]
    fn the_shape_globals_lie_in_the_data() {
        let globals = SHAPE_GLOBALS_1_0_2_1;
        assert!(globals.getter < DATA_START);
        let mut starts = [
            (globals.screen, 8),
            (globals.class, 4),
            (globals.interface_aspect, 4),
            (globals.interface_class, 4),
            (globals.output, 8),
            (globals.targets, 8),
            (globals.pillarbox, 1),
            (globals.bars, 8),
        ];
        starts.sort_unstable();
        assert!(starts.iter().all(|&(at, _)| at >= DATA_START));
        for pair in starts.windows(2) {
            assert!(pair[0].0 + pair[0].1 <= pair[1].0, "{pair:?}");
        }
    }
}
