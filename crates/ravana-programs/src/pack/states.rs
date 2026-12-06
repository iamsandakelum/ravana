//! The fixed-function states of the shader pack's graphics entries. The
//! pack names each entry's depth-stencil, rasteriser and blend state only by
//! `CityHash64` of the title's compact description of it; a description is
//! found by hashing candidates until one gives the name: every description
//! the databases' effects hold, then those an entry's register image gives,
//! the fields the hardware does not keep tried in turn, then for the
//! rasteriser and the depth-stencil the usual values of every field.
//!
//! Compact layouts, D3D12's enumerations throughout:
//!
//! ```text
//! depth-stencil  0 depth on, 1 depth writes, 2 depth func, 3 stencil on,
//!                4 read mask, 5 write mask, 6 to 9 the front face's fail,
//!                depth-fail and pass ops and func, 10 to 13 the back's,
//!                14 a flag, 15 the depth-bounds test, 18 a back read
//!                mask, 22 and 23 both 1
//! rasteriser     0 fill, 1 cull, 2 front counter-clockwise, 3 i8 depth
//!                bias, 4 f32 its clamp, 8 f32 the slope's, 12 depth clip,
//!                14 multisample, 15 bit 0 antialiased lines, bit 1
//!                conservative
//! blend          0 alpha to coverage, 1 independent, then from 4 eight
//!                targets: enable, source, destination, op, alpha source,
//!                alpha destination, alpha op, write mask
//! ```

use std::collections::{HashMap, HashSet};

use super::city::city64;
use super::description::target_formats;
use super::effects::States;
use super::{Graphics, Pack};

/// A compact depth-stencil description's bytes.
pub const DEPTH: usize = 24;

/// A compact rasteriser description's bytes.
pub const RASTER: usize = 16;

/// A compact blend description's bytes.
pub const BLEND: usize = 68;

/// A blend target as D3D12 defaults it: off, one, zero, add, one, zero,
/// add, writing every channel.
const DEFAULT_TARGET: [u8; 8] = [0, 2, 1, 1, 2, 1, 1, 15];

/// Where a description was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Source {
    /// An effect of the databases holds it.
    Databases,
    /// An entry's register image gives it.
    Registers,
    /// The usual values of every field give it.
    Enumerated,
}

/// The descriptions found for the pack's state names.
#[derive(Debug, Default)]
pub struct Named {
    /// Depth-stencils by name.
    pub depth: HashMap<u64, [u8; DEPTH]>,
    /// Rasterisers by name.
    pub raster: HashMap<u64, [u8; RASTER]>,
    /// Blends by name.
    pub blend: HashMap<u64, [u8; BLEND]>,
    /// Where each was found, by name.
    pub sources: HashMap<u64, Source>,
}

/// The names still to find, by kind.
struct Wanted {
    /// Depth-stencils.
    depth: HashSet<u64>,
    /// Rasterisers.
    raster: HashSet<u64>,
    /// Blends.
    blend: HashSet<u64>,
}

