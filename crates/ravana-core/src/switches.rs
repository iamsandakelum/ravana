//! The `RAVANA_*` switches of the runtime, each read from the
//! environment once, the first time it is asked, by the rule its own
//! documentation gives. A switch is declared where it is used, as a
//! `static` of one of the kinds here, so its name and rule stand together.

use std::sync::OnceLock;

/// How the text of an on-or-off switch turns it on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// On unless set to exactly `0`; unset is on.
    OnUnlessZero,
    /// On only when set to exactly `1`.
    OnlyIfOne,
    /// On when set to anything but exactly `0`; unset is off. Empty text,
    /// `true`, `2`, `00` and ` 0` are all on.
    SetNotZero,
}

impl Rule {
    /// Whether `text` (`None` when unset) turns a switch of this rule on.
    pub fn on(self, text: Option<&str>) -> bool {
        match (self, text) {
            (Self::OnUnlessZero, text) => text != Some("0"),
            (Self::OnlyIfOne, text) => text == Some("1"),
            (Self::SetNotZero, Some(text)) => text != "0",
            (Self::SetNotZero, None) => false,
        }
    }
}

/// The text of the environment variable `name`, when it is set and is
/// Unicode.
fn read(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// An on-or-off switch.
#[derive(Debug)]
pub struct Flag {
    /// The variable's name.
    name: &'static str,
    /// How its text turns it on.
    rule: Rule,
    /// Whether it is on, once read.
    value: OnceLock<bool>,
}

impl Flag {
    /// The switch `name`, read by `rule`.
    pub const fn new(name: &'static str, rule: Rule) -> Self {
        Self {
            name,
            rule,
            value: OnceLock::new(),
        }
    }

    /// Whether the switch is on; read the first time it is asked. Inlined
    /// into its callers, so a switch read already costs them a load and a
    /// test, not a call into this crate.
    #[inline]
    pub fn on(&self) -> bool {
        *self
            .value
            .get_or_init(|| self.rule.on(read(self.name).as_deref()))
    }

    /// The variable's name.
    #[inline]
    pub fn name(&self) -> &'static str {
        self.name
    }
}

/// A switch that holds a whole number.
#[derive(Debug)]
pub struct Number {
    /// The variable's name.
    name: &'static str,
    /// The number, once read; `None` when unset or not a whole number.
    value: OnceLock<Option<i64>>,
}

impl Number {
    /// The switch `name`.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            value: OnceLock::new(),
        }
    }

    /// The number, `None` when the switch is unset or not a whole number
    /// (spaces around it are allowed); read the first time it is asked.
    /// Inlined into its callers, as [`Flag::on`] is.
    #[inline]
    pub fn get(&self) -> Option<i64> {
        *self
            .value
            .get_or_init(|| read(self.name).and_then(|text| text.trim().parse().ok()))
    }

    /// The number, or `default` when the switch is unset or not a whole
    /// number.
    #[inline]
    pub fn or(&self, default: i64) -> i64 {
        self.get().unwrap_or(default)
    }

    /// The variable's name.
    #[inline]
    pub fn name(&self) -> &'static str {
        self.name
    }
}

/// A switch that holds text.
#[derive(Debug)]
pub struct Text {
    /// The variable's name.
    name: &'static str,
    /// The text, once read; `None` when unset.
    value: OnceLock<Option<String>>,
}

impl Text {
    /// The switch `name`.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            value: OnceLock::new(),
        }
    }

    /// The text, `None` when the switch is unset; read the first time it is
    /// asked. Inlined into its callers, as [`Flag::on`] is.
    #[inline]
    pub fn get(&self) -> Option<&str> {
        self.value.get_or_init(|| read(self.name)).as_deref()
    }

    /// The variable's name.
    #[inline]
    pub fn name(&self) -> &'static str {
        self.name
    }
}

#[cfg(test)]
mod tests {
    use super::{Flag, Number, Rule, Text};

    /// Each rule reads text as its documentation says.
    #[test]
    fn rules_read_text() {
        for (rule, unset, zero, one, other) in [
            (Rule::OnUnlessZero, true, false, true, true),
            (Rule::OnlyIfOne, false, false, true, false),
            (Rule::SetNotZero, false, false, true, true),
        ] {
            assert_eq!(rule.on(None), unset);
            assert_eq!(rule.on(Some("0")), zero);
            assert_eq!(rule.on(Some("1")), one);
            assert_eq!(rule.on(Some("yes")), other);
        }
        for text in ["", "true", "2", "00", " 0", "0 "] {
            assert!(Rule::SetNotZero.on(Some(text)));
        }
    }

    /// Unset switches read as unset, whatever their kind.
    #[test]
    fn unset_switches() {
        static FLAG: Flag = Flag::new("RAVANA_TEST_NEVER_SET_FLAG", Rule::OnUnlessZero);
        static NUMBER: Number = Number::new("RAVANA_TEST_NEVER_SET_NUMBER");
        static TEXT: Text = Text::new("RAVANA_TEST_NEVER_SET_TEXT");
        assert!(FLAG.on());
        assert_eq!(NUMBER.get(), None);
        assert_eq!(NUMBER.or(7), 7);
        assert_eq!(TEXT.get(), None);
        assert_eq!(
            (FLAG.name(), NUMBER.name(), TEXT.name()),
            (
                "RAVANA_TEST_NEVER_SET_FLAG",
                "RAVANA_TEST_NEVER_SET_NUMBER",
                "RAVANA_TEST_NEVER_SET_TEXT"
            )
        );
    }
}
