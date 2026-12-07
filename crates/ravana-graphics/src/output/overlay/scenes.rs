//! The panels of a busy second for the tests of how they fit and the
//! looks by eye: a game at 18 frames a second whose submitting thread takes
//! most of each frame, on the reference laptop, its card's memory over its
//! budget.

use ravana_sys::machine::Modules;
use ravana_sys::memory::MemoryStatus;

use super::extended::{self, Line, PART_NAMES, Second};
use super::figures::{Figures, Lists, Machine, Memory, Pool, Preparing};
use super::frames::Summary;
use super::panel::Panel;
use super::sheets::Output;
use super::status::{self, History, Sources};
use crate::output::costs::PARTS;
use crate::video::VideoMemory;

/// Eighteen frames a second.
pub(super) fn summary() -> Summary {
    Summary {
        rate: Some((18.2, 55.0)),
        longest: Some(140.0),
    }
}

/// The meter's second: a frame of 55 ms, 44 of them preparing.
pub(super) fn second() -> Second {
    let mut parts = [0.0; PART_NAMES.len()];
    parts[6] = 14.2;
    parts[1] = 9.0;
    parts[11] = 6.5;
    parts[2] = 4.1;
    parts[9] = 3.3;
    parts[14] = 2.0;
    parts[PARTS] = 4.9;
    Second {
        frame: 55.0,
        preparing: 44.0,
        parts,
        copies: (2.5, 1.2),
        textures: (0.8, 4.0),
        card: 18.0,
        back: (0.3, 0.1),
        draws: (3_400.0, 12.0, 3.0, 40.0),
        held: (0.2, 2.0, 0.0),
    }
}

/// The list threads' second.
pub(super) const fn lists() -> Lists {
    Lists {
        applied: 561.6,
        applying: 255.2,
        threads: 8.0,
    }
}

/// The card's memory, over its budget.
pub(super) const fn video() -> VideoMemory {
    VideoMemory {
        budget: 7_123 << 20,
        used: 7_884 << 20,
        shared_budget: 15_417 << 20,
        shared_used: 1 << 30,
    }
}

/// The full panel's figures.
pub(super) fn figures() -> Figures {
    Figures {
        busy: Some(62.0),
        draws: Some((3_412.0, 0.0)),
        preparing: Some(Preparing {
            all: 44.0,
            watch: 9.0,
            lead_ins: 3.3,
            flights: 6.5,
            refresh: 4.1,
        }),
        ram: 26_117 << 20,
        pc: Some(MemoryStatus {
            total_physical: 32 << 30,
            available_physical: 9 << 30,
            commit_limit: 64 << 30,
            commit_available: 12 << 30,
        }),
        processors: Some((31.0, 58.0)),
        video: Some(video()),
        pools: vec![
            (Pool::BlocksFree, 400 << 20),
            (Pool::Textures, 1_969 << 20),
            (Pool::TitleCopies, 843 << 20),
            (Pool::FedHeap, 256 << 20),
            (Pool::RayTracing, 0),
            (Pool::FrameGeneration, 0),
            (Pool::DescriptorHeaps, 200 << 20),
            (Pool::Unnamed, 4_216 << 20),
        ],
        left: 0,
    }
}

/// The reference laptop.
pub(super) fn machine() -> Machine {
    Machine {
        console: "Xbox Series X",
        build: Some("1.0.2.1"),
        processor: String::from("Core i9-14900HX"),
        cores: 24,
        megahertz: Some(2_200),
        threads: 32,
        memory: 34_000_000_000,
        modules: Some(Modules {
            count: 2,
            bytes: 32 << 30,
            speed: Some(5_600),
        }),
        card: String::from("RTX 5070 Laptop GPU"),
        card_memory: 8_151 << 20,
    }
}

/// The full panel for `output`, with a minute of history.
pub(super) fn full(output: Output) -> Panel {
    let (figures, machine, second) = (figures(), machine(), second());
    let mut history = History::default();
    for _ in 0..60 {
        history.add(&summary(), &figures);
    }
    status::full(Sources {
        summary: &summary(),
        figures: &figures,
        machine: &machine,
        history: &history,
        output: Some(output),
        second: Some(&second),
        lists: Some(lists()),
    })
}

/// The extended figures.
pub(super) fn more() -> Panel {
    extended::panel(&extended::Figures {
        second: Some(second()),
        line: Some(Line {
            depth: 1.4,
            deepest: 3,
            working: 6.5,
            room: 0.0,
        }),
        read: Some(120.0),
        lists: Some(lists()),
        memory: Some(Memory {
            card: 7_700.0,
            card_line: 6_410.0,
            pc: 5_411.0,
            pc_line: 11_562.0,
            blocks: 2_369.0,
            blocks_free: 400.0,
            apart: 120.0,
            buffers: 1_900.0,
            spilled: 0.0,
            pc_own: 2_300.0,
        }),
        video: Some(video()),
        busy: Some(62.0),
    })
}
