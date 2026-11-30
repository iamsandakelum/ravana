//! What input does, in the log, for runs that check it.
//! `RAVANA_INPUT_TRACE=1` logs each change of situation with the signals
//! behind it, each pad the keys change and how long the game took to read
//! it, changes of device, and the screens shown every quarter second;
//! `RAVANA_INPUT_TRACE=2` also logs the game's own input values for the
//! menus and the pointer as they change. Keys are never logged by name.

use crate::context::{Context, Micros, Signals};
use crate::device::Device;
use crate::game::Live;
use crate::mapper::Delivery;
use crate::pad::Pad;

/// How often the screens shown are logged.
const CENSUS: Micros = 250_000;

/// How often the game's input values are read.
const MONITOR: Micros = 16_000;

/// The inputs watched: the menus' and the pointer's.
const WATCHED: [std::ops::RangeInclusive<usize>; 2] = [380..=455, 564..=575];

/// Pads published and not yet read, kept at most.
const PENDING: usize = 64;

/// The trace's state.
#[derive(Debug, Clone, Default)]
pub struct Trace {
    /// How much is logged: 0 nothing, 1 changes, 2 the game's inputs too.
    level: u8,
    /// Pads published and not yet read: their reading and when.
    pending: Vec<(u64, Micros)>,
    /// When the screens were last logged.
    census: Micros,
    /// The screens last logged.
    shown: Vec<u32>,
    /// When the game's inputs were last read.
    monitor: Micros,
    /// The game's inputs last read.
    values: Vec<Option<i32>>,
}

/// The level `RAVANA_INPUT_TRACE` asks for.
fn asked() -> u8 {
    std::env::var("RAVANA_INPUT_TRACE")
        .ok()
        .and_then(|value| value.trim().parse::<u8>().ok())
        .unwrap_or(0)
        .min(2)
}

impl Trace {
    /// The trace `RAVANA_INPUT_TRACE` asks for.
    #[must_use]
    pub fn from_environment() -> Self {
        let level = asked();
        if level > 0 {
            tracing::info!(target: "input", level, "input trace on");
        }
        Self {
            level,
            ..Self::default()
        }
    }

    /// Whether anything is logged.
    #[must_use]
    pub const fn on(&self) -> bool {
        self.level > 0
    }

    /// The situation changed to `context`, the `changes`th, from `signals`.
    pub fn context(&self, context: Context, changes: u32, signals: Option<&Signals>) {
        if !self.on() {
            return;
        }
        tracing::info!(
            target: "input",
            stack = ?context.stack,
            soft_menu = context.soft_menu,
            changes,
            signals = ?signals,
            "situation"
        );
    }

    /// The keys published `pad` in the reading `sequence` at `now`.
    pub fn pad(&mut self, pad: &Pad, sequence: u64, now: Micros) {
        if !self.on() {
            return;
        }
        tracing::info!(
            target: "input",
            sequence,
            buttons = format_args!("{:#x}", pad.buttons),
            left = format_args!("{:.2},{:.2}", pad.left_x, pad.left_y),
            right = format_args!("{:.2},{:.2}", pad.right_x, pad.right_y),
            triggers = format_args!("{:.2},{:.2}", pad.left_trigger, pad.right_trigger),
            "keys moved the pad"
        );
        if self.pending.len() >= PENDING {
            self.pending.remove(0);
        }
        self.pending.push((sequence, now));
    }

    /// The game has read up to `delivery`: logs how long each pad waited.
    pub fn delivered(&mut self, delivery: Delivery) {
        if !self.on() {
            return;
        }
        self.pending.retain(|(sequence, at)| {
            if *sequence > delivery.sequence {
                return true;
            }
            tracing::info!(
                target: "input",
                sequence,
                after_ms = delivery.at.saturating_sub(*at) / 1_000,
                "the game read the pad"
            );
            false
        });
    }

    /// The device in use changed to `device`, the `generation`th change.
    pub fn device(&self, device: Device, generation: u64) {
        if self.on() {
            tracing::info!(target: "input", ?device, generation, "prompts follow");
        }
    }

    /// Logs the screens `game` shows when they changed, at most every
    /// quarter second, and at level 2 the game's input values that
    /// changed.
    pub fn game(&mut self, game: &Live, now: Micros) {
        if self.on() && now.saturating_sub(self.census) >= CENSUS {
            self.census = now;
            if let Some(shown) = game.screens_shown()
                && shown != self.shown
            {
                let names: Vec<String> = shown.iter().map(|hash| format!("{hash:#010x}")).collect();
                tracing::info!(target: "input", screens = %names.join(" "), "screens shown");
                self.shown = shown;
            }
        }
        if self.level >= 2 && now.saturating_sub(self.monitor) >= MONITOR {
            self.monitor = now;
            self.watch(game);
        }
    }

    /// Logs every watched input whose value changed, in hundredths.
    fn watch(&mut self, game: &Live) {
        let inputs = WATCHED.iter().flat_map(Clone::clone);
        if self.values.is_empty() {
            self.values = vec![None; inputs.clone().count()];
        }
        for (slot, input) in self.values.iter_mut().zip(inputs) {
            let value = game.input_value(input).map(hundredths);
            if value != *slot {
                if let Some(value) = value {
                    tracing::info!(
                        target: "input",
                        input,
                        value = format_args!("{:.2}", f64::from(value) / 100.0),
                        "the game's input"
                    );
                }
                *slot = value;
            }
        }
    }
}

/// `value` in hundredths, rounded.
#[expect(clippy::cast_possible_truncation, reason = "an input's value, -1 to 1")]
fn hundredths(value: f32) -> i32 {
    (value.clamp(-100.0, 100.0) * 100.0).round() as i32
}
