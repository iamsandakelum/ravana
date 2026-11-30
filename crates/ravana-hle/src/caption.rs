//! The title of the game's window: the game's name and "(PC Port by
//! Ravana)", then the graphics card, the display's mode and the display once
//! frames are shown. The window is titled as it is made. A thread of
//! Ravana's own, behind the game's, names each display frames go to and
//! asks the window's thread to show the new title, waiting on it only
//! briefly, as the game's thread may not take messages for a while; the
//! newest title is the one shown. A display Windows' display configuration
//! does not describe yet, as while displays are switched, is asked of again
//! and named by what the presenter told only after a few tries. The window's
//! thread sets the text itself, in UTF-16, without the game's procedure. The
//! game's own titles for its window are answered and kept out.

mod name;

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use ravana_core::{Console, Output, Screen};
use ravana_sys::display::Target;
use ravana_sys::machine::Machine;

use name::Place;

/// The name of the message that asks the window's thread to show the
/// newest title.
const MESSAGE_NAME: &str = "RavanaTitle";

/// How long the window's thread is waited on to take the title.
const SEND_WAIT: Duration = Duration::from_millis(200);

/// How long before the window's thread is asked again when it did not
/// take the title, and Windows' display configuration again when it did not
/// describe the display.
const RETRY: Duration = Duration::from_secs(1);

/// How many times Windows' display configuration is asked of a display,
/// [`RETRY`] apart, before the title names it by what the presenter told.
const LOOKUPS: u32 = 3;

/// How long before Windows' display configuration is asked again of a
/// display it did not describe in [`LOOKUPS`] tries.
const LOOK_AGAIN: Duration = Duration::from_secs(10);

/// The title of the game's window.
static CAPTION: Caption = Caption::new();

/// The title's newest text and what is still to be named.
#[derive(Debug)]
struct State {
    /// The newest title; empty until the first is made.
    text: String,
    /// How many titles were made: the newest one's number.
    made: u64,
    /// Where frames are shown, told and not yet named.
    pending: Option<Screen>,
    /// Whether the naming thread runs.
    started: bool,
}

/// A place frames are shown whose display Windows' display configuration
/// has not described yet.
#[derive(Debug)]
struct Unnamed {
    /// The place, as told.
    screen: Screen,
    /// How many times the configuration was asked of it.
    asked: u32,
}

/// A window's title.
#[derive(Debug)]
struct Caption {
    /// The game's name, once read.
    game: OnceLock<String>,
    /// The output the game makes, once read.
    output: OnceLock<String>,
    /// The newest title and what is still to be named.
    state: Mutex<State>,
    /// Wakes the naming thread when frames are shown somewhere new.
    told: Condvar,
    /// The window, once made, as an address.
    window: AtomicUsize,
    /// The number of the title the window shows.
    shown: AtomicU64,
}

impl Caption {
    /// A title for a window still to be made.
    const fn new() -> Self {
        Self {
            game: OnceLock::new(),
            output: OnceLock::new(),
            state: Mutex::new(State {
                text: String::new(),
                made: 0,
                pending: None,
                started: false,
            }),
            told: Condvar::new(),
            window: AtomicUsize::new(0),
            shown: AtomicU64::new(0),
        }
    }

    /// The state, whether or not a panicking thread held it.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The game's name, read the first time.
    fn game(&self) -> &str {
        self.game.get_or_init(read_game)
    }

    /// The output the game makes, read the first time.
    fn output(&self) -> &str {
        self.output.get_or_init(read_output)
    }

    /// The newest title and its number; the game's name and the port's
    /// until frames are shown.
    fn newest(&self) -> (String, u64) {
        let mut state = self.lock();
        if state.made == 0 {
            state.text = name::title(self.game(), self.output(), None);
            state.made = 1;
        }
        (state.text.clone(), state.made)
    }

    /// Makes `text` the newest title; whether it differs from the last.
    fn retitle(&self, text: String) -> bool {
        let _ = self.newest();
        let mut state = self.lock();
        if state.text == text {
            return false;
        }
        state.text = text;
        state.made += 1;
        true
    }

    /// Shows the newest title in `window`, on the window's own thread.
    fn show(&self, window: usize) {
        let (text, made) = self.newest();
        if ravana_sys::window::set_text(window, &text) {
            self.shown.fetch_max(made, Ordering::AcqRel);
        }
    }

