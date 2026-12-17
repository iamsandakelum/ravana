//! The lift: the console compiler's inlined walks of its own ray-tracing
//! structures, in the programs listed here by key, turned into host ray
//! queries on host structures. A trace program is D3D12 inline ray tracing
//! compiled for the console: each query is a walk of the console's node
//! format inlined into the program. In a listed program, with the lift on,
//! each listed walk is replaced in the program form by query steps the
//! lowering makes ray queries of; everything else is translated as before.
//! A program not listed, the lift off, or a program whose code fails any
//! check, translates with its walks. While the title's structures are not
//! built, a listed program translated with its walks has every listed
//! load of a root made a constant (`rooted`), where its checks pass or
//! each of those loads is one of a root.
//!
//! A walk, in the program's console code (byte offsets):
//! - **E**, the block its loop is entered at from outside, and **X**, the
//!   block it leaves to; **W**, the blocks reachable from E without passing
//!   X, is the walk;
//! - the node test in W it starts at (`image_bvh64_intersect_ray`, or in the
//!   32-bit form `image_bvh_intersect_ray` on the top level with a second
//!   one on the bottom level), whose operands name the ray's registers;
//! - the scalar load of the structure view it starts from, and the loads
//!   outside W of the structure's root pointer, which become the constant
//!   1: a root the host query finds empty or not instead;
//! - the query's flags, instance mask and least distance;
//! - the registers the code after X reads of what W wrote, each with what
//!   it holds;
//! - the loads after X of fields of the committed hit's instance and
//!   triangle through the node pointers the walk leaves;
//! - where the walk runs title code for each non-opaque candidate (a body):
//!   its first instruction C and the instruction J where the walk takes over
//!   again, the register deciding a commit and the value that commits, the
//!   candidate registers the body reads, and its loads of the candidate's
//!   fields;
//! - the next walk of its group: walks one block after all of them reads,
//!   two of them a pair.
//!
//! A program whose code loads a structure view again before a later walk
//! lists each such load with the earlier load of the same view, so that the
//! walks of both trace one structure register; both loads are checked to
//! read one place.
//!
//! Every one of these is checked against the code before anything is
//! replaced, each check named in the reason a program keeps its walks. A
//! walk without a body becomes one query at E, which may split its
//! non-opaque candidates by facing: one facing away commits, one facing the
//! ray only lowers a distance the walk keeps; where the code after X reads
//! the committed instance, hit kind, weights or fields, the query reads them
//! as a body's committed step does. One with a body becomes a
//! per-lane loop of query steps around the body, which stays as it is;
//! where it steps through its candidates, each step is an opaque query
//! from just past the candidate before, nearest first, whose hit the body
//! is shown as the candidate. Where such a walk keeps each triangle's own
//! opacity, a query culling the triangles not opaque finds the nearest
//! opaque one at its trace, which bounds the steps and commits without the
//! body; a walk without a body that splits its candidates by facing steps
//! the same way, each triangle facing the ray lowering its distance and
//! the first facing away committing.
//!
//! With the switch of candidate walks (`RAVANA_RT_CANDIDATES`), no walk is
//! made opaque or stepped: each walk with a body and each one splitting
//! its candidates by facing takes the candidates the card shows it with
//! the walk's own flags, and counts them, as the console's walk counts its
//! passes. Where the count reaches the console walk's own cap, 0xFFFF, the
//! query ends its walk with what it committed, and the walk's loop goes
//! without the round counter that stops a lane at the stage's limit.

mod checks;
mod edit;
mod lanes;
mod live;
mod memory;
pub(crate) mod query;
mod table;

#[cfg(test)]
mod field_tests;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use crate::front::ir::{Program, Site};
use crate::isa::effects::Register;
use crate::lower::options::LowerSwitches;
use crate::prepare::Prepared;

/// The ray flag that takes every triangle as opaque.
const FORCE_OPAQUE: u32 = 0x1;

/// The ray flag that takes every triangle as not opaque.
const FORCE_NON_OPAQUE: u32 = 0x2;

/// The ray flag that ends a query at its first hit.
const ACCEPT_FIRST_HIT_AND_END_SEARCH: u32 = 0x4;

/// The ray flag that skips triangles facing away.
const CULL_BACK_FACING_TRIANGLES: u32 = 0x10;

/// The ray flag that skips triangles facing the ray.
const CULL_FRONT_FACING_TRIANGLES: u32 = 0x20;

/// The ray flag that skips opaque triangles.
const CULL_OPAQUE: u32 = 0x40;

/// The ray flag that skips triangles not opaque.
const CULL_NON_OPAQUE: u32 = 0x80;

/// The ray flag that skips triangles.
pub(crate) const SKIP_TRIANGLES: u32 = 0x100;

/// The ray flag that skips procedural primitives, which no title structure
/// holds.
pub(crate) const SKIP_PROCEDURAL_PRIMITIVES: u32 = 0x200;

/// The ray flags of a triangle's opacity, of which D3D12 takes one a query.
pub(crate) const OPACITY: u32 = FORCE_OPAQUE | FORCE_NON_OPAQUE | CULL_OPAQUE | CULL_NON_OPAQUE;

