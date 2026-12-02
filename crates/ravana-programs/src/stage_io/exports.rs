//! Export targets: render targets, depth, positions, the primitive and
//! parameters, each parameter found among the outputs the stage data lists.

use super::{Export, Target, refusal};
use crate::front::FrontError;
use crate::front::ir::{Op, Site};
use crate::isa::effects::Register;
use crate::native::Output;

/// The first parameter export target.
const PARAMETERS: u8 = 32;

/// The bit of an output's parameter that marks a per-primitive one.
const PER_PRIMITIVE: u8 = 0x80;

/// The export at `site`, its parameters found among `outputs`.
///
/// # Errors
///
/// Returns a refusal for a parameter the outputs do not list or a target
/// no stage exports to.
pub(super) fn export(site: Site, op: &Op, outputs: &[Output]) -> Result<Export, FrontError> {
    let fields = op.fields.export.unwrap_or_default();
    let target = match fields.target {
        target @ 0..=7 => Target::Color(target),
        8 => Target::Depth,
        9 => Target::Null,
        target @ 12..=16 => Target::Position(target - 12),
        20 => Target::Primitive,
        PARAMETERS if outputs.is_empty() => Target::Unread,
        target @ PARAMETERS..=63 => {
            let parameter = target - PARAMETERS;
            let output = outputs
                .iter()
                .find(|output| output.parameter & !PER_PRIMITIVE == parameter)
                .ok_or_else(|| {
                    refusal(
                        op.machine.offset,
                        "a parameter export the stage data does not list",
                    )
                })?;
            if output.parameter & PER_PRIMITIVE == 0 {
                Target::Parameter(*output)
            } else {
                Target::PrimitiveOutput(*output)
            }
        }
        _ => return Err(refusal(op.machine.offset, "an export target")),
    };
    Ok(Export {
        site,
        target,
        channels: fields
            .channels
            .map(|vgpr| vgpr.and_then(|vgpr| op.read(Register::vector(u16::from(vgpr))))),
        compressed: fields.compr,
        done: fields.done,
    })
}
