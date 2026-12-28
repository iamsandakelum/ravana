//! The input system's own thread: it reads the PC's controllers through
//! XInput, and the keyboard and mouse through Raw Input on a window of its
//! own that only takes messages, waking for every report, at every loss of
//! the focus the game's window tells of, and at least every 4 ms, above
//! the game's own threads so a wake never waits for them
//! (`RAVANA_INPUT_PRIORITY`, on unless 0). Keys
//! count only while the game's window is in front, shown and not
//! minimised, and are never kept or logged otherwise: at a loss every key
//! and button the game sees is let go at once, and on the way back those
//! down then wait to go up ([`crate::focus`]). What the keys do follows
//! the situation the game shows; the merged pad goes to the game.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MAPVK_VSC_TO_VK_EX, MapVirtualKeyW,
};
use windows::Win32::UI::Input::XboxController::{
    XINPUT_CAPABILITIES, XINPUT_CAPS_WIRELESS, XINPUT_FLAG_GAMEPAD, XINPUT_STATE, XINPUT_VIBRATION,
    XInputGetCapabilities, XInputGetState, XInputSetState,
};
use windows::Win32::UI::Input::{
    GetRawInputBuffer, GetRawInputData, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT, RAWINPUTDEVICE,
    RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
    RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetCursorPos,
    GetForegroundWindow, GetSystemMetrics, HWND_MESSAGE, IsIconic, IsWindowVisible, MSG,
    MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RI_MOUSE_HWHEEL,
    RI_MOUSE_WHEEL, RegisterClassW, SM_SWAPBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_INPUT,
    WNDCLASSW,
};
use windows::core::w;

use crate::action::{Control, Stick};
use crate::bindings;
use crate::camera;
use crate::capture::{self, Pointing};
use crate::context::{self, Context, Micros, Seat, Vehicle};
use crate::device::{self, Device};
use crate::dropout::{self, Dropout};
use crate::focus::{self, Gate, Switch};
use crate::follow;
use crate::game::{GameView, Readers, Steady};
use crate::hover;
use crate::key::{self, KEYS, Key, Stroke};
use crate::layer::{Layer, Stack};
use crate::layout::{self, Family, Situation};
use crate::lost::{self, Lost};
use crate::map;
use crate::mapper::{Event, Mapper, Route};
use crate::menu::{self, Feed};
use crate::motion::{self, Flick, Look, Pointer, Speed, Wheel};
use crate::pad::{self, Pad};
use crate::panels;
use crate::press::Schedule;
use crate::raw;
use crate::settings::{MenuCursor, Prompts};
use crate::sony;
use crate::trace::Trace;

/// How often the thread wakes when nothing reports.
const STEP: Duration = Duration::from_millis(4);

/// How often the controls file is looked at for changes.
const WATCH: Micros = 500_000;

/// How long the game's state may go unread before it is logged.
const UNREAD: Micros = 2_000_000;

/// The situation before the game is read: its menus, where it starts.
const START: Context = Context {
    stack: Stack::Exclusive(Layer::Menu),
    soft_menu: false,
};

/// How often an empty controller slot is asked again: asking one is slow.
const PROBE: Duration = Duration::from_secs(1);

/// XInput's controller slots.
const SLOTS: usize = 4;

/// How many losses and returns of the keyboard and mouse are logged.
const SWITCHES_TOLD: u32 = 8;

/// The number of Ravana's key for its menu, F4, which a pad's View and
/// Menu pressed together press too.
const MENU_KEY: u8 = 4;

/// The HID usage page and usages of the mouse and the keyboard.
const USAGES: [(u16, u16); 2] = [(1, 2), (1, 6)];

/// Raw Input's flags of the mouse's buttons going down and up, for
/// buttons 1 to 5 as the mouse numbers them.
const BUTTONS: [(u16, u16); 5] = [
    (0x0001, 0x0002),
    (0x0004, 0x0008),
    (0x0010, 0x0020),
    (0x0040, 0x0080),
    (0x0100, 0x0200),
];

/// The controller slots in use, a bit each.
static CONNECTED: AtomicU8 = AtomicU8::new(0);

/// Starts the thread that reads the devices and hands `publish` the merged
/// pad after every read; `publish` answers with the reading that holds it.
pub(crate) fn start(publish: impl Fn(Pad) -> Option<u64> + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana input"))
        .spawn(move || run(&publish));
    if let Err(error) = spawned {
        tracing::warn!(target: "input", %error, "the input thread did not start; the pad stays still");
    }
}

/// What the keyboard and mouse reported in one wait.
#[derive(Debug, Default)]
struct Reports {
    /// Keys and mouse buttons down and up, in order.
    strokes: Vec<Stroke>,
    /// Wheel notches, in order.
    notches: Vec<Key>,
    /// Motion, right and down.
    motion: (i32, i32),
}

/// Everything the thread keeps between reads.
struct Input {
    /// The thread's window that takes messages, if made.
    window: Option<HWND>,
    /// The presses `RAVANA_PRESS` asks for.
    schedule: Schedule,
    /// When the thread started, for `RAVANA_PRESS`.
    started: Instant,
    /// The controllers' slots.
    slots: [Slot; SLOTS],
    /// The keys' state machine.
    mapper: Mapper,
    /// The situation.
    context: context::Tracker,
    /// The device in use.
    device: Option<device::Tracker>,
    /// The mouse's speed on a stick.
    speed: Speed,
    /// The wheels' pointer.
    pointer: Pointer,
    /// The mouse's flicks on the vehicle's radio and vehicle menu.
    flick: Flick,
    /// The pointer on the world map.
    map: map::Pointer,
    /// The pointer on the game's menus.
    hover: hover::Follow,
    /// The trace.
    trace: Trace,
    /// The keys held as the game sees them, and those waiting to go up
    /// after a return to the game.
    gate: Gate,
    /// The keys held, as `RAVANA_PRESS` says.
    asked: Vec<bool>,
    /// The wheel's leftover units.
    wheel: Wheel,
    /// Room for Raw Input's reports.
    buffer: Vec<u64>,
    /// The last pad the keys made.
    keys_pad: Pad,
    /// The pointer led the stick at the last motion: a wheel showed, or
    /// the game gave the right stick away.
    wheel_up: bool,
    /// The input the game gives the right stick to, by its name's hash,
    /// as last read.
    stick: Option<u32>,
    /// The readings of the input the right stick is given to, held a while.
    stick_steady: Steady<u32>,
    /// The input turning what a screen shows with the right stick beside
    /// the camera's live look, by its name's hash, as last read: the mouse
    /// pushes the stick then rather than turn the camera.
    turned: Option<u32>,
    /// The readings of that input, held a while.
    turned_steady: Steady<u32>,
    /// Whether the game reads the pool cue's stroke, as last read, and the
    /// stroke on the left button.
    cue: (bool, crate::cue::Stroke),
    /// The readings of the game having a melee attack on and its attack
    /// off, held a while.
    melee_steady: Steady<()>,
    /// When the inputs on the right stick were last read.
    stick_read: Micros,
    /// The inputs seen reading the right stick so far, by their names'
    /// hashes, each logged once.
    heard: Vec<u32>,
    /// The inputs that read the right stick as last told, by their names'
    /// hashes, sorted, the rest 0, and how many changes were told.
    readers_told: ([u32; 8], u32),
    /// When the game's attack and melee inputs were last read, and whether
    /// it then had a melee attack on and its attack off.
    melee: (Micros, bool),
    /// When the game's script trigger inputs were last read, and whether a
    /// script then read both triggers.
    drill: (Micros, bool),
    /// When the game's live mappings were last read for its layout.
    layout_read: Micros,
    /// When the game's parachute controls and a fight's own inputs, its
    /// block, counter or strafe, were last read, and whether it then read
    /// each.
    parachute: (Micros, bool, bool),
    /// When the game's dive input was last read, and the one button it
    /// then read its dive on, while it did.
    dive: (Micros, Option<Control>),
    /// The boat the player drives, as last read.
    boat: Boat,
    /// The controller in use dropping out.
    dropout: Dropout,
    /// The keys routed to other controls this step.
    routes: Vec<Route>,
    /// Whether the game held its camera on foot at the last step, and how
    /// many changes of it were logged.
    held: (bool, u32),
    /// Whether the player aimed at the last read: the aim key held or
    /// latched, or the aim trigger pulled at least halfway.
    aiming: bool,
    /// When the controls file was last looked at.
    watched: Micros,
    /// Since when the game's state has not read, and whether that was
    /// logged.
    unread: Option<(Micros, bool)>,
    /// Whether the game's state has read yet.
    read_yet: bool,
    /// What Ravana's settings menu is told and the pads it keeps back.
    menu: Feed,
    /// The keys held that Windows says are up.
    lost: Lost,
    /// Whether the player's hands were empty at the last read of the game;
    /// `None` when that could not be read.
    unarmed: Option<bool>,
    /// Whether the left button pressed the melee attack too at the last
    /// step; none before the first.
    punching: Option<bool>,
    /// The phone's screen as last read, for the log.
    phone: context::Phone,
    /// How many keys were let go for Windows saying they were up, for the
    /// log.
    let_go: u32,
    /// How many losses and returns of the keyboard and mouse were logged.
    switches: u32,
}

