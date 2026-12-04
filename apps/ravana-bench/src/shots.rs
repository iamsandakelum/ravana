//! `ravana-bench shots`: pictures of one run set against the baseline's,
//! by the rules of plan 3.3. Pairs are the files of the same name in two
//! folders, so pictures taken at the same game time meet. A static pair
//! passes with a PSNR of 38 dB and an SSIM of 0.98 over the frame, text
//! within 2/255 of the baseline's and no tile of 32 by 32 pixels off by
//! more than 12/255; a dynamic pair, at 640 by 400, with an SSIM of 0.85,
//! a luminance histogram within 0.05 and every artefact detector clean; a
//! face, cut out where told, with an SSIM of 0.90; a temporal pair with
//! the detectors clean. With a second baseline run every limit widens to
//! one and a half times the two baseline runs' own difference where that
//! is wider. Pairs that fail are set side by side, the baseline's on the
//! left, for review.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::picture::{Area, Picture};

/// The size dynamic pairs are compared at.
const SMALL: (usize, usize) = (640, 400);

/// The side of the windows SSIM is taken over, and their step.
const WINDOW: (usize, usize) = (8, 4);

/// The side of the tiles a static pair may not differ in by more than the
/// tile limit.
const TILE: usize = 32;

/// The side of the blocks text is looked for in.
const TEXT_BLOCK: usize = 16;

/// The bins of the luminance histograms.
const BINS: usize = 64;

/// `count` as a float, for shares and means.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts of pixels and sums of their channels stay far below 2^52"
)]
const fn real(count: u64) -> f64 {
    count as f64
}

/// How a pair is judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A still screen: menus, loading screens, the start screen.
    Static,
    /// A moving scene.
    Dynamic,
    /// Faces, cut out of a scene.
    Faces,
    /// Frames made with upscaling and frame generation.
    Temporal,
}

impl Kind {
    /// The kind `text` names.
    ///
    /// # Errors
    ///
    /// Returns an error for a name of no kind.
    fn parse(text: &str) -> Result<Self> {
        Ok(match text {
            "static" => Self::Static,
            "dynamic" => Self::Dynamic,
            "faces" => Self::Faces,
            "temporal" => Self::Temporal,
            _ => bail!("the kind is static, dynamic, faces or temporal, not {text}"),
        })
    }
}

/// How far a pair differs, each measure on a scale where more is worse.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Difference {
    /// The mean squared difference of the channels over the frame.
    pub(crate) squared: f64,
    /// One less the SSIM of the luminance over the frame.
    pub(crate) unlike: f64,
    /// The mean difference inside the baseline's text, in 255ths.
    pub(crate) text: f64,
    /// The mean difference of the worst tile outside the masks, in 255ths.
    pub(crate) tile: f64,
    /// One less the SSIM at 640 by 400.
    pub(crate) unlike_small: f64,
    /// The distance of the luminance histograms at 640 by 400, from 0 to 1.
    pub(crate) histogram: f64,
    /// One less the SSIM of the faces' cuts, the worst of them.
    pub(crate) unlike_faces: f64,
}

impl Difference {
    /// Each measure the larger of this one's and `other`'s.
    fn widest(self, other: Self) -> Self {
        Self {
            squared: self.squared.max(other.squared),
            unlike: self.unlike.max(other.unlike),
            text: self.text.max(other.text),
            tile: self.tile.max(other.tile),
            unlike_small: self.unlike_small.max(other.unlike_small),
            histogram: self.histogram.max(other.histogram),
            unlike_faces: self.unlike_faces.max(other.unlike_faces),
        }
    }

    /// The PSNR the mean squared difference makes, in decibels; infinite
    /// for equal pictures.
    pub(crate) fn psnr(self) -> f64 {
        if self.squared <= 0.0 {
            f64::INFINITY
        } else {
            10.0 * (255.0 * 255.0 / self.squared).log10()
        }
    }
}

