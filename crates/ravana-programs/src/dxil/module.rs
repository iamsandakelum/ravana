//! A DXIL module being built: types, constants, global variables, function
//! declarations, the entry function's body and metadata. Values stay
//! symbolic until the module is written, when they are numbered the way
//! LLVM 3.7 reads them. Instructions whose values can be known are folded
//! as they are added.

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;

/// A type of the module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Type(pub(crate) u32);

/// How a type is made.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum TypeDef {
    /// No value.
    Void,
    /// A 16-bit float.
    Half,
    /// A 32-bit float.
    Float,
    /// A 64-bit float.
    Double,
    /// An integer of so many bits.
    Int(u32),
    /// A pointer to a type in an address space.
    Pointer(Type, u32),
    /// So many elements of a type.
    Array(u64, Type),
    /// Fields, under a name or none.
    Struct(Option<String>, Vec<Type>),
    /// A function's result and parameters.
    Function(Type, Vec<Type>),
}

/// A value instructions read: a global variable, a function, a constant or
/// an instruction's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Value {
    /// A global variable, by its index among them.
    Global(u32),
    /// A function, by its index among them.
    Function(u32),
    /// A constant, by its index among them.
    Constant(u32),
    /// An instruction's result, by its index among them.
    Instruction(u32),
}

/// A constant's contents.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Constant {
    /// An integer, sign-extended from its type's width.
    Int(i64),
    /// A float's bits.
    Float(u64),
    /// No particular value.
    Undef,
    /// All zero bits.
    Null,
    /// A struct or array of other constants.
    Aggregate(Vec<Value>),
    /// An array of integers or floats, by their bits.
    Data(Vec<u64>),
}

/// The attributes of a declared function, as DXIL operations take them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Attributes {
    /// None.
    None,
    /// `nounwind`.
    NoUnwind,
    /// `nounwind readnone`: depends on its arguments only.
    ReadNone,
    /// `nounwind readonly`: reads memory.
    ReadOnly,
    /// `noduplicate nounwind`: a barrier and the like.
    NoDuplicate,
}

/// A global variable.
#[derive(Debug, Clone)]
pub(crate) struct Global {
    /// Its name.
    pub(crate) name: String,
    /// The type it holds.
    pub(crate) ty: Type,
    /// The address space it lives in.
    pub(crate) space: u32,
    /// Its constant initializer, if it has one.
    pub(crate) initializer: Option<Value>,
    /// Whether it is read-only.
    pub(crate) constant: bool,
    /// Its type as a value: a pointer to `ty`.
    pub(crate) pointer: Type,
}

/// A function: a declaration, or the entry function with the body.
#[derive(Debug, Clone)]
pub(crate) struct Function {
    /// Its name.
    pub(crate) name: String,
    /// Its function type.
    pub(crate) ty: Type,
    /// Its type as a value: a pointer to `ty`.
    pub(crate) pointer: Type,
    /// Its attributes.
    pub(crate) attributes: Attributes,
    /// Whether it is the one with the body.
    pub(crate) defined: bool,
}

/// A two-operand arithmetic or logic operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Binary {
    /// Integer addition.
    Add,
    /// Integer subtraction.
    Sub,
    /// Integer multiplication.
    Mul,
    /// Unsigned division.
    UDiv,
    /// Signed division.
    SDiv,
    /// Unsigned remainder.
    URem,
    /// Signed remainder.
    SRem,
    /// Shift left.
    Shl,
    /// Logical shift right.
    LShr,
    /// Arithmetic shift right.
    AShr,
    /// Bitwise and.
    And,
    /// Bitwise or.
    Or,
    /// Bitwise exclusive or.
    Xor,
    /// Float addition.
    FAdd,
    /// Float subtraction.
    FSub,
    /// Float multiplication.
    FMul,
    /// Float division.
    FDiv,
    /// Float remainder.
    FRem,
}

impl Binary {
    /// The operation's code in bitcode, shared by integer and float forms.
    pub(crate) const fn code(self) -> u64 {
        match self {
            Self::Add | Self::FAdd => 0,
            Self::Sub | Self::FSub => 1,
            Self::Mul | Self::FMul => 2,
            Self::UDiv => 3,
            Self::SDiv | Self::FDiv => 4,
            Self::URem => 5,
            Self::SRem | Self::FRem => 6,
            Self::Shl => 7,
            Self::LShr => 8,
            Self::AShr => 9,
            Self::And => 10,
            Self::Or => 11,
            Self::Xor => 12,
        }
    }
}

