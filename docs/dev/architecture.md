# Architecture

Ravana runs the console build of the game on Windows without emulating the
CPU. The game's executable is ordinary x86-64 code, so it runs as it is. What
it cannot find on a PC is its platform: the console's system libraries, its
Direct3D 12, its GPU's shader programs, its storage, audio and input hardware.
Ravana supplies those, underneath the unmodified game code.

This page is the map. Each subsystem has its own page with the details.

## Two processes

```mermaid
flowchart LR
    subgraph launcher["ravana.exe (launcher)"]
        M[read the manifest<br/>identify the build] --> P[prepare the image<br/>and the game's DLLs]
        P --> W[build pipelines<br/>ahead of play]
        W --> S[start the game]
        S --> R[wait, then report<br/>how it ended]
    end
    subgraph game["game process (prepared image)"]
        B[rv_bootstrap] --> I[bind imports]
        I --> T[run TLS callbacks]
        T --> E[original entry point]
    end
    S -- "CreateProcess, cwd = game folder" --> B
```

`ravana.exe` is a launcher. It never loads the game into itself. `ravana run`
does this, in order (`apps/ravana/src/run.rs`):

1. Reads the game's manifest from the game folder and hashes the executable it
   names. The hash identifies the build; a build Ravana does not know still
   runs, and the banner says so.
