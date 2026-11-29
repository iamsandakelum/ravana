# Ravana

Ravana is a native Windows runtime for a supported Xbox Series X|S title. You
supply your own dump of the game; Ravana runs the title's original x86-64 code
directly on your CPU and provides the console platform underneath it: the
console's system services, its Direct3D 12 variant translated to PC
Direct3D 12, the console GPU's shaders recompiled for your GPU, audio, storage
and input.

> **Status: early development. The title does not boot yet.** The foundations
> are in place and measured on real hardware; see [Status](#status) for exactly
> what works today.

No game files are included, and none ever will be. You need your own legally
obtained copy. Ravana is offline-only and never writes into your game folder.

## Contents

- [Goals](#goals)
- [What makes Ravana different](#what-makes-ravana-different)
- [Status](#status)
- [Measured on the reference laptop](#measured-on-the-reference-laptop)
- [Requirements](#requirements)
- [Getting started](#getting-started)
- [Commands](#commands)
- [Configuration](#configuration)
- [Where Ravana keeps its data](#where-ravana-keeps-its-data)
- [How it works](#how-it-works)
- [Roadmap](#roadmap)
- [Development](#development)
- [Legal](#legal)
- [License](#license)

## Goals

| Goal | Target |
|---|---|
| Native frame rate | 30 fps minimum: 99th-percentile frame time at most 33.3 ms, without frame generation |
| Image | The console's Series X graphics settings; Series S settings as an option |
| Smoothness | No shader or pipeline compilation during play |
| Memory | At most 12 GB of process commit, with a stretch goal of 10 GB |
| Video memory | Fits an 8 GB laptop GPU, with headroom for the desktop |
| Input | Full keyboard and mouse support in gameplay and menus, with matching on-screen prompts; controllers alongside |
| Laptops | True fullscreen on the discrete GPU, so laptops with a display multiplexer switch to it |

## What makes Ravana different

Other ports of this title prove the overall approach, but they stop short of a
playable native frame rate. Most of their frame time goes to keeping copies of
the console's memory in sync, and they lean on frame generation to look smooth.
Ravana is a ground-up design built around removing those costs rather than
optimising them.

| Area | Typical approach elsewhere | Ravana |
|---|---|---|
| Console memory | Host copies of the console's shared CPU/GPU memory, kept in sync by watching writes, copying both ways and waiting, mostly on one thread | Graphics memory lives where it is used: light per-frame data is shared in place with the GPU, heavy data lives once in video memory, so there is nothing to watch or copy back |
| Descriptors | Tens of thousands of descriptor records mirrored on the CPU every frame | Console descriptors resolved on the GPU from their content; copying them costs nothing |
| CPU usage | Fixed thread counts of 8 to 16 and one submission thread | Sized from the measured CPU layout: frame-critical work on performance cores, throughput work on every core, background work on efficiency cores at low priority |
| Shader stutter | Pipelines compiled while you play | Every shader recompiled and every pipeline in the title's own pipeline cache compiled before play |
| Process model | The game mapped as a library inside the tool | The game runs as the main executable of its own process, so its thread-local storage, debugging and crash dumps behave natively |
| Laptops | Windowed or borderless presentation, so the display multiplexer never switches | True fullscreen on the discrete GPU, plus the driver hints that request it |
| Keyboard and mouse | Mouse movement turned into thumbstick deflection | 1:1 mouse aim fed straight into the camera, mouse-driven menus, and every prompt swapped to the key you actually bound |
| Memory footprint | 24 to 46 GB of RAM | A budget of 12 GB, enforced by always-on accounting |
| Intel CPUs | AMD-only instructions trapped every time they run | Each AMD-only instruction patched once, where it first faults |
| Configuration | Hundreds of environment switches | One typed settings file and command line options |

Where something is designed but not built yet, [Status](#status) says so.

## Status

| Feature | State |
|---|---|
| System and dump check (`ravana doctor`) | Done |
| Import census of the game and its libraries (`ravana census`) | Done |
| PE image parsing | Done |
| Direct3D 12 foundation: device, buffers in every memory kind, compute programs, GPU timestamps | Done |
| Memory shared in place between CPU and GPU, verified coherent in both directions | Done, measured |
| Loader: the game runs as its own process with Ravana's runtime bound underneath (`ravana run`) | Done: the game's own code runs and reaches its first console calls |
| Console log view: aligned, coloured lines and a startup banner | Done |
| Console system services (memory, files, threads, game runtime, saves) | Planned |
| Console Direct3D 12 translated to PC Direct3D 12 | Planned |
| Shader recompiler: console GPU code to PC shaders | Planned |
| Streaming storage with hardware decompression formats | Planned |
| Audio: the console's decoder formats and DSP | Planned |
| Input: controllers, keyboard and mouse, prompt swapping | Planned |
| Ahead-of-time shader and pipeline preparation | Planned |
| Ray tracing: native raster lighting path if the title can use it, otherwise a decision from side-by-side captures | Research: raster lighting paths found in the title |

## Measured on the reference laptop

Reference machine: GeForce RTX 5070 Laptop GPU (8 GB, Resizable BAR on),
Core i9-14900HX (8 performance and 16 efficiency cores), 32 GB RAM,
Windows 11.

**`ravana doctor`** confirms the GPU supports everything Ravana's design rests
on: shader model 6.8, mesh shaders, resource binding tier 3, enhanced
barriers, Direct3D heaps opened over existing memory, and CPU-writable video
memory through Resizable BAR.

**`ravana-bench memory`**, GPU read bandwidth and CPU access per memory kind:

| Memory | GPU read | CPU write | CPU read |
|---|---|---|---|
| Video memory | 348 GB/s | n/a | n/a |
| Video memory written through Resizable BAR | 300 GB/s | 8.6 GB/s | too slow to use |
| System memory | 24 GB/s | 17 GB/s | 7 GB/s |
| System memory shared in place with the GPU | 7 to 11 GB/s | 3.5 GB/s | 7.5 GB/s |

Memory shared in place stays coherent in both directions, so it carries small
per-frame data; everything the GPU reads heavily is placed in video memory.

**Shader corpus** of the supported build: 25,889 unique shaders, all shipped as
native console GPU code with no portable intermediate form, about 89 % of them
written for 64-wide waves. Ravana recompiles the native code and lowers it to
the 32-wide waves of NVIDIA GPUs.

## Requirements

- Windows 11, 64-bit.
- A Direct3D 12 GPU with shader model 6.6, mesh shaders and resource binding
  tier 3. Ravana is tuned for NVIDIA RTX. `ravana doctor` checks all of it.
- 16 GB of RAM at the very least; 32 GB recommended.
- Your own dump of the supported title, build 1.0.2.1.
- To build: Rust (the toolchain version is pinned in `rust-toolchain.toml` and
  installed automatically) and the Visual Studio Build Tools with
  "Desktop development with C++".

## Getting started

```powershell
git clone https://github.com/iamsandakelum/ravana
cd ravana
cargo build --release
.\target\release\ravana.exe --game-dir 'E:\Path\To\Your\Dump' doctor
.\target\release\ravana.exe --game-dir 'E:\Path\To\Your\Dump' run
```

`cargo build --release` builds the command line tool and `ravana_rt.dll`, the
runtime library loaded into the game's process.

`doctor` is read-only. It reports your Windows version, processor and
instruction sets, memory, GPU capabilities, which GPU drives your display,
and whether your dump is the supported build.

`run` prepares a copy of the game's executable under Ravana's cache and starts
it with the runtime underneath. Its log appears in the same console, with a
startup banner and aligned, coloured lines, and is also written to
`%LOCALAPPDATA%\Ravana\logs`.

## Commands

| Command | What it does |
|---|---|
| `ravana doctor` | Checks the PC and the dump against what Ravana needs. Read-only |
| `ravana paths` | Shows where Ravana reads the game and where it keeps its own data |
| `ravana run` | Prepares the game and starts it with Ravana's runtime underneath, logging to this console and to a file |
| `ravana census [--list]` | Lists what the game and the libraries beside it import, by library; `--list` names every function |
| `ravana-bench memory` | Measures GPU and CPU bandwidth for each memory kind and checks in-place coherence |

Every `ravana` command accepts `--game-dir`, `--home` and `--config`.

## Configuration

Settings resolve in this order: command line, environment, configuration file,
defaults.

| Setting | Command line | Environment | `ravana.toml` |
|---|---|---|---|
| Game folder | `--game-dir` | `RAVANA_GAME_DIR` | `[paths] game_dir` |
| Ravana's home | `--home` | `RAVANA_HOME` | `[paths] home` |
| Configuration file | `--config` | `RAVANA_CONFIG` | |
| Log filter | | `RAVANA_LOG`, for example `ravana_gpu=debug,info` | |

Example `ravana.toml` (unknown keys are rejected):

```toml
[paths]
game_dir = 'E:\Path\To\Your\Dump'
```

## Where Ravana keeps its data

Everything Ravana writes lives under its home, `%LOCALAPPDATA%\Ravana` by
default:

| Folder | Contents |
|---|---|
| `cache` | Data that can be rebuilt at any time: prepared images, recompiled shaders, pipeline libraries |
| `data` | What must be kept: saves and the game's persistent storage |
| `logs` | Run logs and crash reports |

A write guard refuses any path inside the game folder or inside a Ravana source
tree, so the dump stays untouched and no game data can end up in the
repository.

## How it works

```
 the game's own x86-64 code, running natively
              |  imports
              v
 system services ............ memory, files, threads, game runtime, saves, offline network
              |  console Direct3D 12
              v
 graphics translation ....... console objects and command lists on PC Direct3D 12
              |                                \
              v                                 v
 PC Direct3D 12 ............. ravana-d3d     shader recompiler: console GPU code to PC shaders
              |
 Windows ..................... ravana-sys
```

| Crate | Role | State |
|---|---|---|
| `ravana-core` | Configuration, the write guard, errors, logging | Done |
| `ravana-sys` | Windows system calls: processor, memory, sections, registry, power | Done for current needs |
| `ravana-d3d` | DXGI and Direct3D 12: probing, device, buffers, compute, timestamps | Done for current needs |
| `ravana-pe` | Read-only parsing of PE32+ images | Done |
| `ravana-title` | Title-specific knowledge: build identity, manifest | Started |
| `ravana-loader` | Prepares the game's image so it runs as its own process | Done |
| `ravana-rt` | The runtime library loaded first into the game's process: binds imports, runs the game | Started |
| `ravana-hle` | Console system services | Planned |
| `ravana-gpu` | Console Direct3D 12 on PC Direct3D 12 | Planned |
| `ravana-shader` | Console GPU code to PC shaders | Planned |
| `ravana-io` | Streaming storage and decompression | Planned |
| `ravana-audio` | Console audio formats and DSP | Planned |
| `ravana-input` | Controllers, keyboard and mouse, prompts | Planned |
| `apps/ravana` | The command line tool | Started |
| `apps/ravana-bench` | Measurements on the local machine | Started |
| `xtask` | Repository checks and the CI gate | Done |

## Roadmap

1. **Foundations.** Done.
2. **Boot.** In progress. The loader works and the game's code runs; next come
   console memory and system services, until
   the game reaches graphics device creation.
3. **Graphics core.** Device, resources, descriptors, command lists, fullscreen
   presentation, first shaders: menus on screen at a locked 30 fps.
4. **Platform.** Streaming storage, audio, input, saves: into the world.
5. **World.** Full shader coverage, mesh shaders, indirect drawing, the ray
   tracing decision, side-by-side checks against the console.
6. **Performance.** Ahead-of-time preparation, thread placement, memory
   residency and pacing, until the 99th-percentile frame time stays at or under
   33.3 ms.
7. **Polish.** Launcher, settings overlay, optional DLSS.

## Development

```powershell
cargo xtask install-hooks   # asset and comment checks before every commit
cargo xtask ci              # formatting, lints, tests, docs, licences, asset policy
```

House rules, all enforced by `cargo xtask ci`:

- Every function, type, field and module has a doc comment; there are no
  comments inside function bodies.
- `clippy` runs with `pedantic` and selected restriction lints, warnings as
  errors; no `unwrap`, `expect` or `panic!` outside tests.
- `unsafe` stays in the crates that call Windows and Direct3D, one operation
  per block, behind safe functions.
- The repository only holds small text files written for Ravana: nothing from
  the game, ever.

## Legal

Ravana contains no code, data or assets from the game, the console or its
platform. You must supply your own legally obtained copy. Ravana works offline
and does not connect to any online service. It is not affiliated with or
endorsed by the game's publisher, Microsoft, NVIDIA or AMD.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
