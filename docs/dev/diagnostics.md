# Diagnostics

Everything here is for finding out what a run did. None of it is needed to
play, and most of it costs speed, so leave it off unless you are chasing
something.

## The log

Every run writes one file, `%LOCALAPPDATA%\Ravana\logs\game-<unix time>.log`.
The launcher creates it and passes its path to the game in `RAVANA_LOG_FILE`.
Each line carries the seconds since the runtime started, the level and a
*target*, the subsystem that wrote it:

```text
   27.780  INFO   cpu        INSERTQ xmm1, xmm1, 8, 16 faulted 16 times: it now runs natively
   91.311  INFO   d3d12      frames presented  frames=2528  fps=30.2  frame_ms_p50=33.33  frame_ms_p99=33.93  frame_ms_max=81.16
```

`RAVANA_LOG` takes the usual `tracing` filter syntax: a default level, then
per-target overrides. Each place in the code logs a burst of 64 lines, then
at most four a second; the line that follows lines held back carries
`left_out=<count>`. `RAVANA_LOG_ALL=1` keeps every line, as the draws of a
traced frame (`RAVANA_CAPTURE`) want. A log file stops at 512 MB, and before a run
the logs folder keeps its ten newest game logs and 4 GB of files.

```powershell
$env:RAVANA_LOG = "info,d3d12=debug,storage=debug"
```

| Target | What it covers |
|---|---|
| `ravana_rt`, `library` | start-up, import binding, the game's libraries |
| `cpu`, `crash` | instruction rewrites, first-chance exceptions, crash reports |
| `d3d12` | the graphics layer: device, lists, queues, presentation, the heartbeat |
| `pipelines` | translation and pipeline builds |
| `textures`, `memory` | texture placement and memory figures in detail |
| `storage`, `xmem`, `files`, `saves`, `runtime`, `system` | platform services |
| `input`, `audio` | input and audio |

> [!WARNING]
> `memory=debug` adds a walk over the process's memory every five seconds and
> reads the process heap's figures, which stops every thread that allocates
> for 50 to 70 ms. Expect a hitch every five seconds while it is on.

## The heartbeat

Every five seconds a thread of its own, below the game's priority, logs a set of
lines. The present path only counts frames and wakes it, so the heartbeat never
costs the game a frame. `heartbeat_us` on the first line says how long the
previous one took.

| Line | Read it for |
|---|---|
| `frames presented` | fps over the window, frame time p50, p99 and max as presented, the same as shown on the display, and how long draws waited for pipelines |
| `submissions to the PC's queues` | submissions per frame and their cost, values written, gates and how long signals took to reach the CPU |
| `draws and dispatches recorded` | draws per frame and the CPU time recording took |
| `memory in use` | free RAM and commit, the card's use against its budget, and what holds memory: the game's own, PC textures, video memory blocks, upload memory, command lists |
| `texture views written`, `PC textures made` | how many views and textures were made, and how long that took |
| `textures uploaded`, `texture copies` | upload counts by outcome, staging use and copy throughput |
| `pipelines` | pipelines made, built, queued and refused, build times, and the memory the builders held |

A run that is healthy on this laptop looks like `fps=30.0`, a p99 within a
millisecond or two of 33.3, and a max that only rises in windows where a frame
was captured.

## Switches

Set them in the environment before `ravana run`. They are read once, at start.

### Seeing what the card does

| Variable | Effect |
|---|---|
| `RAVANA_CAPTURE=150,300,900` | Copies back the frames presented at those counts, logs a hash of each (so two runs compare frame by frame) and whether it is a single colour, and writes PNGs beside the log. The textures each of those frames drew into are kept too. Each capture costs one 60 to 65 ms frame. |
| `RAVANA_CAPTURE_MOST=24` | How many of the textures a captured frame drew into are copied back, those of the most pixels first. A frame of the world draws into hundreds; copying them all takes the card past its two-second limit for one submission. |
| `RAVANA_CAPTURE_FROM=0` | Within each captured frame, the render target of every pass (the draws one after another into one target) at least 1024 pixels wide (`RAVANA_CAPTURE_WIDE`) is copied as the pass ends, before later passes draw over it or over the memory it shares, and saved as a `step` PNG named after the pass's last program, its draws and its pipelines; so is every texture that wide a dispatch writes, right after the dispatch, named after its program and `written`. A frame takes 16; each captured frame takes the passes after those the one before took, and the log's `passes of a traced frame into wide targets` line says which, so captures of one scene page through all of its passes. `RAVANA_CAPTURE_FROM` skips that many passes in the first. |
| `RAVANA_CAPTURE_ONLY=<names>` | Checkpoints only the passes and dispatches whose program's archive name contains one of the comma-separated parts, or whose digest starts with one, so a frame of a thousand passes shows the few that matter. |

