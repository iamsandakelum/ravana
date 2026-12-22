//! The game's system settings file starts its renderer with its async
//! compute queue. A save of the game's settings writes the block it holds,
//! Ravana's values among them (`RAVANA_GAME_ASYNC_OFF`), so the file in the
//! title's storage folder came to say async compute is off. The game reads
//! the file as it starts and then makes its renderer without the queue,
//! and on that start the sun's shadows on plants changed from frame to
//! frame, patches of sun and shade swapping places. Before the game
//! starts, the element saying off is made to say on, the game's own
//! default; Ravana still sets the queue's use off while the game runs.
//! `RAVANA_SETTINGS_ASYNC_START=0` leaves the file as it is.

use std::path::Path;

use ravana_core::switches::{Flag, Rule};

/// Whether the file is mended: `RAVANA_SETTINGS_ASYNC_START`, on unless 0.
static MEND: Flag = Flag::new("RAVANA_SETTINGS_ASYNC_START", Rule::OnUnlessZero);

/// The element that starts the renderer without the queue.
const OFF: &str = r#"<asyncComputeEnabled value="false" />"#;

/// The element that starts it with the queue.
const ON: &str = r#"<asyncComputeEnabled value="true" />"#;

/// The file under the title's storage folder.
const FILE: [&str; 2] = ["settings", "settings.xml"];

/// `text` with the renderer started with the queue; none where it starts
/// so already or says nothing of it.
pub(crate) fn mended(text: &str) -> Option<String> {
    text.contains(OFF).then(|| text.replace(OFF, ON))
}

/// Mends the system settings file under `storage`, the title's storage
/// folder, unless switched off, writing nowhere inside `game`. A file that
/// is missing or says nothing of the queue is left alone; one that cannot
/// be written is told and left as it is.
pub(crate) fn mend(storage: &Path, game: &Path) {
    if !MEND.on() {
        return;
    }
    let path = FILE
        .iter()
        .fold(storage.to_path_buf(), |path, part| path.join(part));
    let Some(text) = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| mended(&text))
    else {
        return;
    };
    let temporary = path.with_extension("xml.mending");
    let written = ravana_core::guard::ensure_writable(&temporary, Some(game))
        .map_err(|error| error.to_string())
        .and_then(|()| std::fs::write(&temporary, text).map_err(|error| error.to_string()))
        .and_then(|()| std::fs::rename(&temporary, &path).map_err(|error| error.to_string()));
    match written {
        Ok(()) => {
            tracing::info!(target: "host", file = %path.display(), "the game's settings file starts its renderer with its async compute queue again, the game's own default; a save had kept Ravana's async compute off (RAVANA_SETTINGS_ASYNC_START)");
        }
        Err(error) => {
            tracing::warn!(target: "host", file = %path.display(), %error, "the game's settings file could not be made to start its renderer with its async compute queue");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OFF, ON, mended};

    /// A file saying the queue is off comes back saying it is on, all else
    /// kept.
    #[test]
    fn a_file_with_the_queue_off_is_mended() {
        let text = format!(
            "<advancedGraphics>\n    {OFF}\n    <damageModelsEnabled value=\"true\" />\n</advancedGraphics>"
        );
        assert_eq!(
            mended(&text),
            Some(format!(
                "<advancedGraphics>\n    {ON}\n    <damageModelsEnabled value=\"true\" />\n</advancedGraphics>"
            ))
        );
    }

    /// A file with the queue on, or with no word of it, is left alone.
    #[test]
    fn other_files_are_left_alone() {
        assert_eq!(mended(&format!("<a>{ON}</a>")), None);
        assert_eq!(mended("<a><vrsEnabled value=\"false\" /></a>"), None);
    }
}
