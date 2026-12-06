//! Where the panels go and how large, so that each shows whole: the
//! counter in the top left corner, the full panel under it, the extended
//! figures beside the full panel or under the counter without it, and the
//! settings menu at the top in the middle, or beside the others where the
//! middle would meet them; every one inside the output and none over
//! another. When they do not fit at their letters the overlay's thread
//! makes the letters smaller; at the least readable and below, the panels
//! are made as narrow as their lines, the menu as narrow as the room beside
//! them allows down to [`MENU_LEAST`] letters, a panel too tall is folded
//! into two columns where the width allows, and the panels' least useful
//! groups of lines go, a rank at a time, until all fit.

use super::paint::Look;
use super::panel::Panel;

/// A width and height, or a place's left and top, in pixels.
pub(super) type Pair = (u32, u32);

/// The fewest letters across the menu is made to fit beside the panels.
pub(super) const MENU_LEAST: usize = 50;

/// The sizes of what is placed, any absent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Sizes {
    /// The counter's pill.
    pub counter: Option<Pair>,
    /// The full panel.
    pub full: Option<Pair>,
    /// The extended figures.
    pub more: Option<Pair>,
    /// The menu.
    pub menu: Option<Pair>,
}

/// Where the counter, the full panel, the extended figures and the menu
/// go, any absent.
pub(super) type Corners = [Option<Pair>; 4];

/// The right edge of what goes at the left of an output, `at` from its
/// edges and from each other: the counter, the full panel under it and the
/// extended figures beside that; 0 for none.
fn right_edge(at: u32, sizes: &Sizes) -> u32 {
    let full = sizes.full.map_or(0, |(wide, _)| at + wide);
    let more = sizes.more.map_or(0, |(wide, _)| {
        sizes.full.map_or(at, |(full, _)| at + full + at) + wide
    });
    let counter = sizes.counter.map_or(0, |(wide, _)| at + wide);
    full.max(more).max(counter)
}

/// The left of the menu `wide` pixels across in an output `across` pixels
/// wide, `at` from what ends at `right` at its left: in the middle, or
/// beside that where the middle would meet it.
pub(super) fn menu_left(across: u32, at: u32, right: u32, wide: u32) -> u32 {
    let middle = across.saturating_sub(wide) / 2;
    let beside = if right == 0 { at } else { right + at };
    middle.max(beside)
}

/// Where `sizes` go in an output of `room` pixels, `at` from its edges and
/// from each other, whether they fit it or not.
pub(super) fn arrange(room: Pair, at: u32, sizes: &Sizes) -> Corners {
    let below = sizes.counter.map_or(at, |(_, tall)| at + tall + at);
    let counter = sizes.counter.map(|_| (at, at));
    let full = sizes.full.map(|_| (at, below));
    let more = sizes.more.map(|_| {
        let left = sizes.full.map_or(at, |(wide, _)| at + wide + at);
        (left, below)
    });
    let right = right_edge(at, sizes);
    let menu = sizes
        .menu
        .map(|(wide, _)| (menu_left(room.0, at, right, wide), at));
    [counter, full, more, menu]
}

/// Whether what is at `corners` of `sizes` lies inside an output of
/// `room` pixels, `at` from its edges.
pub(super) fn inside(room: Pair, at: u32, sizes: &Sizes, corners: &Corners) -> bool {
    let each = [sizes.counter, sizes.full, sizes.more, sizes.menu];
    corners
        .iter()
        .zip(each)
        .all(|(corner, size)| match (corner, size) {
            (Some((left, top)), Some((wide, tall))) => {
                left + wide + at <= room.0 && top + tall + at <= room.1
            }
            _ => true,
        })
}

/// What a plan is made for: the counter's size, the full panel and the
/// extended figures as built, and the letters across the menu would take
/// with all the room it wants, any absent.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Wanted<'a> {
    /// The counter's pill.
    pub counter: Option<Pair>,
    /// The full panel.
    pub full: Option<&'a Panel>,
    /// The extended figures.
    pub more: Option<&'a Panel>,
    /// The menu's letters across.
    pub menu: Option<usize>,
}

/// The panels as they are drawn and where everything goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Plan {
    /// The full panel.
    pub full: Option<Panel>,
    /// The extended figures.
    pub more: Option<Panel>,
    /// The most letters across the menu is given.
    pub menu: Option<usize>,
    /// Where the counter, the full panel, the extended figures and the menu
    /// go.
    pub corners: Corners,
    /// The right edge of what goes at the left of the output.
    pub right: u32,
    /// Whether all fit inside the output, none over another; when not, the
    /// plan is the nearest found.
    pub fits: bool,
}

/// The planning of one size of letters.
struct Planner<'a> {
    /// The output's width and height.
    room: Pair,
    /// The distance from the output's edges and between panels.
    at: u32,
    /// The letters' spacing.
    look: &'a Look,
    /// The counter's pill.
    counter: Option<Pair>,
}

