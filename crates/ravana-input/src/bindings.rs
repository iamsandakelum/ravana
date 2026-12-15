//! The one table of keys every part of input reads: built from the
//! defaults and `[controls]`, layer by layer with inheritance, into what
//! each key does on the pad in every stack of layers, and, read the other
//! way, which keys stand for each control of the pad in prompts. Built
//! once per change of the file and published whole; readers hold one
//! table and never see half of an edit.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};

use crate::action::{self, ALL_CONTROLS, Action, CONTROLS, Control, Kind, Side, Stick, Target};
use crate::defaults;
use crate::key::{self, KEYS, Key};
use crate::layer::{self, Inherit, LAYERS, Layer, STACKS, Stack};
use crate::layout::{self, Layout, Situation};
use crate::native::Native;
use crate::settings::{Change, Controls, Problem, Settings, closest};

/// What a key does on the pad in a layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Output {
    /// Holds a button, or pulls a trigger fully, while the key is held.
    Button(Control),
    /// Taps a button or trigger, however long the key is held.
    Tap(Control),
    /// Holds a button or trigger for at least the hold time, however
    /// short the press.
    HoldOnly(Control),
    /// Pushes a stick fully one way while the key is held.
    Axis(Control),
    /// Halves how far keys push the left stick while held.
    Walk,
    /// Presses both sticks while the key is held, at least a frame.
    Sticks,
    /// Hands the mouse back to the camera while held, where it flies or
    /// steers.
    FreeLook,
    /// Hands the mouse to a pointer on the right stick while held.
    Pointer,
    /// Pulls a trigger partway while the key is held, as far as the
    /// trigger's trims set it, half at first.
    Squeeze(Control),
    /// Moves how far a trigger's squeeze pulls it while the key is held:
    /// further where `true`, else less.
    Trim(Control, bool),
    /// Holds an action on the game's keyboard device while the key is
    /// held; a wheel's notch holds it a tenth of a second.
    Native(Native),
    /// Nothing: the key is swallowed.
    Nothing,
}

impl Output {
    /// The control a press of kind `kind` of the key reaches, if it does.
    #[must_use]
    pub const fn covers(self, kind: Kind) -> Option<Control> {
        match (self, kind) {
            (Self::Button(control) | Self::Axis(control), _)
            | (Self::Tap(control), Kind::Tap)
            | (Self::HoldOnly(control), Kind::Hold) => Some(control),
            _ => None,
        }
    }

    /// The control it ends on, if any.
    #[must_use]
    pub const fn control(self) -> Option<Control> {
        match self {
            Self::Button(control)
            | Self::Tap(control)
            | Self::HoldOnly(control)
            | Self::Axis(control) => Some(control),
            Self::Walk
            | Self::Sticks
            | Self::FreeLook
            | Self::Pointer
            | Self::Squeeze(_)
            | Self::Trim(..)
            | Self::Native(_)
            | Self::Nothing => None,
        }
    }
}

/// What a key does in a stack: its output, and the layer that gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    /// The output.
    pub output: Output,
    /// The layer.
    pub layer: Layer,
    /// The number of the first of the layer's actions the key is bound
    /// to.
    pub action: usize,
}

/// Up to four keys, in the order prompts prefer them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Keycaps {
    /// The keys.
    keys: [Option<Key>; 4],
}

impl Keycaps {
    /// Adds `key` at the end unless it is there or the list is full.
    fn push(&mut self, key: Key) {
        if self.keys.contains(&Some(key)) {
            return;
        }
        if let Some(free) = self.keys.iter_mut().find(|slot| slot.is_none()) {
            *free = Some(key);
        }
    }

    /// The keys, the preferred first.
    pub fn iter(&self) -> impl Iterator<Item = Key> + '_ {
        self.keys.iter().map_while(|key| *key)
    }

    /// The preferred key.
    #[must_use]
    pub const fn first(&self) -> Option<Key> {
        self.keys[0]
    }
}

