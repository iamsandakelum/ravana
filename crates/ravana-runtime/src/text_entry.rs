//! Text the game asks the player for, typed into Ravana's own box over the
//! picture, unless `RAVANA_TEXT_ENTRY=0`, which takes the game's suggested
//! text at once as before.

use ravana_core::switches::{Flag, Rule};
use ravana_graphics::output::overlay::menu::{TextAsk, ask_text};
use ravana_platform::runtime::ui::{TextRequest, on_text_entry};

/// `RAVANA_TEXT_ENTRY`, on unless 0: the player types the text the game
/// asks for.
static TEXT_ENTRY: Flag = Flag::new("RAVANA_TEXT_ENTRY", Rule::OnUnlessZero);

/// Asks the player for `request`'s text in Ravana's box, waiting on the
/// platform's thread: the text, or none when the player backs out.
fn ask(request: TextRequest) -> Option<String> {
    ask_text(TextAsk {
        title: request.title,
        description: request.description,
        suggestion: request.suggestion,
        longest: request.longest,
        secret: request.secret,
    })
}

/// Has the player type the text the game asks for, unless
/// `RAVANA_TEXT_ENTRY=0`. Called before the game runs.
pub(crate) fn install() {
    if TEXT_ENTRY.on() {
        on_text_entry(ask);
    }
}
