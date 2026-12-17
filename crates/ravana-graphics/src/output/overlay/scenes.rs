//! The panels of a busy second for the tests of how they fit and the
//! looks by eye: a game at 18 frames a second whose submitting thread takes
//! most of each frame, on the reference laptop, its card's memory over its
//! budget, with every figure the lines tell filled in: the line's thread by
//! kind, the card idle between flights with what freed the line, the
//! questions asked ahead, the two queues, the sends ahead, the
//! holds, the scratch slots, the clamps' buffers, the work off the line,
//! the ray-tracing structures built on the host and the card's clocks,
//! heat and power, held down by all three of the driver's reasons.

use ravana_sys::machine::Modules;
use ravana_sys::memory::MemoryStatus;
use ravana_sys::nvml::{Reading, Reasons};

use super::extended::{self, Line, PART_NAMES, Second};
use super::figures::{Figures, Lists, Machine, Memory, Pool, Preparing};
use super::frames::Summary;
use super::panel::Panel;
use super::screen::Screen;
use super::sheets::Output;
use super::status::{self, Applied, History, Sources};
use super::told::{
    Ages, Allotments, Asked, AudioWork, Barriers, Closes, Console, Detail, Drops, Fed, Gaps, Holds,
    KeptHeaps, Landings, Lowered, Made, Moves, Pacing, Pad, Passes, Queued, Queues, Ram, Rays,
    Relay, Scratch, Sends, Staged, Staging, Standing, States, StreamPool, Sweep, Told, Watch,
};
use crate::draw::fill_light::Amount;
use crate::output::costs::{PARTS, Part};
use crate::output::shapes::{Plane, Shapes};
use crate::video::VideoMemory;

/// Eighteen frames a second.
pub(super) fn summary() -> Summary {
    Summary {
        rate: Some((18.2, 55.0)),
        longest: Some(140.0),
        lows: Some((14.3, 11.8)),
    }
}

/// The meter's second: a frame of 55 ms, 41 of them preparing, the sends
/// set aside as by default, so the submitting thread sends next to nothing
/// itself.
pub(super) fn second() -> Second {
    let mut parts = [0.0; PART_NAMES.len()];
    for (part, ms) in [
        (Part::Sweep, 0.4),
        (Part::WatchAsk, 9.0),
        (Part::Refresh, 4.1),
        (Part::TitleCopies, 6.0),
        (Part::Fills, 1.0),
        (Part::RoundWait, 3.5),
        (Part::Send, 0.1),
        (Part::Rehash, 0.2),
        (Part::LeadIns, 3.3),
        (Part::FlightWaits, 6.5),
        (Part::Clearing, 1.2),
        (Part::Plans, 0.6),
        (Part::Ahead, 0.4),
        (Part::Queueing, 2.2),
    ] {
        parts[part as usize] = ms;
    }
    parts[PARTS] = 2.5;
    Second {
        frame: 55.0,
        preparing: 41.0,
        parts,
        copies: (2.5, 1.2),
        textures: (0.8, 4.0),
        card: 18.0,
        back: (0.3, 0.1),
        draws: (3_412.0, 12.0, 3.0, 40.0),
        held: (0.2, 2.0, 1.4),
    }
}

/// The buffer objects' closes the scenes show.
const CLOSES_TOLD: Closes = Closes {
    aside: 68.2,
    game_ms: 0.4,
    line_ms: 0.6,
};

/// The lead-in staging the scenes show.
const STAGING_TOLD: Staging = Staging {
    ms: 9.1,
    checks: 24.1,
    longest: 6.6,
    due_ms: 6.2,
};

/// The present age the scenes show.
const AGES_TOLD: Ages = Ages {
    mean: 61.4,
    most: 98.2,
};

/// The staged views the scenes show.
const STAGED_TOLD: Staged = Staged {
    made: 3.0,
    found: 1_412.0,
    ended: 5.0,
    idle: 2.0,
    moved: 1.0,
};

/// The lists queued the scenes show.
const QUEUED_TOLD: Queued = Queued {
    all: 236.4,
    leads: 49.3,
    calls: 32.3,
};

/// The title's barriers the scenes show, with the GPU time at them, the
/// textures moved by legacy barriers and Ravana's barriers for records run
/// as made.
const BARRIERS_TOLD: Barriers = Barriers {
    calls: 655.0,
    uav: 410.0,
    transitions: 61.0,
    aliasing: 0.0,
    full: 23.0,
    merged: 130.0,
    dropped: 140.0,
    recorded: 512.0,
    after_state: 37.0,
    past_state: 21.0,
    gpu: Some((1.98, 0.31)),
    moves: Some(Moves {
        all: 212.0,
        late: 38.0,
        joined: 120.0,
    }),
    made: Some(Made {
        behind: 41.0,
        alone: 6.0,
    }),
};

