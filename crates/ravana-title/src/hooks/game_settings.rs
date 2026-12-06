//! The game's own settings Ravana can set: where each lies in the settings
//! block the settings manager applies, how the block stores it, the values
//! offered and when a change the game is handed while it runs reaches the
//! picture. The ray tracing fields, the output size and the frame rate are
//! left out: Ravana sets those its own ways.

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

/// A value offered for a setting: its text, and the bits the block holds
/// for it, the low byte alone for a switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    /// Its text, as `RAVANA_GAME_SETTINGS` takes it.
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
    /// Ravana's name for it.
    pub key: &'static str,
    /// What it sets, in a few words.
    pub label: &'static str,
    /// Its offset in the block.
    pub at: usize,
    /// How the block stores it.
    pub storage: Storage,
    /// When a change made while the game runs reaches the picture.
    pub takes: Takes,
    /// The values offered.
    pub choices: &'static [Choice],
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

/// A setting `key` with `label`, at `at`, stored as `storage`, taking
/// effect as `takes`, offering `choices`.
const fn setting(
    (key, label): (&'static str, &'static str),
    at: usize,
    storage: Storage,
    takes: Takes,
    choices: &'static [Choice],
) -> GameSetting {
    GameSetting {
        key,
        label,
        at,
        storage,
        takes,
        choices,
    }
}

/// A quality setting `key` with `label` at `at`, taking effect as `takes`.
const fn quality(key: &'static str, label: &'static str, at: usize, takes: Takes) -> GameSetting {
    setting((key, label), at, Storage::Signed, takes, QUALITY)
}

/// A switch `key` with `label` at `at`, taking effect as `takes`.
const fn switch(key: &'static str, label: &'static str, at: usize, takes: Takes) -> GameSetting {
    setting((key, label), at, Storage::Switch, takes, SWITCH)
}

/// A float `key` with `label` at `at` offering `choices`, at once.
const fn float(
    key: &'static str,
    label: &'static str,
    at: usize,
    choices: &'static [Choice],
) -> GameSetting {
    setting((key, label), at, Storage::Float, Takes::Now, choices)
}