pub use crate::emit::binding::{FIRST_STRUCTURE, STRUCTURE_VIEWS};

/// The spare VGPRs a walk with a body takes, above every register the
/// program names: the proceed flag, then the candidate's fields, then the
/// committed hit's and the structure view of the walk that committed it.
/// Where a program's walks do not fit below 256 so, they share one set,
/// as a lane runs them one after another, each group's committed fields
/// and view past it.
pub(crate) const SPARES: u8 = 16;

/// The registers of a query's node fields, in [`NodeField::slot`] order.
pub(crate) const FIELD_REGISTERS: u8 = 5;

/// Among a walk's spares, the proceed flag.
pub(crate) const PROCEED: u8 = 0;

/// Among a walk's spares, the first of the candidate's fields.
pub(crate) const CANDIDATE_FIELDS: u8 = 1;

/// Among a walk's spares, the first of the committed hit's fields.
pub(crate) const COMMITTED_FIELDS: u8 = CANDIDATE_FIELDS + FIELD_REGISTERS;

/// Among a walk's spares, past the committed hit's fields and the view of
/// the walk that committed it, the step word of a walk that steps through
/// its candidates: 0 at E, then how many candidates its body was shown, or
/// [`STEP_DONE`]; of a walk of candidates capped at [`CANDIDATE_CAP`], 0 at
/// E, then how many candidates the card showed it.
pub(crate) const STEP: u8 = COMMITTED_FIELDS + FIELD_REGISTERS + 1;

const _: () = assert!(STEP < SPARES);

/// The step word of a stepped walk that has ended: committed, missed or
/// capped.
pub(crate) const STEP_DONE: u32 = u32::MAX;

/// The most candidates a stepped walk shows its body; at the cap it takes
/// the nearest triangle whatever it is, as an opaque query does.
pub(crate) const STEP_CAP: u32 = 16;

/// The count of candidates at which a walk of candidates ends with what it
/// committed, its query's walk ended before that candidate's body: the
/// console's walks count their passes, one a node visited, and end at
/// 0xFFFF of them, a constant of their code or a word of the title's
/// constants that it sets so. A ray meets no more candidates than its walk
/// visits nodes, so the cap ends no such walk the console's would not have
/// ended. The few walks the console ends only at 2^32 - 1 passes end here
/// at the same cap.
pub(crate) const CANDIDATE_CAP: u32 = 0xFFFF;

/// Whether a translation lifts the listed programs' walks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Lift {
    /// Every program keeps its walks.
    #[default]
    Off,
    /// The listed programs' walks become host ray queries.
    On,
}

/// What a register holds: after X, of the committed hit; at a body's first
/// instruction, of the candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Meaning {
    /// The walk's committed node pointer, 0 entering the walk and a
    /// triangle's pointer after a commit (never 0, its kind bit 2 clear):
    /// the query gives 1 on a hit and 0 on a miss. A candidate's triangle
    /// pointer: 1.
    Hit,
    /// The instance's pointer: as [`Meaning::Hit`].
    Instance,
    /// The walk's round count, a candidate's instance winding bit (in the
    /// 32-bit form, the scalar register a body reads it from), or a
    /// register the walk keeps a stack or a scratch value in that the code
    /// after X writes before its own lanes read it, read by other lanes
    /// only: 0.
    Zero,
    /// The walk's extent, which each commit shortens to the committed
    /// distance: that distance on a hit, else the register's value at E.
    Distance,
    /// A candidate's distance.
    CandidateDistance,
    /// A candidate's face as a float's sign, which a body reads with the
    /// instance's winding bit: 1.0 where the triangle faces the ray as
    /// D3D12 sees it, the winding taken in, -1.0 where not; the winding
    /// bit's register is then 0.
    Facing,
    /// D3D12's hit kind, 0xFE for a front face and 0xFF for a back face;
    /// committed, the register's value at E on a miss.
    HitKind,
    /// The first weight, of vertex 1; committed, the value at E on a miss.
    WeightI,
    /// The second weight, of vertex 2; committed, the value at E on a miss.
    WeightJ,
    /// Of a walk without a body that splits its non-opaque candidates: the
    /// least distance of one facing the ray, which does not commit, while
    /// one facing away does; the value at E where none comes nearer.
    FrontDistance,
    /// In the 32-bit form, a scalar register a body reads only as a part of
    /// the candidate instance's address: its node offset in its structure,
    /// its pointer shifted right 3 and left 6, in one register of the pair,
    /// or the mask the walk sets for an address word: 0.
    Offset,
}

impl Meaning {
    /// Whether the query reads the register's value at E, kept on a miss.
    const fn reads_entry(self) -> bool {
        matches!(
            self,
            Self::Distance | Self::HitKind | Self::WeightI | Self::WeightJ | Self::FrontDistance
        )
    }

    /// Whether it is a node pointer, or an offset made of one, read only
    /// by the status test and address arithmetic.
    const fn pointer(self) -> bool {
        matches!(self, Self::Hit | Self::Instance | Self::Offset)
    }
}

