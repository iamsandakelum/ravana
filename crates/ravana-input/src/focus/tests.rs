//! The gate against made-up streams of strokes, focus changes and what
//! Windows says is down, one case for each way of leaving the game and
//! coming back.

use super::{Gate, Switch};
use crate::key::{self, KEYS, Key, Stroke};
use crate::mapper::Event;

/// The key named `name`.
fn key(name: &str) -> Key {
    Key::named(name).unwrap()
}

/// Nothing held by `RAVANA_PRESS`.
fn unasked() -> Vec<bool> {
    vec![false; KEYS]
}

/// A gate with the window in front.
fn in_front() -> Gate {
    let mut gate = Gate::new();
    let mut events = Vec::new();
    assert_eq!(
        gate.follow(true, |_| false, &unasked(), &mut events),
        Switch::Back
    );
    assert_eq!(events, []);
    gate
}

/// The events `strokes` give through `gate`.
fn feed(gate: &mut Gate, strokes: &[Stroke]) -> Vec<Event> {
    strokes
        .iter()
        .filter_map(|&stroke| gate.stroke(stroke))
        .collect()
}

/// The window loses the keyboard and mouse: the events it gives.
fn away(gate: &mut Gate) -> Vec<Event> {
    let mut events = Vec::new();
    assert_eq!(
        gate.follow(false, |_| false, &unasked(), &mut events),
        Switch::Lost
    );
    events
}

/// The window comes back, Windows saying the keys of `down` are down.
fn back(gate: &mut Gate, down: &[Key]) {
    let mut events = Vec::new();
    assert_eq!(
        gate.follow(true, |key| down.contains(&key), &unasked(), &mut events),
        Switch::Back
    );
    assert_eq!(events, []);
}

/// W held, the Windows key pressed and the Start menu opened: W is let go
/// at once; W let go while away, and the Windows key, reach the game as
/// nothing; back with nothing down, nothing is held and W counts again.
#[test]
fn the_windows_key_lets_go_and_comes_back_clean() {
    let mut gate = in_front();
    let windows = Key::scan(0x5B, true);
    assert_eq!(
        feed(&mut gate, &[Stroke::Down(key("W"))]),
        [Event::Down(key("W"))]
    );
    feed(&mut gate, &[Stroke::Down(windows), Stroke::Up(windows)]);
    assert_eq!(away(&mut gate), [Event::Up(key("W"))]);
    assert_eq!(feed(&mut gate, &[Stroke::Up(key("W"))]), []);
    back(&mut gate, &[]);
    assert!(gate.held().iter().all(|held| !held));
    assert_eq!(
        feed(&mut gate, &[Stroke::Down(key("W"))]),
        [Event::Down(key("W"))]
    );
}

/// Alt+Tab away and Alt+Tab back with W held throughout: everything held
/// is let go at the loss, and as the window comes back with Alt and W
/// still down, neither reaches the game, W's repeats included, until each
/// has gone up and down again; Tab let go before the return never counts.
#[test]
fn alt_tab_leaks_nothing_either_way() {
    let mut gate = in_front();
    feed(
        &mut gate,
        &[
            Stroke::Down(key("W")),
            Stroke::Down(key::LALT),
            Stroke::Down(key::TAB),
        ],
    );
    let let_go = away(&mut gate);
    for held in [key("W"), key::LALT, key::TAB] {
        assert!(let_go.contains(&Event::Up(held)), "{held:?}");
    }
    back(&mut gate, &[key::LALT, key("W")]);
    let repeats = [Stroke::Down(key("W")), Stroke::Down(key("W"))];
    assert_eq!(feed(&mut gate, &repeats), []);
    assert_eq!(
        feed(&mut gate, &[Stroke::Up(key::TAB), Stroke::Up(key::LALT)]),
        []
    );
    assert_eq!(
        feed(&mut gate, &[Stroke::Down(key::LALT)]),
        [Event::Down(key::LALT)]
    );
    assert_eq!(feed(&mut gate, &[Stroke::Up(key("W"))]), []);
    assert_eq!(
        feed(&mut gate, &[Stroke::Down(key("W"))]),
        [Event::Down(key("W"))]
    );
}