/// Puts the input thread above the game's own threads, unless
/// `RAVANA_INPUT_PRIORITY=0`: it waits for reports nearly all the time and
/// reads each in a fraction of a millisecond, and at the game's priority a
/// report could wait for a busy core while the game's threads ran.
fn lift() {
    if std::env::var_os("RAVANA_INPUT_PRIORITY").is_some_and(|value| value == "0") {
        return;
    }
    let thread = unsafe { GetCurrentThread() };
    let lifted = unsafe { SetThreadPriority(thread, THREAD_PRIORITY_TIME_CRITICAL) };
    tracing::info!(target: "input", lifted = lifted.is_ok(), "the input thread runs above the game's threads");
}

/// Reads the devices for as long as the process runs.
fn run(publish: &dyn Fn(Pad) -> Option<u64>) {
    lift();
    sony::start();
    let mut input = Input {
        window: window(),
        schedule: Schedule::asked(),
        started: crate::press::open(),
        slots: [Slot::default(); SLOTS],
        mapper: Mapper::default(),
        context: context::Tracker::new(START),
        device: None,
        speed: Speed::default(),
        pointer: Pointer::default(),
        flick: Flick::default(),
        map: map::Pointer::default(),
        hover: hover::Follow::default(),
        trace: Trace::from_environment(),
        gate: Gate::new(),
        asked: vec![false; KEYS],
        wheel: Wheel::default(),
        buffer: vec![0; 2048],
        keys_pad: Pad::default(),
        wheel_up: false,
        stick: None,
        stick_steady: Steady::new(),
        turned: None,
        turned_steady: Steady::new(),
        cue: (false, crate::cue::Stroke::Idle),
        melee_steady: Steady::new(),
        stick_read: 0,
        heard: Vec::new(),
        readers_told: ([0; 8], 0),
        melee: (0, false),
        drill: (0, false),
        layout_read: 0,
        parachute: (0, false, false),
        dive: (0, None),
        boat: Boat::default(),
        dropout: Dropout::default(),
        routes: Vec::new(),
        held: (false, 0),
        aiming: false,
        watched: 0,
        unread: None,
        read_yet: false,
        menu: Feed::default(),
        lost: Lost::new(),
        let_go: 0,
        switches: 0,
        unarmed: None,
        punching: None,
        phone: context::Phone::default(),
    };
    if let Some(window) = input.window {
        focus::wake_through(window.0.addr());
    }
    context::publish(START, 0);
    loop {
        let reports = if let Some(window) = input.window {
            pump(
                window,
                &mut input.wheel,
                &mut input.buffer,
                crate::game_window(),
            )
        } else {
            std::thread::sleep(STEP);
            Reports::default()
        };
        input.step(&reports, publish);
    }
}

impl Input {
    /// One read: the controllers, the situation, the keys and the mouse,
    /// merged and published; while Ravana's menu is open they go to it and
    /// the game gets a pad at rest.
    fn step(&mut self, reports: &Reports, publish: &dyn Fn(Pad) -> Option<u64>) {
        let now = crate::gameinput::now();
        let elapsed = self.started.elapsed();
        let table = bindings::current();
        crate::view::follow(table.settings().first_person);
        let sony = sony::pad();
        let controllers = controllers(&mut self.slots, sony);
        if self.menu.toggles(&controllers, now) {
            panels::press(MENU_KEY);
        }
        let open = menu::open();
        let scripted = self.schedule.pad(elapsed);
        self.device_tracker(table);
        let sony = sony.filter(|_| playstation_prompts());
        if let Some(device) = &mut self.device
            && device.controller(&controllers.merged(scripted), sony.as_ref(), now)
        {
            self.trace.device(device.current(), device.generation());
        }
        self.follow_dropout(open);
        let window = crate::game_window();
        let told = self.gate.told_away(focus::losses());
        let front = !told && window.is_some_and(shown_in_front);
        let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
        let mut events = Vec::with_capacity(reports.strokes.len() + 4);
        let down = |key: Key| windows_down(key, swapped) == Some(true);
        let switch = self.gate.follow(front, down, &self.asked, &mut events);
        match switch {
            Switch::Lost => self.lose(events.len()),
            Switch::Back => self.come_back(),
            Switch::Same => {}
        }
        let takes = front && switch == Switch::Same && !recording();
        let context = self.situation(now, open);
        let held = self.gate.holds(Key::mouse(1));
        let menu = table.settings().menu_cursor;
        let (on_map, hovering) = pointed(front, context, now);
        let pointing = Pointing::of(on_map && map::wanted(), hovering, menu);
        let captured = capture::follow(window, front, context, menu, held, now, pointing);
        let over = captured || window.is_some_and(over_client);
        if takes {
            self.take_reports(reports, over, now, &mut events);
            self.gate
                .wake_up(|key| windows_down(key, swapped) == Some(false));
            self.let_go_of_lost(now, &mut events);
        }
        if let Some(window) = window.filter(|_| open && takes) {
            self.menu.keys(&reports.strokes, self.gate.held(), window);
            self.menu
                .mouse(&reports.strokes, &reports.notches, window, over);
        }
        self.menu.pad(&controllers, open, now);
        let controllers = self.menu.pass(controllers, open);
        self.press_asked(elapsed, &mut events);
        self.point(window, (on_map, hovering), &mut events);
        self.arrange(context, table);
        let mut keys = self
            .mapper
            .step(&events, context, table, now, crate::gameinput::delivery());
        crate::native::publish(self.mapper.natives());
        let felt = if takes { reports.motion } else { (0, 0) };
        let asked = self.schedule.motion(elapsed);
        let motion = (felt.0 + asked.0, felt.1 + asked.1);
        let (looks_with, aims_with) = table.look_controls(context.stack);
        let aiming =
            motion::aims(motion::pull(&keys, aims_with).max(motion::pull(&controllers, aims_with)));
        self.aiming = aiming;
        self.move_sticks(&mut keys, motion, (context, aiming, looks_with), now, table);
        self.stroke_cue(&mut keys, now);
        let merged = if recording() {
            scripted
        } else if open {
            Pad::default()
        } else {
            controllers.merged(keys).merged(scripted)
        };
        if let Some(sequence) = publish(merged) {
            self.mapper.stamp(sequence);
            if keys != self.keys_pad {
                self.trace.pad(&keys, sequence, now);
            }
        }
        self.keys_pad = keys;
        camera::report(now, self.trace.on());
        self.trace.delivered(crate::gameinput::delivery());
        if let Some(game) = crate::game_view() {
            self.trace.game(game, now);
        }
        if now.saturating_sub(self.watched) >= WATCH {
            self.watched = now;
            crate::reload(false);
        }
    }

    /// Shows the pad as gone while the controller in use has dropped out,
    /// `RAVANA_PAD_DROP` on, Ravana's menu `open` or not.
    fn follow_dropout(&mut self, open: bool) {
        let seen = dropout::Seen {
            any_pad: CONNECTED.load(Ordering::Relaxed) != 0 || sony::first().is_some(),
            last: self.device.as_ref().and_then(device::Tracker::used_last),
            blocked: open,
        };
        let gone = pad_drop() && self.dropout.read(seen);
        crate::gameinput::set_absent(gone);
    }