/// A field of a console node a listed load reads, and what the query gives
/// for it: of the candidate inside a body, of the committed hit after X.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodeField {
    /// Instance +48: the instance id in bits 0 to 23; the mask above it has
    /// no query getter, reads 0, and every use must clear it.
    InstanceId,
    /// Instance +52: the hit-group contribution in bits 0 to 23; the flags
    /// above it likewise.
    Contribution,
    /// Instance +56 or +60: only a base for further listed loads; 0.
    Base,
    /// Instance +112: the instance's index.
    InstanceIndex,
    /// Triangle +48: the geometry index shifted left 8; bit 0, the
    /// console's opaque flag, reads 0 and every use must clear it.
    Geometry,
    /// Triangle +52 or +56 by the pointer's kind: the primitive's index.
    Primitive,
    /// Instance +0, +16 or +32 by its row: four floats of the instance's
    /// object-to-world transform, by a `global_load_dwordx4`, read from the
    /// host's instance array of the top level by the instance's index.
    Transform(u8),
    /// One of the triangle's corners, three floats in its bottom level's
    /// space, where the console reads them from the triangle's node by a
    /// `global_load_dwordx3`: from the host's copy of the bottom level's
    /// triangles by the instance's index, the geometry and the primitive, in
    /// the order of the triangle's indices; zeros where there is none.
    Corner(u8),
    /// Triangle +60: the slots of its corners in its node; 0, as the host's
    /// corners come in their index order.
    Order,
    /// The bottom level's +60: the scale of its quantised corners; 0, as the
    /// host's copies hold floats in the bottom level's own frame.
    Scale,
}

impl NodeField {
    /// Its register among a query's field registers; none for a constant or
    /// a field read from the host's copies.
    pub(crate) const fn slot(self) -> Option<u8> {
        match self {
            Self::InstanceId => Some(0),
            Self::Contribution => Some(1),
            Self::InstanceIndex => Some(2),
            Self::Geometry => Some(3),
            Self::Primitive => Some(4),
            Self::Base | Self::Transform(_) | Self::Corner(_) | Self::Order | Self::Scale => None,
        }
    }

    /// For a field read from the host's copies, its code in a field step:
    /// a transform's row 0 to 2, or 3 and on for a corner.
    pub(crate) const fn copied(self) -> Option<u8> {
        match self {
            Self::Transform(row) => Some(row),
            Self::Corner(corner) => Some(3 + corner),
            _ => None,
        }
    }

    /// The dwords its load writes.
    pub(crate) const fn dwords(self) -> u8 {
        match self {
            Self::Transform(_) => 4,
            Self::Corner(_) => 3,
            _ => 1,
        }
    }

    /// Its load's instruction.
    pub(crate) const fn load(self) -> &'static str {
        match self {
            Self::Transform(_) => "global_load_dwordx4",
            Self::Corner(_) => "global_load_dwordx3",
            _ => "global_load_dword",
        }
    }

    /// The bits the query does not give, which no use of the load may keep.
    const fn unknown(self) -> u32 {
        match self {
            Self::InstanceId | Self::Contribution => 0xFF00_0000,
            Self::Geometry => 1,
            Self::Base
            | Self::InstanceIndex
            | Self::Primitive
            | Self::Transform(_)
            | Self::Corner(_)
            | Self::Order
            | Self::Scale => 0,
        }
    }
}

/// A body: the title code a walk runs for a non-opaque candidate, kept as
/// it is inside a per-lane loop of query steps. Offsets are instructions'.
#[derive(Debug)]
pub(crate) struct Body {
    /// The body's first instruction.
    pub(crate) c: u32,
    /// Where the walk takes over again: the select that copies the
    /// candidate into the committed registers where the decision register
    /// holds the commit value; it and the walk after it go, a commit of the
    /// candidate in its place.
    pub(crate) j: u32,
    /// The decision register, a VGPR.
    pub(crate) decision: u8,
    /// The decision register's values that commit.
    pub(crate) commit: Commit,
    /// The candidate registers the body reads, with what each holds.
    pub(crate) candidates: &'static [(u8, Meaning)],
    /// The loads through the candidate's pointers inside the body.
    pub(crate) loads: &'static [(u32, NodeField)],
    /// The scalar registers the body reads of the walk, with what each
    /// holds: in the 32-bit form the candidate instance's pointer and
    /// node offset, which the whole wave shares on the console, so that
    /// the replacement runs the body for one instance at a time.
    pub(crate) scalars: &'static [(u8, Meaning)],
}

/// Which values of a body's decision register commit the candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Commit {
    /// This value.
    When(u32),
    /// Any value but this one.
    Unless(u32),
}

/// The least distance a query takes hits at.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Minimum {
    /// A constant.
    Constant(f32),
    /// A VGPR the walk does not write, which its triangle test at `test`,
    /// in W, compares the distance with: its value at E.
    Register {
        /// The VGPR.
        register: u8,
        /// The triangle test.
        test: u32,
    },
}

/// The instance mask a query takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mask {
    /// These bits.
    Bits(u32),
    /// The low eight bits of an SGPR the walk reads and does not write: its
    /// value at E.
    Register(u8),
}

