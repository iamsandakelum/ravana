//! Each stage's context: the 64 dwords its program reads from its `b0`.
//! The first 32 are user data, the values the console's driver would load
//! into the program's user registers; a recipe made once per program from
//! where its root parameters arrive fills them at every draw or dispatch
//! from the list's root arguments. The other 32 are the program's tail:
//! the directory's heap index at 32, its code's address at 34 and 35, and
//! from 36 the sampler heap indices of the samplers it builds from
//! constants.

use std::sync::{Arc, OnceLock};

use ravana_shader::native::{RootKind, RootParameter};
use ravana_shader::translate::StaticSampler;

use crate::pipeline::root::ConsoleRoot;

/// The user-data dwords a context starts with.
pub(crate) const USER_DWORDS: usize = 32;

/// The dwords of a whole context.
pub(crate) const CONTEXT_DWORDS: usize = 64;

/// The tail's dword of the code address's low half (context dword 34).
const CODE: usize = 2;

/// The tail's dword of the first static sampler (context dword 36).
const SAMPLERS: usize = 4;

/// The most static samplers a context holds.
pub(crate) const SAMPLER_SLOTS: usize = 28;

/// The most operations a recipe has.
const MOST_OPS: usize = 32;

/// One step of a recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    /// `count` root constants of parameter `slot` from its dword `offset`
    /// to user data from `user`.
    Constants {
        /// The first user-data dword.
        user: u8,
        /// The root parameter.
        slot: u8,
        /// The first constant of the parameter.
        offset: u8,
        /// How many.
        count: u8,
    },
    /// The 64-bit address root view `slot` holds, to user data `user` and
    /// `user + 1`.
    Address {
        /// The first user-data dword.
        user: u8,
        /// The root parameter.
        slot: u8,
    },
    /// The low half of descriptor table `slot`'s start. Every range of a
    /// table names the same user-data dword, and the program adds each
    /// range's offset itself.
    Table {
        /// The user-data dword.
        user: u8,
        /// The root parameter.
        slot: u8,
    },
    /// The low half of the bound resource heap's start.
    ViewHeap {
        /// The user-data dword.
        user: u8,
    },
    /// The low half of the bound sampler heap's start.
    SamplerHeap {
        /// The user-data dword.
        user: u8,
    },
}

/// What a recipe reads at a draw or dispatch: the list's root arguments
/// for the pipeline's bind point.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RootInputs<'a> {
    /// The console root signature bound.
    pub(crate) root: &'a ConsoleRoot,
    /// Each parameter's table start or view address.
    pub(crate) arguments: &'a [u64; 64],
    /// The pool of root constants, each parameter's at its base.
    pub(crate) constants: &'a [u32; 64],
    /// The bound resource heap's start.
    pub(crate) view_heap: u64,
    /// The bound sampler heap's start.
    pub(crate) sampler_heap: u64,
}

/// What one root parameter of a program's layout needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Need {
    /// A step of the recipe.
    Step(Op),
    /// Nothing: its values come another way.
    Nothing,
    /// It cannot be placed, or is of a kind not known.
    Unplaced,
}

/// How a program's user data is filled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Recipe {
    /// The steps.
    ops: Vec<Op>,
}

impl Recipe {
    /// The recipe of a program whose root parameters arrive as `layout`,
    /// and the parameters it leaves out because they cannot be placed or
    /// are of a kind not known. A layout lists every range of a table, each
    /// naming the table's one user-data dword; they make one step.
    pub(crate) fn of(layout: &[RootParameter]) -> (Self, Vec<RootParameter>) {
        let mut ops = Vec::new();
        let mut skipped = Vec::new();
        for &parameter in layout {
            match Self::need(parameter) {
                Need::Step(op) if ops.contains(&op) => {}
                Need::Step(op) if ops.len() < MOST_OPS => ops.push(op),
                Need::Nothing => {}
                Need::Step(_) | Need::Unplaced => skipped.push(parameter),
            }
        }
        (Self { ops }, skipped)
    }

