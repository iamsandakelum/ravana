//! Laid copies at a list's submission, in the order lists go to the queue.
//! A list's own work on a copy its barriers had not named yet took the
//! copy to be where the title's barriers recorded so far leave it, its
//! start; the list's lead-in moves the copy there where the lists before
//! left it elsewhere, back to where the title last stated any copy an
//! earlier list's own work left elsewhere, and to where the list's first
//! barrier naming a copy, one of the title's, states it where that is not
//! where the title last stated it, so no barrier of the list states a
//! layout its copy is not in. The list's barriers then take each copy in
//! order, the title's putting it where they state, Ravana's own leaving
//! where the title last stated it as it was; an entry whose layout before
//! is not the copy's is counted with the use that left the copy there, and
//! a barrier of the title's told where Ravana's work left the copy is
//! counted too, as the title's own where it stated a layout the title had
//! not left the copy in either.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use windows::core::Interface;

use super::here::How;
use super::own::{self, Fix, Own};
use super::{ACCESS_NO_ACCESS, Counted, SYNC_NONE, disagreed, led_to_stated, tally};
use crate::list::barrier::layouts::{self, UNDEFINED, WHOLE};
use crate::list::barrier::scopes::{self, TitleTexture};
use crate::list::host::Lay;
use crate::resource::copies::PcTexture;

/// A move of a laid copy's subresources a list's lead-in records.
#[derive(Debug, Clone)]
pub struct Move {
    /// The copy.
    pub copy: Arc<PcTexture>,
    /// The subresources, a barrier's range.
    pub range: [u32; 6],
    /// The layout they are in on the card and the one they are moved to.
    pub layout: [u32; 2],
    /// Why they are moved.
    pub why: Why,
}

/// Why a lead-in moves a laid copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// To the layout its list takes it in, as the list's own work chose it.
    Start(Own),
    /// Back to where the title last stated it, from where an earlier list's
    /// own work left it.
    Back(Option<Own>),
    /// To where the list's first barrier naming it, one of the title's,
    /// states it, from where the title last stated it.
    Stated,
}

/// The laid copies the lists submitted so far leave elsewhere than the
/// title last stated them.
static ASTRAY: Mutex<Vec<Weak<PcTexture>>> = Mutex::new(Vec::new());

/// Whether [`ASTRAY`] holds any.
static ANY_ASTRAY: AtomicBool = AtomicBool::new(false);

/// The moves the lead-in of a list whose barriers are `laid` records, the
/// list's own work having chosen where it takes some copy in when
/// `chose`: each copy left elsewhere than the title last stated it back
/// there, each subresource the list's own work took in a layout of its
/// choosing moved to it, and each the list's first barrier naming it, one
/// of the title's, states elsewhere than the title last stated it moved
/// there, where the lists submitted so far leave them elsewhere; none to
/// no layout, which any layout stands in for.
pub fn moves(laid: &[Lay], chose: bool) -> Vec<Move> {
    let mut copies: Vec<Arc<PcTexture>> = if ANY_ASTRAY.load(Ordering::Acquire) {
        ASTRAY
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    } else {
        Vec::new()
    };
    for lay in laid {
        let leads = match lay.how {
            How::Start(_) => chose,
            How::Title => lay.layout[0] != UNDEFINED,
            How::Told { .. } | How::Own(_) => false,
        };
        if leads && !copies.iter().any(|known| Arc::ptr_eq(known, &lay.copy)) {
            copies.push(Arc::clone(&lay.copy));
        }
    }
    copies
        .iter()
        .flat_map(|copy| moves_of(copy, laid))
        .collect()
}

/// The moves of the lead-in of a list whose barriers are `laid` for
/// `copy`, as [`moves`] has them, each subresource's by the list's first
/// entry naming it: the whole copy where every subresource moves alike,
/// else each by its index.
fn moves_of(copy: &Arc<PcTexture>, laid: &[Lay]) -> Vec<Move> {
    let Some(kept) = copy.laid() else {
        return Vec::new();
    };
    let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    let shape = kept.shape();
    let count = layouts::count(shape).max(1);
    let back = Why::Back(kept.left_by());
    let mut targets: Vec<Option<(u32, Why)>> = (0..count)
        .map(|index| kept.back(index).map(|layout| (layout, back)))
        .collect();
    let mut named_yet = vec![false; targets.len()];
    for lay in laid.iter().filter(|lay| Arc::ptr_eq(&lay.copy, copy)) {
        let before = lay.layout[0];
        let named = layouts::named(shape, lay.range).unwrap_or_else(|| (0..count).collect());
        for index in named {
            let Some(at) = usize::try_from(index).ok() else {
                continue;
            };
            let (Some(seen), Some(place)) = (named_yet.get_mut(at), targets.get_mut(at)) else {
                continue;
            };
            if std::mem::replace(seen, true) {
                continue;
            }
            match lay.how {
                How::Start(own) => {
                    *place = (before != UNDEFINED).then_some((before, Why::Start(own)));
                }
                How::Title if before != UNDEFINED && before != kept.title_at(index) => {
                    *place = Some((before, Why::Stated));
                }
                How::Title | How::Told { .. } | How::Own(_) => {}
            }
        }
    }
    let moving: Vec<(u32, u32, u32, Why)> = (0..count)
        .zip(targets)
        .filter_map(|(index, target)| {
            let (to, why) = target?;
            let from = kept.at(index);
            (from != to).then_some((index, from, to, why))
        })
        .collect();
    let alike = moving.first().is_some_and(|&(_, from, to, why)| {
        usize::try_from(count).is_ok_and(|count| moving.len() == count)
            && moving
                .iter()
                .all(|&(_, other, onto, reason)| (other, onto, reason) == (from, to, why))
    });
    if alike && let Some(&(_, from, to, why)) = moving.first() {
        return vec![Move {
            copy: Arc::clone(copy),
            range: WHOLE,
            layout: [from, to],
            why,
        }];
    }
    moving
        .into_iter()
        .map(|(index, from, to, why)| Move {
            copy: Arc::clone(copy),
            range: [index, 0, 0, 0, 0, 0],
            layout: [from, to],
            why,
        })
        .collect()
}

