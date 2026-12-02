//! Scalars saved in VGPR lanes, taken back to scalar moves. When the
//! console's compiler runs out of SGPRs it saves one in a lane of a spare
//! VGPR (`v_writelane_b32 vN, sX, K`) and takes it back later
//! (`v_readlane_b32 sX, vN, K`): lane K of such a VGPR is a scalar register
//! by another name. As scalar moves, a parked descriptor stays traceable to
//! its load, and no cross-lane operation remains that a console wave run as
//! two PC waves could not do where not every lane runs. A lane mask or a
//! 64-bit address parked in two neighbouring lanes becomes one 64-bit move.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use super::build::{Decoded, exit};
use super::ir::Exit;
use crate::isa::effects::{Access, Register, effects};
use crate::isa::fields::{Field, Fields, Modifiers, fields};
use crate::isa::{Encoding, Flow, Instruction, LONGEST};

/// The SOP1 opcode of `s_mov_b32`.
const MOV32: u16 = 3;

/// The SOP1 opcode of `s_mov_b64`.
const MOV64: u16 = 4;

/// The SOPP opcode of `s_nop`.
const NOP: u16 = 0;

/// The fixed bits of a SOP1 word.
const SOP1: u32 = 0xBE80_0000;

/// The fixed bits of a SOPP word.
const SOPP: u32 = 0xBF80_0000;

/// The scalars that can be parked: s0 to s104.
const PARKABLE: u8 = 105;

/// The inline constants that give a lane: the integers 0 to 63.
const LANES: RangeInclusive<u16> = 128..=191;

/// Each instruction's fields and register effects.
type Accesses<'a> = &'a [(&'a Fields, Option<&'a Access>)];

/// A save of a scalar into a VGPR lane, or a restore from one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Candidate {
    /// The instruction's index.
    at: usize,
    /// The VGPR.
    vgpr: u8,
    /// The scalar.
    sgpr: u8,
    /// The lane.
    lane: u8,
    /// Whether it saves (else restores).
    save: bool,
}

/// A store's part in a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    /// The low half of a pair: one 64-bit move.
    Lower,
    /// The high half of a pair: nothing of its own.
    Upper,
    /// One 32-bit move.
    Single,
}

/// What a parked candidate's instruction becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Parked {
    /// A scalar move of `dwords` registers from `source` to `destination`.
    Move {
        /// The true destination code.
        destination: u8,
        /// The true source code.
        source: u8,
        /// 1 or 2.
        dwords: u8,
    },
    /// `s_nop`, dropped later: the other half of a 64-bit move.
    Nop,
}

impl Parked {
    /// The instruction it puts at the offset of `original`.
    fn instruction(self, original: &Instruction) -> Instruction {
        let (encoding, opcode, word) = match self {
            Self::Move { dwords: 2, .. } => (Encoding::Sop1, MOV64, SOP1 | (u32::from(MOV64) << 8)),
            Self::Move { .. } => (Encoding::Sop1, MOV32, SOP1 | (u32::from(MOV32) << 8)),
            Self::Nop => (Encoding::Sopp, NOP, SOPP),
        };
        let mut words = [0; LONGEST];
        words[0] = word;
        Instruction {
            offset: original.offset,
            encoding,
            opcode,
            words,
            len: 1,
        }
    }

    /// Puts the true codes into the decoded scalar destination and first
    /// source: codes from 128 up have no machine encoding.
    fn patch(self, read: &mut Fields) {
        if let Self::Move {
            destination,
            source,
            ..
        } = self
        {
            if let Some(Field::Scalar { code, .. }) = &mut read.destination {
                *code = destination;
            }
            if let Some(Field::Scalar { code, .. }) = &mut read.sources[0] {
                *code = source;
            }
        }
    }
}

