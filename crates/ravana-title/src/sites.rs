//! Where a known build keeps the state the input system reads, where it
//! draws its button prompts and how it tells which of its inputs a prompt
//! is for: offsets from the image's base, and the name hashes of the
//! screens the input system looks up. The input sites are the game's own
//! data, only read; the prompt sites are the few places Ravana changes,
//! each checked byte for byte first.

use crate::identity;

/// The globals of one build the input system reads, as offsets from the
/// image's base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputSites {
    /// A byte, non-zero while the front end (start screen, setup and
    /// loading screens) runs.
    pub frontend: usize,
    /// A pointer to the local player, null until one exists.
    pub local_player: usize,
    /// Bytes, each non-zero while the game is paused for the player, for a
    /// menu or by the system.
    pub pauses: [usize; 3],
    /// A word, non-zero while a further pause holds the game.
    pub extra_pause: usize,
    /// A pointer to the manager of modal screens, whose word at
    /// [`MODAL_COUNT`] counts those open.
    pub modal: usize,
    /// A pointer to the screen table: entries at [`HUD_ENTRIES`], count at
    /// [`HUD_COUNT`].
    pub hud: usize,
    /// The function a screen's table names at [`HUD_STATE_SLOT`] when its
    /// state is kept the standard way.
    pub hud_state: usize,
    /// The ped components: entries per ped (a word), the slot map (a
    /// pointer to halfwords) and the pools (a pointer to base and size
    /// pairs).
    pub ped_components: [usize; 3],
    /// The component registry, one entry of [`REGISTRY_STRIDE`] bytes per
    /// entity type.
    pub registry: usize,
    /// The ped pools, first and fallback.
    pub ped_pools: [usize; 2],
    /// The engine's clock, a word of milliseconds.
    pub engine_clock: usize,
    /// The input system's clock, a word.
    pub input_clock: usize,
    /// The input slots, four bytes per input: value index, owner.
    pub input_slots: usize,
    /// A pointer to the input values, [`INPUT_VALUE_SIZE`] bytes each.
    pub input_values: usize,
    /// The byte naming the owner whose slots are live.
    pub input_owner: usize,
    /// The table of input sources: a word whose low 28 bits count its
    /// groups, then at 8 a pointer to them, [`SOURCE_GROUP_SIZE`] bytes
    /// each.
    pub input_sources: usize,
    /// The function tables of the three kinds of mapping that read their
    /// sources as buttons, a mapping's first pointer: a plain press, one in
    /// steps and one past a threshold. Every other kind keeps something
    /// else where these keep their sources.
    pub mapping_classes: [usize; 3],
    /// The vehicle components: entries per vehicle (a word), the slot map
    /// (a pointer to halfwords) and the pools (a pointer to base and size
    /// pairs).
    pub vehicle_components: [usize; 3],
    /// A pointer to the manager of vehicles' tags: at 0x10 a pointer to its
    /// table, whose word at 0x14 counts the tags and whose pointer at 0x18
    /// holds their names' hashes, a word each, a tag's bit its place there;
    /// at 0x3C a word bounding the bits a vehicle keeps.
    pub vehicle_tags: usize,
}

/// Where the modal manager counts its open screens.
pub const MODAL_COUNT: usize = 0x14;

/// Where the screen table keeps its sorted entries of hash and screen.
pub const HUD_ENTRIES: usize = 0x20;

/// Where the screen table keeps its entry count, a halfword.
pub const HUD_COUNT: usize = 0x28;

/// The slot of a screen's function table that hands out its state.
pub const HUD_STATE_SLOT: usize = 0x28;

/// Bytes per entry of the component registry.
pub const REGISTRY_STRIDE: usize = 0x238;

/// Bytes per input value.
pub const INPUT_VALUE_SIZE: usize = 352;

/// Where an input value keeps the hash of its input's name.
pub const INPUT_HASH_AT: usize = 0x128;

/// Where an input value keeps its flags, whose [`INPUT_ENABLED`] bit the
/// game clears while a script turns the input off.
pub const INPUT_FLAGS_AT: usize = 0x158;

/// The flag of an input the game reads.
pub const INPUT_ENABLED: u8 = 2;

