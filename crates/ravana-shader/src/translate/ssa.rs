//! Registers as SSA values, built while a program is lowered: each block
//! keeps the last value written to each register, and a read in a block
//! without one asks the blocks before it, placing phis where they meet.
//! The construction is Braun et al.'s ("Simple and Efficient Construction
//! of Static Single Assignment Form", 2013): blocks are sealed once all
//! their predecessors are known, and phis that turn out to choose between
//! one value only are replaced by it. A sealed block with several
//! predecessors asks them first and needs no phi when they agree; one that a
//! read reaches again meanwhile, round a loop, gets its phi then, as in the
//! paper. A register read before any write holds zero, as DXIL may not read
//! undefined values.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

use crate::dxil::{Block, Module, Type, Value};

/// A hasher for the small numbers and handles the tables here are keyed by:
/// a rotation, an exclusive or and a multiplication a word, then a rotation
/// bringing the product's well-mixed high bits low, where the tables pick
/// their slots; far quicker than the default, whose defence against chosen
/// keys these tables do not need.
#[derive(Debug, Clone, Copy, Default)]
struct Mixer(u64);

impl Hasher for Mixer {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(u64::from(byte));
        }
    }

    fn write_u8(&mut self, value: u8) {
        self.write_u64(u64::from(value));
    }

    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x517C_C1B7_2722_0A95);
    }

    fn write_usize(&mut self, value: usize) {
        self.write_u64(u64::try_from(value).unwrap_or(u64::MAX));
    }

    fn write_isize(&mut self, value: isize) {
        self.write_u64(u64::try_from(value.unsigned_abs()).unwrap_or(u64::MAX));
    }

    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
}

/// A map keyed through [`Mixer`].
type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<Mixer>>;

/// A set keyed through [`Mixer`].
type FastSet<K> = HashSet<K, BuildHasherDefault<Mixer>>;

/// A tracked register, by its index among them.
pub(crate) type Variable = usize;

/// The SSA state of a program being lowered.
#[derive(Debug, Default)]
pub(crate) struct Ssa {
    /// The type of each variable.
    types: Vec<Type>,
    /// Per block, the last value written to each variable.
    current: Vec<FastMap<Variable, Value>>,
    /// Per block, the blocks that come to it.
    predecessors: Vec<Vec<Block>>,
    /// Per block, whether all its predecessors are known.
    sealed: Vec<bool>,
    /// Per block, the phis made while it was not sealed.
    incomplete: Vec<Vec<(Variable, Value)>>,
    /// The block of each phi.
    phi_blocks: FastMap<Value, Block>,
    /// The variable of each phi.
    phi_variables: FastMap<Value, Variable>,
    /// The phis that read each phi.
    users: FastMap<Value, Vec<Value>>,
    /// Phis replaced by the one value they choose.
    replaced: FastMap<Value, Value>,
    /// The blocks, by index, and variables whose values are being asked of
    /// the blocks' predecessors.
    asking: FastSet<(usize, Variable)>,
}

impl Ssa {
    /// The state for variables of `types`.
    pub(crate) fn new(types: Vec<Type>) -> Self {
        Self {
            types,
            ..Self::default()
        }
    }

    /// A new variable of type `ty`.
    pub(crate) fn variable(&mut self, ty: Type) -> Variable {
        self.types.push(ty);
        self.types.len() - 1
    }

    /// Makes room for `block`.
    fn reach(&mut self, block: Block) -> usize {
        let at = block_index(block);
        if self.current.len() <= at {
            self.current.resize_with(at + 1, FastMap::default);
            self.predecessors.resize_with(at + 1, Vec::new);
            self.sealed.resize(at + 1, false);
            self.incomplete.resize_with(at + 1, Vec::new);
        }
        at
    }

    /// Records that control goes from `from` to `to`.
    pub(crate) fn connect(&mut self, from: Block, to: Block) {
        let at = self.reach(to);
        self.reach(from);
        self.predecessors[at].push(from);
    }

