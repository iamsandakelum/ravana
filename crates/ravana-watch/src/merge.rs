//! Landing what the card wrote: one piece of a copy (within one 64 KiB
//! block) goes into the game's memory where the card's bytes differ from
//! the bytes the copy held before the card ran, only there, as whole
//! dwords, so the game's own writes beside them survive. Through Ravana's
//! own view of the page where the view book names one (no guard opened, no
//! fault), else at the game's address with the guards opened first. A
//! job's writes through own views are noted in the log together when the
//! job ends.

use std::sync::atomic::{AtomicU64, Ordering};

use ravana_sys::safe::{self, Merged};

use crate::{guards, mapping, settings, views};

/// Bytes of a part of a page.
const PART: usize = 0x1000;

/// Pieces landed through own views.
static OWN_VIEW: AtomicU64 = AtomicU64::new(0);

/// Pieces landed at the game's address.
static DIRECT: AtomicU64 = AtomicU64::new(0);

/// What one landing job wrote through own views, noted in the log when it
/// ends.
#[derive(Debug, Default)]
pub struct Landings {
    /// 4 KiB pages written, by address over 4 KiB, a page not repeated
    /// right after itself.
    pages: Vec<u64>,
    /// Each piece's block, and the copy that landed there when every part
    /// of it was reached.
    blocks: Vec<(u64, Option<u64>)>,
}

/// What landing one piece did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Landed {
    /// Bytes stored into the game's memory.
    pub bytes: usize,
    /// Whether it went through Ravana's own view.
    pub own_view: bool,
    /// 4 KiB pages looked at.
    pub pages: usize,
    /// Of those, pages with new bytes.
    pub new_pages: usize,
    /// 32-byte blocks with new bytes.
    pub new_blocks: u64,
    /// Pages whose memory could not be reached.
    pub missing: usize,
}

/// What a job's writes through own views came to once noted.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Noted {
    /// The stamp they were noted under.
    pub stamp: u64,
    /// Per block: its stamp before, and the one copy that alone landed
    /// there, if it did.
    pub blocks: Vec<(u64, u64, Option<u64>)>,
}

