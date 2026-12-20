//! Measurements on the local machine: `ravana-bench memory`; `ravana-bench
//! memory frame`, write tracking over a synthetic frame; `ravana-bench
//! binds`, the binder's work for each table entry; `ravana-bench dred`,
//! what the device's removal records cost the threads recording lists;
//! `ravana-bench guards`, the lane form's guard runs; `ravana-bench corpus
//! <game folder>`, every shader the game ships read through the
//! translator's crate and lowered, beside the reference's cache in
//! `[reference cache]`, or with the programs the exact forms work follows
//! listed in a folder, `--exact <folder>`, the translations told a capped
//! card's view heap as a game run's are with `--capped`, and reporting the
//! views they pick past its title slots with `--reports` besides and their
//! events with `--events`, and told of an RDNA card's waves of up to 64
//! lanes and float forms with `--rdna`;
//! `ravana-bench lift <game folder>`, the programs the lift lists
//! translated with it and without;
//! `ravana-bench pack <game folder>`, the graphics pipelines the pipeline
//! pack ships, their states named and their containers found;
//! `ravana-bench fuzz <game
//! folder>`, damaged copies of them; and `ravana-bench probe <folder>`,
//! every DXIL program there run on the card for what it stores or how long
//! it takes; `ravana-bench shots`, the pictures of a run judged against a
//! baseline run's by the rules of plan 3.3; `ravana-bench frames`, the
//! measure window of a scene's runs as rows of plan 3.4's table;
//! `ravana-bench flicker`, how much a burst of frames kept in a row
//! changes from frame to frame along its edges; `ravana-bench cores`, how
//! fast a thread works on each kind of core, alone and beside other work,
//! and how soon a thread held to a core of its own runs once woken;
//! `ravana-bench draws`, what a draw costs the card besides the draw
//! itself: indirect executions, table, constant and pipeline sets, long
//! programs, the maxima translated mesh programs set, moves of textures,
//! barriers, and copies a direct queue waits for;
//! `ravana-bench layer [<folder or file>...] --translator <command>`, every
//! program Ravana hands the card given to the D3D12-to-Vulkan layer's
//! translator built as a program of its own, as under the layer on Linux;
//! `ravana-bench join`, the spec build's cached programs beside this
//! translator's, for gate M1; `ravana-bench count`, both sides' DXIL
//! instruction counts for gate M1; `ravana-bench compare <game folder>
//! [--first <n>] [--only <hashes>] [--named <words>] [--save <folder>] [--cut-offs]
//! [--base <settings>] [--seeds <n>] [--seed-from <n>] [--replaced]
//! [--replace-from <folder>] [--records <class>] [--timed <n>] [--graphics]
//! [<switch>=<value>...]`, every compute program
//! run on the card as today, or with the base settings, and with the
//! switches named, on made-up or random inputs, what each leaves compared
//! byte for byte, the switched form taking the built-in replacement its
//! settings make the runtime take where asked, buffers read through their
//! records reading made-up title memory, each form's DXIL bytes,
//! translation time and card time told;
//! `ravana-bench sample` and `ravana-bench shot`, a game run's memory,
//! card memory, focus and window seen from outside its processes; and
//! `ravana-bench play-samples <file> [--pdb <file or folder>] [--image
//! <library>] [--most <n>] [--focus <names>] [--callers <names>]`, the
//! play samples a run wrote with `RAVANA_PLAY_SAMPLES=1`, its runtime's
//! functions named from their PDB; and `ravana-bench stacks <log> --pdb
//! <file> [--threads <names>] [--all]`, the thread stacks a run's log gave,
//! the runtime's frames named from its PDB with their inlined functions,
//! files and lines.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "command line tool"
)]

mod binds;
mod card_memory;
mod compare;
mod cores;
mod corpus;
mod count;
mod draws;
mod dred;
mod exact;
mod flicker;
mod frames;
mod fuzz;
mod guards;
mod join;
mod layer;
mod lift;
mod lowering;
mod memory;
mod outside;
mod pack;
mod picture;
mod pipelines;
mod play_samples;
mod probe;
mod rate;
mod shots;
mod stacks;
mod tracking;
mod unread;

use std::process::ExitCode;