/// A conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cast {
    /// To a narrower integer.
    Trunc = 0,
    /// To a wider integer, zero-filled.
    ZExt = 1,
    /// To a wider integer, sign-filled.
    SExt = 2,
    /// Float to unsigned integer.
    FpToUi = 3,
    /// Float to signed integer.
    FpToSi = 4,
    /// Unsigned integer to float.
    UiToFp = 5,
    /// Signed integer to float.
    SiToFp = 6,
    /// To a narrower float.
    FpTrunc = 7,
    /// To a wider float.
    FpExt = 8,
    /// The same bits as another type.
    Bitcast = 11,
}

/// A comparison's predicate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Predicate {
    /// Floats: ordered and equal.
    Oeq = 1,
    /// Floats: ordered and greater.
    Ogt = 2,
    /// Floats: ordered and greater or equal.
    Oge = 3,
    /// Floats: ordered and less.
    Olt = 4,
    /// Floats: ordered and less or equal.
    Ole = 5,
    /// Floats: ordered and not equal.
    One = 6,
    /// Floats: neither is NaN.
    Ord = 7,
    /// Floats: either is NaN.
    Uno = 8,
    /// Floats: unordered or equal.
    Ueq = 9,
    /// Floats: unordered or greater.
    Ugt = 10,
    /// Floats: unordered or greater or equal.
    Uge = 11,
    /// Floats: unordered or less.
    Ult = 12,
    /// Floats: unordered or less or equal.
    Ule = 13,
    /// Floats: unordered or not equal.
    Une = 14,
    /// Integers: equal.
    Eq = 32,
    /// Integers: not equal.
    Ne = 33,
    /// Integers: unsigned greater.
    UGt = 34,
    /// Integers: unsigned greater or equal.
    UGe = 35,
    /// Integers: unsigned less.
    ULt = 36,
    /// Integers: unsigned less or equal.
    ULe = 37,
    /// Integers: signed greater.
    SGt = 38,
    /// Integers: signed greater or equal.
    SGe = 39,
    /// Integers: signed less.
    SLt = 40,
    /// Integers: signed less or equal.
    SLe = 41,
}

/// An atomic read-modify-write operation, of those DXIL takes on the
/// memory a thread group shares: LLVM's subtraction and not-and are not,
/// and a card given a subtraction removes itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Atomic {
    /// Exchange.
    Exchange = 0,
    /// Addition.
    Add = 1,
    /// Bitwise and.
    And = 3,
    /// Bitwise or.
    Or = 5,
    /// Bitwise exclusive or.
    Xor = 6,
    /// Signed maximum.
    Max = 7,
    /// Signed minimum.
    Min = 8,
    /// Unsigned maximum.
    UMax = 9,
    /// Unsigned minimum.
    UMin = 10,
}

/// What an instruction does.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Op {
    /// Arithmetic or logic on two operands.
    Binary(Binary, Value, Value),
    /// A conversion to the instruction's type.
    Cast(Cast, Value),
    /// A comparison.
    Compare(Predicate, Value, Value),
    /// The second operand when the first holds, else the third.
    Select(Value, Value, Value),
    /// The value from whichever block came before.
    Phi(Vec<(Value, Block)>),
    /// A call of a function with arguments.
    Call(Value, Vec<Value>),
    /// A load through a pointer; volatile when set.
    Load(Value, bool),
    /// A store of the second operand through the first.
    Store(Value, Value),
    /// An element's address: the pointer's element type, the pointer, the
    /// indices.
    Element(Type, Value, Vec<Value>),
    /// A field of an aggregate.
    Extract(Value, u32),
    /// An atomic operation through a pointer.
    Atomic(Atomic, Value, Value),
    /// An atomic compare and exchange: pointer, expected, new.
    CompareExchange(Value, Value, Value),
    /// Stack memory for a type; the count, the `i32` constant one.
    Alloca(Type, Value),
}

