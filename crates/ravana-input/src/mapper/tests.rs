//! Tests of the state machine against a game that reads the pad twice a
//! frame at 30 frames a second, as the game does.

use super::{Delivery, Event, Mapper, Route};
use crate::action::Control;
use crate::bindings::Table;
use crate::context::{Context, Micros};
use crate::key::Key;
use crate::layer::{Layer, Stack};
use crate::layout::Layout;
use crate::pad::{self, Pad};
use crate::settings::{Aim, Controls, parse};

/// A step of the input thread.
const STEP: Micros = 4_000;

/// A frame of the game.
const FRAME: Micros = 33_333;

/// The mapper with a game reading what it publishes.
struct Run {
    /// The mapper.
    mapper: Mapper,
    /// The keys.
    table: Table,
    /// The situation.
    context: Context,
    /// The input thread's clock.
    now: Micros,
    /// The newest reading published.
    sequence: u64,
    /// The pad published last.
    last: Pad,
    /// When the game reads next.
    next_read: Micros,
    /// What the game has read.
    delivery: Delivery,
    /// Whether the game reads at all.
    reading: bool,
    /// Every pad published, with when.
    pads: Vec<(Micros, Pad)>,
}

impl Run {
    /// A run with the default keys in `stack`.
    fn new(stack: Stack) -> Self {
        Self::with(stack, &Controls::default())
    }

    /// A run with `controls` in `stack`, under the standard layout on foot
    /// and in vehicles, which these tests read buttons against.
    fn with(stack: Stack, controls: &Controls) -> Self {
        let mut controls = controls.clone();
        controls.settings.layout = Layout::Standard;
        controls.settings.vehicle_layout = Layout::Standard;
        let mut run = Self {
            mapper: Mapper::default(),
            table: Table::build(&controls).unwrap(),
            context: Context {
                stack,
                soft_menu: false,
            },
            now: 1_000_000,
            sequence: 1,
            last: Pad::default(),
            next_read: 1_000_000,
            delivery: Delivery::default(),
            reading: true,
            pads: Vec::new(),
        };
        run.step(&[]);
        run
    }

    /// One step with `events`.
    fn step(&mut self, events: &[Event]) -> Pad {
        if self.reading && self.now >= self.next_read {
            self.delivery = Delivery {
                sequence: self.sequence,
                at: self.now,
            };
            self.next_read += FRAME;
        }
        let pad = self
            .mapper
            .step(events, self.context, &self.table, self.now, self.delivery);
        if pad != self.last {
            self.sequence += 1;
            self.last = pad;
        }
        self.mapper.stamp(self.sequence);
        self.pads.push((self.now, pad));
        self.now += STEP;
        pad
    }

    /// Steps for `micros` with no events.
    fn wait(&mut self, micros: Micros) {
        let until = self.now + micros;
        while self.now < until {
            self.step(&[]);
        }
    }

    /// Moves to `stack`.
    fn switch(&mut self, stack: Stack) {
        self.context.stack = stack;
    }

    /// The times `bit` went down in the pads published, and for how long
    /// each time.
    fn presses(&self, bit: u32) -> Vec<Micros> {
        let mut presses = Vec::new();
        let mut since = None;
        for (at, pad) in &self.pads {
            match (pad.buttons & bit != 0, since) {
                (true, None) => since = Some(*at),
                (false, Some(start)) => {
                    presses.push(at - start);
                    since = None;
                }
                _ => {}
            }
        }
        if let Some(start) = since {
            presses.push(self.now - start);
        }
        presses
    }
}

/// Whether `value` is `wanted`, as the mapper sets it.
fn is(value: f32, wanted: f32) -> bool {
    (value - wanted).abs() < 1e-6
}

/// The key named `name`.
fn key(name: &str) -> Key {
    Key::named(name).unwrap()
}

/// Down and up of `name` in one step.
fn tap(name: &str) -> [Event; 2] {
    [Event::Down(key(name)), Event::Up(key(name))]
}

/// On foot, no overlay.
const ON_FOOT: Stack = Stack::Base(Layer::OnFoot, None);

/// Driving, no overlay.
const DRIVING: Stack = Stack::Base(Layer::Driving, None);

/// A tap shorter than a step lands once, held until the game has read
/// it on two frames.
#[test]
fn short_taps_land_once() {
    let mut run = Run::new(ON_FOOT);
    run.step(&tap("Space"));
    run.wait(400_000);
    let presses = run.presses(pad::X);
    assert_eq!(presses.len(), 1, "{presses:?}");
    assert!((45_000..200_000).contains(&presses[0]), "{presses:?}");
}

/// Space held from on foot into the driver's seat jumps and then lets go:
/// no handbrake until it is pressed again.
#[test]
fn held_buttons_do_not_change_meaning() {
    let mut run = Run::new(ON_FOOT);
    run.step(&[Event::Down(key("Space"))]);
    run.wait(200_000);
    run.switch(DRIVING);
    run.wait(400_000);
    assert_eq!(run.presses(pad::A), Vec::<Micros>::new());
    assert_eq!(run.last.buttons & pad::X, 0);
    run.step(&[Event::Up(key("Space"))]);
    run.step(&[Event::Down(key("Space"))]);
    run.wait(200_000);
    assert_eq!(run.last.buttons & pad::A, pad::A);
}

