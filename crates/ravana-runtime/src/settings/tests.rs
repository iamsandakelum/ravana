//! Tests of the game's settings chosen by `RAVANA_GAME_SETTINGS` and
//! written into a settings block of the test's own, at the known build's
//! offsets.

use ravana_title::hooks::{BLOCK_SIZE, GameSetting};
use ravana_title::identity::KNOWN_BUILDS;

use super::{chosen, held, put};

/// The settings the known build offers.
fn offered() -> &'static [GameSetting] {
    ravana_title::hooks::hooks(KNOWN_BUILDS[0].blake3)
        .unwrap()
        .settings
        .offered
}

/// Pairs are read by key in any case and by a choice's text or number,
/// spaces around each part allowed, a key named twice taking its last
/// value; a pair that is not `key=value`, names no setting or no choice of
/// its setting is refused, the rest still chosen.
#[test]
fn pairs_choose_settings_and_refuse_the_rest() {
    let text = " Water=low, motion_blur = OFF,object_distance=1.50,,water=HIGH, \
                fog=thick, volumetrics=extreme, lens_flare_shift";
    let (picked, refused) = chosen(text, offered());
    let picked: Vec<(&str, u32)> = picked
        .iter()
        .map(|(setting, choice)| (setting.key, choice.bits))
        .collect();
    assert_eq!(
        picked,
        [
            ("motion_blur", 0),
            ("object_distance", 1.5_f32.to_bits()),
            ("water", 2)
        ]
    );
    assert_eq!(refused.len(), 3);
    assert!(refused[0].starts_with("fog: no such setting"));
    assert!(refused[1].starts_with("volumetrics=extreme: not one of low, medium"));
    assert!(refused[2].starts_with("lens_flare_shift: not key=value"));
    assert_eq!(chosen("", offered()), (Vec::new(), Vec::new()));
}

/// Each chosen setting is written at its offset in its own width, a switch
/// in one byte, every other byte left as it was, and what each held before
/// is told beside what it holds now.
#[test]
fn chosen_settings_are_written_in_their_width() {
    let (picked, _) = chosen(
        "water=low,tinted_shadows=off,vehicle_bias=-0.5,gamma=20",
        offered(),
    );
    let mut block = vec![0xAA_u8; BLOCK_SIZE];
    let water = picked[0].0.at;
    block[water..water + 4].copy_from_slice(&3_i32.to_le_bytes());
    let tinted = picked[1].0.at;
    block[tinted] = 1;
    let stock = block.clone();
    let told = put(&mut block, &picked);
    assert_eq!(told[0], "water low (the game's ultra)");
    assert_eq!(told[1], "tinted_shadows off (the game's on)");
    assert!(told[2].starts_with("vehicle_bias -0.5 (the game's "));
    assert!(told[3].starts_with("gamma 20 (the game's "));
    assert_eq!(&block[water..water + 4], &0_i32.to_le_bytes());
    assert_eq!(block[tinted], 0);
    let bias = picked[2].0.at;
    assert_eq!(&block[bias..bias + 4], &(-0.5_f32).to_le_bytes());
    let gamma = picked[3].0.at;
    assert_eq!(&block[gamma..gamma + 4], &20_u32.to_le_bytes());
    let written = [(water, 4), (tinted, 1), (bias, 4), (gamma, 4)];
    for (index, (&now, &was)) in block.iter().zip(&stock).enumerate() {
        if !written
            .iter()
            .any(|&(at, width)| (at..at + width).contains(&index))
        {
            assert_eq!(now, was, "byte {index:#x}");
        }
    }
}

/// Every offered setting is told as the block holds it, by its choice's
/// text, so the first block's line gives the game's own value of each, the
/// Series X value beside it where that is known and differs.
#[test]
fn the_game_own_settings_are_told_as_held() {
    let offered = offered();
    let mut block = vec![0_u8; BLOCK_SIZE];
    let water = offered.iter().find(|s| s.key == "water").unwrap();
    block[water.at..water.at + 4].copy_from_slice(&2_i32.to_le_bytes());
    let told = held(&block, offered);
    assert_eq!(told.len(), offered.len());
    for pair in [
        "water=high",
        "gamma=0 (Series X 15)",
        "motion_blur=off (Series X on)",
        "level_bias=0",
    ] {
        assert!(told.iter().any(|told| told == pair), "{pair}");
    }
}