/// The texture barriers that record `moves`, each from all work before,
/// or from no work where its subresources are in no layout, to all work
/// after.
pub fn barriers(moves: &[Move]) -> Vec<TitleTexture> {
    moves
        .iter()
        .map(|moved| {
            let (sync, access) = if moved.layout[0] == UNDEFINED {
                (SYNC_NONE, ACCESS_NO_ACCESS)
            } else {
                (scopes::SYNC_ALL, scopes::ACCESS_COMMON)
            };
            TitleTexture {
                sync: [sync, scopes::SYNC_ALL],
                access: [access, scopes::ACCESS_COMMON],
                layout: moved.layout,
                resource: moved.copy.texture().as_raw().addr(),
                range: moved.range,
                flags: 0,
                pad: 0,
            }
        })
        .collect()
}

/// A list whose barriers are `laid` goes to the queue behind the lead-in
/// that recorded `moves`: the moves first, counted by why, then each
/// barrier in order, an entry whose layout before is not its copy's
/// counted with the use that left the copy there, a barrier of the
/// title's told where Ravana's work left its copy counted too, as the
/// title's own disagreement where it stated a layout the title had not
/// left the copy in either; the title's barriers put their copies where
/// they state, Ravana's own leave where the title last stated them as it
/// was. Each copy left elsewhere than stated is kept for the next lead-in
/// to take back.
pub fn submitted(laid: &[Lay], moves: &[Move]) {
    let mut named: Vec<(&Arc<PcTexture>, bool)> = Vec::new();
    let any_astray = ANY_ASTRAY.load(Ordering::Acquire);
    for moved in moves {
        let Some(kept) = moved.copy.laid() else {
            continue;
        };
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        match moved.why {
            Why::Start(by) => {
                kept.moved(moved.range, moved.layout[1], by);
                own::count(Some(by), Fix::LedIn, 1);
                tally(Counted::LedIn, 1);
            }
            Why::Back(by) => {
                kept.returned(moved.range, moved.layout[1]);
                own::count(by, Fix::Returned, 1);
                tally(Counted::Returned, 1);
            }
            Why::Stated => {
                led_to_stated(&moved.copy, moved.range, moved.layout, kept.left_by());
                kept.returned(moved.range, moved.layout[1]);
            }
        }
        name(&mut named, any_astray, &moved.copy, kept.astray());
    }
    for lay in laid {
        let Some(kept) = lay.copy.laid() else {
            continue;
        };
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        let before = lay.layout[0];
        if before != UNDEFINED
            && let Some(was) = kept.layout_of(lay.range)
            && was != before
        {
            disagreed(&lay.copy, lay.range, [before, was], kept.left_by());
            if lay.copy.shared() && was == UNDEFINED {
                crate::resource::shared::touched_given_up();
            }
        }
        match lay.how {
            How::Title => kept.stated(lay.range, lay.layout[1]),
            How::Told { stated, by } => {
                match kept.title_of(lay.range) {
                    Some(title) if title != stated => {
                        disagreed(&lay.copy, lay.range, [stated, title], None);
                    }
                    _ => {
                        own::count(Some(by), Fix::Told, 1);
                        tally(Counted::Told, 1);
                    }
                }
                kept.stated(lay.range, lay.layout[1]);
            }
            How::Own(by) => kept.moved(lay.range, lay.layout[1], by),
            How::Start(_) => {}
        }
        name(&mut named, any_astray, &lay.copy, kept.astray());
    }
    for (copy, astray) in named {
        keep_astray(copy, astray);
    }
}

/// Notes in `named` whether `copy` is `astray`, where it is now, in place
/// of what was noted of it before; nothing while no copy is astray or was
/// before the list, `any_astray`, as there is nothing to keep or let go.
fn name<'a>(
    named: &mut Vec<(&'a Arc<PcTexture>, bool)>,
    any_astray: bool,
    copy: &'a Arc<PcTexture>,
    astray: bool,
) {
    if !astray && !any_astray && named.is_empty() {
        return;
    }
    match named.iter_mut().find(|(known, _)| Arc::ptr_eq(known, copy)) {
        Some((_, noted)) => *noted = astray,
        None => named.push((copy, astray)),
    }
}

/// Keeps `copy` among those left elsewhere than the title last stated
/// them while `astray`, else lets it go, with copies gone let go too.
fn keep_astray(copy: &Arc<PcTexture>, astray: bool) {
    if !astray && !ANY_ASTRAY.load(Ordering::Acquire) {
        return;
    }
    let mut held = ASTRAY.lock().unwrap_or_else(PoisonError::into_inner);
    held.retain(|known| known.strong_count() > 0);
    let at = held
        .iter()
        .position(|known| std::ptr::eq(known.as_ptr(), Arc::as_ptr(copy)));
    match (astray, at) {
        (true, None) => held.push(Arc::downgrade(copy)),
        (false, Some(at)) => {
            held.swap_remove(at);
        }
        _ => {}
    }
    ANY_ASTRAY.store(!held.is_empty(), Ordering::Release);
}