/// One walk of a listed program.
#[derive(Debug)]
pub(crate) struct Walk {
    /// E's offset.
    pub(crate) entry: u32,
    /// X's offset.
    pub(crate) exit: u32,
    /// The node test in W the walk starts at, the top level's in the
    /// 32-bit form.
    pub(crate) test: u32,
    /// The 32-bit form's node test of the bottom level; none for the
    /// 64-bit form, one test for both levels.
    pub(crate) bottom: Option<u32>,
    /// The ray as the node test names it: extent, origin x y z, direction
    /// x y z, all VGPRs.
    pub(crate) ray: [u8; 7],
    /// The ray's VGPRs the walk sets from scalar registers it does not
    /// write before the node test, each with its scalar register, which
    /// the query reads at E instead.
    pub(crate) copies: &'static [(u8, u8)],
    /// The `s_load_dwordx4` of the structure view.
    pub(crate) view: u32,
    /// The loads of the structure's root pointer outside W.
    pub(crate) roots: &'static [u32],
    /// The query's ray flags.
    pub(crate) flags: u32,
    /// The VGPR holding each lane's own ray flags, which the walk reads as
    /// D3D12's and the query traces with besides `flags`, an opacity flag
    /// there taking the place of one in `flags`; none where every lane
    /// traces with `flags` alone.
    pub(crate) lane_flags: Option<u8>,
    /// The query's instance mask.
    pub(crate) mask: Mask,
    /// The query's least distance.
    pub(crate) minimum: Minimum,
    /// The registers the code after X reads of what W wrote.
    pub(crate) outputs: &'static [(u8, Meaning)],
    /// The loads of committed fields after X; for a group, those after its
    /// walks, listed with its first.
    pub(crate) loads: &'static [(u32, NodeField)],
    /// The body, if the walk runs title code for its candidates.
    pub(crate) body: Option<Body>,
    /// The next walk of its group, by its place in the program's list, the
    /// last naming the first, so that each of a pair names the other: the
    /// walks of a group write the same field registers, each in its own
    /// lanes, and the code after them reads the pointers of whichever of
    /// them a lane ran last.
    pub(crate) pair: Option<usize>,
}

/// A listed program: its key and its walks.
#[derive(Debug)]
pub(crate) struct Listed {
    /// The first eight bytes of its container's BLAKE3, big-endian.
    pub(crate) key: u64,
    /// Its walks.
    pub(crate) walks: &'static [Walk],
}

impl Walk {
    /// What `register` holds after X, if it is an output.
    fn meaning(&self, register: Register) -> Option<Meaning> {
        let vgpr = vgpr_of(register)?;
        self.outputs
            .iter()
            .find(|&&(output, _)| output == vgpr)
            .map(|&(_, meaning)| meaning)
    }

    /// Whether `register` is one of the outputs.
    fn output(&self, register: Register) -> bool {
        self.meaning(register).is_some()
    }

    /// Whether `register` is one of the body's candidate registers, a
    /// VGPR or a scalar register.
    fn candidate(&self, register: Register) -> bool {
        match (vgpr_of(register), &self.body) {
            (Some(vgpr), Some(body)) => body.candidates.iter().any(|&(held, _)| held == vgpr),
            (None, Some(body)) => body
                .scalars
                .iter()
                .any(|&(held, _)| Register::scalar(u16::from(held)) == register),
            _ => false,
        }
    }

    /// The register the query reads at E for the ray's VGPR `vgpr`: the
    /// scalar register the walk copies it from, or the VGPR itself.
    pub(crate) fn ray_register(&self, vgpr: u8) -> Register {
        self.copies
            .iter()
            .find(|&&(copied, _)| copied == vgpr)
            .map_or_else(
                || vector(vgpr),
                |&(_, sgpr)| Register::scalar(u16::from(sgpr)),
            )
    }

    /// Whether its query reads its committed hit beyond whether it hit and
    /// how far: the instance, the hit kind or a weight is an output, or a
    /// field load follows X.
    pub(crate) fn reads_committed(&self) -> bool {
        !self.loads.is_empty()
            || self.outputs.iter().any(|&(_, meaning)| {
                matches!(
                    meaning,
                    Meaning::Instance | Meaning::HitKind | Meaning::WeightI | Meaning::WeightJ
                )
            })
    }

    /// The registers the query's trace reads besides EXEC: the ray, the
    /// least distance's register and the instance mask's.
    fn ray_inputs(&self) -> Vec<Register> {
        let mut registers: Vec<Register> = self
            .ray
            .iter()
            .map(|&vgpr| self.ray_register(vgpr))
            .collect();
        if let Minimum::Register { register, .. } = self.minimum {
            registers.push(vector(register));
        }
        if let Mask::Register(sgpr) = self.mask {
            registers.push(Register::scalar(u16::from(sgpr)));
        }
        if let Some(vgpr) = self.lane_flags {
            registers.push(vector(vgpr));
        }
        unique(registers)
    }

    /// The outputs whose value at E the query keeps on a miss.
    fn entry_outputs(&self) -> Vec<Register> {
        self.outputs
            .iter()
            .filter(|(_, meaning)| meaning.reads_entry())
            .map(|&(output, _)| vector(output))
            .collect()
    }

