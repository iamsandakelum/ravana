# Ravana

**Play your own Xbox Series copy of a supported game natively on a Windows PC.**

<p align="center">
  <img alt="Runs on Windows 11" src="https://img.shields.io/badge/Windows%2011-native-0078D4?style=for-the-badge&logo=windows11&logoColor=white">
  <img alt="Direct3D 12, shader model 6.7" src="https://img.shields.io/badge/Direct3D%2012-shader%20model%206.7-107C10?style=for-the-badge">
  <img alt="Built for NVIDIA RTX" src="https://img.shields.io/badge/NVIDIA%20RTX-40%20and%2050%20series-76B900?style=for-the-badge&logo=nvidia&logoColor=white">
  <img alt="DirectStorage with zlib and BCPack" src="https://img.shields.io/badge/DirectStorage-zlib%20%2B%20BCPack-5C2D91?style=for-the-badge">
  <img alt="Xbox controllers" src="https://img.shields.io/badge/Xbox%20controllers-supported-107C10?style=for-the-badge&logo=xbox&logoColor=white">
  <img alt="2160p, 1440p or 1080p output, as the display takes" src="https://img.shields.io/badge/Output-2160p%20%C2%B7%201440p%20%C2%B7%201080p-1F6FEB?style=for-the-badge">
  <img alt="Hybrid processors" src="https://img.shields.io/badge/Hybrid%20CPUs-P%20and%20E%20cores-0071C5?style=for-the-badge">
  <img alt="Works offline" src="https://img.shields.io/badge/Works-offline-2EA043?style=for-the-badge">
  <img alt="One program" src="https://img.shields.io/badge/One%20program-ravana.exe-6F42C1?style=for-the-badge">
  <img alt="Licence GPL-3.0 or later" src="https://img.shields.io/badge/Licence-GPL--3.0--or--later-A42E2B?style=for-the-badge">
</p>
<p align="center">
  <img alt="G-Sync and VRR, supported" src="https://img.shields.io/badge/G--Sync%20%2F%20VRR-supported-2EA043?style=for-the-badge&logo=nvidia&logoColor=white">
  <img alt="Keyboard and mouse with key prompts, in progress" src="https://img.shields.io/badge/Keyboard%20%26%20mouse-key%20prompts%20in%20progress-D29922?style=for-the-badge">
  <img alt="DLSS 4 (310.9) Super Resolution and DLAA, planned" src="https://img.shields.io/badge/DLSS%204%20(310.9)-Super%20Resolution%20%C2%B7%20DLAA-6E7681?style=for-the-badge&logo=nvidia&logoColor=white">
  <img alt="DLSS Frame Generation 2x on RTX 40 and 50, Multi Frame Generation 3x to 6x on RTX 50, planned" src="https://img.shields.io/badge/DLSS%20Frame%20Generation-2%C3%97%20%C2%B7%203%C3%97%20%C2%B7%204%C3%97%20%C2%B7%205%C3%97%20%C2%B7%206%C3%97-6E7681?style=for-the-badge&logo=nvidia&logoColor=white">
  <img alt="NVIDIA Reflex, planned" src="https://img.shields.io/badge/NVIDIA%20Reflex-planned-6E7681?style=for-the-badge&logo=nvidia&logoColor=white">
  <img alt="FSR 3.1, planned" src="https://img.shields.io/badge/FSR%203.1-planned-6E7681?style=for-the-badge&logo=amd&logoColor=white">
</p>
<p align="center"><sub>Green works today · amber is in progress · grey is planned. DLSS Super Resolution and DLAA run on every RTX card, Frame Generation 2× on RTX 40 and 50 cards, and Multi Frame Generation 3× to 6× on RTX 50 cards; generated frames are an extra on top of the game's own 30, never a way to reach it.</sub></p>

Ravana is a single program, `ravana.exe`. Put it in your own dump of the game,
or point it there, and it runs the game directly on your PC, with no virtual
machine and no cloud streaming.