/// Lands one piece starting at the game's address `title`: `now` is what
/// the card holds, `held` what the copy held before the card ran (taking
/// the card's bytes as they land), `parts` the offset ranges of the piece
/// to consider, in order. With `take`, `held` takes the card's bytes even
/// where the game's memory cannot be reached (own-view path only). `copy`
/// names the copy for the job's notes, `frame` is the frame landed in.
#[expect(clippy::too_many_arguments, reason = "one piece's every input")]
pub fn land(
    title: usize,
    now: &[u8],
    held: &mut [u8],
    parts: &[(usize, usize)],
    take: bool,
    copy: u64,
    frame: u64,
    landings: &mut Landings,
) -> Landed {
    let mut landed = Landed::default();
    let Some(end) = parts
        .last()
        .map(|&(_, end)| end.min(now.len()).min(held.len()))
    else {
        return landed;
    };
    let settings = settings::get();
    let reading = if settings.land_beside.load(Ordering::Relaxed) {
        mapping::try_read_in_place()
    } else {
        None
    };
    let own = if settings.land_beside.load(Ordering::Relaxed)
        && (reading.is_some() || settings.land_anytime.load(Ordering::Relaxed))
    {
        views::own_address(title, end)
    } else {
        None
    };
    landed.own_view = own.is_some();
    let counter = if landed.own_view { &OWN_VIEW } else { &DIRECT };
    counter.fetch_add(1, Ordering::Relaxed);
    let subparts = cut(parts, title, end);
    let mut marked = vec![true; subparts.len()];
    if own.is_none() {
        drop(reading);
        for (index, &(from, to)) in subparts.iter().enumerate() {
            marked[index] = safe::differ(&now[from..to], &held[from..to]);
        }
        let first = marked.iter().position(|&mark| mark);
        let last = marked.iter().rposition(|&mark| mark);
        let (Some(first), Some(last)) = (first, last) else {
            landed.pages = subparts.len();
            return landed;
        };
        let from = page_start(title, subparts[first].0);
        let to = page_end(title, subparts[last].1, end);
        guards::landing(title + from, to - from, frame);
    }
    let since = mapping::changes();
    let mut span: Option<(usize, usize)> = None;
    let mut dwords = 0;
    for (index, &(from, to)) in subparts.iter().enumerate() {
        landed.pages += 1;
        if !marked[index] {
            continue;
        }
        let target = own.unwrap_or(title) + from;
        let card = &now[from..to];
        let kept = &mut held[from..to];
        let mut merged = safe::merge(target, card, kept, take && own.is_some());
        if own.is_none() && !merged.reached {
            let mut again = Merged::default();
            let reached = mapping::retry_after_change(since, || {
                again = safe::merge(target, card, kept, false);
                again.reached
            });
            merged.stored += again.stored;
            merged.new_units += again.new_units;
            merged.reached = reached;
            if !reached && take {
                let last = safe::merge(target, card, kept, true);
                merged.stored += last.stored;
            }
        }
        dwords += merged.stored;
        landed.new_blocks += merged.new_units;
        if !merged.reached {
            landed.missing += 1;
        }
        if merged.new_units > 0 {
            landed.new_pages += 1;
            if own.is_some() {
                let page = ((title + from) / PART) as u64;
                if landings.pages.last() != Some(&page) {
                    landings.pages.push(page);
                }
                span = Some(span.map_or((from, to), |(start, _)| (start, to)));
            }
        }
    }
    if span.is_some() {
        let block = crate::quiet::block_of(title);
        landings
            .blocks
            .push((block, (landed.missing == 0).then_some(copy)));
    }
    landed.bytes = usize::try_from(dwords * 4).unwrap_or(usize::MAX);
    landed
}

/// The parts cut at the game's 4 KiB page boundaries, within `end`.
fn cut(parts: &[(usize, usize)], title: usize, end: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for &(from, to) in parts {
        let to = to.min(end);
        let mut at = from;
        while at < to {
            let boundary = ((title + at) / PART + 1) * PART - title;
            let stop = boundary.min(to);
            out.push((at, stop));
            at = stop;
        }
    }
    out
}

/// The start of the game's 4 KiB page holding offset `at`, not before the
/// piece.
fn page_start(title: usize, at: usize) -> usize {
    ((title + at) / PART * PART).saturating_sub(title)
}

/// The end of the game's 4 KiB page holding the byte before offset `at`,
/// not past `end`.
fn page_end(title: usize, at: usize, end: usize) -> usize {
    ((title + at).div_ceil(PART) * PART - title).min(end)
}

impl Landings {
    /// Notes the job's writes through own views in the log, under one new
    /// stamp, after the bytes are in; per block, its stamp before and the
    /// copy that alone landed there, so the caller can tell that copy it
    /// still holds the block. Empties the log.
    pub fn flush(&mut self, frame: u64) -> Noted {
        if self.pages.is_empty() {
            self.blocks.clear();
            return Noted::default();
        }
        let (stamp, before) = guards::landed_pages(&self.pages, frame);
        let blocks = before
            .into_iter()
            .map(|(block, previous)| {
                let mut copies = self
                    .blocks
                    .iter()
                    .filter(|&&(landed, _)| landed == block)
                    .map(|&(_, copy)| copy);
                let first = copies.next().flatten();
                let alone = first.filter(|&one| copies.all(|other| other == Some(one)));
                (block, previous, alone)
            })
            .collect();
        self.pages.clear();
        self.blocks.clear();
        Noted { stamp, blocks }
    }
}

/// Pieces landed through own views, and at the game's address.
pub fn counts() -> (u64, u64) {
    (
        OWN_VIEW.load(Ordering::Relaxed),
        DIRECT.load(Ordering::Relaxed),
    )
}

#[cfg(test)]
mod tests;