A traced frame also logs `traced submission` for each submission of a list it recorded, with the queue, the lists and the steps the submission runs (batches, fence waits and signals, memory gates), `traced signal` and `traced wait` for the queue's own fence calls around it, and `an indirect call's arguments hold` with the words an indirect call will read, as the GPU last left them.

Each kept texture's log line carries `values=`: for every channel, the least and greatest finite value, the mean, and how many texels hold a NaN or an infinity, so a texture that is all zeros, saturated or poisoned shows in the log without opening a picture. Float formats, 8-bit levels and shared-exponent colour are read that way; 32-bit unsigned words are read as shared-exponent colour, which is what the game packs into those it writes for later passes to sample. A volume is kept whole, its slices one below the other.
| `RAVANA_CAPTURE_WORLD=12` | Captures, as `RAVANA_CAPTURE` does, the frame after every 12th one that recorded at least 1,000 draws and dispatches: frames of the world, whatever count they start at (loading screens run at full speed and move the counts from run to run). 24 at most; the log says `a frame of the world is to be captured` for each. |
| `RAVANA_CAPTURE_EVERY=30` | Keeps every 30th frame as well, frame only, and logs the first one that is not a single colour. |
| `RAVANA_LEAVE_OUT=<names>` | Leaves out the draws and dispatches of programs whose archive name contains one of the comma-separated parts, or whose digest starts with one, to find what a pass costs the card or what it breaks. Their pipelines are never built. The heartbeat counts the calls as `left_out`, and the pipelines line counts the pipelines as `left_out`. Unset, two are left out: `CS_DefragHeap_ComputeRelocations`, the relocations the game works out on the card to compact one of its heaps, and `CS_IndirectApplyDiffusionInScattering_HeatHaze`, which mixes heat haze and in-scattered light into the lit picture and turns it black. A list given replaces them; `none` leaves nothing out. |
| `RAVANA_DEPTH_ALWAYS=<names>` | Draws with programs named as for `RAVANA_LEAVE_OUT` pass every depth, stencil and depth bounds test. If a pass writes its pixels with this set but not without, its tests are what leave them unwritten, not its programs. Traced draws log each pipeline's tests as `tests`: depth on, comparison and writes, stencil on, its masks, front-face comparison and operations, depth bounds on, and the bounds and stencil reference set. |
| `RAVANA_SPARSE_MIRRORS=1` | Mirrors of the game's pools of targets take card memory a 64 KiB tile at a time, as pages are needed, instead of as large as the pool. Off by default: the game also reaches its memory through addresses its own code computes, and pages no view or buffer of Ravana's names get no tile, so the vertices read from them come out as zeros and stretch into spikes. |
| `RAVANA_MIRROR_CENSUS=150` | Once the game has run that many seconds, reads back every arena that lives on the card and logs, per arena, how many of its 64 KiB pages hold anything but zeros (`memory living on the card, by the pages anything has written`). Card memory starts zeroed, so the rest are pages nothing has written yet. |
| `RAVANA_TEXTURE_DETAIL=all` | What `[graphics] texture_detail` sets for the game: `all` gives every texture its whole PC texture at its first view and keeps it; `on-demand` makes textures wait for room on the card, showing the guard meanwhile; `auto` (the default) is `all` on a card with 12 GB of its own memory or more. `RAVANA_TEXTURE_GATE=0` is `all` whatever this says. |
| `RAVANA_GUARD_GRAY=0` | Textures still waiting for room on the card, or let go, read zeros again instead of mid grey: black albedo, a normal of (-1, -1) and zero roughness, as before the grey stand-in. |
| `RAVANA_GPU_TIMES=1` | Times every draw and dispatch with GPU timestamps and logs, each heartbeat, the programs the card's time went to, busiest first, by the digest `ravana shaders --show` takes. A call's time runs from the end of the work before it to its own end, so calls that overlap share their time. |
| `RAVANA_DRED=1` | Turns on Device Removed Extended Data before the device is made. If the device is lost, the log says whether it hung or faulted, how far every list in flight got (its queue, whether it was the game's list or one Ravana recorded for a queue, its first commands and those around where it stopped), the page the card faulted on, and `the work a list stopped in`: the program of the last draw or dispatch each unfinished list began, by its archive name or digest. Every draw and dispatch is marked for that, which costs CPU time per call. |
| `RAVANA_ONE_QUEUE=0` | Runs each of the game's queues on a PC queue of its own type. By default all of them run on one PC queue of graphics work, in the order the game submits to them, each keeping a line of its own: the game orders its queues by fences and by waits on memory its other queues write, and on one PC queue none runs ahead of work it depends on, whichever of those it used. |
| `RAVANA_AMBIENT=<share>` | The stand-in for the diffuse light the game traces rays for. Without the ray-tracing structures its rays find nothing, and the program that resolves its screen probes' light leaves black where no lamp or the sun reaches and, in blocks of tiles, what the probes' memory held. Right after that program the light is raised to an estimate worked out from the frame: the light visible surfaces send out, averaged over 64 by 36 cells with a slow mean of the last seconds, gathered at 160 by 90 points of the picture by how much of each point's surroundings a cell covers, and taken along each texel's normal from the depth, darker in creases. What the game's program left is kept between once and four times the estimate. Unset, the estimate at 0.8 of its light; a number, that share; `constant:<level>`, a warm constant at that level everywhere; `0` or `off`, the game's own. |
| `RAVANA_AMBIENT_SHADE=<strength>,<metres>` | How dark the stand-in makes creases and how far it looks for them, 1 and 0.6 unless set; a strength of 0 leaves them out. |
| `RAVANA_AMBIENT_AIR=<multiple>` | Holds what the air scatters under that multiple of the light around. Without rays the probes light the air of a room with the sky's light too, a brown veil indoors at sunset. Off unless set. |
| `RAVANA_COMMON_TARGETS=0` | Makes colour textures the game draws into or writes the PC's usual way, moved between layouts by the game's own barriers. By default they are made for simultaneous access and stay in the common layout, and the game's barriers on them keep only their syncs and accesses: the game records its lists on many threads and names in each barrier the layout it last gave the texture in that list, which is right on the console and wrong on the PC once the lists run in another order than they were recorded in, where a barrier from a layout the texture is not in may lose what it holds. Depth buffers and multisampled textures keep the game's layouts. |
| `RAVANA_INDIRECT_WAIT=1` | Puts back a barrier before each indirect draw or dispatch that waits for all the work before it and makes its writes seen by the fetch of the call's arguments. By default the game's own barriers after its shader and copy writes also name that fetch, as the console's command processor reads arguments in order after them, and indirect calls follow one another with nothing between: a wait before each made the card finish all its work before every one of the thousands a frame makes, which took half its time. |
| `RAVANA_TRACE_PEEK=<bytes>:<offset>,…` | In traced frames, shows the four words at that byte offset of every buffer of that size a draw or dispatch reads, as floats and as bits, to follow a constant the game's CPU writes for the card. |
| `RAVANA_SHARED_TARGETS=0` | Makes every texture the GPU writes in card memory of its own. By default, those lying on pages of the game's pool of targets share one block of card memory as large as the pool, each at its own offset, as they share the console's: the heartbeat's `textures the GPU writes in mirrors of the game's memory` line counts them and those made apart, and why. |
| `RAVANA_RT_BUILDER=1` | Runs the console's ray-tracing structure builder, and lets rays meet the structures. Both are off by default: the builder's stages hung this laptop's GPU on the way into the world, and without them the structures are never built, so every node test misses and nothing is read. A walk of whatever lies in their memory brought back garbage light and walks that did not end. Shaders are translated again when it changes. |
| `RAVANA_RT_RESOLVE=1` | Keeps the `CS_RaytracingResolve` programs, one per material, which shade where rays hit the ray-tracing structures. Without `RAVANA_RT_BUILDER=1` every ray misses, so they have nothing to shade, and their thousand or so pipelines, seconds each for the driver, are neither built nor run. |
| `RAVANA_PROBE=memory` | Once the game has booted, a compute pass reads random mapped pages through the page directory, exactly as translated programs do, and checksums them against the CPU's view of the same memory. |
| `RAVANA_WATCH=<address>` | Write-protects one page of title memory while frames are traced and logs each write to it, with the writing instruction and the game's return addresses, to find which of the game's code fills a buffer. |