/// What one layer does: its actions, their keys, and each key's output.
#[derive(Debug, Clone)]
struct Resolved {
    /// The actions.
    actions: Vec<Action>,
    /// The keys of each action, in the order the file or the defaults
    /// list them.
    keys: Vec<Vec<Key>>,
    /// Each key's output.
    outputs: Vec<Option<Output>>,
    /// Whether `[controls]` changed each action's keys, by the action's
    /// number: the set of actions the file changed, not those inheriting a
    /// change.
    changed: Vec<bool>,
    /// Whether the file gave each of each action's keys, as `keys` lists
    /// them, itself or through the layer this one inherits from.
    given: Vec<Vec<bool>>,
}

/// A key the file binds that a default of another action had in the same
/// situation: the default gives it up, so a file written before a default
/// key was added still builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Taken {
    /// The key.
    pub key: Key,
    /// The situation.
    pub layer: Layer,
    /// The action the file binds it to.
    pub by: &'static str,
    /// The action whose default had it.
    pub from: &'static str,
    /// Whether that action is left with no key.
    pub emptied: bool,
}

impl std::fmt::Display for Taken {
    /// Writes the line the log gives it, as `K: your accept binding takes
    /// it from scroll_down in menu`, saying when the action is left with no
    /// key.
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            out,
            "{}: your {} binding takes it from {} in {}",
            self.key.name(),
            self.by,
            self.from,
            self.layer.name()
        )?;
        if self.emptied {
            write!(out, ", which now has no key")?;
        }
        Ok(())
    }
}

/// The table.
#[derive(Debug, Clone)]
pub struct Table {
    /// The settings it was built with.
    settings: Settings,
    /// How many actions `[controls]` changed.
    changes: usize,
    /// Its place among the tables published, from 1; 0 until published.
    generation: u64,
    /// Every layer, by [`Layer::index`].
    layers: Vec<Resolved>,
    /// The keys the file took from defaults, layer by layer.
    taken: Vec<Taken>,
    /// Each key's slot in every stack, by [`Stack::index`] and then
    /// [`Key::index`].
    forward: Vec<Option<Slot>>,
    /// The keys for every control and kind in every stack, by stack, then
    /// control, then tap and hold.
    reverse: Vec<[Keycaps; 2]>,
}

impl Table {
    /// Builds the table `controls` describe over the defaults.
    ///
    /// # Errors
    ///
    /// Returns every mistake found: unknown actions, keys bound to two
    /// things in one layer, holds on the wheel, a menu left without
    /// Enter or Esc.
    pub fn build(controls: &Controls) -> Result<Self, Vec<Problem>> {
        let settings = controls.settings;
        let mut problems = Vec::new();
        let actions: Vec<Vec<Action>> = LAYERS
            .iter()
            .map(|layer| layer::actions(*layer, settings.layout_for(*layer), settings.view_button))
            .collect();
        for change in &controls.changes {
            check_change(change, &actions[change.layer.index()], &mut problems);
        }
        let mut layers: Vec<Resolved> = Vec::with_capacity(LAYERS.len());
        let mut taken = Vec::new();
        for layer in LAYERS {
            let own = &actions[layer.index()];
            let mut found: Vec<Vec<(Key, bool)>> = own
                .iter()
                .map(|action| keys_of(layer, action, &controls.changes, &actions, &layers))
                .collect();
            yield_defaults(layer, own, &mut found, &mut taken);
            yield_inherited(layer, own, &controls.changes, &mut found);
            let mut keys: Vec<Vec<Key>> = found
                .iter()
                .map(|keys| keys.iter().map(|(key, _)| *key).collect())
                .collect();
            if matches!(layer, Layer::Menu | Layer::Map) {
                keep_fallback(
                    layer,
                    own,
                    &mut keys,
                    key::ENTER,
                    "accept",
                    controls,
                    &mut problems,
                );
                keep_fallback(
                    layer,
                    own,
                    &mut keys,
                    key::ESC,
                    "back",
                    controls,
                    &mut problems,
                );
            }
            let outputs = outputs_of(
                layer,
                own,
                &keys,
                settings.layout_for(layer),
                controls,
                &mut problems,
            );
            let changed = own
                .iter()
                .map(|action| {
                    controls
                        .changes
                        .iter()
                        .any(|change| change.layer == layer && change.action == action.name)
                })
                .collect();
            let given = keys
                .iter()
                .zip(&found)
                .map(|(keys, found)| {
                    keys.iter()
                        .map(|key| found.iter().any(|(bound, file)| bound == key && *file))
                        .collect()
                })
                .collect();
            layers.push(Resolved {
                actions: own.clone(),
                keys,
                outputs,
                changed,
                given,
            });
        }
        if !problems.is_empty() {
            return Err(distinct(problems));
        }
        let mut table = Self {
            settings,
            changes: controls.changes.len(),
            generation: 0,
            layers,
            taken,
            forward: vec![None; STACKS * KEYS],
            reverse: vec![[Keycaps::default(); 2]; STACKS * CONTROLS],
        };
        for stack in Stack::all() {
            table.fill(stack);
        }
        Ok(table)
    }

