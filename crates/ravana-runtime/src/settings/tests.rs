//! Tests of the game's settings chosen by `RAVANA_GAME_SETTINGS` and
//! written into a settings block of the test's own, at the known build's
//! offsets, and of changes while the game runs handed to a settings
//! manager of the test's own.

use ravana_title::hooks::{BLOCK_SIZE, GameSetting, LiveChanges};
use ravana_title::identity::KNOWN_BUILDS;

use super::{Handed, Live, change, changed, chosen, hand_over, held, live, put, with_async_off};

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
    assert_eq!(refused[0], "`fog` is none of the game's settings");
    assert!(refused[1].starts_with("`volumetrics` takes low, medium"));
    assert_eq!(refused[2], "`lens_flare_shift` is not key=value");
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
        "water=high (Series X max)",
        "gamma=0 (Series X 15)",
        "motion_blur=off (Series X on)",
        "level_bias=0",
    ] {
        assert!(told.iter().any(|told| told == pair), "{pair}");
    }
}

/// The known build's way to take a change while the game runs.
fn changes() -> LiveChanges {
    ravana_title::hooks::hooks(KNOWN_BUILDS[0].blake3)
        .unwrap()
        .settings
        .live
}

/// Where the fake manager keeps its vtable.
const VTABLE: usize = 0x3000;

/// As the game's set does with a block that changes nothing its renderer
/// is made again for: a copy of it waits as the pending block, its flag up.
extern "system" fn fake_set(manager: usize, block: usize) -> u8 {
    let live = changes();
    let mut copy = vec![0_u8; BLOCK_SIZE];
    assert!(ravana_sys::safe::read(block, &mut copy));
    assert!(ravana_sys::safe::write(manager + live.pending, &copy));
    assert!(ravana_sys::safe::write(manager + live.pending_flag, &[1]));
    1
}

/// Some other function of the manager's.
extern "system" fn not_the_set(_manager: usize, _block: usize) -> u8 {
    0
}

/// A fake manager in memory of the test's own, its vtable holding `set` in
/// the build's slot; none when the memory cannot be had.
fn manager(set: usize) -> Option<usize> {
    ravana_sys::safe::install();
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_8000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, 64 << 10, 0x3000, 0x04, placement).ok()?;
    let vtable = memory + VTABLE;
    assert!(ravana_sys::safe::write(memory, &vtable.to_le_bytes()));
    assert!(ravana_sys::safe::write(
        vtable + changes().slot,
        &set.to_le_bytes()
    ));
    Some(memory)
}

/// Changes go to the manager's own set in a copy of its current block with
/// each change written in, every other byte as the current block holds it;
/// none is handed over while a block of the game's waits, pending or for a
/// frame reset, and none to a vtable whose slot leads anywhere but the set.
#[test]
fn changes_are_handed_to_the_managers_set() {
    let set = fake_set as *const () as usize;
    let Some(manager) = manager(set) else {
        return;
    };
    let live = Live {
        current: 0x848,
        changes: changes(),
        set,
    };
    let water = *offered().iter().find(|s| s.key == "water").unwrap();
    let mut current = vec![0x5A_u8; BLOCK_SIZE];
    current[water.at..water.at + 4].copy_from_slice(&3_i32.to_le_bytes());
    assert!(ravana_sys::safe::write(manager + live.current, &current));
    assert_eq!(
        hand_over(manager, &live, &[(water, 0)]),
        Handed::Given(true)
    );
    let mut pending = vec![0_u8; BLOCK_SIZE];
    assert!(ravana_sys::safe::read(
        manager + live.changes.pending,
        &mut pending
    ));
    let mut wanted = current.clone();
    wanted[water.at..water.at + 4].copy_from_slice(&0_i32.to_le_bytes());
    assert_eq!(pending, wanted);
    assert_eq!(hand_over(manager, &live, &[(water, 1)]), Handed::Held);
    assert!(ravana_sys::safe::write(
        manager + live.changes.pending_flag,
        &[0]
    ));
    assert!(ravana_sys::safe::write(
        manager + live.changes.restart_flag,
        &[1]
    ));
    assert_eq!(hand_over(manager, &live, &[(water, 1)]), Handed::Held);
    assert!(ravana_sys::safe::write(
        manager + live.changes.restart_flag,
        &[0]
    ));
    let other = not_the_set as *const () as usize;
    let slot = manager + VTABLE + live.changes.slot;
    assert!(ravana_sys::safe::write(slot, &other.to_le_bytes()));
    assert_eq!(hand_over(manager, &live, &[(water, 1)]), Handed::Refused);
}

/// A change names its setting by key in any case and takes a choice of
/// it, or the game's own value from its first block; a key no setting has,
/// a value its setting does not take, or the game's own value before its
/// first block is refused, with why.
#[test]
fn changes_take_a_choice_or_the_game_own_value() {
    let offered = offered();
    let index = offered.iter().position(|s| s.key == "motion_blur").unwrap();
    let mut own = vec![0_u32; offered.len()];
    own[index] = 1;
    let (setting, choice, value) =
        changed(offered, Some(&own), "Motion_Blur", Some("off")).unwrap();
    assert_eq!(
        (setting.key, choice.map(|choice| choice.bits), value),
        ("motion_blur", Some(0), 0)
    );
    let (setting, choice, value) = changed(offered, Some(&own), " motion_blur ", None).unwrap();
    assert_eq!((setting.key, choice, value), ("motion_blur", None, 1));
    assert_eq!(
        changed(offered, Some(&own), "fog", None).unwrap_err(),
        "`fog` is none of the game's settings"
    );
    assert!(changed(offered, None, "motion_blur", None).is_err());
    assert!(
        changed(offered, Some(&own), "motion_blur", Some("sideways"))
            .unwrap_err()
            .starts_with("`motion_blur` takes")
    );
}

/// Where the game's settings take no change while it runs, the settings
/// manager's check not taken over, a change is refused and waits for the
/// next start.
#[test]
fn a_change_waits_for_the_next_start_without_the_live_path() {
    assert!(!live());
    let refused = change("water", Some("low")).unwrap_err();
    assert!(refused.contains("next start"));
}

/// The game's own async compute is set off when wanted and not named, kept
/// as named when the settings name it, and left alone when not wanted.
#[test]
fn async_compute_goes_off_unless_named_or_unwanted() {
    let offered = offered();
    let off = |picked: &super::Picked| {
        picked
            .iter()
            .find(|(setting, _)| setting.key == "async_compute")
            .map(|(setting, choice)| setting.choice("off") == Some(*choice))
    };
    let mut picked = chosen("water=low", offered).0;
    with_async_off(&mut picked, offered, true);
    assert_eq!(off(&picked), Some(true));
    assert_eq!(picked.len(), 2);
    let mut named = chosen("async_compute=on", offered).0;
    with_async_off(&mut named, offered, true);
    assert_eq!(off(&named), Some(false));
    assert_eq!(named.len(), 1);
    let mut unwanted = chosen("water=low", offered).0;
    with_async_off(&mut unwanted, offered, false);
    assert_eq!(off(&unwanted), None);
}
