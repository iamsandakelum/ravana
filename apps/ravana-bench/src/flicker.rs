//! `ravana-bench flicker <folder>... [--area x,y,width,height] [--map]`: how much
//! the pictures of a burst of frames kept in a row change from one to the
//! next along their high-contrast edges, where flashing shows, against how
//! much they change elsewhere, so runs of one scene with different
//! settings can be ranked though a single shot cannot show flashing. Each
//! folder holds a burst, the game's pictures `frame-<process>-<number>.png`
//! as `RAVANA_CAPTURE_BURST` keeps them (the screen's copies, `-screen`,
//! left out), taken in the order of their numbers; `--area` measures only
//! that part of each picture. The pictures' luminance is averaged over the
//! burst, and each pixel's local contrast is the spread of that average in
//! the three by three pixels around it: an edge where it is at least
//! [`EDGE`] levels, a bright edge where the brightest of those is also at
//! least [`BRIGHT`], flat where it is under [`FLAT`]. For each kind the
//! line gives the mean change of a pixel from one frame to the next, the
//! share of changes past [`FLASH`] levels, and the mean spread (standard
//! deviation) of each pixel over the burst; and the shift of the last
//! picture against the first that matches its edges best, which is 0,0
//! when the camera held still. With `--map`, each folder also gets
//! `flicker-map.png`: its first picture dimmed to grey, red where a pixel
//! spreads over the burst, [`MAP_GAIN`] levels of red a level of spread,
//! so where the burst flashes shows.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::picture::{Area, Picture};

/// The least local contrast of an edge, in levels of 255.
pub(crate) const EDGE: f32 = 64.0;

/// The least brightness of a bright edge's brightest pixel around it.
pub(crate) const BRIGHT: f32 = 192.0;

/// The most local contrast of a flat pixel.
pub(crate) const FLAT: f32 = 8.0;

/// The change from one frame to the next that counts as a flash.
pub(crate) const FLASH: f32 = 24.0;

/// The levels of red a level of a pixel's spread over the burst makes on
/// the map `--map` writes.
pub(crate) const MAP_GAIN: f32 = 12.0;

/// The farthest shift, each way, tried between the first picture and the
/// last.
const REACH: isize = 4;

/// Mismatches closer than this, in levels, are one: the shortest shift
/// among them is taken, so a picture alike along one way reads as still.
const TIE: f64 = 1.0e-6;

/// `count` as a float, for shares and means.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts of pixels and of frames stay far below 2^52"
)]
const fn real(count: u64) -> f64 {
    count as f64
}

/// How one kind of pixel changes over a burst.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Changes {
    /// The pixels of the kind.
    pub(crate) pixels: u64,
    /// The mean change of a pixel from one frame to the next, in levels.
    pub(crate) mean: f64,
    /// The share of those changes past [`FLASH`].
    pub(crate) flashes: f64,
    /// The mean spread of a pixel over the burst, in levels.
    pub(crate) spread: f64,
}

/// What a burst comes to.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Burst {
    /// The pictures measured.
    pub(crate) frames: usize,
    /// The bright edges.
    pub(crate) bright: Changes,
    /// Every edge, bright or not.
    pub(crate) edges: Changes,
    /// The flat pixels.
    pub(crate) flat: Changes,
    /// The shortest shift of the last picture against the first that
    /// matches the first's edges best, across and down.
    pub(crate) shift: (isize, isize),
}

/// The kinds a pixel can be of, by its place in [`Sums`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A bright edge, which is an edge too.
    Bright,
    /// An edge that is not bright.
    Edge,
    /// A flat pixel.
    Flat,
    /// None of these.
    Between,
}

/// The kind of a pixel of local `contrast` whose brightest neighbour is
/// `brightest`.
fn kind(contrast: f32, brightest: f32) -> Kind {
    if contrast >= EDGE {
        if brightest >= BRIGHT {
            Kind::Bright
        } else {
            Kind::Edge
        }
    } else if contrast < FLAT {
        Kind::Flat
    } else {
        Kind::Between
    }
}

/// Running sums for one kind.
#[derive(Debug, Clone, Copy, Default)]
struct Sums {
    /// Its pixels.
    pixels: u64,
    /// The changes from frame to frame, summed.
    change: f64,
    /// The changes past [`FLASH`].
    flashes: u64,
    /// The changes counted.
    pairs: u64,
    /// The pixels' spreads over the burst, summed.
    spread: f64,
}

