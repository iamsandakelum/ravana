//! Which layers of keys are in effect, from what the game shows: a menu,
//! the map, a wheel, or what the player is doing. Only signals known to
//! mean a menu take every key; the rest only free the mouse. A base
//! layer must hold a moment before keys follow it, so a flicker of the
//! game's state never moves them, and so must the phone's screen showing
//! or going; menus and wheels apply at once.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::layer::{Layer, Stack};

/// Microseconds on the input system's clock.
pub type Micros = u64;

/// How long a new base layer, or the phone's screen showing or going,
/// must hold before keys follow it.
const SETTLE: Micros = 50_000;

/// A vehicle's kind, as far as keys care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vehicle {
    /// A car, motorbike or anything else driven on land.
    Road,
    /// A boat: driven as a car is, its jump on the key of the jump on
    /// foot.
    Boat,
    /// A bicycle.
    Bicycle,
    /// A plane, helicopter or blimp.
    Aircraft,
}

/// Where the player sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Seat {
    /// In no vehicle.
    #[default]
    None,
    /// Driving `Vehicle`.
    Driver(Vehicle),
    /// In a vehicle someone else drives.
    Passenger,
}

/// What the game shows, read at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[expect(clippy::struct_excessive_bools, reason = "each a flag the game keeps")]
pub struct Signals {
    /// The front end runs.
    pub frontend: bool,
    /// A local player exists.
    pub player: bool,
    /// The game is paused for the player, a menu or the system.
    pub paused: bool,
    /// A further pause holds the game.
    pub extra_pause: bool,
    /// A modal screen is open.
    pub modal: bool,
    /// The pause menu shows.
    pub pause_menu: bool,
    /// A shop shows.
    pub shop_menu: bool,
    /// The full map shows.
    pub map: bool,
    /// The weapon, equipment or radio wheel shows.
    pub quick_select: bool,
    /// The phone shows.
    pub cellphone: bool,
    /// The home menu shows.
    pub home_menu: bool,
    /// The credits show.
    pub credits: bool,
    /// Where the player sits.
    pub seat: Seat,
    /// Whether the player's hands are empty, as the weapon in hand says;
    /// `None` when that cannot be read.
    pub unarmed: Option<bool>,
}

/// The layers in effect, and whether the mouse is freed though the keys
/// stay with the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context {
    /// The layers.
    pub stack: Stack,
    /// A screen the game pauses for that is not known to be a menu: the
    /// mouse is freed and does not look, the keys stay.
    pub soft_menu: bool,
}

impl Default for Context {
    /// On foot, before anything is read.
    fn default() -> Self {
        Self {
            stack: Stack::Base(Layer::OnFoot, None),
            soft_menu: false,
        }
    }
}

/// The base layer for `seat`.
fn base(seat: Seat) -> Layer {
    match seat {
        Seat::None => Layer::OnFoot,
        Seat::Driver(Vehicle::Road | Vehicle::Boat) => Layer::Driving,
        Seat::Driver(Vehicle::Bicycle) => Layer::Bicycle,
        Seat::Driver(Vehicle::Aircraft) => Layer::Aircraft,
        Seat::Passenger => Layer::Passenger,
    }
}

/// The context `signals` give, Ravana's own text entry and menu first:
/// the map over the pause menu; menus on the front end, with no player,
/// paused, or with the pause menu or a shop shown; the wheel over the
/// base layer, else the phone while its screen shows; for modal screens
/// and further pauses a soft menu, with the dialog's keys over the base
/// layer when nothing else is.
#[must_use]
pub fn derive(signals: &Signals, text_entry: bool, overlay: bool) -> Context {
    let exclusive = |layer| Context {
        stack: Stack::Exclusive(layer),
        soft_menu: false,
    };
    if overlay {
        return exclusive(Layer::Overlay);
    }
    if text_entry {
        return exclusive(Layer::TextEntry);
    }
    if signals.player && !signals.frontend && signals.map {
        return exclusive(Layer::Map);
    }
    if signals.frontend
        || !signals.player
        || signals.paused
        || signals.pause_menu
        || signals.shop_menu
    {
        return exclusive(Layer::Menu);
    }
    let soft_menu = !signals.quick_select && (signals.modal || signals.extra_pause);
    let overlay = if signals.quick_select {
        Some(Layer::Wheel)
    } else if signals.cellphone {
        Some(Layer::Phone)
    } else {
        soft_menu.then_some(Layer::Dialog)
    };
    Context {
        stack: Stack::Base(base(signals.seat), overlay),
        soft_menu,
    }
}

