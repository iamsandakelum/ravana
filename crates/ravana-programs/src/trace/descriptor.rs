//! Descriptors: where the words an image, buffer or scalar buffer
//! instruction reads as a descriptor come from.

use super::address::Sum;
use super::origin::{inline_integer, inline_value, widened};
use super::{Facts, Origin, Reason, Source, Tracer, read};
use crate::front::ir::{Op, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{Field, NULL};

/// The most joins and selects followed into one descriptor.
pub(super) const LEVELS: usize = 8;

/// The most constant bits stripped from a built descriptor's high dword.
const STRIPS: usize = 64;

/// Dword 1 of a raw buffer descriptor made from a typed one: the stride
/// cleared.
const RAW_STRIDE_MASK: u32 = 0xC000_FFFF;

/// Dword 3 of such a descriptor: the bounds-check bits cleared, then set to
/// check by bytes.
const RAW_KIND_MASK: u32 = 0xCFFF_FFFF;

/// The bounds-check bits that check by bytes.
const RAW_BOUNDS: u32 = 0x3000_0000;

/// The `s_bfe_u32` control that takes the 14-bit stride from dword 1.
const STRIDE_FIELD: u32 = 0x000E_0010;

impl Tracer<'_> {
    /// The origins of the descriptor dwords `field` of `op` names.
    pub(super) fn words(&self, op: &Op, field: Option<Field>) -> Result<Vec<Origin>, Reason> {
        let Some(Field::Scalar { code, dwords }) = field else {
            return Err(Reason::NotInSgprs);
        };
        (0..u16::from(dwords))
            .map(|dword| {
                read(op, Register::scalar(u16::from(code) + dword))
                    .map(|value| self.origin(value))
                    .ok_or(Reason::NotInSgprs)
            })
            .collect()
    }

    /// The loaded words of a typed buffer descriptor the code made raw for
    /// byte accesses: stride cleared, records scaled by it and bounds
    /// checked by bytes.
    pub(super) fn made_raw(&self, words: &[Origin]) -> Option<Vec<Origin>> {
        let &[address, second, third, fourth] = words else {
            return None;
        };
        let stride = self.masked(second, "s_and_b32", RAW_STRIDE_MASK)?;
        let bounded = self.masked(fourth, "s_or_b32", RAW_BOUNDS)?;
        let kind = self.masked(bounded, "s_and_b32", RAW_KIND_MASK)?;
        let records = self.scaled(third, stride)?;
        Some(vec![address, stride, records, kind])
    }

    /// The other operand of the instruction `name` making `origin` from
    /// `constant` and it, in either order.
    fn masked(&self, origin: Origin, name: &str, constant: u32) -> Option<Origin> {
        let op = self.made_by(origin, name)?;
        let first = self.operand(op, 0, 0)?;
        let second = self.operand(op, 1, 0)?;
        let constant = Origin::Constant(constant);
        if second == constant {
            Some(first)
        } else if first == constant {
            Some(second)
        } else {
            None
        }
    }

    /// The records `origin` scales by the stride `stride` holds, at least
    /// one: `s_mul_i32(records, s_max_u32(s_bfe_u32(stride, field), 1))`.
    fn scaled(&self, origin: Origin, stride: Origin) -> Option<Origin> {
        let op = self.made_by(origin, "s_mul_i32")?;
        let first = self.operand(op, 0, 0)?;
        let second = self.operand(op, 1, 0)?;
        [(first, second), (second, first)]
            .into_iter()
            .find(|&(_, factor)| self.is_stride(factor, stride))
            .map(|(records, _)| records)
    }

    /// Whether `factor` is the stride in `stride`, at least one.
    fn is_stride(&self, factor: Origin, stride: Origin) -> bool {
        let Some(field) = self.masked(factor, "s_max_u32", 1) else {
            return false;
        };
        let Some(op) = self.made_by(field, "s_bfe_u32") else {
            return false;
        };
        self.operand(op, 0, 0) == Some(stride)
            && self.operand(op, 1, 0) == Some(Origin::Constant(STRIDE_FIELD))
    }

    /// Where descriptor words `words` come from, in a lane meeting
    /// `facts`, `resolving` holding the joins being followed and `depth`
    /// the joins and selects followed.
    pub(super) fn classify(
        &mut self,
        words: &[Origin],
        facts: &Facts,
        resolving: &mut Vec<usize>,
        depth: usize,
    ) -> Result<Source, Reason> {
        if let Some(source) = self.joined(words, facts, resolving, depth)? {
            return Ok(source);
        }
        if let Some(source) = self.selected(words, facts, resolving, depth)? {
            return Ok(source);
        }
        if let Some(source) = self.first_lane(words, facts, resolving, depth)? {
            return Ok(source);
        }
        let constants: Option<Vec<u32>> = words
            .iter()
            .map(|word| match *word {
                Origin::Constant(constant) => Some(constant),
                Origin::Value(_) => None,
            })
            .collect();
        if let Some(constants) = constants {
            return Ok(Source::Constant(constants));
        }
        if let Some(source) = self.loaded(words) {
            return Ok(source);
        }
        if let Some(source) = self.built(words)? {
            return Ok(source);
        }
        if words.iter().any(|&word| self.loaded_by(word).is_some()) {
            Err(Reason::ChangedAfterLoading)
        } else {
            Err(Reason::NeitherLoadedNorBuilt)
        }
    }

    /// One source for each edge into the join some words are phis of.
    fn joined(
        &mut self,
        words: &[Origin],
        facts: &Facts,
        resolving: &mut Vec<usize>,
        depth: usize,
    ) -> Result<Option<Source>, Reason> {
        let Some(block) = self.join_of(words)? else {
            return Ok(None);
        };
        if resolving.contains(&block) {
            return Err(Reason::InLoop);
        }
        if depth >= LEVELS {
            return Err(Reason::TooDeep);
        }
        let program = self.program;
        let edges = program
            .blocks
            .get(block)
            .map_or(0, |body| body.predecessors.len());
        resolving.push(block);
        let mut sources = Vec::with_capacity(edges);
        let mut failure = None;
        for edge in 0..edges {
            let across = self.across(words, block, edge);
            match self.classify(&across, facts, resolving, depth + 1) {
                Ok(source) => sources.push(source),
                Err(reason) => {
                    failure = Some(reason);
                    break;
                }
            }
        }
        let found = match failure {
            None => Ok(Some(Source::Join {
                block,
                edges: sources,
            })),
            Some(reason) => self
                .only_source(words, block, facts, resolving, depth, &sources)
                .map(Some)
                .ok_or(reason),
        };
        resolving.pop();
        found
    }

    /// The block whose phis some of `words` are, if any.
    pub(super) fn join_of(&self, words: &[Origin]) -> Result<Option<usize>, Reason> {
        let mut found = None;
        for &word in words {
            if let Some((block, _)) = self.phi_of(word) {
                match found {
                    None => found = Some(block),
                    Some(other) if other == block => {}
                    Some(_) => return Err(Reason::SeveralJoins),
                }
            }
        }
        Ok(found)
    }

    /// `words` as they come in over edge `edge` of `block`: its phis
    /// replaced by their arguments' origins.
    fn across(&self, words: &[Origin], block: usize, edge: usize) -> Vec<Origin> {
        words
            .iter()
            .map(|&word| match self.phi_of(word) {
                Some((join, phi)) if join == block => phi
                    .arguments
                    .get(edge)
                    .map_or(word, |&argument| self.origin(argument)),
                _ => word,
            })
            .collect()
    }

    /// The source over the one edge of `block` a lane meeting `facts` can
    /// come by, when it classifies and can be made anywhere; `sources`
    /// holds the edges classified so far.
    fn only_source(
        &mut self,
        words: &[Origin],
        block: usize,
        facts: &Facts,
        resolving: &mut Vec<usize>,
        depth: usize,
        sources: &[Source],
    ) -> Option<Source> {
        let edge = self.only_edge(block, facts)?;
        let source = if let Some(source) = sources.get(edge) {
            source.clone()
        } else {
            let across = self.across(words, block, edge);
            self.classify(&across, facts, resolving, depth + 1).ok()?
        };
        self.anywhere(&source).then_some(source)
    }

    /// Whether `source` can be made at any point of the program: constants,
    /// a built descriptor with no computed part, or one loaded from an
    /// address with none.
    fn anywhere(&mut self, source: &Source) -> bool {
        match source {
            Source::Constant(_) => true,
            Source::Built { address, .. } => address.computed.is_none(),
            Source::Loaded { load, .. } => self
                .scalar_address(*load, false)
                .is_ok_and(|address| address.computed.is_none()),
            _ => false,
        }
    }

    /// One source or another by the SCC value that selects some words.
    fn selected(
        &mut self,
        words: &[Origin],
        facts: &Facts,
        resolving: &mut Vec<usize>,
        depth: usize,
    ) -> Result<Option<Source>, Reason> {
        let mut condition = None;
        let mut set = words.to_vec();
        let mut clear = words.to_vec();
        for (index, &word) in words.iter().enumerate() {
            let Some((scc, on, off)) = self.select_dword(word) else {
                continue;
            };
            match condition {
                None => condition = Some(scc),
                Some(other) if other == scc => {}
                Some(_) => return Err(Reason::SeveralConditions),
            }
            set[index] = on;
            clear[index] = off;
        }
        let Some(condition) = condition else {
            return Ok(None);
        };
        if depth >= LEVELS {
            return Err(Reason::TooDeep);
        }
        let set = self.classify(&set, facts, resolving, depth + 1)?;
        let clear = self.classify(&clear, facts, resolving, depth + 1)?;
        Ok(Some(Source::Select {
            condition,
            set: Box::new(set),
            clear: Box::new(clear),
        }))
    }

    /// The SCC value an `s_cselect_*` or `s_cmov_*` writing `word` reads,
    /// and the word when it is set and when it is clear.
    fn select_dword(&self, word: Origin) -> Option<(Value, Origin, Origin)> {
        let Origin::Value(value) = word else {
            return None;
        };
        let (op, dword) = self.result(value)?;
        let name = op.machine.name();
        let wide = name.ends_with("_b64");
        let scc = read(op, Register::SCC)?;
        match name {
            "s_cselect_b32" | "s_cselect_b64" => Some((
                scc,
                self.select_operand(op, 0, dword, wide)?,
                self.select_operand(op, 1, dword, wide)?,
            )),
            "s_cmov_b32" | "s_cmov_b64" => {
                let Some(Field::Scalar { code, .. }) = op.fields.destination else {
                    return None;
                };
                let old = read(op, Register::scalar(u16::from(code) + dword))?;
                Some((
                    scc,
                    self.select_operand(op, 0, dword, wide)?,
                    self.origin(old),
                ))
            }
            _ => None,
        }
    }

    /// Dword `dword` of source `index` of a select 64 bits wide when
    /// `wide`; none for a 64-bit literal or inline float.
    fn select_operand(&self, op: &Op, index: usize, dword: u16, wide: bool) -> Option<Origin> {
        match op.fields.sources.get(index).copied().flatten()? {
            Field::Scalar { code, .. } if code == NULL => Some(Origin::Constant(0)),
            Field::Scalar { code, .. } => {
                read(op, Register::scalar(u16::from(code) + dword)).map(|value| self.origin(value))
            }
            Field::Inline(code) if !wide => inline_value(code).map(Origin::Constant),
            Field::Literal(literal) if !wide => Some(Origin::Constant(literal)),
            Field::Inline(code) => {
                inline_integer(code).map(|value| Origin::Constant(widened(value, dword)))
            }
            _ => None,
        }
    }

    /// The source of words that are all first-lane reads: kept per lane,
    /// or traced per lane.
    fn first_lane(
        &mut self,
        words: &[Origin],
        facts: &Facts,
        resolving: &mut Vec<usize>,
        depth: usize,
    ) -> Result<Option<Source>, Reason> {
        let reads: Vec<Value> = words
            .iter()
            .filter_map(|&word| self.first_lane_read(word))
            .collect();
        if reads.is_empty() {
            return Ok(None);
        }
        if reads.len() < words.len() {
            return Err(Reason::PartlyFirstLane);
        }
        if let Some(source) = self.kept_per_lane(words) {
            return Ok(Some(source));
        }
        let lanes: Vec<Origin> = reads
            .iter()
            .map(|&read| {
                self.first_lane_source(read)
                    .map(Origin::Value)
                    .ok_or(Reason::PartlyFirstLane)
            })
            .collect::<Result<_, _>>()?;
        self.per_lane(&lanes, facts, resolving, depth).map(Some)
    }

    /// The load of consecutive dwords `words` are.
    fn loaded(&self, words: &[Origin]) -> Option<Source> {
        let (load, first) = self.loaded_by(*words.first()?)?;
        let mut expected = first;
        for &word in words.get(1..)? {
            expected = expected.checked_add(1)?;
            if self.loaded_by(word)? != (load, expected) {
                return None;
            }
        }
        Some(Source::Loaded { load, first })
    }

    /// A buffer descriptor built around an address: four words, the last
    /// two constant.
    fn built(&mut self, words: &[Origin]) -> Result<Option<Source>, Reason> {
        let &[low, high, Origin::Constant(third), Origin::Constant(fourth)] = words else {
            return Ok(None);
        };
        let (high, bits) = self.stripped(high);
        let address = self.address(low, high, Sum::default())?;
        Ok(Some(Source::Built {
            address,
            bits,
            words: [third, fourth],
        }))
    }

    /// `high` with the constant bits `s_or_b32` and `s_bitset1_b32` set in
    /// it taken off, and those bits.
    fn stripped(&self, high: Origin) -> (Origin, u32) {
        let mut current = high;
        let mut bits = 0;
        for _ in 0..STRIPS {
            if let Some(op) = self.made_by(current, "s_or_b32") {
                match (self.operand(op, 0, 0), self.operand(op, 1, 0)) {
                    (Some(rest), Some(Origin::Constant(set)))
                    | (Some(Origin::Constant(set)), Some(rest)) => {
                        bits |= set;
                        current = rest;
                        continue;
                    }
                    _ => break,
                }
            }
            if let Some(op) = self.made_by(current, "s_bitset1_b32") {
                let Some(Origin::Constant(bit)) = self.operand(op, 0, 0) else {
                    break;
                };
                let Some(Field::Scalar { code, .. }) = op.fields.destination else {
                    break;
                };
                let Some(old) = read(op, Register::scalar(u16::from(code))) else {
                    break;
                };
                bits |= 1 << (bit & 31);
                current = self.origin(old);
                continue;
            }
            break;
        }
        (current, bits)
    }
}