/// What the lines beside the meter's told: most spans covered by the
/// questions asked ahead, a fifth of the runs on the second queue, a
/// hold's workers making pipelines, slots on their old pictures, streamed
/// textures a level down for the card's memory, the structures' cost
/// learnt past their estimate, a few console instructions emulated, the
/// audio workers busy for about a third of a second, Ravana's heap and the
/// streamed arena of a 31-minute run, the pool lowered for an 8 GB card,
/// and the allotments' buffers holding 253 MiB of 896 in tiles.
pub(super) const fn told() -> Told {
    Told {
        asked: Some(Asked {
            covered: 41.0,
            there: 6.0,
            waited: 0.4,
        }),
        pacing: Some(Pacing {
            in_air: 18.5,
            waited: 0.9,
        }),
        queues: Some(Queues {
            main: 34.0,
            second: 11.0,
            waits: [11.0, 1.2, 0.3, 0.0, 0.4],
        }),
        sends: Some(Sends {
            objects: 0.3,
            feed: 0.1,
            promised: Some(1.0),
        }),
        fed: Some(Fed {
            taken: 9_858.0,
            sent: 1_903.0,
        }),
        barriers: Some(BARRIERS_TOLD),
        holds: Some(Holds { held: 14.0 }),
        standing: Some(Standing {
            shown: 0.0,
            made_again: 2.1,
            blank: 0.0,
            blank_most: 0.0,
            blank_tokens: 0.0,
            others: 0.0,
        }),
        staged: Some(STAGED_TOLD),
        scratch: Some(Scratch {
            refused: 0.0,
            waited: 4.0,
        }),
        clamps: Some(58.0),
        watch: Some(Watch {
            ms: 4.6,
            top: Some("DESCRIPTOR ROUNDS"),
        }),
        passes: Some(Passes {
            ms: 31.5,
            slots: 45_757.0,
            everywhere: 0.4,
        }),
        closes: Some(CLOSES_TOLD),
        staging: Some(STAGING_TOLD),
        ages: Some(AGES_TOLD),
        queued: Some(QUEUED_TOLD),
        landings: Some(told_landings()),
        relay: Some(told_relay()),
        gaps: Some(gaps()),
        sweep: Some(Sweep {
            sweeps: 2.0,
            each: 9.8,
            frame: 1.4,
            top: Some("LINES"),
        }),
        heaps: Some(KeptHeaps {
            made: 0.2,
            gone: 0.0,
        }),
        states: Some(States {
            sets: 31_402.0,
            unsent: 18_212.0,
        }),
        detail: Some(Detail {
            below: 1.0,
            earned: 430.0,
        }),
        drops: Some(Drops {
            ahead: 12.0,
            left: 0.0,
        }),
        console: Some(Console {
            faults: 4.2,
            ms: 0.03,
        }),
        audio: Some(AudioWork {
            ms: 312.0,
            late: 0.0,
        }),
        ram: Some(ram()),
        pool: Some(pool()),
        allotments: Some(allotments()),
        rays: Some(Rays {
            learnt: 1.42,
            slow: 2,
            stuck: 1,
            quarantined: 0,
            unbuilt: 1_284,
        }),
        workers: 16,
        second_queue: true,
    }
}

/// The line's gaps of busy streets: the card idle 24.2 ms a frame, its
/// longest gap 42.2, most of it ended by lists of another queue still
/// gathered under a memory wait, its mixed parks under unsent writers and
/// gathering lists.
pub(super) const fn gaps() -> Gaps {
    Gaps {
        idle: 24.2,
        longest: 42.2,
        freed: [9.4, 6.1, 12.8, 2.2, 0.3, 0.0, 12.5],
        freed_card: [2.0, 4.2, 13.4, 1.9, 0.1, 0.0, 2.2],
        mixed: [11.5, 13.0, 9.7, 2.6, 0.4, 0.0],
    }
}

/// The line's gaps of busy streets, [`gaps`], for the full panel to read.
const GAPS: Gaps = gaps();

/// The read-back landings and their lock closes in the preview.
const fn told_landings() -> Landings {
    Landings {
        count: 20.4,
        ms: 1.3,
        closes: 17.2,
        close_ms: 0.4,
    }
}

