//! The mouse on the game's menus, on the game's side, unless
//! `RAVANA_MENU_HOVER=0`. Ravana's code before the loop in which the
//! game's screens take their focus each frame notes whether a screen takes
//! input, and each time the pointer moved on a menu finds the item under it
//! and moves the focus there through the interface's own functions, as the
//! d-pad would. The loop's start and every function called are checked
//! first; on a build Ravana does not know, or one whose menus differ,
//! nothing is changed and menus keep the pointer hidden.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ravana_input::hover::{self, Interface};
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{MENU_CONTROLLER, MENU_MANAGER, MenuSites};

/// The image's base, once the loop is hooked.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// The menus' sites of the build.
static SITES: OnceLock<MenuSites> = OnceLock::new();

/// The screens' loop as it was.
static SCREENS: AtomicUsize = AtomicUsize::new(0);

/// Whether the first focus moved by the pointer was logged.
static TOLD: AtomicBool = AtomicBool::new(false);

/// A call of the game's of up to four registers, returning a register.
type Call4 = extern "system" fn(u64, u64, u64, u64) -> u64;

/// The smallest width or height a widget's rectangle counts with.
const SMALLEST: f32 = 1e-4;

/// Four floats on 16 bytes, as the interface writes a rectangle.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy)]
struct Four([f32; 4]);

/// What a focus object's target names: a widget, and no slot, part or row.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Target {
    /// The widget.
    widget: u64,
    /// Its slot, none.
    slot: i32,
    /// Its part, none.
    part: i32,
    /// Its row, none.
    row: i32,
    /// The row's part, none.
    row_part: i32,
}

/// `at` as a register.
fn register(at: usize) -> u64 {
    u64::try_from(at).unwrap_or(0)
}

/// Calls the game's function at `at` with `arguments`; what it returns in
/// its register.
///
/// # Safety
///
/// `at` is the screens' loop as it was, or a function of the build the
/// sites are for, checked byte for byte when the loop was hooked, that
/// takes no more than the four registers given, each what it expects
/// there; it runs on the game's thread inside the screens' loop.
unsafe fn call(at: usize, arguments: [u64; 4]) -> u64 {
    let function = unsafe { std::mem::transmute::<usize, Call4>(at) };
    let [first, second, third, fourth] = arguments;
    function(first, second, third, fourth)
}

/// The game's interface at `base`, through its build's sites.
#[derive(Debug, Clone, Copy)]
struct Game {
    /// The image's base.
    base: usize,
    /// The menus' sites.
    sites: &'static MenuSites,
}

impl Interface for Game {
    /// The widget's rectangle, from the interface's own getter; none when
    /// it gives no size.
    fn bounds(&self, widget: usize) -> Option<[f32; 4]> {
        let mut rect = Four([f32::NAN; 4]);
        let out = register((&raw mut rect.0).addr());
        let offset = self.sites.calls.bounds.offset;
        let _ = unsafe { call(self.base + offset, [register(widget), out, 0, 0]) };
        let [.., width, height] = rect.0;
        let fits =
            rect.0.iter().all(|part| part.is_finite()) && width > SMALLEST && height > SMALLEST;
        fits.then_some(rect.0)
    }

    /// The node's own answer, from the kind's function.
    fn focusable(&self, node: usize, manager: bool) -> bool {
        let calls = self.sites.calls;
        let offset = if manager {
            calls.manager_focusable.offset
        } else {
            calls.controller_focusable.offset
        };
        let answer = unsafe { call(self.base + offset, [register(node), 0, 0, 0]) };
        answer & 0xFF != 0
    }

    /// Whether the widget has a list of rows.
    fn list(&self, widget: usize) -> bool {
        let offset = self.sites.calls.list_of.offset;
        (unsafe { call(self.base + offset, [register(widget), 0, 0, 0]) }) != 0
    }

    /// The row's id, from the list's own function.
    fn row(&self, widget: usize, place: usize) -> Option<i32> {
        let place = u32::try_from(place).ok()?;
        let offset = self.sites.calls.row_id.offset;
        let answer = unsafe {
            call(
                self.base + offset,
                [register(widget), u64::from(place), 0, 0],
            )
        };
        let id = u32::try_from(answer & u64::from(u32::MAX))
            .ok()?
            .cast_signed();
        (id != -1).then_some(id)
    }