/// Rewrites the lane saves and restores of parked scalars in
/// `instructions` into scalar moves, with their fields and effects in
/// `decoded`; leaves both as they are when nothing is parked or the plan
/// fails.
pub(super) fn park(
    instructions: &mut [Instruction],
    decoded: &mut [Decoded],
    flows: &[Flow],
    leaders: &[usize],
    wave64: bool,
    vgprs: u16,
) {
    let all = candidates(instructions, decoded);
    if all.is_empty() {
        return;
    }
    let Some(accesses) = accesses(decoded) else {
        return;
    };
    let uses = Uses::of(instructions, &accesses, &all);
    let kept = keep(instructions, leaders, &all, &uses.last_other);
    if kept.is_empty() {
        return;
    }
    let at = places(instructions.len(), &kept);
    let partners: Vec<Option<usize>> = kept
        .iter()
        .map(|candidate| partner(instructions, leaders, &accesses, &kept, &at, candidate))
        .collect();
    let Some(mut chosen) = plan(&kept, &stores(&kept, None), &partners, wave64, &uses.sgprs) else {
        return;
    };
    if wave64 && unpaired(&kept, &partners, &chosen) {
        let layout = Layout::of(instructions, flows, leaders);
        let split = stores(&kept, Some((&layout, &at)));
        if let Some(better) = plan(&kept, &split, &partners, wave64, &uses.sgprs)
            && better.pairs > chosen.pairs
        {
            chosen = better;
        }
    }
    let Some(rewrites) = rewrites(&kept, &partners, &chosen) else {
        return;
    };
    for (index, parked) in rewrites {
        let (Some(slot), Some(entry)) = (instructions.get_mut(index), decoded.get_mut(index))
        else {
            continue;
        };
        let machine = parked.instruction(slot);
        let mut read = fields(&machine, wave64);
        parked.patch(&mut read);
        let access = effects(&machine, &read, wave64, vgprs);
        *slot = machine;
        *entry = Some((read, access));
    }
}

/// Each instruction's fields and register effects; none when an
/// instruction has no name or its effects fail.
fn accesses(decoded: &[Decoded]) -> Option<Vec<(&Fields, Option<&Access>)>> {
    decoded
        .iter()
        .map(|entry| match entry {
            Some((read, Ok(access))) => Some((read, access.as_ref())),
            _ => None,
        })
        .collect()
}

/// Whether `read` has a modifier: negation, absolute value, operand
/// select, clamp, output modifier, sub-dword addressing or lane shuffle.
fn modified(read: &Fields) -> bool {
    let Modifiers {
        neg,
        abs,
        opsel,
        clamp,
        omod,
        sdwa,
        dpp,
        ..
    } = read.modifiers;
    neg != 0 || abs != 0 || opsel != 0 || clamp || omod != 0 || sdwa.is_some() || dpp.is_some()
}

/// The saves and restores among `instructions`: lane given as an inline
/// integer, a scalar below s105, no modifiers.
fn candidates(instructions: &[Instruction], decoded: &[Decoded]) -> Vec<Candidate> {
    let mut found = Vec::new();
    for (at, (instruction, entry)) in instructions.iter().zip(decoded).enumerate() {
        let save = match instruction.name() {
            "v_writelane_b32" => true,
            "v_readlane_b32" => false,
            _ => continue,
        };
        let Some((read, _)) = entry else {
            continue;
        };
        if modified(read) {
            continue;
        }
        let (Some(first), Some(Field::Inline(lane))) = (read.sources[0], read.sources[1]) else {
            continue;
        };
        if !LANES.contains(&lane) {
            continue;
        }
        let lane = u8::try_from(lane - LANES.start()).unwrap_or(u8::MAX);
        let parked = match (save, first, read.destination) {
            (true, Field::Scalar { code, .. }, Some(Field::Vector { register, .. }))
            | (false, Field::Vector { register, .. }, Some(Field::Scalar { code, .. })) => {
                (code < PARKABLE).then_some((register, code))
            }
            _ => None,
        };
        if let Some((vgpr, sgpr)) = parked {
            found.push(Candidate {
                at,
                vgpr,
                sgpr,
                lane,
                save,
            });
        }
    }
    found
}

/// What the program does with registers besides the candidates.
#[derive(Debug)]
struct Uses {
    /// Which SGPRs below 128 some instruction names.
    sgprs: [bool; 128],
    /// The last instruction naming each VGPR other than as a candidate on
    /// it.
    last_other: BTreeMap<u8, usize>,
}

