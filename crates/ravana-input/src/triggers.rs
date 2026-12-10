//! The adaptive triggers' effects the game asks for, as the DualSense
//! takes them. The game hands its pad effects to one function as a list of
//! objects, each with a kind, a target and sixteen bytes of values: the
//! targets 2 and 3 are the left and right triggers, 4 the light bar. Each
//! trigger keeps the effect it was given until the game sends another. The
//! DualSense takes an effect as eleven bytes: a mode, then which of its
//! ten zones act and how strongly, three bits a zone.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

/// The mode that lets a trigger go.
const RELEASE: u8 = 0x05;

/// The mode of resistance per zone.
const RESIST: u8 = 0x21;

/// The mode of resistance between two zones that gives way.
const WEAPON: u8 = 0x25;

/// The mode of vibration per zone.
const SHAKE: u8 = 0x26;

/// A trigger's effect as the game describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// No effect.
    Off,
    /// Resistance from zone `from`, 0 to 9, on, `strength` 1 to 8.
    Resist {
        /// The first zone.
        from: u8,
        /// The strength.
        strength: u8,
    },
    /// Resistance between zones `start` and `end` that gives way.
    Weapon {
        /// The first zone, 2 to 7.
        start: u8,
        /// The last, past the first, up to 8.
        end: u8,
        /// The strength, 1 to 8.
        strength: u8,
    },
    /// Vibration from zone `from` on.
    Shake {
        /// The first zone.
        from: u8,
        /// The amplitude, 1 to 8.
        amplitude: u8,
        /// The frequency, in hertz.
        frequency: u8,
    },
    /// Resistance per zone, 0 to 8 each.
    Zones([u8; 10]),
    /// Vibration per zone at `frequency` hertz.
    ShakeZones {
        /// The frequency, in hertz.
        frequency: u8,
        /// The amplitude per zone, 0 to 8 each.
        amplitudes: [u8; 10],
    },
    /// Resistance from `start` to `end`, its strength going from `from` to
    /// `to`.
    Slope {
        /// The first zone.
        start: u8,
        /// The last.
        end: u8,
        /// The strength at the first.
        from: u8,
        /// The strength at the last.
        to: u8,
    },
}

/// The effect of the game's `kind` with `values`; none for a kind that is
/// not a trigger's.
#[must_use]
pub fn decode(kind: i32, values: &[u8; 16]) -> Option<Effect> {
    let zones = |at: usize| -> [u8; 10] {
        let mut out = [0_u8; 10];
        out.copy_from_slice(&values[at..at + 10]);
        out
    };
    Some(match kind {
        2 => Effect::Off,
        3 => Effect::Resist {
            from: values[0],
            strength: values[1],
        },
        4 => Effect::Weapon {
            start: values[0],
            end: values[1],
            strength: values[2],
        },
        5 => Effect::Shake {
            from: values[0],
            amplitude: values[1],
            frequency: values[2],
        },
        7 => Effect::Zones(zones(0)),
        8 => Effect::Slope {
            start: values[0],
            end: values[1],
            from: values[2],
            to: values[3],
        },
        9 => Effect::ShakeZones {
            frequency: values[0],
            amplitudes: zones(1),
        },
        _ => return None,
    })
}

/// The eleven bytes of `mode` with `strengths` per zone, 0 for a zone that
/// does not act; a release where none acts.
fn zoned(mode: u8, strengths: &[u8; 10]) -> [u8; 11] {
    let mut out = [0_u8; 11];
    let mut acting = 0_u16;
    let mut packed = 0_u32;
    for (zone, &strength) in (0_u32..).zip(strengths) {
        if strength > 0 {
            acting |= 1 << zone;
            packed |= u32::from((strength.min(8) - 1) & 7) << (3 * zone);
        }
    }
    if acting == 0 {
        out[0] = RELEASE;
        return out;
    }
    out[0] = mode;
    out[1..3].copy_from_slice(&acting.to_le_bytes());
    out[3..7].copy_from_slice(&packed.to_le_bytes());
    out
}

/// Every zone from `from` on at `strength`.
fn from_zone(from: u8, strength: u8) -> [u8; 10] {
    let mut zones = [0_u8; 10];
    for zone in zones.iter_mut().skip(usize::from(from.min(9))) {
        *zone = strength;
    }
    zones
}

/// The strength of a slope from `from` at `start` to `to` at `end`, at
/// `zone`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a strength rounded between two bytes"
)]
fn slope_at(zone: u8, (start, end): (u8, u8), (from, to): (u8, u8)) -> u8 {
    let rise = (f32::from(to) - f32::from(from)) / f32::from(end - start);
    (f32::from(from) + rise * f32::from(zone - start))
        .round()
        .clamp(0.0, 8.0) as u8
}

/// The DualSense's eleven bytes for `effect`.
#[must_use]
pub fn bytes(effect: Effect) -> [u8; 11] {
    let release = {
        let mut out = [0_u8; 11];
        out[0] = RELEASE;
        out
    };
    match effect {
        Effect::Off => release,
        Effect::Resist { from, strength } => zoned(RESIST, &from_zone(from, strength)),
        Effect::Weapon {
            start,
            end,
            strength,
        } => {
            if strength == 0 {
                return release;
            }
            let start = start.clamp(2, 7);
            let end = end.clamp(start + 1, 8);
            let mut out = [0_u8; 11];
            out[0] = WEAPON;
            out[1..3].copy_from_slice(&((1_u16 << start) | (1_u16 << end)).to_le_bytes());
            out[3] = (strength.min(8) - 1) & 7;
            out
        }
        Effect::Shake {
            from,
            amplitude,
            frequency,
        } => shaken(frequency, &from_zone(from, amplitude)),
        Effect::Zones(strengths) => zoned(RESIST, &strengths),
        Effect::ShakeZones {
            frequency,
            amplitudes,
        } => shaken(frequency, &amplitudes),
        Effect::Slope {
            start,
            end,
            from,
            to,
        } => {
            let start = start.min(8);
            let end = end.clamp(start + 1, 9);
            let mut zones = [0_u8; 10];
            for (zone, strength) in (0_u8..).zip(zones.iter_mut()) {
                if zone >= start {
                    *strength = if zone <= end {
                        slope_at(zone, (start, end), (from, to))
                    } else {
                        to
                    };
                }
            }
            zoned(RESIST, &zones)
        }
    }
}