### Following the CPU side

| Variable | Effect |
|---|---|
| `RAVANA_STACKS=<seconds>` | Logs every thread's stack that long after start, by module and offset as crash reports name them. For a game that stopped moving. |
| `RAVANA_INPUT_TRACE=1` | Logs each change of input situation and why, every pad change the keys make and how long the game took to read it, device changes, and the screens shown. `=2` adds the game's own menu and pointer values. Keys are never logged by name. |
| `RAVANA_STORAGE_RECORD=<file>` | Writes one line per BCPack read the game makes: its options, sizes and file. `cargo test` replays the record against your dump when `RAVANA_GAME_DIR` is also set. |
| `RAVANA_KEEP_PROGRAMS=1` | Keeps every program the game hands over that its shader archive lacks, under `cache\programs`, so `ravana shaders --show <digest>` can find it. |
| `RAVANA_TITLE_WATCHDOG=1` | Leaves the game's hang watchdog running. It ends the game with a write to address 0 (`+0x23cf683`) when its main loop has not ticked for 30 s, which on a PC happens while a scene streams in at a frame a second. By default Ravana sets its quit flag (bit 0 of `+0x71b6340`) every half second, only in the build the trap was found in. |

### Pipelines

| Variable | Default | Effect |
|---|---|---|
| `RAVANA_PIPELINES` | earlier runs' | What to build ahead of a draw: those earlier runs drew with or waited for, `all`, or `wanted` (none ahead; only what a draw waits for) |
| `RAVANA_PIPELINE_WORKERS` | 4 | Background build threads |
| `RAVANA_PIPELINE_FREE_MIB` | 1024 | Free RAM, in MiB, that background building always leaves the game |
| `RAVANA_PIPELINE_COMMIT_MIB` | 2048 | Free commit, in MiB, that background building always leaves |
| `RAVANA_PIPELINE_WAIT_ALL` | on | Every draw and dispatch waits until its pipeline is built or refused. `0` lets ordinary draws go without and passes over the screen and dispatches wait only within the budgets below; the game then loses for good what it draws once, a table it fills or a history it starts, such as its exposure's, while a pipeline is still building |
| `RAVANA_SCREEN_WAIT_MS` | 10000 | How long passes over the whole screen may wait for their pipelines in one frame, and for any one pipeline over all frames together |
| `RAVANA_COMPUTE_WAIT_MS` | 3000 | The same for dispatches |
| `RAVANA_LIBRARY_KEEP_MS` | 100 | How slow a driver build must be to go into the pipeline library |
| `RAVANA_LIBRARY_MIB` | 512 | The pipeline library's size cap |
| `RAVANA_HUGE_PIPELINES` | off | `1` builds pipelines whose PC programs take more than 4 MiB. The driver takes minutes and gigabytes of memory over each (over ten minutes and 10 GB for the largest), so they are left out and their draws and dispatches go without them |

