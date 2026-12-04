//! The frame-rate change (`RAVANA_FRAME_INTERVAL_MS`). Three reads in the
//! known build's code give the title its own frame time, frame interval,
//! limiter and shortest simulation step; each becomes the rate asked for,
//! and the setting itself is left alone. No title bytes are kept here: a
//! site is a length and the BLAKE3 hash of its stock bytes.

/// The longest frame interval, in milliseconds.
const LONGEST_MS: f64 = 1000.0;

/// The fastest rate.
const FASTEST: u32 = 1000;

/// What a site reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteKind {
    /// A load of the frame-rate setting from the title's settings.
    SettingLoad,
    /// The read of the shortest simulation step's rate.
    SimulationRate,
}

/// One site of a build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateSite {
    /// Its RVA.
    pub rva: u32,
    /// What it reads.
    pub kind: SiteKind,
    /// How many bytes its hash covers.
    pub length: usize,
    /// The BLAKE3 hash of its stock bytes, in lowercase hex.
    pub hash: &'static str,
}

/// The known build's three sites.
pub const RATE_SITES: [RateSite; 3] = [
    RateSite {
        rva: 0x1e0_fc62,
        kind: SiteKind::SettingLoad,
        length: 56,
        hash: "cd1788fdbef9991dd4f69d96f68c438bd9b739b149e532c4839db140f95ad6e7",
    },
    RateSite {
        rva: 0x224_359a,
        kind: SiteKind::SettingLoad,
        length: 58,
        hash: "dbf806417dd47b8d671825844b93516843e04d5c43cc3bc157cd473d9b905e50",
    },
    RateSite {
        rva: 0x224_1fdb,
        kind: SiteKind::SimulationRate,
        length: 25,
        hash: "8f23569c5501b2bf3c68aab953ce563647a47e6d2c872e4273b51a9d7f2365f1",
    },
];

/// Why a site is left as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// The site runs past the image, or is shorter than what it would
    /// become.
    #[error("it runs past the end of the image")]
    Outside,
    /// The bytes there are not the ones the record expects.
    #[error("its bytes differ from the known build's, so it is left as it is")]
    Differs,
}

/// `RAVANA_FRAME_INTERVAL_MS` read: a finite number of milliseconds from 0,
/// no wait, to 1000; `None` for anything else.
pub fn interval(text: &str) -> Option<f64> {
    let value: f64 = text.trim().parse().ok()?;
    (value.is_finite() && (0.0..=LONGEST_MS).contains(&value)).then_some(value)
}

/// The rate the title is given for an interval of `interval_ms`, with
/// `RAVANA_TITLE_FPS` as `title_fps`: `off`, or a value that is no rate up
/// to 1000, gives none; a rate gives itself; unset, an interval of 0 gives
/// 0, the title's "no limit", else 1000 / interval rounded and held to 1
/// to 1000.
pub fn rate(interval_ms: f64, title_fps: Option<&str>) -> Option<u32> {
    if let Some(asked) = title_fps {
        let asked = asked.trim();
        if asked.eq_ignore_ascii_case("off") {
            return None;
        }
        return asked.parse::<u32>().ok().filter(|&rate| rate <= FASTEST);
    }
    if interval_ms <= 0.0 {
        return Some(0);
    }
    let rounded = (LONGEST_MS / interval_ms).round().min(f64::from(FASTEST));
    Some(whole(rounded).clamp(1, FASTEST))
}

/// `value`, a whole number from 0 to 1000, as an integer.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a rounded rate from 0 to 1000"
)]
fn whole(value: f64) -> u32 {
    value as u32
}

/// The bytes a site of `kind` becomes for `rate`: a setting load becomes
/// `mov eax, rate` and a `nop`; the simulation rate's read `mov eax, rate`
/// (1000 for 0) and `jmp +13`, landing 20 bytes after the site.
pub fn replacement(kind: SiteKind, rate: u32) -> Vec<u8> {
    let mut bytes = vec![0xB8];
    match kind {
        SiteKind::SettingLoad => {
            bytes.extend(rate.to_le_bytes());
            bytes.push(0x90);
        }
        SiteKind::SimulationRate => {
            let rate = if rate == 0 { FASTEST } else { rate };
            bytes.extend(rate.to_le_bytes());
            bytes.extend([0xEB, 0x0D]);
        }
    }
    bytes
}

/// Whether `bytes`, a site's stock bytes as long as its record says, hash
/// to the record's hash.
pub fn matches(site: &RateSite, bytes: &[u8]) -> bool {
    bytes.len() == site.length && blake3::hash(bytes).to_hex().as_str() == site.hash
}

/// What `site` becomes for `rate` in an image of `image_size` bytes whose
/// bytes at the site are `stock` (as many as the record covers, fewer where
/// the image ends first).
///
/// # Errors
///
/// [`Refusal::Outside`] when the site runs past the image or is shorter
/// than its replacement, [`Refusal::Differs`] when `stock` is not what the
/// record expects.
pub fn change(
    site: &RateSite,
    image_size: u64,
    stock: &[u8],
    rate: u32,
) -> Result<Vec<u8>, Refusal> {
    let bytes = replacement(site.kind, rate);
    let end = u64::from(site.rva).checked_add(u64::try_from(site.length).unwrap_or(u64::MAX));
    if site.length < bytes.len() || end.is_none_or(|end| end > image_size) {
        return Err(Refusal::Outside);
    }
    if !matches(site, stock) {
        return Err(Refusal::Differs);
    }
    Ok(bytes)
}

/// The title's frame time for `rate`, in microseconds, truncated as the
/// title does: 0, and rates of 1000 and above, count as 1000.
pub fn frame_us(rate: u32) -> u32 {
    let rate = if rate == 0 || rate >= FASTEST {
        FASTEST
    } else {
        rate
    };
    truncated(1e6 / single(rate))
}

/// The title's frame interval for `rate` on a display of `display_hz`
/// (60, or 120 when the output has a 120 Hz mode), in microseconds.
pub fn interval_us(rate: u32, display_hz: u32) -> u32 {
    let table: [u32; 5] = if display_hz >= 120 {
        [8_333, 8_333, 16_667, 25_000, 33_333]
    } else {
        [16_667, 16_667, 33_333, 50_000, 66_667]
    };
    let per_second = truncated(1e6 / single(frame_us(rate))) & 0xFFFF;
    let index = if per_second <= display_hz {
        (display_hz / per_second.max(1)).min(4)
    } else {
        1
    };
    table[usize::try_from(index).unwrap_or(1).min(4)]
}

/// `value` in single precision, as the title computes.
#[expect(
    clippy::cast_precision_loss,
    reason = "rates and frame times fit single precision"
)]
fn single(value: u32) -> f32 {
    value as f32
}

/// `value` truncated towards zero, as the title converts.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "frame times and rates are positive and small"
)]
fn truncated(value: f32) -> u32 {
    value as u32
}
