//! The game's own settings Ravana can set: where each lies in the settings
//! block the settings manager applies, how the block stores it, the values
//! offered, what it changes on screen, the group it is shown in, the value
//! the game gives it on its own as a Series X, and when a change the game is
//! handed while it runs reaches the picture. The ray tracing fields, the
//! output size and the frame rate are left out: Ravana sets those its own
//! ways.
//!
//! The Series X values are those the game wrote into its own settings file
//! on a run as a Series X with nothing of Ravana's in its settings, and,
//! where that file names no value, the value the game's own preset put in
//! its first settings block on a run with none of Ravana's.

/// How a block stores a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Storage {
    /// One byte, 0 or 1.
    Switch,
    /// Four bytes, unsigned.
    Unsigned,
    /// Four bytes, signed.
    Signed,
    /// Four bytes, a float.
    Float,
}

impl Storage {
    /// The bytes a field of this storage takes in the block.
    pub const fn width(self) -> usize {
        match self {
            Self::Switch => 1,
            Self::Unsigned | Self::Signed | Self::Float => 4,
        }
    }

    /// The number the stored `bits` stand for.
    pub fn value(self, bits: u32) -> f64 {
        match self {
            Self::Switch => f64::from(bits & 0xFF),
            Self::Unsigned => f64::from(bits),
            Self::Signed => f64::from(i32::from_le_bytes(bits.to_le_bytes())),
            Self::Float => f64::from(f32::from_bits(bits)),
        }
    }
}

/// When a change the settings manager is handed while the game runs
/// reaches the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    /// At the manager's next update, the same frame.
    Now,
    /// At the frame reset the manager asks for, which makes the renderer's
    /// targets, pools and passes again.
    Reset,
}

/// The group a setting is shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// Shadows of every kind.
    Shadows,
    /// The world's light, fog and the picture's brightness.
    Lighting,
    /// Mirrors and reflections drawn from the picture.
    Reflections,
    /// The water and what it reflects.
    Water,
    /// Texture quality and loading.
    Textures,
    /// How far detail reaches.
    DetailDistances,
    /// Particles, blur, flares and surface effects.
    Effects,
    /// Hair and fur.
    HairAndFur,
    /// People's skin and textures.
    People,
    /// What fits no other group.
    Other,
}

impl Group {
    /// Every group, in the order they are shown.
    pub const ALL: [Self; 10] = [
        Self::Shadows,
        Self::Lighting,
        Self::Reflections,
        Self::Water,
        Self::Textures,
        Self::DetailDistances,
        Self::Effects,
        Self::HairAndFur,
        Self::People,
        Self::Other,
    ];

    /// Its name as shown.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Shadows => "Shadows",
            Self::Lighting => "Lighting",
            Self::Reflections => "Reflections",
            Self::Water => "Water",
            Self::Textures => "Textures",
            Self::DetailDistances => "Detail distances",
            Self::Effects => "Effects",
            Self::HairAndFur => "Hair and fur",
            Self::People => "People",
            Self::Other => "Other",
        }
    }
}

/// A value offered for a setting: its text, and the bits the block holds
/// for it, the low byte alone for a switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    /// Its text, as `RAVANA_GAME_SETTINGS` and `ravana.toml` take it.
    pub text: &'static str,
    /// The bits written.
    pub bits: u32,
}

impl Choice {
    /// A whole number.
    pub const fn whole(text: &'static str, value: u32) -> Self {
        Self { text, bits: value }
    }

    /// A float.
    pub const fn float(text: &'static str, value: f32) -> Self {
        Self {
            text,
            bits: value.to_bits(),
        }
    }
}

/// One of the game's own settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameSetting {
    /// Ravana's name for it, its key in `ravana.toml`'s `[game]`.
    pub key: &'static str,
    /// Its name, in a few words.
    pub label: &'static str,
    /// What it changes on screen, in one line.
    pub about: &'static str,
    /// The group it is shown in.
    pub group: Group,
    /// Its offset in the block.
    pub at: usize,
    /// How the block stores it.
    pub storage: Storage,
    /// When a change made while the game runs reaches the picture.
    pub takes: Takes,
    /// The values offered.
    pub choices: &'static [Choice],
    /// The text of the choice the game gives it on its own as a Series X;
    /// `None` while that is not known.
    pub series_x: Option<&'static str>,
}

impl GameSetting {
    /// The choice `text` names, any case, or whose number it is.
    pub fn choice(&self, text: &str) -> Option<Choice> {
        let text = text.trim();
        if let Some(choice) = self
            .choices
            .iter()
            .find(|choice| choice.text.eq_ignore_ascii_case(text))
        {
            return Some(*choice);
        }
        let number = text.parse::<f64>().ok()?;
        self.choices
            .iter()
            .find(|choice| (self.storage.value(choice.bits) - number).abs() < 1e-4)
            .copied()
    }

    /// The choice the game gives it on its own as a Series X, when known.
    pub fn default_choice(&self) -> Option<Choice> {
        self.series_x.and_then(|text| self.choice(text))
    }