impl Planner<'_> {
    /// The menu's size `columns` letters across: as tall as the room it
    /// may take.
    fn menu_size(&self, columns: usize) -> Pair {
        let across = u32::try_from(columns)
            .unwrap_or(u32::MAX)
            .saturating_mul(self.look.advance());
        (
            across.saturating_add(2 * self.look.margin()),
            self.room.1.saturating_sub(2 * self.at),
        )
    }

    /// The sizes of `full`, `more` and the menu `menu` letters across.
    fn sizes(&self, full: Option<&Panel>, more: Option<&Panel>, menu: Option<usize>) -> Sizes {
        Sizes {
            counter: self.counter,
            full: full.map(|panel| self.look.size(panel)),
            more: more.map(|panel| self.look.size(panel)),
            menu: menu.map(|columns| self.menu_size(columns)),
        }
    }

    /// The plan of `full`, `more` and the menu, fitting or not.
    fn plan(&self, full: Option<Panel>, more: Option<Panel>, menu: Option<usize>) -> Plan {
        let sizes = self.sizes(full.as_ref(), more.as_ref(), menu);
        let corners = arrange(self.room, self.at, &sizes);
        Plan {
            fits: inside(self.room, self.at, &sizes, &corners),
            right: right_edge(self.at, &sizes),
            full,
            more,
            menu,
            corners,
        }
    }

    /// The letters across the menu may take beside `full` and `more`, at
    /// most `want` and at least [`MENU_LEAST`].
    fn menu_room(&self, full: Option<&Panel>, more: Option<&Panel>, want: usize) -> usize {
        let right = right_edge(self.at, &self.sizes(full, more, None));
        let beside = if right == 0 { self.at } else { right + self.at };
        let across = self
            .room
            .0
            .saturating_sub(beside + self.at + 2 * self.look.margin());
        let letters = usize::try_from(across / self.look.advance().max(1)).unwrap_or(0);
        want.min(letters.max(MENU_LEAST))
    }

    /// Whether `panel` is too tall for the room under the counter.
    fn too_tall(&self, panel: &Panel) -> bool {
        let below = self
            .counter
            .map_or(self.at, |(_, tall)| self.at + tall + self.at);
        below + self.look.size(panel).1 + self.at > self.room.1
    }

    /// The plan of `full` and `more` with the menu as narrow as the room
    /// beside them allows, at most `want` letters.
    fn beside(&self, full: Option<Panel>, more: Option<Panel>, want: Option<usize>) -> Plan {
        let menu = want.map(|want| self.menu_room(full.as_ref(), more.as_ref(), want));
        self.plan(full, more, menu)
    }

    /// `full` and `more` folded where too tall, in that order, each fold
    /// kept only while all still fit across.
    fn folded(
        &self,
        mut full: Option<Panel>,
        mut more: Option<Panel>,
        want: Option<usize>,
    ) -> Plan {
        for which in [0, 1] {
            let slot = if which == 0 { &full } else { &more };
            let Some(panel) = slot.as_ref().filter(|panel| self.too_tall(panel)) else {
                continue;
            };
            let folded = self.look.folded(panel);
            let (tried_full, tried_more) = if which == 0 {
                (Some(folded.clone()), more.clone())
            } else {
                (full.clone(), Some(folded.clone()))
            };
            let plan = self.beside(tried_full, tried_more, want);
            let across =
                plan.corners
                    .iter()
                    .zip(self.sizes_of(&plan))
                    .all(|(corner, size)| match (corner, size) {
                        (Some((left, _)), Some((wide, _))) => left + wide + self.at <= self.room.0,
                        _ => true,
                    });
            if across {
                if which == 0 {
                    full = Some(folded);
                } else {
                    more = Some(folded);
                }
            }
        }
        self.beside(full, more, want)
    }

    /// The sizes `plan` places, in the order of its corners.
    fn sizes_of(&self, plan: &Plan) -> [Option<Pair>; 4] {
        let sizes = self.sizes(plan.full.as_ref(), plan.more.as_ref(), plan.menu);
        [sizes.counter, sizes.full, sizes.more, sizes.menu]
    }
}