    /// Hands the pointer over `window` to the world map while it takes
    /// input, `on_map`, its clicks and wheel taken from `events`, and to
    /// the game's menus while one takes input, `hovering`.
    fn point(
        &mut self,
        window: Option<usize>,
        (on_map, hovering): (bool, bool),
        events: &mut Vec<Event>,
    ) {
        let at = |on: bool| {
            if on {
                window.and_then(pointer_in)
            } else {
                None
            }
        };
        self.map.step(on_map, at(on_map), events);
        self.hover.step(hovering, at(hovering));
    }

    /// Tells the mapper what the game asks of the keys in `context` beyond
    /// what `table` binds: the left button punching with empty hands, or in
    /// a fight a script holds, the duck keys diving while the game reads its
    /// dive, and keys raising the triggers gradually while a script reads
    /// both on foot.
    fn arrange(&mut self, context: Context, table: &bindings::Table) {
        let hands = if self.melee.1 {
            Some(true)
        } else {
            self.unarmed
        };
        let wanted = unarmed_click() && motion::punches(&table.settings().mouse, context, hands);
        let punch = motion::punch_held(wanted, self.gate.holds(Key::mouse(1)), self.punching);
        self.punching = Some(punch);
        self.routes.clear();
        if punch && let Some(control) = melee_control(table) {
            self.routes.push(Route {
                key: Key::mouse(1),
                control,
                only: false,
            });
        }
        let free_foot = matches!(
            context.stack,
            Stack::Base(Layer::OnFoot | Layer::Aiming | Layer::Swimming, None)
        ) && !context.soft_menu;
        if let Some(control) = self.dive.1.filter(|_| free_foot) {
            for key in action_keys(table, Layer::OnFoot, "duck") {
                self.routes.push(Route {
                    key: *key,
                    control,
                    only: true,
                });
            }
        }
        let at_the_wheel = context.stack == Stack::Base(Layer::Driving, None) && !context.soft_menu;
        if let Some(control) = self.boat.jump(table).filter(|_| at_the_wheel) {
            for key in action_keys(table, Layer::Driving, "handbrake") {
                self.routes.push(Route {
                    key: *key,
                    control,
                    only: true,
                });
            }
        }
        self.mapper.route(&self.routes);
        let on_foot = matches!(
            context.stack,
            Stack::Base(Layer::OnFoot | Layer::Aiming, None)
        );
        self.mapper
            .drill(self.drill.1, on_foot && !context.soft_menu);
        self.mapper.sprint_taps(sprint_taps());
        self.mapper.smooth_steering(smooth_steering());
    }

    /// Turns what the keyboard and mouse reported while the game's window
    /// is in front into events: mouse buttons and the wheel only with the
    /// pointer over the window, `over`.
    fn take_reports(
        &mut self,
        reports: &Reports,
        over: bool,
        now: Micros,
        events: &mut Vec<Event>,
    ) {
        for stroke in &reports.strokes {
            let masked = |key: Key| {
                key.mouse_number()
                    .is_some_and(|number| capture::masked(number, over, now))
            };
            if let Stroke::Up(key) = *stroke
                && let Some(number) = key.mouse_number()
            {
                capture::released(number);
            }
            if let Stroke::Down(key) = *stroke
                && key.is_mouse_button()
                && (!over || masked(key))
            {
                continue;
            }
            let Some(event) = self.gate.stroke(*stroke) else {
                continue;
            };
            if let Event::Down(key) | Event::Up(key) = event
                && !self.asked[key.index()]
            {
                events.push(event);
            }
            if let Event::Down(key) = event {
                self.note_key(key);
            }
        }
        if over {
            for notch in &reports.notches {
                events.push(Event::Notch(*notch));
                self.note_key(*notch);
            }
        }
        if let Some(device) = &mut self.device
            && device.motion(reports.motion, now)
        {
            self.trace.device(device.current(), device.generation());
        }
    }

    /// Lets go of the keys held that Windows has said for a while are up,
    /// as a release Raw Input lost would leave them held; the first few
    /// are logged.
    fn let_go_of_lost(&mut self, now: Micros, events: &mut Vec<Event>) {
        let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
        let read = (swapped, lost_buttons());
        let released = self.lost.released(
            self.gate.held(),
            |key| lost::says_up(key, read, async_down, scan_key),
            now,
        );
        for key in released {
            self.gate.let_go(key);
            if !self.asked[key.index()] {
                events.push(Event::Up(key));
            }
            self.let_go = self.let_go.saturating_add(1);
            if self.let_go <= 8 {
                tracing::info!(
                    target: "input",
                    key = key.name(),
                    "a key held is up as Windows says, its release never came; it is let go"
                );
            }
        }
    }

    /// The game's window lost the keyboard and mouse, `released` keys and
    /// buttons it held let go: every control the keys held comes up in this
    /// step, the mouse's motion and the wheel's leftover start again, and the
    /// first few losses are logged.
    fn lose(&mut self, released: usize) {
        self.mapper.let_go();
        self.speed.reset();
        self.pointer.reset();
        camera::clear();
        self.wheel = Wheel::default();
        self.lost = Lost::new();
        self.switches = self.switches.saturating_add(1);
        if self.switches <= SWITCHES_TOLD {
            tracing::info!(target: "input", released, "the game's window lost the keyboard and mouse; every key and button it held is let go");
        }
    }

    /// The game's window has the keyboard and mouse again: the keys and
    /// buttons down now wait to go up, the first few returns logged with
    /// them.
    fn come_back(&mut self) {
        self.switches = self.switches.saturating_add(1);
        if self.switches <= SWITCHES_TOLD {
            let waiting: Vec<&str> = self.gate.waiting().map(Key::name).collect();
            tracing::info!(target: "input", waiting = ?waiting, "the game's window has the keyboard and mouse again; keys down now count once they go up");
        }
    }

    /// Feeds the keys `RAVANA_PRESS` holds at `elapsed` and the notches it
    /// turns as events; they count as the keyboard and mouse.
    fn press_asked(&mut self, elapsed: Duration, events: &mut Vec<Event>) {
        let keys: Vec<Key> = self.schedule.keys().collect();
        for key in keys {
            let held = self.schedule.holds(key, elapsed);
            let index = key.index();
            if held == self.asked[index] {
                continue;
            }
            self.asked[index] = held;
            if self.gate.holds(key) {
                continue;
            }
            if held {
                events.push(Event::Down(key));
                self.note_key(key);
            } else {
                events.push(Event::Up(key));
            }
        }
        for key in self.schedule.notches(elapsed) {
            events.push(Event::Notch(key));
            self.note_key(key);
        }
    }

    /// `key` went down or turned: the keyboard and mouse are in use,
    /// unless it is one of Ravana's own keys.
    fn note_key(&mut self, key: Key) {
        if let Some(device) = &mut self.device
            && device.key_down(key)
        {
            self.trace.device(device.current(), device.generation());
        }
    }

    /// Makes the device tracker on the first read: pinned by
    /// `RAVANA_PROMPTS` or `prompts`, else starting with a controller when
    /// one is connected.
    fn device_tracker(&mut self, table: &bindings::Table) {
        if self.device.is_some() {
            return;
        }
        let pinned = match std::env::var("RAVANA_PROMPTS").ok().as_deref() {
            Some("keyboard") => Some(Device::Keyboard),
            Some("controller") => Some(Device::Controller),
            Some("playstation") => Some(Device::PlayStation),
            _ => match table.settings().prompts {
                Prompts::Keyboard => Some(Device::Keyboard),
                Prompts::Controller => Some(Device::Controller),
                Prompts::PlayStation => Some(Device::PlayStation),
                Prompts::Auto => None,
            },
        };
        let start = if CONNECTED.load(Ordering::Relaxed) != 0 {
            Device::Controller
        } else {
            Device::Keyboard
        };
        let tracker = device::Tracker::new(start, pinned);
        device::publish(tracker.current(), 0);
        tracing::info!(target: "input", device = ?tracker.current(), pinned = pinned.is_some(), playstation = playstation_prompts(), "prompts show");
        self.device = Some(tracker);
    }

