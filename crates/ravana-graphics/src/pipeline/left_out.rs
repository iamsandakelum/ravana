//! Pipelines left out by choice, spec 09 3.18: a record whose stage is one
//! of them is never queued or made, and a draw or dispatch asking for it is
//! dropped and counted. The first reason that applies: a stage named by its
//! short hash in `RAVANA_LEAVE_OUT`, a comma list of 16 hex digits each,
//! others ignored, which by default names the pass that compacts one of the
//! title's heaps on the card, 11.85 ms of the card's time a frame in the
//! first area played, and the pass that mixes heat haze and in-scattered
//! light into the picture, which reads distances the glass pass spoils, and
//! when set, empty or `none` included, names those it lists instead; a
//! program that resolves the hits of traced rays while no structures are
//! built, neither the console builder, `RAVANA_BVH_BUILDER=1`, nor host
//! structures, unless `RAVANA_RT_RESOLVE` is set to anything but 0; and
//! the screen probes' ray activation with
//! `RAVANA_ACTIVATE_RAYS=0`. Programs are known by the length and the
//! FNV-1a 64 of a name a container holds after `CS_`, so no name of the
//! title's sits in the source.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use ravana_core::switches::{Flag, Rule, Text};

use super::Shader;

/// The short hashes left out instead of the defaults, when set.
static LEAVE_OUT: Text = Text::new("RAVANA_LEAVE_OUT");

/// Keeps the hit resolves while the builder is off: set to anything but 0.
static RT_RESOLVE: Flag = Flag::new("RAVANA_RT_RESOLVE", Rule::SetNotZero);

/// Keeps the screen probes' ray activation: on unless 0.
static ACTIVATE_RAYS: Flag = Flag::new("RAVANA_ACTIVATE_RAYS", Rule::OnUnlessZero);

/// The short hashes left out by default.
pub const DEFAULT: [&str; 2] = ["02384a60fda6f2d0", "731a39171b568298"];

/// A program known by the length of its name and the name's FNV-1a 64.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Named {
    /// The name's length in bytes.
    pub length: usize,
    /// The FNV-1a 64 of the name.
    pub hash: u64,
}

/// The program that resolves the hits of traced rays.
pub const HIT_RESOLVE: Named = Named {
    length: 20,
    hash: 0x6854_1240_ea05_c84a,
};

/// The program that activates the screen probes' rays.
pub const PROBE_RAYS: Named = Named {
    length: 28,
    hash: 0x4a10_5f92_c2a3_8ecc,
};

/// The FNV-1a 64 of `bytes`.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Where the name of `named` starts in `container`: each `CS_` whose
/// `length` bytes from there hash to its hash.
pub fn places(container: &[u8], named: Named) -> impl Iterator<Item = usize> + '_ {
    container
        .windows(3)
        .enumerate()
        .filter(|(_, window)| *window == b"CS_")
        .map(|(at, _)| at)
        .filter(move |&at| {
            container
                .get(at..at + named.length)
                .is_some_and(|name| fnv1a(name) == named.hash)
        })
}

/// Whether `container` holds the name of `named` anywhere.
pub fn names(container: &[u8], named: Named) -> bool {
    places(container, named).next().is_some()
}

/// The short hashes `text` lists: 16 hex digits each, trimmed and
/// lowercased, others left out.
pub fn listed(text: &str) -> HashSet<String> {
    text.split(',')
        .map(|entry| entry.trim().to_ascii_lowercase())
        .filter(|entry| entry.len() == 16 && entry.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .collect()
}

/// What leaves a pipeline out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    /// The short hashes left out.
    pub listed: HashSet<String>,
    /// Whether hit resolves are kept.
    pub keep_resolves: bool,
    /// Whether the probes' ray activation is kept.
    pub keep_probe_rays: bool,
    /// The program that resolves hits.
    pub resolve: Named,
    /// The program that activates the probes' rays.
    pub probe_rays: Named,
}

impl Rules {
    /// The rules the switches choose: the short hashes `RAVANA_LEAVE_OUT`
    /// lists when set, else the defaults; hit resolves kept with the
    /// builder, host structures or `RAVANA_RT_RESOLVE`; the probes' rays
    /// unless 0.
    fn chosen() -> &'static Self {
        static CHOSEN: LazyLock<Rules> = LazyLock::new(|| Rules {
            listed: LEAVE_OUT.get().map_or_else(
                || DEFAULT.iter().map(|&short| short.to_owned()).collect(),
                listed,
            ),
            keep_resolves: super::builder::on() || crate::structures::wanted() || RT_RESOLVE.on(),
            keep_probe_rays: ACTIVATE_RAYS.on(),
            resolve: HIT_RESOLVE,
            probe_rays: PROBE_RAYS,
        });
        &CHOSEN
    }

    /// Why a pipeline of `stages` is left out, the first reason that
    /// applies; none for one to make.
    pub fn reason(&self, stages: &[Arc<Shader>]) -> Option<&'static str> {
        if stages
            .iter()
            .any(|shader| self.listed.contains(&shader.short))
        {
            return Some("a program RAVANA_LEAVE_OUT names");
        }
        let compute = || stages.iter().filter(|shader| shader.stage == "compute");
        if !self.keep_resolves && compute().any(|shader| names(&shader.bytes, self.resolve)) {
            return Some("a resolve of traced rays' hits while no structures are built");
        }
        if !self.keep_probe_rays && compute().any(|shader| names(&shader.bytes, self.probe_rays)) {
            return Some("the screen probes' ray activation, switched off");
        }
        None
    }
}

/// Why a pipeline of `stages` is left out by choice as the switches say,
/// the first reason that applies; none for one to make.
pub fn reason(stages: &[Arc<Shader>]) -> Option<&'static str> {
    Rules::chosen().reason(stages)
}

/// Whether traced hits can be resolved against structures on this card:
/// the game's builder runs, host structures are built, or
/// `RAVANA_RT_RESOLVE` keeps the resolves. It asks the card, so only once
/// the host's device is made.
pub fn hits_resolvable() -> bool {
    super::builder::on() || crate::structures::on() || RT_RESOLVE.on()
}

#[cfg(test)]
mod tests;