    /// The highlight's table in the image.
    fn highlight(&self) -> usize {
        self.base + self.sites.highlight_table
    }

    /// Through the kind's own target setter.
    fn target(&self, manager: bool, root: usize, widget: usize) {
        let calls = self.sites.calls;
        let (offset, how) = if manager {
            (calls.manager_target.offset, MENU_MANAGER.how)
        } else {
            (calls.controller_target.offset, MENU_CONTROLLER.how)
        };
        let target = Target {
            widget: register(widget),
            slot: -1,
            part: -1,
            row: -1,
            row_part: -1,
        };
        let at = register((&raw const target).addr());
        let _ = unsafe { call(self.base + offset, [register(root), at, u64::from(how), 0]) };
    }

    /// Through the kind's own processing of a list's focus, at once.
    fn process(&self, manager: bool, list: usize) {
        let calls = self.sites.calls;
        let (offset, how) = if manager {
            (calls.manager_process.offset, MENU_MANAGER.how)
        } else {
            (calls.controller_process.offset, MENU_CONTROLLER.how)
        };
        let _ = unsafe { call(self.base + offset, [register(list), u64::from(how), 1, 0]) };
    }
}

/// The pointer's work at the loop over the `count` screens at `screens`: a
/// screen taking input is noted, and the pointer, when it moved, focuses
/// what lies under it.
fn hovered(game: Game, screens: usize, count: usize) {
    if !hover::taking(screens, count) {
        return;
    }
    hover::noted();
    let Some(pointer) = hover::take() else {
        return;
    };
    if let Some(found) = hover::under(&game, screens, count, pointer) {
        hover::focus(&game, found);
        if !TOLD.swap(true, Ordering::Relaxed) {
            tracing::info!(target: "input", hover = ?found, "the pointer moved the focus of the game's menus");
        }
    }
}

/// In place of the screens' loop: the pointer's work on the screens it is
/// handed, then the loop as it was.
extern "system" fn screens(count: u64, list: u64, r8: u64, r9: u64) -> u64 {
    if let (Some(sites), base) = (SITES.get(), BASE.load(Ordering::Acquire))
        && base != 0
        && let (Ok(count), Ok(at)) = (
            usize::try_from(count & u64::from(u32::MAX)),
            usize::try_from(list),
        )
    {
        hovered(Game { base, sites }, at, count);
    }
    unsafe { call(SCREENS.load(Ordering::Acquire), [count, list, r8, r9]) }
}

/// Puts Ravana's code before the screens' loop in the image at `base`
/// whose executable hashes to `build`, unless `RAVANA_MENU_HOVER=0`: the
/// loop and every function the pointer calls checked first, nothing changed
/// when one differs. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !hover::wanted() {
        return;
    }
    let Some(sites) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.menus)
    else {
        tracing::info!(target: "host", "this build is unknown to Ravana; menus keep the pointer hidden (RAVANA_MENU_HOVER)");
        return;
    };
    if let Some(offset) = sites.verify(base, patch::holds) {
        tracing::warn!(target: "host", offset = format_args!("{offset:#x}"), "the game's menus differ from the known build's; menus keep the pointer hidden (RAVANA_MENU_HOVER)");
        return;
    }
    let _ = SITES.set(sites);
    BASE.store(base, Ordering::Release);
    let placed = unsafe {
        detour::detour(
            base + sites.screens.offset,
            sites.screens.start,
            sites.screens.moved,
            screens as *const () as usize,
            &SCREENS,
        )
    };
    match placed {
        Ok(()) => {
            hover::hooked();
            tracing::info!(target: "host", "the pointer shows in the game's menus and the item under it takes the focus (RAVANA_MENU_HOVER)");
        }
        Err(error) => {
            BASE.store(0, Ordering::Release);
            tracing::warn!(target: "host", %error, "the game's menus could not be reached; menus keep the pointer hidden (RAVANA_MENU_HOVER)");
        }
    }
}
