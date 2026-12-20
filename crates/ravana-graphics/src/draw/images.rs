//! Textures read through their records, the draws' side of
//! `RAVANA_IMAGE_RECORDS`. At `1`, with the slots' shader words, the view
//! heaps' images, the fed graphics heap and the address map on and a
//! region of handles kept (`ravana_programs::emit::switches::images_need`),
//! the whole side turns on together: programs are translated to read
//! textures through their records, the slots holding textures' views name
//! image handles (`crate::descriptor::image_handles`), and the draws bind
//! the image of the view heap those programs read
//! (`super::records::Image`), through the table of Ravana's own views a
//! pipeline reading records takes, which holds the address map's views
//! too (`super::records::own_table`).
//!
//! A list whose programs read textures through records is live in the
//! handles' registry from its first such bind until the card has run it or
//! it is reset (`crate::descriptor::handles::Reading`), so a handle let go
//! meanwhile, or the view a handle showed before it was made again, waits
//! for it.
//!
//! A program translated so reads an entry's texture through its slot in the
//! image. Where the slot's kind word names an image handle the region
//! holds, it reads the handle's view and no list word, and nothing need be
//! readied for it once the game's barriers are passed with their layouts
//! (`RAVANA_TITLE_BARRIERS=2` on a card that takes them, [`unreadied`]):
//! a copy only filled stays in the layout every read takes, one the card
//! writes follows the game's own barriers, and the handles' textures are
//! kept by their own events (`crate::descriptor::image_handles`). Then a
//! bind gives such an entry the null slot in its table's list, makes no
//! view of it and readies nothing for it, its record left out of the
//! list's key (`super::records::Given`), and its slot is not noted as read
//! by the table: it stays with the texture pass, as a slot programs pick by
//! index does. Any other record, and every record where the barriers'
//! layouts are not in use, takes its word and readying as before; the list
//! is made either way, as a program reads its word at its start.
//!
//! A word decided at a bind may be stale by the time the card reads the
//! record, as the image goes up with the submission: a slot rewritten in
//! between with a view the region refuses reads the null slot given for the
//! handle it named. A list's words are all decided at the bind, so this is
//! the staleness every table read through a list has.
//!
//! A line a second counts, a frame, the stages bound reading textures
//! through their records, the entries given no word, as their records name
//! handles, and those read through their words.

use std::sync::Once;
#[cfg(not(test))]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(not(test))]
use ravana_core::switches::{Flag, Rule};

use ravana_programs::emit::binding::IMAGE_KIND;

use crate::host::Host;
use crate::list::host::HostList;
use crate::output::tally;

/// Whether programs read textures through their records:
/// `RAVANA_IMAGE_RECORDS`, only at 1.
#[cfg(not(test))]
static IMAGE_RECORDS: Flag = Flag::new("RAVANA_IMAGE_RECORDS", Rule::OnlyIfOne);

/// Whether the side is on and whether nothing is readied for what it
/// reads, once the host was made.
#[cfg(not(test))]
static ON: OnceLock<(bool, bool)> = OnceLock::new();

/// What the tests of this process take the side to be: on, and with
/// nothing readied, each off unless one turns it on.
#[cfg(test)]
pub(crate) static TESTED: [std::sync::atomic::AtomicBool; 2] =
    [const { std::sync::atomic::AtomicBool::new(false) }; 2];

/// Whether the side is on and whether nothing is readied, read once of
/// `host`, or the host made where none is given: `RAVANA_IMAGE_RECORDS` at
/// `1` with what it stands on and a region laid out in the host's view
/// heaps; and with that, the game's barriers passed with their layouts on
/// its card. Both off before there is a host.
#[cfg(not(test))]
fn read_once(host: Option<&Host>) -> (bool, bool) {
    if let Some(&read) = ON.get() {
        return read;
    }
    let host = match (host, crate::host::made()) {
        (Some(host), _) => host,
        (None, Some(made)) => made,
        (None, None) => return (false, false),
    };
    *ON.get_or_init(|| {
        let (standing, _) =
            ravana_programs::emit::switches::images_need(|name| std::env::var(name).ok());
        let region = crate::descriptor::handles::layout_for(host.views());
        let on = IMAGE_RECORDS.on() && standing && region.is_some();
        let laid = on && crate::list::barrier::with_layouts();
        if on {
            tracing::info!(target: "d3d12", unreadied = laid, "textures are read through their records (RAVANA_IMAGE_RECORDS); unreadied, with the game's barriers passed with their layouts, nothing is readied for them");
        }
        (on, laid)
    })
}

/// Whether programs read textures through their records and draws bind what
/// they read: `RAVANA_IMAGE_RECORDS` at `1` with what it stands on and a
/// region of handles in the host's view heaps; off before the host is
/// made; in tests as a test of the process says.
pub fn on() -> bool {
    #[cfg(test)]
    {
        TESTED[0].load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        read_once(None).0
    }
}