    /// A table that binds nothing, for when even the defaults fail.
    fn empty(settings: Settings) -> Self {
        Self {
            settings,
            changes: 0,
            generation: 0,
            layers: LAYERS
                .iter()
                .map(|_| Resolved {
                    actions: Vec::new(),
                    keys: Vec::new(),
                    outputs: vec![None; KEYS],
                    changed: Vec::new(),
                    given: Vec::new(),
                })
                .collect(),
            taken: Vec::new(),
            forward: vec![None; STACKS * KEYS],
            reverse: vec![[Keycaps::default(); 2]; STACKS * CONTROLS],
        }
    }

    /// Fills the slots and prompt keys of `stack`.
    fn fill(&mut self, stack: Stack) {
        let layers = stack.layers();
        let base = stack.index();
        for key in 0..KEYS {
            let slot = layers.iter().find_map(|layer| {
                let resolved = &self.layers[layer.index()];
                let output = resolved.outputs[key]?;
                let action = resolved
                    .keys
                    .iter()
                    .position(|keys| keys.iter().any(|bound| bound.index() == key))?;
                Some(Slot {
                    output,
                    layer: *layer,
                    action,
                })
            });
            self.forward[base * KEYS + key] = slot;
        }
        for control in ALL_CONTROLS {
            for (column, kind) in [Kind::Tap, Kind::Hold].into_iter().enumerate() {
                let keycaps = self.keycaps_for(&layers, control, kind);
                self.reverse[base * CONTROLS + control.index()][column] = keycaps;
            }
        }
    }

    /// The keys standing for `control` pressed as `kind` in a stack of
    /// `layers`, top first: the mouse first for a stick the camera reads,
    /// as it is what looks; then a layer's keys that a higher layer does not
    /// take, actions of exactly that press first, then those of every
    /// press, then any whose key reaches it.
    fn keycaps_for(&self, layers: &[Layer], control: Control, kind: Kind) -> Keycaps {
        let mut keycaps = Keycaps::default();
        let looks = layers.iter().any(|layer| {
            layer.kind() != layer::Kind::Exclusive
                && self.layers[layer.index()].actions.iter().any(|action| {
                    action.name.starts_with("look_") && action.target == Target::Axis(control)
                })
        });
        if looks {
            keycaps.push(Key::MOTION);
        }
        for pass in 0..3 {
            for (depth, layer) in layers.iter().enumerate() {
                let resolved = &self.layers[layer.index()];
                for (action, keys) in resolved.actions.iter().zip(&resolved.keys) {
                    if preference(action.target, kind) != pass {
                        continue;
                    }
                    for key in keys {
                        let taken = layers[..depth].iter().any(|higher| {
                            self.layers[higher.index()].outputs[key.index()].is_some()
                        });
                        let reaches = resolved.outputs[key.index()]
                            .and_then(|output| output.covers(kind))
                            == Some(control);
                        if !taken && reaches {
                            keycaps.push(*key);
                        }
                    }
                }
            }
        }
        keycaps
    }

