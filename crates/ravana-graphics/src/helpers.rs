//! The helper programs Ravana runs on the card beside the game's own: the
//! picture's composition, the overlay and the logo, the copies, checks and
//! clamps of the game's memory and draws, the fill light, the upscalers'
//! passes and the builders of the ray tracing's structures. Ravana's build
//! compiles every one of them with the PC's shader compiler, as the runtime
//! compiles them on Windows, and keeps their code by the FNV-1a 64 of each
//! program's text, with its entry and its target (`build.rs`). Under the
//! compatibility layer that runs Windows programs on Linux, whose own
//! compiler leaves out the root signature a program declares, the runtime
//! takes the build's code and compiles nothing
//! (`RAVANA_LAYER_BUILT_PROGRAMS`, on unless 0); on Windows it compiles
//! them as before.

use std::sync::atomic::{AtomicBool, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_d3d::D3dResult;

/// `RAVANA_LAYER_BUILT_PROGRAMS`: `0` has the compatibility layer's own
/// compiler compile the helper programs, which leaves out the root
/// signatures they declare.
static BUILT_PROGRAMS: Flag = Flag::new("RAVANA_LAYER_BUILT_PROGRAMS", Rule::OnUnlessZero);

/// Whether a helper program the build did not compile was said.
static MISSING_SAID: AtomicBool = AtomicBool::new(false);

/// A helper program the build compiled.
#[derive(Debug)]
struct Built {
    /// The FNV-1a 64 of its text.
    text: u64,
    /// The bytes of its text.
    length: usize,
    /// Its entry.
    entry: &'static str,
    /// Its target.
    target: &'static str,
    /// Whether it was compiled with tables of views over a whole heap
    /// allowed, as all but the copy-back's are; for tests.
    #[cfg(test)]
    unbounded: bool,
    /// Its code.
    code: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/helpers.rs"));

/// The build's code for `entry` of `text` compiled for `target`; none where
/// the build did not compile it.
pub(crate) fn built(text: &str, entry: &str, target: &str) -> Option<&'static [u8]> {
    let hash = ravana_sys::layer::fnv1a(text.as_bytes());
    BUILT
        .iter()
        .find(|program| {
            program.text == hash
                && program.length == text.len()
                && program.entry == entry
                && program.target == target
        })
        .map(|program| program.code)
}

/// Whether the build's code is taken: under the compatibility layer,
/// unless `RAVANA_LAYER_BUILT_PROGRAMS` is `0`.
fn taken() -> bool {
    ravana_sys::layer::layered() && BUILT_PROGRAMS.on()
}

/// Says, once, that a helper program the build did not compile, `entry` for
/// `target`, is compiled by the compatibility layer's compiler.
fn missing(entry: &str, target: &str) {
    if !MISSING_SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", entry, target, "a helper program the build did not compile is compiled by the compatibility layer's compiler, which leaves out its root signature");
    }
}

/// The code of `entry` of `text` for `target`, as
/// [`ravana_d3d::compile_hlsl`] gives it: under the compatibility layer the
/// build's, else compiled now. A test asks only for programs the build
/// compiled.
///
/// # Errors
///
/// The compiler's messages, where it compiles the program and refuses it.
pub(crate) fn code(text: &str, entry: &str, target: &str) -> D3dResult<Vec<u8>> {
    #[cfg(test)]
    assert!(
        built(text, entry, target).is_some(),
        "the build compiles no {entry} for {target} of this text"
    );
    if taken() {
        if let Some(code) = built(text, entry, target) {
            return Ok(code.to_vec());
        }
        missing(entry, target);
    }
    ravana_d3d::compile_hlsl(text, entry, target)
}

/// The build's code for `entry` of `text` for `target` where the runtime
/// takes it, under the compatibility layer; none elsewhere, and where the
/// build has none, said.
pub(crate) fn taken_code(text: &str, entry: &str, target: &str) -> Option<Vec<u8>> {
    if !taken() {
        return None;
    }
    let code = built(text, entry, target).map(<[u8]>::to_vec);
    if code.is_none() {
        missing(entry, target);
    }
    code
}

#[cfg(test)]
mod tests;