    /// Records `value` as `variable`'s value at the end of `block` so far.
    pub(crate) fn write(&mut self, block: Block, variable: Variable, value: Value) {
        let at = self.reach(block);
        self.current[at].insert(variable, value);
    }

    /// The value a phi stands for now.
    pub(crate) fn resolve(&self, mut value: Value) -> Value {
        while let Some(&next) = self.replaced.get(&value) {
            value = next;
        }
        value
    }

    /// A new phi for `variable` at the start of `block`.
    fn new_phi(&mut self, module: &mut Module, block: Block, variable: Variable) -> Value {
        let phi = module.phi(block, self.types[variable]);
        self.phi_blocks.insert(phi, block);
        self.phi_variables.insert(phi, variable);
        phi
    }

    /// The value of `variable` at the end of `block` so far.
    pub(crate) fn read(&mut self, module: &mut Module, block: Block, variable: Variable) -> Value {
        let mut passed = Vec::new();
        let mut at = block;
        let value = loop {
            let index = self.reach(at);
            if let Some(&value) = self.current[index].get(&variable) {
                break self.resolve(value);
            }
            let sealed = self.sealed[index];
            if !sealed || self.asking.contains(&(index, variable)) {
                let phi = self.new_phi(module, at, variable);
                if !sealed {
                    self.incomplete[index].push((variable, phi));
                }
                self.current[index].insert(variable, phi);
                break phi;
            }
            match self.predecessors[index].as_slice() {
                [] => {
                    let zero = module.null(self.types[variable]);
                    self.current[index].insert(variable, zero);
                    break zero;
                }
                &[single] => {
                    passed.push(at);
                    at = single;
                }
                _ => break self.merge(module, at, variable),
            }
        };
        let at = self.reach(at);
        self.current[at].insert(variable, value);
        for block in passed {
            let index = self.reach(block);
            self.current[index].insert(variable, value);
        }
        value
    }

    /// The value of `variable` at the start of sealed `block`, which has
    /// several predecessors: theirs when they agree, else a phi choosing
    /// between them. A read reaching the block again while its predecessors
    /// are asked puts a phi there, which then takes their values.
    fn merge(&mut self, module: &mut Module, block: Block, variable: Variable) -> Value {
        let at = self.reach(block);
        self.asking.insert((at, variable));
        let incoming = self.ask_predecessors(module, at, variable);
        self.asking.remove(&(at, variable));
        if let Some(&placed) = self.current[at].get(&variable) {
            self.add_incoming(module, placed, &incoming);
            return self.remove_trivial(module, placed);
        }
        let mut values = incoming.iter().map(|&(value, _)| self.resolve(value));
        let first = values.next();
        if let Some(first) = first
            && values.all(|value| value == first)
        {
            return first;
        }
        let phi = self.new_phi(module, block, variable);
        self.add_incoming(module, phi, &incoming);
        phi
    }

    /// The value of `variable` at the end of each predecessor of the block
    /// at index `at`, with the predecessor.
    fn ask_predecessors(
        &mut self,
        module: &mut Module,
        at: usize,
        variable: Variable,
    ) -> Vec<(Value, Block)> {
        let count = self.predecessors[at].len();
        let mut incoming = Vec::with_capacity(count);
        for position in 0..count {
            let predecessor = self.predecessors[at][position];
            incoming.push((self.read(module, predecessor, variable), predecessor));
        }
        incoming
    }

    /// Gives `phi` the values `incoming` from their blocks, noting the phis
    /// among them as read by it.
    fn add_incoming(&mut self, module: &mut Module, phi: Value, incoming: &[(Value, Block)]) {
        for &(value, predecessor) in incoming {
            module.incoming(phi, value, predecessor);
            if self.phi_blocks.contains_key(&value) {
                self.users.entry(value).or_default().push(phi);
            }
        }
    }

