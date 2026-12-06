//! What an upscaling comes to without the library: the DLSS mode a render
//! size within an output calls for, the states the game names its
//! textures in as the PC's states, and the frame's constants made from
//! the camera the game's dispatch describes, spec 09 3.23, 3.24 and
//! 3.26.3.

use ravana_core::graphics::DlssMode;

use super::abi;

/// The modes tried for a render size, the largest scene first.
pub const TRIED: [u32; 6] = [
    abi::MODE_DLAA,
    abi::MODE_ULTRA_QUALITY,
    abi::MODE_QUALITY,
    abi::MODE_BALANCED,
    abi::MODE_PERFORMANCE,
    abi::MODE_ULTRA_PERFORMANCE,
];

/// The library's number of `mode`.
pub const fn dlss_value(mode: DlssMode) -> u32 {
    match mode {
        DlssMode::Dlaa => abi::MODE_DLAA,
        DlssMode::Quality => abi::MODE_QUALITY,
        DlssMode::Balanced => abi::MODE_BALANCED,
        DlssMode::Performance => abi::MODE_PERFORMANCE,
        DlssMode::UltraPerformance => abi::MODE_ULTRA_PERFORMANCE,
    }
}

/// The name of the library's mode `value`, for the log.
pub const fn mode_name(value: u32) -> &'static str {
    match value {
        abi::MODE_DLAA => "DLAA",
        abi::MODE_ULTRA_QUALITY => "Ultra Quality",
        abi::MODE_QUALITY => "Quality",
        abi::MODE_BALANCED => "Balanced",
        abi::MODE_PERFORMANCE => "Performance",
        abi::MODE_ULTRA_PERFORMANCE => "Ultra Performance",
        _ => "none",
    }
}

/// The models `RAVANA_DLSS_PRESET` may name, each with the library's
/// number for it.
const MODELS: [(&str, u32); 8] = [
    ("", 0),
    ("default", 0),
    ("e", 5),
    ("f", 6),
    ("j", 10),
    ("k", 11),
    ("l", 12),
    ("m", 13),
];

/// The model `RAVANA_DLSS_PRESET` names, by the library's number: none
/// for a name it does not know.
pub fn preset_value(name: &str) -> Option<u32> {
    let name = name.trim().to_ascii_lowercase();
    MODELS
        .iter()
        .find(|(model, _)| *model == name)
        .map(|&(_, value)| value)
}

/// The share of the output NVIDIA publishes for each mode, as a fraction.
const SHARES: [(u32, u32, u32); 6] = [
    (abi::MODE_DLAA, 1, 1),
    (abi::MODE_ULTRA_QUALITY, 77, 100),
    (abi::MODE_QUALITY, 2, 3),
    (abi::MODE_BALANCED, 58, 100),
    (abi::MODE_PERFORMANCE, 1, 2),
    (abi::MODE_ULTRA_PERFORMANCE, 1, 3),
];

/// The share of the output's area NVIDIA publishes for `mode` to render,
/// as a numerator and denominator: each side's share squared; none for a
/// mode it does not know.
pub fn area_share(mode: u32) -> Option<(u64, u64)> {
    let &(_, times, over) = SHARES.iter().find(|share| share.0 == mode)?;
    Some((u64::from(times * times), u64::from(over * over)))
}

/// The render size NVIDIA publishes for `mode` at `output`, each side
/// its share of the output rounded up.
pub fn published_size(mode: u32, output: [u32; 2]) -> Option<[u32; 2]> {
    let &(_, times, over) = SHARES.iter().find(|share| share.0 == mode)?;
    Some(output.map(|side| (side * times).div_ceil(over)))
}

/// Of the modes whose size for the output, as `size_of` answers, holds
/// `render` and fits `output`, the one with the smallest scene: DLSS makes
/// its feature at that size and takes the game's smaller render as a part
/// of it. None for an empty render or one past the output.
pub fn mode_among(
    render: [u32; 2],
    output: [u32; 2],
    size_of: &dyn Fn(u32) -> Option<[u32; 2]>,
) -> Option<u32> {
    let fits = render[0] > 0 && render[1] > 0 && render[0] <= output[0] && render[1] <= output[1];
    if !fits {
        return None;
    }
    let mut best: Option<(u64, u32)> = None;
    for mode in TRIED {
        let Some([width, height]) = size_of(mode) else {
            continue;
        };
        let holds = width >= render[0] && height >= render[1];
        let inside = width <= output[0] && height <= output[1];
        let area = u64::from(width) * u64::from(height);
        if holds && inside && best.is_none_or(|(least, _)| area < least) {
            best = Some((area, mode));
        }
    }
    best.map(|(_, mode)| mode)
}