    /// Takes `window`, the game's new window, and titles it, on its own
    /// thread.
    fn adopt(&self, window: usize) {
        self.window.store(window, Ordering::Release);
        self.show(window);
        tracing::info!(target: "window", title = %self.newest().0, "the game's window is titled");
    }

    /// Whether `window` is the game's window, whose title is Ravana's.
    fn answers(&self, window: usize) -> bool {
        window != 0 && window == self.window.load(Ordering::Acquire)
    }

    /// Notes that frames are shown on `screen` now, for the naming thread,
    /// which starts the first time.
    fn tell(&'static self, screen: &Screen) {
        let mut state = self.lock();
        state.pending = Some(screen.clone());
        let start = !std::mem::replace(&mut state.started, true);
        drop(state);
        self.told.notify_one();
        if start {
            let spawned = std::thread::Builder::new()
                .name(String::from("ravana title"))
                .spawn(move || self.serve());
            if let Err(error) = spawned {
                tracing::warn!(target: "window", %error, "no thread to name the display in the window's title");
            }
        }
    }

    /// The naming thread: names each place frames are shown and has the
    /// window show the title, behind the game's threads and on the
    /// processor's efficient cores where it has them. A display Windows'
    /// display configuration has not described is asked of again, and the
    /// window's thread again while it does not take the newest title.
    fn serve(&self) {
        let sets = ravana_sys::cpu::efficiency_sets().unwrap_or_default();
        if !sets.is_empty() {
            let _ = ravana_sys::cpu::keep_current_thread_on(&sets);
        }
        let _ =
            ravana_sys::cpu::set_current_thread_priority(ravana_sys::cpu::Priority::BelowNormal);
        let mut unnamed = None;
        let mut timeout = None;
        loop {
            if let Some(screen) = self.wait(timeout) {
                unnamed = Some(Unnamed { screen, asked: 0 });
            }
            unnamed = unnamed.and_then(|unnamed| {
                self.name(unnamed, |screen| {
                    ravana_sys::display::target(&screen.device, &screen.name)
                })
            });
            timeout = if self.deliver() {
                unnamed.as_ref().map(|unnamed| {
                    if unnamed.asked < LOOKUPS {
                        RETRY
                    } else {
                        LOOK_AGAIN
                    }
                })
            } else {
                Some(RETRY)
            };
        }
    }

    /// Waits for a place to be told, at most `timeout` when one is given,
    /// and takes it.
    fn wait(&self, timeout: Option<Duration>) -> Option<Screen> {
        let state = self.lock();
        let mut state = match timeout {
            Some(timeout) => {
                self.told
                    .wait_timeout_while(state, timeout, |state| state.pending.is_none())
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => self
                .told
                .wait_while(state, |state| state.pending.is_none())
                .unwrap_or_else(PoisonError::into_inner),
        };
        state.pending.take()
    }

    /// Has `describe` describe the display of `unnamed` as Windows' display
    /// configuration does and titles the window after it once described, or
    /// by what the presenter told once asked [`LOOKUPS`] times; `unnamed`,
    /// asked once more, while it is not described.
    fn name(
        &self,
        unnamed: Unnamed,
        describe: impl FnOnce(&Screen) -> Option<Target>,
    ) -> Option<Unnamed> {
        let Unnamed { screen, asked } = unnamed;
        let asked = asked.saturating_add(1);
        let target = describe(&screen);
        if target.is_some() || asked == LOOKUPS {
            let place = place(&screen, target.as_ref());
            let text = name::title(self.game(), self.output(), Some(&place));
            if self.retitle(text.clone()) {
                tracing::info!(
                    target: "window",
                    title = %text,
                    mode = %place.mode(),
                    display = %place.display,
                    "the game's window is titled"
                );
            }
        }
        target.is_none().then_some(Unnamed { screen, asked })
    }

    /// Asks the window's thread to show the newest title, waiting on it at
    /// most [`SEND_WAIT`]; whether nothing is left to ask: the window shows
    /// the newest title, is gone or is still to be made.
    fn deliver(&self) -> bool {
        let Some(message) = message() else {
            return true;
        };
        let window = self.window.load(Ordering::Acquire);
        let made = self.lock().made;
        window == 0
            || self.shown.load(Ordering::Acquire) >= made
            || !ravana_sys::window::exists(window)
            || ravana_sys::window::send(window, message, SEND_WAIT)
    }
}

/// The game's name: its manifest's display name, else its executable's
/// file stem.
fn read_game() -> String {
    let stem = std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let manifest = crate::runtime::manifest();
    name::game(
        manifest.map(|manifest| manifest.display_name.as_str()),
        &stem,
    )
}

/// The output the game makes: the one the launcher set, else the console's
/// own, 1080p on a Series S and 2160p on a Series X.
fn read_output() -> String {
    let set = std::env::var("RAVANA_OUTPUT")
        .ok()
        .and_then(|value| value.parse::<Output>().ok())
        .filter(|&output| output != Output::Auto);
    let output = set.unwrap_or(match crate::console() {
        Console::SeriesS => Output::P1080,
        Console::SeriesX => Output::P2160,
    });
    output.key().to_owned()
}

/// The PC as its firmware names it, read once.
fn machine() -> &'static Machine {
    static MACHINE: OnceLock<Machine> = OnceLock::new();
    MACHINE.get_or_init(ravana_sys::machine::machine)
}