    /// The text of the stored `bits`: the choice's whose they are, else the
    /// number.
    pub fn text(&self, bits: u32) -> String {
        let bits = if self.storage == Storage::Switch {
            bits & 0xFF
        } else {
            bits
        };
        self.choices
            .iter()
            .find(|choice| choice.bits == bits)
            .map_or_else(
                || self.storage.value(bits).to_string(),
                |choice| choice.text.to_owned(),
            )
    }
}

/// Off and on.
const SWITCH: &[Choice] = &[Choice::whole("off", 0), Choice::whole("on", 1)];

/// The game's quality levels.
const QUALITY: &[Choice] = &[
    Choice::whole("low", 0),
    Choice::whole("medium", 1),
    Choice::whole("high", 2),
    Choice::whole("ultra", 3),
];

/// The quality levels with max, the level past ultra the game's own
/// preset gives some settings.
const QUALITY_PAST_ULTRA: &[Choice] = &[
    Choice::whole("low", 0),
    Choice::whole("medium", 1),
    Choice::whole("high", 2),
    Choice::whole("ultra", 3),
    Choice::whole("max", 4),
];

/// Levels 0 to 3 kept as floats.
const LEVELS: &[Choice] = &[
    Choice::float("0", 0.0),
    Choice::float("1", 1.0),
    Choice::float("2", 2.0),
    Choice::float("3", 3.0),
];

/// Distance scales around 1.
const SCALES: &[Choice] = &[
    Choice::float("0.25", 0.25),
    Choice::float("0.5", 0.5),
    Choice::float("0.75", 0.75),
    Choice::float("1", 1.0),
    Choice::float("1.5", 1.5),
    Choice::float("2", 2.0),
    Choice::float("4", 4.0),
];

/// Gamma's steps, 0 to 30.
const GAMMA: &[Choice] = &[
    Choice::whole("0", 0),
    Choice::whole("1", 1),
    Choice::whole("2", 2),
    Choice::whole("3", 3),
    Choice::whole("4", 4),
    Choice::whole("5", 5),
    Choice::whole("6", 6),
    Choice::whole("7", 7),
    Choice::whole("8", 8),
    Choice::whole("9", 9),
    Choice::whole("10", 10),
    Choice::whole("11", 11),
    Choice::whole("12", 12),
    Choice::whole("13", 13),
    Choice::whole("14", 14),
    Choice::whole("15", 15),
    Choice::whole("16", 16),
    Choice::whole("17", 17),
    Choice::whole("18", 18),
    Choice::whole("19", 19),
    Choice::whole("20", 20),
    Choice::whole("21", 21),
    Choice::whole("22", 22),
    Choice::whole("23", 23),
    Choice::whole("24", 24),
    Choice::whole("25", 25),
    Choice::whole("26", 26),
    Choice::whole("27", 27),
    Choice::whole("28", 28),
    Choice::whole("29", 29),
    Choice::whole("30", 30),
];

/// Who a setting is: its key, label, what it changes and its group.
#[derive(Debug, Clone, Copy)]
struct Named {
    /// See [`GameSetting::key`].
    key: &'static str,
    /// See [`GameSetting::label`].
    label: &'static str,
    /// See [`GameSetting::about`].
    about: &'static str,
    /// See [`GameSetting::group`].
    group: Group,
}

/// The setting `key`, with `label` and `about`, in `group`.
const fn named(key: &'static str, label: &'static str, about: &'static str, group: Group) -> Named {
    Named {
        key,
        label,
        about,
        group,
    }
}

/// The setting `named` at `at`, stored as `storage`, taking effect as
/// `takes`, offering `choices`, given `series_x` by the game as a Series X.
const fn setting(
    named: Named,
    (at, storage, takes): (usize, Storage, Takes),
    choices: &'static [Choice],
    series_x: Option<&'static str>,
) -> GameSetting {
    GameSetting {
        key: named.key,
        label: named.label,
        about: named.about,
        group: named.group,
        at,
        storage,
        takes,
        choices,
        series_x,
    }
}

/// A quality level `named` at `at`, taking effect as `takes`.
const fn quality(
    named: Named,
    at: usize,
    takes: Takes,
    series_x: Option<&'static str>,
) -> GameSetting {
    setting(named, (at, Storage::Signed, takes), QUALITY, series_x)
}

/// A switch `named` at `at`, taking effect as `takes`.
const fn switch(
    named: Named,
    at: usize,
    takes: Takes,
    series_x: Option<&'static str>,
) -> GameSetting {
    setting(named, (at, Storage::Switch, takes), SWITCH, series_x)
}

/// A float `named` at `at` offering `choices`, taking effect at once.
const fn float(
    named: Named,
    at: usize,
    choices: &'static [Choice],
    series_x: Option<&'static str>,
) -> GameSetting {
    setting(named, (at, Storage::Float, Takes::Now), choices, series_x)
}

/// A signed whole number `named` at `at` offering `choices`, taking effect
/// as `takes`.
const fn whole(
    named: Named,
    (at, takes): (usize, Takes),
    choices: &'static [Choice],
    series_x: Option<&'static str>,
) -> GameSetting {
    setting(named, (at, Storage::Signed, takes), choices, series_x)
}