impl Op {
    /// Passes every value operand through `map`.
    pub(super) fn operands_mut(&mut self, map: &impl Fn(Value) -> Value) {
        match self {
            Self::Binary(_, a, b)
            | Self::Compare(_, a, b)
            | Self::Store(a, b)
            | Self::Atomic(_, a, b) => {
                *a = map(*a);
                *b = map(*b);
            }
            Self::Cast(_, value) | Self::Load(value, _) | Self::Extract(value, _) => {
                *value = map(*value);
            }
            Self::Select(a, b, c) | Self::CompareExchange(a, b, c) => {
                *a = map(*a);
                *b = map(*b);
                *c = map(*c);
            }
            Self::Phi(incoming) => {
                for (value, _) in incoming {
                    *value = map(*value);
                }
            }
            Self::Call(function, arguments) => {
                *function = map(*function);
                for argument in arguments {
                    *argument = map(*argument);
                }
            }
            Self::Element(_, pointer, indices) => {
                *pointer = map(*pointer);
                for index in indices {
                    *index = map(*index);
                }
            }
            Self::Alloca(..) => {}
        }
    }
}

/// An instruction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Instruction {
    /// The type of its result; void for none.
    pub(crate) ty: Type,
    /// What it does.
    pub(crate) op: Op,
}

/// A basic block of the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Block(pub(crate) u32);

/// How a block ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Terminator {
    /// The function returns.
    Return,
    /// Control goes to another block.
    Jump(Block),
    /// Control goes to the first block when the condition holds, else the
    /// second.
    Branch(Value, Block, Block),
    /// Control goes to the block of the case matching the value, else the
    /// default.
    Switch(Value, Block, Vec<(Value, Block)>),
    /// Control never gets here.
    Unreachable,
}

/// A block's contents.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BlockData {
    /// Its instructions, in order.
    pub(crate) instructions: Vec<u32>,
    /// How it ends.
    pub(crate) terminator: Option<Terminator>,
}

/// A metadata node, string or value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Metadata(pub(crate) u32);

/// What metadata holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MetadataDef {
    /// A string.
    String(String),
    /// A value.
    Value(Value),
    /// A tuple of other metadata, null where `None`.
    Node(Vec<Option<Metadata>>),
}

/// A module being built.
#[derive(Debug, Clone, Default)]
pub struct Module {
    /// Its types.
    pub(crate) types: Vec<TypeDef>,
    /// Each type's index, to share them.
    type_index: HashMap<TypeDef, Type>,
    /// Its constants and their types.
    pub(crate) constants: Vec<(Type, Constant)>,
    /// Each constant's index, to share them.
    constant_index: HashMap<(Type, Constant), Value>,
    /// Its global variables.
    pub(crate) globals: Vec<Global>,
    /// Its functions.
    pub(crate) functions: Vec<Function>,
    /// The body's instructions.
    pub(crate) instructions: Vec<Instruction>,
    /// The body's blocks; the first is the entry.
    pub(crate) blocks: Vec<BlockData>,
    /// Its metadata.
    pub(crate) metadata: Vec<MetadataDef>,
    /// Its named metadata.
    pub(crate) named: Vec<(String, Vec<Metadata>)>,
    /// The instructions the clean-up keeps apart: neither given the result
    /// of an alike one before them nor giving theirs to an alike one after.
    pub(crate) apart: HashSet<u32>,
    /// Whether blocks that only jump on to a later block are left out as
    /// the module is written, as empty latches are.
    pub fold_edges: bool,
    /// Whether empty latches are written as blocks of their own, where
    /// they are left out otherwise.
    pub keep_latches: bool,
    /// Whether a branch on a bit made by negating another branches on that
    /// other bit, its targets swapped, as the module is finished.
    pub plain_branches: bool,
}

impl Module {
    /// Makes each branch on a bit made by negating another, an exclusive
    /// or with true, branch on that other bit with its targets swapped, as
    /// often as the bit is negated.
    pub(crate) fn branch_on_plain_bits(&mut self) {
        for at in 0..self.blocks.len() {
            let Some(Terminator::Branch(mut condition, mut taken, mut other)) =
                self.blocks[at].terminator.clone()
            else {
                continue;
            };
            if taken == other {
                continue;
            }
            while let Some(inner) = self.negated_bit(condition) {
                condition = inner;
                std::mem::swap(&mut taken, &mut other);
            }
            self.blocks[at].terminator = Some(Terminator::Branch(condition, taken, other));
        }
    }

