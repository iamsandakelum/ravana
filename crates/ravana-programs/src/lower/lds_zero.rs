//! A group's own shared memory zeroed before a program [`ZEROED`] names
//! reads it. The console hands a group its shared memory as the last group
//! on its unit left it, and a program that reads dwords it never writes,
//! as the ambient map's sky pass does in the gaps of its tile layout, takes
//! whatever is there; on the host that is another program's data, one run
//! to the next. Before anything else each thread of such a program stores
//! 0 in every dword of the title's shared memory its flat id names,
//! stepping by the group's threads, and the group meets, so such a read
//! gives 0 every time. A program [`STARTS`] names starts some dwords with a
//! word of its own. Every other program's group takes its shared memory as
//! the host hands it over, as a group of the console does.

use super::attempt::Attempt;
use super::lds::{SHARED_FENCE, WAIT};
use crate::dxil::{self, Binary, Predicate};
use crate::native::{Stage, StageIo};

/// The programs whose shared memory starts with a word of their own in
/// some dwords, by short key: the first dword, how many, and the word.
/// The checkerboard shadow ray tracer, 559d9f0184e15fe3, fills a pixel
/// it left untraced from its neighbours' 16-bit depths in its tile at
/// byte 2052; at the tile's left or top edge it reads dwords 509 to 512
/// below the tile, which on the console only its walk's stack ever
/// wrote. They start as 16-bit +infinity pairs: a neighbour infinitely
/// far, which the fill's depth test never takes.
const STARTS: [(u64, u32, u32, u32); 1] = [(0x559D_9F01_84E1_5FE3, 509, 4, 0x7C00_7C00)];

/// The programs whose groups zero their own shared memory, by short key:
/// those shown to read dwords they never write. The ambient map's sky
/// pass, 070a5e1b3f1bd670, reads the gaps of its tile layout, where
/// leftovers gave some texels of the sky's ambient light values such as
/// -65504 from run to run; the checkerboard shadow ray tracer,
/// 559d9f0184e15fe3, reads its edge dwords, which [`STARTS`] gives. No
/// other program is zeroed: in a frame a program whose filter reads
/// leftovers took a neighbouring group's real values, where 0 darkens it.
const ZEROED: [u64; 2] = [0x070A_5E1B_3F1B_D670, 0x559D_9F01_84E1_5FE3];

impl Attempt<'_> {
    /// Zeroes the title's shared memory in the entry block where the switch
    /// is on and the program is one [`ZEROED`] names, a compute or mesh
    /// program with any: each
    /// thread stores 0 at its flat id and every step of the group's threads
    /// past it, a place past the last dword taking the last, and the group
    /// meets.
    pub(super) fn zero_shared(&mut self) {
        let threads = self.shared_threads();
        let dwords = self.title_lds() / 4;
        if !self.switches.lds_zero || !ZEROED.contains(&self.program) || threads == 0 || dwords == 0
        {
            return;
        }
        let entry = self.out.entry;
        let shared = self.out.shared();
        let zero = self.out.module.i32(0);
        let flat = self.flat_id();
        let last = self.out.module.i32(dwords - 1);
        let start = STARTS
            .iter()
            .find(|&&(key, first, count, _)| key == self.program && first + count < dwords)
            .map(|&(_, first, count, word)| (first, count, word));
        for step in 0..dwords.div_ceil(threads) {
            let past = self.out.module.i32(step * threads);
            let at = self.out.module.binary(entry, Binary::Add, flat, past);
            let inside = self.out.module.compare(entry, Predicate::ULe, at, last);
            let place = self.out.module.select(entry, inside, at, last);
            let pointer = self.out.module.element(entry, shared, &[zero, place]);
            let word = match start {
                Some(start) => self.start_word(place, start),
                None => zero,
            };
            self.out.module.store(entry, pointer, word);
        }
        self.barrier_in(entry, WAIT | SHARED_FENCE);
    }

    /// The word the zeroing stores at `place` for a program that starts
    /// `count` dwords from `first` with `word`: that word inside them, else
    /// 0.
    fn start_word(
        &mut self,
        place: dxil::Value,
        (first, count, word): (u32, u32, u32),
    ) -> dxil::Value {
        let entry = self.out.entry;
        let low = self.out.module.i32(first);
        let high = self.out.module.i32(first + count);
        let above = self.out.module.compare(entry, Predicate::UGe, place, low);
        let below = self.out.module.compare(entry, Predicate::ULt, place, high);
        let inside = self.out.module.binary(entry, Binary::And, above, below);
        let word = self.out.module.i32(word);
        let zero = self.out.module.i32(0);
        self.out.module.select(entry, inside, word, zero)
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