/// U pulls the left trigger halfway each time it goes down, 8 held with it
/// pulls further and 7 less, a whole sweep in 0.8 s, and letting U go lets
/// the trigger go; the right mouse button pulls it fully over a squeeze.
/// At the wheel O pulls the right trigger halfway, a gentle throttle, and
/// 9 eases it off.
#[test]
fn squeezes_pull_the_triggers_partway() {
    let mut run = Run::new(ON_FOOT);
    run.step(&[Event::Down(key("U"))]);
    run.wait(40_000);
    assert!(is(run.last.left_trigger, 0.5), "{}", run.last.left_trigger);
    run.step(&[Event::Down(key("8"))]);
    run.wait(200_000);
    let further = run.last.left_trigger;
    assert!((0.7..0.8).contains(&further), "{further}");
    run.step(&[Event::Up(key("8")), Event::Down(key("7"))]);
    run.wait(1_000_000);
    assert!(is(run.last.left_trigger, 0.0), "{}", run.last.left_trigger);
    run.step(&[Event::Up(key("7")), Event::Down(key("Mouse2"))]);
    run.wait(100_000);
    assert!(is(run.last.left_trigger, 1.0), "{}", run.last.left_trigger);
    run.step(&[Event::Up(key("Mouse2")), Event::Up(key("U"))]);
    run.wait(200_000);
    assert!(is(run.last.left_trigger, 0.0), "{}", run.last.left_trigger);
    run.step(&[Event::Down(key("U"))]);
    run.wait(40_000);
    assert!(is(run.last.left_trigger, 0.5), "{}", run.last.left_trigger);
    let mut driving = Run::new(DRIVING);
    driving.step(&[Event::Down(key("O"))]);
    driving.wait(40_000);
    assert!(
        is(driving.last.right_trigger, 0.5),
        "{}",
        driving.last.right_trigger
    );
    driving.step(&[Event::Down(key("9"))]);
    driving.wait(200_000);
    let eased = driving.last.right_trigger;
    assert!((0.2..0.3).contains(&eased), "{eased}");
    driving.step(&[Event::Up(key("O"))]);
    driving.wait(40_000);
    assert!(
        is(driving.last.right_trigger, 0.0),
        "{}",
        driving.last.right_trigger
    );
}

/// While a script reads both triggers, as a drill does, the left button
/// raises the right trigger gradually, about 0.8 of its travel a second,
/// and it falls at 0.6 once let go, where it otherwise pulls it fully at
/// once; O still holds it exactly halfway. The script's reading stopping
/// while the button holds the trigger, as the game's pulls that ask both
/// triggers held do now and then, leaves it rising and held, and once let
/// go the next press pulls it fully at once. A menu or a seat ends the
/// drill at once, and a trigger held then stays from the game until its
/// key lets go.
#[test]
fn a_drill_ramps_the_triggers() {
    let mut run = Run::new(ON_FOOT);
    run.mapper.drill(true, true);
    run.step(&[Event::Down(key("Mouse1"))]);
    run.wait(500_000);
    let raised = run.last.right_trigger;
    assert!((0.35..0.45).contains(&raised), "{raised}");
    run.step(&[Event::Up(key("Mouse1"))]);
    run.wait(250_000);
    let lowered = run.last.right_trigger;
    assert!((0.2..0.3).contains(&lowered), "{lowered}");
    run.step(&[Event::Down(key("O"))]);
    run.wait(40_000);
    assert!(
        is(run.last.right_trigger, 0.5),
        "{}",
        run.last.right_trigger
    );
    run.step(&[Event::Up(key("O")), Event::Down(key("Mouse1"))]);
    run.wait(100_000);
    let before = run.last.right_trigger;
    run.mapper.drill(false, true);
    run.wait(200_000);
    assert!(
        run.last.right_trigger > before,
        "held through the script's change: {} after {before}",
        run.last.right_trigger
    );
    run.wait(1_500_000);
    assert!(
        is(run.last.right_trigger, 1.0),
        "{}",
        run.last.right_trigger
    );
    run.step(&[Event::Up(key("Mouse1"))]);
    run.step(&[Event::Down(key("Mouse1"))]);
    run.wait(100_000);
    assert!(
        is(run.last.right_trigger, 1.0),
        "{}",
        run.last.right_trigger
    );
    run.step(&[Event::Up(key("Mouse1"))]);
    run.mapper.drill(true, true);
    run.wait(100_000);
    run.step(&[Event::Down(key("Mouse1"))]);
    run.wait(200_000);
    run.mapper.drill(true, false);
    run.wait(200_000);
    assert!(
        is(run.last.right_trigger, 0.0),
        "held over: {}",
        run.last.right_trigger
    );
    run.step(&[Event::Up(key("Mouse1"))]);
    run.step(&[Event::Down(key("Mouse1"))]);
    run.wait(100_000);
    assert!(
        is(run.last.right_trigger, 1.0),
        "{}",
        run.last.right_trigger
    );
}

/// The game's pull asks both triggers held and reads them now and then:
/// with the mouse buttons held through its reading starting and stopping,
/// both triggers stay held, never let go between.
#[test]
fn a_pull_read_now_and_then_keeps_both_triggers_held() {
    let mut run = Run::new(ON_FOOT);
    run.mapper.drill(true, true);
    run.step(&[Event::Down(key("Mouse1")), Event::Down(key("Mouse2"))]);
    run.wait(1_500_000);
    let mut lowest = [1.0_f32; 2];
    for reading in [false, true, false, true, false] {
        run.mapper.drill(reading, true);
        for _ in 0..10 {
            run.wait(100_000);
            lowest[0] = lowest[0].min(run.last.left_trigger);
            lowest[1] = lowest[1].min(run.last.right_trigger);
        }
    }
    assert!(lowest.iter().all(|&level| is(level, 1.0)), "{lowest:?}");
}