    /// What `parameter` needs.
    fn need(parameter: RootParameter) -> Need {
        Self::op(parameter).unwrap_or(Need::Unplaced)
    }

    /// What `parameter` needs, `None` when it cannot be placed.
    fn op(parameter: RootParameter) -> Option<Need> {
        let user = parameter.user_data;
        let fits = |dwords: u32| {
            u32::from(user)
                .checked_add(dwords)
                .is_some_and(|end| end <= u32::try_from(USER_DWORDS).unwrap_or(0))
        };
        let slot = parameter.slot;
        match parameter.kind {
            RootKind::Constants => {
                let count = u8::try_from(parameter.dwords).ok()?;
                let offset = u8::try_from(parameter.table_offset).ok()?;
                fits(parameter.dwords).then_some(Need::Step(Op::Constants {
                    user,
                    slot,
                    offset,
                    count,
                }))
            }
            RootKind::Descriptor => fits(2).then_some(Need::Step(Op::Address { user, slot })),
            RootKind::Table => fits(1).then_some(Need::Step(Op::Table { user, slot })),
            RootKind::ResourceHeap => fits(1).then_some(Need::Step(Op::ViewHeap { user })),
            RootKind::SamplerHeap => fits(1).then_some(Need::Step(Op::SamplerHeap { user })),
            RootKind::StaticSampler => Some(Need::Nothing),
            RootKind::Other(_) => None,
        }
    }

    /// Its steps.
    #[cfg(test)]
    pub(crate) fn ops(&self) -> &[Op] {
        &self.ops
    }

    /// Fills `user` from `inputs`. Dwords no step writes are left as they
    /// are, zero in a fresh context.
    pub(crate) fn run(&self, inputs: &RootInputs<'_>, user: &mut [u32; USER_DWORDS]) {
        let argument = |slot: u8| {
            inputs
                .arguments
                .get(usize::from(slot))
                .copied()
                .unwrap_or(0)
        };
        for &op in &self.ops {
            match op {
                Op::Constants {
                    user: at,
                    slot,
                    offset,
                    count,
                } => {
                    let base = inputs
                        .root
                        .param(slot)
                        .map_or(0, |param| usize::from(param.constant_base));
                    let start = base + usize::from(offset);
                    let at = usize::from(at);
                    for index in 0..usize::from(count) {
                        if let (Some(slot), Some(&value)) = (
                            user.get_mut(at + index),
                            inputs.constants.get(start + index),
                        ) {
                            *slot = value;
                        }
                    }
                }
                Op::Address { user: at, slot } => {
                    let address = argument(slot);
                    put(user, at, low(address));
                    put(user, at + 1, high(address));
                }
                Op::Table { user: at, slot } => put(user, at, low(argument(slot))),
                Op::ViewHeap { user: at } => put(user, at, low(inputs.view_heap)),
                Op::SamplerHeap { user: at } => put(user, at, low(inputs.sampler_heap)),
            }
        }
    }
}

/// Writes `value` to `user[at]`, if there is such a dword.
fn put(user: &mut [u32; USER_DWORDS], at: u8, value: u32) {
    if let Some(slot) = user.get_mut(usize::from(at)) {
        *slot = value;
    }
}

/// The low half of `value`.
const fn low(value: u64) -> u32 {
    (value & 0xFFFF_FFFF) as u32
}

/// The high half of `value`.
const fn high(value: u64) -> u32 {
    (value >> 32) as u32
}

/// The program tail of a program building `samplers` from constants, each
/// at the sampler heap index `index` gives; the code address stays zero
/// until the context is made.
pub(crate) fn tail(
    samplers: &[StaticSampler],
    index: impl Fn(&StaticSampler) -> u32,
) -> [u32; CONTEXT_DWORDS - USER_DWORDS] {
    let mut tail = [0; CONTEXT_DWORDS - USER_DWORDS];
    tail[0] = crate::views::DIRECTORY_VIEW;
    for (slot, sampler) in tail
        .iter_mut()
        .skip(SAMPLERS)
        .zip(samplers.iter().take(SAMPLER_SLOTS))
    {
        *slot = index(sampler);
    }
    tail
}