/// What the title says of `screen`: the card, then the display's mode and
/// name as `target`, Windows' display configuration, describes them, or as
/// the presenter told where it describes none.
fn place(screen: &Screen, target: Option<&Target>) -> Place {
    let size = target
        .map(|target| target.size)
        .filter(|&(width, height)| width > 0 && height > 0)
        .unwrap_or(screen.size);
    let refresh = target
        .and_then(Target::hertz)
        .or_else(|| (screen.refresh > 0).then(|| f64::from(screen.refresh)));
    Place {
        card: screen.card.clone(),
        size,
        refresh,
        display: name::display(target, &screen.name, machine()),
    }
}

/// The message that asks the window's thread to show the newest title;
/// `None` when Windows refuses one.
pub(crate) fn message() -> Option<u32> {
    static MESSAGE: OnceLock<Option<u32>> = OnceLock::new();
    *MESSAGE.get_or_init(|| ravana_sys::window::message(MESSAGE_NAME))
}

/// The title for the game's window as it is made.
pub(crate) fn text() -> String {
    CAPTION.newest().0
}

/// Takes `window`, the game's new window, and titles it, on its own
/// thread.
pub(crate) fn adopt(window: usize) {
    CAPTION.adopt(window);
}

/// Shows the newest title in `window`, the game's window, on its own
/// thread.
pub(crate) fn show(window: usize) {
    CAPTION.show(window);
}

/// Whether `window` is the game's window, whose title is Ravana's: the
/// game's own titles for it are answered and kept out.
pub(crate) fn answers(window: usize) -> bool {
    CAPTION.answers(window)
}