/// Bytes per group of the source table: sixteen kind bytes, then sixteen
/// records of [`SOURCE_RECORD_SIZE`] bytes from [`SOURCE_RECORDS_AT`].
pub const SOURCE_GROUP_SIZE: usize = 0x790;

/// Where a source group's records start.
pub const SOURCE_RECORDS_AT: usize = 0x10;

/// Bytes per source record: the source's number, then two lists of the
/// mappings that read it, each a word count at 0x0C and 0x1C and a
/// pointer at 0x10 and 0x20.
pub const SOURCE_RECORD_SIZE: usize = 0x78;

/// The right stick's two sources, across and up.
pub const RIGHT_STICK_SOURCES: [u32; 2] = [0x3012, 0x3013];

/// Where a mapping keeps the number of the input it feeds, a halfword.
pub const MAPPING_INPUT_AT: usize = 0x18;

/// Where a mapping keeps its byte, 1 while it is live.
pub const MAPPING_LIVE_AT: usize = 0x41;

/// Where an input value keeps how many mappings of its own feed it, a
/// word; a pointer to them follows at [`INPUT_MAPPINGS_AT`].
pub const INPUT_MAPPING_COUNT_AT: usize = 0x04;

/// Where an input value keeps a pointer to its own mappings, a pointer to
/// each.
pub const INPUT_MAPPINGS_AT: usize = 0x08;

/// Where a mapping of the kinds [`InputSites::mapping_classes`] names keeps
/// a pointer to its sources: a word of room, a word count, then at 8 a
/// pointer to the entries, [`SOURCE_ENTRY_SIZE`] bytes each.
pub const MAPPING_SOURCES_AT: usize = 0x10;

/// Bytes per entry of a mapping's sources: the source, a second source
/// held with it or [`NO_SECOND_SOURCE`], and the entry's mode, a word each.
pub const SOURCE_ENTRY_SIZE: usize = 12;

/// A source entry's second source when the entry reads its source alone.
pub const NO_SECOND_SOURCE: u32 = 0xF000;

/// The first of the pad's sixteen button sources, in the order: the
/// d-pad's up, right, down and left, Y, B, A, X, the left shoulder, the
/// left trigger, the left stick pressed, the right shoulder, the right
/// trigger, the right stick pressed, View and Menu.
pub const PAD_BUTTON_SOURCES: u32 = 0x3000;

/// The pad's four stick sources: the left stick across and up, then the
/// right's.
pub const STICK_SOURCES: [u32; 4] = [0x3010, 0x3011, 0x3012, 0x3013];

/// The vehicle component that keeps a vehicle's tags, a bit each.
pub const VEHICLE_TAG_COMPONENT: usize = 0x0D;

/// Where that component keeps the bits of its tags, words of 32.
pub const VEHICLE_TAG_BITS_AT: usize = 0x680;

/// The name hashes of the screens the input system watches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screens {
    /// The weapon, equipment and radio wheel.
    pub quick_select: u32,
    /// The pause menu.
    pub pause_menu: u32,
    /// Shops.
    pub shop_menu: u32,
    /// The full map.
    pub map: u32,
    /// The phone.
    pub cellphone: u32,
    /// The home menu.
    pub home_menu: u32,
    /// The credits.
    pub credits: u32,
}

/// The screens, by the hashes the game looks them up with.
pub const SCREENS: Screens = Screens {
    quick_select: 0x2C79_0E9C,
    pause_menu: 0x01C4_6AD2,
    shop_menu: 0x4CE0_2008,
    map: 0x8646_B488,
    cellphone: 0xC44A_10D7,
    home_menu: 0x8D41_E8EA,
    credits: 0xA053_BDA2,
};