    /// Whether the committed distance is an output.
    pub(crate) fn needs_distance(&self) -> bool {
        self.outputs
            .iter()
            .any(|&(_, meaning)| meaning == Meaning::Distance)
    }

    /// The register keeping the least distance of a non-opaque candidate
    /// facing the ray, for a walk that splits its candidates so.
    pub(crate) fn front_distance(&self) -> Option<u8> {
        self.outputs
            .iter()
            .find(|&&(_, meaning)| meaning == Meaning::FrontDistance)
            .map(|&(output, _)| output)
    }

    /// The registers the query reads besides EXEC: the ray, the least
    /// distance's register, and the outputs it keeps on a miss.
    fn inputs(&self) -> Vec<Register> {
        unique(
            self.ray_inputs()
                .into_iter()
                .chain(self.entry_outputs())
                .collect(),
        )
    }
}

/// VGPR `vgpr`.
pub(crate) const fn vector(vgpr: u8) -> Register {
    Register::vector(vgpr as u16)
}

/// The VGPR `register` is, if it is one.
pub(crate) fn vgpr_of(register: Register) -> Option<u8> {
    register
        .is_vector()
        .then(|| u8::try_from(register.0 - Register::vector(0).0).ok())
        .flatten()
}

/// `registers` without repeats, in order.
pub(crate) fn unique(registers: Vec<Register>) -> Vec<Register> {
    let mut out: Vec<Register> = Vec::with_capacity(registers.len());
    for register in registers {
        if !out.contains(&register) {
            out.push(register);
        }
    }
    out
}

/// The key of the container `data`: the first eight bytes of its BLAKE3,
/// big-endian, which the logs print as a program's short hash.
pub fn key(data: &[u8]) -> u64 {
    let hash = blake3::hash(data);
    let mut first = [0; 8];
    first.copy_from_slice(&hash.as_bytes()[..8]);
    u64::from_be_bytes(first)
}

/// Whether the program of key `key` is listed.
pub fn listed(key: u64) -> bool {
    table::TABLE.iter().any(|listed| listed.key == key)
}

/// The listed programs' keys, in table order.
pub fn keys() -> impl Iterator<Item = u64> {
    table::TABLE.iter().map(|listed| listed.key)
}

/// The walk of ordinal `ordinal`, counted through the table.
pub(crate) fn walk(ordinal: u32) -> Option<&'static Walk> {
    table::TABLE
        .iter()
        .flat_map(|listed| listed.walks.iter())
        .nth(ordinal as usize)
}

/// The structure view of the walk of ordinal `ordinal`: the place of its
/// view among the distinct views of its program's walks, in table order, so
/// walks tracing one view share its register.
pub(crate) fn view_slot(ordinal: u32) -> Option<u32> {
    let listed = program_of(ordinal)?;
    let walk = walk(ordinal)?;
    let view = viewed(listed.key, walk.view);
    program_views(listed)
        .iter()
        .position(|&found| found == view)
        .and_then(|place| u32::try_from(place).ok())
}

/// The structure view, other than its own, that the walks of the group of
/// the walk of ordinal `ordinal` trace, where they trace two views; none
/// where they trace one, or more than two, which the checks refuse for a
/// group whose loads read the host's copies.
pub(crate) fn group_view(ordinal: u32) -> Option<u32> {
    let listed = program_of(ordinal)?;
    let first = first_ordinal(listed.key);
    let place = usize::try_from(ordinal.checked_sub(first)?).ok()?;
    let own = view_slot(ordinal)?;
    let mut others: Vec<u32> = Vec::new();
    for member in group(listed.walks, place) {
        let slot = view_slot(first + u32::try_from(member).ok()?)?;
        if slot != own && !others.contains(&slot) {
            others.push(slot);
        }
    }
    match others.as_slice() {
        &[other] => Some(other),
        _ => None,
    }
}

/// The places of the walks of the group of the walk at `place` of
/// `walks`, from it on in the order each names the next, until one names a
/// walk already met; it alone for a walk of no group.
pub(crate) fn group(walks: &[Walk], place: usize) -> Vec<usize> {
    let mut members = vec![place];
    let mut at = place;
    while let Some(next) = walks.get(at).and_then(|walk| walk.pair) {
        if members.contains(&next) || next >= walks.len() {
            break;
        }
        members.push(next);
        at = next;
    }
    members
}

/// The view load `view` of the program of key `key` stands for: the
/// earlier load of the same view where the program loads it again
/// ([`table::RELOADS`]), else itself.
pub(crate) fn viewed(key: u64, view: u32) -> u32 {
    reloads(key)
        .iter()
        .find(|&&(again, _)| again == view)
        .map_or(view, |&(_, earlier)| earlier)
}

/// The loads of the program of key `key` that load a view again, each
/// with the earlier load of that view.
pub(crate) fn reloads(key: u64) -> &'static [(u32, u32)] {
    table::RELOADS
        .iter()
        .find(|&&(listed, _)| listed == key)
        .map_or(&[], |&(_, pairs)| pairs)
}

