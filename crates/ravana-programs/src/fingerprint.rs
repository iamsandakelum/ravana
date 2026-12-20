//! The translation fingerprint: what a translation depends on besides its
//! container. The build gives the hash of the translator's sources and the
//! names of every switch they quote; a run adds each of those switches'
//! values, then everything the translation is told: the host's facts and
//! the switches it is given. A kept translation is taken only under the
//! same fingerprint, so a changed source, switch or host translates again.
//! The screen effects left out are the one choice it leaves out: the cache
//! keeps a program's translation by the effects left out it draws, so a
//! change of them translates again only the programs that draw them.

use crate::emit::screen_effects::ScreenEffects;
use crate::emit::translate::Options;

#[cfg(test)]
mod source;

/// The hash of the translator's sources, as hex.
pub const SOURCE: &str = env!("RAVANA_PROGRAMS_SOURCE");

/// The switches the translator's sources quote, joined by commas.
const SWITCHES: &str = env!("RAVANA_PROGRAMS_SWITCHES");

/// The two lanes' FNV-1a offset bases.
const LANE_BASES: [u64; 2] = [0xCBF2_9CE4_8422_2325, 0x8422_2325_CBF2_9CE4];

/// The FNV-1a prime.
const PRIME: u64 = 0x0100_0000_01B3;

/// What each lane's index is multiplied by before it is mixed into each
/// byte.
const LANE_SALT: u8 = 0x9E;

/// FNV-1a 64 run as two lanes, a 128-bit hash cheap enough for keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Hash128([u64; 2]);

impl Hash128 {
    /// A hash of nothing yet.
    pub(crate) const fn new() -> Self {
        Self(LANE_BASES)
    }

    /// Mixes in `bytes`.
    pub(crate) fn bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            for (lane, hash) in (0_u8..).zip(self.0.iter_mut()) {
                let mixed = byte ^ lane.wrapping_mul(LANE_SALT);
                *hash = (*hash ^ u64::from(mixed)).wrapping_mul(PRIME);
            }
        }
    }

    /// The hash as 32 hex digits.
    pub(crate) fn hex(self) -> String {
        let [low, high] = self.0;
        format!("{low:016x}{high:016x}")
    }

    /// The hash as 16 bytes, the first lane's first.
    pub(crate) fn digest(self) -> [u8; 16] {
        let [low, high] = self.0;
        let mut out = [0; 16];
        out[..8].copy_from_slice(&low.to_le_bytes());
        out[8..].copy_from_slice(&high.to_le_bytes());
        out
    }
}

/// The names of the switches the translator's sources quote, sorted.
pub fn switch_names() -> impl Iterator<Item = &'static str> {
    SWITCHES.split(',').filter(|name| !name.is_empty())
}

/// The fingerprint of translations made with `options`, `value` giving
/// each switch's value where it is set: the sources' hash, whether debug
/// assertions are on, each switch's name and value, and every field of
/// `options`, as 32 hex digits; the screen effects' switches and the
/// effects left out are left out, as the cache keeps each program's
/// translation by those it draws.
pub fn fingerprint_with(options: &Options, value: impl Fn(&str) -> Option<String>) -> String {
    let mut hash = Hash128::new();
    hash.bytes(SOURCE.as_bytes());
    hash.bytes(&[u8::from(cfg!(debug_assertions))]);
    for name in switch_names() {
        hash.bytes(name.as_bytes());
        hash.bytes(b"=");
        if let Some(value) = value(name).filter(|_| !ScreenEffects::switch(name)) {
            hash.bytes(value.as_bytes());
        }
        hash.bytes(&[0]);
    }
    let mut shared = *options;
    shared.switches.effects_out = ScreenEffects::NONE;
    hash.bytes(format!("{shared:?}").as_bytes());
    hash.hex()
}

