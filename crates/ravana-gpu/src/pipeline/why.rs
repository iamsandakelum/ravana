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
    /// Its PC programs take this many bytes, from which the driver takes
    /// minutes and gigabytes of memory to build it: more than the game and
    /// the PC can spare.
    Huge(usize),
    /// There is no PC device.
    Device,
    /// A program of it is left out, so its draws and dispatches are dropped
    /// and nothing of it is built.
    LeftOut,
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
            Self::Huge(_) => "huge",
            Self::Device => "device",
            Self::LeftOut => "left out",
        }
    }

    /// Whether a program of the pipeline is left out.
    pub(crate) const fn is_left_out(&self) -> bool {
        matches!(self, Self::LeftOut)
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
            Self::Huge(bytes) => write!(
                formatter,
                "its programs take {} MiB, which the driver takes minutes and gigabytes of \
                 memory to build; RAVANA_HUGE_PIPELINES=1 builds it",
                bytes >> 20
            ),
            Self::Device => formatter.write_str("there is no PC graphics device"),
            Self::LeftOut => formatter.write_str("a program of it is left out"),
        }
    }
}