/// The limits of plan 3.3, on the scales of [`Difference`].
fn rules() -> Difference {
    Difference {
        squared: 255.0 * 255.0 / 10_f64.powf(3.8),
        unlike: 0.02,
        text: 2.0,
        tile: 12.0,
        unlike_small: 0.15,
        histogram: 0.05,
        unlike_faces: 0.10,
    }
}

/// The limits for a scene whose two baseline runs differ by `spread`:
/// each rule, or one and a half times the spread where that is wider.
fn limits(spread: Difference) -> Difference {
    let widened = |rule: f64, own: f64| rule.max(1.5 * own);
    let rule = rules();
    Difference {
        squared: widened(rule.squared, spread.squared),
        unlike: widened(rule.unlike, spread.unlike),
        text: widened(rule.text, spread.text),
        tile: widened(rule.tile, spread.tile),
        unlike_small: widened(rule.unlike_small, spread.unlike_small),
        histogram: widened(rule.histogram, spread.histogram),
        unlike_faces: widened(rule.unlike_faces, spread.unlike_faces),
    }
}

/// How a candidate picture differs from the baseline's, `masks` left out
/// of the tiles and `faces` cut out of both.
pub(crate) fn difference(
    baseline: &Picture,
    candidate: &Picture,
    masks: &[Area],
    faces: &[Area],
) -> Difference {
    let candidate = if (candidate.width, candidate.height) == (baseline.width, baseline.height) {
        candidate.clone()
    } else {
        candidate.scaled(baseline.width, baseline.height)
    };
    let small_baseline = baseline.scaled(SMALL.0, SMALL.1);
    let small_candidate = candidate.scaled(SMALL.0, SMALL.1);
    let unlike_faces = faces
        .iter()
        .map(|&area| 1.0 - ssim(&baseline.cut(area), &candidate.cut(area)))
        .fold(0.0, f64::max);
    Difference {
        squared: squared(baseline, &candidate),
        unlike: 1.0 - ssim(baseline, &candidate),
        text: text_difference(baseline, &candidate),
        tile: worst_tile(baseline, &candidate, masks),
        unlike_small: 1.0 - ssim(&small_baseline, &small_candidate),
        histogram: histogram_distance(&small_baseline, &small_candidate),
        unlike_faces,
    }
}

/// The mean squared difference of every channel of two pictures of one
/// size.
fn squared(first: &Picture, second: &Picture) -> f64 {
    let total: f64 = first
        .rgb
        .iter()
        .zip(&second.rgb)
        .map(|(&a, &b)| (f64::from(a) - f64::from(b)).powi(2))
        .sum();
    total / real(first.rgb.len().max(1) as u64)
}

/// The mean SSIM of two pictures' luminance over windows of eight by eight
/// pixels four apart, one for pictures smaller than a window.
pub(crate) fn ssim(first: &Picture, second: &Picture) -> f64 {
    let (width, height) = (
        first.width.min(second.width),
        first.height.min(second.height),
    );
    if width < WINDOW.0 || height < WINDOW.0 {
        return if first == second { 1.0 } else { 0.0 };
    }
    let (a, b) = (first.luma(), second.luma());
    let c1 = (0.01_f64 * 255.0).powi(2);
    let c2 = (0.03_f64 * 255.0).powi(2);
    let mut total = 0.0;
    let mut windows = 0_u32;
    for top in (0..=height - WINDOW.0).step_by(WINDOW.1) {
        for left in (0..=width - WINDOW.0).step_by(WINDOW.1) {
            let mut sums = [0.0_f64; 5];
            for y in top..top + WINDOW.0 {
                for x in left..left + WINDOW.0 {
                    let p = f64::from(a[y * first.width + x]);
                    let q = f64::from(b[y * second.width + x]);
                    sums[0] += p;
                    sums[1] += q;
                    sums[2] += p * p;
                    sums[3] += q * q;
                    sums[4] += p * q;
                }
            }
            let n = real((WINDOW.0 * WINDOW.0) as u64);
            let (mean_a, mean_b) = (sums[0] / n, sums[1] / n);
            let var_a = sums[2] / n - mean_a * mean_a;
            let var_b = sums[3] / n - mean_b * mean_b;
            let cov = sums[4] / n - mean_a * mean_b;
            total += ((2.0 * mean_a * mean_b + c1) * (2.0 * cov + c2))
                / ((mean_a * mean_a + mean_b * mean_b + c1) * (var_a + var_b + c2));
            windows += 1;
        }
    }
    total / f64::from(windows.max(1))
}