2. Prepares a copy of the executable under
   `%LOCALAPPDATA%\Ravana\cache\images\<hash>-v<format>\`, prepares the game's
   own DLLs beside it, and writes the runtime library (`ravana_rt.dll`, which
   is embedded in `ravana.exe`) next to them.
3. Builds the pipelines the game will draw with that the driver has not built
   yet (see [Shaders and pipelines](#shaders-and-pipelines)).
4. Starts the prepared image as a normal process, with the game folder as its
   working directory, and passes what the runtime needs in environment
   variables:

   ```rust
   command
       .current_dir(game_dir)
       .env("RAVANA_LOG_FILE", &log)
       .env("RAVANA_HOME", &config.home)
       .env("RAVANA_GAME_DIR", game_dir)
       .env("RAVANA_CONSOLE", config.console.key())
   ```

5. Waits for it and prints what the exit code means.

Running the game as its own process, rather than mapping it into Ravana's, is
deliberate. The game keeps thread-local storage slot 0, which its code reads
directly through `gs:[58h]`, with no patching. Debuggers, profilers and crash
dumps see the game as the main module. And the launcher outlives a crash, so it
can always say what happened.

## Preparing the image

`crates/ravana-loader` rewrites a copy of the executable so that Windows loads
Ravana's runtime first and enters it instead of the game's entry point. Nothing
in the original image moves. Two sections are appended:

| Section | Holds |
|---|---|
| `.rvcode` | a jump through the runtime's import slot; the new entry point |
| `.rvdata` | the boot record, an empty TLS callback array, a one-entry import directory (`ravana_rt.dll!rv_bootstrap`) and a rebuilt export directory |

The original TLS callbacks are detached, because they must run after the
imports are bound, not before. Address randomisation is turned off so the
image loads at its preferred base, as it does on the console. The boot record
tells the runtime where the original entry point, imports and TLS callbacks
are.

## Boot

`rv_bootstrap` (`crates/ravana-rt`) runs as the process entry point, outside
the loader lock. It:

1. binds every original import (`bind.rs`), in this order: Ravana's own
   implementation of the console library, then the game's own DLLs, then a host
   function where Windows has a matching one, and a named stub everywhere else;
2. maps and initialises the game's libraries;
3. runs the game's TLS callbacks;
4. calls the original entry point.

Two details in the runtime matter more than their size suggests.

**Thread notices.** On the console only the game's own threads run in its
process. On a PC, the graphics driver, Windows and Ravana start threads too,
some while the game is still initialising. The game's thread-start code is not
written for them, and running it on a driver thread was the prime suspect in a
boot crash inside the game's allocator. So a thread's start is reported to the game only when
its start routine lies in the game's image or one of its libraries
(`threads.rs`). Every thread's end is still reported, so thread-local
destructors run.

**CPU instructions the PC lacks.** The console's CPU is AMD, and the game uses
a few AMD-only instructions (SSE4a `EXTRQ` and `INSERTQ`). On an Intel CPU
they fault. Ravana handles the first fault at each site, then rewrites the site
to jump to an equivalent sequence, so each site faults a handful of times in a
run instead of every time it executes. The log says when a site is done:

```text
27.780  INFO   cpu        INSERTQ xmm1, xmm1, 8, 16 faulted 16 times: it now runs natively
```

## Platform services

`crates/ravana-hle` holds Ravana's implementations of the console system
libraries. Because they are bound first, they also replace host functions whose
behaviour differs on the console.

| Console library | What it is | Where |
|---|---|---|
| `xmem.dll` | memory manager: console page sizes, physical pages, the general allocator, the memory budget | `ravana-hle/src/xmem` |
| `xgameruntime.dll` | users, saves, package, local storage, title, system, tasks and async calls, offline networking and store, system UI, speech | `ravana-hle/src/runtime` |
| `xcrdapi.dll` | DirectStorage | `ravana-hle/src/dstorage` |
| `d3d12_xs.dll` | Direct3D 12 | `ravana-hle/src/d3d12.rs`, `crates/ravana-gpu` |
| `xg_xs.dll` | texture layout library | `crates/ravana-gpu/src/xg.rs` |
| `acphal.dll`, `xapu.dll`, `chad.dll` | audio hardware | `crates/ravana-audio` |
| GameInput | controllers, keyboard and mouse | `crates/ravana-input` |

The console answers as one offline retail console with the game installed: one
signed-in local user, no network, the store reporting the game as owned. Ravana
never contacts an online service.

**Storage paths.** On the console the game's package is drive `G:`, its
scratch space `T:` and its persistent storage `S:`. Ravana maps `G:` to the
game folder, `T:` to a temporary folder of its own and `S:` to a folder under
Ravana's home (`vfs.rs`). The game may write only to `T:` and `S:`. Every
other path is read-only, however the game spells it, so neither the game folder
nor anything else on the PC is changed by the game.

## Memory

The console has one pool of memory that the CPU and GPU share. A PC has two.
The obvious way to bridge them is to keep a copy of the game's graphics memory
on the GPU and synchronise it, which costs CPU time every frame, mostly in
noticing what changed. Ravana avoids most of that by making the game's
graphics memory directly visible to the GPU.

- `xmem.dll` backs the game's graphics memory with page-file sections (`SEC_COMMIT`).
- Each section becomes an *arena*: it is opened as a Direct3D 12 heap, with
  one buffer placed over all of it and raw views of that buffer in 256 MiB
  windows (`crates/ravana-gpu/src/arena.rs`). The heap is opened from a view of
  the section that Ravana maps above the game's addresses, because a section
  opened directly stays charged against the machine's commit until reboot.
- A *page directory* maps every 64 KiB page the game has mapped to a window
  and an offset in it. It has 2²¹ entries of 8 bytes, which covers 128 GiB of
  the game's address space (`directory.rs`). The GPU's copy lives in video
  memory that the CPU writes through Resizable BAR; the CPU keeps a twin in
  ordinary memory because it cannot read BAR memory at any useful speed.
- Translated shaders resolve every memory access through the directory. The
  game's addresses therefore work on the GPU unchanged, including addresses
  stored inside other data.

```mermaid
flowchart LR
    A["game address"] --> D["page directory<br/>entry = address >> 16"]
    D --> V["window index + offset"]
    V --> H["raw view of the arena's buffer"]
    H --> S["section memory (page file)"]