    /// The bit `value` negates, where it is an exclusive or of that bit
    /// with true, which a bit's constant holds as -1.
    fn negated_bit(&self, value: Value) -> Option<Value> {
        let Value::Instruction(at) = value else {
            return None;
        };
        let Op::Binary(Binary::Xor, first, second) = self.instructions.get(at as usize)?.op else {
            return None;
        };
        match (self.int_value(first), self.int_value(second)) {
            (_, Some(-1)) => Some(first),
            (Some(-1), _) => Some(second),
            _ => None,
        }
    }

    /// An empty module.
    pub fn new() -> Self {
        Self::default()
    }

    /// Keeps the instruction `at` apart through the clean-up: no alike
    /// instruction gives it its result, nor takes its own.
    pub fn keep_apart(&mut self, at: u32) {
        self.apart.insert(at);
    }

    /// The type `definition` makes.
    fn ty(&mut self, definition: TypeDef) -> Type {
        if let Some(&ty) = self.type_index.get(&definition) {
            return ty;
        }
        let ty = Type(index(self.types.len()));
        self.types.push(definition.clone());
        self.type_index.insert(definition, ty);
        ty
    }

    /// The void type.
    pub fn void(&mut self) -> Type {
        self.ty(TypeDef::Void)
    }

    /// The integer type of `bits` bits.
    pub fn int(&mut self, bits: u32) -> Type {
        self.ty(TypeDef::Int(bits))
    }

    /// The 16-bit float type.
    pub fn half(&mut self) -> Type {
        self.ty(TypeDef::Half)
    }

    /// The 32-bit float type.
    pub fn float(&mut self) -> Type {
        self.ty(TypeDef::Float)
    }

    /// The 64-bit float type.
    pub fn double(&mut self) -> Type {
        self.ty(TypeDef::Double)
    }

    /// The type of pointers to `to` in address `space`.
    pub fn pointer(&mut self, to: Type, space: u32) -> Type {
        self.ty(TypeDef::Pointer(to, space))
    }

    /// The type of `length` elements of `of`.
    pub fn array(&mut self, length: u64, of: Type) -> Type {
        self.ty(TypeDef::Array(length, of))
    }

    /// The struct type of `fields`, named `name` or anonymous.
    pub fn structure(&mut self, name: Option<&str>, fields: &[Type]) -> Type {
        self.ty(TypeDef::Struct(name.map(str::to_owned), fields.to_vec()))
    }

    /// The type of functions taking `parameters` and giving `result`.
    pub fn function_type(&mut self, result: Type, parameters: &[Type]) -> Type {
        self.ty(TypeDef::Function(result, parameters.to_vec()))
    }

    /// How `ty` is made.
    pub(crate) fn definition(&self, ty: Type) -> &TypeDef {
        &self.types[ty.0 as usize]
    }

    /// Whether `ty` is void.
    pub(crate) fn is_void(&self, ty: Type) -> bool {
        *self.definition(ty) == TypeDef::Void
    }

    /// The type `pointer` points to.
    ///
    /// # Panics
    ///
    /// Panics when `pointer` is not a pointer type, a bug in the caller.
    fn pointee(&self, pointer: Type) -> (Type, u32) {
        match self.definition(pointer) {
            &TypeDef::Pointer(to, space) => (to, space),
            other => unreachable!("not a pointer type: {other:?}"),
        }
    }

    /// The constant `contents` of type `ty`.
    pub(super) fn constant(&mut self, ty: Type, contents: Constant) -> Value {
        let key = (ty, contents);
        if let Some(&value) = self.constant_index.get(&key) {
            return value;
        }
        let value = Value::Constant(index(self.constants.len()));
        self.constants.push(key.clone());
        self.constant_index.insert(key, value);
        value
    }

    /// The integer `value` of type `ty`, cut to its width.
    pub fn int_constant(&mut self, ty: Type, value: i64) -> Value {
        let bits = match self.definition(ty) {
            &TypeDef::Int(bits) => bits,
            _ => 64,
        };
        let shift = 64 - bits.min(64);
        self.constant(ty, Constant::Int((value << shift) >> shift))
    }