/// With empty hands the left button holds the melee button too, for as
/// long as it is held; without, it only attacks.
#[test]
fn the_left_button_can_punch() {
    let mut run = Run::new(ON_FOOT);
    run.mapper.route(&[Route {
        key: key("Mouse1"),
        control: Control::B,
        only: false,
    }]);
    run.step(&[Event::Down(key("Mouse1"))]);
    run.wait(60_000);
    assert_eq!(run.last.buttons & pad::B, pad::B);
    assert!(run.last.right_trigger > 0.5);
    run.step(&[Event::Up(key("Mouse1"))]);
    run.wait(200_000);
    assert_eq!(run.last.buttons & pad::B, 0);
    run.mapper.route(&[]);
    run.step(&[Event::Down(key("Mouse1"))]);
    run.wait(60_000);
    assert_eq!(run.last.buttons & pad::B, 0);
}

/// A key routed alone to another control holds that control and not its
/// own while held, as the dive key does; a tap of it lands once; with the
/// route gone it does what it did.
#[test]
fn a_routed_key_presses_only_its_route() {
    let mut run = Run::new(ON_FOOT);
    run.mapper.route(&[Route {
        key: key("LCtrl"),
        control: Control::RightShoulder,
        only: true,
    }]);
    run.step(&[Event::Down(key("LCtrl"))]);
    run.wait(100_000);
    assert_eq!(run.last.buttons & pad::RIGHT_SHOULDER, pad::RIGHT_SHOULDER);
    assert_eq!(run.last.buttons & pad::LEFT_STICK, 0);
    run.step(&[Event::Up(key("LCtrl"))]);
    run.wait(300_000);
    run.step(&tap("LCtrl"));
    run.wait(300_000);
    assert_eq!(run.presses(pad::RIGHT_SHOULDER).len(), 2);
    assert_eq!(run.presses(pad::LEFT_STICK), Vec::<Micros>::new());
    run.mapper.route(&[]);
    run.step(&[Event::Down(key("LCtrl"))]);
    run.wait(100_000);
    assert_eq!(run.last.buttons & pad::LEFT_STICK, pad::LEFT_STICK);
}

/// Mouse4 on foot is a pointer key: held, it presses nothing and the
/// mapper says it is held; let go, it no longer is.
#[test]
fn the_pointer_key_is_held() {
    let mut run = Run::new(ON_FOOT);
    run.step(&[Event::Down(key("Mouse4"))]);
    let pad = run.step(&[]);
    assert!(run.mapper.pointer());
    assert_eq!(pad, Pad::default());
    run.step(&[Event::Up(key("Mouse4"))]);
    assert!(!run.mapper.pointer());
}

/// Mouse4 at the wheel is a free-look key: held, it presses nothing and
/// the mapper says it is held; let go, it no longer is.
#[test]
fn free_look_is_held() {
    let mut run = Run::new(DRIVING);
    run.step(&[Event::Down(key("Mouse4"))]);
    run.wait(60_000);
    assert!(run.mapper.free_look());
    assert_eq!(run.last.buttons, 0);
    run.step(&[Event::Up(key("Mouse4"))]);
    assert!(!run.mapper.free_look());
}

/// W held into the driver's seat stops walking and accelerates.
#[test]
fn held_w_becomes_throttle() {
    let mut run = Run::new(ON_FOOT);
    let walking = run.step(&[Event::Down(key("W"))]);
    assert_eq!((walking.left_y, walking.right_trigger), (1.0, 0.0));
    run.switch(DRIVING);
    run.wait(200_000);
    assert_eq!((run.last.left_y, run.last.right_trigger), (0.0, 1.0));
}

/// Alt pressed with Tab, Enter or F4 never reaches the game: arming stops,
/// and Enter is swallowed.
#[test]
fn alt_shortcuts_stay_out() {
    let mut run = Run::new(ON_FOOT);
    run.step(&[Event::Down(key("LAlt"))]);
    run.wait(60_000);
    run.step(&[Event::Down(key("Enter"))]);
    run.wait(600_000);
    run.step(&[Event::Up(key("Enter")), Event::Up(key("LAlt"))]);
    run.wait(200_000);
    assert_eq!(run.presses(pad::RIGHT), Vec::<Micros>::new());
    assert_eq!(run.presses(pad::A), Vec::<Micros>::new());
    let mut quick = Run::new(ON_FOOT);
    quick.step(&[Event::Down(key("LAlt"))]);
    quick.wait(100_000);
    quick.step(&[Event::Down(key("Tab"))]);
    quick.step(&[Event::Up(key("LAlt")), Event::Up(key("Tab"))]);
    quick.wait(400_000);
    assert_eq!(quick.presses(pad::RIGHT), Vec::<Micros>::new());
    assert_eq!(quick.presses(pad::LEFT_SHOULDER), Vec::<Micros>::new());
}

/// A slow Alt+Tab, Alt held past arming, never makes a short press of
/// the d-pad's right, which would detonate: the hold it started finishes,
/// even through the loss of focus.
#[test]
fn slow_alt_tab_never_taps() {
    let mut run = Run::new(ON_FOOT);
    run.step(&[Event::Down(key("LAlt"))]);
    run.wait(200_000);
    run.step(&[Event::Down(key("Tab"))]);
    run.mapper.release_all();
    run.wait(1_000_000);
    let presses = run.presses(pad::RIGHT);
    assert_eq!(presses.len(), 1);
    assert!(presses[0] >= 500_000, "{presses:?}");
    assert_eq!(run.presses(pad::LEFT_SHOULDER), Vec::<Micros>::new());
}