impl Sums {
    /// Adds a pixel whose values over the burst are `values`.
    fn add(&mut self, values: &[f32]) {
        self.pixels += 1;
        for pair in values.windows(2) {
            let change = (pair[1] - pair[0]).abs();
            self.change += f64::from(change);
            self.flashes += u64::from(change > FLASH);
            self.pairs += 1;
        }
        let count = real(u64::try_from(values.len()).unwrap_or(u64::MAX).max(1));
        let mean = values.iter().map(|&value| f64::from(value)).sum::<f64>() / count;
        let variance = values
            .iter()
            .map(|&value| (f64::from(value) - mean).powi(2))
            .sum::<f64>()
            / count;
        self.spread += variance.sqrt();
    }

    /// The sums as means and shares.
    fn changes(self) -> Changes {
        let pairs = real(self.pairs.max(1));
        Changes {
            pixels: self.pixels,
            mean: self.change / pairs,
            flashes: real(self.flashes) / pairs,
            spread: self.spread / real(self.pixels.max(1)),
        }
    }
}

/// The least and the most of `plane`, `width` pixels wide, in the three by
/// three pixels around `x`, `y`, those inside it.
fn around(plane: &[f32], width: usize, (x, y): (usize, usize)) -> (f32, f32) {
    let height = plane.len() / width.max(1);
    let mut least = f32::MAX;
    let mut most = f32::MIN;
    for row in y.saturating_sub(1)..=(y + 1).min(height.saturating_sub(1)) {
        for column in x.saturating_sub(1)..=(x + 1).min(width.saturating_sub(1)) {
            let value = plane[row * width + column];
            least = least.min(value);
            most = most.max(value);
        }
    }
    (least, most)
}

/// The mean absolute difference over the pixels `edges` names between
/// `first` and `last` shifted by `shift`, both `width` pixels wide; none
/// when no such pixel lands inside `last`.
fn mismatch(
    (first, last): (&[f32], &[f32]),
    width: usize,
    edges: &[usize],
    shift: (isize, isize),
) -> Option<f64> {
    let height = first.len() / width.max(1);
    let (mut sum, mut count) = (0.0_f64, 0_u64);
    for &at in edges {
        let (x, y) = (at % width, at / width);
        let moved_x = x.checked_add_signed(shift.0).filter(|&x| x < width);
        let moved_y = y.checked_add_signed(shift.1).filter(|&y| y < height);
        if let (Some(moved_x), Some(moved_y)) = (moved_x, moved_y) {
            sum += f64::from((last[moved_y * width + moved_x] - first[at]).abs());
            count += 1;
        }
    }
    (count > 0).then(|| sum / real(count))
}

/// What the burst of `planes`, the luminance of pictures `width` pixels
/// wide in their order, comes to.
pub(crate) fn measure(planes: &[Vec<f32>], width: usize) -> Burst {
    let Some(first) = planes.first() else {
        return Burst::default();
    };
    let pixels = first.len();
    let count = real(u64::try_from(planes.len()).unwrap_or(u64::MAX).max(1));
    let mean: Vec<f32> = (0..pixels)
        .map(|at| {
            let sum: f64 = planes.iter().map(|plane| f64::from(plane[at])).sum();
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a mean of levels from 0 to 255 fits an f32"
            )]
            let level = (sum / count) as f32;
            level
        })
        .collect();
    let mut sums = [Sums::default(); 3];
    let mut edges = Vec::new();
    let mut values = Vec::with_capacity(planes.len());
    for at in 0..pixels {
        let (least, most) = around(&mean, width, (at % width.max(1), at / width.max(1)));
        let place = match kind(most - least, most) {
            Kind::Bright => 0,
            Kind::Edge => 1,
            Kind::Flat => 2,
            Kind::Between => continue,
        };
        values.clear();
        values.extend(planes.iter().map(|plane| plane[at]));
        sums[place].add(&values);
        if place < 2 {
            edges.push(at);
        }
    }
    let mut every = sums[0];
    every.pixels += sums[1].pixels;
    every.change += sums[1].change;
    every.flashes += sums[1].flashes;
    every.pairs += sums[1].pairs;
    every.spread += sums[1].spread;
    let last = planes.last().unwrap_or(first);
    let mut shift = (0, 0);
    let mut best = (f64::MAX, 0);
    for down in -REACH..=REACH {
        for across in -REACH..=REACH {
            let Some(found) = mismatch((first, last), width, &edges, (across, down)) else {
                continue;
            };
            let length = across.unsigned_abs() + down.unsigned_abs();
            let closer = found < best.0 - TIE || (found <= best.0 + TIE && length < best.1);
            if closer {
                best = (found, length);
                shift = (across, down);
            }
        }
    }
    Burst {
        frames: planes.len(),
        bright: sums[0].changes(),
        edges: every.changes(),
        flat: sums[2].changes(),
        shift,
    }
}