    /// The `i1` constant `value`.
    pub fn bool(&mut self, value: bool) -> Value {
        let ty = self.int(1);
        self.int_constant(ty, i64::from(value))
    }

    /// The `i8` constant `value`.
    pub fn i8(&mut self, value: u8) -> Value {
        let ty = self.int(8);
        self.int_constant(ty, i64::from(value))
    }

    /// The `i32` constant `value`.
    pub fn i32(&mut self, value: u32) -> Value {
        let ty = self.int(32);
        self.int_constant(ty, i64::from(value))
    }

    /// The `i64` constant `value`.
    pub fn i64(&mut self, value: u64) -> Value {
        let ty = self.int(64);
        self.int_constant(ty, value.cast_signed())
    }

    /// The `float` constant of bits `bits`.
    pub fn f32(&mut self, bits: u32) -> Value {
        let ty = self.float();
        self.constant(ty, Constant::Float(u64::from(bits)))
    }

    /// The `half` constant of bits `bits`.
    pub fn f16(&mut self, bits: u16) -> Value {
        let ty = self.half();
        self.constant(ty, Constant::Float(u64::from(bits)))
    }

    /// The `double` constant of bits `bits`.
    pub fn f64(&mut self, bits: u64) -> Value {
        let ty = self.double();
        self.constant(ty, Constant::Float(bits))
    }

    /// An undefined value of type `ty`.
    pub fn undef(&mut self, ty: Type) -> Value {
        self.constant(ty, Constant::Undef)
    }

    /// The all-zero value of type `ty`, as the integer or float zero for
    /// those types.
    pub fn null(&mut self, ty: Type) -> Value {
        match self.definition(ty) {
            TypeDef::Int(_) => self.int_constant(ty, 0),
            TypeDef::Half | TypeDef::Float | TypeDef::Double => {
                self.constant(ty, Constant::Float(0))
            }
            _ => self.constant(ty, Constant::Null),
        }
    }

    /// The struct or array constant of type `ty` with `fields`, each a
    /// constant.
    pub fn aggregate(&mut self, ty: Type, fields: &[Value]) -> Value {
        self.constant(ty, Constant::Aggregate(fields.to_vec()))
    }

    /// The array constant of type `ty` with integer or float `elements`, by
    /// their bits.
    pub fn data(&mut self, ty: Type, elements: &[u64]) -> Value {
        self.constant(ty, Constant::Data(elements.to_vec()))
    }

    /// Makes the aggregate constant `constant` hold `fields` instead, so
    /// every use of it sees them.
    pub(crate) fn rewrite_aggregate(&mut self, constant: Value, fields: &[Value]) {
        let Value::Constant(at) = constant else {
            return;
        };
        let Some((ty, contents)) = self.constants.get_mut(at as usize) else {
            return;
        };
        let ty = *ty;
        let fields = Constant::Aggregate(fields.to_vec());
        let old = std::mem::replace(contents, fields.clone());
        if self.constant_index.get(&(ty, old.clone())) == Some(&constant) {
            self.constant_index.remove(&(ty, old));
        }
        self.constant_index.entry((ty, fields)).or_insert(constant);
    }

    /// The integer a constant holds, if `value` is an integer constant.
    pub fn int_value(&self, value: Value) -> Option<i64> {
        match value {
            Value::Constant(index) => match self.constants.get(index as usize) {
                Some((_, Constant::Int(value))) => Some(*value),
                _ => None,
            },
            _ => None,
        }
    }

    /// A global variable `name` of type `ty` in address `space`, constant
    /// with `initializer` when it has one.
    pub fn global(
        &mut self,
        name: &str,
        ty: Type,
        space: u32,
        initializer: Option<Value>,
    ) -> Value {
        let pointer = self.pointer(ty, space);
        let value = Value::Global(index(self.globals.len()));
        self.globals.push(Global {
            name: name.to_owned(),
            ty,
            space,
            initializer,
            constant: initializer.is_some(),
            pointer,
        });
        value
    }