/// Build 1.0.2.1.
const RETAIL_1_0_2_1: InputSites = InputSites {
    frontend: 0x984_8C01,
    local_player: 0xAB5_6E38,
    pauses: [0xABB_E2E0, 0xABB_E2E1, 0x744_6278],
    extra_pause: 0x745_3ED0,
    modal: 0x9E2_4DF8,
    hud: 0x999_ABD8,
    hud_state: 0x4DF_8430,
    ped_components: [0xABB_EECC, 0xABB_EED8, 0xABB_EEE8],
    registry: 0xABB_F3B0,
    ped_pools: [0xABB_6918, 0xABB_E7D8],
    engine_clock: 0xABB_EF40,
    input_clock: 0xA9B_3F50,
    input_slots: 0xAB7_A320,
    input_values: 0xAB7_7BD8,
    input_owner: 0xAB7_A315,
    input_sources: 0xAB7_7E80,
    mapping_classes: [0x65B_4C80, 0x65B_4E00, 0x65B_4F20],
    vehicle_components: [0xABB_DFE4, 0xABB_DFF0, 0xABB_E000],
    vehicle_tags: 0x856_6280,
};

/// A call or jump in a build's code and the function it goes to, as
/// offsets from the image's base, with the bytes each starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Branch {
    /// The `call rel32` or `jmp rel32`.
    pub site: usize,
    /// Its five bytes.
    pub bytes: [u8; 5],
    /// The function it goes to.
    pub target: usize,
}

/// Where a known build draws its button prompts and loads their pictures,
/// as offsets from the image's base: the places prompts are drawn from
/// and the functions they call, each checked byte for byte before
/// anything changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptSites {
    /// The pointer through which the interface runtime asks the game for
    /// the address of a movie it loads.
    pub movie_address_slot: usize,
    /// The function that pointer holds.
    pub movie_address: usize,
    /// The first bytes of that function.
    pub movie_address_start: &'static [u8],
    /// The function that assigns C text to an interface string.
    pub assign_text: usize,
    /// The first bytes of that function.
    pub assign_text_start: &'static [u8],
    /// The one call of the function that draws a prompt's icons.
    pub draw_icons: Branch,
    /// The first bytes of that function.
    pub draw_icons_start: &'static [u8],
    /// The calls and the jump that hand a widget an icon by number.
    pub bind_icon: [Branch; 4],
    /// The first bytes of the function they go to.
    pub bind_icon_start: &'static [u8],
    /// The call, first in the game's input update each frame, of the
    /// function that clears the game's "controls changed" flag.
    pub refresh: Branch,
    /// The bytes of that function: one store of 0 to the flag, and a
    /// return.
    pub refresh_start: &'static [u8],
    /// The "controls changed" flag: while it is 1 for a frame, the game
    /// rebuilds its prompts.
    pub controls_changed: usize,
    /// Where the build tells which of its inputs a prompt is for.
    pub named: NamedSites,
}

/// Where a known build tells which of its inputs a prompt is for, as
/// offsets from the image's base: the call that reads a prompt's text
/// token into its icons, the calls that give a widget the icon of an
/// input, and the tables naming the inputs, each checked before use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamedSites {
    /// The call, in the function drawing a prompt's icons from its text,
    /// of the function that reads the text's token into the icons.
    pub token: Branch,
    /// The first bytes of that function.
    pub token_start: &'static [u8],
    /// The calls, one for each of a widget's two slots, of the function
    /// giving the icon of the inputs a list of input-system keys names.
    pub by_key: [Branch; 2],
    /// The first bytes of that function.
    pub by_key_start: &'static [u8],
    /// The calls of the function giving the icon of the input a name's
    /// hash names.
    pub by_name: [Branch; 2],
    /// The first bytes of that function.
    pub by_name_start: &'static [u8],
    /// The calls of the function giving the icon of the input of a number.
    pub by_number: [Branch; 2],
    /// The first bytes of that function.
    pub by_number_start: &'static [u8],
    /// The table of the hashes of the inputs' names, four bytes each, by
    /// input number.
    pub names: usize,
    /// How many inputs that table holds.
    pub inputs: usize,
    /// The input system's key of each input, four bytes each by input
    /// number: a halfword index and an owner byte.
    pub keys: usize,
}

/// Inputs whose names' hashes the name table of a known build holds, by
/// number: checked before the table is used.
const NAMED_CHECKS: [(usize, &str); 4] = [
    (48, "INPUT_SPRINT"),
    (50, "INPUT_ENTER"),
    (169, "INPUT_VEH_EXIT"),
    (396, "INPUT_FRONTEND_ACCEPT"),
];