/// The mean difference of the channels in 255ths inside `area`.
fn area_difference(first: &Picture, second: &Picture, area: Area) -> f64 {
    let mut total = 0_u64;
    let mut count = 0_u64;
    for y in area.y..(area.y + area.height).min(first.height) {
        for x in area.x..(area.x + area.width).min(first.width) {
            for (p, q) in first.at(x, y).into_iter().zip(second.at(x, y)) {
                total += u64::from(p.abs_diff(q));
                count += 1;
            }
        }
    }
    real(total) / real(count.max(1))
}

/// The mean difference of the worst tile of 32 by 32 pixels, in 255ths,
/// tiles meeting a mask left out.
fn worst_tile(baseline: &Picture, candidate: &Picture, masks: &[Area]) -> f64 {
    let mut worst = 0.0_f64;
    for y in (0..baseline.height).step_by(TILE) {
        for x in (0..baseline.width).step_by(TILE) {
            let tile = Area {
                x,
                y,
                width: TILE,
                height: TILE,
            };
            if masks.iter().any(|mask| mask.meets(tile)) {
                continue;
            }
            worst = worst.max(area_difference(baseline, candidate, tile));
        }
    }
    worst
}

/// The blocks of 16 by 16 pixels of `picture` that look like text: many
/// sharp steps of luminance between neighbours, at least one pair in ten.
fn text_blocks(picture: &Picture) -> Vec<Area> {
    let luma = picture.luma();
    let mut blocks = Vec::new();
    for top in (0..picture.height).step_by(TEXT_BLOCK) {
        for left in (0..picture.width).step_by(TEXT_BLOCK) {
            let mut steps = 0_usize;
            let mut pairs = 0_usize;
            for y in top..(top + TEXT_BLOCK).min(picture.height) {
                for x in left + 1..(left + TEXT_BLOCK).min(picture.width) {
                    let here = luma[y * picture.width + x];
                    let before = luma[y * picture.width + x - 1];
                    pairs += 1;
                    if (here - before).abs() > 64.0 {
                        steps += 1;
                    }
                }
            }
            if pairs > 0 && steps * 10 >= pairs {
                blocks.push(Area {
                    x: left,
                    y: top,
                    width: TEXT_BLOCK,
                    height: TEXT_BLOCK,
                });
            }
        }
    }
    blocks
}

/// The mean difference inside the baseline's text blocks, in 255ths; 0
/// where it shows none.
fn text_difference(baseline: &Picture, candidate: &Picture) -> f64 {
    let blocks = text_blocks(baseline);
    if blocks.is_empty() {
        return 0.0;
    }
    blocks
        .iter()
        .map(|&block| area_difference(baseline, candidate, block))
        .sum::<f64>()
        / real(blocks.len() as u64)
}

/// The share of luminance in each of 64 bins.
fn histogram(picture: &Picture) -> Vec<f64> {
    let mut bins = vec![0_u64; BINS];
    for pixel in picture.rgb.as_chunks::<3>().0 {
        let luma =
            (299 * u32::from(pixel[0]) + 587 * u32::from(pixel[1]) + 114 * u32::from(pixel[2]))
                / 1000;
        let bin = usize::try_from(luma).unwrap_or(0) * BINS / 256;
        if let Some(count) = bins.get_mut(bin.min(BINS - 1)) {
            *count += 1;
        }
    }
    let total = real(bins.iter().sum::<u64>().max(1));
    bins.iter().map(|&count| real(count) / total).collect()
}