    /// The stick the game looks with and the trigger it aims with in
    /// `stack`, as the game's own layout in effect for its base layer
    /// places them: the left stick and the right trigger in the left-handed
    /// layout; the right stick and the left trigger elsewhere, menus
    /// included.
    #[must_use]
    pub(crate) fn look_controls(&self, stack: Stack) -> (Stick, Control) {
        let Stack::Base(base, _) = stack else {
            return (Stick::Right, Control::LeftTrigger);
        };
        let Some(situation) = base.situation() else {
            return (Stick::Right, Control::LeftTrigger);
        };
        let laid = self.settings.layout_for(base);
        (
            layout::look_stick(laid, situation),
            layout::aim_trigger(laid, situation),
        )
    }

    /// The settings.
    #[must_use]
    pub const fn settings(&self) -> &Settings {
        &self.settings
    }

    /// How many actions `[controls]` changed.
    #[must_use]
    pub const fn changes(&self) -> usize {
        self.changes
    }

    /// The keys the file took from other actions' defaults.
    #[must_use]
    pub(crate) fn taken(&self) -> &[Taken] {
        &self.taken
    }

    /// Its place among the tables published.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// The first key that presses both sticks at once in `stack`, as the
    /// special ability's; none where no key does.
    #[must_use]
    pub fn both_sticks_key(&self, stack: Stack) -> Option<Key> {
        (0..KEYS).filter_map(Key::from_index).find(|key| {
            self.slot(stack, *key)
                .is_some_and(|slot| slot.output == Output::Sticks)
        })
    }

    /// What `key` does in `stack`.
    #[must_use]
    pub fn slot(&self, stack: Stack, key: Key) -> Option<Slot> {
        self.forward
            .get(stack.index() * KEYS + key.index())
            .copied()
            .flatten()
    }

    /// The keys that stand for `control` pressed as `kind` in `stack`,
    /// the preferred first.
    #[must_use]
    pub fn keycaps(&self, stack: Stack, control: Control, kind: Kind) -> Keycaps {
        let column = usize::from(kind == Kind::Hold);
        self.reverse
            .get(stack.index() * CONTROLS + control.index())
            .map_or_else(Keycaps::default, |pair| pair[column])
    }

    /// The key a prompt for `control` shows in `stack`: for a known kind
    /// its preferred key; for an unknown kind only a key that is right
    /// tapped and held alike, so a prompt never names a wrong key.
    #[must_use]
    pub fn keycap(&self, stack: Stack, control: Control, kind: Option<Kind>) -> Option<Key> {
        if let Some(kind) = kind {
            return self.keycaps(stack, control, kind).first();
        }
        let tap = self.keycaps(stack, control, Kind::Tap).first();
        let hold = self.keycaps(stack, control, Kind::Hold).first();
        (tap == hold || hold.is_none()).then_some(tap).flatten()
    }

    /// The actions of `layer`.
    #[must_use]
    pub fn actions(&self, layer: Layer) -> &[Action] {
        &self.layers[layer.index()].actions
    }

    /// The keys of `layer`'s action number `action`.
    #[must_use]
    pub fn bound(&self, layer: Layer, action: usize) -> &[Key] {
        self.layers[layer.index()]
            .keys
            .get(action)
            .map_or(&[], Vec::as_slice)
    }

    /// What `key` does in `layer` alone.
    #[must_use]
    pub fn output(&self, layer: Layer, key: Key) -> Option<Output> {
        self.layers[layer.index()].outputs[key.index()]
    }