    /// Declares function `name` of function type `ty`, or finds it.
    pub fn declare(&mut self, name: &str, ty: Type, attributes: Attributes) -> Value {
        if let Some(found) = self
            .functions
            .iter()
            .position(|function| function.name == name)
        {
            return Value::Function(index(found));
        }
        let pointer = self.pointer(ty, 0);
        self.functions.push(Function {
            name: name.to_owned(),
            ty,
            pointer,
            attributes,
            defined: false,
        });
        Value::Function(index(self.functions.len() - 1))
    }

    /// Defines the entry function `name`, taking nothing and giving
    /// nothing, whose body the module's blocks make. It carries no
    /// attributes: 32-bit denormals are left to the driver, and wave
    /// operations leave helper lanes out.
    pub fn entry(&mut self, name: &str) -> Value {
        let void = self.void();
        let ty = self.function_type(void, &[]);
        let function = self.declare(name, ty, Attributes::None);
        if let Value::Function(at) = function {
            self.functions[at as usize].defined = true;
        }
        function
    }

    /// The type of `value`.
    pub fn type_of(&self, value: Value) -> Type {
        match value {
            Value::Global(at) => self.globals[at as usize].pointer,
            Value::Function(at) => self.functions[at as usize].pointer,
            Value::Constant(at) => self.constants[at as usize].0,
            Value::Instruction(at) => self.instructions[at as usize].ty,
        }
    }

    /// A new, empty block.
    pub fn block(&mut self) -> Block {
        self.blocks.push(BlockData::default());
        Block(index(self.blocks.len() - 1))
    }

    /// Appends an instruction of type `ty` doing `op` to `block`.
    fn push(&mut self, block: Block, ty: Type, op: Op) -> Value {
        let at = index(self.instructions.len());
        self.instructions.push(Instruction { ty, op });
        self.blocks[block.0 as usize].instructions.push(at);
        Value::Instruction(at)
    }

    /// `a op b`.
    pub fn binary(&mut self, block: Block, op: Binary, a: Value, b: Value) -> Value {
        if let Some(folded) = self.fold_binary(op, a, b) {
            return folded;
        }
        let ty = self.type_of(a);
        self.push(block, ty, Op::Binary(op, a, b))
    }

    /// `value` converted by `op` to type `to`.
    pub fn cast(&mut self, block: Block, op: Cast, value: Value, to: Type) -> Value {
        if let Some(folded) = self.fold_cast(op, value, to) {
            return folded;
        }
        self.push(block, to, Op::Cast(op, value))
    }

    /// Whether `a` and `b` meet `predicate`.
    pub fn compare(&mut self, block: Block, predicate: Predicate, a: Value, b: Value) -> Value {
        if let Some(folded) = self.fold_compare(predicate, a, b) {
            return folded;
        }
        let ty = self.int(1);
        self.push(block, ty, Op::Compare(predicate, a, b))
    }

    /// `if_true` when `condition` holds, else `if_false`; an arm that is a
    /// choice by the same condition gives the value it would choose.
    pub fn select(
        &mut self,
        block: Block,
        condition: Value,
        if_true: Value,
        if_false: Value,
    ) -> Value {
        let if_true = match self.op_of(if_true) {
            Some(&Op::Select(inner, chosen, _)) if inner == condition => chosen,
            _ => if_true,
        };
        let if_false = match self.op_of(if_false) {
            Some(&Op::Select(inner, _, chosen)) if inner == condition => chosen,
            _ => if_false,
        };
        if let Some(folded) = self.fold_select(condition, if_true, if_false) {
            return folded;
        }
        let ty = self.type_of(if_true);
        self.push(block, ty, Op::Select(condition, if_true, if_false))
    }

    /// A phi of type `ty` at the start of `block`; its incoming values are
    /// added with [`Module::incoming`].
    pub fn phi(&mut self, block: Block, ty: Type) -> Value {
        let at = index(self.instructions.len());
        self.instructions.push(Instruction {
            ty,
            op: Op::Phi(Vec::new()),
        });
        let leading = self.blocks[block.0 as usize]
            .instructions
            .iter()
            .take_while(|&&other| matches!(self.instructions[other as usize].op, Op::Phi(_)))
            .count();
        self.blocks[block.0 as usize]
            .instructions
            .insert(leading, at);
        Value::Instruction(at)
    }

