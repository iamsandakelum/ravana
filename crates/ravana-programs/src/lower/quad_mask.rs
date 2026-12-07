//! A pixel program's quad-mask form: before anything else, its entry block
//! discards each pixel whose place in its 2 by 2 quad the host's quad-mask
//! word leaves out, as the console's quad sample mask leaves the pixel
//! uncovered. A discarded pixel goes on as a helper of its quad, as one the
//! console leaves uncovered does, so the quad's derivatives stand.

use super::attempt::Attempt;
use crate::dxil::signature::Semantic;
use crate::emit::binding::HostWord;

/// Why a quad-mask form whose signature reads no position is refused.
pub(super) const NO_POSITION: &str = "a quad-mask form without the pixel's position";

impl Attempt<'_> {
    /// Discards, in the entry block, the pixels the quad-mask word leaves
    /// out, by the position input, its row given where it has none.
    ///
    /// # Errors
    ///
    /// Refuses a program whose signature reads no position.
    pub(super) fn keep_quad_mask(&mut self) -> Result<(), &'static str> {
        let id = self
            .out
            .inputs
            .iter()
            .position(|element| element.semantic == Semantic::Position)
            .ok_or(NO_POSITION)?;
        self.give_row(id);
        let element = u32::try_from(id).map_err(|_| NO_POSITION)?;
        let mask = self.host_word(HostWord::QuadMask, 0, 0);
        let entry = self.out.entry;
        self.out.discard_outside_quad(entry, element, mask);
        Ok(())
    }
}