/// [`mode_among`] the library's sizes, then, where they hold no mode,
/// among the published ones: a driver's DLSS override answered no size for
/// any mode on one card and Ultra Performance's for every mode on another,
/// which refused every upscaling and left the picture black.
pub fn mode_for(
    render: [u32; 2],
    output: [u32; 2],
    library: &dyn Fn(u32) -> Option<[u32; 2]>,
) -> Option<u32> {
    mode_among(render, output, library)
        .or_else(|| mode_among(render, output, &|mode| published_size(mode, output)))
}

/// The FidelityFX upscale flag of high dynamic range colour.
pub const HDR: u32 = 1;

/// The flag of motion vectors at the output's size.
pub const DISPLAY_MOTION: u32 = 1 << 1;

/// The flag of motion vectors that cancel the jitter.
pub const JITTER_CANCELLED: u32 = 1 << 2;

/// The flag of depth that is 1 near and 0 far.
pub const INVERTED_DEPTH: u32 = 1 << 3;

/// The flag of a far plane at infinity.
pub const INFINITE_DEPTH: u32 = 1 << 4;

/// The value Streamline's constants give motion vectors that are not
/// valid: the largest float, the header's own.
pub const INVALID_MOTION: f32 = f32::MAX;

/// The flag of an exposure the upscaler works out itself.
pub const OWN_EXPOSURE: u32 = 1 << 5;

/// The FidelityFX resource states, each with the PC state it means.
const STATES: [(u32, u32); 10] = [
    (0x1, 0),
    (0x80, 0),
    (0x2, 0x8),
    (0x4, 0x40),
    (0x8, 0x80),
    (0xC, 0xC0),
    (0x10, 0x800),
    (0x20, 0x400),
    (0x100, 0x4),
    (0x200, 0x10),
];

/// The PC state a FidelityFX resource state means: none for those a
/// texture DLSS reads cannot be in.
pub fn meant_state(state: u32) -> Option<u32> {
    STATES
        .iter()
        .find(|pair| pair.0 == state)
        .map(|pair| pair.1)
}

/// The PC state DLSS reads an input in: the one the game names, or the
/// shader-resource states where it names a copy's, the common state or
/// one with no PC meaning.
pub fn read_state(state: u32) -> u32 {
    meant_state(state)
        .filter(|pc| ![0, 0x400, 0x800].contains(pc))
        .unwrap_or(0xC0)
}

/// The PC state DLSS writes the output in: unordered access, whatever the
/// game names.
pub const fn write_state(_state: u32) -> u32 {
    0x8
}

/// What a dispatch says of the camera and of how to read its inputs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// The jitter of the scene's samples, in render pixels.
    pub jitter: [f32; 2],
    /// What turns the motion vectors into render pixels.
    pub motion: [f32; 2],
    /// The size the scene is drawn at.
    pub render: [u32; 2],
    /// The size it is brought to.
    pub output: [u32; 2],
    /// The near plane's distance, as the game names it.
    pub near: f32,
    /// The far plane's distance, as the game names it.
    pub far: f32,
    /// The vertical field of view, in radians.
    pub fov_y: f32,
    /// Whether the history starts again.
    pub reset: bool,
    /// The context's creation flags.
    pub flags: u32,
}

impl View {
    /// Whether depth is 1 near and 0 far.
    pub const fn inverted(&self) -> bool {
        self.flags & INVERTED_DEPTH != 0
    }

    /// The view with its nearer plane as the near one: the game, whose
    /// depth is inverted, names the far plane first, which FidelityFX takes
    /// in either order, while Streamline's constants for frame generation
    /// name them as they are.
    #[must_use]
    pub fn planes_in_order(&self) -> Self {
        let mut view = *self;
        if self.near > self.far && self.far > 0.0 {
            (view.near, view.far) = (self.far, self.near);
        }
        view
    }

    /// The size the motion vectors cover: the output's or the render's.
    pub const fn motion_covers(&self) -> [u32; 2] {
        if self.flags & DISPLAY_MOTION != 0 {
            self.output
        } else {
            self.render
        }
    }