    /// Whether `[controls]` changed the keys of `layer`'s action number
    /// `action` itself, rather than the layer inheriting them.
    #[must_use]
    pub fn changed(&self, layer: Layer, action: usize) -> bool {
        self.layers[layer.index()]
            .changed
            .get(action)
            .copied()
            .unwrap_or(false)
    }
}

/// How much `target` is preferred for a prompt of `kind`: 0 for actions
/// of exactly that press or a stick, 1 for actions of every press, 2 for
/// the rest.
fn preference(target: Target, kind: Kind) -> usize {
    match (target, kind) {
        (Target::Press(_, Side::Tap), Kind::Tap)
        | (Target::Press(_, Side::Hold), Kind::Hold)
        | (Target::Axis(_), _) => 0,
        (Target::Press(_, Side::Both), _) => 1,
        _ => 2,
    }
}

/// Checks that `change` names an action of its layer.
fn check_change(change: &Change, actions: &[Action], problems: &mut Vec<Problem>) {
    if actions.iter().any(|action| action.name == change.action) {
        return;
    }
    let names: Vec<&str> = actions.iter().map(|action| action.name).collect();
    let hint = closest(&change.action, &names)
        .map_or_else(String::new, |name| format!(" (did you mean \"{name}\"?)"));
    let message = if names.is_empty() {
        format!("{} has no actions to bind", change.layer.name())
    } else {
        format!(
            "\"{}\" is not an action of {}{hint}",
            change.action,
            change.layer.name()
        )
    };
    problems.push(Problem::at(change.span.clone(), message));
}

/// The keys of `layer`'s `action`, each with whether the file gave it: as
/// `changes` say, else the default, else inherited from the parent layer.
fn keys_of(
    layer: Layer,
    action: &Action,
    changes: &[Change],
    actions: &[Vec<Action>],
    resolved: &[Resolved],
) -> Vec<(Key, bool)> {
    if let Some(change) = changes
        .iter()
        .find(|change| change.layer == layer && change.action == action.name)
    {
        return change.keys.iter().map(|(key, _)| (*key, true)).collect();
    }
    if let Some((_, names)) = defaults::of(layer)
        .iter()
        .find(|(name, _)| *name == action.name)
    {
        return names
            .iter()
            .filter_map(|name| Key::named(name))
            .map(|key| (key, false))
            .collect();
    }
    let Some((parent, mode)) = layer.parent() else {
        return Vec::new();
    };
    let (Some(parent_actions), Some(parent_resolved)) =
        (actions.get(parent.index()), resolved.get(parent.index()))
    else {
        return Vec::new();
    };
    inherited(action, mode, parent_actions)
        .and_then(|index| {
            let keys = parent_resolved.keys.get(index)?;
            let given = parent_resolved.given.get(index)?;
            Some(keys.iter().copied().zip(given.iter().copied()).collect())
        })
        .unwrap_or_default()
}

/// Takes off the keys each action of `layer`, among `actions`, inherits
/// those that another of its actions has of its own, from the file's
/// `changes` or the layer's defaults: a situation's own keys win over those
/// it takes from its parent.
fn yield_inherited(
    layer: Layer,
    actions: &[Action],
    changes: &[Change],
    found: &mut [Vec<(Key, bool)>],
) {
    let owned: Vec<bool> = actions
        .iter()
        .map(|action| {
            changes
                .iter()
                .any(|change| change.layer == layer && change.action == action.name)
                || defaults::of(layer)
                    .iter()
                    .any(|(name, _)| *name == action.name)
        })
        .collect();
    let claimed: Vec<Key> = found
        .iter()
        .zip(&owned)
        .filter(|(_, own)| **own)
        .flat_map(|(keys, _)| keys.iter().map(|(key, _)| *key))
        .collect();
    for (keys, own) in found.iter_mut().zip(&owned) {
        if !own {
            keys.retain(|(key, _)| !claimed.contains(key));
        }
    }
}