/// The relay's landing figures in the preview.
const fn told_relay() -> Relay {
    Relay {
        landing: 2.4,
        lag: 0.3,
        crowded: 0.0,
        sweep: 0.0,
        to_free: 214.0,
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
        draws: Some((3_412.0, 12.0)),
        preparing: Some(Preparing {
            all: 41.0,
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
            (Pool::Textures, 2_089 << 20),
            (Pool::TitleCopies, 843 << 20),
            (Pool::FedHeap, 256 << 20),
            (Pool::RayTracing, 0),
            (Pool::FrameGeneration, 0),
            (Pool::DescriptorHeaps, 200 << 20),
            (Pool::Unnamed, 4_216 << 20),
        ],
        left: 0,
        warming: None,
        screen: Some(screen()),
        card_state: Some(card_state()),
    }
}

/// The card at a hot moment: its clock at 2130 MHz and its memory's at
/// 12001, 87 degrees, at its 115 W limit in its fastest performance state,
/// its clocks held for power, for heat and by the hardware's slowdown.
pub(super) const fn card_state() -> Reading {
    Reading {
        clock: Some(2_130),
        memory_clock: Some(12_001),
        celsius: Some(87),
        milliwatts: Some(115_000),
        limit_milliwatts: Some(115_000),
        reasons: Some(Reasons(0x4 | 0x8 | 0x20)),
        performance_state: Some(0),
        busy: Some(97),
    }
}

/// NVIDIA Reflex at low latency with the boost, its sleep 0.4 ms on
/// average over the last second.
pub(super) const fn reflex() -> crate::reflex::Shown {
    crate::reflex::Shown {
        standing: crate::reflex::Standing::LowLatency,
        sleep_ms: Some(0.4),
    }
}

/// The display the reference laptop's frames go to: its own panel, frames
/// straight out to it.
pub(super) fn screen() -> Screen {
    Screen {
        name: String::from("NE160QDM-NZC"),
        size: (2_560, 1_600),
        refresh: 240,
        direct: true,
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
        relay: Some(2.4),
        gaps: Some(&GAPS),
        shapes: shapes(),
        applied: applied(),
    })
}

/// What a run applied: a DualSense over Bluetooth, ray tracing off with
/// the structures and reflections lowered and the global illumination
/// kept, the fill light at Ravana's default share, and NVIDIA Reflex at
/// low latency with the boost.
pub(super) const fn applied() -> Applied {
    Applied {
        pad: Some((Pad::DualSense, true)),
        lowered: Some(Lowered {
            structures: true,
            illumination: false,
            reflections: true,
        }),
        fill: Amount::Estimate(0.8),
        reflex: Some(crate::reflex::Standing::LowLatency),
    }
}

/// Ravana's heap and the streamed arena of a 31-minute run, with the
/// shaders its heap held, what it held committed, and the working set of a
/// 23-minute one.
const fn ram() -> Ram {
    Ram {
        alive: 1_778.0,
        arena: 2_295.0,
        shaders: 212.0,
        committed: 4_541.0,
        resident: 13_849.0,
        resident_heap: 4_210.0,
        resident_pc: 3_308.0,
        resident_arena: 1_957.0,
    }
}

/// The game's pool budget lowered for an 8 GB card.
const fn pool() -> StreamPool {
    StreamPool {
        own: 3_977.0,
        budget: 2_374.0,
    }
}

/// The allotments' buffers holding 253 MiB of their 896 in tiles.
const fn allotments() -> Allotments {
    Allotments {
        held: 253.0,
        whole: 896.0,
    }
}

/// A 21:9 picture: the view 2.39 wide for its height, the HUD laid out on
/// a stage of 5160 by 2160, the scene whole and the interface in three
/// quarters of the width.
pub(super) const fn shapes() -> Shapes {
    Shapes {
        view: Some(2.39),
        stage: Some((5160, 2160)),
        scene: Some(Plane::Whole),
        interface: Some(Plane::Placed(750, 1000)),
    }
}

/// The extended figures under the counter alone.
pub(super) fn more() -> Panel {
    more_beside(&[])
}

/// The extended figures beside a full panel showing the rows labelled
/// `beside`, reading the frame time it reads.
pub(super) fn more_beside(beside: &[String]) -> Panel {
    let figures = extended::Figures {
        second: Some(second()),
        line: Some(Line {
            depth: 1.4,
            deepest: 3,
            working: 24.0,
            running: 19.8,
            room: 0.0,
            kinds: [17.5, 3.6, 1.1, 0.4],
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
            resting: 160.0,
        }),
        video: Some(video()),
        busy: Some(62.0),
        frame: summary().rate.map(|(_, mean)| mean),
        told: told(),
        screen: Some(screen()),
        output: Some((2_560, 1_600)),
        card_state: Some(card_state()),
        reflex: Some(reflex()),
    };
    extended::panel(&figures, beside)
}
