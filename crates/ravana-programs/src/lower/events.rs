//! The events a program reports where the host takes them,
//! [`super::options::HostFacts::events`]: each lane cut off at a loop's
//! limit, each meeting of a console wave's halves that one host wave gave
//! up waiting for the other, each walk capped, stepped or of candidates,
//! and each lane whose float store or colour export held a NaN or an
//! infinity, a bright value or one at the top of 16-bit floats. Each adds 1
//! at the program's place in the raw view at
//! [`crate::emit::binding::events_slot`] of the null slot and leaves the
//! program's key beside it, without a branch: a lane not to report writes
//! past the view's end, which drops it.

use super::attempt::Attempt;
use crate::dxil::op::properties;
use crate::dxil::{self, Binary, Block};
use crate::emit::binding::{EVENT_BYTES, EVENT_KEY, EVENTS, events_slot};
use crate::emit::program::HeapAccess;

/// The atomic operation that adds.
const ADD: u32 = 0;

impl Attempt<'_> {
    /// Whether the program reports its events: the host takes them, it has
    /// a null slot, and the program may write a view of its own.
    pub(super) fn reports_events(&self) -> bool {
        self.host.events && self.host.null_slot != 0 && self.out.reports_views()
    }

    /// Reports in `block` an event counted at byte `kind` of the program's
    /// events: for each lane where `when` holds, or every lane reaching the
    /// block with none. Lowering goes on in the block it was in.
    pub(super) fn report_event(&mut self, block: Block, kind: u32, when: Option<dxil::Value>) {
        let resumed = self.current;
        self.current = block;
        let program = self.program;
        let place = u32::try_from(program % u64::from(EVENTS)).unwrap_or(0) * EVENT_BYTES;
        let key = [program & u64::from(u32::MAX), program >> 32]
            .map(|half| u32::try_from(half).unwrap_or(0));
        let base = match when {
            Some(when) => {
                let [kept, dropped] = [place, EVENTS * EVENT_BYTES].map(|byte| self.int(byte));
                self.select(when, kept, dropped)
            }
            None => self.int(place),
        };
        let at = self.int(events_slot(self.host.null_slot));
        let handle = self.out.heap(
            self.current,
            at,
            HeapAccess {
                sampler: false,
                non_uniform: false,
                properties: [properties::RAW_BUFFER | properties::WRITABLE, 0],
                bounded: true,
            },
        );
        let undefined = self.out.module.undef(self.out.types.int);
        let one = self.int(1);
        let skip = self.int(kind);
        let byte = self.binary(Binary::Add, base, skip);
        self.atomic_call(handle, [byte, undefined, undefined], (ADD, None), one);
        let skip = self.int(EVENT_KEY);
        let byte = self.binary(Binary::Add, base, skip);
        let words = key.map(|half| self.int(half));
        self.store_raw(handle, [byte, undefined], &words);
        self.current = resumed;
    }
}
