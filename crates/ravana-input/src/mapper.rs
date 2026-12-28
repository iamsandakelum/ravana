//! Keys and mouse buttons to the pad, step by step: what each key does
//! comes from the table for the layers in effect, and every press is held
//! until the game has read it, so a tap shorter than the game's frame
//! still lands once. A key held into another situation keeps only what
//! still makes sense there; a long press, once started, always finishes.

use crate::action::{ALL_CONTROLS, CONTROLS, Control, Stick};
use crate::bindings::{Output, Table};
use crate::context::{Context, Micros};
use crate::key::{self, KEYS, Key};
use crate::layer::{Layer, Stack};
use crate::native::{Native, Pulses};
use crate::pad::Pad;
use crate::settings::Aim;

/// What the game has read of the pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Delivery {
    /// The newest reading it has read.
    pub sequence: u64,
    /// When it last read one.
    pub at: Micros,
}

/// Something a key did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// A key or mouse button went down, or repeats while held.
    Down(Key),
    /// A key or mouse button went up.
    Up(Key),
    /// The wheel turned one notch.
    Notch(Key),
}

/// The least a change of a control stays before the next.
const SEEN_LEAST: Micros = 45_000;

/// How much later than its first read the game must read again before a
/// change counts as seen: a later frame's read.
const SEEN_LATER: Micros = 25_000;

/// The longest a change waits for the game to read it.
const SEEN_MOST: Micros = 500_000;

/// How long Alt is held before it presses anything.
const ALT_ARM: Micros = 150_000;

/// A frame of the game at 30 frames a second, rounded up.
const FRAME: Micros = 34_000;

/// How long a press waits its turn before it is dropped.
const OWED_LIFE: Micros = 300_000;

/// Presses one control can owe at most.
const OWED_MOST: u8 = 6;

/// How long after a left click Alt never presses the d-pad's right.
const AFTER_FIRE: Micros = 2_000_000;

/// Both sticks pressed: a key held for each holds both down together, as
/// the pad's both-sticks press, whatever each key does alone.
const BOTH_STICKS: [Control; 2] = [Control::LeftStickPress, Control::RightStickPress];

/// How far a squeeze pulls its trigger as its key goes down, of 1.
const SQUEEZE_START: f32 = 0.5;

/// How long a trim held takes a squeeze across the whole of its trigger.
const SWEEP: Micros = 800_000;

/// The longest step a trim counts, so a stall never jumps a squeeze.
const TRIM_STEP_MOST: Micros = 100_000;

/// The triggers a squeeze pulls, by their place in the squeezes.
const SQUEEZED: [Control; 2] = [Control::LeftTrigger, Control::RightTrigger];

/// How fast a trigger a key holds rises while a script reads both
/// triggers, of its whole travel a second.
const DRILL_RISE: f32 = 0.8;

/// How fast such a trigger falls once its keys let go, of its whole travel
/// a second.
const DRILL_FALL: f32 = 0.6;

/// How long the steering keys take to turn the wheel about two thirds of
/// the way, smoothed, in seconds: a car's wheel follows them over a few
/// frames rather than at once.
const STEER_RAMP: f32 = 0.12;

/// How much faster the wheel comes back than it turns.
const STEER_RETURN: f32 = 0.55;

/// Below this the smoothed wheel is straight.
const STEER_REST: f32 = 0.01;

/// A gap between steps after which the smoothed wheel starts again.
const STEER_GAP: Micros = 250_000;

/// The step the first turn is taken over.
const STEER_FIRST: f32 = 1.0 / 60.0;

/// Where the game's stick dead zone ends: the smoothed wheel's least turn.
const STEER_DEAD: f32 = 0.24;

/// How long each tap of a sprint holds its button down.
const SPRINT_DOWN: Micros = 70_000;

/// How long it lets the button go between taps.
const SPRINT_UP: Micros = 90_000;

/// A key whose press goes to another control for now: while the key is
/// held it holds `control`, as well as what it does, or instead of it when
/// `only`; each press of it owes a press of `control`, so a tap lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Route {
    /// The key.
    pub(crate) key: Key,
    /// The control it holds.
    pub(crate) control: Control,
    /// Whether it holds that control instead of doing what it does.
    pub(crate) only: bool,
}

/// A change of a control that the game must read before the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Change {
    /// When it was made.
    made: Micros,
    /// The first reading that holds it, once published.
    reading: Option<u64>,
    /// When the game was first seen to have read that reading.
    read: Option<Micros>,
    /// Whether it counts as seen already.
    settled: bool,
}

impl Change {
    /// A change that counts as seen.
    const SETTLED: Self = Self {
        made: 0,
        reading: None,
        read: None,
        settled: true,
    };

    /// A change made at `now`.
    const fn at(now: Micros) -> Self {
        Self {
            made: now,
            reading: None,
            read: None,
            settled: false,
        }
    }

