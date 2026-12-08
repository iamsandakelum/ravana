//! The entries of the title's placed textures by start address, as the
//! reference keeps them: each the description key and first level of the
//! last event at its address, that event's number and kind, and its
//! shape; with the entries whose ranges meet a range, for the events that
//! overlap others and for releases.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::hosted::Hosted;
use super::shape::Shape;

/// How an event found the registry at its address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// No event there before.
    New,
    /// The same description with another first level.
    Levels,
    /// Another description.
    Other,
    /// The same description and first level: the texture filled again.
    Again,
}

/// How an event of description key `key` from level `first` finds an
/// address whose last event was `last`, its key and first level.
pub fn kind_of(last: Option<([u32; 14], u32)>, key: &[u32; 14], first: u32) -> Kind {
    match last {
        None => Kind::New,
        Some((had, at)) if had == *key && at == first => Kind::Again,
        Some((had, _)) if had == *key => Kind::Levels,
        Some(_) => Kind::Other,
    }
}

/// Events numbered in their order, so an entry's last event is told from
/// a later one at its address whatever texture that one made.
static SERIAL: AtomicU64 = AtomicU64::new(1);

/// The next event's number.
pub fn next_serial() -> u64 {
    SERIAL.fetch_add(1, Ordering::Relaxed)
}

/// A texture the title placed, by its start address.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The description key of its last event.
    pub key: [u32; 14],
    /// The first level that event's view showed.
    pub first: u32,
    /// That event's number.
    pub serial: u64,
    /// How that event found the registry.
    pub kind: Kind,
    /// Its levels' shape.
    pub shape: Arc<Shape>,
    /// Its host texture.
    pub hosted: Arc<Hosted>,
    /// The frame of its last event or of the last look up of a view of it.
    pub used: u64,
}

/// The entries by start address.
#[derive(Debug, Default)]
pub struct Registry {
    /// The entries.
    entries: BTreeMap<u64, Entry>,
}

impl Registry {
    /// An empty registry.
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// The entry starting at `address`.
    pub fn get(&self, address: u64) -> Option<&Entry> {
        self.entries.get(&address)
    }

    /// How an event of description key `key` from level `first` finds
    /// `address`.
    pub fn kind_at(&self, address: u64, key: &[u32; 14], first: u32) -> Kind {
        kind_of(
            self.entries
                .get(&address)
                .map(|entry| (entry.key, entry.first)),
            key,
            first,
        )
    }

    /// Puts `entry` in at `address`, the entry it replaces given back.
    pub fn place(&mut self, address: u64, entry: Entry) -> Option<Entry> {
        self.entries.insert(address, entry)
    }

    /// Notes event `serial` at `address` in frame `frame` again for its
    /// entry, the same description and first level filling its host
    /// texture again.
    pub fn refresh(&mut self, address: u64, serial: u64, frame: u64) {
        if let Some(entry) = self.entries.get_mut(&address) {
            entry.serial = serial;
            entry.kind = Kind::Again;
            entry.used = frame;
        }
    }

    /// Notes a view of the entry at `address` looked up in frame `frame`.
    pub fn touch(&mut self, address: u64, frame: u64) {
        if let Some(entry) = self.entries.get_mut(&address) {
            entry.used = entry.used.max(frame);
        }
    }

    /// Takes out the entries starting in `[start, end)`, each leaving its
    /// host texture; how many.
    pub fn let_go_range(&mut self, start: u64, end: u64) -> usize {
        self.take_range(start, end).len()
    }

    /// Takes out the entries starting in `[start, end)`, each leaving its
    /// host texture: those textures.
    pub fn take_range(&mut self, start: u64, end: u64) -> Vec<Arc<Hosted>> {
        let gone: Vec<u64> = self.entries.range(start..end).map(|(&at, _)| at).collect();
        gone.iter()
            .filter_map(|at| self.entries.remove(at))
            .map(|entry| {
                entry.hosted.leave();
                entry.hosted
            })
            .collect()
    }

    /// Takes out the entries `gone` picks, each leaving its host texture,
    /// dropped on the releasing thread; how many.
    pub fn let_go(&mut self, gone: impl Fn(&Entry) -> bool) -> usize {
        let going: Vec<u64> = self
            .entries
            .iter()
            .filter(|&(_, entry)| gone(entry))
            .map(|(&address, _)| address)
            .collect();
        let taken: Vec<Entry> = going
            .iter()
            .filter_map(|address| self.entries.remove(address))
            .collect();
        for entry in &taken {
            entry.hosted.leave();
        }
        let count = taken.len();
        if count > 0 {
            crate::resource::release::elsewhere(taken);
        }
        count
    }

    /// Takes the entry at `address` out.
    pub fn remove(&mut self, address: u64) -> Option<Entry> {
        self.entries.remove(&address)
    }

    /// The starts of the entries whose ranges meet `[start, end)`: the
    /// last one starting below it when its range reaches in, and every one
    /// starting inside it.
    pub fn meeting(&self, start: u64, end: u64) -> Vec<u64> {
        let before = self
            .entries
            .range(..start)
            .next_back()
            .filter(|(at, entry)| entry.shape.meets(**at, start, end))
            .map(|(at, _)| *at);
        before
            .into_iter()
            .chain(self.entries.range(start..end).map(|(at, _)| *at))
            .collect()
    }

    /// How many entries there are.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests;