/// The hash the game names its inputs and screens by: one-at-a-time over
/// the name in lower case.
#[must_use]
pub const fn name_hash(name: &str) -> u32 {
    let bytes = name.as_bytes();
    let mut value: u32 = 0;
    let mut at = 0;
    while at < bytes.len() {
        value = value.wrapping_add(bytes[at].to_ascii_lowercase() as u32);
        value = value.wrapping_add(value << 10);
        value ^= value >> 6;
        at += 1;
    }
    value = value.wrapping_add(value << 3);
    value ^= value >> 11;
    value.wrapping_add(value << 15)
}

/// The prompt sites of build 1.0.2.1.
const PROMPTS_1_0_2_1: PromptSites = PromptSites {
    movie_address_slot: 0x62F_3388,
    movie_address: 0x1A3_0040,
    movie_address_start: &[
        0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40, 0x48, 0x89, 0xD6,
    ],
    assign_text: 0xEB_BA60,
    assign_text_start: &[
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCE, 0x48, 0x85, 0xD2,
    ],
    draw_icons: Branch {
        site: 0x1BE_3FC7,
        bytes: [0xE8, 0xB4, 0xED, 0xE6, 0x00],
        target: 0x2A5_2D80,
    },
    draw_icons_start: &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
    ],
    bind_icon: [
        Branch {
            site: 0x227_0C87,
            bytes: [0xE8, 0xD4, 0x65, 0x4B, 0x03],
            target: 0x572_7260,
        },
        Branch {
            site: 0x227_0D81,
            bytes: [0xE8, 0xDA, 0x64, 0x4B, 0x03],
            target: 0x572_7260,
        },
        Branch {
            site: 0x572_7186,
            bytes: [0xE8, 0xD5, 0x00, 0x00, 0x00],
            target: 0x572_7260,
        },
        Branch {
            site: 0x572_71AA,
            bytes: [0xE9, 0xB1, 0x00, 0x00, 0x00],
            target: 0x572_7260,
        },
    ],
    bind_icon_start: &[
        0x48, 0x83, 0xEC, 0x28, 0x0F, 0xB6, 0xC2, 0x48, 0x6B, 0xC0, 0x7C,
    ],
    refresh: Branch {
        site: 0x223_3002,
        bytes: [0xE8, 0x79, 0xFC, 0xFF, 0xFF],
        target: 0x223_2C80,
    },
    refresh_start: &[0xC6, 0x05, 0xCA, 0x84, 0x94, 0x08, 0x00, 0xC3],
    controls_changed: 0xAB7_B151,
    named: NamedSites {
        token: Branch {
            site: 0x1BE_3E06,
            bytes: [0xE8, 0xF5, 0x8A, 0xF8, 0x03],
            target: 0x5B6_C900,
        },
        token_start: &[
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81,
            0xEC, 0x48, 0x01, 0x00, 0x00,
        ],
        by_key: [
            Branch {
                site: 0x572_71D0,
                bytes: [0xE8, 0xDB, 0xAA, 0xB4, 0xFC],
                target: 0x227_1CB0,
            },
            Branch {
                site: 0x572_71F8,
                bytes: [0xE8, 0xB3, 0xAA, 0xB4, 0xFC],
                target: 0x227_1CB0,
            },
        ],
        by_key_start: &[
            0x56, 0x57, 0x48, 0x81, 0xEC, 0xD8, 0x00, 0x00, 0x00, 0x8B, 0x79, 0x18, 0x48, 0x89,
            0xCE,
        ],
        by_name: [
            Branch {
                site: 0x572_7205,
                bytes: [0xE8, 0x06, 0xAB, 0xB4, 0xFC],
                target: 0x227_1D10,
            },
            Branch {
                site: 0x572_7232,
                bytes: [0xE8, 0xD9, 0xAA, 0xB4, 0xFC],
                target: 0x227_1D10,
            },
        ],
        by_name_start: &[
            0x56, 0x57, 0x48, 0x81, 0xEC, 0xD8, 0x00, 0x00, 0x00, 0x48, 0x8D, 0x7C, 0x24, 0x28,
            0x89, 0xCE,
        ],
        by_number: [
            Branch {
                site: 0x572_721F,
                bytes: [0xE8, 0x6C, 0xAB, 0xB4, 0xFC],
                target: 0x227_1D90,
            },
            Branch {
                site: 0x572_724C,
                bytes: [0xE8, 0x3F, 0xAB, 0xB4, 0xFC],
                target: 0x227_1D90,
            },
        ],
        by_number_start: &[
            0x56, 0x57, 0x48, 0x81, 0xEC, 0xD8, 0x00, 0x00, 0x00, 0x48, 0x8D, 0x7C, 0x24, 0x28,
            0x89, 0xCE,
        ],
        names: 0x619_1240,
        inputs: 858,
        keys: 0xAB7_A320,
    },
};