    /// The situation at `now`: Ravana's menu while it is `open`, else read
    /// from the game when its build is known, else the unknown layer; the
    /// first few times the game's phone screen starts or stops showing are
    /// logged, with the situation the keys follow.
    fn situation(&mut self, now: Micros, open: bool) -> Context {
        let (wanted, signals) = if open {
            let menu = Context {
                stack: Stack::Exclusive(Layer::Overlay),
                soft_menu: false,
            };
            (Some(menu), None)
        } else if let Some(game) = crate::game_view() {
            let signals = game.signals();
            let aiming = self.aiming;
            let fighting = context::fighting(self.melee.1, self.parachute.2) && fight_keys();
            let parachuting = self.parachute.1;
            let swimming = self.dive.1.is_some() && swim_keys();
            (
                signals.map(|signals| {
                    let context = context::aimed(context::derive(&signals, false, false), aiming);
                    let context =
                        context::parachuting(context::fought(context, fighting), parachuting);
                    context::afoot(context::swimming(context, swimming), crate::afoot::forced())
                }),
                signals,
            )
        } else {
            let unknown = Context {
                stack: Stack::Base(Layer::Unknown, None),
                soft_menu: false,
            };
            (Some(unknown), None)
        };
        self.unarmed = signals.and_then(|signals| signals.unarmed);
        if signals.is_some_and(|signals| signals.player && signals.seat == Seat::None)
            && crate::afoot::left()
        {
            tracing::info!(target: "input", "the player left the vehicle; the next seat has its own keys");
        }
        self.boat.aboard =
            signals.is_some_and(|signals| signals.seat == Seat::Driver(Vehicle::Boat));
        if open {
            self.stick = None;
            self.melee.1 = false;
            self.drill.1 = false;
            self.dive.1 = None;
            self.parachute.1 = false;
            self.parachute.2 = false;
        } else {
            self.read_dive(now);
            self.read_boat(now);
            self.read_parachute(now);
            self.read_stick(now);
            self.read_melee(now);
            self.read_drill(now);
        }
        self.note_unread(wanted.is_some(), now);
        let first = !self.read_yet && wanted.is_some();
        self.read_yet |= first;
        if let Some(context) = self.context.update(wanted, now) {
            context::publish(context, self.context.changes());
            self.trace
                .context(context, self.context.changes(), signals.as_ref());
        } else if first {
            self.trace.context(
                self.context.current(),
                self.context.changes(),
                signals.as_ref(),
            );
        }
        if let Some(shows) = signals.and_then(|signals| self.phone.change(signals.cellphone)) {
            tracing::info!(
                target: "input",
                situation = %context::stack_words(self.context.current().stack),
                told = self.phone.told(),
                most = context::PHONE_TOLD,
                "the game's phone screen {}",
                if shows { "shows" } else { "is gone" }
            );
        }
        let context = self.context.current();
        self.read_layout(now, context);
        context
    }

    /// Reads at `now`, at most every [`STICK_EVERY`], which input the game
    /// gives the right stick to, while `RAVANA_MINIGAME_STICK` is on and
    /// the game's build is known; a change is logged.
    fn read_stick(&mut self, now: Micros) {
        if !minigame_stick() || now.saturating_sub(self.stick_read) < STICK_EVERY {
            return;
        }
        self.stick_read = now;
        let seated = matches!(
            self.context.current().stack,
            Stack::Base(
                Layer::Driving | Layer::Bicycle | Layer::Aircraft | Layer::Passenger,
                _
            )
        );
        let readers = crate::game_view().and_then(crate::game::Live::stick_readers);
        for hash in readers.iter().flat_map(Readers::heard) {
            if !self.heard.contains(&hash) && self.heard.len() < HEARD_MOST {
                self.heard.push(hash);
                tracing::info!(target: "input", input = format_args!("{hash:#010x}"), "an input of the game reads the right stick");
            }
        }
        self.tell_readers(readers);
        let read = readers.and_then(|readers| readers.given_to(seated && wheel_stick()));
        let given = self.stick_steady.step(read, now, read_hold());
        if given != self.stick {
            if let Some(input) = given {
                tracing::info!(target: "input", input = format_args!("{input:#010x}"), "an input other than the camera's look reads the right stick; the mouse points the stick (RAVANA_MINIGAME_STICK)");
            } else {
                tracing::info!(target: "input", "the camera looks with the right stick again");
            }
            self.stick = given;
        }
        let turned = readers.and_then(Readers::turned_while_looking);
        let turned = self.turned_steady.step(turned, now, read_hold());
        if turned != self.turned {
            if let Some(input) = turned {
                tracing::info!(target: "input", input = format_args!("{input:#010x}"), "an input turns what a screen shows with the right stick beside the camera's look; the mouse pushes the stick (RAVANA_MINIGAME_STICK)");
            } else {
                tracing::info!(target: "input", "no input turns a screen with the right stick beside the look; the camera takes the mouse again");
            }
            self.turned = turned;
        }
        let stroke = cue_stroke()
            && crate::game_view()
                .and_then(crate::game::Live::stroke_on)
                .unwrap_or(false);
        if stroke != self.cue.0 {
            if stroke {
                tracing::info!(target: "input", "the game reads the cue's stroke: the left button held pulls the cue back, the longer the harder, and strikes as it goes up (RAVANA_CUE_STROKE)");
            } else {
                tracing::info!(target: "input", "the game no longer reads the cue's stroke; the left button attacks again");
            }
            self.cue.0 = stroke;
        }
    }

    /// The pool cue's stroke on the left button at `now`, while the game
    /// reads it: the left stick pulled back while the button is held and
    /// pushed forward as it goes up, in `keys`, the right trigger the button
    /// pulls let go meanwhile.
    fn stroke_cue(&mut self, keys: &mut Pad, now: Micros) {
        let held = self.mapper.held(Key::mouse(1));
        let (cue, push) = self.cue.1.step(self.cue.0, held, now);
        self.cue.1 = cue;
        if let Some(push) = push {
            keys.left_y = push;
            keys.right_trigger = 0.0;
        }
    }

    /// Tells each change of the inputs `readers` names reading the right
    /// stick, with whether a look is among them and the situation, the
    /// first [`READERS_TOLD_MOST`] changes: which input a screen turns
    /// with the stick is found by playing it once.
    fn tell_readers(&mut self, readers: Option<Readers>) {
        let mut now = readers.map_or([0; 8], |readers| readers.heard);
        now.sort_unstable();
        if now == self.readers_told.0 || self.readers_told.1 >= READERS_TOLD_MOST {
            return;
        }
        self.readers_told = (now, self.readers_told.1 + 1);
        let named: Vec<String> = now
            .iter()
            .filter(|hash| **hash != 0)
            .map(|hash| format!("{hash:#010x}"))
            .collect();
        let look = readers.is_some_and(|readers| readers.look);
        tracing::info!(target: "input", inputs = named.join(","), look, situation = ?self.context.current().stack, "the inputs reading the right stick changed");
    }

    /// Reads at `now`, at most every [`STICK_EVERY`], whether the game has a
    /// melee attack on and its attack off, while `RAVANA_MELEE_CLICK` is on
    /// and the game's build is known; a change is logged.
    fn read_melee(&mut self, now: Micros) {
        if !melee_click() || now.saturating_sub(self.melee.0) < STICK_EVERY {
            return;
        }
        self.melee.0 = now;
        let read = crate::game_view()
            .and_then(crate::game::Live::melee_only)
            .unwrap_or(false);
        let only = self
            .melee_steady
            .step(read.then_some(()), now, read_hold())
            .is_some();
        if only != self.melee.1 {
            if only {
                tracing::info!(target: "input", "the game reads its melee attacks and not its attack; the left button presses the melee attack (RAVANA_MELEE_CLICK)");
            } else {
                tracing::info!(target: "input", "the game reads its attack again");
            }
            self.melee.1 = only;
        }
    }

    /// Reads at `now`, at most every [`LAYOUT_EVERY`], which of its layouts
    /// the game's live mappings are in for the half of `context`, on foot
    /// or at the wheel with nothing over it, while `RAVANA_LIVE_LAYOUT` is
    /// on and the game's build is known; the keys follow it.
    fn read_layout(&mut self, now: Micros, context: Context) {
        if !live_layout() || now.saturating_sub(self.layout_read) < LAYOUT_EVERY {
            return;
        }
        self.layout_read = now;
        let (family, situation) = match context.stack {
            Stack::Base(Layer::OnFoot | Layer::Aiming, None) => (Family::OnFoot, Situation::OnFoot),
            Stack::Base(Layer::Driving, None) => (Family::Vehicle, Situation::Vehicle),
            _ => return,
        };
        let telling = layout::telling(situation, self.boat.aboard);
        let hashes: Vec<u32> = telling.iter().map(|(hash, _)| *hash).collect();
        let Some(buttons) = crate::game_view().and_then(|game| game.buttons_of(&hashes)) else {
            return;
        };
        let seen: Vec<(&str, u16)> = telling
            .iter()
            .zip(buttons)
            .map(|((_, action), buttons)| (*action, buttons))
            .collect();
        follow::live(family, layout::fitting(situation, &seen));
    }