/// The plan for `wanted` in an output of `room` pixels with letters spaced
/// as `look`, `at` from its edges and from each other: everything as it is
/// when it fits; else, when `squeeze`, the panels narrowed to their lines
/// and the menu to the room beside them, then the panels too tall folded
/// where the width allows, then their least useful groups dropped a rank
/// at a time from the taller first, until all fit or nothing more can go.
pub(super) fn plan(room: Pair, at: u32, look: &Look, wanted: &Wanted<'_>, squeeze: bool) -> Plan {
    let planner = Planner {
        room,
        at,
        look,
        counter: wanted.counter,
    };
    let full = wanted.full.cloned();
    let more = wanted.more.cloned();
    let first = planner.plan(full, more, wanted.menu);
    if first.fits || !squeeze {
        return first;
    }
    let (mut full, mut more) = (first.full, first.more);
    for panel in full.iter_mut().chain(more.iter_mut()) {
        panel.columns = 0;
    }
    let narrowed = planner.beside(full.clone(), more.clone(), wanted.menu);
    if narrowed.fits {
        return narrowed;
    }
    let folded = planner.folded(full.clone(), more.clone(), wanted.menu);
    if folded.fits {
        return folded;
    }
    loop {
        let tallest = [&full, &more]
            .into_iter()
            .enumerate()
            .filter_map(|(at_index, panel)| {
                let panel = panel.as_ref()?;
                (planner.too_tall(panel) && panel.least_useful() > 0)
                    .then(|| (at_index, look.size(panel).1))
            })
            .max_by_key(|&(_, tall)| tall)
            .map(|(at_index, _)| at_index);
        let Some(which) = tallest else {
            break;
        };
        let slot = if which == 0 { &mut full } else { &mut more };
        if let Some(panel) = slot.as_mut() {
            *panel = panel.without(panel.least_useful());
        }
        let shorter = planner.folded(full.clone(), more.clone(), wanted.menu);
        if shorter.fits {
            return shorter;
        }
    }
    planner.folded(full, more, wanted.menu)
}

#[cfg(test)]
mod tests {
    use super::{MENU_LEAST, Sizes, Wanted, arrange, inside, menu_left, plan};
    use crate::output::overlay::paint::Look;
    use crate::output::overlay::panel::{LABEL, Panel};

    /// Letters of a `cell` whose every character is a solid block.
    fn blocks(cell: (u32, u32)) -> ravana_sys::font::Letters {
        ravana_sys::font::Letters {
            face: String::from("blocks"),
            cell,
            baseline: cell.1 * 3 / 4,
            coverage: vec![
                255;
                ravana_sys::font::COUNT * usize::try_from(cell.0 * cell.1).unwrap()
            ],
        }
    }

    /// A panel of `lines` notes of eight letters, the second half of rank
    /// 1, `columns` letters wide at the least.
    fn tall(lines: usize, columns: u16) -> Panel {
        let mut panel = Panel::new(columns);
        for at in 0..lines {
            if at == lines / 2 {
                panel.rank(1);
            }
            panel.note("ABCDEFGH", LABEL);
        }
        panel
    }

    /// The counter goes in the corner, the full panel under it, the
    /// extended figures beside that and the menu in the middle, or beside
    /// them where the middle would meet them; what leaves the output does
    /// not fit.
    #[test]
    fn places_the_panels() {
        let sizes = Sizes {
            counter: Some((100, 30)),
            full: Some((300, 600)),
            more: Some((280, 500)),
            menu: Some((400, 700)),
        };
        let corners = arrange((2_000, 1_000), 10, &sizes);
        assert_eq!(
            corners,
            [
                Some((10, 10)),
                Some((10, 50)),
                Some((320, 50)),
                Some((800, 10))
            ]
        );
        assert!(inside((2_000, 1_000), 10, &sizes, &corners));
        let narrow = arrange((1_000, 1_000), 10, &sizes);
        assert_eq!(narrow[3], Some((610, 10)), "beside the others");
        assert!(!inside((1_000, 1_000), 10, &sizes, &narrow));
        let alone = Sizes {
            counter: Some((100, 30)),
            more: Some((280, 500)),
            ..Sizes::default()
        };
        assert_eq!(arrange((2_000, 1_000), 10, &alone)[2], Some((10, 50)));
        assert_eq!(menu_left(2_000, 10, 0, 400), 800);
        assert_eq!(menu_left(1_000, 10, 590, 400), 600);
    }

    /// What fits stays as it is; what does not is narrowed, folded where
    /// the width allows, and shortened by its least useful groups, until it
    /// fits; without leave to squeeze, nothing changes.
    #[test]
    fn squeezes_to_fit() {
        let letters = blocks((10, 20));
        let look = Look::of(&letters);
        let panel = tall(30, 20);
        let wanted = Wanted {
            full: Some(&panel),
            ..Wanted::default()
        };
        let roomy = plan((2_000, 1_000), 10, &look, &wanted, true);
        assert!(roomy.fits);
        assert_eq!(roomy.full.as_ref().unwrap(), &panel);
        let short = plan((2_000, 500), 10, &look, &wanted, false);
        assert!(!short.fits);
        let folded = plan((2_000, 500), 10, &look, &wanted, true);
        assert!(folded.fits);
        let full = folded.full.unwrap();
        assert_ne!(full.fold, 0, "folded");
        assert_eq!(full.lines.len(), 30, "nothing dropped");
        assert_eq!(full.columns, 0, "narrowed");
        let narrow = plan((200, 500), 10, &look, &wanted, true);
        assert!(narrow.fits);
        let full = narrow.full.unwrap();
        assert_eq!((full.fold, full.lines.len()), (0, 15), "shortened");
        let menu = Wanted {
            menu: Some(72),
            ..wanted
        };
        let beside = plan((850, 1_000), 10, &look, &menu, true);
        assert!(beside.fits);
        assert!(beside.menu.unwrap() >= MENU_LEAST && beside.menu.unwrap() < 72);
    }
}