    /// Gives `phi` the value of its variable from each predecessor of its
    /// block; the phi, or the value it turned out to stand for.
    fn add_operands(&mut self, module: &mut Module, phi: Value) -> Value {
        let block = self.phi_blocks[&phi];
        let variable = self.phi_variables[&phi];
        let at = self.reach(block);
        let incoming = self.ask_predecessors(module, at, variable);
        self.add_incoming(module, phi, &incoming);
        self.remove_trivial(module, phi)
    }

    /// Replaces `phi` by the one value it chooses, if it chooses one; the
    /// phi, or that value.
    fn remove_trivial(&mut self, module: &mut Module, phi: Value) -> Value {
        let mut same = None;
        for &(operand, _) in module.incoming_values(phi) {
            let operand = self.resolve(operand);
            if Some(operand) == same || operand == phi {
                continue;
            }
            if same.is_some() {
                return phi;
            }
            same = Some(operand);
        }
        let variable = self.phi_variables[&phi];
        let same = same.unwrap_or_else(|| module.null(self.types[variable]));
        self.replaced.insert(phi, same);
        module.remove(self.phi_blocks[&phi], phi);
        for user in self.users.remove(&phi).unwrap_or_default() {
            if user != phi && !self.replaced.contains_key(&user) {
                self.remove_trivial(module, user);
            }
        }
        same
    }

    /// Marks `block`'s predecessors as all known, completing its phis.
    pub(crate) fn seal(&mut self, module: &mut Module, block: Block) {
        let at = self.reach(block);
        if self.sealed[at] {
            return;
        }
        for (_, phi) in std::mem::take(&mut self.incomplete[at]) {
            self.add_operands(module, phi);
        }
        self.sealed[at] = true;
    }

    /// Replaces the module's uses of removed phis by their values.
    pub(crate) fn finish(&self, module: &mut Module) {
        module.substitute(&self.replaced);
    }
}

/// The index of `block` among the module's blocks.
fn block_index(block: Block) -> usize {
    block.0 as usize
}

#[cfg(test)]
mod tests {
    use super::Ssa;
    use crate::dxil::{Binary, Module};

    /// A value written on both sides of a diamond meets in a phi; one
    /// written before it reaches the join unchanged.
    #[test]
    fn places_phis_at_joins() {
        let mut module = Module::new();
        let int = module.int(32);
        let mut ssa = Ssa::new(vec![int, int]);
        let [entry, left, right, join] = [(); 4].map(|()| module.block());
        ssa.seal(&mut module, entry);
        let one = module.i32(1);
        ssa.write(entry, 0, one);
        ssa.write(entry, 1, one);
        for side in [left, right] {
            ssa.connect(entry, side);
            ssa.seal(&mut module, side);
        }
        let first = ssa.read(&mut module, left, 0);
        let doubled = module.binary(left, Binary::Add, first, first);
        ssa.write(left, 0, doubled);
        ssa.connect(left, join);
        ssa.connect(right, join);
        ssa.seal(&mut module, join);
        let joined = ssa.read(&mut module, join, 0);
        assert_eq!(module.incoming_values(joined).len(), 2);
        assert_eq!(ssa.read(&mut module, join, 1), one);
    }

    /// A loop that never changes a value needs no phi for it.
    #[test]
    fn drops_trivial_phis() {
        let mut module = Module::new();
        let int = module.int(32);
        let mut ssa = Ssa::new(vec![int]);
        let [entry, header, body] = [(); 3].map(|()| module.block());
        ssa.seal(&mut module, entry);
        let seven = module.i32(7);
        ssa.write(entry, 0, seven);
        ssa.connect(entry, header);
        let observed = ssa.read(&mut module, header, 0);
        ssa.connect(header, body);
        ssa.seal(&mut module, body);
        ssa.connect(body, header);
        ssa.seal(&mut module, header);
        ssa.finish(&mut module);
        assert_eq!(ssa.resolve(observed), seven);
    }
}