    /// The motion scale the library is given: it multiplies by the size
    /// the vectors cover before DLSS sees it, so the game's scale is
    /// divided by that size first; `by` multiplies each side.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a side of a texture is exact in a float"
    )]
    pub fn motion_scale(&self, by: [f32; 2]) -> [f32; 2] {
        let covers = self.motion_covers();
        [
            self.motion[0] * by[0] / covers[0].max(1) as f32,
            self.motion[1] * by[1] / covers[1].max(1) as f32,
        ]
    }

    /// The frame's constants: the camera stands at the origin looking
    /// down +z with the projection the field of view, aspect and depth
    /// range make, the far plane at infinity where the game's flags say
    /// so, and its motion lies in the motion vectors, so the matrices
    /// between frames stay the identity; the planes as the game names
    /// them; `jitter_by` and `motion_by` multiply each side.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a side of a texture is exact in a float"
    )]
    pub fn constants(&self, jitter_by: [f32; 2], motion_by: [f32; 2]) -> abi::Constants {
        let aspect = self.render[0].max(1) as f32 / self.render[1].max(1) as f32;
        let far = if self.flags & INFINITE_DEPTH == 0 {
            self.far
        } else {
            f32::INFINITY
        };
        let lens = Lens::of(self.near, far, self.fov_y, aspect, self.inverted());
        abi::Constants {
            head: abi::Head::of(abi::KIND_CONSTANTS, 2),
            matrices: [
                lens.map_or(SAME, |lens| lens.matrix()),
                lens.map_or(SAME, |lens| lens.inverse()),
                SAME,
                SAME,
                SAME,
            ],
            offsets: [
                [self.jitter[0] * jitter_by[0], self.jitter[1] * jitter_by[1]],
                self.motion_scale(motion_by),
                [0.0; 2],
            ],
            axes: [[0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            planes: [self.near, self.far, self.fov_y, aspect, INVALID_MOTION],
            switches: [
                abi::flag(self.inverted()),
                abi::YES,
                abi::NO,
                abi::flag(self.reset),
                abi::NO,
                abi::NO,
                abi::flag(self.flags & JITTER_CANCELLED != 0),
            ],
            separation: 40.0,
        }
    }
}

/// The identity, rows as stored.
pub const SAME: abi::Matrix = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// A left-handed perspective projection for row vectors by its four
/// numbers: x and y scaled by the field of view and aspect, depth scaled
/// and shifted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lens {
    /// What x is multiplied by.
    pub wide: f32,
    /// What y is multiplied by.
    pub tall: f32,
    /// What z is multiplied by.
    pub scale: f32,
    /// What is added to z, w being 1.
    pub shift: f32,
}

impl Lens {
    /// The projection with depth 0 at `near` and 1 at `far`, or the other
    /// way for `inverted`; a far plane past 1e30, not finite, or no
    /// farther than the near one lies at infinity. None for inputs that
    /// make no projection.
    pub fn of(near: f32, far: f32, fov_y: f32, aspect: f32, inverted: bool) -> Option<Self> {
        let usable = near > 0.0
            && near.is_finite()
            && fov_y > 0.0
            && fov_y < std::f32::consts::PI
            && aspect > 0.0
            && aspect.is_finite();
        if !usable {
            return None;
        }
        let tall = 1.0 / (fov_y / 2.0).tan();
        let endless = !far.is_finite() || far > 1e30 || far <= near;
        let (scale, shift) = if endless {
            if inverted { (0.0, near) } else { (1.0, -near) }
        } else if inverted {
            (near / (near - far), near * far / (far - near))
        } else {
            (far / (far - near), -near * far / (far - near))
        };
        Some(Self {
            wide: tall / aspect,
            tall,
            scale,
            shift,
        })
    }

    /// The matrix, rows as stored: w takes z.
    pub const fn matrix(&self) -> abi::Matrix {
        [
            [self.wide, 0.0, 0.0, 0.0],
            [0.0, self.tall, 0.0, 0.0],
            [0.0, 0.0, self.scale, 1.0],
            [0.0, 0.0, self.shift, 0.0],
        ]
    }

    /// Its inverse, worked out from the four numbers: x and y divide back,
    /// and z and w trade places through the depth's scale and shift, which
    /// a usable projection never has at 0.
    pub fn inverse(&self) -> abi::Matrix {
        [
            [1.0 / self.wide, 0.0, 0.0, 0.0],
            [0.0, 1.0 / self.tall, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0 / self.shift],
            [0.0, 0.0, 1.0, -self.scale / self.shift],
        ]
    }
}

/// Two multipliers from `"x,y"` (`RAVANA_DLSS_JITTER`, `RAVANA_DLSS_MV`):
/// exactly two finite numbers, else one each way.
pub fn multipliers(text: Option<&str>) -> [f32; 2] {
    let Some(text) = text else {
        return [1.0; 2];
    };
    let numbers: Vec<Option<f32>> = text
        .split(',')
        .map(|part| {
            part.trim()
                .parse::<f32>()
                .ok()
                .filter(|value| value.is_finite())
        })
        .collect();
    match numbers.as_slice() {
        [Some(x), Some(y)] => [*x, *y],
        _ => [1.0; 2],
    }
}