    /// Whether the game has seen it by `now`: it read the reading holding
    /// it and read again a frame later, and the change is at least 45 ms
    /// old; or it is half a second old.
    fn seen(&mut self, now: Micros, delivery: Delivery) -> bool {
        if self.settled || now.saturating_sub(self.made) >= SEEN_MOST {
            self.settled = true;
            return true;
        }
        let Some(reading) = self.reading else {
            return false;
        };
        if delivery.sequence < reading {
            return false;
        }
        let read = *self.read.get_or_insert(delivery.at);
        self.settled = now.saturating_sub(self.made) >= SEEN_LEAST
            && delivery.at.saturating_sub(read) >= SEEN_LATER;
        self.settled
    }
}

/// One control of the pad: down or up, with the presses it owes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Presser {
    /// Whether it is down.
    down: bool,
    /// Its last change.
    change: Change,
    /// Presses owed: taps, notches, and the press that starts a hold.
    owed: u8,
    /// When the oldest press owed was asked for.
    owed_since: Micros,
    /// The earliest it may come up.
    hold_until: Micros,
    /// Whether it must come up for a press owed though something holds
    /// it, so the game sees a new press.
    lift: bool,
}

impl Presser {
    /// A control up and settled.
    const IDLE: Self = Self {
        down: false,
        change: Change::SETTLED,
        owed: 0,
        owed_since: 0,
        hold_until: 0,
        lift: false,
    };

    /// Owes one more press, asked for at `now`.
    fn owe(&mut self, now: Micros) {
        if self.owed == 0 {
            self.owed_since = now;
        }
        self.owed = (self.owed + 1).min(OWED_MOST);
    }

    /// Moves on to `now`, `held` saying whether something holds it down.
    fn advance(&mut self, held: bool, now: Micros, delivery: Delivery) {
        if self.owed > 0 && now.saturating_sub(self.owed_since) > OWED_LIFE {
            self.owed = 0;
            self.lift = false;
        }
        if self.owed > 0 && held && self.down {
            self.lift = true;
        }
        if self.down {
            let free = self.lift || (!held && now >= self.hold_until);
            if free && self.change.seen(now, delivery) {
                self.down = false;
                self.lift = false;
                self.change = Change::at(now);
            }
        } else if (held || self.owed > 0) && self.change.seen(now, delivery) {
            self.down = true;
            self.change = Change::at(now);
            if self.owed > 0 {
                self.owed -= 1;
                self.owed_since = now;
            }
        }
    }

    /// Lets go at `now`, `held` saying whether a key still holds it, as the
    /// window loses the keyboard and mouse: presses owed are dropped, and it
    /// comes up at once unless held or a long press started still has time
    /// to run; the game is then not waited for.
    fn drop_now(&mut self, held: bool, now: Micros) {
        self.owed = 0;
        self.lift = false;
        if self.down && !held && now >= self.hold_until {
            self.down = false;
            self.change = Change::at(now);
        }
    }
}

/// A key's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeyState {
    /// Whether it is down.
    down: bool,
    /// The situation it went down in.
    epoch: u32,
    /// What it does, chosen when it went down.
    output: Option<Output>,
    /// When it acts, while Alt waits to act; `None` once it acted.
    arms_at: Option<Micros>,
    /// Whether it still pushes sticks and triggers after the situation
    /// changed under it.
    analog: bool,
    /// Its place among the presses so far: of two keys pushing a stick
    /// opposite ways, the one pressed later wins.
    order: u64,
    /// Whether it went down as a key of the sprint, whose button it may
    /// tap.
    sprint: bool,
}

impl KeyState {
    /// A key up.
    const UP: Self = Self {
        down: false,
        epoch: 0,
        output: None,
        arms_at: None,
        analog: false,
        order: 0,
        sprint: false,
    };
}

/// The keys' state machine.
#[derive(Debug, Clone)]
pub struct Mapper {
    /// Every key.
    keys: Vec<KeyState>,
    /// Every control.
    pressers: [Presser; CONTROLS],
    /// The situation's count: base layer changes and menus opening or
    /// closing.
    epoch: u32,
    /// The layers in effect.
    stack: Stack,
    /// The control the aim key toggled on.
    aiming: Option<Control>,
    /// When the left mouse button last went down.
    fired: Option<Micros>,
    /// The presses so far.
    presses: u64,
    /// Whether the next step lets go of every control no key holds at
    /// once, the window having lost the keyboard and mouse.
    at_once: bool,
    /// What the keys held at the last step asked of the mouse.
    modes: Modes,
    /// The keys whose presses go to other controls too, or instead, as the
    /// unarmed click and the dive key ask.
    routes: Vec<Route>,
    /// How far each trigger's squeeze pulls it, of 1, while one of its
    /// keys is held, in [`SQUEEZED`]'s order; none while none is.
    squeezes: [Option<f32>; 2],
    /// When the last step was, for the trims.
    stepped: Option<Micros>,
    /// Whether a script reads both triggers at once, as a drill does: keys
    /// holding a trigger then raise it gradually and lower it once let go.
    drill: bool,
    /// A change of the drill the host asked for while a key held a
    /// trigger, taken once none does.
    drill_asked: Option<bool>,
    /// The triggers keys held at the last step, in [`SQUEEZED`]'s order.
    triggers_held: [bool; 2],
    /// How far each trigger is raised in a drill, of 1, in [`SQUEEZED`]'s
    /// order.
    drilled: [f32; 2],
    /// The triggers a key held as the drill ended, kept from the game until
    /// their keys let go, so the drill's end pulls no trigger fully.
    held_over: [bool; 2],
    /// The wheel's notches on actions of the game's keyboard device.
    pulses: Pulses,
    /// The actions of the game's keyboard device held at the last step, a
    /// bit each.
    natives: u8,
    /// Whether a sprint key held on foot with the left stick pushed taps
    /// the sprint's button rather than holding it.
    taps: bool,
    /// Since when a sprint key has tapped its button.
    sprinted: Option<Micros>,
    /// The steering keys' wheel, smoothed, while it is.
    steer: Steer,
}