```

The opening cost is real: the driver pins every page of a section when it
opens it as a heap, at about half a millisecond per MiB. Arenas therefore open
on a thread of their own, one after another, and queues hold each submission
until every arena created before it is open (`title.rs`).

Physical pages work the same way. The game allocates 64 KiB physical pages by
number and maps them wherever it likes; Ravana's books are the authority on
which page each address shows, and the host's views follow them
(`xmem/physical.rs`). DirectStorage writes straight into pages by number,
without a host view.

The game also declares what the GPU does with each range: whether shaders only
read it or also write it, through the console's `PAGE_GRAPHICS_*` protection
bits. One placeholder can hold pieces of different kinds under a single buffer,
so the class is kept per range (`xmem/classes.rs`), and the graphics layer
clips shader writes to the ranges declared writable.

Textures are the exception to "no copies". The console's GPU tiles textures in
its own layouts, and PC GPUs cannot sample those layouts. Each of the game's
textures gets a PC texture (`texture.rs`). One the game renders to, writes or
uses for depth has its PC texture from the start, because that is where those
writes land. The others get theirs when a view first names them, filled from
the console layout in title memory (`upload.rs`, with the tiling maths in
`crates/ravana-formats`).

The console lets shaders write a depth buffer; the PC does not. Such a texture
gets a colour twin that the game's shaders write instead, and Ravana copies
between the two where the game's barriers move the texture in or out of
shader writes (`texture.rs`, `record/barriers.rs`). Depth with stencil gets one
twin per plane. The game's tiled lighting depends on this: a compute pass
writes each pixel's class of materials into the depth plane and masks into the
stencil plane, then one draw per class lights its pixels with the depth test
"equal". On the way out, the stencil twin is copied into the stencil plane
through a buffer, and a small pass draws the depth twin into the depth plane
(`plane.rs`). Its 16-bit steps become the same 24-bit depth the lighting
draws give their rectangles, so "equal" matches exactly. Without the twins,
every lighting draw fails its test and the world renders black.

The textures the GPU writes share card memory the way they share the
console's. The game keeps a 710 MiB pool of physical pages for the targets of a
frame and puts targets that are never alive at once on the same pages. Made
apart on the PC they took 4 GB; instead the pool gets one heap of card memory
as large as itself, and each target is placed in it at its own offset in the
pool (`mirror.rs`), so two targets share card memory exactly where they share
pages.

Memory the game declares as written by shaders and only written, never read,
by its CPU (write-combined, `PAGE_GRAPHICS_READWRITE | PAGE_WRITECOMBINE`) lives
on the card whole: its arena's mirror also holds a buffer over all of it, and
shaders and fixed-function work reach it there instead of across PCIe. The
game's 2.2 GB pool of such memory took a world frame from 2.7 s of GPU time to
0.21 s. What the game's CPU still writes there goes up through a guard
(`guard.rs`): the game's views of the memory are read-only, the first write to
each 4 KiB page faults into Ravana's handler, which notes the page and makes it
writable, and before each submission the written pages are made read-only
again and sent to the card ahead of the submission's work. Fixed-function
writes the CPU reads back (copies into buffers, query resolves, values and
fences written at the end of the pipe) land in the PC's memory as well,
through small heaps over just the 2 MiB blocks they write. Once the pool has
gone up to the card whole and every queue is past the work that could still
name its PC side, the heap over that side is released: its 2.2 GB are no
longer pinned, and Windows pages them like any other memory.

With `RAVANA_SPARSE_MIRRORS=1`, mirrors take card memory only where something
needs it (`sparse.rs`). After minutes of play the game had written 27 % of its
2.2 GB pool, so such a mirror is a
reserved buffer as large as its arena whose 64 KiB pages get a tile from heaps
of 64 MiB once the GPU needs them: a buffer or view the game makes over them,
fixed-function work on them, a target placed on them, or a write of its CPU.
A target is a reserved texture mapped onto the tiles of its pages, so targets
still share card memory exactly where they share the console's. A page with
no tile reads zeros to shaders, as a page of a whole mirror nothing wrote did;
the card's copies fault on such pages, so copies only ever reach pages whose
tiles are mapped first. The mappings go to a queue of their own that waits
for nothing, and each queue waits on the GPU for every mapping sent so far
before its next submission runs. Mappings sent to whichever queue happened to
submit first let another queue's copy reach a page before its tile, and the
device was lost. The game's three pools took 1.8 of the 3 GB a whole mirror
each did. It is off by default: the game also reaches its memory through
addresses its own code computes, which name no view or buffer, so some pages
the game reads get no tile, and the vertices read from them come out as zeros
and stretch into spikes across characters.

> [!NOTE]
> Video memory is the hard limit on an 8 GB card. Which PC textures exist, at
> which detail, and when they are freed is decided by the residency code in
> `crates/ravana-gpu`, which keeps the card inside the budget Windows grants.

A texture that waits for room reads mid grey until it arrives: a grey albedo
and a flat normal look far less wrong than black. A texture with
a chain of levels can show a small copy of its smallest levels meanwhile; a
texture of a single level cannot. Those are the lookup tables and noise the
lighting reads, so they never wait: each is made whole at its first view.

What counts as used is what shaders actually sample (`sampled.rs`). The game
makes views of textures it then never reads, and reads others every frame
through views made long ago, so the views alone cannot tell the residency
what to keep. Every translated program sets a bit, in a bitmap of one bit per
resource view, for each view group it reads; the check comes first, so a bit
already set costs a load and no atomic. Once a presented frame a graphics
queue copies the bitmap back and clears it, and when the GPU has passed that
copy, the textures behind the set bits count as used then.

## Graphics

The console's Direct3D 12 is largely compiled into the game. Its headers
inline the code that writes command packets and object fields, so the game's
code reads and writes the objects it is given directly. Ravana's device and
objects (`crates/ravana-gpu`) are therefore laid out exactly as that inlined
code expects, slot for slot.

A frame moves through four stages:

```mermaid
sequenceDiagram
    participant G as game render thread
    participant R as recorder
    participant Q as queue thread
    participant P as presenter thread
    participant D as display
    G->>R: writes a console command list
    R->>R: records PC command lists (parts)
    G->>Q: ExecuteCommandLists
    Q->>Q: runs, waits and signals in the game's order
    G->>P: Present
    P->>D: draws the frame and the interface plane, presents