/// A plain tap of Alt does nothing.
#[test]
fn alt_tapped_does_nothing() {
    let mut run = Run::new(ON_FOOT);
    run.step(&[Event::Down(key("LAlt"))]);
    run.wait(80_000);
    run.step(&[Event::Up(key("LAlt"))]);
    run.wait(300_000);
    assert_eq!(run.presses(pad::RIGHT), Vec::<Micros>::new());
}

/// Q held a whole second holds the shoulder that long, as the pad does;
/// with `RAVANA_TAP_KEYS_HOLD=0` it taps cover, well short of the game's
/// hold time. X held briefly still rests, held for the hold time.
#[test]
fn taps_and_holds_keep_their_length() {
    let held_for = |taps: bool| {
        crate::bindings::TAPS_TESTED.set(taps);
        let mut run = Run::new(ON_FOOT);
        crate::bindings::TAPS_TESTED.set(false);
        run.step(&[Event::Down(key("Q"))]);
        run.wait(1_000_000);
        run.step(&[Event::Up(key("Q"))]);
        run.presses(pad::RIGHT_SHOULDER)
    };
    let held = held_for(false);
    assert_eq!(held.len(), 1);
    assert!(held[0] >= 900_000, "{held:?}");
    let tapped = held_for(true);
    assert_eq!(tapped.len(), 1);
    assert!(tapped[0] < 200_000, "{tapped:?}");
    let mut run = Run::new(ON_FOOT);
    run.step(&tap("X"));
    run.wait(1_000_000);
    let rest = run.presses(pad::LEFT_STICK);
    assert_eq!(rest.len(), 1);
    assert!(rest[0] >= 500_000, "{rest:?}");
}

/// A passenger fires with the right trigger alone.
#[test]
fn passenger_fires_with_the_trigger() {
    let mut run = Run::new(Stack::Base(Layer::Passenger, None));
    run.step(&[Event::Down(Key::mouse(1))]);
    run.wait(100_000);
    assert_eq!(run.last.right_trigger, 1.0);
    assert_eq!(run.last.buttons, 0);
}

/// Focus lost lets go of every key at once, but a long press already
/// started finishes.
#[test]
fn focus_loss_finishes_holds() {
    let mut run = Run::new(ON_FOOT);
    run.step(&[Event::Down(key("W")), Event::Down(key("X"))]);
    run.wait(100_000);
    run.mapper.release_all();
    let after = run.step(&[]);
    assert_eq!(after.left_y, 0.0);
    assert_eq!(after.buttons & pad::LEFT_STICK, pad::LEFT_STICK);
    run.wait(1_000_000);
    assert_eq!(run.last, Pad::default());
}

/// The window losing the keyboard and mouse lets go of everything the
/// keys held in the very next step, the game reading nothing meanwhile:
/// the accelerator and the handbrake pressed a moment before, which would
/// otherwise wait for the game to read them; a long press started still
/// finishes.
#[test]
fn focus_loss_lets_go_at_once() {
    let held = |run: &mut Run| {
        run.wait(100_000);
        run.reading = false;
        run.step(&[Event::Down(key("W")), Event::Down(key("Space"))]);
        let pulled = run.step(&[]);
        assert!(is(pulled.right_trigger, 1.0));
        assert_ne!(pulled.buttons, 0);
    };
    let mut waiting = Run::new(DRIVING);
    held(&mut waiting);
    let late = waiting.step(&[Event::Up(key("W")), Event::Up(key("Space"))]);
    assert!(is(late.right_trigger, 1.0));
    let mut run = Run::new(DRIVING);
    held(&mut run);
    run.mapper.let_go();
    let after = run.step(&[Event::Up(key("W")), Event::Up(key("Space"))]);
    assert!(is(after.right_trigger, 0.0));
    assert_eq!(after.buttons, 0);
    let mut resting = Run::new(ON_FOOT);
    resting.step(&[Event::Down(key("X"))]);
    resting.wait(100_000);
    resting.mapper.let_go();
    let rest = resting.step(&[Event::Up(key("X"))]);
    assert_eq!(rest.buttons & pad::LEFT_STICK, pad::LEFT_STICK);
    resting.wait(1_000_000);
    assert_eq!(resting.last, Pad::default());
}

/// Keys held into a menu do nothing there until pressed again.
#[test]
fn menus_need_fresh_keys() {
    let mut run = Run::new(ON_FOOT);
    run.step(&[Event::Down(key("W"))]);
    run.switch(Stack::Exclusive(Layer::Menu));
    run.wait(200_000);
    assert_eq!(run.last, Pad::default());
    run.step(&[Event::Up(key("W"))]);
    run.step(&[Event::Down(key("W"))]);
    assert_eq!(run.last.left_y, 1.0);
}