/// The steering keys' wheel smoothed: where it has turned to, unlifted, and
/// when it was last stepped.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Steer {
    /// Whether the keys' steering is smoothed.
    on: bool,
    /// How far the wheel has turned, -1 to 1, before the dead zone's lift.
    turned: f32,
    /// When it was last stepped.
    at: Option<Micros>,
}

impl Steer {
    /// The wheel the keys turn to `target` at `now`, smoothed where
    /// `steering`: it follows the keys over [`STEER_RAMP`], comes back
    /// faster, and once it turns at all turns past the game's dead zone;
    /// elsewhere `target` as it is.
    fn step(&mut self, target: f32, now: Micros, steering: bool) -> f32 {
        if !(self.on && steering) {
            self.turned = 0.0;
            self.at = None;
            return target;
        }
        let target = target.clamp(-1.0, 1.0);
        let gap = self.at.map(|at| now.saturating_sub(at));
        let seconds = match gap {
            Some(gap) if gap <= STEER_GAP => fraction(gap, 1_000_000),
            _ => {
                self.turned = 0.0;
                if target == 0.0 { 0.0 } else { STEER_FIRST }
            }
        };
        self.at = Some(now);
        if seconds > 0.0 {
            let ramp = if target == 0.0 {
                STEER_RAMP * STEER_RETURN
            } else {
                STEER_RAMP
            };
            let share = 1.0 - (-seconds / ramp).exp();
            self.turned = (target - self.turned)
                .mul_add(share, self.turned)
                .clamp(-1.0, 1.0);
            if target == 0.0 && self.turned.abs() < STEER_REST {
                self.turned = 0.0;
            }
        }
        if self.turned.abs() < STEER_REST {
            0.0
        } else {
            self.turned.signum()
                * (1.0 - STEER_DEAD).mul_add(self.turned.abs().min(1.0), STEER_DEAD)
        }
    }
}

impl Default for Mapper {
    /// Nothing held.
    fn default() -> Self {
        Self {
            keys: vec![KeyState::UP; KEYS],
            pressers: [Presser::IDLE; CONTROLS],
            epoch: 0,
            stack: Stack::Exclusive(Layer::Menu),
            aiming: None,
            fired: None,
            presses: 0,
            at_once: false,
            modes: Modes::default(),
            routes: Vec::new(),
            squeezes: [None; 2],
            stepped: None,
            drill: false,
            drill_asked: None,
            triggers_held: [false; 2],
            drilled: [0.0; 2],
            held_over: [false; 2],
            pulses: Pulses::default(),
            natives: 0,
            taps: false,
            sprinted: None,
            steer: Steer::default(),
        }
    }
}

/// What the keys held ask of the mouse.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Modes {
    /// A free-look key is held: the mouse turns the camera where it flies
    /// or steers.
    free_look: bool,
    /// A pointer key is held: the mouse points the right stick.
    pointer: bool,
}

/// What the keys held hold in one step.
#[derive(Debug, Clone, Copy, Default)]
struct Holding {
    /// The controls held, by [`Control::index`].
    held: [bool; CONTROLS],
    /// The controls a key reaches, held or not, by [`Control::index`].
    reached: [bool; CONTROLS],
    /// The pushes on the left and the right stick.
    sticks: [Pushes; 2],
    /// Whether a walk key is held.
    walk: bool,
    /// Whether a free-look key is held.
    free_look: bool,
    /// Whether a pointer key is held.
    pointer: bool,
    /// Whether a key squeezes each trigger, in [`SQUEEZED`]'s order.
    squeezed: [bool; 2],
    /// How the trims held move each trigger's squeeze, in [`SQUEEZED`]'s
    /// order.
    trims: [i8; 2],
    /// The actions of the game's keyboard device held, a bit each.
    natives: u8,
}