/// `context` with the player `aiming`: on foot, the aiming layer, whose
/// keys zoom a scope on the mouse wheel and throw at once; elsewhere as it
/// is.
#[must_use]
pub(crate) fn aimed(context: Context, aiming: bool) -> Context {
    match context.stack {
        Stack::Base(Layer::OnFoot, overlay) if aiming => Context {
            stack: Stack::Base(Layer::Aiming, overlay),
            ..context
        },
        _ => context,
    }
}

/// Whether the game holds a fist fight: it reads its melee attacks and not
/// its attack, `melee_only`, and reads a fight's own inputs, `own`; either
/// alone is not a fight, as a place without shooting turns the attack off.
#[must_use]
pub(crate) const fn fighting(melee_only: bool, own: bool) -> bool {
    melee_only && own
}

/// `context` with the game holding a fight that reads its melee attacks
/// and not its attack, `fighting`: on foot, aiming or not, the fist
/// fight's layer, whose keys attack, dodge, lock on and grapple; elsewhere
/// as it is.
#[must_use]
pub(crate) fn fought(context: Context, fighting: bool) -> Context {
    match context.stack {
        Stack::Base(Layer::OnFoot | Layer::Aiming, overlay) if fighting => Context {
            stack: Stack::Base(Layer::Melee, overlay),
            ..context
        },
        _ => context,
    }
}

/// `context` with the keys on foot asked for in a vehicle's seat,
/// `forced`: in a seat, the keys on foot, any layer over them kept;
/// elsewhere as it is.
#[must_use]
pub(crate) fn afoot(context: Context, forced: bool) -> Context {
    match context.stack {
        Stack::Base(
            Layer::Driving | Layer::Bicycle | Layer::Aircraft | Layer::Passenger,
            overlay,
        ) if forced => Context {
            stack: Stack::Base(Layer::OnFoot, overlay),
            ..context
        },
        _ => context,
    }
}

/// `context` with the game reading its dive, `swimming`, as in the water:
/// on foot, aiming or not, the swimming layer, whose keys dive, surface
/// and swim fast; elsewhere as it is.
#[must_use]
pub(crate) fn swimming(context: Context, swimming: bool) -> Context {
    match context.stack {
        Stack::Base(Layer::OnFoot | Layer::Aiming, overlay) if swimming => Context {
            stack: Stack::Base(Layer::Swimming, overlay),
            ..context
        },
        _ => context,
    }
}

/// `context` with the game reading its parachute's controls,
/// `parachuting`: on foot, aiming or not, the parachute's layer; elsewhere
/// as it is.
#[must_use]
pub(crate) fn parachuting(context: Context, parachuting: bool) -> Context {
    match context.stack {
        Stack::Base(Layer::OnFoot | Layer::Aiming, overlay) if parachuting => Context {
            stack: Stack::Base(Layer::Parachute, overlay),
            ..context
        },
        _ => context,
    }
}

/// Follows the context over time: settles base layers and the phone's
/// screen, keeps the last context when the game cannot be read, and
/// counts changes.
#[derive(Debug, Clone)]
pub struct Tracker {
    /// The context in effect.
    current: Context,
    /// A base layer seen, and since when, not yet in effect.
    pending: Option<(Layer, Micros)>,
    /// The phone's screen seen showing or gone, as the overlay it leaves,
    /// and since when, not yet in effect.
    phone: Option<(Option<Layer>, Micros)>,
    /// Changes so far.
    changes: u32,
}

impl Tracker {
    /// A tracker starting in `context`.
    #[must_use]
    pub const fn new(context: Context) -> Self {
        Self {
            current: context,
            pending: None,
            phone: None,
            changes: 0,
        }
    }

    /// The overlay keys follow at `now`, the game showing `after` where
    /// `before` is in effect: the phone's screen showing or going only
    /// once it has held [`SETTLE`], so its keys never come and go with a
    /// flicker of the game's state; any other change at once.
    fn overlay(
        &mut self,
        before: Option<Layer>,
        after: Option<Layer>,
        now: Micros,
    ) -> Option<Layer> {
        let phone = matches!(
            (before, after),
            (None, Some(Layer::Phone)) | (Some(Layer::Phone), None)
        );
        if !phone {
            self.phone = None;
            return after;
        }
        match self.phone {
            Some((seen, since)) if seen == after => {
                if now.saturating_sub(since) >= SETTLE {
                    self.phone = None;
                    after
                } else {
                    before
                }
            }
            _ => {
                self.phone = Some((after, now));
                before
            }
        }
    }