/// Build 1.0.2.1's, in the block's order.
pub(crate) const GAME_SETTINGS_1_0_2_1: &[GameSetting] = &[
    setting(
        named(
            "gamma",
            "Gamma",
            "Brightness of the picture's middle tones; 15 is the game's own 2.4.",
            Group::Lighting,
        ),
        (0x490, Storage::Unsigned, Takes::Now),
        GAMMA,
        Some("15"),
    ),
    quality(
        named(
            "sun_shadows",
            "Sun shadows",
            "Detail and reach of the shadows the sun casts.",
            Group::Shadows,
        ),
        0x4A0,
        Takes::Reset,
        Some("high"),
    ),
    quality(
        named(
            "lighting",
            "Lighting",
            "Quality of the world's lighting.",
            Group::Lighting,
        ),
        0x4B4,
        Takes::Now,
        Some("medium"),
    ),
    quality(
        named(
            "local_shadows",
            "Shadows of local lights",
            "Detail of the shadows lamps, headlights and other near lights cast.",
            Group::Shadows,
        ),
        0x4B8,
        Takes::Reset,
        Some("high"),
    ),
    quality(
        named(
            "mirrors",
            "Mirrors",
            "Detail of what mirrors show.",
            Group::Reflections,
        ),
        0x4BC,
        Takes::Reset,
        Some("high"),
    ),
    quality(
        named(
            "particles",
            "Particles",
            "Quality of smoke, sparks, dust and other particles.",
            Group::Effects,
        ),
        0x4C0,
        Takes::Now,
        Some("medium"),
    ),
    quality(
        named(
            "subsurface",
            "Light under skin",
            "How light spreads under skin and other soft surfaces.",
            Group::People,
        ),
        0x4C8,
        Takes::Reset,
        Some("medium"),
    ),
    whole(
        named(
            "temporal_aa",
            "Temporal anti-aliasing",
            "Smoothing of edges over frames; 0 turns it off.",
            Group::Other,
        ),
        (0x4CC, Takes::Reset),
        &[
            Choice::whole("0", 0),
            Choice::whole("1", 1),
            Choice::whole("2", 2),
        ],
        Some("2"),
    ),
    quality(
        named(
            "tessellation",
            "Tessellation",
            "How finely surfaces near the camera are shaped.",
            Group::Effects,
        ),
        0x4D0,
        Takes::Now,
        Some("high"),
    ),
    setting(
        named(
            "volumetrics",
            "Fog and light shafts",
            "Quality of fog, haze and the shafts of light through them; max, one past ultra, is the game's own.",
            Group::Lighting,
        ),
        (0x4D8, Storage::Signed, Takes::Now),
        QUALITY_PAST_ULTRA,
        Some("max"),
    ),
    setting(
        named(
            "water",
            "Water",
            "Quality of the water's surface; max, one past ultra, is the game's own.",
            Group::Water,
        ),
        (0x4DC, Storage::Signed, Takes::Now),
        QUALITY_PAST_ULTRA,
        Some("max"),
    ),
    switch(
        named(
            "async_compute",
            "Async compute",
            "Lets the game run work on the card's second queue beside its drawing.",
            Group::Other,
        ),
        0x4F0,
        Takes::Now,
        Some("on"),
    ),
    quality(
        named(
            "thin_surfaces",
            "Light through thin surfaces",
            "Light that shines through leaves, cloth and other thin surfaces.",
            Group::Lighting,
        ),
        0x4F4,
        Takes::Now,
        Some("high"),
    ),
    switch(
        named(
            "damage_models",
            "Damage",
            "Dents and breakage on vehicles and objects.",
            Group::Effects,
        ),
        0x4FC,
        Takes::Now,
        Some("on"),
    ),
    quality(
        named(
            "decals",
            "Decals",
            "Quality of marks, dirt and damage drawn onto surfaces.",
            Group::Effects,
        ),
        0x500,
        Takes::Now,
        Some("high"),
    ),
    whole(
        named(
            "decoration_shift",
            "Decoration textures",
            "Halvings of the size of decoration textures; 0 is full size.",
            Group::Textures,
        ),
        (0x504, Takes::Reset),
        &[
            Choice::whole("0", 0),
            Choice::whole("1", 1),
            Choice::whole("2", 2),
            Choice::whole("3", 3),
        ],
        Some("0"),
    ),
    quality(
        named(
            "deep_surfaces",
            "Deforming ground",
            "Detail of snow, mud and sand that wheels and feet press into.",
            Group::Effects,
        ),
        0x508,
        Takes::Reset,
        Some("high"),
    ),
    float(
        named(
            "screen_sun_shadows",
            "Screen-space sun shadows",
            "Fine contact shadows of the sun, worked out from the picture itself.",
            Group::Shadows,
        ),
        0x50C,
        LEVELS,
        Some("0"),
    ),
    quality(
        named("fur", "Fur", "Quality of animals' fur.", Group::HairAndFur),
        0x514,
        Takes::Now,
        Some("medium"),
    ),
    float(
        named(
            "grass_distance",
            "Grass distance",
            "How far away grass is still drawn in detail.",
            Group::DetailDistances,
        ),
        0x518,
        SCALES,
        Some("1"),
    ),
    quality(
        named(
            "hair_memory",
            "Hair memory",
            "Card memory hair may take; more keeps more hair in full detail.",
            Group::HairAndFur,
        ),
        0x51C,
        Takes::Now,
        Some("high"),
    ),
    quality(
        named(
            "hair_simulation",
            "Hair simulation",
            "How finely hair moves and settles.",
            Group::HairAndFur,
        ),
        0x520,
        Takes::Now,
        Some("high"),
    ),
    float(
        named(
            "object_distance",
            "Object distance",
            "How far away objects keep their detailed models.",
            Group::DetailDistances,
        ),
        0x524,
        SCALES,
        Some("1"),
    ),
    float(
        named(
            "texture_distance",
            "Texture distance",
            "How far away every texture keeps its detail.",
            Group::DetailDistances,
        ),
        0x528,
        SCALES,
        Some("1"),
    ),
    float(
        named(
            "texture_distance_fine",
            "Texture distance, fine materials",
            "How far away the finest materials keep their texture detail.",
            Group::DetailDistances,
        ),
        0x52C,
        &[
            Choice::float("0.0625", 0.0625),
            Choice::float("0.125", 0.125),
            Choice::float("0.1875", 0.1875),
            Choice::float("0.25", 0.25),
            Choice::float("0.375", 0.375),
            Choice::float("0.5", 0.5),
            Choice::float("1", 1.0),
        ],
        Some("0.25"),
    ),
    float(
        named(
            "texture_distance_middle",
            "Texture distance, middle materials",
            "How far away middle materials keep their texture detail.",
            Group::DetailDistances,
        ),
        0x530,
        &[
            Choice::float("0.125", 0.125),
            Choice::float("0.25", 0.25),
            Choice::float("0.375", 0.375),
            Choice::float("0.5", 0.5),
            Choice::float("0.75", 0.75),
            Choice::float("1", 1.0),
            Choice::float("2", 2.0),
        ],
        Some("0.5"),
    ),
    float(
        named(
            "texture_distance_coarse",
            "Texture distance, coarse materials",
            "How far away coarse materials keep their texture detail.",
            Group::DetailDistances,
        ),
        0x534,
        SCALES,
        Some("1"),
    ),
    float(
        named(
            "texture_distance_buildings",
            "Texture distance, buildings",
            "How far away buildings keep their texture detail.",
            Group::DetailDistances,
        ),
        0x538,
        SCALES,
        Some("1"),
    ),
    float(
        named(
            "texture_distance_objects",
            "Texture distance, objects",
            "How far away objects keep their texture detail.",
            Group::DetailDistances,
        ),
        0x53C,
        SCALES,
        Some("1"),
    ),
    float(
        named(
            "texture_distance_detailed",
            "Texture distance, detailed models",
            "How far away detailed models keep their texture detail.",
            Group::DetailDistances,
        ),
        0x540,
        SCALES,
        Some("1"),
    ),
    float(
        named(
            "texture_distance_lone",
            "Texture distance, lone detailed models",
            "How far away detailed models with no coarser model keep their texture detail.",
            Group::DetailDistances,
        ),
        0x544,
        SCALES,
        Some("1"),
    ),
    float(
        named(
            "texture_distance_distant",
            "Texture distance, distant models",
            "How far away the coarser models of distant scenery keep their texture detail.",
            Group::DetailDistances,
        ),
        0x548,
        &[
            Choice::float("0.5", 0.5),
            Choice::float("1", 1.0),
            Choice::float("1.5", 1.5),
            Choice::float("2", 2.0),
            Choice::float("3", 3.0),
            Choice::float("4", 4.0),
            Choice::float("8", 8.0),
        ],
        Some("2"),
    ),
    float(
        named(
            "texture_distance_far1",
            "Texture distance, far scenery 1",
            "How far away the nearest far scenery keeps its texture detail.",
            Group::DetailDistances,
        ),
        0x54C,
        &[
            Choice::float("1", 1.0),
            Choice::float("2", 2.0),
            Choice::float("3", 3.0),
            Choice::float("4", 4.0),
            Choice::float("6", 6.0),
            Choice::float("8", 8.0),
            Choice::float("16", 16.0),
        ],
        Some("4"),
    ),
    float(
        named(
            "texture_distance_far2",
            "Texture distance, far scenery 2",
            "How far away the second level of far scenery keeps its texture detail.",
            Group::DetailDistances,
        ),
        0x550,
        &[
            Choice::float("2", 2.0),
            Choice::float("4", 4.0),
            Choice::float("6", 6.0),
            Choice::float("8", 8.0),
            Choice::float("12", 12.0),
            Choice::float("16", 16.0),
            Choice::float("32", 32.0),
        ],
        Some("8"),
    ),
    float(
        named(
            "texture_distance_far3",
            "Texture distance, far scenery 3",
            "How far away the third level of far scenery keeps its texture detail.",
            Group::DetailDistances,
        ),
        0x554,
        &[
            Choice::float("4", 4.0),
            Choice::float("8", 8.0),
            Choice::float("12", 12.0),
            Choice::float("16", 16.0),
            Choice::float("24", 24.0),
            Choice::float("32", 32.0),
            Choice::float("64", 64.0),
        ],
        Some("16"),
    ),
    float(
        named(
            "texture_distance_far4",
            "Texture distance, far scenery 4",
            "How far away the farthest scenery keeps its texture detail.",
            Group::DetailDistances,
        ),
        0x558,
        &[
            Choice::float("8", 8.0),
            Choice::float("16", 16.0),
            Choice::float("24", 24.0),
            Choice::float("32", 32.0),
            Choice::float("48", 48.0),
            Choice::float("64", 64.0),
            Choice::float("128", 128.0),
        ],
        Some("32"),
    ),
    float(
        named(
            "small_cull",
            "Small object cut-off",
            "Size below which small distant objects are not drawn.",
            Group::DetailDistances,
        ),
        0x55C,
        &[
            Choice::float("0", 0.0),
            Choice::float("0.5", 0.5),
            Choice::float("1", 1.0),
            Choice::float("2", 2.0),
            Choice::float("4", 4.0),
        ],
        Some("1"),
    ),
    whole(
        named(
            "texture_upgrades",
            "Texture upgrades a frame",
            "Textures that may sharpen in one frame; more brings detail in sooner.",
            Group::Textures,
        ),
        (0x560, Takes::Now),
        &[
            Choice::whole("1", 1),
            Choice::whole("2", 2),
            Choice::whole("5", 5),
            Choice::whole("10", 10),
            Choice::whole("20", 20),
            Choice::whole("40", 40),
        ],
        Some("5"),
    ),
    quality(
        named(
            "texture_streaming",
            "Texture streaming",
            "How eagerly detailed textures are loaded as the camera moves.",
            Group::Textures,
        ),
        0x564,
        Takes::Now,
        Some("medium"),
    ),
    whole(
        named(
            "lens_flare_shift",
            "Lens flare resolution",
            "Halvings of the screen lens flares are drawn at; more is softer.",
            Group::Effects,
        ),
        (0x568, Takes::Now),
        &[
            Choice::whole("0", 0),
            Choice::whole("1", 1),
            Choice::whole("2", 2),
            Choice::whole("3", 3),
            Choice::whole("4", 4),
        ],
        Some("2"),
    ),
    switch(
        named(
            "motion_blur",
            "Motion blur",
            "Blur of what moves fast across the picture.",
            Group::Effects,
        ),
        0x56C,
        Takes::Reset,
        Some("on"),
    ),
    float(
        named(
            "motion_blur_limit",
            "Motion blur limit",
            "Longest streak motion blur draws.",
            Group::Effects,
        ),
        0x570,
        &[
            Choice::float("4", 4.0),
            Choice::float("8", 8.0),
            Choice::float("12", 12.0),
            Choice::float("16", 16.0),
            Choice::float("24", 24.0),
            Choice::float("32", 32.0),
        ],
        Some("16"),
    ),
    float(
        named(
            "motion_blur_scale",
            "Motion blur strength",
            "Strength of motion blur; 1 is the game's own.",
            Group::Effects,
        ),
        0x574,
        &[
            Choice::float("0.25", 0.25),
            Choice::float("0.5", 0.5),
            Choice::float("0.75", 0.75),
            Choice::float("1", 1.0),
            Choice::float("1.5", 1.5),
            Choice::float("2", 2.0),
        ],
        Some("1"),
    ),
    quality(
        named(
            "people_textures",
            "People's textures",
            "Highest texture quality of people.",
            Group::People,
        ),
        0x57C,
        Takes::Now,
        Some("ultra"),
    ),
    quality(
        named(
            "prop_textures",
            "Props' textures",
            "Highest texture quality of the hats, glasses and other props people wear.",
            Group::People,
        ),
        0x580,
        Takes::Now,
        Some("ultra"),
    ),
    quality(
        named(
            "parallax",
            "Surface depth",
            "Depth of bumpy surfaces such as brick and cobbles.",
            Group::Effects,
        ),
        0x584,
        Takes::Now,
        Some("medium"),
    ),
    whole(
        named(
            "render_scale",
            "Render scale",
            "Part of the output size the game draws its scene at before scaling it up.",
            Group::Other,
        ),
        (0x594, Takes::Reset),
        &[
            Choice::whole("1/1", 0),
            Choice::whole("1/2", 1),
            Choice::whole("2/3", 2),
            Choice::whole("3/4", 3),
            Choice::whole("4/5", 4),
            Choice::whole("5/6", 5),
            Choice::whole("7/8", 6),
            Choice::whole("9/10", 7),
            Choice::whole("11/12", 8),
            Choice::whole("14/15", 9),
            Choice::whole("29/30", 10),
        ],
        Some("1/1"),
    ),
    quality(
        named(
            "see_through_shadows",
            "Shadows of see-through surfaces",
            "Shadows cast through glass, fences, leaves and other surfaces with gaps.",
            Group::Shadows,
        ),
        0x59C,
        Takes::Now,
        Some("medium"),
    ),
    switch(
        named(
            "tinted_shadows",
            "Tinted shadows",
            "Coloured shadows behind tinted glass and other see-through surfaces.",
            Group::Shadows,
        ),
        0x5A0,
        Takes::Now,
        Some("on"),
    ),
    quality(
        named(
            "grass_shadows",
            "Grass shadows",
            "Shadows grass casts on the ground and on itself.",
            Group::Shadows,
        ),
        0x5A4,
        Takes::Now,
        Some("medium"),
    ),
    switch(
        named(
            "long_shadows",
            "Long shadows",
            "Shadows that stretch further when the sun is low.",
            Group::Shadows,
        ),
        0x5A8,
        Takes::Now,
        Some("off"),
    ),
    switch(
        named(
            "particle_shadows",
            "Particle shadows",
            "Shadows of smoke, dust and other particles.",
            Group::Shadows,
        ),
        0x5A9,
        Takes::Now,
        Some("on"),
    ),
    quality(
        named(
            "soft_shadows",
            "Soft shadows",
            "How softly shadow edges fade away from what casts them.",
            Group::Shadows,
        ),
        0x5AC,
        Takes::Reset,
        Some("high"),
    ),
    whole(
        named(
            "screen_samples",
            "Screen-space samples",
            "Rays a pixel for the reflections and shading worked out from the picture.",
            Group::Reflections,
        ),
        (0x5B8, Takes::Now),
        &[
            Choice::whole("1", 1),
            Choice::whole("2", 2),
            Choice::whole("4", 4),
            Choice::whole("8", 8),
        ],
        Some("2"),
    ),
    switch(
        named(
            "transfer_queues",
            "Transfer queues",
            "Lets the game move data on the card's copy queues.",
            Group::Other,
        ),
        0x5C4,
        Takes::Now,
        Some("on"),
    ),
    quality(
        named(
            "trees",
            "Trees",
            "Quality of trees and bushes.",
            Group::DetailDistances,
        ),
        0x5C8,
        Takes::Now,
        Some("medium"),
    ),
    switch(
        named(
            "tree_tessellation",
            "Tree tessellation",
            "Finer shapes of trees near the camera.",
            Group::DetailDistances,
        ),
        0x5CC,
        Takes::Now,
        Some("off"),
    ),
    quality(
        named(
            "stand_ins",
            "Distant stand-ins",
            "Quality of the flat stand-ins drawn for far objects.",
            Group::DetailDistances,
        ),
        0x5D0,
        Takes::Now,
        Some("medium"),
    ),
    float(
        named(
            "vehicle_bias",
            "Vehicle detail bias",
            "Below 0 vehicles keep detailed models further away, above 0 they lose them sooner.",
            Group::DetailDistances,
        ),
        0x5D4,
        &[
            Choice::float("-1", -1.0),
            Choice::float("-0.5", -0.5),
            Choice::float("0", 0.0),
            Choice::float("0.5", 0.5),
            Choice::float("1", 1.0),
        ],
        Some("0"),
    ),
    quality(
        named(
            "vehicle_textures",
            "Vehicle textures",
            "Highest texture quality of vehicles.",
            Group::Textures,
        ),
        0x5D8,
        Takes::Now,
        Some("ultra"),
    ),
    whole(
        named(
            "detailed_vehicles",
            "Detailed vehicles",
            "Vehicles shown in full detail at once.",
            Group::DetailDistances,
        ),
        (0x5DC, Takes::Now),
        &[
            Choice::whole("0", 0),
            Choice::whole("1", 1),
            Choice::whole("2", 2),
            Choice::whole("3", 3),
            Choice::whole("4", 4),
            Choice::whole("6", 6),
            Choice::whole("8", 8),
        ],
        Some("2"),
    ),
    quality(
        named(
            "volumetric_lighting",
            "Lighting of fog",
            "How finely lights colour fog and haze.",
            Group::Lighting,
        ),
        0x5E0,
        Takes::Reset,
        Some("medium"),
    ),
    switch(
        named(
            "volumetric_full",
            "Fog at full resolution",
            "Fog and light shafts worked out at full resolution instead of a capped one.",
            Group::Lighting,
        ),
        0x5E8,
        Takes::Reset,
        Some("off"),
    ),
    quality(
        named(
            "water_lighting",
            "Lighting of water",
            "How finely light falls on and under water.",
            Group::Water,
        ),
        0x5EC,
        Takes::Reset,
        Some("high"),
    ),
    whole(
        named(
            "water_reflection_width",
            "Water reflection width",
            "Width of the picture water reflects.",
            Group::Water,
        ),
        (0x5F0, Takes::Now),
        &[
            Choice::whole("256", 256),
            Choice::whole("512", 512),
            Choice::whole("1024", 1024),
            Choice::whole("2048", 2048),
        ],
        Some("512"),
    ),
    whole(
        named(
            "water_reflection_height",
            "Water reflection height",
            "Height of the picture water reflects.",
            Group::Water,
        ),
        (0x5F4, Takes::Now),
        &[
            Choice::whole("128", 128),
            Choice::whole("256", 256),
            Choice::whole("512", 512),
            Choice::whole("1024", 1024),
        ],
        Some("256"),
    ),
    switch(
        named(
            "water_screen_reflection",
            "Screen-space water reflections",
            "Sharper reflections in water of what the picture shows.",
            Group::Water,
        ),
        0x5F8,
        Takes::Now,
        Some("on"),
    ),
    quality(
        named(
            "water_simulation",
            "Water simulation",
            "Detail of the waves and wakes the water works out.",
            Group::Water,
        ),
        0x604,
        Takes::Reset,
        Some("high"),
    ),
    quality(
        named(
            "water_waves",
            "Surface waves",
            "Detail of the small waves on the water's surface.",
            Group::Water,
        ),
        0x608,
        Takes::Now,
        Some("high"),
    ),
    quality(
        named(
            "water_tessellation",
            "Water tessellation",
            "How finely the water's surface near the camera is shaped.",
            Group::Water,
        ),
        0x60C,
        Takes::Now,
        Some("low"),
    ),
    quality(
        named(
            "weapon_textures",
            "Weapon textures",
            "Highest texture quality of weapons.",
            Group::Textures,
        ),
        0x610,
        Takes::Now,
        Some("medium"),
    ),
    float(
        named(
            "height_shadows",
            "Height-map shadows",
            "Shadows hills and buildings cast far away, from the world's height map.",
            Group::Shadows,
        ),
        0x614,
        LEVELS,
        Some("0"),
    ),
    switch(
        named(
            "map_multisampling",
            "Map smoothing",
            "Smoothed edges on the map.",
            Group::Other,
        ),
        0x618,
        Takes::Now,
        Some("off"),
    ),
    switch(
        named(
            "variable_rate",
            "Variable-rate shading",
            "Shades parts of the picture at lower rates where detail goes unseen.",
            Group::Effects,
        ),
        0x619,
        Takes::Now,
        Some("off"),
    ),
    quality(
        named(
            "time_of_day",
            "Time of day",
            "Quality of the sky, the sun and the light that changes through the day.",
            Group::Lighting,
        ),
        0x61C,
        Takes::Now,
        Some("medium"),
    ),
    float(
        named(
            "level_bias",
            "Texture level bias",
            "Below 0 textures look sharper, above 0 softer.",
            Group::Textures,
        ),
        0x620,
        &[
            Choice::float("-2", -2.0),
            Choice::float("-1", -1.0),
            Choice::float("-0.5", -0.5),
            Choice::float("0", 0.0),
            Choice::float("0.5", 0.5),
            Choice::float("1", 1.0),
        ],
        Some("0"),
    ),
];