/// Wheel notches in menus scroll the right stick once each, sideways with
/// Shift; notches the game never reads expire.
#[test]
fn notches_scroll_menus() {
    let mut run = Run::new(Stack::Exclusive(Layer::Menu));
    run.step(&[Event::Notch(Key::WHEEL_DOWN), Event::Notch(Key::WHEEL_DOWN)]);
    run.wait(600_000);
    let downs = run
        .pads
        .windows(2)
        .filter(|pair| is(pair[0].1.right_y, 0.0) && is(pair[1].1.right_y, -1.0))
        .count();
    assert_eq!(downs, 2);
    run.step(&[Event::Down(key("LShift"))]);
    run.step(&[Event::Notch(Key::WHEEL_UP)]);
    run.wait(200_000);
    assert!(run.pads.iter().any(|(_, pad)| is(pad.right_x, -1.0)));
    let mut stalled = Run::new(Stack::Exclusive(Layer::Menu));
    stalled.reading = false;
    let notches = [Event::Notch(Key::WHEEL_DOWN); 8];
    stalled.step(&notches);
    stalled.wait(1_500_000);
    let pulses = stalled
        .pads
        .windows(2)
        .filter(|pair| is(pair[0].1.right_y, 0.0) && is(pair[1].1.right_y, -1.0))
        .count();
    assert_eq!(pulses, 1);
}

/// A notch on a trigger the keys hold lets it go first, so the game sees
/// a new pull.
#[test]
fn notches_release_held_triggers() {
    let mut run = Run::new(Stack::Base(Layer::Aircraft, Some(Layer::Wheel)));
    run.step(&[Event::Down(key("W"))]);
    run.wait(200_000);
    assert_eq!(run.last.right_trigger, 1.0);
    run.step(&[Event::Notch(Key::WHEEL_DOWN)]);
    run.wait(400_000);
    let pulls = run
        .pads
        .windows(2)
        .filter(|pair| is(pair[0].1.right_trigger, 0.0) && is(pair[1].1.right_trigger, 1.0))
        .count();
    assert_eq!(pulls, 2);
    assert_eq!(run.last.right_trigger, 1.0);
}

/// On the vehicle's radio and vehicle menu, a wheel over a car's seat, a
/// notch steps the stations by the shoulder buttons rather than the
/// triggers, which keep driving: down the right one, up the left one, and
/// the accelerator the keys hold stays down.
#[test]
fn notches_step_the_vehicle_menus_stations() {
    let mut run = Run::new(Stack::Base(Layer::Driving, None));
    run.step(&[Event::Down(key("W")), Event::Down(key("Q"))]);
    run.wait(100_000);
    run.switch(Stack::Base(Layer::Driving, Some(Layer::Wheel)));
    assert!(run.mapper.vehicle_menu_held());
    run.wait(100_000);
    run.step(&[Event::Notch(Key::WHEEL_DOWN)]);
    run.wait(400_000);
    run.step(&[Event::Notch(Key::WHEEL_UP)]);
    run.wait(400_000);
    let presses = |button: u32| {
        run.pads
            .windows(2)
            .filter(|pair| pair[0].1.buttons & button == 0 && pair[1].1.buttons & button != 0)
            .count()
    };
    assert_eq!(presses(pad::RIGHT_SHOULDER), 1);
    assert_eq!(presses(pad::LEFT_SHOULDER), 1);
    let released = run
        .pads
        .windows(2)
        .filter(|pair| is(pair[0].1.right_trigger, 1.0) && is(pair[1].1.right_trigger, 0.0))
        .count();
    assert_eq!(released, 0);
    assert_eq!(run.last.right_trigger, 1.0);
}

/// The weapon and item wheel opened in a vehicle, held by a key that is
/// not the D-pad's left, is not the vehicle menu: its notches step its
/// items on the triggers, as on foot, and press no shoulder.
#[test]
fn the_weapon_wheel_in_a_vehicle_keeps_its_item_steps() {
    let mut run = Run::new(Stack::Base(Layer::Driving, None));
    run.step(&[Event::Down(key("Tab"))]);
    run.wait(100_000);
    run.switch(Stack::Base(Layer::Driving, Some(Layer::Wheel)));
    assert!(!run.mapper.vehicle_menu_held());
    run.wait(100_000);
    run.step(&[Event::Notch(Key::WHEEL_DOWN)]);
    run.wait(400_000);
    run.step(&[Event::Notch(Key::WHEEL_UP)]);
    run.wait(400_000);
    let presses = |button: u32| {
        run.pads
            .windows(2)
            .filter(|pair| pair[0].1.buttons & button == 0 && pair[1].1.buttons & button != 0)
            .count()
    };
    assert_eq!(presses(pad::RIGHT_SHOULDER), 0);
    let pulled = |trigger: fn(&Pad) -> f32| {
        run.pads
            .windows(2)
            .filter(|pair| is(trigger(&pair[0].1), 0.0) && is(trigger(&pair[1].1), 1.0))
            .count()
    };
    assert_eq!(pulled(|pad| pad.right_trigger), 1);
    assert_eq!(pulled(|pad| pad.left_trigger), 1);
}

/// A key reads as held from its going down to its going up.
#[test]
fn keys_read_as_held() {
    let mut run = Run::new(ON_FOOT);
    assert!(!run.mapper.held(key("Mouse1")));
    run.step(&[Event::Down(key("Mouse1"))]);
    assert!(run.mapper.held(key("Mouse1")));
    run.step(&[Event::Up(key("Mouse1"))]);
    assert!(!run.mapper.held(key("Mouse1")));
}