/// Takes each key the file gives an action of `layer`, among `actions`,
/// off the defaults of the layer's other actions in `found`, noting each
/// in `taken`; Enter and Esc stay in menus, where they always accept and
/// go back.
fn yield_defaults(
    layer: Layer,
    actions: &[Action],
    found: &mut [Vec<(Key, bool)>],
    taken: &mut Vec<Taken>,
) {
    let menu = matches!(layer, Layer::Menu | Layer::Map);
    let given: Vec<(usize, Key)> = found
        .iter()
        .enumerate()
        .flat_map(|(index, keys)| {
            keys.iter()
                .filter(|(_, file)| *file)
                .map(move |(key, _)| (index, *key))
        })
        .filter(|(_, key)| !(menu && (*key == key::ENTER || *key == key::ESC)))
        .collect();
    for (taker, key) in given {
        for (index, keys) in found.iter_mut().enumerate() {
            let before = keys.len();
            keys.retain(|(bound, file)| index == taker || *file || *bound != key);
            if keys.len() < before
                && let (Some(by), Some(from)) = (actions.get(taker), actions.get(index))
            {
                taken.push(Taken {
                    key,
                    layer,
                    by: by.name,
                    from: from.name,
                    emptied: keys.is_empty(),
                });
            }
        }
    }
}

/// The parent's action whose keys `action` takes: by control first when
/// `mode` says so, preferring the same name, then the same press, then
/// one of every press; else the one of the same name.
fn inherited(action: &Action, mode: Inherit, parent: &[Action]) -> Option<usize> {
    let by_name = parent.iter().position(|known| known.name == action.name);
    if mode == Inherit::ByControl
        && let Some(control) = action.target.control()
    {
        let rank = |known: &Action| -> Option<usize> {
            if known.target.control() != Some(control)
                || matches!(known.target, Target::Axis(_))
                    != matches!(action.target, Target::Axis(_))
            {
                return None;
            }
            let same_side = match (known.target, action.target) {
                (Target::Press(_, mine), Target::Press(_, theirs)) => mine == theirs,
                _ => true,
            };
            Some(if known.name == action.name {
                0
            } else if same_side {
                1
            } else if matches!(known.target, Target::Press(_, Side::Both)) {
                2
            } else if matches!(known.target, Target::Press(_, Side::Tap)) {
                3
            } else {
                4
            })
        };
        let best = parent
            .iter()
            .enumerate()
            .filter_map(|(index, known)| rank(known).map(|rank| (rank, index)))
            .min();
        if let Some((_, index)) = best {
            return Some(index);
        }
    }
    by_name
}

/// Keeps `key` on the action `name` of a menu layer: Enter always
/// accepts and Esc always goes back, whatever else is bound.
fn keep_fallback(
    layer: Layer,
    actions: &[Action],
    keys: &mut [Vec<Key>],
    key: Key,
    name: &str,
    controls: &Controls,
    problems: &mut Vec<Problem>,
) {
    let Some(home) = actions.iter().position(|action| action.name == name) else {
        return;
    };
    let mut elsewhere = false;
    for (index, action) in actions.iter().enumerate() {
        if index != home && keys[index].contains(&key) {
            elsewhere = true;
            let span = lineage(layer)
                .find_map(|layer| {
                    controls
                        .changes
                        .iter()
                        .find(|change| change.layer == layer && change.action == action.name)
                })
                .and_then(|change| change.keys.iter().find(|(bound, _)| *bound == key))
                .map(|(_, span)| span.clone());
            problems.push(Problem {
                message: format!("{} always does {name} in {}", key.name(), layer.name()),
                span,
            });
        }
    }
    if !elsewhere && !keys[home].contains(&key) {
        keys[home].push(key);
    }
}