/// The keys pushing one stick: on each axis, the way the key pressed last
/// of those still held pushes it, so of two keys pushing opposite ways the
/// later wins, and letting it go hands the stick back to the other.
#[derive(Debug, Clone, Copy, Default)]
struct Pushes {
    /// Across: the way, and the place of its key's press.
    x: Option<(i8, u64)>,
    /// Up and down: the way, and the place of its key's press.
    y: Option<(i8, u64)>,
}

impl Pushes {
    /// Adds a key, the `order`th pressed, pushing `x` across and `y` up.
    const fn push(&mut self, x: i8, y: i8, order: u64) {
        self.x = later(self.x, x, order);
        self.y = later(self.y, y, order);
    }

    /// The stick's push across and up, each -1, 0 or 1.
    fn value(self) -> (i32, i32) {
        let way = |axis: Option<(i8, u64)>| axis.map_or(0, |(way, _)| i32::from(way));
        (way(self.x), way(self.y))
    }
}

/// The push on one axis once a key, the `order`th pressed, pushes it
/// `way`: the later key's way, `now` kept when the key does not push the
/// axis.
const fn later(now: Option<(i8, u64)>, way: i8, order: u64) -> Option<(i8, u64)> {
    match now {
        _ if way == 0 => now,
        Some((_, at)) if at > order => now,
        _ => Some((way, order)),
    }
}

/// What a stack is, as far as held keys care: its base layer, the layers
/// that only change a few keys of those on foot counting as on foot,
/// aiming, a fist fight, swimming, the parachute and a situation Ravana
/// cannot read, so going between them lets no held key go, a button held
/// open on foot staying held, and keeps a latched aim; and whether it
/// takes every key. A vehicle's seat and a menu start a new situation.
const fn situation(stack: Stack) -> (Layer, bool) {
    match stack {
        Stack::Base(
            Layer::Aiming | Layer::Melee | Layer::Swimming | Layer::Parachute | Layer::Unknown,
            _,
        ) => (Layer::OnFoot, false),
        Stack::Base(base, _) => (base, false),
        Stack::Exclusive(layer) => (layer, true),
    }
}

/// The control a notch of the mouse wheel presses on the vehicle's radio
/// and vehicle menu for `control`, what it presses on the other wheels:
/// the stations step by the shoulder buttons there, so the triggers a
/// wheel's items step by become the shoulders, and every other control
/// stays.
const fn stations(control: Control) -> Control {
    match control {
        Control::RightTrigger => Control::RightShoulder,
        Control::LeftTrigger => Control::LeftShoulder,
        other => other,
    }
}

/// Whether `output` pushes a stick or pulls a trigger, fully or partway,
/// which keys held into a new situation keep doing.
const fn analog(output: Output) -> bool {
    matches!(
        output,
        Output::Axis(_)
            | Output::Button(Control::LeftTrigger | Control::RightTrigger)
            | Output::Squeeze(_)
            | Output::Trim(..)
    )
}

impl Mapper {
    /// Steps to `now` through `events`, in the situation `context` with
    /// the keys of `table`; the pad the keys make.
    pub fn step(
        &mut self,
        events: &[Event],
        context: Context,
        table: &Table,
        now: Micros,
        delivery: Delivery,
    ) -> Pad {
        self.follow(context.stack);
        for event in events {
            match *event {
                Event::Down(key) => self.down(key, table, now),
                Event::Up(key) => self.up(key),
                Event::Notch(key) => self.notch(key, table, now),
            }
        }
        self.arm(now, table.settings().hold_time);
        let Holding {
            mut held,
            reached,
            sticks,
            walk,
            free_look,
            pointer,
            squeezed,
            trims,
            natives,
        } = self.holding(table);
        self.modes = Modes { free_look, pointer };
        self.natives = natives | self.pulses.at(now).map_or(0, Native::bit);
        let step = self
            .stepped
            .replace(now)
            .map_or(0, |before| now.saturating_sub(before).min(TRIM_STEP_MOST));
        self.squeeze(step, squeezed, trims);
        if BOTH_STICKS.iter().all(|stick| reached[stick.index()]) {
            for stick in BOTH_STICKS {
                held[stick.index()] = true;
            }
        }
        if let Some(control) = self.aiming {
            held[control.index()] = true;
        }
        self.drill_triggers(&mut held, step);
        self.tap_sprint(&mut held, sticks[0].value(), now);
        let at_once = std::mem::take(&mut self.at_once);
        for (presser, held) in self.pressers.iter_mut().zip(held) {
            if at_once {
                presser.drop_now(held, now);
            } else {
                presser.advance(held, now, delivery);
            }
        }
        let mut pad = self.pad(
            sticks.map(Pushes::value),
            walk.then_some(table.settings().walk_scale),
        );
        let steering = matches!(
            self.stack,
            Stack::Base(Layer::Driving | Layer::Bicycle, None)
        );
        pad.left_x = self.steer.step(pad.left_x, now, steering);
        pad
    }