impl Uses {
    /// The uses of `instructions` with their `accesses`, given the
    /// candidates `all`.
    fn of(instructions: &[Instruction], accesses: Accesses<'_>, all: &[Candidate]) -> Self {
        let mut uses = Self {
            sgprs: [false; 128],
            last_other: BTreeMap::new(),
        };
        let mut candidates = all.iter().peekable();
        for (at, (instruction, (_, access))) in instructions.iter().zip(accesses).enumerate() {
            let own = candidates
                .next_if(|candidate| candidate.at == at)
                .map(|candidate| candidate.vgpr);
            let Some(access) = access else {
                continue;
            };
            let relative = instruction.name() == "v_movrels_b32";
            let reads = access.reads.iter().map(|register| (*register, true));
            let writes = access.writes.iter().map(|register| (*register, false));
            for (register, read) in reads.chain(writes) {
                if let Some(code) = scalar(register) {
                    uses.sgprs[usize::from(code)] = true;
                } else if let Some(vgpr) = vector(register)
                    && !(relative && read)
                    && own != Some(vgpr)
                {
                    uses.last_other.insert(vgpr, at);
                }
            }
        }
        uses
    }
}

/// The code of `register` when it is a scalar register below 128.
fn scalar(register: Register) -> Option<u8> {
    u8::try_from(register.0).ok().filter(|code| *code < 128)
}

/// The VGPR `register` is, when it is one.
fn vector(register: Register) -> Option<u8> {
    register
        .is_vector()
        .then(|| u8::try_from(register.0 - 257).ok())
        .flatten()
}

/// Whether a leader lies after offset `from`, up to offset `to`.
fn leader_between(leaders: &[usize], from: u32, to: u32) -> bool {
    let after = leaders.partition_point(|&leader| leader <= from as usize);
    leaders
        .get(after)
        .is_some_and(|&leader| leader <= to as usize)
}

/// The candidates of VGPRs that hold parked scalars, in instruction order.
/// A VGPR the program uses otherwise keeps only its candidates from its
/// first save on, and only when those come after its last other use, lie
/// in one block and restore only lanes saved among them.
fn keep(
    instructions: &[Instruction],
    leaders: &[usize],
    all: &[Candidate],
    last_other: &BTreeMap<u8, usize>,
) -> Vec<Candidate> {
    let mut by_vgpr: BTreeMap<u8, Vec<Candidate>> = BTreeMap::new();
    for candidate in all {
        by_vgpr.entry(candidate.vgpr).or_default().push(*candidate);
    }
    let mut kept = Vec::new();
    for (vgpr, list) in &by_vgpr {
        match last_other.get(vgpr) {
            None => kept.extend_from_slice(list),
            Some(&other) => kept.extend_from_slice(late(instructions, leaders, list, other)),
        }
    }
    kept.sort_by_key(|candidate| candidate.at);
    kept
}

/// The candidates `list` of a VGPR whose last other use is instruction
/// `other` keeps: those from its first save on, under the conditions of
/// [`keep`]; none otherwise.
fn late<'a>(
    instructions: &[Instruction],
    leaders: &[usize],
    list: &'a [Candidate],
    other: usize,
) -> &'a [Candidate] {
    let Some(first) = list.iter().position(|candidate| candidate.save) else {
        return &[];
    };
    let span = &list[first..];
    let (Some(start), Some(end)) = (span.first(), span.last()) else {
        return &[];
    };
    let offset = |at: usize| {
        instructions
            .get(at)
            .map_or(0, |instruction| instruction.offset)
    };
    if other >= start.at || leader_between(leaders, offset(start.at), offset(end.at)) {
        return &[];
    }
    let mut saved = 0_u64;
    for candidate in span {
        let lane = 1_u64 << candidate.lane;
        if candidate.save {
            saved |= lane;
        } else if saved & lane == 0 {
            return &[];
        }
    }
    span
}

/// Each instruction's candidate among `kept`, by index into `kept`.
fn places(count: usize, kept: &[Candidate]) -> Vec<Option<usize>> {
    let mut at = vec![None; count];
    for (index, candidate) in kept.iter().enumerate() {
        if let Some(slot) = at.get_mut(candidate.at) {
            *slot = Some(index);
        }
    }
    at
}