/// What a draw or dispatch needs of one stage of a pipeline.
#[derive(Debug, Clone)]
pub(crate) struct StageInfo {
    /// The root parameter its context binds to.
    pub(crate) parameter: u32,
    /// How its user data is filled.
    pub(crate) recipe: Recipe,
    /// Its program tail, the code address left zero.
    pub(crate) tail: [u32; CONTEXT_DWORDS - USER_DWORDS],
    /// Whether its program reads its own code's address.
    pub(crate) reads_code: bool,
    /// Its native code, which must sit in title memory where the context's
    /// code address points when `reads_code`; empty otherwise.
    pub(crate) code: Arc<[u8]>,
    /// The title address of the copy of its code, once made; zero when it
    /// could not be.
    pub(crate) code_address: OnceLock<u64>,
    /// The digest of its program's container, which names the program in
    /// traces and the translation cache.
    pub(crate) digest: [u8; 16],
    /// Where its root parameters arrive, for traces of what it reads.
    pub(crate) layout: Arc<[RootParameter]>,
}

impl StageInfo {
    /// A stage bound at `parameter` whose program reads no root arguments,
    /// no samplers and not its code, for tests.
    #[cfg(test)]
    pub(crate) fn plain(parameter: u32) -> Self {
        Self {
            parameter,
            recipe: Recipe::default(),
            tail: tail(&[], |_| 0),
            reads_code: false,
            code: Arc::from(Vec::new()),
            code_address: OnceLock::new(),
            digest: [0; 16],
            layout: Arc::from(Vec::new()),
        }
    }

    /// The title address its context names for its code: a copy of the
    /// code made the first time when its program reads it, else zero;
    /// `None` when the copy cannot be made.
    pub(crate) fn code_address(&self) -> Option<u64> {
        if !self.reads_code {
            return Some(0);
        }
        let address = *self
            .code_address
            .get_or_init(|| crate::own::copy(&self.code, 256).unwrap_or(0));
        (address != 0).then_some(address)
    }