With `RAVANA_PIPELINE_WAIT_ALL=0`, the budgets keep frames, sound and the game's clocks moving while pipelines
build. An ordinary draw never waits more than the rest of its frame; the game draws it
again in the next one. A pipeline the driver takes longer than its budget to
build is waited for once and then built in the background while frames go on
without it, instead of holding back every frame until it is done.

### Test runs

| Variable | Effect |
|---|---|
| `RAVANA_SAVES=<folder>` | Keeps the run's saves in that folder instead of yours, so a test run neither changes your progress nor depends on it |
| `RAVANA_PRESS=<presses>` | Presses buttons and keys at set times, for runs nobody sits at (below) |
| `RAVANA_PANEL_COPY=<file>` | Writes each frame of the console panel to that file without colour |
| `RAVANA_WINDOWED=1` | Opens the game in a window instead of full screen |
| `RAVANA_LOGO=0` | Leaves out the logo on the start screen |

`RAVANA_PRESS` is a comma-separated list of `control@seconds`, with an
optional `+seconds` hold, timed from when the game first reads input:

```text
A@12,A@46                    the A button at 12 s and 46 s
RS-Down@87+1.5               right stick fully down for a second and a half
LT@3+0.25                    left trigger
key:Enter@46                 a key, through your controls as if pressed
mouse:Left@52                a mouse button (Right, Middle, X1, X2)
wheel:Down*3@67              three notches of the wheel
move:+300,0@46+0.5           the mouse 300 counts right over half a second
```

Button names are those of the Xbox controller: `A B X Y Menu View Up Down Left
Right LB RB LS RS LT RT`, and `LS-` or `RS-` with a direction for the sticks.

## Building

| Variable | Effect |
|---|---|
| `RAVANA_EMBED_RUNTIME` | Set by `cargo xtask dist`: the runtime library to embed in a single-file `ravana.exe` |
| `RAVANA_TRANSLATOR_FINGERPRINT` | Set by `crates/ravana-shader/build.rs` from the translator's sources; keys the translation cache |
| `RAVANA_CAST_FORMATS` | Whether colour textures are made castable to the formats of their size family where the card allows it (a diagnostic for format-cast bugs) |