/// The candidate of `kept` at instruction `index`, with its index into
/// `kept`.
fn kept_at<'a>(
    kept: &'a [Candidate],
    at: &[Option<usize>],
    index: usize,
) -> Option<(usize, &'a Candidate)> {
    let other = at.get(index).copied().flatten()?;
    kept.get(other).map(|candidate| (other, candidate))
}

/// The partner of `me`: later in its block, the save of the next scalar
/// into the next lane of the same VGPR, or the restore of it. A save's
/// search fails at a candidate on its VGPR touching either lane, a
/// restore's at such a save, both at a write of either scalar, and a
/// restore's at a read of the second.
fn partner(
    instructions: &[Instruction],
    leaders: &[usize],
    accesses: Accesses<'_>,
    kept: &[Candidate],
    at: &[Option<usize>],
    me: &Candidate,
) -> Option<usize> {
    let (sgpr, lane) = (me.sgpr + 1, me.lane + 1);
    let start = instructions.get(me.at)?.offset as usize;
    let end = leaders
        .get(leaders.partition_point(|&leader| leader <= start))
        .copied()
        .unwrap_or(usize::MAX);
    for (index, instruction) in instructions.iter().enumerate().skip(me.at + 1) {
        if instruction.offset as usize >= end {
            return None;
        }
        if let Some((other, candidate)) = kept_at(kept, at, index) {
            if candidate.vgpr == me.vgpr
                && candidate.save == me.save
                && candidate.sgpr == sgpr
                && candidate.lane == lane
            {
                return Some(other);
            }
            let touches =
                candidate.vgpr == me.vgpr && (candidate.lane == me.lane || candidate.lane == lane);
            if touches && (me.save || candidate.save) {
                return None;
            }
        }
        let Some((_, Some(access))) = accesses.get(index) else {
            continue;
        };
        let written = access
            .writes
            .iter()
            .filter_map(|register| scalar(*register))
            .any(|code| code == me.sgpr || code == sgpr);
        let read = !me.save
            && access
                .reads
                .iter()
                .filter_map(|register| scalar(*register))
                .any(|code| code == sgpr);
        if written || read {
            return None;
        }
    }
    None
}

/// The blocks the program form will have, before it exists.
#[derive(Debug)]
struct Layout {
    /// Each instruction's block.
    block_of: Vec<usize>,
    /// Each block's first instruction, when it has one.
    first: Vec<Option<usize>>,
    /// The exit of the block each instruction ends.
    exits: Vec<Option<Exit>>,
}

impl Layout {
    /// The layout of `instructions` with their `flows`, cut at `leaders`.
    fn of(instructions: &[Instruction], flows: &[Flow], leaders: &[usize]) -> Self {
        let mut first = vec![None; leaders.len()];
        let block_of: Vec<usize> = instructions
            .iter()
            .map(|instruction| {
                let offset = instruction.offset as usize;
                leaders
                    .partition_point(|&leader| leader <= offset)
                    .saturating_sub(1)
            })
            .collect();
        for (at, &block) in block_of.iter().enumerate() {
            if let Some(slot @ None) = first.get_mut(block) {
                *slot = Some(at);
            }
        }
        let exits = (0..instructions.len())
            .map(|at| exit(instructions, flows, leaders, at).ok().flatten())
            .collect();
        Self {
            block_of,
            first,
            exits,
        }
    }

    /// The restores of the lane that candidate `save` of `kept` saves,
    /// that control flow reaches from it before another save of the lane:
    /// to its block's end, then each successor block from its first
    /// instruction, every block once.
    fn life(&self, kept: &[Candidate], at: &[Option<usize>], save: usize) -> Vec<usize> {
        let Some(me) = kept.get(save) else {
            return Vec::new();
        };
        let mut reached = Vec::new();
        let mut visited = vec![false; self.first.len()];
        let mut waiting = vec![(me.at, true)];
        while let Some((mut index, mut leaving)) = waiting.pop() {
            loop {
                let met = kept_at(kept, at, index).filter(|(_, candidate)| {
                    !leaving && candidate.vgpr == me.vgpr && candidate.lane == me.lane
                });
                if let Some((other, candidate)) = met {
                    if candidate.save {
                        break;
                    }
                    reached.push(other);
                }
                leaving = false;
                if let Some(exit) = self.exits.get(index).copied().flatten() {
                    for successor in exit.successors() {
                        if let Some(seen @ false) = visited.get_mut(successor) {
                            *seen = true;
                            if let Some(first) = self.first.get(successor).copied().flatten() {
                                waiting.push((first, false));
                            }
                        }
                    }
                    break;
                }
                if self.block_of.get(index + 1) != self.block_of.get(index) {
                    break;
                }
                index += 1;
            }
        }
        reached
    }
}