```

- **Recording** (`record.rs`) turns a console command list into PC command
  lists. A list becomes a run of *parts*. A wait on a value in title memory
  cuts the recording before it, and a write the queues must signal cuts it
  after. One thread records a list at a time, as on the console, so recording
  takes no locks.
- **Submission** (`submit.rs`) gives each console queue a PC queue of the same
  type. Work reaches it in the game's order as steps: run a batch of lists,
  wait for or signal a fence, write a console fence's value, update directory
  entries, or a *gate* that holds what follows until memory satisfies it.
  Console fences are 64-byte slots in title memory (`fence.rs`).
- **Pacing** (`frame.rs`) follows the frame interval the game sets. Ravana's
  clock starts with the first interval and ticks once per interval, and a wait
  for a tick that has already passed returns at once, so a slow frame is not
  made slower by waiting for the next one.
- **Presentation** (`present.rs`) runs on its own thread with a flip-model swap
  chain, so the game's render thread never waits on the display. The game can
  present two planes: the 3D frame and its interface at 4K. The presenter draws
  the frame scaled to fit the display and blends the interface over it,
  premultiplied, as the console's display does. When the refresh rate is a
  whole multiple of the game's frame rate (240 Hz is eight refreshes per 30 fps
  frame), each frame simply waits for the refresh. A window nobody can see
  (minimised, behind the lock screen, or on a display that is off) takes no
  frames, and the game keeps its own clock until the window is visible again.

The game lights rooms with rays it traces through structures its own builder
makes on the GPU. The builder hung this laptop's card, so it is off, and the
rays find nothing: the program that resolves the screen probes' diffuse light
would leave rooms black where no lamp or the sun reaches. Ravana records a few
passes of its own after the game's programs (`ambient.rs`). After the program
that keeps the light visible surfaces send out, it averages that light over
64 by 36 cells of the picture and keeps a slow mean of it. After the resolve,
it places the cells in the room from the scene's depth, gathers their light at
160 by 90 points of the picture as a mean and a direction per colour, and
raises each texel's light to what the points around it at its depth send
along its normal, darker in creases. The game's own light is kept between once
and four times that estimate, so a lamp still lights what is near it.

## Shaders and pipelines

The game ships its shaders as RDNA2 (GFX10.3) machine code inside its shader
archives. Ravana translates each program into DXIL, the LLVM-based format
Direct3D 12 takes, and writes the bitcode itself (`crates/ravana-shader`).
There is no compiler in the loop. All 26,084 programs in the supported build
translate and pass the DXIL validator.

The translation keeps the console's control flow. RDNA2 branches depend only on
scalar registers, which every lane of a wave holds alike, so each PC lane can
follow the console wave's path, and the execution mask only decides which lanes
an instruction writes. Most of the game's programs are written for waves of 64
lanes, while NVIDIA GPUs run waves of 32. A wave of 64 runs either *folded*,
with each PC lane carrying two console lanes, or *split* into two PC waves when
nothing ties the halves together (`translate/split.rs`).

Pipelines are the other cost. The game creates about 71,000 pipeline objects
during a session but draws with a few thousand, and a cold build in the driver
takes anywhere from milliseconds to several seconds. A draw that waits for one
is a visible hitch. Ravana therefore:

- builds only what a draw actually needs while the game runs, on worker threads
  that run on the efficiency cores below normal priority (`pipeline/workers.rs`);
- builds ahead of play, in `ravana warm`, the pipelines earlier runs drew with,
  most-used first, in processes started as the prepared game image so the
  driver files its cache under the game's own program;
- keeps pipelines that took the driver 100 ms or more in a pipeline library on
  disk, and loads them before asking the driver (`pipeline/stored.rs`).

[Shaders](shaders.md) covers the translator in depth.

## Storage, audio and input

**DirectStorage** (`ravana-hle/src/dstorage`) is Ravana's own implementation
over Windows file reads, not the PC DirectStorage runtime. The console's
version reads into memory addresses or physical pages by number, inflates zlib
and BCPack data on the way, and completes requests in queue order. Requests run
side by side on Ravana's workers.

**Audio** (`crates/ravana-audio`). The game's audio middleware mixes in
software; what it needs from the console is the hardware underneath: audio
memory the hardware reaches by 32-bit addresses, the XMA decoder behind the
audio coprocessor's queues, the Opus decoder and sample-rate converter, and the
DSP that convolves reverb and in-world speakers. The mix plays through WASAPI.
Ravana decodes the game's XMA2 audio with its own decoder, at well over a
thousand times real time on one efficiency core.

**Input** (`crates/ravana-input`). The game sees one gamepad, always connected.
It is every XInput controller merged, plus, while one of the game's windows has
the focus, the keyboard and mouse as a pad of their own.

**Prompts** (`crates/ravana-prompts`). The game draws every button prompt as an
icon of one interface movie, picked by number, and only has controller
pictures. The interface runtime asks the game where each movie lives through a
single function pointer; Ravana takes that pointer over. When the store hands
the icon movie over, Ravana adds a picture for every set of keys any situation's
bindings give any icon, and one for every single key, each a sprite with a
class of its own declared in an extra script block written the way the game's
compiler writes its own; the original icons stay byte for byte. Every movie that
loads the icon movie gets that copy. The one call that draws a prompt's icons
and the four places that hand a widget an icon are sent through Ravana too:
while the keyboard and mouse are in use, each icon number becomes the number of
the picture of the keys bound in the situation in effect, read lock-free from a
table rebuilt when the bindings change. The pictures use the game's own icon
style (white face, the same 3-unit black ring, legends at the height of its
button letters, words condensed like its labels, and the signs a keyboard
prints for Enter, Shift, Backspace, Tab, Caps Lock and the arrows). Every patched
site is checked byte for byte first; on a build that differs, prompts stay the
game's own.

## Where things live

Everything Ravana writes goes under its home, `%LOCALAPPDATA%\Ravana` unless
`--home`, `RAVANA_HOME` or `[paths] home` says otherwise. A guard in `ravana-core`
refuses any write inside the game folder or the source tree.

| Path under the home | Contents | Safe to delete |
|---|---|---|
| `cache\images\` | prepared executables, the game's prepared DLLs and the runtime | yes, rebuilt on the next run |
| `cache\translator.txt` | the translator the cache's programs were made by | yes, the cache is then made again |
| `cache\shaders\00` … `ff\` | translated programs, one file per container stage | yes, translated again on the next warm |
| `cache\pipelines\` | the pipeline library and warm records (`warm-done.txt`, `warm-bad.txt`, `slow-pipelines.txt`) | yes, but the next warm builds pipelines again |
| `data\play-history\` | what earlier runs waited for, drew with and derived (`early-pipelines.txt`, `used.txt`, `derived-*.bin`): what `ravana warm` builds | yes, but a warm then has nothing to pick from and the next run builds in play |
| `data\saves\` | the game's saves | **no** |
| `data\storage\` | the game's persistent local storage (its drive `S:`) | no |
| `data\redist\` | optional vendor files fetched by `ravana get` | yes |
| `logs\` | one `game-<time>.log` per run | yes |

## The crates

| Crate | Responsibility |
|---|---|
| `apps/ravana` | the command line: `run`, `warm`, `doctor`, `paths`, `get` and the diagnostic commands |
| `ravana-core` | configuration, the write guard, errors, logging and the console panels |
| `ravana-sys` | Windows APIs: memory sections and placeholders, CPU sets, consoles, audio devices, code patches near the game |
| `ravana-d3d` | DXGI and Direct3D 12 helpers |
| `ravana-pe` | read-only PE32+ parsing |
| `ravana-loader` | image preparation |
| `ravana-rt` | the runtime library: bootstrap, binding, threads, CPU rewrites, crash reporting |
| `ravana-hle` | the console system libraries |
| `ravana-gpu` | the console's Direct3D 12 on the PC's |
| `ravana-shader` | shader archives, RDNA2 decoding and the DXIL translator |
| `ravana-formats` | texture tiling and formats, BCPack, interface movies |
| `ravana-audio` | the audio hardware |
| `ravana-input` | controllers, keyboard and mouse |
| `ravana-prompts` | button prompts drawn as the keys you use |
| `ravana-title` | what is specific to the supported build: identity, manifest, the output-size patches, the prompt sites |