    /// The context in effect.
    #[must_use]
    pub const fn current(&self) -> Context {
        self.current
    }

    /// Changes so far.
    #[must_use]
    pub const fn changes(&self) -> u32 {
        self.changes
    }

    /// Takes the context `wanted` at `now`, or nothing when the game could
    /// not be read; the context in effect when it changed.
    pub fn update(&mut self, wanted: Option<Context>, now: Micros) -> Option<Context> {
        let mut wanted = wanted?;
        if let (Stack::Base(_, before), Stack::Base(base, after)) =
            (self.current.stack, wanted.stack)
        {
            wanted.stack = Stack::Base(base, self.overlay(before, after, now));
        } else {
            self.phone = None;
        }
        let settled = match (self.current.stack, wanted.stack) {
            (Stack::Base(old, _), Stack::Base(new, overlay)) if old != new => match self.pending {
                Some((layer, since)) if layer == new && now.saturating_sub(since) >= SETTLE => {
                    self.pending = None;
                    Context {
                        stack: Stack::Base(new, overlay),
                        soft_menu: wanted.soft_menu,
                    }
                }
                Some((layer, _)) if layer == new => Context {
                    stack: Stack::Base(old, overlay),
                    soft_menu: wanted.soft_menu,
                },
                _ => {
                    self.pending = Some((new, now));
                    Context {
                        stack: Stack::Base(old, overlay),
                        soft_menu: wanted.soft_menu,
                    }
                }
            },
            _ => {
                self.pending = None;
                wanted
            }
        };
        if settled == self.current {
            return None;
        }
        self.current = settled;
        self.changes = self.changes.wrapping_add(1);
        Some(settled)
    }
}

/// The most times the phone's screen starting or stopping to show is told.
pub(crate) const PHONE_TOLD: u32 = 8;

/// The phone's screen as last read, for the log: the first few times it
/// starts or stops showing are told, with the situation the keys follow.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Phone {
    /// Whether it showed at the last read; none before the first.
    last: Option<bool>,
    /// The changes told so far.
    told: u32,
}

impl Phone {
    /// Whether to tell that the screen now `shows`: when it changed since
    /// the last read and fewer than [`PHONE_TOLD`] changes were told; the
    /// first read only notes it.
    pub(crate) fn change(&mut self, shows: bool) -> Option<bool> {
        let before = self.last.replace(shows);
        if before.is_none_or(|before| before == shows) || self.told >= PHONE_TOLD {
            return None;
        }
        self.told += 1;
        Some(shows)
    }

    /// The changes told so far.
    pub(crate) const fn told(self) -> u32 {
        self.told
    }
}

/// `stack` in words: its base, and the layer over it or the menu it is.
pub(crate) fn stack_words(stack: Stack) -> String {
    match stack {
        Stack::Base(base, Some(over)) => format!("{} with the {}", base.words(), over.words()),
        Stack::Base(base, None) | Stack::Exclusive(base) => base.words().to_owned(),
    }
}

/// The context in effect, packed: the stack's index, the soft-menu bit,
/// and the count of changes.
static WORD: AtomicU64 = AtomicU64::new(0);

/// Publishes `context`, the `changes`th, for every reader.
pub fn publish(context: Context, changes: u32) {
    let word = u64::try_from(context.stack.index()).unwrap_or(0)
        | (u64::from(context.soft_menu) << 8)
        | (u64::from(changes) << 32);
    WORD.store(word, Ordering::Release);
}

/// The index of the stack in effect, as published, among
/// [`Stack::all`]; read without allocating, for code on the game's
/// threads.
#[must_use]
pub fn stack_index() -> usize {
    usize::try_from(WORD.load(Ordering::Acquire) & 0xFF).unwrap_or(0)
}