/// Toggle aim: a click aims until the next click, and a menu ends it.
#[test]
fn toggle_aim() {
    let (mut controls, problems) = parse("[controls]\naim = \"toggle\"\n");
    assert_eq!(problems, Vec::new());
    controls.settings.aim = Aim::Toggle;
    let mut run = Run::with(ON_FOOT, &controls);
    run.step(&tap("Mouse2"));
    run.wait(500_000);
    assert_eq!(run.last.left_trigger, 1.0);
    run.step(&tap("Mouse2"));
    run.wait(300_000);
    assert_eq!(run.last.left_trigger, 0.0);
    run.step(&tap("Mouse2"));
    run.wait(200_000);
    run.switch(Stack::Exclusive(Layer::Menu));
    run.wait(300_000);
    assert_eq!(run.last.left_trigger, 0.0);
}

/// Keys pushing the left stick two ways reach the rim on foot and its
/// corner in vehicles; walking shortens it to the walk scale.
#[test]
fn sticks_from_keys() {
    let mut run = Run::new(ON_FOOT);
    let diagonal = run.step(&[Event::Down(key("W")), Event::Down(key("D"))]);
    assert!((diagonal.left_x - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    let mut driving = Run::new(DRIVING);
    let both = driving.step(&[Event::Down(key("D")), Event::Down(key("LShift"))]);
    assert_eq!((both.left_x, both.left_y), (1.0, 1.0));
    let walking = built_walk();
    assert!((walking.left_y - 0.4).abs() < 1e-6);
}

/// The pad of W held with a walk key bound and held.
fn built_walk() -> Pad {
    let (controls, problems) = parse("[controls.on_foot]\nwalk = [\"CapsLock\"]\n");
    assert_eq!(problems, Vec::new());
    let mut run = Run::with(ON_FOOT, &controls);
    run.step(&[Event::Down(key("CapsLock")), Event::Down(key("W"))])
}

/// The left stick across, as the pad published last pushes it.
fn across(run: &Run) -> f32 {
    run.last.left_x
}

/// Of two keys pushing a stick opposite ways the one pressed later wins,
/// and letting it go hands the stick back to the other while it is still
/// held: A then D steers right, letting D go steers left again, and
/// letting A go centres it; W and S on foot the same up and down.
#[test]
fn the_later_of_opposite_keys_wins() {
    let mut run = Run::new(DRIVING);
    run.step(&[Event::Down(key("A"))]);
    assert!(is(across(&run), -1.0));
    run.step(&[Event::Down(key("D"))]);
    assert!(is(across(&run), 1.0));
    run.step(&[Event::Up(key("D"))]);
    assert!(is(across(&run), -1.0));
    run.step(&[Event::Up(key("A"))]);
    assert!(is(across(&run), 0.0));
    let mut walking = Run::new(ON_FOOT);
    walking.step(&[Event::Down(key("S"))]);
    assert!(is(walking.last.left_y, -1.0));
    walking.step(&[Event::Down(key("W"))]);
    assert!(is(walking.last.left_y, 1.0));
    walking.step(&[Event::Up(key("W"))]);
    assert!(is(walking.last.left_y, -1.0));
}

/// The boat: D held, its release lost, no longer cancels A: A pressed
/// after it steers left at once, where the two once cancelled and A did
/// nothing until D was tapped.
#[test]
fn a_key_left_held_never_cancels_a_newer_one() {
    let mut run = Run::new(DRIVING);
    run.step(&[Event::Down(key("D"))]);
    run.wait(200_000);
    run.step(&[Event::Down(key("A"))]);
    assert!(is(across(&run), -1.0));
    run.step(&tap("D"));
    assert!(is(across(&run), -1.0));
    run.step(&[Event::Up(key("A"))]);
    assert!(is(across(&run), 0.0));
}

/// A key's repeats while it is held change nothing, and its one release
/// lets it go.
#[test]
fn repeats_change_nothing() {
    let mut run = Run::new(DRIVING);
    run.step(&[Event::Down(key("A"))]);
    for _ in 0..10 {
        run.step(&[Event::Down(key("A"))]);
        assert!(is(across(&run), -1.0));
    }
    run.step(&[Event::Up(key("A"))]);
    assert!(is(across(&run), 0.0));
}

/// A direction held from on foot into the driver's seat steers there, and
/// let go there it stops; one pressed in a menu steers once the menu
/// closes onto the road, and one let go in a menu or Ravana's own menu is
/// gone when play comes back.
#[test]
fn directions_cross_situations() {
    let mut run = Run::new(ON_FOOT);
    run.step(&[Event::Down(key("A"))]);
    assert!(is(across(&run), -1.0));
    run.switch(DRIVING);
    run.step(&[]);
    assert!(is(across(&run), -1.0));
    run.step(&[Event::Up(key("A"))]);
    assert!(is(across(&run), 0.0));
    run.switch(Stack::Exclusive(Layer::Menu));
    run.step(&[Event::Down(key("D"))]);
    run.switch(DRIVING);
    run.step(&[]);
    assert!(is(across(&run), 1.0));
    for menu in [Layer::Menu, Layer::Overlay] {
        run.switch(Stack::Exclusive(menu));
        run.step(&[]);
        run.step(&[Event::Up(key("D"))]);
        run.switch(DRIVING);
        run.step(&[]);
        assert!(is(across(&run), 0.0), "{menu:?}");
        run.step(&[Event::Down(key("D"))]);
        assert!(is(across(&run), 1.0), "{menu:?}");
    }
}

/// Losing the focus lets every key go; a key pressed again once the
/// window is back pushes as before.
#[test]
fn focus_comes_back_clean() {
    let mut run = Run::new(DRIVING);
    run.step(&[Event::Down(key("A")), Event::Down(key("W"))]);
    run.mapper.release_all();
    run.step(&[]);
    assert!(is(across(&run), 0.0));
    run.step(&[Event::Down(key("D"))]);
    assert!(is(across(&run), 1.0));
}

/// Both sticks pressed, as the pad presses them together.
const BOTH: u32 = pad::LEFT_STICK | pad::RIGHT_STICK;

/// A key for each stick's press held together presses both sticks in the
/// same reading and holds them for as long as both keys are held: E and C
/// at the wheel, and on foot Ctrl and C, where Ctrl held alone then keeps
/// the left stick pressed, as the pad does.
#[test]
fn both_sticks_press_together() {
    let mut run = Run::new(DRIVING);
    let first = run.step(&[Event::Down(key("E")), Event::Down(key("C"))]);
    assert_eq!(first.buttons & BOTH, BOTH);
    run.wait(300_000);
    assert_eq!(run.last.buttons & BOTH, BOTH);
    run.step(&[Event::Up(key("E")), Event::Up(key("C"))]);
    run.wait(300_000);
    assert_eq!(run.last.buttons & BOTH, 0);
    let mut on_foot = Run::new(ON_FOOT);
    on_foot.step(&[Event::Down(key("LCtrl"))]);
    on_foot.step(&[Event::Down(key("C"))]);
    on_foot.wait(300_000);
    assert_eq!(on_foot.last.buttons & BOTH, BOTH);
    on_foot.step(&[Event::Up(key("C"))]);
    on_foot.wait(300_000);
    assert_eq!(on_foot.last.buttons & BOTH, pad::LEFT_STICK);
    on_foot.step(&[Event::Up(key("LCtrl"))]);
    on_foot.wait(300_000);
    assert_eq!(on_foot.last.buttons & BOTH, 0);
}

/// In the weapon wheel at the wheel of a car, where the left mouse button
/// is swallowed, the middle button and E reach RB, its next panel, and Q
/// reaches LB.
#[test]
fn the_wheel_turns_its_panels_while_driving() {
    let wheel = Stack::Base(Layer::Driving, Some(Layer::Wheel));
    for (name, bit) in [
        ("Mouse3", pad::RIGHT_SHOULDER),
        ("E", pad::RIGHT_SHOULDER),
        ("Q", pad::LEFT_SHOULDER),
    ] {
        let mut run = Run::new(wheel);
        run.step(&[Event::Down(key(name))]);
        run.wait(200_000);
        assert_eq!(run.last.buttons & bit, bit, "{name}");
    }
    let mut run = Run::new(wheel);
    run.step(&[Event::Down(key("Mouse1"))]);
    run.wait(200_000);
    assert_eq!(run.last.buttons & pad::RIGHT_SHOULDER, 0);
}

/// While aiming, a wheel notch up zooms the scope in on the d-pad's up,
/// and G throws at once with a long press of RB.
#[test]
fn aiming_zooms_on_the_wheel_and_throws_on_g() {
    let aiming = Stack::Base(Layer::Aiming, None);
    let mut zoom = Run::new(aiming);
    zoom.step(&[Event::Notch(key("WheelUp"))]);
    zoom.wait(200_000);
    assert_eq!(zoom.presses(pad::UP).len(), 1);
    let mut throw = Run::new(aiming);
    throw.step(&[Event::Down(key("G"))]);
    throw.wait(100_000);
    throw.step(&[Event::Up(key("G"))]);
    throw.wait(800_000);
    let held = throw.presses(pad::RIGHT_SHOULDER);
    assert_eq!(held.len(), 1, "{held:?}");
    assert!(held[0] >= 500_000, "{held:?}");
}

/// Starting to aim lets no held key go: the buttons a key held on foot
/// presses stay pressed once the aiming layer comes in.
#[test]
fn starting_to_aim_lets_no_held_key_go() {
    let mut run = Run::new(ON_FOOT);
    run.step(&[Event::Down(key("Space"))]);
    run.wait(100_000);
    let held = run.last.buttons;
    assert_ne!(held, 0);
    run.switch(Stack::Base(Layer::Aiming, None));
    run.wait(200_000);
    assert_eq!(run.last.buttons & held, held);
}

/// A layer of the on-foot family coming and going lets no held key go: the
/// button a key holds on foot, as the one that holds the partner screen
/// open, stays pressed while a fist fight, the water, the parachute or a
/// situation Ravana cannot read comes in and goes again.
#[test]
fn the_on_foot_family_lets_no_held_key_go() {
    for layer in [
        Layer::Melee,
        Layer::Swimming,
        Layer::Parachute,
        Layer::Unknown,
    ] {
        for name in ["LAlt", "G"] {
            let mut run = Run::new(ON_FOOT);
            run.step(&[Event::Down(key(name))]);
            run.wait(600_000);
            let held = run.last.buttons;
            assert_ne!(held, 0, "{name}");
            run.switch(Stack::Base(layer, None));
            run.wait(200_000);
            assert_eq!(run.last.buttons & held, held, "{layer:?} {name}");
            run.switch(ON_FOOT);
            run.wait(200_000);
            assert_eq!(run.last.buttons & held, held, "{layer:?} {name}");
        }
    }
}

/// A button held on foot into a vehicle's seat is let go there, so a key
/// held as the player gets in does not act in the seat until pressed
/// again.
#[test]
fn a_seat_lets_held_buttons_go() {
    let mut run = Run::new(ON_FOOT);
    run.step(&[Event::Down(key("F"))]);
    run.wait(300_000);
    let held = run.last.buttons;
    assert_ne!(held, 0);
    run.switch(DRIVING);
    run.wait(200_000);
    assert_eq!(run.last.buttons & held, 0);
}

/// A wheel notch on foot holds the next or the previous weapon on the
/// game's keyboard device a tenth of a second and presses nothing on the
/// pad; aiming, the wheel zooms the scope instead.
#[test]
fn the_wheel_switches_weapons_on_foot() {
    use crate::native::Native;
    let mut run = Run::new(ON_FOOT);
    run.step(&[Event::Notch(key("WheelDown"))]);
    assert_eq!(run.mapper.natives(), Native::NextWeapon.bit());
    assert_eq!(run.last, Pad::default());
    run.wait(96_000);
    assert_eq!(run.mapper.natives(), Native::NextWeapon.bit());
    run.wait(8_000);
    assert_eq!(run.mapper.natives(), 0);
    run.step(&[Event::Notch(key("WheelUp"))]);
    run.wait(200_000);
    assert_eq!(run.mapper.natives(), 0);
    let mut aiming = Run::new(Stack::Base(Layer::Aiming, None));
    aiming.step(&[Event::Notch(key("WheelUp"))]);
    aiming.wait(100_000);
    assert_eq!(aiming.mapper.natives(), 0);
    assert_eq!(aiming.presses(pad::UP).len(), 1);
}

/// The right button at the wheel holds the vehicle's aim on the game's
/// keyboard device while held, and neither brakes nor opens a wheel.
#[test]
fn the_right_button_aims_from_the_vehicle() {
    use crate::native::Native;
    let mut run = Run::new(DRIVING);
    run.step(&[Event::Down(key("Mouse2"))]);
    run.wait(300_000);
    assert_eq!(run.mapper.natives(), Native::VehicleAim.bit());
    assert_eq!(run.last, Pad::default());
    run.step(&[Event::Up(key("Mouse2"))]);
    run.step(&[]);
    assert_eq!(run.mapper.natives(), 0);
}

/// With taps on, the sprint key held on foot while a move key pushes the
/// left stick taps A, the sprint's button in the standard layout, about
/// six times a second; held standing still, or with taps off, it holds A.
#[test]
fn the_sprint_key_taps_while_moving() {
    let mut run = Run::new(ON_FOOT);
    run.mapper.sprint_taps(true);
    run.step(&[Event::Down(key("LShift")), Event::Down(key("W"))]);
    run.wait(1_000_000);
    let presses = run.presses(pad::A);
    assert!((5..=7).contains(&presses.len()), "{presses:?}");
    let whole = &presses[..presses.len() - 1];
    assert!(
        whole.iter().all(|held| (60_000..=130_000).contains(held)),
        "{presses:?}"
    );
    run.step(&[Event::Up(key("W"))]);
    run.wait(1_000_000);
    assert_eq!(run.last.buttons & pad::A, pad::A, "standing still");
    let mut held = Run::new(ON_FOOT);
    held.step(&[Event::Down(key("LShift")), Event::Down(key("W"))]);
    held.wait(1_000_000);
    assert_eq!(held.presses(pad::A).len(), 1, "taps off");
}

/// Smoothed, D held at the wheel turns it past the dead zone at once and
/// fully within three quarters of a second, and letting go brings it
/// straight within less than half a second; unsmoothed it turns fully at
/// once; on foot D moves as it did.
#[test]
fn the_steering_keys_turn_the_wheel_smoothly() {
    let mut run = Run::new(DRIVING);
    run.mapper.smooth_steering(true);
    let first = run.step(&[Event::Down(key("D"))]).left_x;
    assert!((0.24..0.5).contains(&first), "{first}");
    run.wait(100_000);
    let later = run.last.left_x;
    assert!(later > first && later < 0.99, "{later}");
    run.wait(600_000);
    assert!(run.last.left_x > 0.99, "{}", run.last.left_x);
    run.step(&[Event::Up(key("D"))]);
    run.wait(400_000);
    assert!(is(run.last.left_x, 0.0), "{}", run.last.left_x);
    let mut plain = Run::new(DRIVING);
    assert!(is(plain.step(&[Event::Down(key("D"))]).left_x, 1.0));
    let mut walking = Run::new(ON_FOOT);
    walking.mapper.smooth_steering(true);
    assert!(is(walking.step(&[Event::Down(key("D"))]).left_x, 1.0));
}

/// On the weapon wheel the mouse wheel steps items on the triggers, and
/// tilted, or turned with Shift held, turns the panels on the shoulders.
#[test]
fn the_wheel_turns_panels_tilted_or_with_shift() {
    let mut run = Run::new(Stack::Base(Layer::OnFoot, Some(Layer::Wheel)));
    run.step(&[Event::Notch(key("WheelDown"))]);
    run.wait(200_000);
    assert_eq!(run.presses(pad::RIGHT_SHOULDER).len(), 0);
    assert!(run.pads.iter().any(|(_, pad)| is(pad.right_trigger, 1.0)));
    run.step(&[Event::Notch(key("WheelRight"))]);
    run.wait(200_000);
    run.step(&[Event::Down(key("LShift")), Event::Notch(key("WheelDown"))]);
    run.wait(200_000);
    assert_eq!(run.presses(pad::RIGHT_SHOULDER).len(), 2);
    run.step(&[Event::Notch(key("WheelUp"))]);
    run.wait(200_000);
    assert_eq!(run.presses(pad::LEFT_SHOULDER).len(), 1);
}