/// Half the summed difference of two pictures' luminance histograms, from
/// 0 for the same spread of light to 1 for none shared.
fn histogram_distance(first: &Picture, second: &Picture) -> f64 {
    histogram(first)
        .iter()
        .zip(histogram(second))
        .map(|(a, b)| (a - b).abs())
        .sum::<f64>()
        / 2.0
}

/// The artefacts a candidate picture shows that the baseline's does not.
pub(crate) fn artefacts(baseline: &Picture, candidate: &Picture) -> Vec<&'static str> {
    let mut found = Vec::new();
    if single_colour(candidate) && !single_colour(baseline) {
        found.push("one colour");
    }
    if magenta_share(candidate) > 1e-4 && magenta_share(baseline) <= 1e-4 {
        found.push("magenta");
    }
    let (small_baseline, small_candidate) = (
        baseline.scaled(SMALL.0, SMALL.1),
        candidate.scaled(SMALL.0, SMALL.1),
    );
    if new_black_share(&small_baseline, &small_candidate) > 0.005 {
        found.push("black area");
    }
    let baseline_bands = red_rows(&small_baseline);
    let bands = red_rows(&small_candidate);
    if bands
        .windows(2)
        .any(|rows| rows[1] == rows[0] + 1 && baseline_bands.binary_search(&rows[0]).is_err())
    {
        found.push("red band");
    }
    let (before, after) = (blockiness(baseline), blockiness(candidate));
    if after > before * 1.1 + 0.05 {
        found.push("blocky lighting");
    }
    found
}

/// Whether every pixel is within 2 of the first in every channel.
fn single_colour(picture: &Picture) -> bool {
    let first = picture.at(0, 0);
    picture
        .rgb
        .as_chunks::<3>()
        .0
        .iter()
        .all(|pixel| pixel.iter().zip(first).all(|(&p, q)| p.abs_diff(q) <= 2))
}

/// The share of pixels that are magenta, the colour of a missing texture.
fn magenta_share(picture: &Picture) -> f64 {
    let magenta = picture
        .rgb
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|pixel| pixel[0] >= 240 && pixel[1] <= 15 && pixel[2] >= 240)
        .count();
    real(magenta as u64) / real((picture.width * picture.height).max(1) as u64)
}

/// The share of pixels black in the candidate where the baseline's are
/// not.
fn new_black_share(baseline: &Picture, candidate: &Picture) -> f64 {
    let black = baseline
        .rgb
        .as_chunks::<3>()
        .0
        .iter()
        .zip(candidate.rgb.as_chunks::<3>().0)
        .filter(|(before, after)| {
            after.iter().all(|&channel| channel <= 8) && before.iter().any(|&channel| channel > 24)
        })
        .count();
    real(black as u64) / real((baseline.width * baseline.height).max(1) as u64)
}

/// The rows where red outshines green and blue by 48 in nine pixels of
/// ten, from the top.
fn red_rows(picture: &Picture) -> Vec<usize> {
    (0..picture.height)
        .filter(|&y| {
            let red = (0..picture.width)
                .filter(|&x| {
                    let [r, g, b] = picture.at(x, y);
                    u16::from(r) > u16::from(g) + 48 && u16::from(r) > u16::from(b) + 48
                })
                .count();
            red * 10 >= picture.width * 9 && picture.width > 0
        })
        .collect()
}

