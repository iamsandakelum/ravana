//! A group's own shared memory zeroed before a compute or mesh program
//! reads it. The console hands a group its shared memory as the last group
//! on its unit left it, and a program that reads dwords it never writes,
//! as the ambient map's sky pass does in the gaps of its tile layout, takes
//! whatever is there; on the host that is another program's data, one run
//! to the next. Before anything else each thread stores 0 in every dword of
//! the title's shared memory its flat id names, stepping by the group's
//! threads, and the group meets, so such a read gives 0 every time.

use super::attempt::Attempt;
use super::lds::{SHARED_FENCE, WAIT};
use crate::dxil::{Binary, Predicate};
use crate::native::{Stage, StageIo};

impl Attempt<'_> {
    /// Zeroes the title's shared memory in the entry block where the switch
    /// is on and the program is a compute or mesh program with any: each
    /// thread stores 0 at its flat id and every step of the group's threads
    /// past it, a place past the last dword taking the last, and the group
    /// meets.
    pub(super) fn zero_shared(&mut self) {
        let threads = self.shared_threads();
        let dwords = self.title_lds() / 4;
        if !self.switches.lds_zero || threads == 0 || dwords == 0 {
            return;
        }
        let entry = self.out.entry;
        let shared = self.out.shared();
        let zero = self.out.module.i32(0);
        let flat = self.flat_id();
        let last = self.out.module.i32(dwords - 1);
        for step in 0..dwords.div_ceil(threads) {
            let past = self.out.module.i32(step * threads);
            let at = self.out.module.binary(entry, Binary::Add, flat, past);
            let inside = self.out.module.compare(entry, Predicate::ULe, at, last);
            let place = self.out.module.select(entry, inside, at, last);
            let pointer = self.out.module.element(entry, shared, &[zero, place]);
            self.out.module.store(entry, pointer, zero);
        }
        self.barrier_in(entry, WAIT | SHARED_FENCE);
    }

    /// The threads of a compute or mesh program's group; 0 for another
    /// stage.
    fn shared_threads(&self) -> u32 {
        let threads = match (&self.native.io, self.native.stage) {
            (StageIo::Compute(dispatch), Stage::Cs) => dispatch.threads,
            (_, Stage::Ms) => match self.mesh {
                Some(outputs) => outputs.threads,
                None => return 0,
            },
            _ => return 0,
        };
        threads.iter().map(|&count| count.max(1)).product()
    }
}