> [!IMPORTANT]
> **Ravana is in early development and nothing is playable yet.** Today the game
> boots completely on Ravana and draws its start screen exactly as the console
> does, at a steady 30 frames per second. A controller or the keyboard takes it
> on to its loading screen, where it stops for now while a texture size is put
> right. [Status](#status) lists exactly what works.

> [!NOTE]
> Ravana contains no game files and never will. You need your own legally
> obtained copy. Ravana works offline and never writes into your game folder.

**Jump to:** [What it is](#what-is-ravana) ·
[Why Ravana](#why-ravana) ·
[What you need](#what-you-need) ·
[Getting started](#getting-started) ·
[Commands](#commands) ·
[Settings](#settings) ·
[Optional extras](#optional-extras) ·
[Your files and privacy](#your-files-and-privacy) ·
[FAQ](#faq) ·
[Troubleshooting](#troubleshooting) ·
[Status](#status) ·
[For developers](#for-developers)

---

## What is Ravana?

The Xbox Series consoles and Windows PCs use the same kind of processor
(x86-64), so the game's own program code can run on your PC's processor exactly
as it is. Everything *around* that code is different on a PC:

| The console has | Ravana provides |
|---|---|
| Its own operating system services (memory, files, threads, users, saves) | The same services, written for Windows |
| One pool of memory that the processor and the graphics chip share | Memory placed where each kind of data runs fastest on a PC |
| Its own version of Direct3D 12 | A translation to the PC's Direct3D 12 |
| Shader programs compiled for its AMD graphics chip | Those programs recompiled for your graphics card |
| Fast storage with hardware decompression | A storage engine that uses every core of your processor |
| Controllers only | Controllers, keyboard and mouse, with matching on-screen prompts |

The result is meant to be the console's picture, the console's frame rate or
better, and proper PC controls.

## Why Ravana?

Other projects have already shown that this game can be started on a PC.
Ravana is a fresh design built around the three problems that keep them from
being comfortably playable:
- the frame rate,
- stutter,
- memory use.

| | Typical ports today | Ravana |
|---|---|---|
| **Frame rate** | About 20 to 30 frames per second, even on strong desktop cards, and lower on laptops. It feels smooth only with AI-generated in-between frames | Built for a steady **30 or more without generated frames**, on a laptop RTX 5070 |
| **Stutter** | Shaders are compiled while you play, so the picture freezes for a moment, sometimes for seconds, when something new appears | Every shader is prepared **once, before you play**, so nothing compiles mid-game |
| **Memory (RAM)** | 24 to 46 GB | A budget of **12 GB**, checked all the time |
| **Gaming laptops** | Run in a window, so the laptop keeps routing every frame through its slower built-in graphics | **Real fullscreen on the NVIDIA card**, so the laptop switches its display straight to it |
| **Processor** | A fixed 8 to 16 worker threads, with one thread doing most of the work | **Every core used:** frame work on performance cores, background work on efficiency cores |
| **Keyboard and mouse** | Mouse movement turned into a pretend thumbstick | **The mouse aims the camera one-to-one**, menus work with the mouse, and every on-screen prompt shows *your* key |
| **Settings** | Dozens to hundreds of hidden switches | One short settings file now, and a full in-game menu planned |
| **Your game folder** | Some put their program beside the game and write files into its folder | **One program kept wherever you like.** Your game folder is never written to; two separate safeguards block it |
| **Going online** | Varies | **Never.** Ravana downloads something only when you ask, and only from the maker of the file |

> [!NOTE]
> Ravana's column describes how Ravana is built, not finished results. The game
> does not reach the screen yet, so frame rates are goals. Each goal rests on the
> [measurements](#measured-on-the-reference-laptop) taken so far, and the
> [status list](#status) shows what is done.

## What you need

| | Minimum | Recommended | Tested on (ASUS ROG Strix G16) |
|---|---|---|---|
| **Windows** | Windows 11, 64-bit (build 22000 or newer) | Windows 11 with this month's updates | Windows 11 Pro 26H2, build 26300 |
| **Graphics card** | Direct3D 12 with shader model 6.7, mesh shaders, resource binding tier 3, enhanced barriers, Resizable BAR, and in-place heaps over memory (`ID3D12Device13`); 8 GB of video memory | NVIDIA GeForce RTX 40 or 50 series with 8 GB or more and a current Game Ready driver | NVIDIA GeForce RTX 5070 Laptop GPU, 8 GB, driver 621.40 |
| **Processor** | 64-bit with AVX2, FMA3, BMI2, F16C and MOVBE | 8 or more fast cores, like the console's 8 | Intel Core i9-14900HX: 8 performance and 16 efficiency cores |
| **Memory (RAM)** | 24 GB | 32 GB | 32 GB |
| **Page file** | 12 GB of free commit while playing; a system-managed page file gives this | System-managed, on an SSD | System-managed, 91 GB commit limit |
| **Storage** | 209 GB for your dump, plus 2 GB for Ravana's caches | An NVMe SSD for both | NVMe SSD |
| **Display** | Any display the graphics card drives | A refresh rate that is a multiple of 30 (60, 90, 120 or 240 Hz), which needs nothing set; at other rates, G-SYNC or G-SYNC Compatible, so 30 frames per second never judder | The laptop's own 2560x1600 display at 240 Hz, with G-SYNC: 8 refreshes a frame, nothing to set |
| **Gaming laptops** | Plugged in | Plugged in, with a MUX switch or Advanced Optimus, so the NVIDIA card drives the display directly | Advanced Optimus: frames go straight to the display |
| **The game** | Your own dump of the supported Xbox Series build, version 1.0.2.1 | The same, with the BCPack tables imported (`ravana get bcpack`) | Version 1.0.2.1, tables imported |

<details>
<summary><b>Why these numbers</b></summary>

- **Memory.** The console gives the game 13.5 GB. On Ravana it uses about
  14 GB today, and Windows needs its share beside it, so 16 GB machines run out.
  Ravana's target is 12 GB, and `ravana doctor` watches it.
- **Graphics features.** Every one of them is used on every frame: the console's
  shader programs are recompiled for shader model 6.7, the game draws its world
  with mesh shaders, and its graphics memory is opened on the card in place
  rather than copied. Cards from AMD and Intel that offer the same features
  should work, but only NVIDIA cards are tested so far.
- **Processor instructions.** The game's own code runs directly on your
  processor and uses AVX2 and its companions. A few instructions only AMD
  processors have are rewritten by Ravana on Intel processors, once each.
- **Storage.** The game streams its world from disk as you play. An NVMe SSD
  keeps that as quick as the console's own drive.
- **Display.** The game runs at a steady 30 frames per second. At a refresh
  rate that is a multiple of 30 (60, 90, 120 or 240 Hz) every frame stays for
  the same number of refreshes, 33.3 ms each, with nothing to set. At other
  rates (100, 144 or 165 Hz) each frame would stay for an uneven number of
  refreshes, so Ravana shows each one the moment it is ready and lets
  variable refresh show it for exactly 33.3 ms. For FreeSync displays that
  means turning on G-SYNC Compatible in the NVIDIA Control Panel (Display, Set
  up G-SYNC, enable for full screen mode); where the Control Panel will not
  allow it, set the display to 60 or 120 Hz instead.
- **Output size.** Like a Series X plugged into your display, the game makes
  its picture at the size the display takes: 2160p on a 4K display, 1440p on
  a 1440p or 1600p one, ultrawides included, and 1080p on smaller ones. Its
  scene keeps the Series X's 2560 by 1440 at 1440p and 2160p, and below 2160p
  its menus and HUD are drawn at 4K and laid over the picture, as the
  console's display does. The picture is 16:9 and is shown pixel for pixel,
  centred, with black bars where the display's shape differs: above and below
  on a 16:10 display, at the sides on an ultrawide one. On a 1440p-class
  display that is sharper than 2160p, where the game would scale its scene up
  to 4K only for Ravana to scale it back down, and it runs at least as fast.
  `output` in `ravana.toml` picks one size for every display.
- **Laptops.** On battery, laptops slow their processor and graphics card down.
  With a MUX switch or Advanced Optimus, Ravana's full screen lets the NVIDIA
  card drive the display itself, which is faster and smoother.

</details>

`ravana doctor` checks every line of this table on your PC. Its report on the
PC above:

<details>
<summary><b>Sample <code>ravana doctor</code> report</b></summary>

```text
System
  [ ok ] Windows                    Windows 11 Pro 26H2 (build 26300.10075)
  [info] Processor                  Intel(R) Core(TM) i9-14900HX: 32 logical processors, 16 on performance cores and 16 on efficiency cores; the title's hot threads are kept on performance cores
  [ ok ] Required instructions      AVX2, FMA3, BMI2, F16C, MOVBE
  [info] AMD-only instructions      CLZERO, MONITORX/MWAITX, RDPRU, SSE4a absent; Ravana patches each such instruction once, where it first faults
  [ ok ] Memory                     31.6 GiB installed, 16.6 GiB available; Ravana's budget is 12.0 GiB for the title and itself
  [ ok ] Commit                     91.4 GiB limit, 17.8 GiB available
  [ ok ] Power                      on mains power
  [ ok ] Sound                      plays through Speakers (Realtek(R) Audio)

Graphics
  [info] Adapter 0                  NVIDIA GeForce RTX 5070 Laptop GPU (NVIDIA), 7.7 GiB video memory, driver 32.0.16.2140 (release 621.40)
  [ ok ] Render adapter             NVIDIA GeForce RTX 5070 Laptop GPU
  [ ok ] Shader model               6.8 (translated shaders need 6.7)
  [ ok ] Mesh shaders               tier value 10 (the world is drawn with mesh shaders)
  [ ok ] Resource binding           tier 3 (directly indexed descriptor heaps need 3)
  [info] Wave size                  32-32 lanes; console programs written for 64 lanes are lowered
  [ ok ] Heaps over file mappings   the title's graphics memory is opened as GPU heaps in place (ID3D12Device3)
  [ ok ] Heaps over address ranges  finer-grained in-place heaps (ID3D12Device13)
  [ ok ] Resizable BAR              usable: the CPU writes video memory directly (GPU upload heaps)
  [ ok ] Enhanced barriers          supported
  [info] Video memory budget        7.0 GiB of 7.7 GiB granted to this process (Ravana keeps the title within it)

Displays
  [info] \\.\DISPLAY1               2560x1600 driven by Intel(R) UHD Graphics
  [info] Display path               hybrid mode: the panel is driven through another adapter; Ravana's true fullscreen lets Advanced Optimus switch the MUX to NVIDIA GeForce RTX 5070 Laptop GPU

Game dump
  [info] Game folder                D:\Games\MyDump (the folder ravana.exe is in; read-only: Ravana never writes here)
  [ ok ] Title                      the supported title (version 1.0.2.1)
  [ ok ] Executable                 Xbox Series retail (master) 1.0.2.1

Ravana home
  [ ok ] Home                       C:\Users\you\AppData\Local\Ravana (caches, saves and logs go here)
  [ ok ] BCPack tables              imported and verified

Everything Ravana checks is in order.
```

</details>

## Getting started

### 1. Get `ravana.exe`

Ready-made downloads will appear on the Releases page once the game is
playable. Until then, build it yourself in a few minutes:

```powershell
# One-time setup: Rust, and Visual Studio's C++ build tools
winget install Rustlang.Rustup
winget install Microsoft.VisualStudio.2022.BuildTools --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended --passive"

# Build the single-file program
git clone https://github.com/iamsandakelum/ravana
cd ravana
cargo xtask dist
```

The result is one file, `target\dist\ravana.exe`. Copy it into your dump's
folder, the one with `MicrosoftGame.Config`, and double-click it: it finds the
game there and starts it. Or keep it anywhere and point it at the game with
`--game-dir` or in [`ravana.toml`](#settings). Either way Ravana writes nothing
into that folder; everything it makes goes to `%LOCALAPPDATA%\Ravana`.

### 2. Check your PC

```powershell
.\ravana.exe doctor                                # in the dump's folder
.\ravana.exe --game-dir "D:\Games\MyDump" doctor   # anywhere else
```

`doctor` only reads. It reports:
- your Windows version, processor and memory;
- what your graphics card supports, and which card is driving your display;
- which playback device the game's sound goes to;
- whether your dump is the supported build.

Anything that needs attention is marked.

### 3. Run the game

Double-click `ravana.exe` in your dump's folder. In a terminal, `ravana` with no
command does the same as `ravana run`:

```powershell
.\ravana.exe                                       # in the dump's folder
.\ravana.exe --game-dir "D:\Games\MyDump" run      # anywhere else
```

Started by a double-click, its window stays open after anything that stops it,
with the reason, until you press a key.

Ravana prepares a working copy of the game's program in its own cache folder.
The first time, and again after a new graphics driver, it builds the game's
pipelines before the game starts, so the game never waits for them while you
play. A live panel shows how far it is:

```text
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA · warming pipelines                NVIDIA GeForce RTX 5070 Laptop GPU │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ pack        ━━━━━━━━━━━━━━━━━━━━━━ 100%              393.1 MiB       2.1 s │
│ ● pipelines   ━━━━━━━━━━╸───────────  46%        13,237 / 28,164        18/s │
├──────────────────────────────────────────────────────────────────────────────┤
│ built 13,180 · queued 14,927 · refused 57 · set aside 0                      │
│ workers ■■■■■■■■■■■□□□□□  11 of 16 building · free memory 13.9 GiB           │
├──────────────────────────────────────────────────────────────────────────────┤
│ 2:31 elapsed · about 13:49 left                                      #13,238 │
╰──────────────────────────────────────────────────────────────────────────────╯
```

The first time it takes about a quarter of an hour, since the driver compiles
every pipeline of the game's pack; later starts skip it, and if you close it, it
picks up where it stopped. The pipelines the game makes from those while it
plays are written down as it does, and the next `ravana warm` builds them too.
Then the game starts, and the window becomes its panel:

```text
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 1.0.0 · start screen                          1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 591.44                 │
│ display   2560x1600 @ 240 Hz · ASUS ROG Strix G16 display · 1440p output     │
│ log       %LOCALAPPDATA%\Ravana\logs\game-1796057086.log                     │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ frames      ···╂┴───────────────── 30.0 fps · 1% low 27.8 · frame 33.3 ms  │
│ √ memory      ━━━━━━━━━───────────── game 13.2 of 31.6 GiB · 9.6 GiB free    │
│ √ card        ━━━━━━━━━━━━━━━╸────── 4.9 of 7.0 GiB budget                   │
│ √ commit      ━━━━━━━━━━━━━━━─────── 46.1 of 67.6 GiB · 21.5 GiB left        │
│ √ pipelines   ━━━━━━━━━━━━━━━━━━━━━━ 51,894 built · none waiting             │
│ √ streaming   18 MB/s from disk · 330 MB/s to the card                       │
│ √ output      straight to the display · sound on Speakers (Realtek(R) Audio) │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ 00:00  the game's program is prepared                                      │
│ √ 00:00  pipelines built ahead of play                      84,600 of 84,663 │
│ √ 00:00  every call the game makes is answered                 587 functions │
│ √ 00:03  graphics device ready                                         2.6 s │
│ √ 00:03  frames go straight to the display                                   │
│ √ 00:05  the game's first frame is on screen                                 │
│ √ 00:07  signed in, offline                                                  │
│ √ 00:07  saves ready                                                         │
├──────────────────────────────────────────────────────────────────────────────┤
│ 0:24 elapsed                           Ctrl+C here closes the game and saves │
╰──────────────────────────────────────────────────────────────────────────────╯
```

The panel is drawn again a few times a second. The frames row traces the last
22 seconds as a line that stays flat while frames come on time and rises where
they came late (`┴`, `┸`) or stopped (`╂`), beside the frame rate, the 1% low
(the rate of the slowest frame in a hundred) and the time a frame takes. Under
it are the memory the game holds against the PC's, the graphics card's memory
against the budget Windows grants it and the PC's commit against its limit,
each marked `!` when it runs short; then pipelines, streaming, and where frames
and sound go. The feed tells in plain words what happened and when. Every
other line goes to the log named at the top, and `--verbose` shows them above
the panel. When the game ends, the panel stays as the run's summary: average
frame rate and 1% low, the peak of each memory row, and how it ended, in plain
words even after a crash. Run from a script, or with `--plain`, Ravana prints
the log's lines in the window instead, under a banner, as it always has.

The game opens full screen on the display its window starts on, at that
display's own resolution, and its frames go straight to the screen from the
graphics card that draws them. Like a Series X plugged into that display, the
game makes its picture at the size the display takes (2160p, 1440p or 1080p),
and it is shown pixel for pixel, centred, with black bars where the display's
shape differs. Press <kbd>Alt</kbd>+<kbd>Enter</kbd> to put it in a window and
again to go back. The window's title names the game, then "(PC Port by
Ravana)", the output, the graphics card, the resolution and refresh rate, and
the display, for example "… (PC Port by Ravana) - 1440p output - NVIDIA GeForce
RTX 5070 Laptop GPU on 2560x1600 @ 240 Hz at ASUS ROG Strix G16 display".

That is where development stands today. Every request the game makes on the
way in is answered (the feed says so), the frames row shows it running its own
frame loop at 30 frames per second, and its start screen is drawn and shown.
While it waits for you to press Enter, Ravana's logo is drawn above the
prompts, over the game's own picture; it is gone, with all its memory, the
moment you move on. The log names each display,
the route frames take to it (`presented through: direct scanout` or
`composed`) and how even the frames are.

At a refresh rate that is a multiple of 30 (60, 90, 120 or 240 Hz) every frame
stays on screen for exactly 33.3 ms with nothing to set: each one waits for the
display's refresh. At other rates Ravana shows each frame the moment it is
ready and needs variable refresh for an even picture (G-SYNC, or FreeSync with
G-SYNC Compatible turned on in the NVIDIA Control Panel); with variable refresh
off the picture tears, see [Troubleshooting](#troubleshooting). The log says
which it chose and why (`vrr: not needed`, `vrr: on` or `vrr: off`).

> [!TIP]
> Tired of typing `--game-dir`? Put `ravana.exe` in your dump's folder, or name
> the folder in a [settings file](#settings) once.

## Commands

| Command | What it does |
|---|---|
| `ravana run [--no-warm] [--verbose] [--plain]` | Starts the game with Ravana underneath, as `ravana` with no command does, with its live panel in the window and the full log saved to a file. Pipelines not yet built on this PC are built first; `--no-warm` starts at once and leaves them to be built while the game plays. `--verbose` shows the log's lines above the panel, `--plain` shows them instead of it |
| `ravana warm [--jobs <n>] [--for <seconds>] [--most <n>] [--again]` | Builds the game's pipelines ahead of play, with a live panel, and picks up where an earlier one stopped. It runs as many builds at once as your processor's threads and free memory allow (up to two thirds of the threads, leaving 4 GB of RAM free); `--jobs` sets fewer or more. `--for` and `--most` stop it after a time or a number of pipelines, to warm a little at a time; `--again` builds every one again |
| `ravana doctor` | Checks your PC and your dump. Changes nothing |
| `ravana paths` | Shows where Ravana reads the game and where it keeps its own files |
| `ravana controls [--defaults]` | Prints every key of every situation and what it presses on the controller, with your changes from `[controls]` (or without them) |
| `ravana get dlss` · `fsr` · `d3d12` | Downloads an [optional extra](#optional-extras) from its maker |
| `ravana get bcpack <file>` | Imports the [BCPack decoder tables](#optional-extras) the game's streamed textures need, from a file you have. Nothing is downloaded |
| `ravana census [--list]` | For the curious: lists what the game's program and libraries ask of the system |
| `ravana shaders [--show <name>]` | Reads every shader the game ships and decodes its console graphics code, with a live progress panel. `--show` prints the code of the shaders whose name contains the text, or whose digest (as the logs name programs) starts with it, with their inputs and outputs; programs a run kept with `RAVANA_KEEP_PROGRAMS=1` are found by digest too. Changes nothing |

Every command accepts these options:

| Option | Meaning |
|---|---|
| `--game-dir <folder>` | Your game dump. Not needed when `ravana.exe` is in it, or you start it from there |
| `--console series-x` or `series-s` | Which console to imitate. Series X is the default |
| `--home <folder>` | Where Ravana keeps its cache, saves and logs |
| `--config <file>` | A settings file other than `ravana.toml` |

## Settings

Put a `ravana.toml` next to `ravana.exe` (or in the folder you run it from, or
in `%LOCALAPPDATA%\Ravana`), or name one with `--config`; its `[controls]`
table is described under [Changing keys](#changing-keys):

```toml
[paths]
game_dir = 'D:\Games\MyDump'      # your dump
# home = 'E:\RavanaData'          # optional: keep Ravana's files elsewhere

[game]
console = "series-x"              # or "series-s"
output = "auto"                   # or "2160p", "1440p", "1080p"
```

Unknown keys are refused with a clear message rather than silently ignored.
When the same setting is given in more than one place, the most specific
place wins:

| Setting | Command line | Environment variable | `ravana.toml` |
|---|---|---|---|
| Game folder | `--game-dir` | `RAVANA_GAME_DIR` | `[paths] game_dir`, if neither the folder `ravana.exe` is in nor the current folder holds the game |
| Ravana's folder | `--home` | `RAVANA_HOME` | `[paths] home` |
| Console | `--console` | `RAVANA_CONSOLE` | `[game] console` |
| Output size | | `RAVANA_OUTPUT` | `[game] output` |
| Settings file | `--config` | `RAVANA_CONFIG` | |
| Log detail | | `RAVANA_LOG`, for example `info,storage=debug` | |
| Start in a window | | `RAVANA_WINDOWED=1` | |
| Wait for each refresh even on a variable-refresh display | | `RAVANA_PRESENT=vsync` | |
| No Ravana logo on the start screen | | `RAVANA_LOGO=0` | |

After `--game-dir` and `RAVANA_GAME_DIR`, the game folder is looked for in the
folder `ravana.exe` is in, then in the current folder, and only then taken from
`ravana.toml`. Those two count only when they hold the game's
`MicrosoftGame.Config` and the program it names. A folder you name that doesn't
hold the game is an error, never passed over. `ravana paths`, `ravana doctor`,
the run's banner and its log all say where the folder came from.

## Controls

Xbox controllers work as on the console: the game sees one controller,
always connected, made of every controller Windows sees and the keyboard and
mouse, all at once. Use whichever is in your hands; both work at any moment.

### Keyboard and mouse

The keys follow what you are doing, the way players of the series' PC
releases expect. Ravana reads what the game shows (a menu, the map, a weapon
or radio wheel) and where you sit (on foot, at the wheel, on a bicycle, at
the controls of an aircraft, in a passenger seat), and each key does the
natural thing there: <kbd>W</kbd> walks on foot and accelerates in a car,
<kbd>Space</kbd> jumps on foot and pulls the handbrake in a car,
<kbd>Enter</kbd> and a left click accept in menus. Every key is placed on the
game's own actions, from the game's own pad layout, so a key always does
exactly what the game's button for that action does, short and long presses
included.

| | Works today | Being built |
|---|---|---|
| Menus and the first screens | Keys (<kbd>Enter</kbd> accepts, <kbd>Esc</kbd> goes back, the arrows move), a left click to accept, a right click to go back, the wheel to scroll | A pointer that hovers over items: the game's menus read none, so the full map's own pointer comes first |
| Playing | | Every key below, placed on the game's own pad layout and tested against it, then checked in game once the story loads. The mouse turning the camera one-to-one (until then it turns it through the right stick) |
| Prompts | | Every on-screen hint drawn as a keycap of *your* key, switching back to controller buttons the moment you pick one up |
| Changing keys | `[controls]` in `ravana.toml`, applied while you play | A controls page in Ravana's <kbd>F1</kbd> menu, and one in the game's own settings menu being looked into |

Keys count only while the game's window is in front, and Ravana never keeps
or logs what you type anywhere else.

#### Default keys

| On foot | |
|---|---|
| Move | <kbd>W</kbd> <kbd>A</kbd> <kbd>S</kbd> <kbd>D</kbd> |
| Sprint · jump · crouch | <kbd>Shift</kbd> · <kbd>Space</kbd> · <kbd>Ctrl</kbd> |
| Enter a vehicle, interact | <kbd>F</kbd> or <kbd>E</kbd> |
| Take cover · melee | <kbd>Q</kbd> · <kbd>R</kbd> |
| Fire · aim | Left mouse · right mouse |
| Holster (tap) · weapon wheel (hold) | <kbd>Tab</kbd> |
| Look behind · camera view | <kbd>C</kbd> · <kbd>V</kbd> |
| Phone · radar · detonate | Middle mouse or <kbd>↑</kbd> · <kbd>Z</kbd> · <kbd>G</kbd> |
| Character wheel (hold) | <kbd>Left Alt</kbd>, which never fires with <kbd>Alt</kbd>+<kbd>Tab</kbd> or <kbd>Alt</kbd>+<kbd>Enter</kbd> |
| Rest | <kbd>X</kbd> |
| Pause · map | <kbd>Esc</kbd> or <kbd>P</kbd> · <kbd>M</kbd> |
| Arrow keys | The d-pad, tapped or held as on the controller |

Aiming has keys of its own (<kbd>G</kbd> throws, the wheel zooms a scope)
that take over once Ravana reads when the game aims; until then aiming uses
the keys above, with <kbd>Q</kbd> always a quick tap so it never throws.
Swimming and under a parachute the same keys press the same buttons:
<kbd>Shift</kbd> swims fast and opens the parachute.

| Driving a car, boat or motorbike | |
|---|---|
| Accelerate · brake and reverse | <kbd>W</kbd> · <kbd>S</kbd> |
| Steer · lean | <kbd>A</kbd> <kbd>D</kbd> · <kbd>Shift</kbd> <kbd>Ctrl</kbd> |
| Handbrake · get out | <kbd>Space</kbd> · <kbd>F</kbd> |
| Horn · headlights | <kbd>E</kbd> · <kbd>H</kbd> (hold <kbd>X</kbd> to duck) |
| Vehicle menu (hold) | <kbd>Q</kbd> |
| Fire from the vehicle | Left mouse |
| Indicators | <kbd>←</kbd> <kbd>→</kbd> |

| Riding a bicycle | |
|---|---|
| Pedal · rear brake · front brake | <kbd>W</kbd> · <kbd>S</kbd> · <kbd>Q</kbd> |
| Hop · get off · bell | <kbd>Space</kbd> · <kbd>F</kbd> · <kbd>E</kbd> |

| Flying | |
|---|---|
| Throttle up · down | <kbd>W</kbd> · <kbd>S</kbd> |
| Turn left · right | <kbd>A</kbd> · <kbd>D</kbd> |
| Pitch · roll | <kbd>Num8</kbd> <kbd>Num5</kbd> · <kbd>Num4</kbd> <kbd>Num6</kbd> (or <kbd>I</kbd> <kbd>K</kbd> · <kbd>J</kbd> <kbd>L</kbd>) |
| Fire · landing gear | Left mouse or <kbd>Space</kbd> · <kbd>G</kbd> |

| Menus | |
|---|---|
| Accept · back | <kbd>Enter</kbd> or left click · <kbd>Esc</kbd>, <kbd>Backspace</kbd> or right click |
| Options | <kbd>Space</kbd> · <kbd>Tab</kbd> |
| Tabs · pages | <kbd>Q</kbd> <kbd>E</kbd> · <kbd>Page Down</kbd> <kbd>Page Up</kbd> |
| Move | Arrow keys or <kbd>W</kbd> <kbd>A</kbd> <kbd>S</kbd> <kbd>D</kbd> |
| Scroll | The wheel (sideways with <kbd>Shift</kbd>) |

On the weapon and radio wheels the mouse points at a slot and the mouse
wheel steps through its items. `ravana controls` prints every key of every
situation, and what it presses.

#### The mouse

While you play and in menus the pointer is hidden and kept in the game's
window, so a click never lands on the desktop. It is let go whenever the
window is behind another, moved or minimised, and <kbd>F9</kbd> lets it go
and takes it back; clicking in the window takes it back too, and that click
does not reach the game. While Ravana runs, pressing <kbd>Shift</kbd> five
times does not open the Sticky Keys dialog; Windows' own setting is put back
when the game ends.

#### Changing keys

Put a `[controls]` table in `ravana.toml` and list only what you change, by
situation and action. Up to four keys an action; the first is the one prompts
show; `[]` unbinds it. A situation that builds on another (aiming, a
passenger seat, swimming and the parachute on foot; the bicycle and aircraft
on driving) follows your changes there unless you change it too.

```toml
[controls]
prompts = "auto"          # whose buttons prompts show: auto, keyboard or controller
menu_cursor = "hidden"    # or "free" to let the pointer go in menus
view_button = "camera"    # what the game's View button does in its own settings: camera or map
layout = "standard"       # the game's controller layout: standard, experimental or experimental-left
aim = "hold"              # or "toggle"

[controls.mouse]
sensitivity = 4.0         # how fast the mouse turns the camera
invert_y = false

[controls.on_foot]
jump = ["Space", "Mouse4"]
cover = ["T"]

[controls.driving]
handbrake = ["Space"]
```

The situations are `on_foot`, `aiming`, `passenger`, `driving`, `bicycle`,
`aircraft`, `swimming`, `parachute`, `melee`, `wheel`, `phone`, `menu` and
`map`. Keys are named as on a US keyboard: letters, digits, `F5` to `F12`,
`LShift`, `RCtrl`, `LAlt`, `Space`, `Enter`, `Tab`, `CapsLock`, `Grave`,
`Minus`, `Num0` to `Num9`, `Up`, `PageDown`, `Mouse1` to `Mouse5`,
`WheelUp`, `WheelDown` and so on; the keys sit where they do on any layout.
<kbd>F1</kbd> to <kbd>F3</kbd>, <kbd>F9</kbd> and the Windows keys are
Ravana's own. A key doing two things in one situation, a long press on a
wheel notch, or a menu left without <kbd>Enter</kbd> and <kbd>Esc</kbd> is
refused with the line it is on, before the game starts, and edits made while
playing apply within a second.

## Optional extras

Each download adds one option, and Ravana fetches it only when you ask,
straight from the company that makes it. None of the downloads is needed to
play at the console's own settings; the BCPack tables are, and they are
imported, never downloaded.

| Command | What you get | From | Size | Checked by |
|---|---|---|---|---|
| `ravana get dlss` | NVIDIA DLSS upscaling and frame generation, for RTX cards | NVIDIA's GitHub (Streamline v2.14.16) | ~67 MB | NVIDIA's signature on every file |
| `ravana get fsr` | AMD FSR 3.1 upscaling and frame generation, for any card | AMD's GitHub (FidelityFX SDK v2.4.0) | ~83 MB | Known SHA-256 hashes and AMD's signature |
| `ravana get d3d12` | Microsoft's newer Direct3D 12 runtime, only for older Windows builds | nuget.org (Agility SDK 1.614.1) | ~3 MB | Known SHA-256 hashes and Microsoft's signature |
| `ravana get bcpack <file>` | Microsoft's BCPack decoder tables: rANS models, rank tables, BC7 control words and per-format dictionaries | A file you already have; nothing is downloaded | 76 KB | Its known SHA-256 hash |

The game streams textures packed as BCPack, the console's lossless texture
packing, and Ravana unpacks them bit for bit as the console's hardware does,
with Microsoft's decoder tables. The tables are Microsoft's data, not part of
Ravana, so you import your own copy once; Ravana keeps it only when its
SHA-256 hash matches the one it knows. Until then those texture reads fail,
and the log says so once. `ravana doctor` tells you whether the tables are in
place.

```text
> ravana get bcpack D:\Files\bcpack-tables.bin
BCPack decoder tables, from D:\Files\bcpack-tables.bin:
  bcpack-tables.bin                                76 KB  SHA-256 checked
  in %LOCALAPPDATA%\Ravana\data
```

```text
> ravana get dlss
NVIDIA DLSS through Streamline v2.14.16, from NVIDIA's GitHub:
  sl.interposer.dll                                  612 KB  signed by NVIDIA
  …
  nvngx_dlss.dll                                   56.2 MB  signed by NVIDIA
  in %LOCALAPPDATA%\Ravana\data\redist\nvidia-streamline-v2.14.16
```

Downloads go into `%LOCALAPPDATA%\Ravana\data\redist`, the BCPack tables into
`data` itself. Each maker's licence is saved beside its files. A file that fails
a check is deleted, never used.

> [!NOTE]
> Generated frames from DLSS or FSR frame generation never count toward
> Ravana's 30 fps goal; the goal is 30 real frames. DLSS 5's neural rendering
> changes how the game's lighting looks, so it will be an opt-in toggle, never a
> default, once NVIDIA publishes it for developers.

## The in-game menu (planned)

| Key | Opens |
|---|---|
| <kbd>F1</kbd> | The settings menu: display, graphics, ray tracing, performance, controls, audio, saves |
| <kbd>F2</kbd> | *What limits my frame rate?* It names the bottleneck in plain words and the setting most likely to help |
| <kbd>F3</kbd> | A live stats panel: frame rate and lows, a frame-time graph, CPU and GPU time, video memory, RAM, streaming |

The menu will work with mouse, keyboard or controller. It has search, a
one-line description on every item, and changes apply as you make them; the
few that need a restart offer a single button. The **Saves** page lists the
game's saves with their dates and lets you back up, restore, import, export, or
start the game straight into a save.

## Your files and privacy

- **Your game folder is read-only to Ravana.** One safeguard refuses to create
  any of Ravana's folders inside it. Another sits underneath the game itself
  and refuses every write the game tries to make there, whichever way the path
  is spelled. Both hold with `ravana.exe` inside the game folder too: nothing
  is written beside it.
- **Offline.** Ravana never contacts online services, and neither can the
  game: its network calls fail as on a console with no connection, so its
  crash uploader never sends anything. The console services the game signs
  in and saves through are Ravana's own, so Windows' own game services, which
  would go online, are never loaded. The only network traffic is
  `ravana get`, when you run it.
- **Everything Ravana writes** lives in one folder, `%LOCALAPPDATA%\Ravana`:

  | Folder | What's in it | Safe to delete? |
  |---|---|---|
  | `cache` | Prepared program copy, translated shaders, pipeline cache, scratch space | Yes. It is rebuilt when needed |
  | `data` | Saves (`saves`), the game's own stored settings (`storage`), optional downloads (`redist`), the BCPack tables you imported | Only if you no longer want your saves |
  | `logs` | Run logs and crash reports | Yes |

- **To remove Ravana completely,** delete `ravana.exe` and that folder.

## FAQ

<details>
<summary><b>Do I need an Xbox?</b></summary>

You need your own dump of the game's Xbox Series version. Ravana does not
include game files and does not help obtain them.
</details>

<details>
<summary><b>Where are my saves?</b></summary>

In `%LOCALAPPDATA%\Ravana\data\saves`. Each save is one file that checks
itself for damage. A new save is written beside the old one and swapped in
only once it is complete, and the three versions before it are kept as
`.bak`, `.bak2` and `.bak3`. A crash or a power cut never costs you a save,
and a damaged file is read from its newest good version instead. The game's
own settings live in `data\storage`. Your game folder is never written to.
</details>

<details>
<summary><b>Will it run on AMD or Intel graphics?</b></summary>

Ravana is designed and tuned for NVIDIA RTX cards, and that is where it is
tested. Other Direct3D 12 cards that pass `ravana doctor` may work later; AMD
FSR is offered for them.
</details>

<details>
<summary><b>Will the game look the same as on the console?</b></summary>

That is the goal. Ravana runs the game's own rendering, including the
console's own upscaler, at the Series X settings, or the Series S settings if
you choose them. Anything that changes the look, such as DLSS or DLSS 5, is
your choice and is off by default.
</details>

<details>
<summary><b>What about ray tracing?</b></summary>

The game ray traces some of its lighting with its own shaders, and Ravana
runs them: the console's ray-tracing instructions are translated like the rest
of its code. Whether to keep ray tracing on, or switch to the game's own
non-ray-traced lighting where that can be done without visual glitches, will
be decided from side-by-side comparisons with the console.
</details>

<details>
<summary><b>Why doesn't Ravana use Microsoft's DirectStorage for PC?</b></summary>

The game speaks the console's DirectStorage, which differs from the PC version.
It uses compression formats the PC library cannot decode, and it writes into
console memory pages that the PC library knows nothing about. Ravana would
still have to translate, decode and place everything itself, so its own engine,
built on ordinary Windows file reads and using every core, is simpler and just
as safe.
</details>

<details>
<summary><b>Why is it a single file?</b></summary>

Ravana's runtime library, the part that sits inside the game's process, is
built into `ravana.exe`. It is written to the cache folder when the game
starts, so there is nothing else to keep track of.
</details>

<details>
<summary><b>Is this legal?</b></summary>

Ravana contains no code, data or artwork from the game, the console or its
platform, and it is not affiliated with any of their makers. You are
responsible for using your own legally obtained copy.
</details>

## Troubleshooting

When the game stops, Ravana says why in plain words and keeps the full log in
`%LOCALAPPDATA%\Ravana\logs`.

| Message | What it means | What to try |
|---|---|---|
| *the game checked something and gave up* | It stopped at a breakpoint, usually a failed assertion | Usually a missing feature in this early version. Keep the log for a report |
| *the game read memory that was not there* | An access violation | Same as above. The log names the last thing Ravana did |
| *a library the game needs was not found* | A Windows component is missing | Run `ravana doctor` |
| *no game found* | `ravana.exe` is not in your dump's folder, it wasn't started from there, and no folder is named | Put `ravana.exe` in the dump's folder (the one with `MicrosoftGame.Config`) and start it there, or pass `--game-dir`, or set `game_dir` in `ravana.toml` |
| *does not hold the game* | The folder you named has no `MicrosoftGame.Config`, lacks the program it names, or holds another title | Name the folder that holds the game's `MicrosoftGame.Config`; the message says which place named it |
| The game stops at the story's loading screen, and the panel says `no sound device` | Windows has no playback device, and the game's sound code waits for one for ever | Plug in or turn on any output in Windows' *Sound* settings (a virtual one will do), then start again |
| Every start builds pipelines again | The graphics driver keeps a limited cache and drops the oldest | In the NVIDIA Control Panel set *Shader Cache Size* to *Unlimited* (*Manage 3D settings*), then run `ravana warm` once |
| The picture tears | Your display runs at a rate that is not a multiple of 30 Hz and has a variable refresh range (the log says `vrr: on`), so each frame goes out the moment it is ready, but the graphics card is not using variable refresh on it | Set the display to 60 or 120 Hz (Windows' *Display* settings, *Advanced display*), which needs nothing else. Or, for a FreeSync display on an NVIDIA card, turn on G-SYNC Compatible in the NVIDIA Control Panel (*Display* > *Set up G-SYNC*: enable it for full screen and for the selected display). Or set `RAVANA_PRESENT=vsync` to wait for each refresh, which judders a little instead |

For a detailed log, set `RAVANA_LOG` before running. The extra lines go to
the log file, and the panel stays as it is:

```powershell
$env:RAVANA_LOG = "info,storage=debug,xmem=debug"
.\ravana.exe run
```

Every five seconds the log says what holds memory: the game's own memory,
the PC textures and the video memory blocks they sit in, upload memory and
command lists, beside the card's use against its budget. `memory=debug` adds
a walk over the process's memory that names its largest private allocations,
and what the process heap holds, which stops the game for a moment each time
it is read.

More switches help with graphics reports and test runs:

- `RAVANA_CAPTURE=150,300,900` saves the frames the game shows at those counts
  as PNG files beside the log, and logs a hash of each so two runs can be
  compared frame by frame. `RAVANA_CAPTURE_EVERY=30` keeps every 30th frame
  as well, and the log says when the screen first shows more than one colour.
- `RAVANA_DRED=1` makes the graphics card keep a record of its work, so that
  if the graphics device is ever lost the log says whether it hung or
  faulted, how far each list of work in flight had come, and the memory the
  card faulted on, if any.
- `RAVANA_GPU_TIMES=1` times every draw and dispatch on the graphics card,
  and the log names the programs the card's time goes to, the busiest first,
  with their milliseconds a frame, by the digest `ravana shaders --show`
  takes.
- `RAVANA_SAVES=<folder>` keeps the run's saves in that folder instead of your
  own, so a test run neither changes your progress nor depends on it.
- `RAVANA_PANEL_COPY=<file>` writes each frame of the run's panel to that
  file without colour, to follow a run from a script.
- `RAVANA_PRESS=A@12,A@20` presses the controller's A button 12 and 20 seconds
  after the game starts reading input, for runs nobody sits at; any button
  name works (A, B, X, Y, Menu, View, Up, Down, Left, Right, LB, RB, LS, RS),
  `LS-Up` or `RS-Down` (any direction) pushes a stick fully, `LT` and `RT`
  pull a trigger, and `+seconds` holds longer than the usual fifth of a
  second: `RS-Down@87+1.5`. Keys and the mouse go through your controls as
  if pressed: `key:Enter@46`, `mouse:Left@52` (`Right`, `Middle`, `X1`,
  `X2`), `wheel:Down*3@67` and `move:+300,0@46+0.5`, which moves the mouse
  300 counts right over half a second.
- `RAVANA_INPUT_TRACE=1` logs what the keys do: each change of situation and
  why, every change they make to the controller and how long the game took
  to read it, and the screens the game shows. `RAVANA_INPUT_TRACE=2` also
  logs the game's own menu inputs as they change. Keys are never logged by
  name.

And two for shader and streaming reports:

- `RAVANA_KEEP_PROGRAMS=1` keeps every program the game hands over that its
  shader archive lacks, under `%LOCALAPPDATA%\Ravana\cache\programs`, where
  `ravana shaders --show <digest>` finds it by the digest the log names.
- `RAVANA_STORAGE_RECORD=<file>` writes one line per BCPack read the game makes
  (its options, sizes and file), which `cargo test` replays against your dump
  when `RAVANA_GAME_DIR` is set too.

## Status

**Foundations**
- [x] PC and dump check (`ravana doctor`)
- [x] Double-click `ravana.exe` in the dump's folder to play: it finds the game itself
- [x] The game runs as its own process, at its console address, with Ravana's runtime inside it
- [x] Live panel while the game runs: frame pacing, memory, pipelines, streaming and news in plain words, then a summary of the run
- [x] Clear, coloured log with a start-up banner, in the window when run from a script
- [x] Live progress panel for long work: a bar, counts, speed and time left for every stage
- [x] Single-file build (`cargo xtask dist`)
- [x] Optional downloads with signature and hash checks (`ravana get`)

**Booting the game** *(done)*
- [x] Console memory manager: virtual memory, physical memory pages, page mapping, memory budget
- [x] Console drives `G:` and `T:`, with the game folder write-protected
- [x] Console DirectStorage: queues, priorities, zlib decompression, every core, writes straight into game memory
- [x] Input system: one controller that is your controllers, keyboard and mouse together
- [x] Graphics device: queues, command lists, fences, resources, root signatures and the frame clock, with memory taken from the game's own allocator as on the console
- [x] Network kept off: the game never reaches the internet, not even its crash uploader
- [x] Crash reports that name the game address and known causes
- [x] Console texture layouts: the GPU's tiling for every mode on both consoles, and the console's texture computer
- [x] The console processor's own instructions the PC's lacks: cache-line zeroing, and AMD's bit-field instructions, rewritten to run natively where the game runs them often
- [x] Console audio hardware: the audio co-processor, its Opus and XMA2 audio streams (XMA2 through Ravana's own decoder, with room for hundreds of voices on one efficiency core) and the effects processor
- [x] The game's own libraries, loaded and started by Ravana
- [x] Console game services, offline and all Ravana's own: task queues, one signed-in player, saves, local storage on drive `S:`, the game's installation and its parts, networking, display and narration
- [x] The game runs its frame loop at a steady 30 frames per second
- [x] The game keeps its pace beside other busy programs: it runs above normal priority, Windows never slows it while its window is behind another, and its short waits use 1 ms timers

**Graphics**
- [ ] **Console Direct3D 12 translated to PC Direct3D 12** ← next
  - [x] The game's graphics memory opened on the card where it lies, with a page directory shaders read through
  - [x] Texture views, buffer views and samplers written the way translated shaders read them
  - [x] The game's pipelines built from its own pipeline pack on background threads, without the game waiting
  - [x] Every pipeline built ahead of play (`ravana warm`, and on a first `ravana run`), in processes that run as the game's own program so the driver keeps them for it
  - [x] A draw never holds a frame longer than the rest of it for a pipeline still being built; passes over the whole screen wait up to 10 s and dispatches up to 3 s a frame, well under the game's own 30 s limit
  - [x] The game's command lists recorded and run on the card: its start screen is drawn, at 30 frames per second
  - [x] Textures the game places in its own memory without a resource, and pipelines it derives from others
  - [x] Textures reach the card on a copy queue of their own, read from the game's memory by workers of their own while the game runs on; a playing video's frames are copied by the card straight from where the game decodes them, found changed by a sample of each, and a texture streamed in a level at a time shows each level as it arrives
- [x] Every shader the game ships read and its console graphics code decoded, with nothing unknown (`ravana shaders`)
- [x] PC shader programs written entirely by Ravana (no Microsoft compiler needed), accepted by Direct3D 12 and run on the graphics card
- [ ] Shader recompiler: console GPU code to PC shaders (99.7 % of the game's programs so far)
- [x] True fullscreen presentation on the discrete GPU
  - [x] Borderless full screen on the game's display at its own resolution, <kbd>Alt</kbd>+<kbd>Enter</kbd> for a window
  - [x] Frames straight to the display from the discrete GPU, the route logged
  - [x] The game's output at the size the display takes (2160p, 1440p or 1080p), shown pixel for pixel, with its menus and HUD laid over it as the console's display does
  - [x] The game keeps its own pace while its window can't be seen: minimised, behind the lock screen or on a display that is off
  - [x] Every display named with its refresh range, frame times measured as presented and as shown

**Platform**
- [x] The console's texture packing, BCPack, unpacked bit for bit for every format the game uses, once you import its tables
- [ ] Sound from your speakers
- [x] Controllers through XInput, and the keyboard and mouse through the menus and the first screens, every key changeable in `ravana.toml`
- [ ] The keyboard and mouse in play checked in game, one-to-one mouse aim, prompts that show your keys, and a controls page in a menu
- [x] Saves, kept safe in Ravana's data folder (importing older saves is planned)
- [ ] The store's queries (licence and add-ons) and the console's dialogs

**Playable and polished**
- [ ] Every shader and pipeline prepared before first play
- [ ] Ray tracing decision and visual comparison with the console
- [ ] Steady 30 fps on the reference laptop
- [ ] In-game menu (<kbd>F1</kbd>), frame-rate advisor (<kbd>F2</kbd>) and stats (<kbd>F3</kbd>)

## Measured on the reference laptop

GeForce RTX 5070 Laptop GPU (8 GB, Resizable BAR on), Core i9-14900HX
(8 performance and 16 efficiency cores), 32 GB RAM, Windows 11.

`ravana doctor` confirms everything the design rests on: shader model 6.8, mesh
shaders, resource binding tier 3, enhanced barriers, Direct3D heaps opened over
existing memory, and video memory the processor can write directly.

How fast the graphics card reads each kind of memory, and how fast the
processor reaches it (`ravana-bench memory`):

| Memory | Graphics card reads | Processor writes | Processor reads |
|---|---|---|---|
| Video memory | 348 GB/s | n/a | n/a |
| Video memory written through Resizable BAR | 300 GB/s | 8.6 GB/s | too slow to use |
| System memory | 24 GB/s | 17 GB/s | 7 GB/s |
| System memory shared in place with the card | 7 to 11 GB/s | 3.5 GB/s | 7.5 GB/s |

What this means: anything the graphics card reads heavily belongs in video
memory, and data the processor writes every frame for the card can go straight
there through Resizable BAR. Copying back and forth between the two, which is
where other ports lose most of their frame time, is avoided by design.

The game's shaders: 25,889 unique programs, all shipped as native console GPU
code with no portable form, about 89 % of them written for 64-wide waves.
NVIDIA cards run 32-wide waves, so Ravana translates each program exactly,
running two console lanes on each PC lane where needed. `ravana shaders` reads
all of them from the game's 393 MB archive and decodes their 26,084 programs,
44 million instructions with not one unknown, in under a second on all cores.
Translation is complete: all 26,084 programs (compute, pixel, vertex, mesh
and geometry, with texture sampling and gathers at any level, image loads,
stores and atomics, the console's ray-tracing node tests, primitive-ordered
shading, for now without its per-pixel order, 16-bit and 64-bit maths in
every rounding mode and cross-lane operations) become PC programs, and every
one of them passes Microsoft's validator.

The game's pipelines: at boot it asks for about 71,000 of them through four
different calls, and draws with a few thousand. Ravana answers each call in
microseconds (32 µs at the 99th percentile). In the game's own process it
builds ahead only the pipelines earlier runs drew with, on four efficiency-core
threads plus one more for anything the game is about to draw with; the rest
are built the moment a draw first asks, from the driver's cache that
`ravana warm` fills in processes of their own. Building all 52,000 the game
asks for at its start inside its process held about 4 GB of RAM. Translations
are kept on disk for the next start, and pipelines the driver took 100 ms or
more to build go into a pipeline library in Ravana's cache, which the next start
loads at once even when the driver's own cache has let them go. The first build of a large compute
pipeline can take seconds, which is why `ravana warm` builds every pipeline
before first play. While the game plays, building ahead waits whenever it
would leave less than 2 GB of memory free to commit or less than 1 GB of RAM
free, counting 640 MB for each build running: in `ravana warm` 99 builds in 100
took under 500 MB, the largest 591 MB.

---

## For developers

### How it works

```mermaid
flowchart TD
    game["The game's own x86-64 code<br/>(runs directly on the CPU)"]
    rt["ravana-rt<br/>binds every import the game makes"]
    hle["ravana-hle<br/>memory · drives · DirectStorage · game services"]
    input["ravana-input<br/>controllers, keyboard and mouse as the console's pad"]
    audio["ravana-audio<br/>the console's audio hardware"]
    gpu["ravana-gpu<br/>console Direct3D 12 and texture layouts; PC translation next"]
    formats["ravana-formats<br/>the console GPU's texture tiling · BCPack"]
    shader["ravana-shader<br/>console GPU code to DXIL"]
    d3d["ravana-d3d<br/>PC Direct3D 12"]
    sys["ravana-sys<br/>Windows"]
    game --> rt
    rt --> hle
    rt --> input
    rt --> audio
    rt --> gpu
    gpu --> formats
    gpu --> shader
    gpu --> d3d
    hle --> sys
    d3d --> sys
```

`ravana run` prepares a copy of the game's executable:
- two small sections are added and the entry point is redirected through them;
- the image is pinned to its console base address;
- the copy's only import is Ravana's runtime library.

Windows loads that library first. The library then binds each of the game's
imports to one of three things:
- Ravana's own implementation;
- the PC's version of the function, where it behaves the same;
- a logged stand-in, where nothing exists yet.

Finally it runs the game's start-up code as normal.

<details>
<summary><b>Key design decisions</b></summary>

- **Memory by class.** The game marks every piece of graphics memory with what
  the graphics chip does with it. Ravana places each piece accordingly:
  - pieces the processor writes and the card only reads go into video memory
    the processor can write directly;
  - pieces the card writes stay on the card;
  - nothing is copied back unless the game actually reads it.
- **Pages by number.** Console physical memory pages are slices of Windows
  sections, so the game can show one page at many addresses. Streamed data is
  written straight into pages by number, without touching the game's address
  space.
- **Content-addressed descriptors.** Console resource descriptors are resolved
  on the graphics card from their contents, so copying them costs nothing.
- **Exact wave translation.** Console shaders keep their own control flow.
  A compute program runs each half of a 64-wide wave as a 32-wide PC wave of
  its own, even where the halves are tied together: they trade what they
  share through group memory, so every result is the console's (815 of the
  1,154 such programs). Each PC lane carries two console lanes instead where
  the halves would meet inside a loop, which is faster there, and where they
  cannot run apart.
  Work a program can never use, such as the empty upper half of a pixel
  wave, is folded away before the driver sees it.
- **No mid-game compiles.** Every pipeline the game can create is built ahead
  of time from the game's own pipeline cache.
</details>

### Repository layout

| Crate | Role | State |
|---|---|---|
| `apps/ravana` | The program: `run`, `doctor`, `get`, `paths`, `census`, `shaders` | Working |
| `crates/ravana-rt` | Runtime library inside the game's process | Working |
| `crates/ravana-hle` | Console system services and the game runtime's services | Working for the whole boot |
| `crates/ravana-input` | The console's input system: controllers through XInput, and the keyboard and mouse placed on the game's own actions, situation by situation | Working; one-to-one aim and prompts next |
| `crates/ravana-audio` | The console's audio hardware: co-processor, Opus and XMA2 decoding, effects | Decodes the game's audio; sound output next |
| `crates/ravana-gpu` | Console Direct3D 12: the game's memory on the card, views, textures, pipelines, presentation | Pipelines and textures made; command lists next |
| `crates/ravana-shader` | The console GPU's shaders: archives, containers, native programs, machine code decoder and disassembler; PC programs written as DXIL | Decodes every program; translates 99.7 % of them |
| `crates/ravana-formats` | The console GPU's texture tiling and formats, and BCPack unpacking | Done for textures |
| `crates/ravana-loader` | Prepares the game's executable | Done |
| `crates/ravana-pe` | Read-only PE32+ parsing | Done |
| `crates/ravana-sys` | Windows: memory, sections, files, HTTPS, signatures, processor | Growing |
| `crates/ravana-d3d` | PC Direct3D 12 foundations | Done for current needs |
| `crates/ravana-core` | Settings, write guard, errors, logging, live progress | Done |
| `crates/ravana-title` | What Ravana knows about the supported build: identity, manifest, package layout | Working |
| `apps/ravana-bench` | Measurements on the local machine | Working |
| `xtask` | Checks, CI gate and the single-file build | Working |

### Building and checking

```powershell
cargo build --release        # ravana.exe plus ravana_rt.dll, for development
cargo xtask dist             # the single-file ravana.exe
cargo xtask ci               # formatting, lints, tests, docs, licences, asset policy
cargo xtask install-hooks    # the same checks before every commit
```

### House rules

All of these are enforced by `cargo xtask ci`:

- Every module, type, field and function has a doc comment; there are no
  comments inside function bodies.
- `clippy` runs with `pedantic` and selected restriction lints, warnings as
  errors; no `unwrap`, `expect` or `panic!` outside tests.
- `unsafe` lives in small functions with documented safety rules, one
  operation per block.
- The repository holds only text written for Ravana. Nothing from the game,
  ever.

## Legal

Ravana contains no code, data or assets from the game, the console or its
platform, and it is not affiliated with or endorsed by the game's publisher,
Microsoft, NVIDIA or AMD. Optional downloads come directly from their makers
under their own licences, which are saved beside the files. Microsoft's BCPack
decoder tables are not part of Ravana either: you import your own copy.

The GPU tiling tables in `crates/ravana-formats` come from AMD's open-source
address library, under the MIT licence; its notice is kept in those files.

## License

[GPL-3.0-or-later](LICENSE).