/// The fingerprint of translations made with `options` in this process,
/// each switch's value read from its environment.
pub fn fingerprint(options: &Options) -> String {
    fingerprint_with(options, |name| std::env::var(name).ok())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::source::{TestModules, outside_tests};
    use super::{Hash128, fingerprint_with, switch_names};
    use crate::emit::screen_effects::ScreenEffects;
    use crate::emit::translate::Options;
    use crate::lift::{SeeThrough, Steps};
    use crate::lower::options::NodeTests;
    use crate::native::ColourExport;

    /// The prefix of a switch's name.
    const SWITCH: &str = "RAVANA_";

    /// The prefix of the build's own values.
    const BUILT: &str = "RAVANA_PROGRAMS_";

    /// Every source file under `folder`, by its name relative to `root`
    /// with forward slashes, with its text.
    fn sources(root: &Path, folder: &Path, found: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(root, &path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let name = path.strip_prefix(root).unwrap().to_string_lossy();
                found.push((
                    name.replace('\\', "/"),
                    std::fs::read_to_string(&path).unwrap(),
                ));
            }
        }
    }

    /// Every switch name the translator's own code quotes in the files under
    /// `folder`: files only tests compile, by their names or as modules a
    /// `#[cfg(test)]` line declares, and the test modules files end with
    /// left out.
    fn quoted(folder: &Path, found: &mut BTreeSet<String>) {
        let mut files = Vec::new();
        sources(folder, folder, &mut files);
        let tests = TestModules::of(
            files
                .iter()
                .map(|(name, text)| (name.as_str(), text.as_str())),
        );
        for (_, whole) in files.iter().filter(|(name, _)| !tests.holds(name)) {
            let text = outside_tests(whole);
            let mut rest = text;
            while let Some(at) = rest.find(&format!("\"{SWITCH}")) {
                let after = &rest[at + 1..];
                let length = after
                    .bytes()
                    .take_while(|byte| {
                        byte.is_ascii_uppercase() || byte.is_ascii_digit() || *byte == b'_'
                    })
                    .count();
                let name = &after[..length];
                if after[length..].starts_with('"')
                    && name.len() > SWITCH.len()
                    && !name.starts_with(BUILT)
                {
                    found.insert(name.to_owned());
                }
                rest = &after[length..];
            }
        }
    }

    /// Every switch the translator's sources quote is one the fingerprint
    /// takes: read now from the sources, the list the build made holds it.
    #[test]
    fn every_switch_read_is_keyed() {
        let mut found = BTreeSet::new();
        quoted(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        let keyed: BTreeSet<String> = switch_names().map(str::to_owned).collect();
        assert!(!found.is_empty());
        let missing: Vec<&String> = found.difference(&keyed).collect();
        assert_eq!(missing, Vec::<&String>::new());
    }

    /// Spec 12 3.29 and B9: setting any switch the sources quote, or
    /// changing a host fact or a switch the translation is given, changes the
    /// fingerprint; the same settings give the same one. The screen
    /// effects' switches, and the effects left out, are the ones that leave
    /// it, as the cache keys the translations of the programs that draw them
    /// by them instead.
    #[test]
    fn every_setting_changes_the_fingerprint() {
        let options = Options::default();
        let unset = |_: &str| None;
        let plain = fingerprint_with(&options, unset);
        assert_eq!(plain, fingerprint_with(&options, unset));
        assert_eq!(plain.len(), 32);
        let mut effects = 0;
        for name in switch_names() {
            let set = |value: &str| {
                fingerprint_with(&options, |asked| {
                    (asked == name).then(|| String::from(value))
                })
            };
            if ScreenEffects::switch(name) {
                assert_eq!(set("0"), plain, "{name}");
                assert_eq!(set("1"), plain, "{name}");
                effects += 1;
            } else {
                assert_ne!(set("1"), plain, "{name}");
            }
        }
        assert_eq!(effects, ScreenEffects::EACH.len());
        let mut left_out = options;
        left_out.switches.effects_out = ScreenEffects::ALL;
        assert_eq!(fingerprint_with(&left_out, unset), plain);
        let mut host = options;
        host.host.widest_wave = 32;
        let mut floats = options;
        floats.host.float_forms = 0x17;
        let mut null = options;
        null.host.null_slot = 999_999;
        let mut title = options;
        title.host.title_slots = 737_855;
        let mut reports = options;
        reports.host.report_from = 606_783;
        let mut twins = options;
        twins.host.raw_twins = 1 << 21;
        let mut events = options;
        events.host.events = true;
        let mut early = options;
        early.switches.early_depth = !options.switches.early_depth;
        let mut nearest = options;
        nearest.switches.f16_nearest = true;
        let mut quad = options;
        quad.switches.quad_mask = Some(0);
        let mut exports = options;
        exports.switches.colour_exports.0[0] = ColourExport::Float16;
        let mut left_out = options;
        left_out.switches.left_out.elements = 1 << 5;
        let mut nodes = options;
        nodes.switches.node_tests = NodeTests::Read;
        let mut see_through = options;
        see_through.switches.see_through = SeeThrough::NONE;
        let mut steps = options;
        steps.switches.steps = Steps::NONE;
        let mut skipped = options;
        skipped.switches.see_through_steps = false;
        let mut forced = options;
        forced.switches.steps_bounded = false;
        let mut first_lanes = options;
        first_lanes.switches.steps_own_lanes = false;
        let mut uncapped = options;
        uncapped.switches.candidates = false;
        let mut layered = options;
        layered.host.layered = true;
        let mut nvidia = options;
        nvidia.host.nvidia = true;
        let mut plain_rows = nvidia;
        plain_rows.switches.user_zero = false;
        assert_ne!(
            fingerprint_with(&plain_rows, unset),
            fingerprint_with(&nvidia, unset),
            "hidden rows"
        );
        for (label, changed) in [
            ("widest wave", host),
            ("float forms", floats),
            ("null slot", null),
            ("title slots", title),
            ("report from", reports),
            ("raw twins", twins),
            ("events", events),
            ("early depth", early),
            ("f16 nearest", nearest),
            ("quad mask", quad),
            ("colour exports", exports),
            ("elements left out", left_out),
            ("node tests", nodes),
            ("see-through walks", see_through),
            ("stepped walks", steps),
            ("see-through walks skipping", skipped),
            ("bounded walks forced opaque", forced),
            ("stepped walks' first lanes", first_lanes),
            ("walks of candidates uncapped", uncapped),
            ("nvidia", nvidia),
            ("layered", layered),
            ("rows as named", plain_rows),
        ] {
            assert_ne!(fingerprint_with(&changed, unset), plain, "{label}");
        }
    }

    /// The sun shadow's paired pixels off key translations apart: the
    /// switch is one the fingerprint takes, and at `1`, with the options it
    /// sets as the runtime reads them, it gives another fingerprint, and
    /// so another folder of kept translations.
    #[test]
    fn shadow_pairs_off_key_translations_apart() {
        let read = |name: &str| (name == "RAVANA_SHADOW_PAIRS_OFF").then(|| String::from("1"));
        assert!(switch_names().any(|name| name == "RAVANA_SHADOW_PAIRS_OFF"));
        let options = Options {
            switches: crate::emit::switches::lower_switches(read),
            ..Options::default()
        };
        assert!(options.switches.shadow_pairs_off);
        let plain = fingerprint_with(&Options::default(), |_| None);
        assert_ne!(fingerprint_with(&options, read), plain);
        assert_ne!(fingerprint_with(&Options::default(), read), plain);
        assert_ne!(fingerprint_with(&options, |_| None), plain);
    }

    /// A variable the translator does not read, as the launcher sets for the
    /// game and tests read, leaves the fingerprint as it is, so the game and
    /// `ravana shaders` keep one set of translations.
    #[test]
    fn unread_variables_leave_the_fingerprint() {
        let options = Options::default();
        let plain = fingerprint_with(&options, |_| None);
        for name in [
            "RAVANA_GAME_DIR",
            "RAVANA_HOME",
            "RAVANA_LOG_FILE",
            "RAVANA_BUILD",
            "RAVANA_CONSOLE",
            "RAVANA_OUTPUT",
            "RAVANA_WINDOWED",
            "RAVANA_AMBIENT",
            "RAVANA_MONITOR",
            "RAVANA_RESOLUTION",
            "RAVANA_REFRESH",
        ] {
            assert!(!switch_names().any(|keyed| keyed == name), "{name}");
            let set = fingerprint_with(&options, |asked| {
                (asked == name).then(|| String::from("E:/Games"))
            });
            assert_eq!(set, plain, "{name}");
        }
    }

    /// The two-lane hash of nothing is its two bases.
    #[test]
    fn hashes_in_two_lanes() {
        assert_eq!(Hash128::new().hex(), "cbf29ce48422232584222325cbf29ce4");
        let mut hash = Hash128::new();
        hash.bytes(b"a");
        assert_eq!(&hash.hex()[..16], "af63dc4c8601ec8c");
    }
}