impl Named {
    /// The descriptions behind what it can of `pack`'s state names, from
    /// the databases' `effects` and the pack itself.
    pub fn find(pack: &Pack<'_>, effects: &[States<'_>]) -> Self {
        let mut wanted = Wanted {
            depth: pack
                .graphics()
                .map(|entry| entry.depth_stencil_hash)
                .collect(),
            raster: pack.graphics().map(|entry| entry.rasterizer_hash).collect(),
            blend: pack.graphics().map(|entry| entry.blend_hash).collect(),
        };
        let mut named = Self::default();
        for states in effects {
            for &bytes in &states.depth_stencils {
                named.try_depth(&mut wanted, bytes, Source::Databases);
            }
            for &bytes in &states.rasterizers {
                named.try_raster(&mut wanted, bytes, Source::Databases);
            }
            for &bytes in &states.blends {
                named.try_blend(&mut wanted, bytes, Source::Databases);
            }
        }
        named.by_registers(&mut wanted, pack);
        if !wanted.depth.is_empty() {
            depth_space(|bytes| named.try_depth(&mut wanted, &bytes, Source::Enumerated));
        }
        if !wanted.raster.is_empty() {
            raster_space(|bytes| named.try_raster(&mut wanted, &bytes, Source::Enumerated));
        }
        named
    }

    /// Keeps `bytes` as a depth-stencil if its name is wanted.
    fn try_depth(&mut self, wanted: &mut Wanted, bytes: &[u8], source: Source) {
        if let Some(name) = take(&mut self.depth, &mut wanted.depth, bytes) {
            self.sources.insert(name, source);
        }
    }

    /// Keeps `bytes` as a rasteriser if its name is wanted.
    fn try_raster(&mut self, wanted: &mut Wanted, bytes: &[u8], source: Source) {
        if let Some(name) = take(&mut self.raster, &mut wanted.raster, bytes) {
            self.sources.insert(name, source);
        }
    }

    /// Keeps `bytes` as a blend if its name is wanted.
    fn try_blend(&mut self, wanted: &mut Wanted, bytes: &[u8], source: Source) {
        if let Some(name) = take(&mut self.blend, &mut wanted.blend, bytes) {
            self.sources.insert(name, source);
        }
    }

    /// The descriptions the entries' register images give, each image
    /// tried once for the names its entry still wants.
    fn by_registers(&mut self, wanted: &mut Wanted, pack: &Pack<'_>) {
        let mut tried = HashSet::new();
        let mut tried_raster = HashSet::new();
        for entry in pack.graphics() {
            if wanted.raster.contains(&entry.rasterizer_hash)
                && let Some(words) = raster_words(entry.packet)
                && tried_raster.insert((entry.rasterizer_hash, words))
            {
                raster_candidates(words, |bytes| {
                    self.try_raster(wanted, &bytes, Source::Registers);
                });
            }
            let (Some(words), Some(formats)) = (state_words(entry.packet), target_formats(&entry))
            else {
                continue;
            };
            if !tried.insert((entry.depth_stencil_hash, entry.blend_hash, formats, words)) {
                continue;
            }
            if wanted.depth.contains(&entry.depth_stencil_hash) {
                depth_candidates(&words, |bytes| {
                    self.try_depth(wanted, &bytes, Source::Registers);
                });
            }
            if wanted.blend.contains(&entry.blend_hash) {
                blend_candidates(&words, formats, |bytes| {
                    self.try_blend(wanted, &bytes, Source::Registers);
                });
            }
        }
    }

    /// Whether every state of `entry` is named.
    pub fn names(&self, entry: &Graphics<'_>) -> bool {
        self.depth.contains_key(&entry.depth_stencil_hash)
            && self.raster.contains_key(&entry.rasterizer_hash)
            && self.blend.contains_key(&entry.blend_hash)
    }
}

/// Keeps `bytes` in `named` when its name is in `wanted`, taking it out:
/// the name kept.
fn take<const N: usize>(
    named: &mut HashMap<u64, [u8; N]>,
    wanted: &mut HashSet<u64>,
    bytes: &[u8],
) -> Option<u64> {
    let bytes = <[u8; N]>::try_from(bytes).ok()?;
    let name = city64(&bytes);
    wanted.remove(&name).then(|| {
        named.insert(name, bytes);
        name
    })
}

/// The slope biases tried with each integer depth bias.
const SLOPES: [f32; 29] = [
    0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 8.0, 10.0, 16.0, 0.25, 0.1, 0.01, 0.001, -0.5,
    -1.0, -1.5, -2.0, -4.0, 0.75, 1.25, 6.0, 7.0, 20.0, 32.0, 64.0, 100.0,
];

/// Every rasteriser of the usual values, given to `each`: both fills,
/// every cull, both windings, the four flags at the tail, and with each
/// integer depth bias every slope of [`SLOPES`].
fn raster_space(mut each: impl FnMut([u8; RASTER])) {
    let mut biases: Vec<i8> = (-16..=16).collect();
    biases.extend([-128, 127, 100, -100, 50, -50, 64, -64, 32, -32]);
    for fill in [2, 3] {
        for cull in [1, 2, 3] {
            for counter_clockwise in [0, 1] {
                for tail in 0..32_u8 {
                    let mut bytes = [0_u8; RASTER];
                    bytes[..3].copy_from_slice(&[fill, cull, counter_clockwise]);
                    bytes[12..].copy_from_slice(&[
                        tail & 1,
                        tail >> 1 & 1,
                        tail >> 2 & 1,
                        tail >> 3,
                    ]);
                    each(bytes);
                    for &bias in &biases {
                        for slope in SLOPES {
                            if bias == 0 && slope == 0.0 {
                                continue;
                            }
                            bytes[3] = bias.cast_unsigned();
                            bytes[8..12].copy_from_slice(&slope.to_le_bytes());
                            each(bytes);
                        }
                    }
                }
            }
        }
    }
}