/// Runs the benchmark named on the command line; with `--capped` anywhere
/// on it, translations are told a capped card's view heap, and with
/// `--reports` besides, they report the views they pick past its title
/// slots as a game run's do with `RAVANA_PAST_READS=1`, and with
/// `--events` their events as with `RAVANA_SHADER_EVENTS=1`; with `--rdna`
/// anywhere, they are told of an RDNA card, and with `--layer` that the
/// card runs under the compatibility layer that runs Windows programs on
/// Linux.
fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--rdna") {
        args.retain(|arg| arg != "--rdna");
        lowering::tell_rdna();
    }
    if args.iter().any(|arg| arg == "--layer") {
        args.retain(|arg| arg != "--layer");
        lowering::tell_layer();
    }
    if args.iter().any(|arg| arg == "--capped") {
        let reports = args.iter().any(|arg| arg == "--reports");
        let events = args.iter().any(|arg| arg == "--events");
        args.retain(|arg| arg != "--capped" && arg != "--reports" && arg != "--events");
        lowering::tell_capped(reports, events);
    }
    let outcome = match args.first().map(String::as_str) {
        Some("memory") if args.get(1).map(String::as_str) == Some("frame") => tracking::run(),
        Some("memory") => memory::run(),
        Some("guards") => guards::run(),
        Some("cores") => cores::run(),
        Some("binds") => {
            binds::run();
            Ok(())
        }
        Some("dred") => dred::run(&args[1..]),
        Some("draws") => draws::run(),
        Some("corpus") if (2..=3).contains(&args.len()) => corpus::run(
            std::path::Path::new(&args[1]),
            args.get(2).map(std::path::Path::new),
            None,
        ),
        Some("corpus") if args.len() == 4 && args[2] == "--exact" => corpus::run(
            std::path::Path::new(&args[1]),
            None,
            Some(std::path::Path::new(&args[3])),
        ),
        Some("compare") if args.len() >= 2 => {
            compare::run(std::path::Path::new(&args[1]), &args[2..])
        }
        Some("lift") if args.len() == 2 => lift::run(std::path::Path::new(&args[1])),
        Some("pack") if args.len() == 2 => pack::run(std::path::Path::new(&args[1])),
        Some("fuzz") if args.len() == 2 => fuzz::run(std::path::Path::new(&args[1])),
        Some("probe") if args.len() == 2 => probe::run(std::path::Path::new(&args[1])),
        Some("shots") => shots::run(&args[1..]),
        Some("frames") => frames::run(&args[1..]),
        Some("flicker") => flicker::run(&args[1..]),
        Some("join") => join::run(&args[1..]),
        Some("layer") => layer::run(&args[1..]),
        Some("count") => count::run(&args[1..]),
        Some("sample") => outside::sample(&args[1..]),
        Some("shot") => outside::shot(&args[1..]),
        Some("play-samples") => play_samples::run(&args[1..]),
        Some("stacks") => stacks::run(&args[1..]),
        _ => {
            eprintln!(
                "usage: ravana-bench memory [frame] | ravana-bench guards | ravana-bench binds | ravana-bench cores | ravana-bench dred | ravana-bench draws | ravana-bench corpus <game folder> [reference cache | --exact <folder>] [--capped [--reports] [--events]] | ravana-bench lift <game folder> | ravana-bench fuzz <game folder> | ravana-bench probe <folder> | ravana-bench shots <kind> <baseline folder> <candidate folder> [options] | ravana-bench frames --window <from>-<to> <run folder>... | ravana-bench flicker <folder>... [--area x,y,width,height] | ravana-bench layer [<game folder | folder | file>...] --translator <command> [--validator <command>] [--seconds <n>] [--keep <folder>] [--only <names>] | ravana-bench join <game folder> <spec cache folder> <out.csv> <spec log>... | ravana-bench count <game folder> <spec cache folder> <out folder> <spec log>... [--heavy <ranking>] | ravana-bench sample <out.csv> <seconds> <stop file> <ids file> | ravana-bench shot <out.png> <Windows process id> | ravana-bench play-samples <file> [--pdb <file or folder>] [--image <library>] [--most <n>] [--focus <names>] [--callers <names>] | ravana-bench stacks <log> --pdb <file> [--threads <names>] [--all]"
            );
            return ExitCode::FAILURE;
        }
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ravana-bench: {error:#}");
            ExitCode::FAILURE
        }
    }
}
