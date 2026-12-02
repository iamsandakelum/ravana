//! The fresh runtime library, while it is written. The prepared game
//! executable imports [`rv_bootstrap`] and enters through it, as it does
//! the runtime the game has run on so far; until the fresh runtime can run
//! the game, it says so and ends the process. The launcher picks it with
//! `RAVANA_RUNTIME=fresh`.

use std::io::Write as _;

/// What the fresh runtime says while it cannot run the game.
const NOT_READY: &str = "the fresh runtime cannot run the game yet";

/// The exit code the process ends with while the fresh runtime cannot run
/// the game.
const NOT_READY_CODE: i32 = 2;

/// Entry of the prepared game executable: says the fresh runtime cannot
/// run the game yet, on standard error, which the launcher keeps in the
/// run's log, and ends the process.
#[unsafe(no_mangle)]
pub extern "system" fn rv_bootstrap() -> u32 {
    let _ = writeln!(std::io::stderr(), "{NOT_READY}");
    std::process::exit(NOT_READY_CODE)
}
