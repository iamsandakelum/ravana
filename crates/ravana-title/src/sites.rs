//! Where a known build keeps the state the input system reads: offsets
//! from the image's base of the game's own globals, and the name hashes of
//! the screens it looks up. Every value here is data the game writes;
//! nothing is patched through it.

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
};

/// The input sites of the build whose executable hashes to `blake3`, any
/// case; `None` for a build Ravana does not know.
pub fn input(blake3: &str) -> Option<&'static InputSites> {
    let build = identity::identify(blake3)?;
    (build.version == "1.0.2.1").then_some(&RETAIL_1_0_2_1)
}

#[cfg(test)]
mod tests {
    use super::{SCREENS, input};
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

    /// The screen hashes are the game's lowercase name hashes.
    #[test]
    fn screen_hashes() {
        let hash = |name: &str| {
            let mut value: u32 = 0;
            for byte in name.to_ascii_lowercase().bytes() {
                value = value.wrapping_add(u32::from(byte));
                value = value.wrapping_add(value << 10);
                value ^= value >> 6;
            }
            value = value.wrapping_add(value << 3);
            value ^= value >> 11;
            value.wrapping_add(value << 15)
        };
        assert_eq!(hash("hud_quick_select"), SCREENS.quick_select);
        assert_eq!(hash("pause_menu"), SCREENS.pause_menu);
        assert_eq!(hash("shop_menu"), SCREENS.shop_menu);
        assert_eq!(hash("MAP"), SCREENS.map);
        assert_eq!(hash("CELLPHONE"), SCREENS.cellphone);
        assert_eq!(hash("HOME_MENU"), SCREENS.home_menu);
        assert_eq!(hash("CREDITS"), SCREENS.credits);
    }
}