/// `layer`, then the layers it inherits from, nearest first.
fn lineage(layer: Layer) -> impl Iterator<Item = Layer> {
    std::iter::successors(Some(layer), |layer| {
        layer.parent().map(|(parent, _)| parent)
    })
}

/// `problems` with only the first of those at the same place: a mistake
/// in a layer shows again in every layer inheriting it.
fn distinct(problems: Vec<Problem>) -> Vec<Problem> {
    let mut kept: Vec<Problem> = Vec::with_capacity(problems.len());
    for problem in problems {
        let again = problem.span.is_some() && kept.iter().any(|known| known.span == problem.span);
        if !again {
            kept.push(problem);
        }
    }
    kept
}

/// Each key's output in `layer`, and a problem for every key bound to
/// things that cannot share it.
fn outputs_of(
    layer: Layer,
    actions: &[Action],
    keys: &[Vec<Key>],
    layout: Layout,
    controls: &Controls,
    problems: &mut Vec<Problem>,
) -> Vec<Option<Output>> {
    let mut outputs = vec![None; KEYS];
    for (index, out) in outputs.iter_mut().enumerate() {
        let Some(key) = Key::from_index(index) else {
            continue;
        };
        let bound: Vec<&Action> = actions
            .iter()
            .zip(keys)
            .filter(|(_, keys)| keys.contains(&key))
            .map(|(action, _)| action)
            .collect();
        let Some(first) = bound.first() else {
            continue;
        };
        let span = || {
            lineage(layer).find_map(|layer| {
                controls
                    .changes
                    .iter()
                    .filter(|change| change.layer == layer)
                    .flat_map(|change| change.keys.iter())
                    .find(|(bound, _)| *bound == key)
                    .map(|(_, span)| span.clone())
            })
        };
        if key.is_reserved() {
            problems.push(Problem {
                message: format!("{} is Ravana's own key and cannot be bound", key.name()),
                span: span(),
            });
            continue;
        }
        let shared = bound
            .iter()
            .all(|action| same_kind(action.target, first.target));
        if !shared {
            let names: Vec<&str> = bound.iter().map(|action| action.name).collect();
            problems.push(Problem {
                message: format!(
                    "{} does two things in {}: {}",
                    key.name(),
                    layer.name(),
                    names.join(" and ")
                ),
                span: span(),
            });
            continue;
        }
        let output = match first.target {
            Target::Press(control, _) => press(layer, layout, control, &bound),
            Target::Axis(control) => Output::Axis(control),
            Target::Walk => Output::Walk,
            Target::Sticks => Output::Sticks,
            Target::FreeLook => Output::FreeLook,
            Target::Pointer => Output::Pointer,
            Target::Squeeze(control) => Output::Squeeze(control),
            Target::Trim(control, more) => Output::Trim(control, more),
            Target::Native(native) => Output::Native(native),
            Target::Nothing => Output::Nothing,
        };
        if key.is_wheel() && matches!(output, Output::HoldOnly(_)) {
            problems.push(Problem {
                message: format!(
                    "{} cannot hold: a wheel notch is a tap, and {} is a long press",
                    key.name(),
                    first.name
                ),
                span: span(),
            });
            continue;
        }
        *out = Some(output);
    }
    outputs
}

/// Whether two targets can share a key: presses of one control, or the
/// same anything else.
fn same_kind(a: Target, b: Target) -> bool {
    match (a, b) {
        (Target::Press(one, _), Target::Press(other, _)) => one == other,
        _ => a == b,
    }
}

/// The game's tap and hold actions at `control` in `situation`, by
/// `ravana.toml` names.
fn meanings(
    layout: Layout,
    situation: Situation,
    control: Control,
) -> (Option<&'static str>, Option<&'static str>) {
    layout::cells(layout, situation)
        .iter()
        .find(|cell| cell.place.control() == Some(control))
        .map_or((None, None), |cell| {
            (
                cell.tap.and_then(action::named),
                cell.hold.and_then(action::named),
            )
        })
}