/// How much more luminance steps across the edges of an 8 by 8 grid than
/// inside its blocks, across and down, each mean eased by a hundredth so
/// flat pictures give 1: about 1 for a natural picture, far more for
/// blocky lighting.
pub(crate) fn blockiness(picture: &Picture) -> f64 {
    let luma = picture.luma();
    let width = picture.width;
    let (mut edge, mut edges, mut inside, mut insides) = (0.0_f64, 0_u64, 0.0_f64, 0_u64);
    let mut add = |step: f32, on_edge: bool| {
        if on_edge {
            edge += f64::from(step.abs());
            edges += 1;
        } else {
            inside += f64::from(step.abs());
            insides += 1;
        }
    };
    for y in 0..picture.height {
        for x in 1..width {
            add(luma[y * width + x] - luma[y * width + x - 1], x % 8 == 0);
        }
    }
    for y in 1..picture.height {
        for x in 0..width {
            add(luma[y * width + x] - luma[(y - 1) * width + x], y % 8 == 0);
        }
    }
    (edge / real(edges.max(1)) + 0.01) / (inside / real(insides.max(1)) + 0.01)
}

/// What the command is told.
#[derive(Debug)]
struct Asked {
    /// How the pairs are judged.
    kind: Kind,
    /// The baseline run's pictures.
    baseline: PathBuf,
    /// The pictures judged.
    candidate: PathBuf,
    /// A second baseline run's pictures, for the scene's own spread.
    spread: Option<PathBuf>,
    /// Areas left out of the tiles, such as a spinner.
    masks: Vec<Area>,
    /// Faces to cut out.
    faces: Vec<Area>,
    /// Where pairs that fail are set side by side.
    sheets: Option<PathBuf>,
}

/// Reads the command's arguments after `shots`.
///
/// # Errors
///
/// Returns an error for arguments it does not take.
fn asked(args: &[String]) -> Result<Asked> {
    let usage = "ravana-bench shots <static|dynamic|faces|temporal> <baseline folder> \
                 <candidate folder> [--spread <second baseline folder>] [--mask x,y,w,h]... \
                 [--face x,y,w,h]... [--sheets <folder>]";
    let (Some(kind), Some(baseline), Some(candidate)) = (args.first(), args.get(1), args.get(2))
    else {
        bail!("usage: {usage}");
    };
    let mut asked = Asked {
        kind: Kind::parse(kind)?,
        baseline: PathBuf::from(baseline),
        candidate: PathBuf::from(candidate),
        spread: None,
        masks: Vec::new(),
        faces: Vec::new(),
        sheets: None,
    };
    let mut rest = args[3..].iter();
    while let Some(option) = rest.next() {
        let value = rest
            .next()
            .with_context(|| format!("{option} needs a value; usage: {usage}"))?;
        match option.as_str() {
            "--spread" => asked.spread = Some(PathBuf::from(value)),
            "--mask" => asked.masks.push(Area::parse(value)?),
            "--face" => asked.faces.push(Area::parse(value)?),
            "--sheets" => asked.sheets = Some(PathBuf::from(value)),
            _ => bail!("unknown option {option}; usage: {usage}"),
        }
    }
    Ok(asked)
}

/// The PNG files of `folder` by name.
///
/// # Errors
///
/// Returns an error when the folder cannot be read.
fn pictures(folder: &Path) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for entry in
        std::fs::read_dir(folder).with_context(|| format!("reading {}", folder.display()))?
    {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.to_ascii_lowercase().ends_with(".png") {
            names.insert(name);
        }
    }
    Ok(names)
}

/// The widest difference between the pictures of the same name in two
/// baseline runs.
///
/// # Errors
///
/// Returns an error when a picture cannot be read.
fn spread_of(first: &Path, second: &Path, asked: &Asked) -> Result<Difference> {
    let shared: Vec<String> = pictures(first)?
        .intersection(&pictures(second)?)
        .cloned()
        .collect();
    let mut widest = Difference::default();
    for name in shared {
        let difference = difference(
            &Picture::read(&first.join(&name))?,
            &Picture::read(&second.join(&name))?,
            &asked.masks,
            &asked.faces,
        );
        widest = widest.widest(difference);
    }
    Ok(widest)
}