    /// The stage's context for a draw or dispatch: the recipe run on
    /// `inputs`, then the tail with `code_address`, the address of a copy
    /// of [`StageInfo::code`] in title memory.
    pub(crate) fn context(
        &self,
        inputs: &RootInputs<'_>,
        code_address: u64,
    ) -> [u32; CONTEXT_DWORDS] {
        let mut user = [0; USER_DWORDS];
        self.recipe.run(inputs, &mut user);
        let mut context = [0; CONTEXT_DWORDS];
        context[..USER_DWORDS].copy_from_slice(&user);
        context[USER_DWORDS..].copy_from_slice(&self.tail);
        if self.reads_code {
            context[USER_DWORDS + CODE] = low(code_address);
            context[USER_DWORDS + CODE + 1] = high(code_address);
        }
        context
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{Arc, OnceLock};

    use ravana_shader::native::{RootKind, RootParameter};
    use ravana_shader::translate::StaticSampler;

    use super::{Op, Recipe, RootInputs, StageInfo, tail};
    use crate::pipeline::root::ConsoleRoot;
    use crate::signature::MAGIC;

    /// A root parameter of `kind` at user data `user`, from slot `slot`.
    fn parameter(kind: RootKind, user: u8, slot: u8, dwords: u32, offset: u32) -> RootParameter {
        RootParameter {
            kind,
            table_offset: offset,
            dwords,
            base_register: 0,
            user_data: user,
            slot,
        }
    }

    /// A console root signature: a table, then four constants, then a
    /// root constant buffer view, then two constants.
    pub(crate) fn console_root() -> ConsoleRoot {
        let words: Vec<u32> = [
            vec![MAGIC, 2, 0, 4, 0],
            vec![0, 0, 0, 0, 0],
            vec![1, 0, 0, 0, 4],
            vec![2, 0, 0, 0, 0],
            vec![1, 0, 1, 0, 2],
        ]
        .concat();
        let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        ConsoleRoot::parse(&bytes).unwrap()
    }

    /// Every kind of root parameter fills its user data from the root
    /// arguments; those that cannot be placed are left out.
    #[test]
    fn recipes_from_layouts() {
        let layout = [
            parameter(RootKind::Table, 0, 0, 1, 0),
            parameter(RootKind::Table, 0, 0, 1, 8),
            parameter(RootKind::Table, 0, 0, 1, 16),
            parameter(RootKind::Constants, 1, 1, 2, 1),
            parameter(RootKind::Descriptor, 3, 2, 2, 0),
            parameter(RootKind::Constants, 5, 3, 2, 0),
            parameter(RootKind::ResourceHeap, 7, 0, 1, 0),
            parameter(RootKind::SamplerHeap, 8, 0, 1, 0),
            parameter(RootKind::StaticSampler, 9, 0, 0, 0),
            parameter(RootKind::Descriptor, 31, 2, 2, 0),
            parameter(RootKind::Other(9), 10, 0, 1, 0),
        ];
        let (recipe, skipped) = Recipe::of(&layout);
        assert_eq!(recipe.ops().len(), 6);
        assert_eq!(skipped.len(), 2);
        assert_eq!(recipe.ops()[0], Op::Table { user: 0, slot: 0 });
        let root = console_root();
        let mut arguments = [0_u64; 64];
        arguments[0] = 0x1_2345_0000;
        arguments[2] = 0xAB_CDEF_0123;
        let mut constants = [0_u32; 64];
        for (index, value) in constants.iter_mut().enumerate() {
            *value = 100 + u32::try_from(index).unwrap();
        }
        let inputs = RootInputs {
            root: &root,
            arguments: &arguments,
            constants: &constants,
            view_heap: 0x7_0000_1000,
            sampler_heap: 0x7_0000_2000,
        };
        let mut user = [0; 32];
        recipe.run(&inputs, &mut user);
        assert_eq!(user[0], 0x2345_0000);
        assert_eq!(&user[1..3], &[101, 102]);
        assert_eq!(&user[3..5], &[0xCDEF_0123, 0xAB]);
        assert_eq!(&user[5..7], &[104, 105]);
        assert_eq!(&user[7..9], &[0x1000, 0x2000]);
        assert_eq!(user[9], 0);
    }

    /// The tail holds the directory, the code address and the samplers'
    /// heap indices where translated programs read them.
    #[test]
    fn context_layout_matches_contract() {
        let samplers = [
            StaticSampler {
                words: [1, 2, 3, 4],
                compare: false,
            },
            StaticSampler {
                words: [5, 6, 7, 8],
                compare: true,
            },
        ];
        let tail = tail(&samplers, |sampler| 10 + u32::from(sampler.compare));
        let stage = StageInfo {
            parameter: 1,
            recipe: Recipe::default(),
            tail,
            reads_code: true,
            code: Arc::from(vec![0_u8; 8]),
            code_address: OnceLock::new(),
            digest: [0; 16],
            layout: Arc::from(Vec::new()),
        };
        let root = console_root();
        let inputs = RootInputs {
            root: &root,
            arguments: &[0; 64],
            constants: &[0; 64],
            view_heap: 0,
            sampler_heap: 0,
        };
        let context = stage.context(&inputs, 0x1_2000_0040);
        assert_eq!(context[32], 1);
        assert_eq!(context[33], 0);
        assert_eq!((context[34], context[35]), (0x2000_0040, 1));
        assert_eq!((context[36], context[37], context[38]), (10, 11, 0));
        let quiet = StageInfo {
            reads_code: false,
            ..stage
        };
        assert_eq!(quiet.context(&inputs, 0x1_2000_0040)[34], 0);
    }
}