/// The prompt sites of the build whose executable hashes to `blake3`, any
/// case; `None` for a build Ravana does not know.
pub fn prompts(blake3: &str) -> Option<&'static PromptSites> {
    let build = identity::identify(blake3)?;
    (build.version == "1.0.2.1").then_some(&PROMPTS_1_0_2_1)
}

impl PromptSites {
    /// Checks every site of the image at `base` with `holds`, which says
    /// whether the bytes at an address are the ones given: the first
    /// difference found, as its offset from the base, or `None` when all
    /// are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        let slot = (base + self.movie_address).to_le_bytes();
        let mut expected: Vec<(usize, &[u8])> = vec![
            (self.movie_address_slot, &slot),
            (self.movie_address, self.movie_address_start),
            (self.assign_text, self.assign_text_start),
            (self.draw_icons.site, &self.draw_icons.bytes),
            (self.draw_icons.target, self.draw_icons_start),
            (self.bind_icon[0].target, self.bind_icon_start),
            (self.refresh.site, &self.refresh.bytes),
            (self.refresh.target, self.refresh_start),
        ];
        expected.extend(
            self.bind_icon
                .iter()
                .map(|branch| (branch.site, &branch.bytes[..])),
        );
        let branches = [&self.draw_icons, &self.refresh]
            .into_iter()
            .chain(&self.bind_icon);
        for branch in branches {
            if branch.target != branch_target(branch) {
                return Some(branch.site);
            }
        }
        let [_, _, a, b, c, d, _, _] = *self.refresh_start else {
            return Some(self.refresh.target);
        };
        let stored =
            self.refresh.target.wrapping_add(7).wrapping_add_signed(
                isize::try_from(i32::from_le_bytes([a, b, c, d])).unwrap_or(0),
            );
        if stored != self.controls_changed {
            return Some(self.refresh.target);
        }
        expected
            .into_iter()
            .find(|(offset, bytes)| !holds(base + offset, bytes))
            .map(|(offset, _)| offset)
    }
}

impl NamedSites {
    /// Every branch, the function it goes to and that function's first
    /// bytes.
    fn branches(&self) -> [(&Branch, &'static [u8]); 7] {
        [
            (&self.token, self.token_start),
            (&self.by_key[0], self.by_key_start),
            (&self.by_key[1], self.by_key_start),
            (&self.by_name[0], self.by_name_start),
            (&self.by_name[1], self.by_name_start),
            (&self.by_number[0], self.by_number_start),
            (&self.by_number[1], self.by_number_start),
        ]
    }

    /// Checks every site of the image at `base` with `holds`, as
    /// [`PromptSites::verify`] does, and the name table's known entries:
    /// the first difference found, as its offset from the base, or `None`
    /// when all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        for (branch, start) in self.branches() {
            if branch.target != branch_target(branch) {
                return Some(branch.site);
            }
            if !holds(base + branch.site, &branch.bytes) {
                return Some(branch.site);
            }
            if !holds(base + branch.target, start) {
                return Some(branch.target);
            }
        }
        NAMED_CHECKS
            .iter()
            .map(|(number, name)| (self.names + 4 * number, name_hash(name)))
            .find(|(offset, hash)| !holds(base + offset, &hash.to_le_bytes()))
            .map(|(offset, _)| offset)
    }
}