    /// Notes the stack in effect: a new base layer, or a menu opening or
    /// closing, starts a new situation, in which keys held must go down
    /// again to press buttons, and keys held into a menu do nothing.
    fn follow(&mut self, stack: Stack) {
        if stack == self.stack {
            return;
        }
        let before = situation(self.stack);
        let after = situation(stack);
        let overlay = |stack| match stack {
            Stack::Base(_, overlay) => overlay,
            Stack::Exclusive(_) => None,
        };
        if overlay(stack) == Some(Layer::Wheel) && overlay(self.stack) != Some(Layer::Wheel) {
            self.aiming = None;
        }
        self.stack = stack;
        self.pulses.clear();
        for presser in &mut self.pressers {
            presser.owed = 0;
            presser.lift = false;
        }
        if before == after {
            return;
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.aiming = None;
        for state in &mut self.keys {
            state.analog = state.down && !after.1;
            if state.arms_at.is_some() {
                state.arms_at = None;
                state.output = None;
            }
        }
    }

    /// Whether either Alt is down.
    fn alt_down(&self) -> bool {
        [key::LALT, key::RALT]
            .iter()
            .any(|alt| self.keys[alt.index()].down)
    }

    /// A key went down at `now`.
    fn down(&mut self, key: Key, table: &Table, now: Micros) {
        let index = key.index();
        if self.keys.get(index).is_none_or(|state| state.down) {
            return;
        }
        let alt = self.alt_down();
        if alt && [key::TAB, key::ENTER, key::F4, key::ESC, key::SPACE].contains(&key) {
            for state in &mut self.keys {
                if state.arms_at.is_some() {
                    state.arms_at = None;
                    state.output = None;
                }
            }
        }
        if key == Key::mouse(1) {
            self.fired = Some(now);
        }
        let swallowed = alt && [key::TAB, key::ENTER, key::F4].contains(&key);
        let slot = table.slot(self.stack, key).filter(|_| !swallowed);
        let action = slot.and_then(|slot| table.actions(slot.layer).get(slot.action));
        if action.is_some_and(|action| action.name == "sprint") {
            self.aiming = None;
        }
        let toggles = table.settings().aim == Aim::Toggle
            && action.is_some_and(|action| action.name == "aim");
        let output = slot.map(|slot| slot.output);
        self.presses += 1;
        self.keys[index] = KeyState {
            down: true,
            epoch: self.epoch,
            output: if toggles { None } else { output },
            arms_at: None,
            analog: true,
            order: self.presses,
            sprint: action.is_some_and(|action| action.name == "sprint"),
        };
        if toggles {
            if let Some(control) = output.and_then(Output::control) {
                if self.aiming.is_some() {
                    self.aiming = None;
                } else {
                    self.aiming = Some(control);
                    self.pressers[control.index()].owe(now);
                }
            }
            return;
        }
        if self.route_press(key, now) {
            return;
        }
        let hold = table.settings().hold_time;
        match output {
            Some(Output::Button(_) | Output::Tap(_) | Output::HoldOnly(_)) if key.is_alt() => {
                self.keys[index].arms_at = Some(now + ALT_ARM);
            }
            Some(output) => self.act(output, now, hold),
            None => {}
        }
    }

    /// Starts what `output` does at `now`, a hold lasting `hold` seconds
    /// at least.
    fn act(&mut self, output: Output, now: Micros, hold: f32) {
        match output {
            Output::Button(control) | Output::Tap(control) => {
                self.pressers[control.index()].owe(now);
            }
            Output::HoldOnly(control) => {
                let presser = &mut self.pressers[control.index()];
                presser.owe(now);
                presser.hold_until = presser.hold_until.max(now + micros(hold) + FRAME);
            }
            Output::Sticks => {
                for stick in BOTH_STICKS {
                    self.pressers[stick.index()].owe(now);
                }
            }
            Output::Axis(_)
            | Output::Walk
            | Output::FreeLook
            | Output::Pointer
            | Output::Squeeze(_)
            | Output::Trim(..)
            | Output::Native(_)
            | Output::Nothing => {}
        }
    }

    /// Acts for the keys Alt held long enough, a hold lasting `hold`
    /// seconds at least; never presses the d-pad's right while aiming or
    /// just after firing.
    fn arm(&mut self, now: Micros, hold: f32) {
        let aiming = self.keys[Key::mouse(2).index()].down;
        let fired = self
            .fired
            .is_some_and(|fired| now.saturating_sub(fired) < AFTER_FIRE);
        let mut due = Vec::new();
        for state in &mut self.keys {
            if state.arms_at.is_some_and(|at| now >= at) {
                state.arms_at = None;
                if let Some(output) = state.output {
                    if output.control() == Some(Control::Right) && (aiming || fired) {
                        state.output = None;
                    } else {
                        due.push(output);
                    }
                }
            }
        }
        for output in due {
            self.act(output, now, hold);
        }
    }

    /// A key went up.
    fn up(&mut self, key: Key) {
        if let Some(state) = self.keys.get_mut(key.index()) {
            if state.arms_at.is_some() {
                state.output = None;
            }
            *state = KeyState {
                down: false,
                arms_at: None,
                ..*state
            };
        }
    }

    /// The wheel turned a notch of `key` at `now`: a press of what the
    /// key does, owed, or a notch of the keyboard device's action it holds;
    /// with Shift held in menus, or on the weapon and radio wheels while
    /// their panels turn with the mouse wheel, sideways.
    fn notch(&mut self, key: Key, table: &Table, now: Micros) {
        let wheel = matches!(self.stack, Stack::Base(_, Some(Layer::Wheel)))
            && crate::defaults::wheel_panels();
        let menu = wheel || matches!(self.stack, Stack::Exclusive(Layer::Menu | Layer::Map));
        let shifted = [key::LSHIFT, key::RSHIFT]
            .iter()
            .any(|shift| self.keys[shift.index()].down);
        let key = match key {
            Key::WHEEL_UP if menu && shifted => Key::WHEEL_LEFT,
            Key::WHEEL_DOWN if menu && shifted => Key::WHEEL_RIGHT,
            other => other,
        };
        let Some(output) = table.slot(self.stack, key).map(|slot| slot.output) else {
            return;
        };
        if let Output::Native(native) = output {
            self.pulses.notch(native);
        } else if let Some(control) = output.control() {
            let control = if self.vehicle_menu() {
                stations(control)
            } else {
                control
            };
            self.pressers[control.index()].owe(now);
        }
    }

    /// Owes a press of each control a route of `key` goes to, at `now`:
    /// whether a route takes the key's press instead of what it does.
    fn route_press(&mut self, key: Key, now: Micros) -> bool {
        let mut only = false;
        for route in &self.routes {
            if route.key == key {
                self.pressers[route.control.index()].owe(now);
                only |= route.only;
            }
        }
        only
    }

    /// Has the keys of `routes` go to their controls from this step on, in
    /// place of the routes before.
    pub(crate) fn route(&mut self, routes: &[Route]) {
        self.routes.clear();
        self.routes.extend_from_slice(routes);
    }

    /// Whether a free-look key was held at the last step.
    #[must_use]
    pub(crate) const fn free_look(&self) -> bool {
        self.modes.free_look
    }

    /// Whether a pointer key was held at the last step.
    #[must_use]
    pub(crate) const fn pointer(&self) -> bool {
        self.modes.pointer
    }

    /// Whether `key` is held.
    #[must_use]
    pub(crate) fn held(&self, key: Key) -> bool {
        self.keys.get(key.index()).is_some_and(|state| state.down)
    }

    /// Whether a key held now went down as the D-pad's left, the button
    /// that holds the vehicle's radio and vehicle menu open; the weapon and
    /// item wheel opened in a vehicle is held by another.
    #[must_use]
    pub(crate) fn vehicle_menu_held(&self) -> bool {
        self.keys.iter().any(|state| {
            state.down && state.output.and_then(Output::control) == Some(Control::Left)
        })
    }

    /// Whether the open wheel is the vehicle's radio and vehicle menu read
    /// the way its controls ask: a wheel over a seat that
    /// [`crate::defaults::seated_menu`] takes, held open by the D-pad's left.
    fn vehicle_menu(&self) -> bool {
        matches!(self.stack, Stack::Base(base, Some(Layer::Wheel)) if crate::defaults::seated_menu(base))
            && self.vehicle_menu_held()
    }

    /// The actions of the game's keyboard device the keys and the wheel's
    /// notches held at the last step, a bit each.
    #[must_use]
    pub(crate) const fn natives(&self) -> u8 {
        self.natives
    }

    /// Moves each trigger's squeeze on by a step of `step`: where a key
    /// `squeezed` it, half at first, then further or less as its `trims`
    /// held say, a whole sweep in [`SWEEP`]; none where no key squeezes it.
    fn squeeze(&mut self, step: Micros, squeezed: [bool; 2], trims: [i8; 2]) {
        let moved = fraction(step, SWEEP);
        for ((level, held), trim) in self.squeezes.iter_mut().zip(squeezed).zip(trims) {
            *level = held.then(|| {
                level.map_or(SQUEEZE_START, |level| {
                    (level + f32::from(trim.signum()) * moved).clamp(0.0, 1.0)
                })
            });
        }
    }

    /// What the keys held hold now in `table`: the controls held and
    /// reached, the sticks pushed, and whether they walk, look freely,
    /// squeeze or trim the triggers; a key routed elsewhere holds its
    /// route, and its own output too unless the route takes it alone.
    fn holding(&self, table: &Table) -> Holding {
        let mut holding = Holding::default();
        for (index, state) in self.keys.iter().enumerate() {
            if !state.down || state.arms_at.is_some() {
                continue;
            }
            let mut own = true;
            for route in self
                .routes
                .iter()
                .filter(|route| route.key.index() == index)
            {
                holding.held[route.control.index()] = true;
                holding.reached[route.control.index()] = true;
                own &= !route.only;
            }
            if !own {
                continue;
            }
            let output = if state.epoch == self.epoch {
                state.output
            } else if state.analog {
                Key::from_index(index)
                    .and_then(|key| table.slot(self.stack, key))
                    .map(|slot| slot.output)
                    .filter(|output| analog(*output))
            } else {
                None
            };
            if let Some(control) = output.and_then(Output::control) {
                holding.reached[control.index()] = true;
            }
            match output {
                Some(Output::Button(control) | Output::HoldOnly(control)) => {
                    holding.held[control.index()] = true;
                }
                Some(Output::Axis(control)) => {
                    if let Some((side, (x, y))) = control.stick() {
                        holding.sticks[usize::from(side == Stick::Right)].push(x, y, state.order);
                    }
                }
                Some(Output::Walk) => holding.walk = true,
                Some(Output::Native(native)) => holding.natives |= native.bit(),
                Some(Output::FreeLook) => holding.free_look = true,
                Some(Output::Pointer) => holding.pointer = true,
                Some(Output::Squeeze(control)) => {
                    if let Some(at) = SQUEEZED.iter().position(|side| *side == control) {
                        holding.squeezed[at] = true;
                    }
                }
                Some(Output::Trim(control, more)) => {
                    if let Some(at) = SQUEEZED.iter().position(|side| *side == control) {
                        holding.trims[at] += if more { 1 } else { -1 };
                    }
                }
                Some(Output::Sticks) => {
                    for stick in BOTH_STICKS {
                        holding.held[stick.index()] = true;
                        holding.reached[stick.index()] = true;
                    }
                }
                _ => {}
            }
        }
        holding
    }

    /// Keeps the triggers the keys hold, of `held`, from the pad in a drill,
    /// where they rise and fall by a step of `step` instead, and while a
    /// trigger held as a drill ended stays held. The drill asked for is
    /// taken once no key holds a trigger, both triggers from rest.
    fn drill_triggers(&mut self, held: &mut [bool; CONTROLS], step: Micros) {
        let pulled = SQUEEZED.map(|trigger| held[trigger.index()]);
        self.triggers_held = pulled;
        if let Some(wanted) = self.drill_asked.filter(|_| !pulled.contains(&true)) {
            self.drill_asked = None;
            if wanted != self.drill {
                self.drill = wanted;
                self.drilled = [0.0; 2];
            }
        }
        if self.drill {
            self.held_over = pulled;
        } else {
            for (over, pulled) in self.held_over.iter_mut().zip(pulled) {
                *over &= pulled;
            }
        }
        for (trigger, over) in SQUEEZED.into_iter().zip(self.held_over) {
            if self.drill || over {
                held[trigger.index()] = false;
            }
        }
        self.ramp(step, pulled);
    }

    /// Moves each trigger's level in a drill on by a step of `step`: up at
    /// [`DRILL_RISE`] while a key `pulled` it, down at [`DRILL_FALL`] once
    /// let go, and at rest while its squeeze holds it, the squeeze saying
    /// exactly how far.
    fn ramp(&mut self, step: Micros, pulled: [bool; 2]) {
        if !self.drill {
            return;
        }
        let seconds = fraction(step, 1_000_000);
        for ((level, pulled), squeeze) in self.drilled.iter_mut().zip(pulled).zip(self.squeezes) {
            *level = if squeeze.is_some() {
                0.0
            } else {
                let rate = if pulled { DRILL_RISE } else { -DRILL_FALL };
                (*level + rate * seconds).clamp(0.0, 1.0)
            };
        }
    }

    /// Has the steering keys turn a car's or a bicycle's wheel smoothly,
    /// while `on`, rather than fully at once.
    pub(crate) const fn smooth_steering(&mut self, on: bool) {
        self.steer.on = on;
    }

    /// Has a sprint key held on foot with the left stick pushed tap the
    /// sprint's button, while `on`, rather than hold it.
    pub(crate) const fn sprint_taps(&mut self, on: bool) {
        self.taps = on;
    }

    /// Taps the face button a sprint key holds, in `held`, while the keys
    /// push the left stick, `pushed`, on foot with taps on: down for
    /// [`SPRINT_DOWN`], up for [`SPRINT_UP`], over and over from when the
    /// tapping started, as the game's full sprint asks of the pad; a sprint
    /// on a stick's click stays held.
    fn tap_sprint(&mut self, held: &mut [bool; CONTROLS], pushed: (i32, i32), now: Micros) {
        let on_foot = matches!(self.stack, Stack::Base(Layer::OnFoot, None));
        let control = self
            .keys
            .iter()
            .filter(|state| state.down && state.sprint && state.epoch == self.epoch)
            .find_map(|state| state.output.and_then(Output::control))
            .filter(|control| matches!(control, Control::A | Control::B | Control::X | Control::Y));
        let Some(control) = control.filter(|_| self.taps && on_foot && pushed != (0, 0)) else {
            self.sprinted = None;
            return;
        };
        let since = *self.sprinted.get_or_insert(now);
        held[control.index()] = now.saturating_sub(since) % (SPRINT_DOWN + SPRINT_UP) < SPRINT_DOWN;
    }

    /// Has keys holding a trigger raise it gradually, and lower it once let
    /// go, while a script reads both triggers, `script`, as a drill does,
    /// where the situation `fits` one: on foot, no menu. A change of the
    /// script's reading waits while a key holds a trigger, as the game's
    /// pulls that ask both triggers held read them now and then, so a
    /// trigger held through it stays as it was; the situation's end of a
    /// drill is at once, and a trigger a key holds then stays from the
    /// game until that key lets go. A change starts both triggers from
    /// rest.
    pub(crate) fn drill(&mut self, script: bool, fits: bool) {
        let wanted = script && fits;
        if wanted == self.drill {
            self.drill_asked = None;
        } else if !fits || !self.triggers_held.contains(&true) {
            self.drill = wanted;
            self.drilled = [0.0; 2];
            self.drill_asked = None;
        } else {
            self.drill_asked = Some(wanted);
        }
    }

    /// Lets go of every key, as when the window loses the focus; a long
    /// press started still finishes.
    pub fn release_all(&mut self) {
        self.keys.fill(KeyState::UP);
        self.aiming = None;
        self.pulses.clear();
    }

    /// Has the next step let go at once of every control the keys no
    /// longer hold, the presses owed dropped and the toggled aim let go,
    /// as the window loses the keyboard and mouse: a long press started
    /// still finishes.
    pub fn let_go(&mut self) {
        self.at_once = true;
        self.aiming = None;
        self.pulses.clear();
    }

    /// Notes that the pad published last is in the reading `sequence`:
    /// the changes made for it wait for the game to read that.
    pub fn stamp(&mut self, sequence: u64) {
        for presser in &mut self.pressers {
            if presser.change.reading.is_none() {
                presser.change.reading = Some(sequence);
            }
        }
    }

    /// The pad: buttons and triggers down, each trigger pulled at least as
    /// far as its squeeze, and the sticks the keys and owed presses push,
    /// shortened to `walk`, the walk scale, while the walk key is held on
    /// the left; two ways at once reach the rim where the layer wants a
    /// round stick.
    fn pad(&self, sticks: [(i32, i32); 2], walk: Option<f32>) -> Pad {
        let mut pad = Pad::default();
        let mut pushed = sticks;
        for control in ALL_CONTROLS {
            if !self.pressers[control.index()].down {
                continue;
            }
            if let Some(bit) = control.button() {
                pad.buttons |= bit;
            } else if let Some((side, (x, y))) = control.stick() {
                let at = usize::from(side == Stick::Right);
                pushed[at].0 += i32::from(x);
                pushed[at].1 += i32::from(y);
            } else if control == Control::LeftTrigger {
                pad.left_trigger = 1.0;
            } else {
                pad.right_trigger = 1.0;
            }
        }
        pad.left_trigger = pad
            .left_trigger
            .max(self.squeezes[0].unwrap_or(0.0))
            .max(self.drilled[0]);
        pad.right_trigger = pad
            .right_trigger
            .max(self.squeezes[1].unwrap_or(0.0))
            .max(self.drilled[1]);
        let round = situation(self.stack).0.round_stick();
        let unit = |value: i32| f32::from(i8::try_from(value.signum()).unwrap_or(0));
        let rim = |(x, y): (i32, i32)| {
            let (x, y) = (unit(x), unit(y));
            if round && x != 0.0 && y != 0.0 {
                (
                    x * std::f32::consts::FRAC_1_SQRT_2,
                    y * std::f32::consts::FRAC_1_SQRT_2,
                )
            } else {
                (x, y)
            }
        };
        let scale = walk.unwrap_or(1.0);
        let (left_x, left_y) = rim(pushed[0]);
        (pad.left_x, pad.left_y) = (left_x * scale, left_y * scale);
        (pad.right_x, pad.right_y) = rim(pushed[1]);
        pad
    }
}

/// `part` microseconds of `whole`, as a fraction.
#[expect(
    clippy::cast_precision_loss,
    reason = "steps of at most a tenth of a second"
)]
fn fraction(part: Micros, whole: Micros) -> f32 {
    part as f32 / whole.max(1) as f32
}

/// `seconds` as microseconds.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a hold of a few seconds"
)]
fn micros(seconds: f32) -> Micros {
    (seconds.max(0.0) * 1_000_000.0) as Micros
}

#[cfg(test)]
mod tests;