/// The distinct views of a listed program's walks, in table order, each as
/// the load [`viewed`] gives.
fn program_views(listed: &Listed) -> Vec<u32> {
    let mut views: Vec<u32> = Vec::new();
    for walk in listed.walks {
        let view = viewed(listed.key, walk.view);
        if !views.contains(&view) {
            views.push(view);
        }
    }
    views
}

/// The programs, among those whose queries take every triangle as opaque,
/// whose walks with a body skip the triangles not opaque instead, one bit
/// each by the program's place in the lift's list of those.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SeeThrough(u32);

const _: () = assert!(table::OPAQUE.len() <= u32::BITS as usize);

/// The bits, one by the program's place in the lift's list of those whose
/// queries take every triangle as opaque, of the programs of `keys` on that
/// list; other keys left out.
fn opaque_bits(keys: impl IntoIterator<Item = u64>) -> u32 {
    keys.into_iter().fold(0, |bits, key| {
        table::OPAQUE
            .iter()
            .position(|&listed| listed == key)
            .map_or(bits, |place| bits | (1 << place))
    })
}

/// Whether `bits` hold the program of key `key`, as [`opaque_bits`] sets
/// them.
fn opaque_held(bits: u32, key: u64) -> bool {
    table::OPAQUE
        .iter()
        .position(|&listed| listed == key)
        .is_some_and(|place| bits & (1 << place) != 0)
}

/// The keys `text` lists: 16 hex digits each, commas between, spaces
/// around each ignored, anything else left out.
pub(crate) fn listed_keys(text: &str) -> impl Iterator<Item = u64> + '_ {
    text.split(',')
        .map(str::trim)
        .filter(|key| key.len() == 16)
        .filter_map(|key| u64::from_str_radix(key, 16).ok())
}

impl SeeThrough {
    /// None of them.
    pub const NONE: Self = Self(0);

    /// The programs of `keys` among those whose queries take every
    /// triangle as opaque; other keys left out.
    pub fn of(keys: impl IntoIterator<Item = u64>) -> Self {
        Self(opaque_bits(keys))
    }

    /// The setting `text` makes: unset, the grid gather that lights
    /// see-through surfaces and the reflections' two traced V-buffers; else
    /// the keys it lists, 16 hex digits each, commas between, spaces around
    /// each ignored, anything else left out, so none for `0`.
    pub fn parse(text: Option<&str>) -> Self {
        text.map_or_else(Self::default, |text| Self::of(listed_keys(text)))
    }

    /// Whether it holds the program of key `key`.
    pub fn holds(self, key: u64) -> bool {
        opaque_held(self.0, key)
    }
}

impl Default for SeeThrough {
    fn default() -> Self {
        Self::of(table::SEE_THROUGH.iter().copied())
    }
}

/// The programs, among those whose queries take every triangle as opaque,
/// whose walks with a body that take every triangle as not opaque step
/// through their candidates instead, nearest first, each step an opaque
/// query, so the body decides as on the console and no candidate reaches
/// the card; one bit each by the program's place in the lift's list of
/// those.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Steps(u32);

impl Steps {
    /// None of them.
    pub const NONE: Self = Self(0);

    /// The programs of `keys` among those whose queries take every
    /// triangle as opaque; other keys left out.
    pub fn of(keys: impl IntoIterator<Item = u64>) -> Self {
        Self(opaque_bits(keys))
    }

    /// The setting `text` makes: unset, the probes' and the irradiance
    /// cache's gathers and the screen probes' rays in both builds; else the
    /// keys it lists, 16 hex digits each, commas between, spaces around
    /// each ignored, anything else left out, so none for `0`.
    pub fn parse(text: Option<&str>) -> Self {
        text.map_or_else(Self::default, |text| Self::of(listed_keys(text)))
    }

    /// Whether it holds the program of key `key`.
    pub fn holds(self, key: u64) -> bool {
        opaque_held(self.0, key)
    }
}

impl Default for Steps {
    fn default() -> Self {
        Self::of(table::STEPS.iter().copied())
    }
}

/// The ray flags a query of the walk of ordinal `ordinal`, whose walk's
/// flags are `flags`, traces with: the walk's, or where `opaque` holds and
/// its program walks candidates not opaque that hang the card in play
/// ([`table::OPAQUE`]), every triangle taken as opaque in their place, or
/// for a walk with a body of a program `see_through` holds, the triangles
/// not opaque skipped and its culling of faces kept, so its body runs for
/// no candidate either way; a query that culls triangles not opaque keeps
/// its flags, as D3D12 takes one flag of a triangle's opacity a query. The
/// lowering's `opaque` holds only without the switch of candidate walks
/// ([`crate::lower::options::LowerSwitches::opaque_queries`]).
pub(crate) fn query_flags(ordinal: u32, flags: u32, opaque: bool, see_through: SeeThrough) -> u32 {
    let Some(listed) = program_of(ordinal).filter(|listed| {
        opaque && flags & CULL_NON_OPAQUE == 0 && table::OPAQUE.contains(&listed.key)
    }) else {
        return flags;
    };
    if see_through.holds(listed.key) && walk(ordinal).is_some_and(|held| held.body.is_some()) {
        (flags & !OPACITY) | CULL_NON_OPAQUE
    } else {
        (flags & !FORCE_NON_OPAQUE) | FORCE_OPAQUE
    }
}