/// Build 1.0.2.1's, in the block's order.
pub(crate) const GAME_SETTINGS_1_0_2_1: &[GameSetting] = &[
    setting(
        ("gamma", "Gamma, 15 is 2.4"),
        0x490,
        Storage::Unsigned,
        Takes::Now,
        &[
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
        ],
    ),
    quality("sun_shadows", "Sun shadows", 0x4A0, Takes::Reset),
    quality("lighting", "Lighting", 0x4B4, Takes::Now),
    quality(
        "local_shadows",
        "Shadows of local lights",
        0x4B8,
        Takes::Reset,
    ),
    quality("mirrors", "Mirror reflections", 0x4BC, Takes::Reset),
    quality("particles", "Particles", 0x4C0, Takes::Now),
    quality("subsurface", "Light under skin", 0x4C8, Takes::Reset),
    setting(
        ("temporal_aa", "Temporal anti-aliasing, 0 off"),
        0x4CC,
        Storage::Signed,
        Takes::Reset,
        &[
            Choice::whole("0", 0),
            Choice::whole("1", 1),
            Choice::whole("2", 2),
        ],
    ),
    quality("tessellation", "Tessellation", 0x4D0, Takes::Now),
    quality("volumetrics", "Fog and light shafts", 0x4D8, Takes::Now),
    quality("water", "Water", 0x4DC, Takes::Now),
    switch(
        "async_compute",
        "Work on the async compute queue",
        0x4F0,
        Takes::Now,
    ),
    quality(
        "thin_surfaces",
        "Light through leaves and cloth",
        0x4F4,
        Takes::Now,
    ),
    switch("damage_models", "Damage models", 0x4FC, Takes::Now),
    quality("decals", "Decals", 0x500, Takes::Now),
    setting(
        ("decoration_shift", "Decoration textures, halvings"),
        0x504,
        Storage::Signed,
        Takes::Reset,
        &[
            Choice::whole("0", 0),
            Choice::whole("1", 1),
            Choice::whole("2", 2),
            Choice::whole("3", 3),
        ],
    ),
    quality(
        "deep_surfaces",
        "Snow, mud and sand that deform",
        0x508,
        Takes::Reset,
    ),
    float(
        "screen_sun_shadows",
        "Screen-space sun shadows",
        0x50C,
        LEVELS,
    ),
    quality("fur", "Fur", 0x514, Takes::Now),
    float("grass_distance", "Grass detail distance", 0x518, SCALES),
    quality("hair_memory", "Hair memory on the card", 0x51C, Takes::Now),
    quality("hair_simulation", "Hair simulation", 0x520, Takes::Now),
    float("object_distance", "Object detail distance", 0x524, SCALES),
    float("texture_distance", "Texture distance, all", 0x528, SCALES),
    float(
        "texture_distance_fine",
        "Texture distance, fine materials",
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
    ),
    float(
        "texture_distance_middle",
        "Texture distance, middle materials",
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
    ),
    float(
        "texture_distance_coarse",
        "Texture distance, coarse materials",
        0x534,
        SCALES,
    ),
    float(
        "texture_distance_buildings",
        "Texture distance, buildings",
        0x538,
        SCALES,
    ),
    float(
        "texture_distance_objects",
        "Texture distance, objects",
        0x53C,
        SCALES,
    ),
    float(
        "texture_distance_detailed",
        "Texture distance, detailed models",
        0x540,
        SCALES,
    ),
    float(
        "texture_distance_lone",
        "Texture distance, detailed models alone",
        0x544,
        SCALES,
    ),
    float(
        "texture_distance_distant",
        "Texture distance, distant models",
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
    ),
    float(
        "texture_distance_far1",
        "Texture distance, far models 1",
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
    ),
    float(
        "texture_distance_far2",
        "Texture distance, far models 2",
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
    ),
    float(
        "texture_distance_far3",
        "Texture distance, far models 3",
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
    ),
    float(
        "texture_distance_far4",
        "Texture distance, far models 4",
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
    ),
    float(
        "small_cull",
        "Size under which small objects are not drawn",
        0x55C,
        &[
            Choice::float("0", 0.0),
            Choice::float("0.5", 0.5),
            Choice::float("1", 1.0),
            Choice::float("2", 2.0),
            Choice::float("4", 4.0),
        ],
    ),
    setting(
        ("texture_upgrades", "Texture detail upgrades a frame"),
        0x560,
        Storage::Signed,
        Takes::Now,
        &[
            Choice::whole("1", 1),
            Choice::whole("2", 2),
            Choice::whole("5", 5),
            Choice::whole("10", 10),
            Choice::whole("20", 20),
            Choice::whole("40", 40),
        ],
    ),
    quality("texture_streaming", "Texture streaming", 0x564, Takes::Now),
    setting(
        ("lens_flare_shift", "Lens flares, halvings of the screen"),
        0x568,
        Storage::Signed,
        Takes::Now,
        &[
            Choice::whole("0", 0),
            Choice::whole("1", 1),
            Choice::whole("2", 2),
            Choice::whole("3", 3),
            Choice::whole("4", 4),
        ],
    ),
    switch("motion_blur", "Motion blur", 0x56C, Takes::Reset),
    float(
        "motion_blur_limit",
        "Longest motion blur",
        0x570,
        &[
            Choice::float("4", 4.0),
            Choice::float("8", 8.0),
            Choice::float("12", 12.0),
            Choice::float("16", 16.0),
            Choice::float("24", 24.0),
            Choice::float("32", 32.0),
        ],
    ),
    float(
        "motion_blur_scale",
        "Motion blur strength",
        0x574,
        &[
            Choice::float("0.25", 0.25),
            Choice::float("0.5", 0.5),
            Choice::float("0.75", 0.75),
            Choice::float("1", 1.0),
            Choice::float("1.5", 1.5),
            Choice::float("2", 2.0),
        ],
    ),
    quality("people_textures", "Textures of people", 0x57C, Takes::Now),
    quality(
        "prop_textures",
        "Textures of people's props",
        0x580,
        Takes::Now,
    ),
    quality("parallax", "Parallax occlusion", 0x584, Takes::Now),
    setting(
        ("render_scale", "The game's render scale of the output"),
        0x594,
        Storage::Signed,
        Takes::Reset,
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
    ),
    quality(
        "see_through_shadows",
        "Shadows of see-through surfaces",
        0x59C,
        Takes::Now,
    ),
    switch(
        "tinted_shadows",
        "Tinted shadows of see-through surfaces",
        0x5A0,
        Takes::Now,
    ),
    quality("grass_shadows", "Grass shadows", 0x5A4, Takes::Now),
    switch("long_shadows", "Long shadows", 0x5A8, Takes::Now),
    switch("particle_shadows", "Particle shadows", 0x5A9, Takes::Now),
    quality("soft_shadows", "Soft shadows", 0x5AC, Takes::Reset),
    setting(
        (
            "screen_samples",
            "Screen-space reflection and occlusion samples",
        ),
        0x5B8,
        Storage::Signed,
        Takes::Now,
        &[
            Choice::whole("1", 1),
            Choice::whole("2", 2),
            Choice::whole("4", 4),
            Choice::whole("8", 8),
        ],
    ),
    switch(
        "transfer_queues",
        "Work on the transfer queues",
        0x5C4,
        Takes::Now,
    ),
    quality("trees", "Trees", 0x5C8, Takes::Now),
    switch(
        "tree_tessellation",
        "Tessellation of trees",
        0x5CC,
        Takes::Now,
    ),
    quality(
        "stand_ins",
        "Flat stand-ins of distant objects",
        0x5D0,
        Takes::Now,
    ),
    float(
        "vehicle_bias",
        "Vehicle detail bias",
        0x5D4,
        &[
            Choice::float("-1", -1.0),
            Choice::float("-0.5", -0.5),
            Choice::float("0", 0.0),
            Choice::float("0.5", 0.5),
            Choice::float("1", 1.0),
        ],
    ),
    quality(
        "vehicle_textures",
        "Textures of vehicles",
        0x5D8,
        Takes::Now,
    ),
    setting(
        ("detailed_vehicles", "Vehicles in full detail at once"),
        0x5DC,
        Storage::Signed,
        Takes::Now,
        &[
            Choice::whole("0", 0),
            Choice::whole("1", 1),
            Choice::whole("2", 2),
            Choice::whole("3", 3),
            Choice::whole("4", 4),
            Choice::whole("6", 6),
            Choice::whole("8", 8),
        ],
    ),
    quality(
        "volumetric_lighting",
        "Lighting of fog and light shafts",
        0x5E0,
        Takes::Reset,
    ),
    switch(
        "volumetric_full",
        "Fog marched at full resolution",
        0x5E8,
        Takes::Reset,
    ),
    quality("water_lighting", "Lighting of water", 0x5EC, Takes::Reset),
    setting(
        ("water_reflection_width", "Width of the water's reflection"),
        0x5F0,
        Storage::Signed,
        Takes::Now,
        &[
            Choice::whole("256", 256),
            Choice::whole("512", 512),
            Choice::whole("1024", 1024),
            Choice::whole("2048", 2048),
        ],
    ),
    setting(
        (
            "water_reflection_height",
            "Height of the water's reflection",
        ),
        0x5F4,
        Storage::Signed,
        Takes::Now,
        &[
            Choice::whole("128", 128),
            Choice::whole("256", 256),
            Choice::whole("512", 512),
            Choice::whole("1024", 1024),
        ],
    ),
    switch(
        "water_screen_reflection",
        "Screen-space reflections on water",
        0x5F8,
        Takes::Now,
    ),
    quality("water_simulation", "Water simulation", 0x604, Takes::Reset),
    quality("water_waves", "Water surface waves", 0x608, Takes::Now),
    quality(
        "water_tessellation",
        "Tessellation of water",
        0x60C,
        Takes::Now,
    ),
    quality("weapon_textures", "Textures of weapons", 0x610, Takes::Now),
    float(
        "height_shadows",
        "Shadows from the world's height map",
        0x614,
        LEVELS,
    ),
    switch(
        "map_multisampling",
        "Multisampling of the map",
        0x618,
        Takes::Now,
    ),
    switch("variable_rate", "Variable-rate shading", 0x619, Takes::Now),
    quality("time_of_day", "Time-of-day effects", 0x61C, Takes::Now),
    float(
        "level_bias",
        "Texture level bias, below 0 sharper",
        0x620,
        &[
            Choice::float("-2", -2.0),
            Choice::float("-1", -1.0),
            Choice::float("-0.5", -0.5),
            Choice::float("0", 0.0),
            Choice::float("0.5", 0.5),
            Choice::float("1", 1.0),
        ],
    ),
];

#[cfg(test)]
mod tests {
    use super::{GAME_SETTINGS_1_0_2_1, Storage};
    use crate::hooks::BLOCK_SIZE;

    /// Every setting lies inside the block, apart from every other, with a
    /// key of its own in lower case, at least two choices of its own
    /// texts, and a switch's choices 0 and 1.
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
            assert!(setting.choices.len() >= 2, "{}", setting.key);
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

    /// A choice is found by its text in any case or by its number, and
    /// stored bits read back as their choice's text or as the number.
    #[test]
    fn choices_are_found_by_text_or_number() {
        let find = |key: &str| GAME_SETTINGS_1_0_2_1.iter().find(|s| s.key == key).unwrap();
        let water = find("water");
        assert_eq!(water.choice("HIGH").map(|c| c.bits), Some(2));
        assert_eq!(water.choice("3").map(|c| c.bits), Some(3));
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
    }
}