/// A key pressed and held while the window is behind another never
/// reaches the game, before or after the window comes back.
#[test]
fn keys_held_in_the_background_never_reach_the_game() {
    let mut gate = in_front();
    away(&mut gate);
    assert_eq!(feed(&mut gate, &[Stroke::Down(key("Space"))]), []);
    back(&mut gate, &[key("Space")]);
    assert_eq!(feed(&mut gate, &[Stroke::Down(key("Space"))]), []);
    assert_eq!(gate.waiting().collect::<Vec<_>>(), [key("Space")]);
    assert_eq!(feed(&mut gate, &[Stroke::Up(key("Space"))]), []);
    assert_eq!(gate.waiting().count(), 0);
}

/// A mouse button held is let go at the loss; the click that brings the
/// window back waits for its release and never reaches the game; the
/// wheel's notches are the host's to drop while away.
#[test]
fn mouse_buttons_go_the_same_way() {
    let mut gate = in_front();
    let left = Key::mouse(1);
    let right = Key::mouse(2);
    feed(&mut gate, &[Stroke::Down(left), Stroke::Down(right)]);
    let let_go = away(&mut gate);
    assert!(let_go.contains(&Event::Up(left)) && let_go.contains(&Event::Up(right)));
    back(&mut gate, &[left]);
    assert_eq!(feed(&mut gate, &[Stroke::Down(left)]), []);
    assert_eq!(feed(&mut gate, &[Stroke::Up(left)]), []);
    assert_eq!(feed(&mut gate, &[Stroke::Down(left)]), [Event::Down(left)]);
    assert_eq!(
        feed(&mut gate, &[Stroke::Down(right)]),
        [Event::Down(right)]
    );
}

/// Ctrl+Alt+Del, the lock screen or a consent prompt: Raw Input never sees
/// the keys let go there; W, let go at the loss, is not held on the way
/// back when Windows says it is up, and when Windows wrongly still says it
/// is down, it waits only until Windows says it is up.
#[test]
fn the_secure_desktop_restores_cleanly() {
    let mut gate = in_front();
    feed(
        &mut gate,
        &[
            Stroke::Down(key("W")),
            Stroke::Down(key::LCTRL),
            Stroke::Down(key::LALT),
        ],
    );
    assert_eq!(away(&mut gate).len(), 3);
    back(&mut gate, &[]);
    assert_eq!(gate.waiting().count(), 0);
    assert_eq!(
        feed(&mut gate, &[Stroke::Down(key("W"))]),
        [Event::Down(key("W"))]
    );
    away(&mut gate);
    back(&mut gate, &[key("W")]);
    assert_eq!(feed(&mut gate, &[Stroke::Down(key("W"))]), []);
    assert_eq!(gate.wake_up(|_| false), 0);
    assert_eq!(gate.wake_up(|up| up == key("W")), 1);
    assert_eq!(
        feed(&mut gate, &[Stroke::Down(key("W"))]),
        [Event::Down(key("W"))]
    );
}

/// Keys `RAVANA_PRESS` holds stay held through a loss, its own presses
/// never let go by the gate, and a loss told by the window's messages
/// counts once however many steps follow.
#[test]
fn asked_keys_and_told_losses() {
    let mut gate = in_front();
    feed(&mut gate, &[Stroke::Down(key("W")), Stroke::Down(key("S"))]);
    let mut asked = unasked();
    asked[key("S").index()] = true;
    let mut events = Vec::new();
    gate.follow(false, |_| false, &asked, &mut events);
    assert_eq!(events, [Event::Up(key("W"))]);
    assert!(gate.told_away(1));
    assert!(!gate.told_away(1));
    assert!(gate.told_away(3));
    let mut same = Vec::new();
    assert_eq!(
        gate.follow(false, |_| false, &asked, &mut same),
        Switch::Same
    );
    assert_eq!(same, []);
}

/// Nothing reaches the game while away, and a release of a key the game
/// never saw held gives nothing.
#[test]
fn nothing_counts_while_away() {
    let mut gate = Gate::new();
    assert_eq!(
        feed(&mut gate, &[Stroke::Down(key("A")), Stroke::Up(key("A"))]),
        []
    );
    let mut gate = in_front();
    assert_eq!(feed(&mut gate, &[Stroke::Up(key("A"))]), []);
    assert!(!gate.let_go(key("A")));
    feed(&mut gate, &[Stroke::Down(key("A"))]);
    assert!(gate.holds(key("A")));
    assert!(gate.let_go(key("A")));
    assert!(!gate.holds(key("A")));
}
