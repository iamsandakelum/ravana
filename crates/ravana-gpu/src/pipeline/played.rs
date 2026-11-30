//! The pipelines the game derives while it plays, written down for
//! `ravana warm`, so that what it builds ahead of play grows with what the
//! game has asked for. Each is written once: the keys already in the file
//! are read first, on the writer's own thread, and what is noted meanwhile
//! waits for it.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::PathBuf;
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
/// without a file to write to.
fn queue() -> Option<&'static Sender<Derivation>> {
    static QUEUE: OnceLock<Option<Sender<Derivation>>> = OnceLock::new();
    QUEUE
        .get_or_init(|| {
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

/// The writer: reads the keys in the file at `path`, cutting off an entry
/// cut short, then adds each derivation from `queue` not in it yet,
/// writing every [`WRITE_EVERY`].
fn write(path: &PathBuf, queue: &Receiver<Derivation>) {
    let bytes = std::fs::read(path).unwrap_or_default();
    let (entries, end) = derived::decode(&bytes);
    if end < bytes.len()
        && let Ok(file) = OpenOptions::new().write(true).open(path)
    {
        let _ = file.set_len(end as u64);
    }
    let mut known: HashSet<Key> = entries.into_iter().map(|entry| entry.key).collect();
    drop(bytes);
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