    /// Reads at `now`, at most every [`STICK_EVERY`], whether the game reads
    /// its parachute's controls, its brakes, turns, pitch or smoke, and a
    /// fight's own inputs, its block, counter or strafe, while
    /// `RAVANA_PARACHUTE_KEYS` or `RAVANA_FIGHT_KEYS` is on and the game's
    /// build is known; a change of either is logged.
    fn read_parachute(&mut self, now: Micros) {
        if !(parachute_keys() || fight_keys()) || now.saturating_sub(self.parachute.0) < STICK_EVERY
        {
            return;
        }
        self.parachute.0 = now;
        let live = crate::game_view().and_then(|game| game.live_of(&WATCHED));
        let (parachute, fight) = live
            .as_deref()
            .map_or((&[][..], &[][..]), |live| live.split_at(PARACHUTE.len()));
        let fighting = fight.contains(&true);
        if fighting != self.parachute.2 {
            if fighting {
                tracing::info!(target: "input", "the game reads a fight's own inputs");
            } else {
                tracing::info!(target: "input", "the game no longer reads a fight's own inputs");
            }
            self.parachute.2 = fighting;
        }
        let reads = parachute_keys() && parachute.contains(&true);
        if reads != self.parachute.1 {
            if reads {
                tracing::info!(target: "input", "the game reads its parachute's controls; the keys follow the parachute (RAVANA_PARACHUTE_KEYS)");
            } else {
                tracing::info!(target: "input", "the game no longer reads its parachute's controls");
            }
            self.parachute.1 = reads;
        }
    }

    /// Reads at `now`, at most every [`STICK_EVERY`], the one button the
    /// game reads its dive on while its dive input is live, as in the
    /// water, while `RAVANA_DIVE_KEY` is on and the game's build is known;
    /// a change is logged.
    fn read_dive(&mut self, now: Micros) {
        if !dive_key() || now.saturating_sub(self.dive.0) < STICK_EVERY {
            return;
        }
        self.dive.0 = now;
        let button = crate::game_view()
            .and_then(|game| game.buttons_of(&[DIVE]))
            .and_then(|buttons| buttons.first().copied())
            .and_then(layout::single_button);
        if button != self.dive.1 {
            if let Some(control) = button {
                tracing::info!(target: "input", button = control.name(), "the game reads its dive; the duck keys dive (RAVANA_DIVE_KEY)");
            } else {
                tracing::info!(target: "input", "the game no longer reads its dive; the duck keys duck");
            }
            self.dive.1 = button;
        }
    }

    /// Reads at `now`, at most every [`STICK_EVERY`], the one button the
    /// game reads a jump on while the player drives a boat, its vehicle's
    /// jump first and then its jump on foot; a change is logged.
    fn read_boat(&mut self, now: Micros) {
        if !self.boat.aboard {
            self.boat.button = None;
            return;
        }
        if now.saturating_sub(self.boat.read) < STICK_EVERY {
            return;
        }
        self.boat.read = now;
        let button = crate::game_view()
            .and_then(|game| game.buttons_of(&BOAT_JUMPS))
            .and_then(|buttons| buttons.into_iter().find_map(layout::single_button));
        if button != self.boat.button {
            if let Some(control) = button {
                tracing::info!(target: "input", button = control.name(), "the game reads a jump from the boat; the handbrake's keys jump (RAVANA_BOAT_KEYS)");
            }
            self.boat.button = button;
        }
    }

    /// Reads at `now`, at most every [`STICK_EVERY`], whether a script of
    /// the game reads both triggers at once, as a drill does, while
    /// `RAVANA_TRIGGER_PAIRS` is on and the game's build is known; a change
    /// is logged.
    fn read_drill(&mut self, now: Micros) {
        if !trigger_pairs() || now.saturating_sub(self.drill.0) < STICK_EVERY {
            return;
        }
        self.drill.0 = now;
        let both = crate::game_view()
            .and_then(crate::game::Live::script_triggers)
            .unwrap_or(false);
        if both != self.drill.1 {
            if both {
                tracing::info!(target: "input", "a script reads both triggers; keys raise them gradually (RAVANA_TRIGGER_PAIRS)");
            } else {
                tracing::info!(target: "input", "no script reads both triggers; keys pull them fully again");
            }
            self.drill.1 = both;
        }
    }

    /// Logs when the game's state has not read for a while, `read` saying
    /// whether it read at `now`, and when it reads again: keys stay as they
    /// were meanwhile.
    fn note_unread(&mut self, read: bool, now: Micros) {
        match self.unread {
            Some((since, logged)) if read => {
                if logged {
                    let seconds = now.saturating_sub(since) / 1_000_000;
                    tracing::info!(target: "input", seconds, "the game's situation reads again");
                }
                self.unread = None;
            }
            None if !read => self.unread = Some((now, false)),
            Some((since, false)) if !read && now.saturating_sub(since) >= UNREAD => {
                self.unread = Some((since, true));
                tracing::warn!(target: "input", "the game's situation does not read; keys stay as they were");
            }
            _ => {}
        }
    }

    /// Whether the game holds its camera at `now` with the player on foot
    /// and nothing over it, as in a minigame, while `RAVANA_CAMERA_LOCK` is
    /// on: the mouse then points the right stick. The first few changes are
    /// logged.
    fn camera_held(&mut self, context: Context, now: Micros) -> bool {
        let held = context.stack == Stack::Base(Layer::OnFoot, None)
            && !context.soft_menu
            && camera::held(now);
        if held != self.held.0 {
            self.held.0 = held;
            self.held.1 = self.held.1.saturating_add(1);
            if self.held.1 <= HELD_TOLD {
                if held {
                    tracing::info!(target: "input", "the game holds its camera still; the mouse points the right stick (RAVANA_CAMERA_LOCK)");
                } else {
                    tracing::info!(target: "input", "the game's camera is free again");
                }
            }
        }
        held
    }

    /// Hands the mouse's `motion` on where the situation gives it a place,
    /// the situation being `context`, whether the player aims, and the
    /// stick the game looks with, `looks_with`: on the wheels the pointer on
    /// that stick; in play, while the game gives the right stick to an input
    /// other than its camera's look, or holds its camera on foot, the
    /// pointer on the right stick; else
    /// the game's camera while it takes the motion,
    /// else that stick by the mouse's speed over the frame the game is in;
    /// in menus whose pointer is hidden that stick by the mouse's speed too,
    /// so it scrolls and turns previews, unless the pointer focuses their
    /// items; on the map and in soft menus nowhere.
    fn move_sticks(
        &mut self,
        keys: &mut Pad,
        motion: (i32, i32),
        (context, aiming, looks_with): (Context, bool, Stick),
        now: Micros,
        table: &bindings::Table,
    ) {
        let mouse = table.settings().mouse;
        let wheel = matches!(context.stack, Stack::Base(_, Some(Layer::Wheel)));
        let held = self.camera_held(context, now);
        let pointing = self.mapper.pointer() && pointer_key();
        let turning = crate::prompted::look_flying_in(context.stack);
        let given = (self.stick.is_some() || held || pointing)
            && matches!(context.stack, Stack::Base(_, None))
            && !context.soft_menu;
        let steering = match context.stack {
            Stack::Base(base, overlay)
                if overlay != Some(Layer::Wheel) && !context.soft_menu && !given =>
            {
                motion::steers(&mouse, base, self.mapper.free_look()) && !turning
            }
            _ => false,
        };
        if (wheel || given) != self.wheel_up {
            self.pointer.reset();
            self.flick.reset();
            self.wheel_up = wheel || given;
        }
        let (x, y) = match context.stack {
            Stack::Base(base, Some(Layer::Wheel))
                if crate::defaults::seated_menu(base) && self.mapper.vehicle_menu_held() =>
            {
                camera::clear();
                self.flick.step(motion, now)
            }
            Stack::Base(_, Some(Layer::Wheel)) => {
                camera::clear();
                self.pointer.step(motion, mouse.wheel_cursor)
            }
            Stack::Base(_, _) if given => {
                camera::clear();
                self.speed.reset();
                self.pointer.step(motion, mouse.wheel_cursor)
            }
            Stack::Base(base, _) if !context.soft_menu => {
                let look = Look::new(&mouse, base, aiming);
                if steering {
                    camera::clear();
                    let read = crate::gameinput::delivery().at;
                    self.speed.step(motion, now, read, look)
                } else if camera::takes(now) && self.turned.is_none() && !turning {
                    self.speed.reset();
                    camera::feed(motion, look, (base, &mouse), now);
                    (0.0, 0.0)
                } else {
                    camera::clear();
                    let read = crate::gameinput::delivery().at;
                    self.speed.step(motion, now, read, look)
                }
            }
            Stack::Exclusive(Layer::Menu)
                if table.settings().menu_cursor == MenuCursor::Hidden && !self.hover.on() =>
            {
                camera::clear();
                let look = Look::new(&mouse, Layer::OnFoot, false);
                let read = crate::gameinput::delivery().at;
                self.speed.step(motion, now, read, look)
            }
            _ => {
                self.speed.reset();
                camera::clear();
                (0.0, 0.0)
            }
        };
        let further = |a: f32, b: f32| if b.abs() > a.abs() { b } else { a };
        let driven = if given {
            Stick::Right
        } else if steering {
            Stick::Left
        } else {
            looks_with
        };
        let (stick_x, stick_y) = match driven {
            Stick::Left => (&mut keys.left_x, &mut keys.left_y),
            Stick::Right => (&mut keys.right_x, &mut keys.right_y),
        };
        *stick_x = further(*stick_x, x);
        *stick_y = further(*stick_y, y);
    }
}

