//! Why a pipeline has no PC pipeline.

use std::fmt;

use ravana_shader::native::Stage;

/// Why a pipeline has no PC pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Why {
    /// The game's description asks for what is not built, or does not read.
    Described(&'static str),
    /// The fixed-function state has what the PC cannot express.
    State(&'static str),
    /// The archive has no container of a stage's digest.
    Container(Stage),
    /// A container or its program does not read.
    Program(String),
    /// The translator does not take a stage's program.
    Translation(String),
    /// The PC refuses the pipeline.
    Host(String),
    /// There is no PC device.
    Device,
}

impl Why {
    /// The broad kind of reason, for counts.
    pub(crate) const fn kind(&self) -> &'static str {
        match self {
            Self::Described(_) => "described",
            Self::State(_) => "state",
            Self::Container(_) => "container",
            Self::Program(_) => "program",
            Self::Translation(_) => "translation",
            Self::Host(_) => "host",
            Self::Device => "device",
        }
    }
}

impl fmt::Display for Why {
    /// Writes the reason in plain words.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Described(what) => write!(formatter, "the description has {what}"),
            Self::State(what) => write!(formatter, "the PC lacks {what}"),
            Self::Container(stage) => {
                write!(formatter, "no container holds the {} program", stage.name())
            }
            Self::Program(what) => write!(formatter, "a program does not read: {what}"),
            Self::Translation(what) => formatter.write_str(what),
            Self::Host(what) => write!(formatter, "the PC refuses it: {what}"),
            Self::Device => formatter.write_str("there is no PC graphics device"),
        }
    }
}