/// The representative of `index`, compressing the path.
fn find(root: &mut [usize], index: usize) -> usize {
    let mut top = index;
    while root[top] != top {
        top = root[top];
    }
    let mut at = index;
    while root[at] != top {
        let up = root[at];
        root[at] = top;
        at = up;
    }
    top
}

/// The stores, groups of indices into `kept` that receive one register
/// code, sorted by (VGPR, lane) and first index. Unsplit, every candidate
/// of one (VGPR, lane) is one store; split, each save starts a life that
/// the restores of its lane reached from it join.
fn stores(kept: &[Candidate], split: Option<(&Layout, &[Option<usize>])>) -> Vec<Vec<usize>> {
    let mut root: Vec<usize> = (0..kept.len()).collect();
    match split {
        None => {
            let mut first: BTreeMap<(u8, u8), usize> = BTreeMap::new();
            for (index, candidate) in kept.iter().enumerate() {
                root[index] = *first
                    .entry((candidate.vgpr, candidate.lane))
                    .or_insert(index);
            }
        }
        Some((layout, at)) => {
            for (index, _) in kept
                .iter()
                .enumerate()
                .filter(|(_, candidate)| candidate.save)
            {
                for reached in layout.life(kept, at, index) {
                    let (a, b) = (find(&mut root, index), find(&mut root, reached));
                    root[a.max(b)] = a.min(b);
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..kept.len() {
        let top = find(&mut root, index);
        groups.entry(top).or_default().push(index);
    }
    let mut stores: Vec<Vec<usize>> = groups.into_values().collect();
    stores.sort_by_key(|store| {
        let first = store.first().copied().unwrap_or(0);
        kept.get(first).map_or((0, 0, first), |candidate| {
            (candidate.vgpr, candidate.lane, first)
        })
    });
    stores
}

/// A plan: every store's role and code.
#[derive(Debug, Clone)]
struct Plan {
    /// Each candidate's store.
    store_of: Vec<usize>,
    /// Each store's role.
    roles: Vec<Role>,
    /// Each store's code.
    codes: Vec<u8>,
    /// How many pairs it forms.
    pairs: usize,
}

/// The store that `store` pairs with as its low half: the one holding the
/// distinct partners of all its candidates, of the next lane of the same
/// VGPR and with as many candidates.
fn upper(
    kept: &[Candidate],
    stores: &[Vec<usize>],
    partners: &[Option<usize>],
    store_of: &[usize],
    store: usize,
) -> Option<usize> {
    let members = stores.get(store)?;
    let mut seen = BTreeSet::new();
    let mut home = None;
    for &member in members {
        let partner = partners.get(member).copied().flatten()?;
        if !seen.insert(partner) {
            return None;
        }
        let of = *store_of.get(partner)?;
        if home.is_some_and(|known| known != of) {
            return None;
        }
        home = Some(of);
    }
    let home = home?;
    let highs = stores.get(home)?;
    let lower = kept.get(*members.first()?)?;
    let upper = kept.get(*highs.first()?)?;
    (upper.vgpr == lower.vgpr && upper.lane == lower.lane + 1 && highs.len() == members.len())
        .then_some(home)
}

/// The codes free for parked scalars: s0 to s104 and the trap temporaries
/// the program does not name, and every code from 128 to 254.
fn free_codes(used: &[bool; 128]) -> [bool; 256] {
    let mut free = [false; 256];
    for code in (0..usize::from(PARKABLE)).chain(108..124) {
        free[code] = !used[code];
    }
    for slot in &mut free[128..255] {
        *slot = true;
    }
    free
}

/// The first code `c` with `c` and `c + 1` free: 108 to 122, then 103
/// down to 0, then 128 to 253.
fn pair_code(free: &[bool; 256]) -> Option<u8> {
    (108..=122)
        .chain((0..=103).rev())
        .chain(128..=253)
        .find(|&code: &u8| free[usize::from(code)] && free[usize::from(code) + 1])
}

/// The first free code: 108 to 123, then 104 down to 0, then 128 to 254.
fn single_code(free: &[bool; 256]) -> Option<u8> {
    (108..=123)
        .chain((0..=104).rev())
        .chain(128..=254)
        .find(|&code: &u8| free[usize::from(code)])
}

/// The plan for `stores`: in a wave of 64, pairs formed in store order;
/// stores of one (VGPR, lane) and role share a code, pairs taking theirs
/// first. None when the codes run out.
fn plan(
    kept: &[Candidate],
    stores: &[Vec<usize>],
    partners: &[Option<usize>],
    wave64: bool,
    used: &[bool; 128],
) -> Option<Plan> {
    let mut store_of = vec![0; kept.len()];
    for (store, members) in stores.iter().enumerate() {
        for &member in members {
            store_of[member] = store;
        }
    }
    let mut roles = vec![Role::Single; stores.len()];
    let mut pairs = Vec::new();
    if wave64 {
        for store in 0..stores.len() {
            if roles[store] != Role::Single {
                continue;
            }
            if let Some(high) = upper(kept, stores, partners, &store_of, store) {
                roles[store] = Role::Lower;
                roles[high] = Role::Upper;
                pairs.push((store, high));
            }
        }
    }
    let key = |store: usize, role: Role| {
        let first = stores[store].first().and_then(|&member| kept.get(member));
        first.map_or((0, 0, role), |candidate| {
            (candidate.vgpr, candidate.lane, role)
        })
    };
    let mut free = free_codes(used);
    let mut shared: BTreeMap<(u8, u8, Role), u8> = BTreeMap::new();
    for &(low, high) in &pairs {
        let (low, high) = (key(low, Role::Lower), key(high, Role::Upper));
        if shared.contains_key(&low) {
            continue;
        }
        let code = pair_code(&free)?;
        free[usize::from(code)] = false;
        free[usize::from(code) + 1] = false;
        shared.insert(low, code);
        shared.insert(high, code + 1);
    }
    for (store, role) in roles.iter().enumerate() {
        let single = key(store, *role);
        if shared.contains_key(&single) {
            continue;
        }
        let code = single_code(&free)?;
        free[usize::from(code)] = false;
        shared.insert(single, code);
    }
    let codes = roles
        .iter()
        .enumerate()
        .map(|(store, role)| shared.get(&key(store, *role)).copied())
        .collect::<Option<Vec<u8>>>()?;
    Some(Plan {
        store_of,
        roles,
        codes,
        pairs: pairs.len(),
    })
}

/// Whether a save has a partner but its store is in no pair of `plan`.
fn unpaired(kept: &[Candidate], partners: &[Option<usize>], plan: &Plan) -> bool {
    kept.iter()
        .zip(partners)
        .enumerate()
        .any(|(index, (candidate, partner))| {
            candidate.save
                && partner.is_some()
                && plan
                    .store_of
                    .get(index)
                    .and_then(|&store| plan.roles.get(store))
                    == Some(&Role::Single)
        })
}

/// What each candidate's instruction becomes under `plan`, by instruction
/// index: a lower pair half's move at the later of two saves or the
/// earlier of two restores, `s_nop` at the other, and a single's move.
/// None when a lower candidate has no partner.
fn rewrites(
    kept: &[Candidate],
    partners: &[Option<usize>],
    plan: &Plan,
) -> Option<Vec<(usize, Parked)>> {
    let mut out = Vec::with_capacity(kept.len());
    for (index, candidate) in kept.iter().enumerate() {
        let store = *plan.store_of.get(index)?;
        let code = *plan.codes.get(store)?;
        let dwords = match plan.roles.get(store)? {
            Role::Upper => continue,
            Role::Lower => 2,
            Role::Single => 1,
        };
        let (destination, source) = if candidate.save {
            (code, candidate.sgpr)
        } else {
            (candidate.sgpr, code)
        };
        let moved = Parked::Move {
            destination,
            source,
            dwords,
        };
        if dwords == 1 {
            out.push((candidate.at, moved));
            continue;
        }
        let other = kept.get(partners.get(index).copied().flatten()?)?.at;
        let (here, there) = if candidate.save {
            (other.max(candidate.at), other.min(candidate.at))
        } else {
            (other.min(candidate.at), other.max(candidate.at))
        };
        out.push((here, moved));
        out.push((there, Parked::Nop));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use crate::front::build;
    use crate::front::ir::Program;
    use crate::isa::effects::Register;
    use crate::isa::fields::Field;

    /// `v_writelane_b32 v<vgpr>, s<sgpr>, <lane>`.
    const fn save(vgpr: u32, sgpr: u32, lane: u32) -> [u32; 2] {
        [0xD761_0000 | vgpr, sgpr | ((128 + lane) << 9)]
    }

    /// `v_readlane_b32 s<sgpr>, v<vgpr>, <lane>`.
    const fn restore(sgpr: u32, vgpr: u32, lane: u32) -> [u32; 2] {
        [0xD760_0000 | sgpr, (256 + vgpr) | ((128 + lane) << 9)]
    }

    /// `v_mov_b32 v0, s1`.
    const MOVE_V0: [u32; 1] = [0x7E00_0201];

    /// `v_mov_b32 v1, v0`.
    const READ_V0: [u32; 1] = [0x7E02_0300];

    /// `s_mov_b32 s3, 0`.
    const ZERO_S3: [u32; 1] = [0xBE83_0380];

    /// `s_load_dwordx8 s[0:7], s[2:3], 0x20`.
    const LOAD: [u32; 2] = [0xF40C_0001, 0xFA00_0020];

    /// `s_endpgm`.
    const END: [u32; 1] = [0xBF81_0000];

    /// The program form of the instructions `parts`, 8 VGPRs.
    fn built(parts: &[&[u32]], wave64: bool) -> Program {
        let code: Vec<u8> = parts
            .iter()
            .flat_map(|part| part.iter())
            .flat_map(|word| word.to_le_bytes())
            .collect();
        build(&code, wave64, 8).unwrap()
    }

    /// The names of the program's instructions, block by block.
    fn names(program: &Program) -> Vec<&'static str> {
        program
            .blocks
            .iter()
            .flat_map(|block| block.ops.iter().map(|op| op.machine.name()))
            .collect()
    }

    /// How many of the program's instructions are named `name`.
    fn count(program: &Program, name: &str) -> usize {
        names(program)
            .into_iter()
            .filter(|known| *known == name)
            .count()
    }

    /// A scalar field of `dwords` registers from `code`.
    const fn scalar(code: u8, dwords: u8) -> Field {
        Field::Scalar { code, dwords }
    }

    /// A scalar saved in a lane and restored becomes two scalar moves
    /// through s108 at the original offsets, and the load reads the
    /// restored value.
    #[test]
    fn parks_a_saved_scalar() {
        let program = built(
            &[&save(0, 9, 3), &restore(2, 0, 3), &ZERO_S3, &LOAD, &END],
            false,
        );
        let ops = &program.blocks[0].ops;
        assert_eq!(
            names(&program),
            [
                "s_mov_b32",
                "s_mov_b32",
                "s_mov_b32",
                "s_load_dwordx8",
                "s_endpgm"
            ]
        );
        assert_eq!((ops[0].machine.offset, ops[1].machine.offset), (0, 8));
        assert_eq!(ops[0].fields.destination, Some(scalar(108, 1)));
        assert_eq!(ops[0].fields.sources[0], Some(scalar(9, 1)));
        assert_eq!(ops[1].fields.destination, Some(scalar(2, 1)));
        assert_eq!(ops[1].fields.sources[0], Some(scalar(108, 1)));
        let parked = ops[0].writes[0];
        assert_eq!(ops[1].reads[0], parked);
        let restored = ops[1].writes[0];
        assert_eq!(restored.0, Register::scalar(2));
        assert!(ops[3].reads.contains(&restored));
    }

    /// A VGPR used before its first save still parks its scalars.
    #[test]
    fn parks_late() {
        let program = built(
            &[
                &MOVE_V0,
                &MOVE_V0,
                &save(0, 9, 3),
                &restore(2, 0, 3),
                &ZERO_S3,
                &LOAD,
                &END,
            ],
            false,
        );
        assert_eq!(names(&program)[5], "s_load_dwordx8");
        assert_eq!(count(&program, "v_readlane_b32"), 0);
        assert_eq!(count(&program, "v_writelane_b32"), 0);
    }

    /// A restore before the first save of a VGPR used otherwise, or a use
    /// of it after the restore, keeps the restore a lane read.
    #[test]
    fn keeps_unsafe_lanes() {
        let before = built(
            &[
                &MOVE_V0,
                &MOVE_V0,
                &restore(2, 0, 3),
                &save(0, 9, 3),
                &ZERO_S3,
                &LOAD,
                &END,
            ],
            true,
        );
        assert_eq!(count(&before, "v_readlane_b32"), 1);
        let after = built(
            &[
                &MOVE_V0,
                &MOVE_V0,
                &save(0, 9, 3),
                &restore(2, 0, 3),
                &READ_V0,
                &ZERO_S3,
                &LOAD,
                &END,
            ],
            true,
        );
        assert_eq!(count(&after, "v_readlane_b32"), 1);
    }

    /// A pair parked in lanes 0 and 1, then lane 0 reused for a scalar:
    /// the lives are split so the pair takes two 64-bit moves and the
    /// scalar its own code.
    #[test]
    fn splits_a_reused_lane() {
        let program = built(
            &[
                &save(0, 4, 0),
                &save(0, 5, 1),
                &restore(4, 0, 0),
                &restore(5, 0, 1),
                &save(0, 6, 0),
                &restore(6, 0, 0),
                &END,
            ],
            true,
        );
        assert_eq!(
            names(&program),
            [
                "s_mov_b64",
                "s_mov_b64",
                "s_mov_b32",
                "s_mov_b32",
                "s_endpgm"
            ]
        );
        let ops = &program.blocks[0].ops;
        assert_eq!(ops[0].machine.offset, 8);
        assert_eq!(ops[0].fields.destination, Some(scalar(108, 2)));
        assert_eq!(ops[0].fields.sources[0], Some(scalar(4, 2)));
        assert_eq!(ops[1].machine.offset, 16);
        assert_eq!(ops[1].fields.destination, Some(scalar(4, 2)));
        assert_eq!(ops[1].fields.sources[0], Some(scalar(108, 2)));
        assert_eq!(ops[2].fields.destination, Some(scalar(110, 1)));
        assert_eq!(ops[3].fields.sources[0], Some(scalar(110, 1)));
    }

    /// With a branch between the pair's saves and the scalar's save, the
    /// scalar's restore is reached from both, the lives join, and no
    /// 64-bit move is made.
    #[test]
    fn joined_lives_make_no_pair() {
        let program = built(
            &[
                &save(0, 4, 0),
                &save(0, 5, 1),
                &restore(4, 0, 0),
                &restore(5, 0, 1),
                &[0xBF85_0002],
                &save(0, 6, 0),
                &restore(6, 0, 0),
                &END,
            ],
            true,
        );
        assert_eq!(count(&program, "s_mov_b64"), 0);
        assert_eq!(count(&program, "s_mov_b32"), 6);
        assert_eq!(count(&program, "v_readlane_b32"), 0);
        assert_eq!(count(&program, "v_writelane_b32"), 0);
    }

    /// In a wave of 32 nothing pairs: every save and restore is a 32-bit
    /// move, lanes sharing a code.
    #[test]
    fn wave32_moves_singles() {
        let program = built(
            &[
                &save(0, 4, 0),
                &save(0, 5, 1),
                &restore(4, 0, 0),
                &restore(5, 0, 1),
                &save(0, 6, 0),
                &restore(6, 0, 0),
                &END,
            ],
            false,
        );
        let ops = &program.blocks[0].ops;
        assert_eq!(count(&program, "s_mov_b32"), 6);
        let codes: Vec<Option<Field>> = ops.iter().map(|op| op.fields.destination).collect();
        assert_eq!(
            codes,
            [
                Some(scalar(108, 1)),
                Some(scalar(109, 1)),
                Some(scalar(4, 1)),
                Some(scalar(5, 1)),
                Some(scalar(108, 1)),
                Some(scalar(6, 1)),
                None
            ]
        );
    }
}