/// Where the pointer works at `now`, the game's window in `front` or not
/// and the situation `context`: on the world map while it takes input, and
/// on a menu of the game while one takes input, unless this run records the
/// book of pipelines, whose presses the menus' focus follows alone.
fn pointed(front: bool, context: Context, now: Micros) -> (bool, bool) {
    let on_map = front && context.stack == Stack::Exclusive(Layer::Map) && map::live(now);
    let hovering = front
        && context.stack == Stack::Exclusive(Layer::Menu)
        && hover::wanted()
        && hover::live(now)
        && !recording();
    (on_map, hovering)
}

/// How often the inputs on the right stick are read: twenty times a
/// second.
const STICK_EVERY: Micros = 50_000;

/// How many inputs reading the right stick are logged, each once.
const HEARD_MOST: usize = 64;

/// The most changes of the inputs reading the right stick told in a run.
const READERS_TOLD_MOST: u32 = 400;

/// How often the game's live mappings are read for its layout: twice a
/// second.
const LAYOUT_EVERY: Micros = 500_000;

/// How many changes of the game holding its camera are logged.
const HELD_TOLD: u32 = 16;

/// Whether the keys follow the layout the game's live mappings are in,
/// `RAVANA_LIVE_LAYOUT`, on unless 0: the buttons the game reads its
/// sprint, jump, duck and other inputs on tell its layout on foot, and
/// those of its driving inputs at the wheel.
fn live_layout() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_LIVE_LAYOUT").is_none_or(|value| value != "0"))
}

/// How long a reading of the game's inputs that gives the right stick
/// away, or turns the attack off, holds against readings that do not,
/// `RAVANA_READ_HOLD`, on unless 0: a fifth of a second. The game turns a
/// script's disabled inputs on again as each frame's input starts, until
/// the script turns them off later in the frame, so a reading taken
/// between the two misses them; held, the stick stays the minigame's and
/// the click the fight's.
fn read_hold() -> Micros {
    static HOLD: OnceLock<Micros> = OnceLock::new();
    *HOLD.get_or_init(|| {
        if std::env::var_os("RAVANA_READ_HOLD").is_some_and(|value| value == "0") {
            0
        } else {
            200_000
        }
    })
}

/// Whether the weapon and radio wheel's selection reading the right stick
/// in a vehicle leaves the mouse to the camera, `RAVANA_WHEEL_STICK`, on
/// unless 0: the radio's list reads it there, and a pointer held off its
/// middle kept changing the station.
fn wheel_stick() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_WHEEL_STICK").is_none_or(|value| value != "0"))
}

/// Whether a pointer key held, Mouse4 or Right Alt on foot by default,
/// hands the mouse to a pointer on the right stick, `RAVANA_POINTER_KEY`,
/// on unless 0: for a dial, a lock or a reel the game's inputs do not show.
fn pointer_key() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_POINTER_KEY").is_none_or(|value| value != "0"))
}

/// Whether the mouse points the right stick while the game gives it to an
/// input other than the camera's look, `RAVANA_MINIGAME_STICK`, on unless
/// 0: a minigame's lock, dial or reel, which the camera would otherwise
/// take the mouse from.
fn minigame_stick() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_MINIGAME_STICK").is_none_or(|value| value != "0"))
}

/// Whether the left button strokes the pool cue while the game reads its
/// stroke on the left stick, `RAVANA_CUE_STROKE`, on unless 0.
fn cue_stroke() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_CUE_STROKE").is_none_or(|value| value != "0"))
}

/// Whether keys raise the triggers gradually while a script of the game
/// reads both at once on foot, as a drill does, `RAVANA_TRIGGER_PAIRS`,
/// off unless 1: a pull asking both triggers held read the slow rise of
/// the left one as aiming and turned to the nearest character.
fn trigger_pairs() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_TRIGGER_PAIRS").is_some_and(|value| value == "1"))
}

/// Whether the keys follow the fist fight's layer while the game holds a
/// fight that reads its melee attacks and not its attack, and reads a
/// fight's own inputs, `RAVANA_FIGHT_KEYS`, off unless 1: the left button
/// and R attack, Space dodges, the right button locks on and F grapples.
/// Off by default, as the game turns its attack off outside fights too, as
/// its partner screen does while its button is held, and reads a fight's
/// own inputs in plain play.
fn fight_keys() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_FIGHT_KEYS").is_some_and(|value| value == "1"))
}

/// Whether the left button presses the melee attack while the game has a
/// melee attack on and its attack off, as in a fight a script holds,
/// whatever the hands hold, `RAVANA_MELEE_CLICK`, on unless 0.
fn melee_click() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_MELEE_CLICK").is_none_or(|value| value != "0"))
}

/// Whether the steering keys turn a car's or a bicycle's wheel smoothly,
/// over about a tenth of a second, rather than fully at once,
/// `RAVANA_SMOOTH_STEERING`, on unless 0.
fn smooth_steering() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_SMOOTH_STEERING").is_none_or(|value| value != "0"))
}

/// Whether a sprint key held on foot while moving taps the sprint's face
/// button rather than holding it, as the game's full sprint asks of the
/// pad, `RAVANA_SPRINT_TAPS`, on unless 0.
fn sprint_taps() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_SPRINT_TAPS").is_none_or(|value| value != "0"))
}

/// Whether the game is shown its pad gone while the controller in use has
/// dropped out, so it pauses on its own screen for it, `RAVANA_PAD_DROP`,
/// on unless 0.
fn pad_drop() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_PAD_DROP").is_none_or(|value| value != "0"))
}

/// Whether this run records the book of pipelines,
/// `RAVANA_RECORD_BOOK=1`: the game then gets only the presses the run
/// makes itself, never the player's keys, mouse or pads.
fn recording() -> bool {
    static RECORDING: OnceLock<bool> = OnceLock::new();
    *RECORDING
        .get_or_init(|| std::env::var_os("RAVANA_RECORD_BOOK").is_some_and(|value| value == "1"))
}

/// Whether `window` is the window in front: keys count only then.
fn in_front(window: usize) -> bool {
    let front = unsafe { GetForegroundWindow() };
    front.0.addr() == window && window != 0
}

/// Whether `window` is the window in front, shown and not minimised.
fn shown_in_front(window: usize) -> bool {
    let handle = HWND(std::ptr::with_exposed_provenance_mut(window));
    in_front(window)
        && unsafe { IsWindowVisible(handle) }.as_bool()
        && !unsafe { IsIconic(handle) }.as_bool()
}