/// Whether, with the side on, nothing is readied for an entry whose record
/// names a handle, the game's barriers passed with their layouts on the
/// host's card; in tests as a test of the process says.
pub fn unreadied() -> bool {
    #[cfg(test)]
    {
        on() && TESTED[1].load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        read_once(None).1
    }
}

/// What the translator is told of the side on `host`
/// (`ravana_programs::lower::options::HostFacts`): whether programs read
/// textures through their records, the view heap slot of handle 0 and the
/// handles the region holds; off with no region where the side is off.
pub fn facts(host: &Host) -> (bool, u32, u32) {
    #[cfg(not(test))]
    let on = read_once(Some(host)).0;
    #[cfg(test)]
    let on = on();
    let region = on
        .then(|| crate::descriptor::handles::layout_for(host.views()))
        .flatten();
    region.map_or((false, 0, 0), |layout| (true, layout.base, layout.handles))
}

/// Whether a program reading a texture through its record whose kind word
/// is `word` reads the view of an image handle of a region of `handles`:
/// a word of the image kind with a number below them, as the translator
/// takes it, the word less the image kind's below the handles
/// ([`IMAGE_KIND`]).
pub const fn names_handle(word: u32, handles: u32) -> bool {
    word.wrapping_sub(IMAGE_KIND) < handles
}

/// The handles the active region holds, 0 with none.
pub fn handles() -> u32 {
    crate::descriptor::image_handles::active()
        .map_or(0, |images| images.registry().layout().handles)
}

/// Makes `list` live in the order of the lists reading the active handles,
/// unless it is already, before its first read of a handle: the textures'
/// handles' registry, or the buffers' where only buffers name handles, the
/// two one registry in play.
pub fn begin(list: &mut HostList) {
    if let Some(images) = crate::descriptor::image_handles::active() {
        images.begin(&mut list.handles);
    } else if let Some(buffers) = crate::descriptor::buffer_handles::active() {
        buffers.begin(&mut list.handles);
    }
}

/// What [`COUNTS`] counts.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Stages bound reading textures through records.
    Stages = 0,
    /// Entries given no word, their records naming handles.
    Named = 1,
    /// Entries read through their words.
    Through = 2,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 3;

/// What was counted since the line last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

thread_local! {
    /// This thread's counts not yet in [`COUNTS`].
    static HELD: tally::Held<COUNTED> = const { tally::Held::new() };
}

/// Whether the line was given to the meter.
static SPEAKING: Once = Once::new();

/// Counts `amount` of `what`, the line given to the meter the first time.
fn count(what: Counted, amount: u64) {
    if amount == 0 {
        return;
    }
    SPEAKING.call_once(|| crate::output::meter::add_speaker(speak));
    tally::add_many(&HELD, &COUNTS, what as usize, amount);
}

/// The texture entries a bind read through their records, by whether their
/// kind words name handles of the active region, counted for the line once
/// the bind is done.
#[derive(Debug)]
pub struct Tally {
    /// The handles the active region holds.
    handles: u32,
    /// Entries given no word.
    named: u64,
    /// Entries read through their words.
    through: u64,
}

impl Tally {
    /// A tally over a region of `handles` handles.
    pub const fn of(handles: u32) -> Self {
        Self {
            handles,
            named: 0,
            through: 0,
        }
    }

    /// Counts an entry whose kind word is `word`: whether it is given no
    /// word, its record naming a handle of the region.
    pub fn read(&mut self, word: u32) -> bool {
        let given = names_handle(word, self.handles);
        if given {
            self.named += 1;
        } else {
            self.through += 1;
        }
        given
    }

    /// Puts what it counted on the line.
    pub fn told(self) {
        count(Counted::Named, self.named);
        count(Counted::Through, self.through);
    }
}

/// A stage bound reading textures through their records.
pub fn stage_bound() {
    count(Counted::Stages, 1);
}

/// What was counted since the last take, for the tests.
#[cfg(test)]
pub(crate) fn take_counts() -> [u64; COUNTED] {
    std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed))
}

/// The line each meter second it counted anything: a frame, the stages
/// bound reading textures through their records, the entries given no word
/// as their records name handles, and those read through their words.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let each =
        |what: Counted| format!("{:.1}", counts[what as usize] as f64 / frames.max(1) as f64);
    tracing::info!(
        target: "d3d12",
        stages = each(Counted::Stages),
        by_handle = each(Counted::Named),
        through_words = each(Counted::Through),
        "textures read through their records, a frame: stages bound for them, table entries given no word or readying as their records name image handles, and those read through their words (RAVANA_IMAGE_RECORDS)"
    );
}

#[cfg(test)]
mod tests;