    /// The incoming values of `phi`, empty when it is not a phi.
    pub fn incoming_values(&self, phi: Value) -> &[(Value, Block)] {
        match phi {
            Value::Instruction(at) => match &self.instructions[at as usize].op {
                Op::Phi(incoming) => incoming,
                _ => &[],
            },
            _ => &[],
        }
    }

    /// Drops the instruction `value` from `block`.
    pub fn remove(&mut self, block: Block, value: Value) {
        if let Value::Instruction(at) = value {
            self.blocks[block.0 as usize]
                .instructions
                .retain(|&other| other != at);
        }
    }

    /// Replaces every operand that `replacement` maps by what it maps to,
    /// following chains of replacements.
    pub fn substitute<S: BuildHasher>(&mut self, replacement: &HashMap<Value, Value, S>) {
        if replacement.is_empty() {
            return;
        }
        let resolve = |mut value: Value| {
            while let Some(&next) = replacement.get(&value) {
                value = next;
            }
            value
        };
        for instruction in &mut self.instructions {
            instruction.op.operands_mut(&resolve);
        }
        for block in &mut self.blocks {
            match &mut block.terminator {
                Some(Terminator::Branch(condition, ..)) => *condition = resolve(*condition),
                Some(Terminator::Switch(value, ..)) => *value = resolve(*value),
                _ => {}
            }
        }
    }

    /// Makes `phi` take `value` when control comes from `from`.
    pub fn incoming(&mut self, phi: Value, value: Value, from: Block) {
        if let Value::Instruction(at) = phi
            && let Some(Instruction {
                op: Op::Phi(incoming),
                ..
            }) = self.instructions.get_mut(at as usize)
        {
            incoming.push((value, from));
        }
    }

    /// A call of `function` with `arguments`.
    pub fn call(&mut self, block: Block, function: Value, arguments: &[Value]) -> Value {
        let result = match function {
            Value::Function(at) => match self.definition(self.functions[at as usize].ty) {
                &TypeDef::Function(result, _) => result,
                _ => self.void(),
            },
            _ => self.void(),
        };
        self.push(block, result, Op::Call(function, arguments.to_vec()))
    }

    /// Makes `value` argument `index` of the call `call`.
    pub fn set_argument(&mut self, call: Value, index: usize, value: Value) {
        if let Value::Instruction(at) = call
            && let Some(Instruction {
                op: Op::Call(_, arguments),
                ..
            }) = self.instructions.get_mut(at as usize)
            && let Some(argument) = arguments.get_mut(index)
        {
            *argument = value;
        }
    }

    /// A load through `pointer`; `volatile` loads again every time.
    pub fn load(&mut self, block: Block, pointer: Value, volatile: bool) -> Value {
        let (ty, _) = self.pointee(self.type_of(pointer));
        self.push(block, ty, Op::Load(pointer, volatile))
    }

    /// A store of `value` through `pointer`.
    pub fn store(&mut self, block: Block, pointer: Value, value: Value) {
        let void = self.void();
        self.push(block, void, Op::Store(pointer, value));
    }

    /// The address of the element `indices` select from `pointer`: the
    /// first steps over the pointer, the rest into arrays and structs.
    pub fn element(&mut self, block: Block, pointer: Value, indices: &[Value]) -> Value {
        let (source, space) = self.pointee(self.type_of(pointer));
        let mut ty = source;
        for &index in indices.iter().skip(1) {
            ty = match self.definition(ty).clone() {
                TypeDef::Array(_, element) => element,
                TypeDef::Struct(_, fields) => {
                    let field = self
                        .int_value(index)
                        .and_then(|field| usize::try_from(field).ok());
                    field
                        .and_then(|field| fields.get(field).copied())
                        .unwrap_or(ty)
                }
                _ => ty,
            };
        }
        let result = self.pointer(ty, space);
        self.push(
            block,
            result,
            Op::Element(source, pointer, indices.to_vec()),
        )
    }