/// `RAVANA_TAP_KEYS_HOLD`, on unless 0, read once.
static TAP_KEYS_HOLD: OnceLock<bool> = OnceLock::new();

/// Whether a key bound to a button's tap meaning alone holds the button
/// while it is held, as the pad does, rather than tapping it however long
/// it is held: `RAVANA_TAP_KEYS_HOLD`, on unless 0, and in a test unless
/// its thread turned it off.
fn tap_keys_hold() -> bool {
    #[cfg(test)]
    if TAPS_TESTED.get() {
        return false;
    }
    *TAP_KEYS_HOLD
        .get_or_init(|| std::env::var_os("RAVANA_TAP_KEYS_HOLD").is_none_or(|value| value != "0"))
}

#[cfg(test)]
thread_local! {
    /// Whether tables a test on this thread builds tap a button with a key
    /// bound to its tap meaning alone, as `RAVANA_TAP_KEYS_HOLD=0` has it;
    /// off for every other test.
    pub(crate) static TAPS_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The output of a key bound to `bound`, presses of `control` in
/// `layer`: the button passed through when the key has every meaning
/// the button has, or its tap's alone, so a prompt asking to hold the
/// button holds it with the key it shows; a hold when it has the hold's
/// alone and the button means something else tapped. With
/// `RAVANA_TAP_KEYS_HOLD=0` a key with the tap's meaning alone taps the
/// button however long it is held, where the button means something else
/// held, here or in a situation the game may be in instead.
fn press(layer: Layer, layout: Layout, control: Control, bound: &[&Action]) -> Output {
    let Some(situation) = layer.situation() else {
        return Output::Button(control);
    };
    let has = |name: &str| bound.iter().any(|action| action.name == name);
    let (tap, hold) = meanings(layout, situation, control);
    if tap.is_some() && tap == hold {
        return Output::Button(control);
    }
    let bound_tap = tap.is_some_and(has);
    let bound_hold = hold.is_some_and(has);
    let foreign_hold = layer.could_be().iter().any(|other| {
        meanings(layout, *other, control)
            .1
            .is_some_and(|other_hold| !has(other_hold) && Some(other_hold) != tap)
    });
    match (bound_tap, bound_hold) {
        (true, false) if (hold.is_some() || foreign_hold) && !tap_keys_hold() => {
            Output::Tap(control)
        }
        (false, true) if tap.is_some() => Output::HoldOnly(control),
        _ => Output::Button(control),
    }
}

/// The table in effect, as an address; null until one is published.
static CURRENT: AtomicPtr<Table> = AtomicPtr::new(std::ptr::null_mut());

/// The last generation handed out.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// The table of the defaults, built once.
fn defaults_table() -> &'static Table {
    static DEFAULT: OnceLock<Table> = OnceLock::new();
    DEFAULT.get_or_init(|| {
        Table::build(&Controls::default()).unwrap_or_else(|problems| {
            tracing::error!(target: "input", ?problems, "the default keys do not build; keys do nothing");
            Table::empty(Settings::default())
        })
    })
}

/// The table in effect: the last published, else the defaults'.
#[must_use]
pub fn current() -> &'static Table {
    let published = CURRENT.load(Ordering::Acquire);
    if published.is_null() {
        return defaults_table();
    }
    unsafe { &*published }
}

/// Makes `table` the one in effect; returns its generation. The table it
/// replaces is kept, as readers may still hold it: about 200 KB an edit
/// of the file.
pub fn publish(mut table: Table) -> u64 {
    let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    table.generation = generation;
    let leaked: &'static mut Table = Box::leak(Box::new(table));
    CURRENT.store(std::ptr::from_mut(leaked), Ordering::Release);
    generation
}

#[cfg(test)]
mod tests;