/// Titles the game's window after `screen`, where frames are shown now: a
/// thread of Ravana's names the display and has the window show it.
pub fn shown_on(screen: &Screen) {
    CAPTION.tell(screen);
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use ravana_core::Screen;
    use ravana_sys::display::{Link, Product, Target};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
    };
    use windows::core::w;

    use super::{Caption, LOOKUPS, Unnamed, name};

    /// A hidden window made on this thread, as an address.
    fn window() -> usize {
        let made = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Before"),
                WINDOW_STYLE(0),
                0,
                0,
                16,
                16,
                None,
                None,
                None,
                None,
            )
        };
        made.unwrap().0.expose_provenance()
    }

    /// Closes the window at `address`.
    fn close(address: usize) {
        let window = HWND(std::ptr::with_exposed_provenance_mut(address));
        unsafe { DestroyWindow(window) }.unwrap();
    }

    /// A title for a game named `Example`, its output left out.
    fn example() -> &'static Caption {
        let caption = Box::leak(Box::new(Caption::new()));
        caption.game.set(String::from("Example")).unwrap();
        caption.output.set(String::new()).unwrap();
        caption
    }

    /// A place frames are shown, as the presenter tells it.
    fn screen() -> Screen {
        Screen {
            card: String::from("A Graphics Card"),
            device: String::from(r"\\.\NO_SUCH_DISPLAY"),
            name: String::from("A Display"),
            size: (1920, 1080),
            refresh: 59,
        }
    }

    /// The window is titled as it is made, the game's name and the port's
    /// until frames are shown; only the game's window is answered for.
    #[test]
    fn titles_the_window_as_it_is_made() {
        let caption = example();
        let game = window();
        let other = window();
        caption.adopt(game);
        assert_eq!(
            ravana_sys::window::text(game),
            "Example (PC Port by Ravana)"
        );
        assert_eq!(ravana_sys::window::text(other), "Before");
        assert!(caption.answers(game));
        assert!(!caption.answers(other));
        assert!(!caption.answers(0));
        close(game);
        close(other);
    }

    /// A place told after the window is made reaches its title once the
    /// window's thread takes the newest one; a title already shown is not
    /// made again.
    #[test]
    fn retitles_when_frames_are_shown_somewhere_new() {
        let caption = example();
        let game = window();
        caption.adopt(game);
        let place = name::Place {
            card: String::from("A Graphics Card"),
            size: (1920, 1080),
            refresh: Some(60.0),
            display: String::from("A Display"),
        };
        let text = name::title(caption.game(), caption.output(), Some(&place));
        assert!(caption.retitle(text.clone()));
        assert!(!caption.retitle(text.clone()));
        caption.show(game);
        assert_eq!(ravana_sys::window::text(game), text);
        assert_eq!(
            text,
            "Example (PC Port by Ravana) - A Graphics Card on 1920x1080 @ 60 Hz at A Display"
        );
        close(game);
    }

    /// A display Windows' display configuration does not describe keeps the
    /// title as it was for a few tries, is then named by what the presenter
    /// told, never taken for the PC's own panel, and in full once described.
    #[test]
    fn names_displays_once_described() {
        let caption = example();
        let mut unnamed = Some(Unnamed {
            screen: screen(),
            asked: 0,
        });
        for _ in 1..LOOKUPS {
            unnamed = caption.name(unnamed.unwrap(), |_| None);
            assert_eq!(caption.newest().0, "Example (PC Port by Ravana)");
        }
        unnamed = caption.name(unnamed.unwrap(), |_| None);
        assert_eq!(
            caption.newest().0,
            "Example (PC Port by Ravana) - A Graphics Card on 1920x1080 @ 59 Hz at A Display"
        );
        unnamed = caption.name(unnamed.unwrap(), |_| None);
        assert_eq!(caption.newest().1, 2);
        let described = Target {
            size: (1920, 1080),
            refresh: (60_000, 1001),
            link: Link::External,
            name: String::from("A Display"),
            product: Some(Product {
                maker: String::from("ACR"),
                code: 0x0001,
            }),
        };
        assert!(
            caption
                .name(unnamed.unwrap(), |screen| {
                    assert_eq!(screen.name, "A Display");
                    Some(described)
                })
                .is_none()
        );
        assert_eq!(
            caption.newest().0,
            "Example (PC Port by Ravana) - A Graphics Card on 1920x1080 @ 59.94 Hz at Acer A Display"
        );
        let unnamed_panel = Screen {
            name: String::new(),
            ..screen()
        };
        let caption = example();
        let mut unnamed = Some(Unnamed {
            screen: unnamed_panel,
            asked: 0,
        });
        for _ in 0..LOOKUPS {
            unnamed = caption.name(unnamed.unwrap(), |_| None);
        }
        assert!(unnamed.is_some());
        assert!(caption.newest().0.ends_with(" @ 59 Hz at display"));
    }

    /// The naming thread names a told display and gives up on a window
    /// whose thread does not take messages, without waiting long.
    #[test]
    fn names_told_displays_without_waiting_on_the_window() {
        let caption = example();
        let game = window();
        caption.adopt(game);
        let started = Instant::now();
        caption.tell(&screen());
        while caption.lock().made < 2 && started.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            caption.lock().text,
            "Example (PC Port by Ravana) - A Graphics Card on 1920x1080 @ 59 Hz at A Display"
        );
        assert_eq!(
            ravana_sys::window::text(game),
            "Example (PC Port by Ravana)"
        );
        caption.show(game);
        assert_eq!(ravana_sys::window::text(game), caption.lock().text);
        close(game);
    }
}