/// The stencil masks tried.
const MASKS: [u8; 19] = [
    0xFF, 0x0F, 0xF0, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x03, 0x07, 0x0C, 0x30, 0xC0,
    0x00, 0x7F, 0xFE,
];

/// Every depth-stencil of the usual values, given to `each`: depth on or
/// off, writing or not, every func; the stencil off, or on with both faces
/// alike for every mask pair, op triple and func.
fn depth_space(mut each: impl FnMut([u8; DEPTH])) {
    for enable in [0, 1] {
        for write in [0, 1] {
            for func in 1..=8 {
                for tail in [[1, 1], [0, 0], [1, 0], [0, 1]] {
                    let mut bytes = [0_u8; DEPTH];
                    bytes[..14].copy_from_slice(&[
                        enable, write, func, 0, 0xFF, 0xFF, 1, 1, 1, 8, 1, 1, 1, 8,
                    ]);
                    bytes[22..].copy_from_slice(&tail);
                    each(bytes);
                }
                for read in MASKS {
                    for written in MASKS {
                        for ops in 0..27_u8 {
                            for stencil_func in 1..=8 {
                                let face =
                                    [ops % 3 + 1, ops / 3 % 3 + 1, ops / 9 + 1, stencil_func];
                                let mut bytes = [0_u8; DEPTH];
                                bytes[..6]
                                    .copy_from_slice(&[enable, write, func, 1, read, written]);
                                bytes[6..10].copy_from_slice(&face);
                                bytes[10..14].copy_from_slice(&face);
                                bytes[22..].copy_from_slice(&[1, 1]);
                                each(bytes);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The dword of `packet` at `at`.
fn word(packet: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(packet.get(at..at + 4)?.try_into().ok()?))
}

/// Where the fixed part of a register image starts: 0x74 in a vertex
/// shader's image (dword 1 is 4), 0xC8 in a geometry or mesh shader's.
fn fixed_part(packet: &[u8]) -> Option<usize> {
    Some(if word(packet, 4)? == 4 { 0x74 } else { 0xC8 })
}

/// The depth, stencil and blend registers of a register image, 0x44 bytes
/// into its fixed part: depth control, stencil control, the front and back
/// stencil masks and references, a word not read here, the target mask,
/// then the eight targets' blend controls.
fn state_words(packet: &[u8]) -> Option<[u32; 14]> {
    let base = fixed_part(packet)?;
    let mut words = [0; 14];
    for (place, value) in words.iter_mut().enumerate() {
        *value = word(packet, base + 0x44 + 4 * place)?;
    }
    Some(words)
}

/// The rasteriser's registers of a register image: clip control, the mode
/// word, the bias clamp, the slope scale and the bias.
fn raster_words(packet: &[u8]) -> Option<[u32; 5]> {
    let base = fixed_part(packet)?;
    Some([
        word(packet, base + 0x28)?,
        word(packet, base + 0x2C)?,
        word(packet, base + 0x38)?,
        word(packet, base + 0x3C)?,
        word(packet, base + 0x40)?,
    ])
}

/// The rasterisers a register image gives, to `each`: cull, winding,
/// depth clip and the three bias fields from it (the slope in sixteenths of
/// a pixel, the bias as a float), the fill and the tail's flags tried in
/// turn.
fn raster_candidates(
    [clip, mode, clamp, slope, bias]: [u32; 5],
    mut each: impl FnMut([u8; RASTER]),
) {
    let depth_clip = match clip >> 26 & 3 {
        0 => 1,
        3 => 0,
        _ => return,
    };
    let Ok(cull) = u8::try_from((mode & 3) + 1) else {
        return;
    };
    let counter_clockwise = u8::from(mode >> 2 & 1 == 0);
    let slope = f32::from_bits(slope) / 16.0;
    let bias = f32::from_bits(bias);
    if cull > 3
        || !f32::from_bits(clamp).is_finite()
        || !slope.is_finite()
        || !(-128.0..=127.0).contains(&bias)
        || bias.fract() != 0.0
    {
        return;
    }
    let mut bytes = [0_u8; RASTER];
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a whole number in i8's range, checked above"
    )]
    let bias = bias as i8;
    bytes[1..4].copy_from_slice(&[cull, counter_clockwise, bias.cast_unsigned()]);
    bytes[4..8].copy_from_slice(&clamp.to_le_bytes());
    bytes[8..12].copy_from_slice(&slope.to_le_bytes());
    bytes[12] = depth_clip;
    for fill in [2, 3] {
        bytes[0] = fill;
        for flags in 0..16_u8 {
            bytes[13..16].copy_from_slice(&[flags & 1, flags >> 1 & 1, flags >> 2]);
            each(bytes);
        }
    }
}

/// A hardware compare function as D3D12's.
fn func(value: u32) -> u8 {
    u8::try_from(value & 7).map_or(1, |low| low + 1)
}

/// A hardware stencil op as D3D12's, one not known as keep.
const fn stencil_op(value: u32) -> u8 {
    match value & 15 {
        1 => 2,
        3 | 4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        _ => 1,
    }
}

/// The depth-stencils a register image's `words` give, to `each`: what
/// the depth and stencil controls keep, with what they do not (the depth
/// func and writes with depth off, a face the stencil leaves alone, the
/// masks of a stencil that writes nothing, the flag and the bounds test)
/// tried in turn.
fn depth_candidates(words: &[u32; 14], mut each: impl FnMut([u8; DEPTH])) {
    let [control, stencil, mask, back_mask, ..] = *words;
    let stencil_on = u8::from(control & 1 != 0);
    let depth_on = control >> 1 & 1 != 0;
    let off = [1, 1, 1, 8];
    let front = [
        stencil_op(stencil),
        stencil_op(stencil >> 8),
        stencil_op(stencil >> 4),
        func(control >> 8),
    ];
    let back = if control >> 7 & 1 == 0 {
        front
    } else {
        [
            stencil_op(stencil >> 12),
            stencil_op(stencil >> 20),
            stencil_op(stencil >> 16),
            func(control >> 20),
        ]
    };
    let (enables, writes, funcs): (&[u8], &[u8], Vec<u8>) = if depth_on {
        (
            &[1],
            &[u8::from(control >> 2 & 1 != 0)],
            vec![func(control >> 4)],
        )
    } else {
        (&[0, 1], &[0, 1], (1..=8).collect())
    };
    let mut faces = vec![(front, back), (front, off)];
    if stencil_on == 0 {
        faces.push((off, off));
    }
    faces.sort_unstable();
    faces.dedup();
    let [_, read, write, _] = mask.to_le_bytes();
    let [_, back_read, _, _] = back_mask.to_le_bytes();
    let mut masks = vec![(read, write)];
    if write == 0 {
        masks.extend([(read, 0xFF), (read, read)]);
    }
    if stencil_on == 0 {
        masks.push((0xFF, 0xFF));
    }
    masks.sort_unstable();
    masks.dedup();
    for &enable in enables {
        for &write_on in writes {
            for &depth_func in &funcs {
                for &(front, back) in &faces {
                    for &(read, written) in &masks {
                        let mut bytes = [0_u8; DEPTH];
                        bytes[..6].copy_from_slice(&[
                            enable, write_on, depth_func, stencil_on, read, written,
                        ]);
                        bytes[6..10].copy_from_slice(&front);
                        bytes[10..14].copy_from_slice(&back);
                        bytes[22..].copy_from_slice(&[1, 1]);
                        for flags in 0..4_u8 {
                            bytes[14] = flags & 1;
                            bytes[15] = flags >> 1;
                            each(bytes);
                            if back_read != 0 && back_read == read {
                                bytes[18] = back_read;
                                each(bytes);
                                bytes[18] = 0;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A hardware blend factor as D3D12's.
fn factor(value: u32) -> Option<u8> {
    match value & 31 {
        value @ (0..=10 | 13..=20) => u8::try_from(value).ok().map(|low| low + 1),
        _ => None,
    }
}

/// A hardware blend function as D3D12's.
const fn combine(value: u32) -> Option<u8> {
    match value & 7 {
        0 => Some(1),
        1 => Some(2),
        4 => Some(3),
        2 => Some(4),
        3 => Some(5),
        _ => None,
    }
}

/// The compact targets one blend control with write mask `mask` gives: a
/// target that blends from its factors and functions, its alpha's own or
/// the colour's, each alpha factor with its colour twin D3D12 also names
/// it by; one that does not, the defaults and the common factors.
fn blend_target(control: u32, mask: u8) -> Vec<[u8; 8]> {
    if control >> 30 & 1 == 0 {
        return [
            [2, 1, 1, 2, 1, 1],
            [5, 6, 1, 2, 1, 1],
            [5, 6, 1, 2, 2, 1],
            [5, 6, 1, 2, 6, 1],
            [5, 6, 1, 5, 6, 1],
            [2, 2, 1, 2, 2, 1],
            [2, 6, 1, 2, 6, 1],
            [1, 1, 1, 1, 1, 1],
        ]
        .map(|factors| {
            [
                0, factors[0], factors[1], factors[2], factors[3], factors[4], factors[5], mask,
            ]
        })
        .to_vec();
    }
    let colour = (factor(control), combine(control >> 5), factor(control >> 8));
    let alpha = if control >> 29 & 1 == 0 {
        colour
    } else {
        (
            factor(control >> 16),
            combine(control >> 21),
            factor(control >> 24),
        )
    };
    let (
        (Some(source), Some(op), Some(destination)),
        (Some(alpha_source), Some(alpha_op), Some(alpha_destination)),
    ) = (colour, alpha)
    else {
        return Vec::new();
    };
    let twins = |factor: u8| -> Vec<u8> {
        let named = [(3, 5), (4, 6), (9, 7), (10, 8), (16, 18), (17, 19)];
        std::iter::once(factor)
            .chain(
                named
                    .iter()
                    .filter(|pair| pair.1 == factor)
                    .map(|pair| pair.0),
            )
            .collect()
    };
    let mut out = Vec::new();
    for alpha_source in twins(alpha_source) {
        for &alpha_destination in &twins(alpha_destination) {
            out.push([
                1,
                source,
                destination,
                op,
                alpha_source,
                alpha_destination,
                alpha_op,
                mask,
            ]);
        }
    }
    out
}

/// The blends a register image's `words` give with target formats
/// `formats`, to `each`: each target's candidates from its control and
/// mask, a target with no format also written off or whole or as the first
/// target's mask, and the defaults; then shared targets, or independent ones
/// from each target's first candidate with one target changed at a time.
fn blend_candidates(words: &[u32; 14], formats: [u8; 8], mut each: impl FnMut([u8; BLEND])) {
    let target_mask = words[5];
    let targets: Vec<Vec<[u8; 8]>> = (0..8)
        .map(|place| {
            let control = words[6 + place];
            let own = u8::try_from(target_mask >> (4 * place) & 15).unwrap_or(15);
            let mut masks = vec![own];
            if formats[place] == 0 {
                masks.extend([0, 15]);
                if place > 0 {
                    masks.push(u8::try_from(target_mask & 15).unwrap_or(15));
                }
                masks.sort_unstable();
                masks.dedup();
            }
            let mut found: Vec<[u8; 8]> = masks
                .iter()
                .flat_map(|&mask| blend_target(control, mask))
                .collect();
            if formats[place] == 0 {
                let mut cleared = DEFAULT_TARGET;
                cleared[7] = 0;
                found.extend([DEFAULT_TARGET, cleared]);
            }
            found
        })
        .collect();
    if targets.iter().any(Vec::is_empty) {
        return;
    }
    let made = |head: [u8; 4], chosen: &[[u8; 8]]| {
        let mut bytes = [0_u8; BLEND];
        bytes[..4].copy_from_slice(&head);
        for (place, target) in chosen.iter().enumerate() {
            bytes[4 + 8 * place..12 + 8 * place].copy_from_slice(target);
        }
        bytes
    };
    for independent in [0, 1] {
        for coverage in [0, 1] {
            let head = [coverage, independent, 0, 0];
            if independent == 1 {
                independent_blends(&targets, formats, head, &made, &mut each);
            } else {
                shared_blends(&targets[0], head, &made, &mut each);
            }
        }
    }
}

/// The blends of independent targets, to `each`: each target's first
/// candidate, with the targets that have no format at D3D12's default,
/// writing nothing up to some target and everything from there; then one
/// target changed to each of its candidates.
fn independent_blends(
    targets: &[Vec<[u8; 8]>],
    formats: [u8; 8],
    head: [u8; 4],
    made: &impl Fn([u8; 4], &[[u8; 8]]) -> [u8; BLEND],
    each: &mut impl FnMut([u8; BLEND]),
) {
    let first: Vec<[u8; 8]> = targets.iter().map(|found| found[0]).collect();
    let mut bases = vec![first.clone()];
    for split in 0..=8 {
        let mut base = first.clone();
        for (place, target) in base
            .iter_mut()
            .enumerate()
            .filter(|(place, _)| formats[*place] == 0)
        {
            *target = DEFAULT_TARGET;
            target[7] = if place < split { 0 } else { 15 };
        }
        bases.push(base);
    }
    for base in &bases {
        each(made(head, base));
        for (place, found) in targets.iter().enumerate() {
            for &target in found {
                let mut chosen = base.clone();
                chosen[place] = target;
                each(made(head, &chosen));
            }
        }
    }
}

/// The blends of shared targets, to `each`: every target the first's
/// candidate, or the first few it and the rest a target that writes or
/// blends nothing in one of the ways the title leaves them.
fn shared_blends(
    first: &[[u8; 8]],
    head: [u8; 4],
    made: &impl Fn([u8; 4], &[[u8; 8]]) -> [u8; BLEND],
    each: &mut impl FnMut([u8; BLEND]),
) {
    for &target in first {
        each(made(head, &[target; 8]));
        let mut kept_off = target;
        kept_off[7] = 0;
        let mut default_off = DEFAULT_TARGET;
        default_off[7] = 0;
        let mut off = target;
        off[0] = 0;
        off[7] = 0;
        let mut unblended = target;
        unblended[0] = 0;
        for rest in [
            DEFAULT_TARGET,
            kept_off,
            default_off,
            [0; 8],
            off,
            unblended,
        ] {
            for leading in 1..8 {
                let chosen: Vec<[u8; 8]> = (0..8)
                    .map(|place| if place < leading { target } else { rest })
                    .collect();
                each(made(head, &chosen));
            }
        }
    }
}

/// The title's D3D12 depth-stencil description (the form with the depth
/// bounds test) of a compact one: no depth writes without the depth test,
/// no stencil writes unless some stencil op can write.
pub fn depth_stencil_desc(compact: &[u8; DEPTH]) -> [u8; 0x38] {
    let mut desc = [0_u8; 0x38];
    let mut put =
        |at: usize, value: u8| desc[at..at + 4].copy_from_slice(&u32::from(value).to_le_bytes());
    put(0, compact[0]);
    put(4, if compact[0] == 0 { 0 } else { compact[1] });
    put(8, compact[2]);
    put(0xC, compact[3]);
    for place in 0..8 {
        put(0x14 + 4 * place, compact[6 + place]);
    }
    put(0x34, compact[15]);
    desc[0x10] = compact[4];
    desc[0x11] = if stencil_writes(compact) {
        compact[5]
    } else {
        0
    };
    desc
}

/// Whether a compact depth-stencil can write the stencil: it is on with a
/// write mask, and some face has an op that writes for some pixel.
fn stencil_writes(compact: &[u8; DEPTH]) -> bool {
    let face = |ops: &[u8]| {
        let never_passes = ops[3] == 1 || ops[2] == 1;
        let never_fails = ops[3] == 8 || ops[0] == 1;
        if never_passes && never_fails {
            ops[1] != 1 && compact[0] & 1 != 0 && compact[2] != 8
        } else {
            true
        }
    };
    compact[3] == 1 && compact[5] != 0 && (face(&compact[6..10]) || face(&compact[10..14]))
}

/// The title's D3D12 rasteriser description of a compact one.
pub fn rasterizer_desc(compact: &[u8; RASTER]) -> [u8; 0x2C] {
    let mut desc = [0_u8; 0x2C];
    let words = [
        u32::from(compact[0]),
        u32::from(compact[1]),
        u32::from(compact[2]),
        i32::from(compact[3].cast_signed()).cast_unsigned(),
        u32::from_le_bytes([compact[4], compact[5], compact[6], compact[7]]),
        u32::from_le_bytes([compact[8], compact[9], compact[10], compact[11]]),
        u32::from(compact[12]),
        u32::from(compact[14]),
        u32::from(compact[15] & 1),
        0,
        u32::from(compact[15] >> 1 & 1),
    ];
    for (place, value) in words.iter().enumerate() {
        desc[4 * place..4 * place + 4].copy_from_slice(&value.to_le_bytes());
    }
    desc
}

/// The title's D3D12 blend description of a compact one, each target's
/// logic op set to no-op and logic ops off.
pub fn blend_desc(compact: &[u8; BLEND]) -> [u8; 0x148] {
    let mut desc = [0_u8; 0x148];
    desc[0] = compact[0];
    desc[4] = compact[1];
    for place in 0..8 {
        let (target, at) = (&compact[4 + 8 * place..12 + 8 * place], 8 + 40 * place);
        let words = [
            target[0], 0, target[1], target[2], target[3], target[4], target[5], target[6], 4,
        ];
        for (nth, &value) in words.iter().enumerate() {
            desc[at + 4 * nth] = value;
        }
        desc[at + 36] = target[7];
    }
    desc
}