/// The spread (standard deviation) of each pixel of `planes` over the
/// burst, in levels.
pub(crate) fn spreads(planes: &[Vec<f32>]) -> Vec<f32> {
    let Some(first) = planes.first() else {
        return Vec::new();
    };
    let count = real(u64::try_from(planes.len()).unwrap_or(u64::MAX).max(1));
    (0..first.len())
        .map(|at| {
            let mean = planes.iter().map(|plane| f64::from(plane[at])).sum::<f64>() / count;
            let variance = planes
                .iter()
                .map(|plane| (f64::from(plane[at]) - mean).powi(2))
                .sum::<f64>()
                / count;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a spread of levels from 0 to 255 fits an f32"
            )]
            let spread = variance.sqrt() as f32;
            spread
        })
        .collect()
}

/// `first` dimmed to a third of its grey, with red as strong as each
/// pixel's spread in `spreads`, [`MAP_GAIN`] levels a level of spread.
pub(crate) fn map(first: &Picture, spreads: &[f32]) -> Picture {
    let mut out = Picture::filled(first.width, first.height, [0, 0, 0]);
    for y in 0..first.height {
        for x in 0..first.width {
            let [r, g, b] = first.at(x, y);
            let grey = u8::try_from((u16::from(r) + u16::from(g) + u16::from(b)) / 9).unwrap_or(0);
            let heat = spreads.get(y * first.width + x).copied().unwrap_or(0.0) * MAP_GAIN;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "the heat is clamped to the levels of a byte first"
            )]
            let red = heat.clamp(f32::from(grey), 255.0) as u8;
            out.set(x, y, [red, grey, grey]);
        }
    }
    out
}

/// The burst's pictures in `folder`: the files `frame-<process>-<number>.png`
/// without `-screen`, by their numbers.
///
/// # Errors
///
/// Returns an error when the folder cannot be listed or holds fewer than
/// two such pictures.
fn burst_files(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut found: Vec<(u64, PathBuf)> = Vec::new();
    for entry in
        std::fs::read_dir(folder).with_context(|| format!("listing {}", folder.display()))?
    {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(stem) = name
            .strip_prefix("frame-")
            .and_then(|rest| rest.strip_suffix(".png"))
        else {
            continue;
        };
        if let Some((_, number)) = stem.split_once('-')
            && let Ok(number) = number.parse::<u64>()
        {
            found.push((number, path));
        }
    }
    found.sort();
    if found.len() < 2 {
        bail!(
            "{} holds {} burst pictures; two at least are needed",
            folder.display(),
            found.len()
        );
    }
    Ok(found.into_iter().map(|(_, path)| path).collect())
}

/// The line that tells `burst` of `folder`.
fn line(folder: &Path, burst: &Burst) -> String {
    let mut text = format!(
        "{}: frames={} shift={},{}",
        folder.display(),
        burst.frames,
        burst.shift.0,
        burst.shift.1
    );
    for (name, changes) in [
        ("bright_edges", burst.bright),
        ("edges", burst.edges),
        ("flat", burst.flat),
    ] {
        let _ = write!(
            text,
            "  {name}={} change={:.2} flashes={:.2}% spread={:.2}",
            changes.pixels,
            changes.mean,
            changes.flashes * 100.0,
            changes.spread
        );
    }
    text
}

