//! Console waves of 64 lanes in mesh and compute programs, each host wave
//! holding half of one: a first-lane read of a value that differs between
//! lanes takes console lane 0's value through the memory the group shares,
//! and a lane read the named lane's. Only a read in a block every thread of
//! the group runs exactly once, on every path from the entry to an end and
//! on no cycle, and for a first-lane read one every lane of its console
//! wave runs, is read so: the lane read stores its value in the read's
//! dword of its console wave, the group waits, and every lane loads it.

use super::attempt::Attempt;
use super::lds::{SHARED_FENCE, WAIT};
use super::scalar::field;
use crate::dxil::{Binary, Predicate};
use crate::emit::program::Program as Builder;
use crate::front::ir::{Def, Op, Program, Site};
use crate::hash::FastMap;
use crate::isa::effects::Register;
use crate::isa::fields::Field;
use crate::lanes::bdd::Node;
use crate::lanes::form::{LaneExit, LaneForm};

/// The lanes of a console wave.
const CONSOLE_WAVE: u32 = 64;

/// The shift from a thread's flat id to its console wave.
const WAVE_SHIFT: u32 = 6;

/// The bits of a thread's flat id that are its console lane.
const LANE_BITS: u32 = 63;

/// The first shared dword of each lane read the program `ir`, in waves of
/// 64 lanes and of a group of `threads`, exchanges, reserved in `out` one a
/// console wave, by site; none for a program in waves of 32 or without a
/// group.
pub(super) fn reserve_exchanges(
    out: &mut Builder,
    (ir, lanes, defs): (&Program, &LaneForm, &[Def]),
    threads: Option<[u32; 3]>,
) -> FastMap<Site, u32> {
    let Some(threads) = threads.filter(|_| ir.wave64) else {
        return FastMap::default();
    };
    let waves = console_waves(threads);
    exchanged_reads(ir, lanes, defs)
        .into_iter()
        .filter_map(|site| Some((site, out.reserve_shared(waves)?)))
        .collect()
}

/// The console waves of a group of `threads`.
fn console_waves(threads: [u32; 3]) -> u32 {
    threads
        .iter()
        .map(|&count| count.max(1))
        .product::<u32>()
        .div_ceil(CONSOLE_WAVE)
}

/// The lane reads of `program`, whose values `defs` defines, that exchange
/// their value, in blocks every thread of the group runs exactly once:
/// every lane read, and the first-lane reads every lane entering their
/// block runs, of anything but an input, which the lanes hold alike.
fn exchanged_reads(program: &Program, lanes: &LaneForm, defs: &[Def]) -> Vec<Site> {
    let once = once_everywhere(&lanes.exits);
    let mut sites = Vec::new();
    for (block, code) in program.blocks.iter().enumerate() {
        if !once.get(block).copied().unwrap_or(false) {
            continue;
        }
        for (place, op) in code.ops.iter().enumerate() {
            let every = lanes
                .guards
                .get(block)
                .and_then(|guards| guards.get(place))
                .copied()
                .flatten()
                .is_none_or(|node| node == Node::TRUE);
            let input = match op.fields.sources[0] {
                Some(Field::Vector { register, .. }) => op
                    .read(Register::vector(u16::from(register)))
                    .is_some_and(|value| matches!(defs.get(value.0 as usize), Some(Def::Input(_)))),
                _ => false,
            };
            let name = op.machine.name();
            let first = every && !input && name == "v_readfirstlane_b32";
            if first || name == "v_readlane_b32" {
                sites.push(Site { block, op: place });
            }
        }
    }
    sites
}

/// Whether every thread of the group runs each block exactly once: the
/// block lies on every path from the entry to an end, and on no cycle.
/// None does where a block leaves by an address in registers.
fn once_everywhere(exits: &[LaneExit]) -> Vec<bool> {
    if exits.iter().any(|exit| matches!(exit, LaneExit::Indirect)) {
        return vec![false; exits.len()];
    }
    (0..exits.len())
        .map(|block| unavoidable(exits, block) && !cyclic(exits, block))
        .collect()
}

/// The blocks a lane leaving by `exit` may go to.
fn successors(exit: &LaneExit) -> Vec<usize> {
    match *exit {
        LaneExit::Jump(to) => vec![to],
        LaneExit::Branch {
            taken, not_taken, ..
        } => vec![taken, not_taken],
        LaneExit::End | LaneExit::Indirect => Vec::new(),
    }
}

/// Whether every path from the entry to an end passes `block`.
fn unavoidable(exits: &[LaneExit], block: usize) -> bool {
    let mut seen = vec![false; exits.len()];
    let mut stack = vec![0];
    while let Some(at) = stack.pop() {
        let Some(visited) = seen.get_mut(at) else {
            continue;
        };
        if at == block || std::mem::replace(visited, true) {
            continue;
        }
        match exits.get(at) {
            Some(LaneExit::End) => return false,
            Some(exit) => stack.extend(successors(exit)),
            None => {}
        }
    }
    true
}

/// Whether a lane leaving `block` may come back to it.
fn cyclic(exits: &[LaneExit], block: usize) -> bool {
    let mut seen = vec![false; exits.len()];
    let mut stack = exits.get(block).map_or_default(successors);
    while let Some(at) = stack.pop() {
        if at == block {
            return true;
        }
        let Some(visited) = seen.get_mut(at) else {
            continue;
        };
        if std::mem::replace(visited, true) {
            continue;
        }
        if let Some(exit) = exits.get(at) {
            stack.extend(successors(exit));
        }
    }
    false
}

impl Attempt<'_> {
    /// Lowers the lane read `op` through the shared dwords from `first` on,
    /// one a console wave: the console lane it reads, 0 for a first-lane
    /// read, else source 1's modulo the wave, stores its value of source 0,
    /// the group waits, and every lane loads its console wave's, into an
    /// SGPR without a guard.
    ///
    /// # Errors
    ///
    /// Returns why a source is missing.
    pub(super) fn exchanged_read(&mut self, op: &Op, first: u32) -> Result<(), &'static str> {
        let value = self.dword(op, field(op, 0)?, 0)?;
        let read = if op.machine.name() == "v_readlane_b32" {
            let named = self.dword(op, field(op, 1)?, 0)?;
            Some(self.masked(named, LANE_BITS))
        } else {
            None
        };
        let flat = self.flat_id();
        let shift = self.int(WAVE_SHIFT);
        let wave = self.binary(Binary::LShr, flat, shift);
        let first = self.int(first);
        let index = self.binary(Binary::Add, first, wave);
        let shared = self.out.shared();
        let zero = self.int(0);
        let pointer = self
            .out
            .module
            .element(self.current, shared, &[zero, index]);
        let lane = self.masked(flat, LANE_BITS);
        let lowest = self.compare(Predicate::Eq, lane, read.unwrap_or(zero));
        self.guarded(Some(lowest), |attempt| {
            attempt.out.module.store(attempt.current, pointer, value);
        });
        self.group_wait(WAIT | SHARED_FENCE);
        let read = self.out.module.load(self.current, pointer, false);
        self.write_scalars(op, read);
        Ok(())
    }
}