/// Why `difference` and `found` fail a pair of `kind` under `limit`; none
/// when it passes.
fn failures(kind: Kind, difference: Difference, limit: Difference, found: &[&str]) -> Vec<String> {
    let mut failed = Vec::new();
    let mut check = |what: &str, value: f64, most: f64| {
        if value > most {
            failed.push(format!("{what} {value:.4} > {most:.4}"));
        }
    };
    match kind {
        Kind::Static => {
            check("squared difference", difference.squared, limit.squared);
            check("1 - SSIM", difference.unlike, limit.unlike);
            check("text difference", difference.text, limit.text);
            check("worst tile", difference.tile, limit.tile);
        }
        Kind::Dynamic => {
            check(
                "1 - SSIM at 640x400",
                difference.unlike_small,
                limit.unlike_small,
            );
            check("histogram distance", difference.histogram, limit.histogram);
        }
        Kind::Faces => check(
            "1 - SSIM of the faces",
            difference.unlike_faces,
            limit.unlike_faces,
        ),
        Kind::Temporal => {}
    }
    if kind != Kind::Static {
        failed.extend(found.iter().map(|what| format!("artefact: {what}")));
    }
    failed
}

/// Runs `ravana-bench shots` with the arguments after its name.
///
/// # Errors
///
/// Returns an error for arguments it does not take, a folder it cannot
/// read or a picture it cannot read or write.
pub(crate) fn run(args: &[String]) -> Result<()> {
    let asked = asked(args)?;
    let spread = match &asked.spread {
        Some(second) => spread_of(&asked.baseline, second, &asked)?,
        None => Difference::default(),
    };
    let limit = limits(spread);
    let names: Vec<String> = pictures(&asked.baseline)?
        .intersection(&pictures(&asked.candidate)?)
        .cloned()
        .collect();
    if names.is_empty() {
        bail!(
            "no pictures of the same name in {} and {}",
            asked.baseline.display(),
            asked.candidate.display()
        );
    }
    if let Some(sheets) = &asked.sheets {
        std::fs::create_dir_all(sheets).with_context(|| format!("making {}", sheets.display()))?;
    }
    let mut out = format!(
        "{:?} pairs of {} against {}; limits: PSNR {:.1} dB, SSIM {:.3}, text {:.1}/255, tile {:.1}/255, SSIM at 640x400 {:.3}, histogram {:.3}, faces {:.3}\n",
        asked.kind,
        asked.candidate.display(),
        asked.baseline.display(),
        Difference {
            squared: limit.squared,
            ..Difference::default()
        }
        .psnr(),
        1.0 - limit.unlike,
        limit.text,
        limit.tile,
        1.0 - limit.unlike_small,
        limit.histogram,
        1.0 - limit.unlike_faces
    );
    let mut failed_pairs = 0_usize;
    for name in &names {
        let baseline = Picture::read(&asked.baseline.join(name))?;
        let candidate = Picture::read(&asked.candidate.join(name))?;
        let difference = difference(&baseline, &candidate, &asked.masks, &asked.faces);
        let found = artefacts(&baseline, &candidate);
        let failed = failures(asked.kind, difference, limit, &found);
        let _ = writeln!(
            out,
            "{name}: PSNR {:.1} dB, SSIM {:.4}, text {:.2}, tile {:.2}, SSIM 640x400 {:.4}, histogram {:.4}{}{} — {}",
            difference.psnr(),
            1.0 - difference.unlike,
            difference.text,
            difference.tile,
            1.0 - difference.unlike_small,
            difference.histogram,
            if asked.faces.is_empty() {
                String::new()
            } else {
                format!(", faces {:.4}", 1.0 - difference.unlike_faces)
            },
            if found.is_empty() {
                String::new()
            } else {
                format!(", artefacts: {}", found.join(", "))
            },
            if failed.is_empty() {
                String::from("pass")
            } else {
                format!("FAIL ({})", failed.join("; "))
            }
        );
        if !failed.is_empty() {
            failed_pairs += 1;
            if let Some(sheets) = &asked.sheets {
                Picture::beside(&baseline, &candidate).write(&sheets.join(name))?;
            }
        }
    }
    let _ = writeln!(
        out,
        "{} pairs, {} pass, {} fail",
        names.len(),
        names.len() - failed_pairs,
        failed_pairs
    );
    print!("{out}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        Area, Difference, Kind, Picture, artefacts, blockiness, difference, failures, limits,
        rules, ssim,
    };

    /// A picture of soft gradients, `width` by `height`.
    fn scene(width: usize, height: usize) -> Picture {
        let mut picture = Picture::filled(width, height, [0; 3]);
        for y in 0..height {
            for x in 0..width {
                let red = u8::try_from(40 + (x * 120) / width).unwrap();
                let green = u8::try_from(60 + (y * 100) / height).unwrap();
                picture.set(x, y, [red, green, 90]);
            }
        }
        picture
    }

    /// Equal pictures pass every rule; a picture off by one everywhere
    /// passes the static rules, one with a bright square does not, and
    /// masking the square takes its tile out.
    #[test]
    fn judges_static_pairs() {
        let baseline = scene(256, 160);
        let same = difference(&baseline, &baseline, &[], &[]);
        assert!(same.psnr().is_infinite());
        assert!((ssim(&baseline, &baseline) - 1.0).abs() < 1e-9);
        assert_eq!(
            failures(Kind::Static, same, rules(), &[]),
            Vec::<String>::new()
        );
        let mut near = baseline.clone();
        for value in &mut near.rgb {
            *value = value.saturating_add(1);
        }
        let near = difference(&baseline, &near, &[], &[]);
        assert!(near.psnr() > 45.0);
        assert_eq!(
            failures(Kind::Static, near, rules(), &[]),
            Vec::<String>::new()
        );
        let mut marked = baseline.clone();
        for y in 40..72 {
            for x in 64..96 {
                marked.set(x, y, [255, 255, 255]);
            }
        }
        let marked_difference = difference(&baseline, &marked, &[], &[]);
        assert!(marked_difference.tile > 12.0);
        assert_ne!(
            failures(Kind::Static, marked_difference, rules(), &[]),
            Vec::<String>::new()
        );
        let mask = Area {
            x: 60,
            y: 36,
            width: 40,
            height: 40,
        };
        let square_left_out = difference(&baseline, &marked, &[mask], &[]);
        assert!(square_left_out.tile < 12.0);
    }

    /// Text is found where the baseline shows sharp strokes, and a
    /// candidate whose strokes moved differs inside it.
    #[test]
    fn finds_text_and_its_difference() {
        let mut baseline = Picture::filled(64, 32, [20; 3]);
        let mut moved = baseline.clone();
        for y in 4..12 {
            for x in (2..30).step_by(3) {
                baseline.set(x, y, [240; 3]);
                moved.set(x + 1, y, [240; 3]);
            }
        }
        assert_ne!(super::text_blocks(&baseline), Vec::new());
        assert!(super::text_difference(&baseline, &baseline) < 1e-9);
        assert!(super::text_difference(&baseline, &moved) > 2.0);
    }

    /// The detectors flag one colour, magenta, a black area, a red band
    /// and blocky light that the baseline does not show, and nothing for
    /// the baseline itself.
    #[test]
    fn detects_artefacts() {
        let baseline = scene(640, 400);
        assert_eq!(artefacts(&baseline, &baseline), Vec::<&str>::new());
        let flat = Picture::filled(640, 400, [30, 30, 30]);
        assert!(artefacts(&baseline, &flat).contains(&"one colour"));
        let mut magenta = baseline.clone();
        for x in 0..100 {
            magenta.set(x, 10, [255, 0, 255]);
        }
        assert!(artefacts(&baseline, &magenta).contains(&"magenta"));
        let mut black = baseline.clone();
        for y in 100..160 {
            for x in 100..200 {
                black.set(x, y, [0, 0, 0]);
            }
        }
        assert!(artefacts(&baseline, &black).contains(&"black area"));
        let mut red = baseline.clone();
        for y in 200..204 {
            for x in 0..640 {
                red.set(x, y, [250, 20, 20]);
            }
        }
        assert!(artefacts(&baseline, &red).contains(&"red band"));
        let mut blocky = baseline.clone();
        for y in 0..400 {
            for x in 0..640 {
                blocky.set(x, y, baseline.at(x / 8 * 8, y / 8 * 8));
            }
        }
        assert!(blockiness(&blocky) > blockiness(&baseline) * 1.1);
        assert!(artefacts(&baseline, &blocky).contains(&"blocky lighting"));
    }

    /// A dynamic pair fails on its histogram when the light moves, a face
    /// on its cut, and a second baseline run's own difference widens the
    /// limits it passes.
    #[test]
    fn judges_dynamic_pairs_and_widens_by_the_spread() {
        let baseline = scene(1280, 800);
        let mut darker = baseline.clone();
        for value in &mut darker.rgb {
            *value /= 2;
        }
        let dark = difference(&baseline, &darker, &[], &[]);
        assert!(dark.histogram > 0.05);
        assert_ne!(
            failures(Kind::Dynamic, dark, rules(), &[]),
            Vec::<String>::new()
        );
        let face = Area {
            x: 100,
            y: 100,
            width: 64,
            height: 64,
        };
        let mut changed = baseline.clone();
        for y in 100..164 {
            for x in 100..164 {
                changed.set(x, y, [u8::try_from((x * 37 + y * 11) % 256).unwrap(), 0, 0]);
            }
        }
        let faces = difference(&baseline, &changed, &[], &[face]);
        assert_ne!(
            failures(Kind::Faces, faces, rules(), &[]),
            Vec::<String>::new()
        );
        let spread = Difference {
            histogram: dark.histogram,
            ..Difference::default()
        };
        let widened = limits(spread);
        assert!((widened.histogram - 1.5 * dark.histogram).abs() < 1e-12);
        assert!((widened.unlike - rules().unlike).abs() < 1e-12);
        let within = Difference {
            histogram: dark.histogram,
            ..Difference::default()
        };
        assert_eq!(
            failures(Kind::Dynamic, within, widened, &[]),
            Vec::<String>::new()
        );
        assert_eq!(
            failures(Kind::Temporal, dark, rules(), &["red band"]).len(),
            1
        );
    }

    /// The command pairs the pictures of the same name in two folders,
    /// takes the spread of a second baseline run, and sets the pair that
    /// fails side by side in the sheets' folder.
    #[test]
    fn runs_over_two_folders() {
        let root = std::env::temp_dir().join(format!("ravana-shots-{}", std::process::id()));
        let folders = ["baseline", "second", "candidate", "sheets"].map(|name| root.join(name));
        for folder in &folders[..3] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let still = scene(128, 80);
        let mut changed = still.clone();
        for y in 0..80 {
            for x in 0..64 {
                changed.set(x, y, [255, 255, 255]);
            }
        }
        for folder in &folders[..3] {
            still.write(&folder.join("at-10s.png")).unwrap();
        }
        still.write(&folders[0].join("at-20s.png")).unwrap();
        still.write(&folders[1].join("at-20s.png")).unwrap();
        changed.write(&folders[2].join("at-20s.png")).unwrap();
        let path = |folder: &std::path::Path| folder.to_string_lossy().into_owned();
        let args = [
            String::from("static"),
            path(&folders[0]),
            path(&folders[2]),
            String::from("--spread"),
            path(&folders[1]),
            String::from("--sheets"),
            path(&folders[3]),
        ];
        super::run(&args).unwrap();
        assert!(folders[3].join("at-20s.png").is_file());
        assert!(!folders[3].join("at-10s.png").exists());
        let sheet = Picture::read(&folders[3].join("at-20s.png")).unwrap();
        assert_eq!(sheet.width, 128 * 2 + 16);
        assert!(super::run(&args[..2]).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