/// The context in effect and the count of its changes, as published.
#[must_use]
pub fn current() -> (Context, u32) {
    let word = WORD.load(Ordering::Acquire);
    let index = usize::try_from(word & 0xFF).unwrap_or(0);
    let stack = Stack::all()
        .get(index)
        .copied()
        .unwrap_or(Stack::Base(Layer::OnFoot, None));
    let changes = u32::try_from(word >> 32).unwrap_or(0);
    (
        Context {
            stack,
            soft_menu: word & 0x100 != 0,
        },
        changes,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        Context, PHONE_TOLD, Phone, Seat, Signals, Tracker, Vehicle, aimed, current, derive,
        fighting, fought, parachuting, publish, stack_words,
    };
    use crate::layer::{Layer, Stack};

    /// Signals in game: a player, nothing shown.
    fn playing() -> Signals {
        Signals {
            player: true,
            ..Signals::default()
        }
    }

    /// The front end, no player, pauses, the pause menu and shops take
    /// every key; the map outranks the pause menu.
    #[test]
    fn menus_take_every_key() {
        let menu = Stack::Exclusive(Layer::Menu);
        assert_eq!(derive(&Signals::default(), false, false).stack, menu);
        let frontend = Signals {
            frontend: true,
            ..playing()
        };
        assert_eq!(derive(&frontend, false, false).stack, menu);
        for signals in [
            Signals {
                paused: true,
                ..playing()
            },
            Signals {
                pause_menu: true,
                ..playing()
            },
            Signals {
                shop_menu: true,
                ..playing()
            },
        ] {
            assert_eq!(derive(&signals, false, false).stack, menu);
        }
        let map = Signals {
            map: true,
            pause_menu: true,
            paused: true,
            ..playing()
        };
        assert_eq!(
            derive(&map, false, false).stack,
            Stack::Exclusive(Layer::Map)
        );
        assert_eq!(
            derive(&frontend, true, false).stack,
            Stack::Exclusive(Layer::TextEntry)
        );
        assert_eq!(
            derive(&frontend, true, true).stack,
            Stack::Exclusive(Layer::Overlay)
        );
    }

    /// A modal screen and a further pause free the mouse and put the
    /// dialog's keys over the base layer, the phone's screen puts the
    /// phone's keys there, and the home menu and the credits change nothing
    /// yet.
    #[test]
    fn dialogs_take_accept_and_back() {
        for signals in [
            Signals {
                modal: true,
                ..playing()
            },
            Signals {
                extra_pause: true,
                ..playing()
            },
        ] {
            let context = derive(&signals, false, false);
            assert_eq!(
                context.stack,
                Stack::Base(Layer::OnFoot, Some(Layer::Dialog))
            );
            assert!(context.soft_menu);
        }
        let phone = derive(
            &Signals {
                cellphone: true,
                ..playing()
            },
            false,
            false,
        );
        assert_eq!(phone.stack, Stack::Base(Layer::OnFoot, Some(Layer::Phone)));
        assert!(!phone.soft_menu);
        for signals in [
            Signals {
                home_menu: true,
                ..playing()
            },
            Signals {
                credits: true,
                ..playing()
            },
        ] {
            assert_eq!(derive(&signals, false, false), Context::default());
        }
    }

    /// The seat picks the base layer, and the wheel goes over it.
    #[test]
    fn seats_and_wheel() {
        let seated = |seat| derive(&Signals { seat, ..playing() }, false, false).stack;
        assert_eq!(
            seated(Seat::Driver(Vehicle::Road)),
            Stack::Base(Layer::Driving, None)
        );
        assert_eq!(
            seated(Seat::Driver(Vehicle::Aircraft)),
            Stack::Base(Layer::Aircraft, None)
        );
        assert_eq!(
            seated(Seat::Driver(Vehicle::Boat)),
            Stack::Base(Layer::Driving, None)
        );
        assert_eq!(
            seated(Seat::Driver(Vehicle::Bicycle)),
            Stack::Base(Layer::Bicycle, None)
        );
        assert_eq!(seated(Seat::Passenger), Stack::Base(Layer::Passenger, None));
        let wheel = Signals {
            quick_select: true,
            modal: true,
            ..playing()
        };
        let context = derive(&wheel, false, false);
        assert_eq!(
            context.stack,
            Stack::Base(Layer::OnFoot, Some(Layer::Wheel))
        );
        assert!(!context.soft_menu);
    }

    /// A new base layer takes effect after it held 50 ms; menus at once;
    /// an unreadable game keeps the last context.
    #[test]
    fn settles_base_layers() {
        let mut tracker = Tracker::new(Context::default());
        let driving = Context {
            stack: Stack::Base(Layer::Driving, None),
            soft_menu: false,
        };
        assert_eq!(tracker.update(Some(driving), 0), None);
        assert_eq!(tracker.update(Some(driving), 30_000), None);
        assert_eq!(tracker.update(Some(driving), 50_000), Some(driving));
        assert_eq!(tracker.update(None, 60_000), None);
        let menu = Context {
            stack: Stack::Exclusive(Layer::Menu),
            soft_menu: false,
        };
        assert_eq!(tracker.update(Some(menu), 61_000), Some(menu));
        assert_eq!(tracker.current(), menu);
        let on_foot = Context::default();
        assert_eq!(tracker.update(Some(on_foot), 70_000), Some(on_foot));
        assert_eq!(tracker.update(Some(driving), 80_000), None);
        assert_eq!(tracker.update(Some(on_foot), 90_000), None);
        assert_eq!(tracker.update(Some(driving), 100_000), None);
        assert_eq!(tracker.update(Some(driving), 149_000), None);
        assert_eq!(tracker.update(Some(driving), 150_000), Some(driving));
        assert_eq!(tracker.changes(), 4);
    }

    /// The phone's screen showing or going moves the keys only once it has
    /// held a moment, so a flicker of it leaves the keys as they were; the
    /// wheel opens over the phone at once.
    #[test]
    fn settles_the_phone() {
        let on_foot = Context::default();
        let with_phone = Context {
            stack: Stack::Base(Layer::OnFoot, Some(Layer::Phone)),
            soft_menu: false,
        };
        let wheel = Context {
            stack: Stack::Base(Layer::OnFoot, Some(Layer::Wheel)),
            soft_menu: false,
        };
        let mut tracker = Tracker::new(on_foot);
        assert_eq!(tracker.update(Some(with_phone), 0), None);
        assert_eq!(tracker.update(Some(on_foot), 4_000), None);
        assert_eq!(tracker.update(Some(with_phone), 10_000), None);
        assert_eq!(tracker.update(Some(with_phone), 59_000), None);
        assert_eq!(tracker.update(Some(with_phone), 60_000), Some(with_phone));
        assert_eq!(tracker.update(Some(on_foot), 70_000), None);
        assert_eq!(tracker.update(Some(with_phone), 80_000), None);
        assert_eq!(tracker.update(Some(on_foot), 90_000), None);
        assert_eq!(tracker.current(), with_phone);
        assert_eq!(tracker.update(Some(on_foot), 140_000), Some(on_foot));
        assert_eq!(tracker.update(Some(with_phone), 150_000), None);
        assert_eq!(tracker.update(Some(with_phone), 200_000), Some(with_phone));
        assert_eq!(tracker.update(Some(wheel), 210_000), Some(wheel));
        assert_eq!(tracker.changes(), 4);
    }

    /// The published word reads back.
    #[test]
    fn publishes_a_word() {
        let wheel = Context {
            stack: Stack::Base(Layer::Driving, Some(Layer::Wheel)),
            soft_menu: true,
        };
        publish(wheel, 7);
        assert_eq!(current(), (wheel, 7));
    }

    /// The phone's screen is told each time it starts or stops showing,
    /// not at the first read nor while it stays as it was, and only the
    /// first few times.
    #[test]
    fn phone_screen_told_a_few_times() {
        let mut phone = Phone::default();
        assert_eq!(phone.change(false), None);
        assert_eq!(phone.change(false), None);
        assert_eq!(phone.change(true), Some(true));
        assert_eq!(phone.change(true), None);
        assert_eq!(phone.change(false), Some(false));
        let mut told = 2;
        for shows in [true, false].into_iter().cycle().take(20) {
            told += u32::from(phone.change(shows).is_some());
        }
        assert_eq!(told, PHONE_TOLD);
        assert_eq!(phone.told(), PHONE_TOLD);
        let mut showing = Phone::default();
        assert_eq!(showing.change(true), None);
        assert_eq!(showing.change(false), Some(false));
    }

    /// A stack in words: its base, the layer over it, or the menu.
    #[test]
    fn stacks_in_words() {
        assert_eq!(stack_words(Stack::Base(Layer::Driving, None)), "driving");
        assert_eq!(
            stack_words(Stack::Base(Layer::OnFoot, Some(Layer::Wheel))),
            "on foot with the wheel"
        );
        assert_eq!(stack_words(Stack::Exclusive(Layer::Menu)), "menu");
    }

    /// A fight the game holds on foot takes the fist fight's layer, aiming
    /// or not, the wheel kept over it; no fight, or another seat or a menu,
    /// leaves the situation as it is.
    #[test]
    fn a_fight_takes_the_fist_fight_layer() {
        let at = |stack| Context {
            stack,
            soft_menu: false,
        };
        for base in [Layer::OnFoot, Layer::Aiming] {
            assert_eq!(
                fought(at(Stack::Base(base, None)), true).stack,
                Stack::Base(Layer::Melee, None)
            );
        }
        let wheel = at(Stack::Base(Layer::OnFoot, Some(Layer::Wheel)));
        assert_eq!(
            fought(wheel, true).stack,
            Stack::Base(Layer::Melee, Some(Layer::Wheel))
        );
        let on_foot = at(Stack::Base(Layer::OnFoot, None));
        assert_eq!(fought(on_foot, false), on_foot);
        for other in [
            at(Stack::Base(Layer::Driving, None)),
            at(Stack::Base(Layer::Passenger, None)),
            at(Stack::Exclusive(Layer::Menu)),
        ] {
            assert_eq!(fought(other, true), other);
        }
    }

    /// A fight needs both its melee attacks read without the attack and
    /// its own inputs read; the attack off alone, as where shooting is
    /// barred, is no fight.
    #[test]
    fn a_fight_needs_its_own_inputs() {
        assert!(fighting(true, true));
        assert!(!fighting(true, false), "the attack off alone");
        assert!(!fighting(false, true));
    }

    /// The parachute's controls read on foot take its layer, aiming or
    /// not; elsewhere, or with none read, the situation stays.
    #[test]
    fn the_parachute_takes_its_layer() {
        let at = |stack| Context {
            stack,
            soft_menu: false,
        };
        for base in [Layer::OnFoot, Layer::Aiming] {
            assert_eq!(
                parachuting(at(Stack::Base(base, None)), true).stack,
                Stack::Base(Layer::Parachute, None)
            );
        }
        let on_foot = at(Stack::Base(Layer::OnFoot, None));
        assert_eq!(parachuting(on_foot, false), on_foot);
        let driving = at(Stack::Base(Layer::Driving, None));
        assert_eq!(parachuting(driving, true), driving);
    }

    /// The game reading its dive on foot takes the swimming layer, aiming or
    /// not, the wheel kept over it; not reading it, or in a seat, the
    /// situation stays as it is.
    #[test]
    fn the_dive_read_takes_the_swimming_layer() {
        use super::swimming;
        let at = |stack| Context {
            stack,
            soft_menu: false,
        };
        for base in [Layer::OnFoot, Layer::Aiming] {
            assert_eq!(
                swimming(at(Stack::Base(base, Some(Layer::Wheel))), true).stack,
                Stack::Base(Layer::Swimming, Some(Layer::Wheel))
            );
        }
        let on_foot = at(Stack::Base(Layer::OnFoot, None));
        assert_eq!(swimming(on_foot, false), on_foot);
        let driving = at(Stack::Base(Layer::Driving, None));
        assert_eq!(swimming(driving, true), driving);
    }

    /// The keys on foot asked for in any seat take the on-foot layer, the
    /// wheel kept over it; not asked for, on foot or in a menu, the
    /// situation stays as it is.
    #[test]
    fn the_keys_on_foot_in_a_seat() {
        use super::afoot;
        let at = |stack| Context {
            stack,
            soft_menu: false,
        };
        for seat in [
            Layer::Driving,
            Layer::Bicycle,
            Layer::Aircraft,
            Layer::Passenger,
        ] {
            assert_eq!(
                afoot(at(Stack::Base(seat, Some(Layer::Wheel))), true).stack,
                Stack::Base(Layer::OnFoot, Some(Layer::Wheel))
            );
            let seated = at(Stack::Base(seat, None));
            assert_eq!(afoot(seated, false), seated);
        }
        let menu = at(Stack::Exclusive(Layer::Menu));
        assert_eq!(afoot(menu, true), menu);
    }

    /// Aiming on foot takes the aiming layer, the wheel kept over it; not
    /// aiming, in a seat or in a menu the situation stays as it is.
    #[test]
    fn aiming_on_foot_takes_the_aiming_layer() {
        let at = |stack| Context {
            stack,
            soft_menu: false,
        };
        let on_foot = at(Stack::Base(Layer::OnFoot, None));
        assert_eq!(aimed(on_foot, true).stack, Stack::Base(Layer::Aiming, None));
        assert_eq!(aimed(on_foot, false), on_foot);
        let wheel = at(Stack::Base(Layer::OnFoot, Some(Layer::Wheel)));
        assert_eq!(
            aimed(wheel, true).stack,
            Stack::Base(Layer::Aiming, Some(Layer::Wheel))
        );
        for other in [
            at(Stack::Base(Layer::Driving, None)),
            at(Stack::Base(Layer::Passenger, None)),
            at(Stack::Exclusive(Layer::Menu)),
        ] {
            assert_eq!(aimed(other, true), other);
        }
    }
}
