//! Descriptors: where the words of a descriptor an instruction reads come
//! from, made into the handle the host binds and the bytes its address
//! adds to an access. A descriptor built around a root descriptor is the
//! root view the host binds at that parameter in space 1.

use super::attempt::Attempt;
use crate::dxil::{self, Binary};
use crate::emit::binding::HostWord;
use crate::native::{Binding, ResourceKind, RootKind, RootParameter};
use crate::trace::{Address, Base, Role, Source};

/// Why a descriptor built around anything but a root parameter is refused.
const CODE_TABLE: &str = "a descriptor built around a table in the code";

/// Why a write through a root SRV is refused.
const SRV_WRITE: &str = "a write through a root SRV";

/// Why a root view the access cannot use raw or as a constant buffer is
/// refused.
const TYPED_ROOT: &str = "a typed root view";

/// Why a resource descriptor made of constants is refused.
const CONSTANT_RESOURCE: &str = "a constant resource descriptor";

/// Why a descriptor loaded from memory is refused.
const LOADED: &str = "a descriptor loaded from memory";

/// Why a descriptor chosen by control flow is refused.
const BY_FLOW: &str = "a descriptor chosen by control flow";

/// Why a descriptor chosen by a condition is refused.
const BY_CONDITION: &str = "a descriptor chosen by a condition";

/// Why a view a program with a spilled table reaches by address is
/// refused.
const BY_ADDRESS: &str = "a root view reached by address";

/// What an access needs of the resource it goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Need {
    /// Bytes, written as well as read when `unordered`.
    Raw {
        /// Whether the access writes, or the view is one for writing.
        unordered: bool,
    },
    /// Elements of a known stride.
    Structured,
}

/// A resource an access goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Resource {
    /// Its handle.
    pub(super) handle: dxil::Value,
    /// The bytes its descriptor's address adds to the access's offset,
    /// made in the current block; none when it adds none.
    pub(super) offset: Option<dxil::Value>,
}

impl<'a> Attempt<'a> {
    /// Where the words of the descriptor the instruction being lowered
    /// reads as `role` come from; none when the trace does not follow it.
    pub(super) fn descriptor(&self, role: Role) -> Option<&'a Source> {
        let place = *self.descriptors.get(&(self.site, role))?;
        let trace = self.trace;
        trace
            .descriptors
            .get(place)
            .map(|descriptor| &descriptor.source)
    }

    /// The binding the program declares for the resource `source` gives:
    /// for a descriptor built around a root descriptor, that root
    /// descriptor's; for one chosen by flow, a condition or the lanes, its
    /// first choice's, or at a lane join the first choice's that has one.
    pub(super) fn used(&self, source: &Source) -> Option<Binding> {
        match source {
            Source::Built { address, .. } => self.root_binding(self.root_parameter(address)?),
            Source::Join { edges, .. } => edges.first().and_then(|edge| self.used(edge)),
            Source::Select { set, .. } | Source::Lanes { set, .. } => self.used(set),
            Source::LaneJoin { edges, .. } => {
                edges.iter().flatten().find_map(|edge| self.used(edge))
            }
            Source::Constant(_) | Source::Loaded { .. } | Source::Fetched { .. } => None,
        }
    }

    /// The resource `source` gives an access needing `need`.
    ///
    /// # Errors
    ///
    /// Refuses a descriptor built around anything but a root descriptor,
    /// a root view the access needs another kind of, a write through a
    /// root SRV, a root view a program with a spilled table reaches by
    /// address, a resource descriptor made of constants, and descriptors
    /// loaded from memory or chosen by control flow or a condition.
    pub(super) fn resource(
        &mut self,
        source: &Source,
        need: Need,
    ) -> Result<Resource, &'static str> {
        match source {
            Source::Built { address, .. } => self.root_view(address, need),
            Source::Constant(_) => Err(CONSTANT_RESOURCE),
            Source::Loaded { .. } | Source::Fetched { .. } => Err(LOADED),
            Source::Join { .. } | Source::LaneJoin { .. } => Err(BY_FLOW),
            Source::Select { .. } | Source::Lanes { .. } => Err(BY_CONDITION),
        }
    }

    /// The root parameter a built descriptor's `address` counts from.
    fn root_parameter(&self, address: &Address) -> Option<RootParameter> {
        let Base::Parameter(place) = address.base else {
            return None;
        };
        self.native.layout.get(place).copied()
    }

    /// The binding the program declares for the root descriptor
    /// `parameter`: the one at its user data.
    fn root_binding(&self, parameter: RootParameter) -> Option<Binding> {
        if parameter.kind != RootKind::Descriptor {
            return None;
        }
        self.native
            .bindings
            .iter()
            .find(|binding| {
                binding.root == RootKind::Descriptor && binding.user_data == parameter.user_data
            })
            .copied()
    }

    /// The root view a descriptor built around `address` names, for an
    /// access needing `need`: an SRV read raw as a root SRV; a UAV read or
    /// written raw as a root UAV. Its offset is the address's constant and
    /// computed parts, with the root bias of a root UAV.
    ///
    /// # Errors
    ///
    /// Refuses an address in no root parameter, a parameter other than a
    /// root descriptor, a view a program with a spilled table reaches by
    /// address, a write through a root SRV, and any other pairing.
    fn root_view(&mut self, address: &Address, need: Need) -> Result<Resource, &'static str> {
        let parameter = self.root_parameter(address).ok_or(CODE_TABLE)?;
        if parameter.kind != RootKind::Descriptor {
            return Err(TYPED_ROOT);
        }
        let kind = self.root_binding(parameter).map(|binding| binding.kind);
        if self.spilled && matches!(kind, Some(ResourceKind::Srv | ResourceKind::Uav)) {
            return Err(BY_ADDRESS);
        }
        let slot = u32::from(parameter.slot);
        let handle = match (kind, need) {
            (Some(ResourceKind::Srv), Need::Raw { unordered: false }) => self.out.root_srv(slot),
            (Some(ResourceKind::Srv), Need::Raw { unordered: true }) => return Err(SRV_WRITE),
            (Some(ResourceKind::Uav), Need::Raw { .. }) => self.out.root_uav(slot),
            _ => return Err(TYPED_ROOT),
        };
        let mut offset = (address.offset != 0).then(|| self.int(address.offset));
        if let Some(computed) = address.computed {
            let computed = self.number(computed)?;
            offset = Some(self.plus(offset, computed));
        }
        if kind == Some(ResourceKind::Uav) {
            let bias = self.host_word(HostWord::RootViewSkew, slot, 0);
            offset = Some(self.plus(offset, bias));
        }
        Ok(Resource { handle, offset })
    }

    /// `sum + term`, or `term` without a sum, in the current block.
    pub(super) fn plus(&mut self, sum: Option<dxil::Value>, term: dxil::Value) -> dxil::Value {
        match sum {
            Some(sum) => self.binary(Binary::Add, sum, term),
            None => term,
        }
    }
}