/// Whether Windows says `key` is down now, the mouse's first two buttons
/// swapped when `swapped`; none for a key Windows names no virtual key
/// for, nor for Pause or the wheel. A key of the numeric keypad is down
/// when its number or the arrow or other key it is with Num Lock off is.
fn windows_down(key: Key, swapped: bool) -> Option<bool> {
    if let Some(number) = key.mouse_number() {
        return Some(async_down(lost::button_key(number, swapped)?));
    }
    let (code, extended) = key.scan_code()?;
    let virtual_key = scan_key(code, extended);
    if virtual_key == 0 {
        return None;
    }
    Some(async_down(virtual_key) || key::keypad_number(code, extended).is_some_and(async_down))
}

/// Whether the cursor is over the client area of `window`.
pub(crate) fn over_client(window: usize) -> bool {
    let window = HWND(std::ptr::with_exposed_provenance_mut(window));
    let mut point = POINT::default();
    let mut area = RECT::default();
    if unsafe { GetCursorPos(&raw mut point) }.is_err() {
        return false;
    }
    if !unsafe { ScreenToClient(window, &raw mut point) }.as_bool() {
        return false;
    }
    if unsafe { GetClientRect(window, &raw mut area) }.is_err() {
        return false;
    }
    point.x >= area.left && point.x < area.right && point.y >= area.top && point.y < area.bottom
}

/// Where the cursor is over the client area of `window`, with the area's
/// size; none outside it.
fn pointer_in(window: usize) -> Option<map::Spot> {
    let window = HWND(std::ptr::with_exposed_provenance_mut(window));
    let mut point = POINT::default();
    let mut area = RECT::default();
    unsafe { GetCursorPos(&raw mut point) }.ok()?;
    if !unsafe { ScreenToClient(window, &raw mut point) }.as_bool() {
        return None;
    }
    unsafe { GetClientRect(window, &raw mut area) }.ok()?;
    let size = (area.right - area.left, area.bottom - area.top);
    let inside = (0..size.0).contains(&point.x) && (0..size.1).contains(&point.y);
    inside.then_some(map::Spot {
        pixel: (point.x, point.y),
        size,
    })
}

/// What the thread knows of a controller slot.
#[derive(Debug, Clone, Copy, Default)]
struct Slot {
    /// Whether a controller answered last time.
    connected: bool,
    /// When an empty slot may be asked again.
    next_probe: Option<Instant>,
}

/// Whether the XInput pad in `slot` is connected without a wire, as its
/// capabilities say.
fn unwired(slot: u32) -> bool {
    let mut capabilities = XINPUT_CAPABILITIES::default();
    let read = unsafe { XInputGetCapabilities(slot, XINPUT_FLAG_GAMEPAD, &raw mut capabilities) };
    read == 0 && capabilities.Flags.0 & XINPUT_CAPS_WIRELESS.0 != 0
}

/// Whether the left button may punch with empty hands on foot, unless
/// `RAVANA_UNARMED_CLICK=0`.
fn unarmed_click() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_UNARMED_CLICK").is_none_or(|value| value != "0"))
}

/// The hashes of the names of the game's parachute controls: its brakes,
/// turns, pitch and smoke.
const PARACHUTE: [u32; 5] = [
    0x272B_D8BA,
    0x948B_3EA7,
    0x8EC9_20BF,
    0xF052_6228,
    0x2574_FAB0,
];

/// The hashes of the names of a fight's own inputs: its block, counter and
/// strafe, which no other of the game's input contexts reads.
const FIGHT: [u32; 3] = [0xB5EE_EFB7, 0xEF3A_81B7, 0xC215_9568];

/// The parachute's controls, then a fight's own inputs.
const WATCHED: [u32; 8] = [
    PARACHUTE[0],
    PARACHUTE[1],
    PARACHUTE[2],
    PARACHUTE[3],
    PARACHUTE[4],
    FIGHT[0],
    FIGHT[1],
    FIGHT[2],
];

/// Whether the keys follow the parachute's layer while the game reads its
/// parachute's controls, `RAVANA_PARACHUTE_KEYS`, on unless 0.
fn parachute_keys() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_PARACHUTE_KEYS").is_none_or(|value| value != "0"))
}

/// The hash of the name of the game's dive input.
const DIVE: u32 = 0x0605_2D11;

/// The hashes of the names of the inputs a boat's jump may be read by: the
/// vehicle's jump, then the jump on foot.
const BOAT_JUMPS: [u32; 2] = [0xAA56_B926, 0xD9D0_E1C0];

/// The boat the player drives, as the keys follow it.
#[derive(Debug, Clone, Copy, Default)]
struct Boat {
    /// Whether the player drives a boat, as last read.
    aboard: bool,
    /// When the game's jumps were last read for it.
    read: Micros,
    /// The one button the game then read a jump on, while it did.
    button: Option<Control>,
}

impl Boat {
    /// The control the handbrake's keys press while the player drives a
    /// boat and `RAVANA_BOAT_KEYS` is on: the button the game reads a jump
    /// on, else the one the jump on foot is on under `table`.
    fn jump(&self, table: &bindings::Table) -> Option<Control> {
        if !self.aboard || !crate::game::boats() {
            return None;
        }
        self.button.or_else(|| {
            table
                .actions(Layer::OnFoot)
                .iter()
                .find(|action| action.name == "jump")
                .and_then(|action| action.target.control())
        })
    }
}

/// Whether the keys of the duck action on foot press the button the game
/// reads its dive on while its dive input is live, as in the water,
/// `RAVANA_DIVE_KEY`, on unless 0.
fn dive_key() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_DIVE_KEY").is_none_or(|value| value != "0"))
}

/// Whether the keys follow the swimming layer while the game reads its
/// dive, as in the water, `RAVANA_SWIM_KEYS`, on unless 0.
fn swim_keys() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_SWIM_KEYS").is_none_or(|value| value != "0"))
}

/// The keys `table` binds to `layer`'s action `name`; none when it has
/// no such action.
fn action_keys<'a>(table: &'a bindings::Table, layer: Layer, name: &str) -> &'a [Key] {
    table
        .actions(layer)
        .iter()
        .position(|action| action.name == name)
        .map_or(&[], |index| table.bound(layer, index))
}

/// The control the on-foot melee action presses under `table`.
fn melee_control(table: &bindings::Table) -> Option<Control> {
    table
        .actions(Layer::OnFoot)
        .iter()
        .find(|action| action.name == "melee")
        .and_then(|action| action.target.control())
}

/// Whether a Sony pad's use shows a PlayStation pad's buttons, unless
/// `RAVANA_PLAYSTATION_PROMPTS=0`.
fn playstation_prompts() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("RAVANA_PLAYSTATION_PROMPTS").is_none_or(|value| value != "0")
    })
}

/// The connected controllers' pads, merged, with Sony's pads, `sony`,
/// while no XInput pad is connected; arrivals and departures are logged.
fn controllers(slots: &mut [Slot; SLOTS], sony: Option<Pad>) -> Pad {
    let now = Instant::now();
    let mut merged = Pad::default();
    for (index, slot) in (0_u32..).zip(slots.iter_mut()) {
        if !slot.connected && slot.next_probe.is_some_and(|next| now < next) {
            continue;
        }
        let mut state = XINPUT_STATE::default();
        let found = unsafe { XInputGetState(index, &raw mut state) } == 0;
        if found != slot.connected {
            let wireless = found && unwired(index);
            tracing::info!(target: "input", slot = index, connected = found, wireless, "a controller came or went");
            slot.connected = found;
            let bit = 1 << index;
            if found {
                CONNECTED.fetch_or(bit, Ordering::Relaxed);
            } else {
                CONNECTED.fetch_and(!bit, Ordering::Relaxed);
            }
            device::xinput_slot(index, found.then_some(wireless));
        }
        if !found {
            slot.next_probe = Some(now + PROBE);
            continue;
        }
        let gamepad = state.Gamepad;
        merged = merged.merged(pad::from_xinput(
            gamepad.wButtons.0,
            [gamepad.bLeftTrigger, gamepad.bRightTrigger],
            [
                gamepad.sThumbLX,
                gamepad.sThumbLY,
                gamepad.sThumbRX,
                gamepad.sThumbRY,
            ],
        ));
    }
    if CONNECTED.load(Ordering::Relaxed) == 0
        && let Some(sony) = sony
    {
        merged = merged.merged(sony);
    }
    merged
}