/// Vibration of `amplitudes` per zone at `frequency` hertz; a release at
/// no frequency.
fn shaken(frequency: u8, amplitudes: &[u8; 10]) -> [u8; 11] {
    let mut out = zoned(SHAKE, amplitudes);
    if frequency == 0 {
        out = [0; 11];
        out[0] = RELEASE;
    } else if out[0] == SHAKE {
        out[9] = frequency;
    }
    out
}

/// What the game asked of the pad last: the left trigger's bytes, the
/// right's, and the light bar's colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Asked {
    /// The left trigger's bytes, all 0 for none given.
    pub left: [u8; 11],
    /// The right trigger's bytes, all 0 for none given.
    pub right: [u8; 11],
    /// The light bar's colour, when the game set one.
    pub colour: Option<[u8; 3]>,
}

/// What the game asked of the pad last.
static ASKED: Mutex<Asked> = Mutex::new(Asked {
    left: [0; 11],
    right: [0; 11],
    colour: None,
});

/// How many times the game changed what it asks; 0 before the first.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// Takes one of the game's pad effects: `kind` with `values` for `target`,
/// 2 the left trigger, 3 the right, 4 the light bar, whose kind 1 sets a
/// colour; others are left. Called on the game's thread.
pub fn take(target: u32, kind: i32, values: &[u8; 16]) {
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    let before = *asked;
    match target {
        2 | 3 => {
            let Some(effect) = decode(kind, values) else {
                return;
            };
            let bytes = bytes(effect);
            let slot = if target == 2 {
                &mut asked.left
            } else {
                &mut asked.right
            };
            *slot = if bytes[0] == RELEASE { [0; 11] } else { bytes };
        }
        4 if kind == 1 => asked.colour = Some([values[0], values[1], values[2]]),
        _ => return,
    }
    if *asked != before {
        CHANGES.fetch_add(1, Ordering::Release);
    }
}

/// What the game asks of the pad now, and how many times it changed.
#[must_use]
pub fn asked() -> (Asked, u64) {
    let asked = *ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    (asked, CHANGES.load(Ordering::Acquire))
}

#[cfg(test)]
mod tests {
    use super::{Effect, asked, bytes, decode, take};

    /// Resistance from a zone on sets that zone and those after it, at the
    /// strength less one, three bits each.
    #[test]
    fn resists_from_a_zone() {
        let out = bytes(Effect::Resist {
            from: 8,
            strength: 8,
        });
        assert_eq!(out[0], 0x21);
        assert_eq!(u16::from_le_bytes([out[1], out[2]]), 0b11_0000_0000);
        assert_eq!(
            u32::from_le_bytes([out[3], out[4], out[5], out[6]]),
            7 << 24 | 7 << 27
        );
    }

    /// A weapon sets its two zones; no strength or no frequency releases.
    #[test]
    fn weapons_and_releases() {
        let out = bytes(Effect::Weapon {
            start: 2,
            end: 5,
            strength: 4,
        });
        assert_eq!(&out[..4], &[0x25, 0b0010_0100, 0, 3]);
        let none = Effect::Weapon {
            start: 2,
            end: 5,
            strength: 0,
        };
        assert_eq!(bytes(none)[0], 0x05);
        let still = Effect::Shake {
            from: 0,
            amplitude: 4,
            frequency: 0,
        };
        assert_eq!(bytes(still)[0], 0x05);
        let shake = bytes(Effect::Shake {
            from: 0,
            amplitude: 4,
            frequency: 30,
        });
        assert_eq!((shake[0], shake[9]), (0x26, 30));
    }

    /// The game's kinds read as their effects; an unknown kind is none.
    #[test]
    fn decodes_the_games_kinds() {
        let mut values = [0_u8; 16];
        values[..3].copy_from_slice(&[3, 6, 2]);
        assert_eq!(
            decode(4, &values),
            Some(Effect::Weapon {
                start: 3,
                end: 6,
                strength: 2
            })
        );
        assert_eq!(decode(2, &values), Some(Effect::Off));
        assert_eq!(decode(11, &values), None);
    }

    /// The game's effects land on their triggers and its colour on the
    /// light bar, each change counted; a release clears the trigger.
    #[test]
    fn takes_the_games_effects() {
        let (_, before) = asked();
        let mut values = [0_u8; 16];
        values[..2].copy_from_slice(&[0, 8]);
        take(3, 3, &values);
        let (now, changes) = asked();
        assert_eq!(now.right[0], 0x21);
        assert!(changes > before);
        take(3, 2, &values);
        assert_eq!(asked().0.right, [0; 11]);
        values[..3].copy_from_slice(&[255, 0, 0]);
        take(4, 1, &values);
        assert_eq!(asked().0.colour, Some([255, 0, 0]));
    }
}
