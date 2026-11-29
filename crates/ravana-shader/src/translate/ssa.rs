//! Registers as SSA values, built while a program is lowered: each block
//! keeps the last value written to each register, and a read in a block
//! without one asks the blocks before it, placing phis where they meet.
//! The construction is Braun et al.'s ("Simple and Efficient Construction
//! of Static Single Assignment Form", 2013): blocks are sealed once all
//! their predecessors are known, and phis that turn out to choose between
//! one value only are replaced by it. A register read before any write
//! holds zero, as DXIL may not read undefined values.

use std::collections::HashMap;

use crate::dxil::{Block, Module, Type, Value};

/// A tracked register, by its index among them.
pub(crate) type Variable = usize;

/// The SSA state of a program being lowered.
#[derive(Debug, Default)]
pub(crate) struct Ssa {
    /// The type of each variable.
    types: Vec<Type>,
    /// Per block, the last value written to each variable.
    current: Vec<HashMap<Variable, Value>>,
    /// Per block, the blocks that come to it.
    predecessors: Vec<Vec<Block>>,
    /// Per block, whether all its predecessors are known.
    sealed: Vec<bool>,
    /// Per block, the phis made while it was not sealed.
    incomplete: Vec<Vec<(Variable, Value)>>,
    /// The block of each phi.
    phi_blocks: HashMap<Value, Block>,
    /// The variable of each phi.
    phi_variables: HashMap<Value, Variable>,
    /// The phis that read each phi.
    users: HashMap<Value, Vec<Value>>,
    /// Phis replaced by the one value they choose.
    replaced: HashMap<Value, Value>,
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
            self.current.resize_with(at + 1, HashMap::new);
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
            if !self.sealed[index] {
                let phi = self.new_phi(module, at, variable);
                self.incomplete[index].push((variable, phi));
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
                _ => {
                    let phi = self.new_phi(module, at, variable);
                    self.current[index].insert(variable, phi);
                    break self.add_operands(module, phi);
                }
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

    /// Gives `phi` the value of its variable from each predecessor of its
    /// block; the phi, or the value it turned out to stand for.
    fn add_operands(&mut self, module: &mut Module, phi: Value) -> Value {
        let block = self.phi_blocks[&phi];
        let variable = self.phi_variables[&phi];
        let at = self.reach(block);
        for predecessor in self.predecessors[at].clone() {
            let value = self.read(module, predecessor, variable);
            module.incoming(phi, value, predecessor);
            if self.phi_blocks.contains_key(&value) {
                self.users.entry(value).or_default().push(phi);
            }
        }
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