/// Runs `ravana-bench flicker` with `args`: folders, then `--area` and
/// its rectangle where asked; one line for each folder, and with `--map`
/// the folder's `flicker-map.png`.
///
/// # Errors
///
/// Returns an error when the arguments do not read, a folder holds no
/// burst, a picture cannot be read or the map written, or the pictures
/// differ in size.
pub(crate) fn run(args: &[String]) -> Result<()> {
    let mut folders = Vec::new();
    let mut area = None;
    let mut mapped = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--map" {
            mapped = true;
        } else if arg == "--area" {
            let text = rest.next().context("--area needs x,y,width,height")?;
            area = Some(Area::parse(text)?);
        } else {
            folders.push(PathBuf::from(arg));
        }
    }
    if folders.is_empty() {
        bail!("usage: ravana-bench flicker <folder>... [--area x,y,width,height] [--map]");
    }
    for folder in folders {
        let mut planes = Vec::new();
        let mut width = 0;
        let mut first = None;
        for path in burst_files(&folder)? {
            let picture = Picture::read(&path)?;
            let picture = match area {
                Some(area) => picture.cut(area),
                None => picture,
            };
            if width != 0 && picture.width != width {
                bail!(
                    "{} is {} wide, the burst's first {width}",
                    path.display(),
                    picture.width
                );
            }
            width = picture.width;
            planes.push(picture.luma());
            if mapped && first.is_none() {
                first = Some(picture);
            }
        }
        println!("{}", line(&folder, &measure(&planes, width)));
        if let Some(first) = first {
            map(&first, &spreads(&planes)).write(&folder.join("flicker-map.png"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{BRIGHT, EDGE, FLASH, Kind, MAP_GAIN, kind, map, measure, spreads};
    use crate::picture::Picture;

    /// A burst of `frames` pictures 16 pixels square, dark on the left and
    /// bright from column 8, whose column 8 alternates between `bright`
    /// and `bright - flash` from one picture to the next.
    fn edge_burst(frames: usize, bright: f32, flash: f32) -> Vec<Vec<f32>> {
        (0..frames)
            .map(|frame| {
                (0..16 * 16)
                    .map(|at| {
                        let x = at % 16;
                        if x < 8 {
                            20.0
                        } else if x == 8 && frame % 2 == 1 {
                            bright - flash
                        } else {
                            bright
                        }
                    })
                    .collect()
            })
            .collect()
    }

    /// A pixel's kind follows its local contrast and its brightest
    /// neighbour.
    #[test]
    fn pixels_are_told_apart() {
        assert_eq!(kind(EDGE, BRIGHT), Kind::Bright);
        assert_eq!(kind(EDGE, BRIGHT - 1.0), Kind::Edge);
        assert_eq!(kind(2.0, 30.0), Kind::Flat);
        assert_eq!(kind(20.0, 200.0), Kind::Between);
    }

    /// An edge that holds still changes nothing; one whose bright column
    /// flashes by more than the flash's levels each frame shows in the
    /// bright edges' change, flashes and spread, the flat parts stay at
    /// nothing, and a camera that held still reads as no shift.
    #[test]
    fn flashing_edges_are_measured() {
        let still = measure(&edge_burst(8, 240.0, 0.0), 16);
        assert_eq!(still.frames, 8);
        assert!(still.bright.pixels > 0 && still.flat.pixels > 0);
        assert!(still.bright.mean.abs() < 1.0e-9 && still.bright.flashes.abs() < 1.0e-9);
        assert_eq!(still.shift, (0, 0));
        let flashing = measure(&edge_burst(8, 240.0, FLASH + 16.0), 16);
        assert!(flashing.bright.mean > 4.0, "{flashing:?}");
        assert!(flashing.bright.flashes > 0.1, "{flashing:?}");
        assert!(flashing.bright.spread > 4.0, "{flashing:?}");
        assert!(flashing.flat.mean.abs() < 1.0e-9, "{flashing:?}");
        assert!(flashing.edges.mean > 0.0 && flashing.edges.mean <= flashing.bright.mean);
    }

    /// The map is red where a pixel flashes over the burst and grey where
    /// it holds still.
    #[test]
    fn the_map_shows_where_a_burst_flashes() {
        let burst = edge_burst(8, 240.0, 100.0);
        let spread = spreads(&burst);
        assert!(spread[8] * MAP_GAIN > 255.0 && spread[0].abs() < 1.0e-6);
        let first = Picture::filled(16, 16, [90, 90, 90]);
        let made = map(&first, &spread);
        assert_eq!(made.at(8, 4), [255, 30, 30]);
        assert_eq!(made.at(2, 4), [30, 30, 30]);
    }

    /// A picture moved two pixels to the right between the first and the
    /// last reads as that shift.
    #[test]
    fn a_moved_camera_reads_as_a_shift() {
        let mut burst = edge_burst(2, 240.0, 0.0);
        burst[1] = (0..16 * 16)
            .map(|at| if at % 16 < 10 { 20.0 } else { 240.0 })
            .collect();
        assert_eq!(measure(&burst, 16).shift, (2, 0));
    }
}