    /// Field `field` of the aggregate `value`.
    pub fn extract(&mut self, block: Block, value: Value, field: u32) -> Value {
        if let Some(folded) = self.fold_extract(value, field) {
            return folded;
        }
        let ty = match self.definition(self.type_of(value)) {
            TypeDef::Struct(_, fields) => fields[field as usize],
            &TypeDef::Array(_, element) => element,
            _ => self.type_of(value),
        };
        self.push(block, ty, Op::Extract(value, field))
    }

    /// An atomic `op` of `value` into the memory `pointer` addresses; the
    /// memory's old value.
    pub fn atomic(&mut self, block: Block, op: Atomic, pointer: Value, value: Value) -> Value {
        let ty = self.type_of(value);
        self.push(block, ty, Op::Atomic(op, pointer, value))
    }

    /// Stores `new` where `pointer` addresses if it holds `expected`; the
    /// old value and whether it matched.
    pub fn compare_exchange(
        &mut self,
        block: Block,
        pointer: Value,
        expected: Value,
        new: Value,
    ) -> Value {
        let value = self.type_of(expected);
        let flag = self.int(1);
        let ty = self.structure(None, &[value, flag]);
        self.push(block, ty, Op::CompareExchange(pointer, expected, new))
    }

    /// Stack memory for a value of type `ty`; its address.
    pub fn alloca(&mut self, block: Block, ty: Type) -> Value {
        let pointer = self.pointer(ty, 0);
        let one = self.i32(1);
        self.push(block, pointer, Op::Alloca(ty, one))
    }

    /// Ends `block` with `terminator`.
    fn end(&mut self, block: Block, terminator: Terminator) {
        self.blocks[block.0 as usize].terminator = Some(terminator);
    }

    /// Ends `block` by returning.
    pub fn ret(&mut self, block: Block) {
        self.end(block, Terminator::Return);
    }

    /// Ends `block` by going to `to`.
    pub fn jump(&mut self, block: Block, to: Block) {
        self.end(block, Terminator::Jump(to));
    }

    /// Ends `block` by going to `if_true` when `condition` holds, else to
    /// `if_false`.
    pub fn branch(&mut self, block: Block, condition: Value, if_true: Block, if_false: Block) {
        self.end(block, Terminator::Branch(condition, if_true, if_false));
    }

    /// Ends `block` by going to the block of the case `value` matches, else
    /// to `default`; the cases' values are constants.
    pub fn switch(&mut self, block: Block, value: Value, default: Block, cases: &[(Value, Block)]) {
        self.end(block, Terminator::Switch(value, default, cases.to_vec()));
    }

    /// Ends `block` as never reached.
    pub fn unreachable(&mut self, block: Block) {
        self.end(block, Terminator::Unreachable);
    }

    /// Where `block` goes where it ends by going to one block; none for
    /// any other end.
    pub fn jump_target(&self, block: Block) -> Option<Block> {
        match self.blocks.get(block.0 as usize)?.terminator {
            Some(Terminator::Jump(to)) => Some(to),
            _ => None,
        }
    }

    /// Whether `block` has ended.
    pub fn is_ended(&self, block: Block) -> bool {
        self.blocks[block.0 as usize].terminator.is_some()
    }

    /// Adds `definition` to the metadata.
    fn metadata(&mut self, definition: MetadataDef) -> Metadata {
        self.metadata.push(definition);
        Metadata(index(self.metadata.len() - 1))
    }

    /// The metadata string `text`.
    pub fn md_string(&mut self, text: &str) -> Metadata {
        self.metadata(MetadataDef::String(text.to_owned()))
    }

    /// `value` as metadata.
    pub fn md_value(&mut self, value: Value) -> Metadata {
        self.metadata(MetadataDef::Value(value))
    }

    /// The `i32` constant `value` as metadata.
    pub fn md_i32(&mut self, value: u32) -> Metadata {
        let constant = self.i32(value);
        self.md_value(constant)
    }

    /// The tuple of `operands`, null where `None`.
    pub fn md_node(&mut self, operands: &[Option<Metadata>]) -> Metadata {
        self.metadata(MetadataDef::Node(operands.to_vec()))
    }

    /// Names the list `nodes` as `name`.
    pub fn md_named(&mut self, name: &str, nodes: &[Metadata]) {
        self.named.push((name.to_owned(), nodes.to_vec()));
    }
}

/// `at` as an index of the module's tables, which stay far below 2^32.
fn index(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}