/// The flags a query of the walk of ordinal `ordinal`, whose walk's flags
/// are `flags`, is made with: [`query_flags`]'s, without an opacity flag
/// where the walk takes each lane's flags from a register, as a lane may
/// name its own.
pub(crate) fn made_flags(ordinal: u32, flags: u32, opaque: bool, see_through: SeeThrough) -> u32 {
    let traced = query_flags(ordinal, flags, opaque, see_through);
    if walk(ordinal).is_some_and(|held| held.lane_flags.is_some()) {
        traced & !OPACITY
    } else {
        traced
    }
}

/// Whether the walk of ordinal `ordinal` steps through its candidates, with
/// the opaque switch `opaque`, off while the switch of candidate walks is
/// on ([`crate::lower::options::LowerSwitches::opaque_queries`]), the
/// programs `see_through` and `steps` hold, `seen`, whether the programs
/// `see_through` holds step in place of skipping
/// (`RAVANA_RT_SEE_THROUGH_STEPS`), and `own`, whether the programs `steps`
/// holds step their walks that keep each triangle's own opacity too
/// (`RAVANA_RT_STEPS_BOUNDED`): a walk of the 64-bit form whose lanes name
/// no flags of their own and that culls no opacity, of a program whose
/// queries take every triangle as opaque while `opaque` holds
/// ([`table::OPAQUE`]); of a program `see_through` holds only with `seen`.
/// Of a program `steps` or `see_through` holds, a walk with a body that
/// takes every triangle as not opaque; of one `see_through` holds, or with
/// `own` one `steps` holds, also a walk with a body that keeps each
/// triangle's own opacity ([`bounded`]); of one `see_through` holds, a walk
/// without one that takes every triangle as not opaque and splits them by
/// facing.
pub(crate) fn stepped(
    ordinal: u32,
    opaque: bool,
    see_through: SeeThrough,
    steps: Steps,
    (seen, own): (bool, bool),
) -> bool {
    let (Some(listed), Some(held)) = (program_of(ordinal), walk(ordinal)) else {
        return false;
    };
    if !opaque
        || !table::OPAQUE.contains(&listed.key)
        || held.bottom.is_some()
        || held.lane_flags.is_some()
        || held.flags & CULL_NON_OPAQUE != 0
    {
        return false;
    }
    let through = see_through.holds(listed.key);
    if through && !seen {
        return false;
    }
    let every = held.flags & FORCE_NON_OPAQUE != 0;
    let gathers = steps.holds(listed.key);
    match held.body {
        Some(_) if every => through || gathers,
        Some(_) => (through || (own && gathers)) && bounded(held.flags),
        None => through && every && held.front_distance().is_some(),
    }
}

/// Whether the walk of ordinal `ordinal` walks the candidates the card
/// shows it, capped at [`CANDIDATE_CAP`], with `candidates`, the switch of
/// candidate walks (`RAVANA_RT_CANDIDATES`): a walk with a body, its body
/// deciding each candidate, or one without a body that splits its
/// candidates by facing; none without the switch, nor a walk whose query
/// can have no candidate to decide.
pub(crate) fn capped(ordinal: u32, candidates: bool) -> bool {
    candidates
        && walk(ordinal).is_some_and(|held| held.body.is_some() || held.front_distance().is_some())
}

/// Whether a stepped walk with a body whose walk's flags are `flags`
/// keeps each triangle's own opacity, naming no opacity flag: an opaque
/// triangle commits without its body, as on the console, so its steps
/// show the body only the triangles nearer than the nearest opaque one,
/// which a query of its own culling the triangles not opaque finds at the
/// walk's trace ([`bound_flags`]).
pub(crate) const fn bounded(flags: u32) -> bool {
    flags & OPACITY == 0
}

/// The ray flags of the query a bounded stepped walk whose walk's flags
/// are `flags` finds the nearest opaque triangle with: the triangles not
/// opaque culled, the walk's culling of faces kept and no end at a first
/// hit.
pub(crate) const fn bound_flags(flags: u32) -> u32 {
    (flags & !(OPACITY | ACCEPT_FIRST_HIT_AND_END_SEARCH)) | CULL_NON_OPAQUE
}

/// The ray flags each query of a stepped walk whose walk's flags are
/// `flags` traces with: every triangle opaque, the walk's culling kept and
/// no end at a first hit, so it gives the nearest triangle past where it
/// starts.
pub(crate) const fn step_flags(flags: u32) -> u32 {
    (flags & !(OPACITY | ACCEPT_FIRST_HIT_AND_END_SEARCH)) | FORCE_OPAQUE
}

/// Whether a stepped walk whose walk's flags are `flags` meets triangles
/// of both facings, culling neither, so that two it meets at one distance
/// may face apart.
pub(crate) const fn both_facings(flags: u32) -> bool {
    flags & (CULL_BACK_FACING_TRIANGLES | CULL_FRONT_FACING_TRIANGLES) == 0
}

