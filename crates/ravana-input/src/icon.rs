//! The game's prompt icons by number, and the controls each shows: a
//! button, a stick's direction, or a few of them drawn as one (both of a
//! stick's axes, the whole d-pad). Prompts ask the table which keys stand
//! for each.

use crate::action::{Control, Kind};
use crate::bindings::Table;
use crate::key::Key;
use crate::layer::Stack;

/// The d-pad's four directions.
const DPAD: [Control; 4] = [Control::Up, Control::Down, Control::Left, Control::Right];

/// The left stick's four directions.
const LEFT: [Control; 4] = [
    Control::LeftStickUp,
    Control::LeftStickDown,
    Control::LeftStickLeft,
    Control::LeftStickRight,
];

/// The right stick's four directions.
const RIGHT: [Control; 4] = [
    Control::RightStickUp,
    Control::RightStickDown,
    Control::RightStickLeft,
    Control::RightStickRight,
];

/// Every icon number the game draws for the pad.
pub const ICONS: [i32; 38] = [
    4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,
    29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 58, 59,
];

/// The controls icon `number` shows, in the order they are drawn; `None`
/// for a number that is not a pad icon.
#[must_use]
pub fn controls(number: i32) -> Option<&'static [Control]> {
    let controls: &'static [Control] = match number {
        4 => &DPAD[0..1],
        5 => &DPAD[1..2],
        6 => &DPAD[2..3],
        7 => &DPAD[3..4],
        8 | 9 => &DPAD,
        10 => &DPAD[0..2],
        11 => &DPAD[2..4],
        12 => &LEFT[0..1],
        13 => &LEFT[1..2],
        14 => &LEFT[2..3],
        15 => &LEFT[3..4],
        16 => &[Control::LeftStickPress],
        17 | 20 | 58 => &LEFT,
        18 => &LEFT[0..2],
        19 => &LEFT[2..4],
        21 => &RIGHT[0..1],
        22 => &RIGHT[1..2],
        23 => &RIGHT[2..3],
        24 => &RIGHT[3..4],
        25 => &[Control::RightStickPress],
        26 | 29 | 59 => &RIGHT,
        27 => &RIGHT[0..2],
        28 => &RIGHT[2..4],
        30 => &[Control::A],
        31 => &[Control::B],
        32 => &[Control::X],
        33 => &[Control::Y],
        34 => &[Control::LeftShoulder],
        35 => &[Control::LeftTrigger],
        36 => &[Control::RightShoulder],
        37 => &[Control::RightTrigger],
        38 => &[Control::Menu],
        39 => &[Control::View],
        _ => return None,
    };
    Some(controls)
}

/// The keys icon `number` stands for in `stack`, one for each control it
/// shows, pressed as `kind` when known; `None` when any of them has no
/// key that is right, so the icon stays the pad's.
#[must_use]
pub fn keys(table: &Table, stack: Stack, number: i32, kind: Option<Kind>) -> Option<Vec<Key>> {
    controls(number)?
        .iter()
        .map(|control| table.keycap(stack, *control, kind))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{ICONS, controls, keys};
    use crate::action::Kind;
    use crate::bindings::Table;
    use crate::key::Key;
    use crate::layer::{BASES, Layer, Stack};
    use crate::settings::Controls;

    /// Every pad icon shows controls; other numbers none.
    #[test]
    fn icons_show_controls() {
        for number in ICONS {
            assert!(controls(number).is_some_and(|shown| !shown.is_empty()));
        }
        for number in [-1, 0, 3, 40, 57, 60] {
            assert_eq!(controls(number), None);
        }
    }

    /// Under the defaults every icon has keys in menus, and in play every
    /// one but the controls no situation on foot uses; the stick the
    /// mouse moves shows the mouse.
    #[test]
    fn defaults_cover_the_icons() {
        let table = Table::build(&Controls::default()).unwrap();
        for number in ICONS {
            let menu = keys(
                &table,
                Stack::Exclusive(Layer::Menu),
                number,
                Some(Kind::Tap),
            );
            assert!(menu.is_some(), "menu icon {number}");
            let on_foot = keys(
                &table,
                Stack::Base(Layer::OnFoot, None),
                number,
                Some(Kind::Tap),
            );
            assert!(on_foot.is_some(), "on foot icon {number}");
        }
        let look = keys(&table, Stack::Base(Layer::OnFoot, None), 26, None).unwrap();
        assert_eq!(look, vec![Key::MOTION; 4]);
        let wasd = keys(&table, Stack::Base(Layer::OnFoot, None), 17, None).unwrap();
        let names: Vec<&str> = wasd.iter().map(|key| key.name()).collect();
        assert_eq!(names, ["W", "S", "A", "D"]);
        for base in BASES {
            let stack = Stack::Base(base, None);
            assert!(
                keys(&table, stack, 38, Some(Kind::Tap)).is_some(),
                "{base:?} pause"
            );
        }
    }

    /// Holding the aim on a person, the pad's A that talks shows Left
    /// Shift, its first key, as it did with sprint on A, and Y stays on F.
    #[test]
    fn aiming_talks_on_a_key() {
        let table = Table::build(&Controls::default()).unwrap();
        let aiming = Stack::Base(Layer::Aiming, None);
        let names = |number: i32| {
            keys(&table, aiming, number, None)
                .map(|keys| keys.iter().map(|key| key.name()).collect::<Vec<_>>())
        };
        assert_eq!(names(30), Some(vec!["LShift"]));
        assert_eq!(names(33), Some(vec!["F"]));
    }
}