/// The settings Ravana offers: the known build's, whose keys, choices and
/// Series X values every build Ravana knows shares.
pub fn offered() -> &'static [GameSetting] {
    GAME_SETTINGS_1_0_2_1
}

/// The setting of `offered` whose key `key` is, any case, and the choice
/// `value` names among its values.
///
/// # Errors
///
/// Says that `key` names none of the game's settings, or, when `value` is
/// none of its setting's values, which values the setting takes.
pub fn checked(
    offered: &[GameSetting],
    key: &str,
    value: &str,
) -> Result<(GameSetting, Choice), String> {
    let key = key.trim();
    let Some(setting) = offered
        .iter()
        .find(|setting| setting.key.eq_ignore_ascii_case(key))
    else {
        return Err(format!("`{key}` is none of the game's settings"));
    };
    let Some(choice) = setting.choice(value) else {
        let choices: Vec<&str> = setting.choices.iter().map(|choice| choice.text).collect();
        return Err(format!(
            "`{}` takes {}, not `{}`",
            setting.key,
            choices.join(", "),
            value.trim()
        ));
    };
    Ok((*setting, choice))
}

/// Whether every one of `settings`, keys and values as text, is a setting
/// Ravana offers set to one of its values.
///
/// # Errors
///
/// Says why of the first that is not, as [`checked`] does.
pub fn check_settings<'a>(
    settings: impl IntoIterator<Item = (&'a String, &'a String)>,
) -> Result<(), String> {
    for (key, value) in settings {
        checked(offered(), key, value)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{GAME_SETTINGS_1_0_2_1, GameSetting, Group, Storage};
    use crate::hooks::BLOCK_SIZE;

    /// The values of `setting` as the README lists them: a run of five or
    /// more whole numbers one apart as its ends, else each.
    fn values(setting: &GameSetting) -> String {
        let numbers: Option<Vec<i64>> = setting
            .choices
            .iter()
            .map(|choice| choice.text.parse().ok())
            .collect();
        if let Some(numbers) = numbers
            && numbers.len() >= 5
            && numbers.windows(2).all(|pair| pair[1] == pair[0] + 1)
            && let (Some(first), Some(last)) = (setting.choices.first(), setting.choices.last())
        {
            return format!("`{}` to `{}`", first.text, last.text);
        }
        let each: Vec<String> = setting
            .choices
            .iter()
            .map(|choice| format!("`{}`", choice.text))
            .collect();
        each.join(", ")
    }

    /// The README's tables of the game's settings, one a group in the
    /// order of the groups, each setting in the block's order.
    fn readme_tables() -> String {
        use std::fmt::Write as _;
        let tables: Vec<String> = Group::ALL
            .iter()
            .map(|&group| {
                let mut table = format!(
                    "**{}**\n\n| Key | What it changes on screen | Values | Series X |\n|---|---|---|---|\n",
                    group.name()
                );
                for setting in GAME_SETTINGS_1_0_2_1.iter().filter(|s| s.group == group) {
                    let series_x = setting
                        .series_x
                        .map_or_else(|| String::from("not known yet"), |text| format!("`{text}`"));
                    let _ = writeln!(
                        table,
                        "| `{}` | {} | {} | {series_x} |",
                        setting.key,
                        setting.about.trim_end_matches('.'),
                        values(setting)
                    );
                }
                table
            })
            .collect();
        tables.join("\n")
    }

    /// The check takes a key in any case and a value by text or number, and
    /// names the key in what it says of one no setting has or a value its
    /// setting does not take.
    #[test]
    fn the_check_names_what_it_refuses() {
        use super::{check_settings, checked};
        let table = GAME_SETTINGS_1_0_2_1;
        let (setting, choice) = checked(table, " Water ", "HIGH").unwrap();
        assert_eq!((setting.key, choice.bits), ("water", 2));
        assert_eq!(checked(table, "gamma", "15").unwrap().1.bits, 15);
        assert_eq!(
            checked(table, "colour", "red").unwrap_err(),
            "`colour` is none of the game's settings"
        );
        assert_eq!(
            checked(table, "motion_blur", "2").unwrap_err(),
            "`motion_blur` takes off, on, not `2`"
        );
        let good = [(String::from("water"), String::from("low"))];
        assert_eq!(check_settings(good.iter().map(|(k, v)| (k, v))), Ok(()));
        let bad = [
            (String::from("water"), String::from("low")),
            (String::from("colour"), String::from("red")),
        ];
        let said = check_settings(bad.iter().map(|(k, v)| (k, v))).unwrap_err();
        assert!(said.contains("colour"), "{said}");
    }

    /// The README lists every one of the game's settings exactly as the
    /// table here has them: key, what it changes, values and the Series X
    /// value, grouped.
    #[test]
    fn readme_lists_every_game_setting() {
        let block = readme_tables();
        let readme = include_str!("../../../../README.md").replace("\r\n", "\n");
        assert!(
            readme.contains(&block),
            "README.md should list the game's settings as the table has them:\n{block}"
        );
    }

    /// Every setting lies inside the block, apart from every other, with a
    /// key of its own in lower case, a label and a line on what it changes,
    /// at least two choices of its own texts, a switch's choices 0 and 1,
    /// and a Series X value among its choices where that is known.
    #[test]
    fn every_setting_is_well_formed() {
        let table = GAME_SETTINGS_1_0_2_1;
        for (index, setting) in table.iter().enumerate() {
            assert!(setting.at + setting.storage.width() <= BLOCK_SIZE);
            assert!(
                setting
                    .key
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            );
            assert!(!setting.label.is_empty() && setting.about.ends_with('.'));
            assert!(setting.choices.len() >= 2, "{}", setting.key);
            if let Some(text) = setting.series_x {
                let choice = setting.default_choice();
                assert_eq!(choice.map(|c| c.text), Some(text), "{}", setting.key);
            }
            for later in &table[index + 1..] {
                assert_ne!(setting.key, later.key);
                let apart = setting.at + setting.storage.width() <= later.at
                    || later.at + later.storage.width() <= setting.at;
                assert!(apart, "{} and {}", setting.key, later.key);
            }
            for (number, choice) in setting.choices.iter().enumerate() {
                assert!(
                    setting.choices[number + 1..]
                        .iter()
                        .all(|other| other.text != choice.text)
                );
                if setting.storage == Storage::Switch {
                    assert!(choice.bits <= 1);
                }
                if setting.storage == Storage::Float {
                    assert!(f32::from_bits(choice.bits).is_finite());
                }
            }
        }
    }

    /// Every group holds a setting, and every setting has its Series X
    /// value, the one the game's own first block holds.
    #[test]
    fn groups_and_series_x_values_are_filled() {
        for group in Group::ALL {
            assert!(
                GAME_SETTINGS_1_0_2_1.iter().any(|s| s.group == group),
                "{}",
                group.name()
            );
        }
        let known = GAME_SETTINGS_1_0_2_1
            .iter()
            .filter(|s| s.series_x.is_some())
            .count();
        assert_eq!((GAME_SETTINGS_1_0_2_1.len(), known), (76, 76));
    }

    /// A choice is found by its text in any case or by its number, and
    /// stored bits read back as their choice's text or as the number.
    #[test]
    fn choices_are_found_by_text_or_number() {
        let find = |key: &str| GAME_SETTINGS_1_0_2_1.iter().find(|s| s.key == key).unwrap();
        let water = find("water");
        assert_eq!(water.choice("HIGH").map(|c| c.bits), Some(2));
        assert_eq!(water.choice("3").map(|c| c.bits), Some(3));
        assert_eq!(water.choice("MAX").map(|c| c.bits), Some(4));
        assert_eq!(water.choice("4").map(|c| c.text), Some("max"));
        assert_eq!(water.choice("extreme"), None);
        let distance = find("object_distance");
        assert_eq!(
            distance.choice("1.50").map(|c| c.bits),
            Some(1.5_f32.to_bits())
        );
        assert_eq!(distance.choice("3"), None);
        let bias = find("vehicle_bias");
        assert_eq!(
            bias.choice(" -0.5 ").map(|c| c.bits),
            Some((-0.5_f32).to_bits())
        );
        assert_eq!(water.text(1), "medium");
        assert_eq!(water.text(7), "7");
        let blur = find("motion_blur");
        assert_eq!(blur.text(0x0101), "on");
        assert_eq!(distance.text(3.0_f32.to_bits()), "3");
        assert_eq!(find("gamma").default_choice().map(|c| c.bits), Some(15));
    }
}