/// The ray flags a stepped walk's query whose walk's flags are `flags`
/// traces with to find only a triangle facing the ray: [`step_flags`]'
/// with back faces culled.
pub(crate) const fn front_flags(flags: u32) -> u32 {
    step_flags(flags) | CULL_BACK_FACING_TRIANGLES
}

/// As [`front_flags`], to find only a triangle facing away: front faces
/// culled.
pub(crate) const fn back_flags(flags: u32) -> u32 {
    step_flags(flags) | CULL_FRONT_FACING_TRIANGLES
}

/// The listed program holding the walk of ordinal `ordinal`.
fn program_of(ordinal: u32) -> Option<&'static Listed> {
    let mut first = 0_usize;
    let wanted = usize::try_from(ordinal).ok()?;
    table::TABLE.iter().find(|listed| {
        first += listed.walks.len();
        wanted < first
    })
}

/// The ordinal of the first walk of the program of key `key`.
pub(crate) fn first_ordinal(key: u64) -> u32 {
    let walks: usize = table::TABLE
        .iter()
        .take_while(|listed| listed.key != key)
        .map(|listed| listed.walks.len())
        .sum();
    u32::try_from(walks).unwrap_or(u32::MAX)
}

/// What the lift did to a translated program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lifted {
    /// This many walks became queries.
    Walks(u32),
    /// It kept its walks, for this reason.
    Kept(String),
}

/// Whether every per-lane resource loop the trace of `plain` proved is
/// proven in `lifted`, the same program with its walks made queries: every
/// instruction of `lifted` at the offset of a compare proven in `plain`
/// must be proven there, as copies of a block share their offsets.
pub(crate) fn loops_kept(plain: &Prepared, lifted: &Prepared) -> bool {
    let offsets: BTreeSet<u32> = plain
        .trace
        .waterfall
        .compares
        .iter()
        .map(|&site| plain.program.op(site).machine.offset)
        .collect();
    let proven: BTreeSet<Site> = lifted.trace.waterfall.compares.iter().copied().collect();
    lifted
        .program
        .blocks
        .iter()
        .enumerate()
        .all(|(block, held)| {
            held.ops.iter().enumerate().all(|(op, inst)| {
                !offsets.contains(&inst.machine.offset) || proven.contains(&Site { block, op })
            })
        })
}

/// What the lift made of a program.
#[derive(Debug)]
pub(crate) enum Outcome {
    /// The program is not listed.
    Unlisted,
    /// It keeps its walks, for this reason.
    Kept(String),
    /// Its walks are queries: the program form, and how many walks.
    Lifted(Program, usize),
}

/// The program of key `key`, readied as `prepared`, its walks kept and
/// every listed load of a walk's root made the constant `root`: a program
/// of the rooted list's ([`table::ROOTED`]) when every check of the lift
/// passes, or when another check fails, when each listed root is a load of
/// a root; none otherwise.
pub(crate) fn rooted(key: u64, prepared: &Prepared, root: u8) -> Option<Program> {
    let program = &prepared.program;
    if !table::ROOTED.contains(&key) {
        return None;
    }
    let listed = table::TABLE.iter().find(|listed| listed.key == key)?;
    let roots: Vec<u32> = listed
        .walks
        .iter()
        .flat_map(|walk| walk.roots)
        .copied()
        .collect();
    if checks::plan(listed, prepared).is_err() {
        checks::root_loads(program, &roots).ok()?;
    }
    edit::roots(&roots, program, root).ok()
}

/// Whether `switches` let the lift take the program of key `key`: one of
/// [`table::SWITCHED`] only while the switch of these programs
/// (`RAVANA_RT_LIFT_TRACES`) and that of candidate walks are on, any other
/// listed program always.
pub(crate) fn taken(key: u64, switches: &LowerSwitches) -> bool {
    !table::SWITCHED.contains(&key) || (switches.lift_traces && switches.candidates)
}

/// The program of key `key`, readied as `prepared`, with its
/// listed walks made queries when every check passes, those [`stepped`]
/// gives under `switches` stepping through their candidates and those
/// [`capped`] gives walking them capped; unlisted where `switches` do not
/// let the lift take it ([`taken`]).
pub(crate) fn lifted(key: u64, prepared: &Prepared, switches: &LowerSwitches) -> Outcome {
    let Some(listed) = table::TABLE
        .iter()
        .find(|listed| listed.key == key && taken(key, switches))
    else {
        return Outcome::Unlisted;
    };
    let mut plan = match checks::plan(listed, prepared) {
        Ok(plan) => plan,
        Err(why) => return Outcome::Kept(why),
    };
    for planned in &mut plan.walks {
        planned.stepped = stepped(
            planned.ordinal,
            switches.opaque_queries(),
            switches.see_through,
            switches.steps,
            (switches.see_through_steps, switches.steps_bounded),
        );
        planned.capped = !planned.stepped && capped(planned.ordinal, switches.candidates);
    }
    let walks = plan.len();
    match edit::apply(&plan, &prepared.program) {
        Ok(program) => Outcome::Lifted(program, walks),
        Err(why) => Outcome::Kept(format!("the edit: {why}")),
    }
}