/// Runs the connected controllers' motors: `low` and `high` frequency from
/// 0 to 1.
pub(crate) fn rumble(low: f32, high: f32) {
    sony::rumble(low, high);
    let connected = CONNECTED.load(Ordering::Relaxed);
    let vibration = XINPUT_VIBRATION {
        wLeftMotorSpeed: speed(low),
        wRightMotorSpeed: speed(high),
    };
    for slot in (0_u32..4).filter(|slot| connected & (1 << slot) != 0) {
        let _ = unsafe { XInputSetState(slot, &raw const vibration) };
    }
}

/// A motor's speed for `level`, 0 to 1.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a level clamped to 0 to 1, scaled into 16 bits"
)]
fn speed(level: f32) -> u16 {
    (level.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16
}

/// The thread's window that takes messages only, with the keyboard's and
/// mouse's raw input sent to it wherever the focus is; `None`, logged,
/// when it cannot be made.
fn window() -> Option<HWND> {
    let made = make_window();
    if let Err(error) = &made {
        tracing::warn!(target: "input", %error, "no raw keyboard and mouse input; only controllers work");
    }
    made.ok()
}

/// Makes the window [`window`] describes.
///
/// # Errors
///
/// Returns the error of the step that failed.
fn make_window() -> windows::core::Result<HWND> {
    let instance = unsafe { GetModuleHandleW(None) }?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(procedure),
        hInstance: instance.into(),
        lpszClassName: w!("RavanaInput"),
        ..WNDCLASSW::default()
    };
    if unsafe { RegisterClassW(&raw const class) } == 0 {
        return Err(windows::core::Error::from_thread());
    }
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("RavanaInput"),
            None,
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
    }?;
    let devices = USAGES.map(|(page, usage)| RAWINPUTDEVICE {
        usUsagePage: page,
        usUsage: usage,
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: window,
    });
    let size = u32::try_from(size_of::<RAWINPUTDEVICE>()).unwrap_or(0);
    unsafe { RegisterRawInputDevices(&devices, size) }?;
    Ok(window)
}

/// The window's procedure: what Windows does for any window.
unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Waits up to a step for reports, then reads every report waiting, in
/// order, and handles the thread's messages.
fn pump(window: HWND, wheel: &mut Wheel, buffer: &mut [u64], game: Option<usize>) -> Reports {
    let milliseconds = u32::try_from(STEP.as_millis()).unwrap_or(4);
    let _ = unsafe { MsgWaitForMultipleObjects(None, false, milliseconds, QS_ALLINPUT) };
    let mut reports = Reports::default();
    read_buffer(&mut reports, wheel, buffer, game);
    let mut message = MSG::default();
    while unsafe { PeekMessageW(&raw mut message, Some(window), 0, 0, PM_REMOVE) }.as_bool() {
        if message.message == WM_INPUT {
            let handle = HRAWINPUT(std::ptr::with_exposed_provenance_mut(
                usize::try_from(message.lParam.0).unwrap_or(0),
            ));
            read_message(&mut reports, wheel, handle, game);
        }
        let _ = unsafe { DispatchMessageW(&raw const message) };
    }
    read_buffer(&mut reports, wheel, buffer, game);
    key::drop_altgr_ctrl(&mut reports.strokes);
    reports
}

/// Reads every report Raw Input holds into `reports`, through `buffer`;
/// the game's window `game` measures absolute reports while it has the
/// mouse.
fn read_buffer(reports: &mut Reports, wheel: &mut Wheel, buffer: &mut [u64], game: Option<usize>) {
    let header = u32::try_from(size_of::<RAWINPUTHEADER>()).unwrap_or(0);
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
    loop {
        let mut size = u32::try_from(buffer.len() * 8).unwrap_or(0);
        let count =
            unsafe { GetRawInputBuffer(Some(buffer.as_mut_ptr().cast()), &raw mut size, header) };
        if count == 0 || count == u32::MAX {
            return;
        }
        for raw in raw::entries(buffer, count) {
            read_report(&raw, reports, wheel, swapped, game);
        }
    }
}

/// Reads the report a `WM_INPUT` message carries, `handle`, before the
/// window's procedure lets it go: a report that arrives between two reads
/// of the buffer comes as a message, and was lost with it.
fn read_message(reports: &mut Reports, wheel: &mut Wheel, handle: HRAWINPUT, game: Option<usize>) {
    let header = u32::try_from(size_of::<RAWINPUTHEADER>()).unwrap_or(0);
    let mut raw = RAWINPUT::default();
    let mut size = u32::try_from(size_of::<RAWINPUT>()).unwrap_or(0);
    let read = unsafe {
        GetRawInputData(
            handle,
            RID_INPUT,
            Some((&raw mut raw).cast()),
            &raw mut size,
            header,
        )
    };
    if read == 0 || read == u32::MAX {
        return;
    }
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
    read_report(&raw, reports, wheel, swapped, game);
}

/// Whether Windows says the virtual key `virtual_key` is down now.
fn async_down(virtual_key: u32) -> bool {
    let state = unsafe { GetAsyncKeyState(i32::try_from(virtual_key).unwrap_or(0)) };
    state < 0
}

/// The virtual key of the scan code `code`, extended or not; 0 for none.
fn scan_key(code: u8, extended: bool) -> u32 {
    let scan = u32::from(code) | if extended { 0xE000 } else { 0 };
    unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK_EX) }
}

/// Whether held mouse buttons Windows says are up are let go too,
/// `RAVANA_LOST_BUTTONS`, on unless 0: a button's release the window or
/// the reading missed left it aiming or firing until clicked again.
fn lost_buttons() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_LOST_BUTTONS").is_none_or(|value| value != "0"))
}

/// Reads one report: a key, or the mouse's buttons, wheel and motion,
/// its buttons as Windows' swapped buttons say when `swapped`; an
/// absolute report, from remote desktops and tablets, moves by how far the
/// pointer went from the middle of the game's window `game` while it has
/// the mouse.
fn read_report(
    raw: &RAWINPUT,
    reports: &mut Reports,
    wheel: &mut Wheel,
    swapped: bool,
    game: Option<usize>,
) {
    if raw.header.dwType == RIM_TYPEKEYBOARD.0 {
        let keyboard = unsafe { raw.data.keyboard };
        if let Some(stroke) = key::stroke(keyboard.MakeCode, keyboard.Flags, keyboard.VKey) {
            reports.strokes.push(stroke);
        }
        return;
    }
    if raw.header.dwType != RIM_TYPEMOUSE.0 {
        return;
    }
    let mouse = unsafe { raw.data.mouse };
    let flags = unsafe { mouse.Anonymous.Anonymous.usButtonFlags };
    let data = unsafe { mouse.Anonymous.Anonymous.usButtonData }.cast_signed();
    for (number, (down, up)) in (1_u8..).zip(BUTTONS) {
        let number = match (swapped, number) {
            (true, 1) => 2,
            (true, 2) => 1,
            (_, number) => number,
        };
        if flags & down != 0 {
            reports.strokes.push(Stroke::Down(Key::mouse(number)));
        }
        if flags & up != 0 {
            reports.strokes.push(Stroke::Up(Key::mouse(number)));
        }
    }
    if u32::from(flags) & RI_MOUSE_WHEEL != 0 {
        let notches = wheel.turn(i32::from(data));
        let key = if notches > 0 {
            Key::WHEEL_UP
        } else {
            Key::WHEEL_DOWN
        };
        reports.notches.extend(std::iter::repeat_n(
            key,
            usize::try_from(notches.unsigned_abs()).unwrap_or(0),
        ));
    }
    if u32::from(flags) & RI_MOUSE_HWHEEL != 0 {
        let notches = wheel.tilt(i32::from(data));
        let key = if notches > 0 {
            Key::WHEEL_RIGHT
        } else {
            Key::WHEEL_LEFT
        };
        reports.notches.extend(std::iter::repeat_n(
            key,
            usize::try_from(notches.unsigned_abs()).unwrap_or(0),
        ));
    }
    let (x, y) = if mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 == 0 {
        (mouse.lLastX, mouse.lLastY)
    } else if let Some(game) = game.filter(|_| capture::captured()) {
        capture::from_middle(game)
    } else {
        (0, 0)
    };
    reports.motion.0 = reports.motion.0.saturating_add(x);
    reports.motion.1 = reports.motion.1.saturating_add(y);
}