/// Where a branch's bytes lead, as an offset from the base.
fn branch_target(branch: &Branch) -> usize {
    let [_, a, b, c, d] = branch.bytes;
    let offset = i32::from_le_bytes([a, b, c, d]);
    branch
        .site
        .wrapping_add(5)
        .wrapping_add_signed(isize::try_from(offset).unwrap_or(0))
}

/// The input sites of the build whose executable hashes to `blake3`, any
/// case; `None` for a build Ravana does not know.
pub fn input(blake3: &str) -> Option<&'static InputSites> {
    let build = identity::identify(blake3)?;
    (build.version == "1.0.2.1").then_some(&RETAIL_1_0_2_1)
}

#[cfg(test)]
mod tests {
    use super::{PROMPTS_1_0_2_1, SCREENS, input, name_hash, prompts};
    use crate::identity::KNOWN_BUILDS;

    /// Every known build has its sites, and an unknown hash none.
    #[test]
    fn every_known_build_has_sites() {
        for build in KNOWN_BUILDS {
            let sites = input(build.blake3).unwrap();
            assert!(sites.frontend > 0x100_0000 && sites.input_owner < 0xB00_0000);
        }
        assert!(input("00").is_none());
    }

    /// The prompt sites' branches lead to their functions; a site that
    /// holds other bytes is named by the check.
    #[test]
    fn prompt_sites_check() {
        for build in KNOWN_BUILDS {
            assert!(prompts(build.blake3).is_some());
        }
        assert!(prompts("00").is_none());
        let sites = &PROMPTS_1_0_2_1;
        assert_eq!(sites.verify(0x1_4000_0000, |_, _| true), None);
        let draw = 0x1_4000_0000 + sites.draw_icons.site;
        let found = sites.verify(0x1_4000_0000, |address, _| address != draw);
        assert_eq!(found, Some(sites.draw_icons.site));
    }

    /// The screen hashes are the game's lowercase name hashes.
    #[test]
    fn screen_hashes() {
        assert_eq!(name_hash("hud_quick_select"), SCREENS.quick_select);
        assert_eq!(name_hash("pause_menu"), SCREENS.pause_menu);
        assert_eq!(name_hash("shop_menu"), SCREENS.shop_menu);
        assert_eq!(name_hash("MAP"), SCREENS.map);
        assert_eq!(name_hash("CELLPHONE"), SCREENS.cellphone);
        assert_eq!(name_hash("HOME_MENU"), SCREENS.home_menu);
        assert_eq!(name_hash("CREDITS"), SCREENS.credits);
    }

    /// Input names hash as the game's table holds them, case aside.
    #[test]
    fn input_name_hashes() {
        assert_eq!(name_hash("INPUT_SPRINT"), 0x8FFC_75D6);
        assert_eq!(name_hash("INPUT_ENTER"), 0xCEFD_9220);
        assert_eq!(name_hash("input_enter"), name_hash("INPUT_ENTER"));
        assert_eq!(name_hash("INPUT_VEH_EXIT"), 0xFEFA_B9B4);
        assert_eq!(name_hash("INPUT_FRONTEND_ACCEPT"), 0xC7B5_340A);
    }

    /// The named sites' branches lead to their functions; a call, a
    /// function or a name of the table that holds other bytes is named by
    /// the check.
    #[test]
    fn named_sites_check() {
        let base = 0x1_4000_0000;
        let named = &PROMPTS_1_0_2_1.named;
        assert_eq!(named.verify(base, |_, _| true), None);
        let token = base + named.token.site;
        assert_eq!(
            named.verify(base, |address, _| address != token),
            Some(named.token.site)
        );
        let target = base + named.by_number[1].target;
        assert_eq!(
            named.verify(base, |address, _| address != target),
            Some(named.by_number[1].target)
        );
        let enter = base + named.names + 4 * 50;
        assert_eq!(
            named.verify(base, |address, bytes| address != enter
                || bytes == 0xCEFD_9220_u32.to_le_bytes()),
            None
        );
        assert_eq!(
            named.verify(base, |address, _| address != enter),
            Some(named.names + 4 * 50)
        );
        for branch in named.by_key.iter().chain(&named.by_name) {
            assert_eq!(super::branch_target(branch), branch.target);
        }
        assert!(named.inputs > 396 && named.keys > named.names);
    }
}
