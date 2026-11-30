//! The pipelines the game derives while it plays, written down for
//! `ravana warm`, so that what it builds ahead of play grows with what the
//! game has asked for. Each is written once: the keys already in the file
//! are read first, on the writer's own thread, and what is noted meanwhile
//! waits for it. The game derives far more pipelines than it ever draws
//! with, so a run keeps only those earlier play drew with or waited for of
//! what the file held, and writes the file again when that drops any.
//! `ravana warm`'s own processes write nothing.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use ravana_shader::pack::derived::{self, Derivation};

use super::describe::Key;

/// How often what was noted is written out.
const WRITE_EVERY: Duration = Duration::from_secs(2);

/// The file the derivations of the game's pack are kept in.
fn file() -> Option<PathBuf> {
    let (config, root) = super::cache::root()?;
    let archive = config.game_dir?.join("shaders.rpf");
    let folder = root.join("pipelines");
    std::fs::create_dir_all(&folder).ok()?;
    Some(folder.join(format!("derived-{}.bin", derived::identity(&archive)?)))
}

/// The writer's end of the queue, its thread started the first time; `None`
/// without a file to write to, and in `ravana warm`'s processes.
fn queue() -> Option<&'static Sender<Derivation>> {
    static QUEUE: OnceLock<Option<Sender<Derivation>>> = OnceLock::new();
    QUEUE
        .get_or_init(|| {
            if std::env::var_os("RAVANA_WARM").is_some() {
                return None;
            }
            let path = file()?;
            let (sender, receiver) = channel();
            std::thread::Builder::new()
                .name(String::from("ravana played"))
                .spawn(move || write(&path, &receiver))
                .ok()?;
            Some(sender)
        })
        .as_ref()
}

/// Notes that the game derived the pipeline `key` from `base` with
/// `parts`.
pub(crate) fn note(key: &Key, base: &Key, parts: &[u8]) {
    if let Some(queue) = queue() {
        let _ = queue.send(Derivation {
            key: *key,
            base: *base,
            parts: parts.to_vec(),
        });
    }
}

/// The keys of the pipelines earlier play drew with or waited for.
fn earlier() -> HashSet<Key> {
    super::history::USED
        .earlier_keys()
        .union(super::history::WAITED.earlier_keys())
        .copied()
        .collect()
}

/// The derivations of `entries` whose pipelines are among `drawn`.
fn drawn_of(entries: Vec<Derivation>, drawn: &HashSet<Key>) -> Vec<Derivation> {
    entries
        .into_iter()
        .filter(|derivation| drawn.contains(&derivation.key))
        .collect()
}

/// Writes `kept` to the file at `path` in place of what it held, through a
/// file beside it, so a run that stops halfway leaves the old one whole.
fn rewrite(path: &Path, kept: &[Derivation]) -> std::io::Result<()> {
    let mut bytes = Vec::new();
    for derivation in kept {
        derived::encode(derivation, &mut bytes);
    }
    let aside = path.with_extension("bin.new");
    std::fs::write(&aside, &bytes)?;
    std::fs::rename(&aside, path)
}

/// The writer: reads the derivations in the file at `path`, keeps those
/// earlier play drew with or waited for and writes the file again when
/// that drops any or an entry was cut short, then adds each derivation from
/// `queue` not in it yet, writing every [`WRITE_EVERY`].
fn write(path: &PathBuf, queue: &Receiver<Derivation>) {
    let bytes = std::fs::read(path).unwrap_or_default();
    let (entries, end) = derived::decode(&bytes);
    let whole = end == bytes.len();
    drop(bytes);
    let read = entries.len();
    let kept = drawn_of(entries, &earlier());
    if kept.len() < read || !whole {
        match rewrite(path, &kept) {
            Ok(()) => tracing::info!(
                target: "pipelines",
                kept = kept.len(),
                dropped = read - kept.len(),
                "derived pipelines kept: those earlier play drew with or waited for"
            ),
            Err(error) => {
                tracing::warn!(target: "pipelines", %error, "the derived pipelines are not written down");
                return;
            }
        }
    }
    let mut known: HashSet<Key> = kept.into_iter().map(|entry| entry.key).collect();
    let mut pending = Vec::new();
    let mut added = 0_usize;
    loop {
        let received = queue.recv_timeout(WRITE_EVERY);
        if let Ok(derivation) = &received
            && known.insert(derivation.key)
        {
            derived::encode(derivation, &mut pending);
            added += 1;
        }
        let over = matches!(received, Err(RecvTimeoutError::Disconnected));
        if !pending.is_empty() && (received.is_err() || pending.len() >= 1 << 20) {
            let written = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut file| file.write_all(&pending));
            if let Err(error) = written {
                tracing::warn!(target: "pipelines", %error, "the pipelines derived in play are not written down");
                return;
            }
            tracing::debug!(target: "pipelines", added, "pipelines derived in play written down");
            pending.clear();
        }
        if over {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use ravana_shader::pack::derived::Derivation;

    use super::drawn_of;

    /// A derivation of the pipeline whose key starts with `first`.
    fn derivation(first: u8) -> Derivation {
        let mut key = [0_u8; 32];
        key[0] = first;
        Derivation {
            key,
            base: [9; 32],
            parts: Vec::new(),
        }
    }

    /// Only derivations of pipelines earlier play drew with are kept, in
    /// their order.
    #[test]
    fn keeps_only_pipelines_drawn_before() {
        let drawn: HashSet<[u8; 32]> = [derivation(1).key, derivation(3).key].into_iter().collect();
        let kept = drawn_of(vec![derivation(1), derivation(2), derivation(3)], &drawn);
        let firsts: Vec<u8> = kept.iter().map(|entry| entry.key[0]).collect();
        assert_eq!(firsts, [1, 3]);
    }
}
