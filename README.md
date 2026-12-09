<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="crates/ravana-graphics/src/output/logo/logo.png">
  <img alt="Project Ravana" src=".github/logo-ink.png" width="520">
</picture>

<h3>Play your own Xbox Series copy of a supported game, natively on Windows.</h3>

No virtual machine and no streaming: one program, <code>ravana.exe</code>, runs the
game's own code on your PC.

<img alt="Windows 11, native" src="https://img.shields.io/badge/Windows%2011-native-0078D4?style=flat-square&logo=windows11&logoColor=white">
<img alt="Direct3D 12, shader model 6.6" src="https://img.shields.io/badge/Direct3D%2012-shader%20model%206.6-107C10?style=flat-square">
<img alt="NVIDIA RTX 40 and 50 series" src="https://img.shields.io/badge/NVIDIA%20RTX-40%20%C2%B7%2050%20series-76B900?style=flat-square&logo=nvidia&logoColor=white">
<img alt="AMD Radeon RX 6000, 7000 and 9000 series, in testing" src="https://img.shields.io/badge/AMD%20Radeon-RX%206000%20%C2%B7%207000%20%C2%B7%209000%20%C2%B7%20in%20testing-ED1C24?style=flat-square&logo=amd&logoColor=white">
<img alt="Works offline" src="https://img.shields.io/badge/works-offline-2EA043?style=flat-square">
<img alt="Licence GPL-3.0 or later" src="https://img.shields.io/badge/licence-GPL--3.0--or--later-A42E2B?style=flat-square">
<a href="https://github.com/iamsandakelum/ravana/releases"><img alt="Download the latest release" src="https://img.shields.io/badge/download-latest%20release-2EA043?style=flat-square"></a>

<sub><b>WORKS TODAY</b></sub><br>
<img alt="DLSS 4.5 Super Resolution and DLAA" src="https://img.shields.io/badge/DLSS%204.5-Super%20Resolution%20%C2%B7%20DLAA-2EA043?style=flat-square&logo=nvidia&logoColor=white">
<img alt="DLSS Frame Generation, 2x on RTX 40 and up to 6x on RTX 50" src="https://img.shields.io/badge/DLSS%20Frame%20Generation-2%C3%97%20to%206%C3%97-2EA043?style=flat-square&logo=nvidia&logoColor=white">
<img alt="NVIDIA Image Scaling" src="https://img.shields.io/badge/NVIDIA%20Image%20Scaling-sharpening-2EA043?style=flat-square&logo=nvidia&logoColor=white">
<img alt="DXR ray tracing on the RT cores" src="https://img.shields.io/badge/DXR%20ray%20tracing-RT%20cores-2EA043?style=flat-square&logo=nvidia&logoColor=white">
<img alt="DirectStorage with zlib and BCPack" src="https://img.shields.io/badge/DirectStorage-zlib%20%2B%20BCPack-2EA043?style=flat-square">
<img alt="Xbox controllers" src="https://img.shields.io/badge/Xbox%20controllers-supported-2EA043?style=flat-square&logo=xbox&logoColor=white">
<img alt="Keyboard and mouse, rebindable, with key prompts" src="https://img.shields.io/badge/keyboard%20%26%20mouse-rebindable%20%C2%B7%20key%20prompts-2EA043?style=flat-square">
<img alt="In-game overlay and menu on F1 to F4" src="https://img.shields.io/badge/in--game%20overlay-F1%20to%20F4-2EA043?style=flat-square">
<img alt="Launcher with settings and saves" src="https://img.shields.io/badge/launcher-settings%20%C2%B7%20saves-2EA043?style=flat-square">
<img alt="Output up to 2160p" src="https://img.shields.io/badge/resolution-up%20to%202160p-2EA043?style=flat-square">
<img alt="G-SYNC, FreeSync and Adaptive-Sync" src="https://img.shields.io/badge/variable%20refresh-G--SYNC%20%C2%B7%20FreeSync%20%C2%B7%20Adaptive--Sync-2EA043?style=flat-square">
<img alt="NVIDIA Aftermath crash dumps" src="https://img.shields.io/badge/NVIDIA%20Aftermath-crash%20dumps-2EA043?style=flat-square&logo=nvidia&logoColor=white">

<sub><b>ON THE WAY</b></sub><br>
<img alt="Native 30 fps, in progress" src="https://img.shields.io/badge/native%2030%20fps-in%20progress-D29922?style=flat-square">
<img alt="AMD FSR upscaling and frame generation, in testing" src="https://img.shields.io/badge/AMD%20FSR-in%20testing-ED1C24?style=flat-square&logo=amd&logoColor=white">
<img alt="AMD Radeon Anti-Lag 2, in testing" src="https://img.shields.io/badge/AMD%20Radeon%20Anti--Lag%202-in%20testing-ED1C24?style=flat-square&logo=amd&logoColor=white">
<img alt="AMD Ryzen X3D, fast-core threads on the cache die, in testing" src="https://img.shields.io/badge/Ryzen%20X3D-cache%20die%20threads%20%C2%B7%20in%20testing-ED1C24?style=flat-square&logo=amd&logoColor=white">
<img alt="NVIDIA Reflex, planned" src="https://img.shields.io/badge/NVIDIA%20Reflex-planned-6E7681?style=flat-square&logo=nvidia&logoColor=white">

<b><a href="#getting-started">Get started</a></b> ·
<a href="#what-you-need">What you need</a> ·
<a href="#controls">Controls</a> ·
<a href="#settings">Settings</a> ·
<a href="#faq">FAQ</a> ·
<a href="#troubleshooting">Troubleshooting</a> ·
<a href="#for-developers">For developers</a> ·
<a href="#forking">Forking</a>

</div>

<br>

> [!IMPORTANT]
> **Ravana is in early development: the story plays, but not smoothly yet.**
> Ravana's runtime is built to play the story at a steady 30 frames per second,
> with less memory and no stutter. Today it plays the story on the graphics
> card, upscaled by DLSS (AMD FSR is in testing), with DLSS Frame Generation on
> RTX cards, sound, and a controller or the keyboard and mouse. On the reference
> laptop (RTX 5070 Laptop GPU) it runs at about 12 to 17 frames per second;
> reaching 30 without frame generation is the main work now. Faults still being
> fixed. The badges above show what works today.

> [!WARNING]
> **Graphics card with 8 GB of memory or less? Use the Series S profile.** Pick
> Series S in the launch screen's console row, or set `console = "series-s"`
> under `[game]` in `ravana.toml` (`--console series-s` for one start).
>
> The Series X profile, the default, tells the game it runs on an Xbox Series X.
> The game then plans for the Series X's 13.5 GB of game memory, 10 GB of it the
> console's fast graphics memory, makes its picture at up to 2160p, and Ravana
> keeps 3 GB of the card for the game's render targets. It is meant for cards
> with 10 GB or more. On an 8 GB card, of which Windows grants one program about
> 7 GB, the game's textures and targets do not fit, so Windows moves memory
> between the card and the PC on every frame: the frame rate drops and textures
> arrive late.
>
> The Series S profile is the game as an Xbox Series S runs it: it plans for the
> Series S's 7.6 GB of game memory, makes its own 1080p picture on every display
> with the settings it uses on that console, and Ravana keeps 1.5 GB of the card
> for its render targets, so it fits an 8 GB card. The picture is softer than
> the Series X's.

> [!NOTE]
> Ravana contains no game files and never will. You need your own legally
> obtained copy. Ravana works offline and never writes into your game folder.

---

## What is Ravana?

The Xbox Series consoles and Windows PCs use the same kind of processor
(x86-64), so the game's own program code runs on your PC's processor almost
exactly as it is. Ravana changes only a few places in it, such as the
instructions that only AMD processors have. Everything *around* that code is
different on a PC:

| The console has | Ravana provides |
|---|---|
| Its own operating system services (memory, files, threads, users, saves) | The same services, written for Windows |
| One pool of memory that the processor and the graphics chip share | Memory placed where each kind of data runs fastest on a PC (in progress) |
| Its own version of Direct3D 12 | A translation to the PC's Direct3D 12 |
| Shader programs compiled for its AMD graphics chip | Those programs recompiled for your graphics card |
| Fast storage with hardware decompression | A storage engine that uses every core of your processor |
| Controllers only | Controllers, keyboard and mouse, with on-screen prompts that show your keys |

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
| **Stutter** | Shaders are compiled while you play, so the picture freezes for a moment, sometimes for seconds, when something new appears | Every shader is translated **before you play**, and **pipelines are built on background threads**, never on the game's own. Those your play waited for are built before your next start; a first start still builds them while you play |
| **Memory (RAM)** | 24 to 46 GB | Aims for **12 GB** |
| **Gaming laptops** | Run in a window, so the laptop keeps routing every frame through its slower built-in graphics | **Real fullscreen on the NVIDIA card**, so the laptop switches its display straight to it |
| **Processor** | A fixed 8 to 16 worker threads, with one thread doing most of the work | **Every core used:** frame work on performance cores, background work on efficiency cores |
| **Keyboard and mouse** | Mouse movement turned into a pretend thumbstick | **The mouse will aim the camera one-to-one**; for now it turns the camera through the game's stick. In menus the mouse clicks and scrolls, and on-screen prompts show *your* keys |
| **Settings** | Dozens to hundreds of hidden switches | One short settings file, and an in-game menu on <kbd>F4</kbd> |
| **Your game folder** | Some write their own files into it | **Never written to**, even when `ravana.exe` sits in it; two separate safeguards block it |
| **Going online** | Varies | **Never.** Ravana downloads something only when you ask: an optional extra from its maker, or the BCPack tables from Ravana's own GitHub release where `ravana.exe` carries none |

> [!NOTE]
> Ravana's column describes how Ravana is built. The story loads and plays on
> Ravana, but its frame rate is still short of 30, so that row is still a goal. Each goal rests
> on the [measurements](#measured-on-the-reference-laptop) taken so far.

## What you need

| | Minimum | Recommended | Tested on (ASUS ROG Strix G16) |
|---|---|---|---|
| **Windows** | Windows 11, 64-bit (build 22000 or newer) | Windows 11 with this month's updates | Windows 11 Pro 26H2, build 26300 |
| **Graphics card** | Direct3D 12 with shader model 6.6, mesh shaders and resource binding tier 3; 8 GB of video memory, with the Series S profile; on an NVIDIA card, driver 621.47 or newer; an AMD Radeon RX 6000 or newer runs in testing | NVIDIA GeForce RTX 40 or 50 series with 10 GB or more for the Series X profile, and a current Game Ready driver | NVIDIA GeForce RTX 5070 Laptop GPU, 8 GB, driver 621.47 |
| **Processor** | 64-bit with AVX2, FMA3, BMI2, F16C and MOVBE | 8 or more fast cores, like the console's 8 | Intel Core i9-14900HX: 8 performance and 16 efficiency cores |
| **Memory (RAM)** | 24 GB | 32 GB | 32 GB |
| **Page file** | Room for the game's commit, about 15 GB to the start screen; a system-managed page file gives this | System-managed, on an SSD | System-managed, 67.6 GiB commit limit |
| **Storage** | 209 GB for your dump, plus about 4 GB for Ravana's caches and room on the system drive for the graphics driver's shader cache | An NVMe SSD for both | NVMe SSD |
| **Display** | Any display the graphics card drives | A refresh rate that is a multiple of the frame rate (at 30: 60, 90, 120, 180, 240, 360 or 480 Hz), which needs nothing set; at other rates, variable refresh (G-SYNC, G-SYNC Compatible, FreeSync or Adaptive Sync) whose range reaches at least twice its lowest rate (such as 48 to 100 Hz), so each of the game's 30 frames a second can be shown twice | The laptop's own 2560x1600 display at 240 Hz: 8 refreshes a frame at 30, nothing to set |
| **Gaming laptops** | Plugged in | Plugged in, with a MUX switch or Advanced Optimus, so the NVIDIA card drives the display directly | Advanced Optimus: frames go straight to the display |
| **The game** | Your own dump of the supported Xbox Series build, version 1.0.2.1, with the BCPack tables in `%LOCALAPPDATA%\Ravana\data` | The same | Version 1.0.2.1, tables imported |

> [!IMPORTANT]
> On an NVIDIA card, use driver 621.47 or newer. Older drivers can fail to
> build some of the game's shaders: 617.14 stops on one of them. `ravana
> doctor` and the launch screen warn of an older driver.

<details>
<summary><b>Why these numbers</b></summary>

- **Memory.** The console gives the game 13.5 GB, and Windows needs its share
  beside it, so 16 GB machines run out. Ravana's target is 12 GB, and
  `ravana doctor` watches it. Windows also counts the card's memory in use,
  about 7 GB on an 8 GB card, in the game's commit, the commit size Task
  Manager shows, though it takes no RAM: it is room held to move that memory
  off the card. So the doctor wants the card's memory left in the commit
  beside the 12 GB.
- **Video memory.** Windows grants one program about 7 GB of an 8 GB card.
  Ravana keeps the game's copies on the card within that, and the rest in the
  PC's memory the card reads.
- **Graphics features.** Every one of them is used on every frame: the console's
  shader programs are recompiled for shader model 6.6, the game draws its world
  with mesh shaders, and the translated programs find their resources in
  directly indexed descriptor heaps. AMD Radeon RX 6000 cards and newer have
  them and run in testing; Intel cards with them should work, but are not
  tested.
- **Processor instructions.** The game's own code runs directly on your
  processor and uses AVX2 and its companions. On other processors, Ravana does
  the work of the few instructions only AMD processors have when the game
  reaches them, and rewrites the busy ones into ordinary code.
- **Storage.** The game streams its world from disk as you play. An NVMe SSD
  keeps that as quick as the console's own drive. Leave room on the system
  drive for the graphics driver's shader cache too: it keeps the pipelines
  Ravana builds, and that takes several GB.
- **Display.** At a multiple of the frame rate (at 30: 60, 90, 120, 180, 240,
  360 or 480 Hz) every frame shows for the same time, with nothing to set. At
  other rates (100, 144 or 165 Hz), turn on variable refresh: G-SYNC in the
  NVIDIA app (*System* > *Displays*), or in the NVIDIA Control Panel on
  drivers older than 610; FreeSync in AMD Software; Adaptive Sync over
  DisplayPort on Intel. An NVIDIA card runs a FreeSync display as G-SYNC
  Compatible over DisplayPort, or over HDMI on an RTX 30 or newer where the
  display has HDMI 2.1 variable refresh; FreeSync over HDMI works only with
  AMD cards. Thirty frames a second is below most displays' lowest variable
  rate, often 48 Hz, so each frame is shown twice or more, and the range should
  reach at least twice that lowest rate. Where none of this is possible, set
  the display to a multiple of the frame rate.
- **Monitors.** The launch screen's monitor row picks the monitor the game goes
  on, a laptop's own panel among them, and its resolution and refresh rate
  rows that monitor's modes; auto is Windows' main display at its desktop's
  mode. A monitor chosen is kept by who it is, never by the number Windows
  gives it, so it is found again after Windows numbers its displays anew or a
  laptop moves its panel to the other card. While it is not connected the game
  goes on the main display at its desktop's mode, and the choice waits for it.
- **Output size.** Like a Series X plugged into your display, the game makes
  its picture at the display's own size and shape, from 4:3 to 32:9, shown
  pixel for pixel, its sides rounded down to whole multiples of 8. A display
  taller than 2160 lines or with more pixels than 3840x2160 gets the largest
  picture of its shape within both, scaled up. A display narrower than 4:3,
  wider than 32:9 or under 720 lines gets 2160p, 1440p or 1080p, whichever it
  takes, with black bars. `output` in `ravana.toml` picks one size for every
  display: `2160p`, `1440p`, `1080p` or a size such as `3440x1440`. The launch
  screen's output row says what auto comes to on the monitor chosen, such as
  3440x1440, this display's own, and offers that monitor's sizes of its own
  shape from 1080 lines up beside 2160p, 1440p and 1080p, noting those shown
  with bars. Its start plan names the scene drawn for that size: DLSS's and
  FSR's at their share of each side, and the game's own upscaler's, no more
  pixels than the console's 2560x1440 on a larger picture
  ([`RAVANA_SCENE_CAP`](FLAGS.md#the-card-and-the-display)).
  [`RAVANA_OUTPUT_SHAPE=0`](FLAGS.md#folders-settings-and-the-game) keeps the
  console's 16:9 sizes with bars. With `--console series-s`, the game makes
  the Series S's own 1080p picture on every display, and `output` is not used.
- **HUD and menus.** On a picture wider or taller than 16:9 the game lays its
  radar, money and menus out to the picture's own edges. The launch screen's
  HUD and menus row, or `hud = "16:9"` in `ravana.toml`, keeps them in the
  middle at the console's 16:9 shape instead, never stretched, while the view
  still fills the whole picture.
- **Laptops.** On battery, laptops slow their processor and graphics card down.
  With a MUX switch set to the NVIDIA card, or Advanced Optimus, which moves
  the display to the NVIDIA card for games its driver recognises, plugged in
  and with no external display, the NVIDIA card drives the display itself,
  which is faster and smoother and lets G-SYNC work. `ravana doctor` and the
  launch screen say which card drives each display.

</details>

`ravana doctor` checks this table on your PC, apart from storage. Its report on
the PC above:

<details>
<summary><b>Sample <code>ravana doctor</code> report</b></summary>

```text
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.3.0-beta1 · doctor                          1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ windows     Windows 11 Pro 26H2 · build 26300.10075                        │
│ » processor   Intel(R) Core(TM) i9-14900HX · 16 performance and 16           │
│               efficiency threads · the game's busy threads stay on           │
│               performance cores                                              │
│ √ extensions  AVX2 · FMA3 · BMI2 · F16C · MOVBE                              │
│ » amd-only    CLZERO · MONITORX/MWAITX · RDPRU · SSE4a absent: Ravana        │
│               patches each once, where it first faults                       │
│ √ memory      ━━━━━━━━━━━━────────── 17.3 of 31.6 GiB in use · 14.3 GiB free │
│ √ commit      ━━━━━━━━━───────────── 28.4 of 67.6 GiB · 39.2 GiB left        │
│ √ power       on mains power                                                 │
│ √ sound       Speakers (Realtek(R) Audio)                                    │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ card        NVIDIA GeForce RTX 5070 Laptop GPU · 7.7 GiB · driver 621.47   │
│ » other card  Intel(R) UHD Graphics · 128.0 MiB · driver 32.0.101.7076       │
│ √ shaders     model 6.8 · the translated shaders need 6.6                    │
│ √ mesh        tier 1 · the world is drawn with mesh shaders                  │
│ √ binding     tier 3 · directly indexed descriptor heaps need it             │
│ » waves       32 lanes · programs written for 64 lanes are lowered           │
│ » budget      7.0 of 7.7 GiB granted to one program · Ravana keeps the game  │
│               within it                                                      │
│ » scheduling  not set: Windows' default for this driver applies              │
├──────────────────────────────────────────────────────────────────────────────┤
│ » display 1   NE160QDM-NZC (BOE0CFB@4&10a&0&UID1, built-in) · 2560x1600 @    │
│               240 Hz · native 2560x1600 · 42 modes · on the Intel(R) UHD     │
│               Graphics                                                       │
│ » path        another card drives it at the desktop: in Ravana's full        │
│               screen, Advanced Optimus hands it to the NVIDIA GeForce RTX    │
│               5070 Laptop GPU                                                │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ game        D:\Games\MyDump · the folder ravana.exe is in · only read,     │
│               never written                                                  │
│ √ manifest    the supported game · version 1.0.2.1                           │
│ √ build       Xbox Series retail (master) 1.0.2.1                            │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ home        %LOCALAPPDATA%\Ravana · caches, saves and logs go here         │
│ √ BCPack      tables imported and checked                                    │
├──────────────────────────────────────────────────────────────────────────────┤
│ 23 checks                               everything Ravana checks is in order │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯
```

</details>

## Getting started

### 1. Get `ravana.exe`

Download the newest `ravana.exe` from the
[Releases page](https://github.com/iamsandakelum/ravana/releases). It is the
whole program, built from this repository; each release lists its SHA-256, and
`certutil -hashfile ravana.exe SHA256` checks a download against it.

Or build it yourself in a few minutes:

```cmd
rem One-time setup: Git, Rust, and Visual Studio's C++ build tools
winget install Git.Git
winget install Rustlang.Rustup
winget install Microsoft.VisualStudio.2022.BuildTools --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended --passive"

rem Then, in a new Command Prompt so git and cargo are found, build the single-file program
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

```cmd
rem In the dump's folder
ravana doctor

rem Anywhere else
ravana --game-dir "D:\Games\MyDump" doctor
```

The commands here are for Command Prompt, in the folder that holds
`ravana.exe`, or anywhere once that folder is on your PATH.

`doctor` only reads. It reports:
- your Windows version, processor and memory;
- what your graphics card supports;
- each display with its id, its modes, the card driving it and whether
  frames go straight to it;
- which playback device the game's sound goes to;
- whether your dump is the supported build.

Anything that needs attention is marked.

### 3. The BCPack tables

The game's streamed textures are packed with Microsoft's BCPack, and Ravana
needs its decoder tables; without them faces, bodies and much of the world
draw black. The `ravana.exe` of each beta release carries them, and the first
start copies them into Ravana's data folder, with nothing to do or download:

```text
%LOCALAPPDATA%\Ravana\data\bcpack-tables.bin
```

`ravana get bcpack`, or <kbd>Enter</kbd> on the launch screen's get BCPack
row, copies them there too. A `ravana.exe` you build yourself carries them
only when that file is in your own data folder as you build it; without
them, the same command downloads them from Ravana's GitHub instead:

```cmd
ravana get bcpack
```

If you have your own copy, `ravana get bcpack <file>` checks it and copies it
there:

```cmd
ravana get bcpack D:\Files\bcpack-tables.bin
```

Ravana uses the file only when its size and SHA-256 match the ones it knows.
A start from a `ravana.exe` without the tables, while they are not in place,
is refused and says what to do; a start never downloads anything. [Optional
extras](#optional-extras) says what the file is. The launch screen's get
BCPack row and `doctor` show whether the tables are in place.

### 4. Run the game

> [!TIP]
> Graphics look corrupted, or textures are missing? Run `ravana warm` once. It
> builds every shader and pipeline the game draws with, so the game has them all
> from its first frame, and later starts go straight in.

Double-click `ravana.exe` in your dump's folder, or type `ravana` in a terminal
there. The launch screen shows your PC and game on top: graphics card, its
memory and driver, display, game folder, saves, backups, settings file and how
the last start went. The settings are on the left, each with what it comes to
on your PC; on the right is the setting you are on, every choice with what it
comes to, and what Enter will do, step by step. The arrows choose and change;
Enter starts the game with the settings shown, your last start's or the ones
chosen for your PC the first time: upscaling at auto takes DLSS Performance on
an NVIDIA RTX card with under 12 GB of its own memory and DLSS Balanced on one
with 12 GB or more, once DLSS's files are here, and where they are not, the
screen says so and D fetches them. Esc closes, G opens the game's own settings, S the
saves page and L the log page. Each change is saved to `ravana.toml` as
you make it. The game settings page lists every one of the game's own settings
Ravana can set, under the groups of [the tables below](#settings), each with
its value and `console` beside the one the game uses on a Series X; on the
right is every value it takes, and under both sides what the setting changes,
with when a change takes effect on the line below. A change there goes to
`[game]`, and R gives
the game back all its own values. Under the
settings, the row get BCPack comes first and says whether the BCPack tables
are imported and checked; the screen opens on it while they are not, and
Enter on it gets them as `ravana get bcpack` does, from inside `ravana.exe`
or else downloaded, and says whether they are ready or what to do. The rows get
DLSS, get FSR and get D3D12 then say whether each
[optional extra](#optional-extras) is here, and which release; get D3D12
reads not needed where Windows' own Direct3D 12 is as new as the Agility
runtime or newer. Enter on one that is not here fetches it, on the same panel
and with the same checks as `ravana get`, and the launch screen comes back
saying what was kept, or why nothing was:

```text
╭─────────────────────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.3.0-beta1 · ready to play                                  1.0.2.1 · Xbox Series X │
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU         display   2560x1600 · 240 Hz           │
├────────────────────────────────────────────────────┬────────────────────────────────────────┤
│   preset              performance                  │ upscaling              auto by default │
│ » upscaling         < auto > · DLSS Performance    │ ● auto                                 │
│   DLSS model          auto · M                     │   the game's own                       │
│   sharpening          auto · off · as the console  │   DLAA                       2560x1600 │
│   frame generation    off                          │   DLSS Quality               1696x1056 │
│   ray tracing         off · no rays                │   DLSS Balanced              1472x928  │
│   frame rate          30 a second · as the console │   DLSS Performance           1280x800  │
│   display             fullscreen                   │   DLSS Ultra Performance     853x533   │
│   monitor             NE160QDM-NZC                 │   AMD FSR Native AA          2560x1600 │
│   resolution          auto · 2560x1600             │   AMD FSR Quality            1696x1056 │
│   refresh rate        auto · 240 Hz                │   AMD FSR Balanced           1504x928  │
│   and 11 more                                      │   and 2 more                           │
├────────────────────────────────────────────────────┴────────────────────────────────────────┤
│ DLSS draws the scene smaller and NVIDIA's model rebuilds the detail at the output's size;   │
│ the game's own upscaler is the one the console uses.                                        │
│ Auto by default.                                                                            │
│                                                                                             │
├─────────────────────────────────────────────────────────────────────────────────────────────┤
│ Enter play · Esc quit · G game · S saves · L log · R reset         arrows choose and change │
├─────────────────────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                                     Made with ♥ in Sri Lanka │
╰─────────────────────────────────────────────────────────────────────────────────────────────╯
```

The frame is laid out by the window's size alone, so it stays still as you
move through the list: a larger window adds the rest of the facts on top, a
band under both sides for what the setting does and its default, then your
newest saves; the list scrolls around the setting you are on, the right side
shows what fits its height with a quiet "and N more" where it cuts, a lower
window drops the facts first, and below 94 columns the right side folds under
the list. `ravana run` starts the game at once:

```cmd
rem The launch screen
ravana

rem Straight into the game
ravana run

rem From anywhere else
ravana --game-dir "D:\Games\MyDump" run
```

Started by a double-click, its window stays open after an error or a crash,
with the reason, until you press a key. When you quit the game, the window
closes.

Ravana prepares a working copy of the game's program in its own cache folder.
Before the game starts, it translates the game's shaders and builds the
pipelines (its shaders, compiled by the driver for your graphics card) that
earlier play on this PC asked for, so the game does not wait for those again
while you play. After a new graphics driver it builds them again. A live panel
shows how far it is:

```text
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.3.0-beta1 · warming pipelines               1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47                 │
├──────────────────────────────────────────────────────────────────────────────┤
│ ● shaders     ━━━━━━━━━━━━────────── 14,207 of 26,503 translated · 202/s     │
│ √ book        ━━━━━━━━━━━━━━━━━━━━━━ 46.1 MiB read in 0.4 s                  │
│ ● pipelines   ━━━━━━━━━━╸─────────── 1,186 of 2,526 built · 6/s · 46%        │
├──────────────────────────────────────────────────────────────────────────────┤
│ translated 14,207 of 26,503 · 202 a second · about 1:00 left                 │
│ translators ■■■■■■■■■■■■■■■■■■■■■■■■□□□□□□□□  24 of 32 busy                  │
│ built 1,186 · queued 1,324 · refused 0 · set aside 0                         │
│ workers ■■■■■■■■■■■■■■■■  16 of 16 building · 13.9 GiB of commit left        │
├──────────────────────────────────────────────────────────────────────────────┤
│ 4:18 elapsed · about 3:51 left      Ctrl+C here stops; the next warm goes on │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯
```

Every shader the game ships is translated on every core, about two minutes on
this laptop, and again only when a new Ravana translates them differently;
the translations of the last three kept side by side, so going back to one of
them translates nothing. While it translates, the panel counts the shaders,
their pace and the time left, with a cell for each core translating, and once
it is done a line keeps the count and the pace.
Beside that the pipelines play asks for first are built, the ones the driver was
slowest with first: every compute pipeline the game ships, the graphics
pipelines play asks for on any PC, a new game's first minutes and the story
beyond them, and those earlier play asked for, each pipeline once, in one
count, with a cell for each worker building; the pipelines left out by choice,
as the resolves of traced rays are while ray tracing is off, are counted on a
line of their own rather than as refused. A first warm takes several minutes;
after that, pipelines the driver already holds come back in seconds. The game
builds the rest it draws with while it plays, holding a frame back for any one
pipeline at most once. If you close it, it picks up where it
stopped. Then the game starts, and the window becomes its panel:

```text
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.3.0-beta1 · start screen                    1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47                 │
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
│ √ 00:03  graphics device ready                                               │
│ √ 00:03  frames go straight to the display                                   │
│ √ 00:05  the game's first frame is on screen                                 │
│ √ 00:07  signed in, offline                                                  │
│                                                                              │
├──────────────────────────────────────────────────────────────────────────────┤
│ 0:24 elapsed · L shows the log         Ctrl+C here closes the game and saves │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯
```

The panel fills its window and is drawn again a few
times a second. The frames row traces the last 22 to 46 seconds, one mark a
second, as many as the window's width allows, as a line that stays flat while
frames come on time and rises where they came late (`┴`, `┸`) or stopped (`╂`),
beside the frame rate, the 1% low (the rate of the slowest frame in a hundred)
and the time a frame takes. Under it are the memory the game holds against the
PC's, the graphics card's memory against the budget Windows grants it and the
PC's commit against its limit, each marked `!` when it runs short; then
pipelines, streaming, and where frames and sound go. The feed tells in plain
words what happened and when. Nothing is printed above the panel: warnings and
errors are counted in its footer and every line goes to the log named at the
top. <kbd>L</kbd> switches to the log view, every line above a compact panel,
and back to the panel alone; `--verbose` starts in the log view.

When the game ends, the panel stays in a terminal as the run's summary: average
frame rate and 1% low, the peak of each memory row, and how it ended, in plain
words even after a crash. A window opened by a double-click keeps it only after
an error or a crash. Run from a script, or with `--plain`, Ravana prints the
log's lines in the window instead, under a banner.

The game opens full screen on its display, at the display's own resolution;
<kbd>Alt</kbd>+<kbd>Enter</kbd> puts it in a window and back. While the start
screen waits for you to press Enter, Ravana's logo is drawn above its prompts,
over the game's own picture; it is gone, with all its memory, the moment you
move on.

> [!TIP]
> Tired of typing `--game-dir`? Put `ravana.exe` in your dump's folder, or name
> the folder in a [settings file](#settings) once.

## Commands

| Command | What it does |
|---|---|
| `ravana run [--no-warm] [--verbose] [--plain]` | Starts the game with Ravana underneath, as `ravana` with no command does, with its live panel in the window and the full log saved to a file. First it translates the game's shaders and builds the pipelines earlier play asked for, on its panel, or in plain lines when its output goes to a file or another program; `--no-warm` starts at once and leaves them to be built while the game plays. Nothing is printed above the panel: <kbd>L</kbd> switches to the log view and back, `--verbose` starts in it, `--plain` prints the log's lines instead of the panel |
| `ravana warm [--all] [--jobs <n>] [--for <seconds>] [--most <n>] [--again]` | Translates every shader the game ships and builds ahead of play the pipelines earlier play asked for, from the book of pipelines the runtime keeps, with a live panel, and picks up where an earlier one stopped. `--all` builds every pipeline in the book instead. `--jobs` sets how many build at once. `--for` and `--most` stop it after a time or a number of pipelines, to warm a little at a time; `--again` builds every one again |
| `ravana doctor` | Checks your PC and your dump. Changes nothing |
| `ravana paths` | Shows where Ravana reads the game, where it keeps its own files, and which settings file it read |
| `ravana controls [--defaults]` | Prints the settings of `[controls]`, then every key of every situation and what it presses on the controller, with your changes from `[controls]` marked (`--defaults` leaves them out) |
| `ravana get dlss` · `fsr` · `d3d12` · `aftermath` | Downloads an [optional extra](#optional-extras) from its maker |
| `ravana get bcpack` | Puts the [BCPack decoder tables](#optional-extras) the game's streamed textures need in `%LOCALAPPDATA%\Ravana\data`: copied from inside `ravana.exe`, which carries them in beta releases, else downloaded from Ravana's GitHub |
| `ravana get bcpack <file>` | Checks your own copy of the tables by its SHA-256 and copies it into `%LOCALAPPDATA%\Ravana\data`. Nothing is downloaded |

Every command accepts these options:

| Option | Meaning |
|---|---|
| `--game-dir <folder>` | Your game dump. Not needed when `ravana.exe` is in it, or you start it from there |
| `--console series-x` or `series-s` | Which console to imitate. Series X is the default |
| `--home <folder>` | Where Ravana keeps its cache, saves and logs |
| `--config <file>` | A settings file other than `ravana.toml` |
| `--plain` | Prints lines instead of panels, as when run from a script |

## Settings

Put a `ravana.toml` next to `ravana.exe` (or in the folder you run it from, or
in `%LOCALAPPDATA%\Ravana`), or name one with `--config`. Ravana reads one
file, the first it finds in the folder you run it from, beside `ravana.exe`,
then in `%LOCALAPPDATA%\Ravana`, and `ravana paths` shows which one it read, or
where it looked. Its `[controls]` table is described under
[Changing keys](#changing-keys):

```toml
[paths]
game_dir = 'D:\Games\MyDump'      # your dump
# home = 'E:\RavanaData'          # optional: keep Ravana's files elsewhere

[game]
console = "series-x"              # or "series-s"
output = "auto"                   # or "2160p", "1440p", "1080p", "3440x1440"
hud = "wide"                      # or "16:9": the HUD and menus in the middle
display = "fullscreen"            # or "windowed"
monitor = "auto"                  # or a monitor as ravana doctor lists it
resolution = "auto"               # or one of its modes, such as "2560x1440"
refresh = "auto"                  # or whole hertz, such as 60
frame_rate = 30                   # or 40, 60, 90, 120, "unlimited"
motion_blur = "off"               # every key of the game's settings below
water_reflection_width = "1024"   # is taken here, each with one of its values

[graphics]
vram_limit = "auto"               # or the card memory to plan for, 6 to 24 (GB)
upscaling = "auto"                # or "game", "dlaa", "dlss-quality", ...
dlss_preset = "auto"              # DLSS's model: M on RTX 40 and 50, or "e" to "m"
sharpening = "auto"               # none, as the console; or 0.25 to 1: NIS on DLSS's picture
frame_generation = "off"          # "fsr-2x" anywhere; "dlss-2x" to "dlss-6x" by card
ray_tracing = "off"               # or "hardware": the RT cores; "software", slow
dark_areas = 0.8                  # light for places ray tracing would reach, 0 to 4

[overlay]
size = "medium"                   # or "small", "large": the in-game panels' text
```

Beside its own keys, `[game]` takes every one of the game's own settings in
the tables below, each set to one of its values, written as text or as a
number. A setting left out keeps the game's own value, which on a Series X is
the console's, given in the last column.

**Shadows**

| Key | What it changes on screen | Values | Series X |
|---|---|---|---|
| `sun_shadows` | Detail and reach of the shadows the sun casts | `low`, `medium`, `high`, `ultra` | `high` |
| `local_shadows` | Detail of the shadows lamps, headlights and other near lights cast | `low`, `medium`, `high`, `ultra` | `high` |
| `screen_sun_shadows` | Fine contact shadows of the sun, worked out from the picture itself | `0`, `1`, `2`, `3` | `0` |
| `see_through_shadows` | Shadows cast through glass, fences, leaves and other surfaces with gaps | `low`, `medium`, `high`, `ultra` | `medium` |
| `tinted_shadows` | Coloured shadows behind tinted glass and other see-through surfaces | `off`, `on` | `on` |
| `grass_shadows` | Shadows grass casts on the ground and on itself | `low`, `medium`, `high`, `ultra` | `medium` |
| `long_shadows` | Shadows that stretch further when the sun is low | `off`, `on` | `off` |
| `particle_shadows` | Shadows of smoke, dust and other particles | `off`, `on` | `on` |
| `soft_shadows` | How softly shadow edges fade away from what casts them | `low`, `medium`, `high`, `ultra` | `high` |
| `height_shadows` | Shadows hills and buildings cast far away, from the world's height map | `0`, `1`, `2`, `3` | `0` |

**Lighting**

| Key | What it changes on screen | Values | Series X |
|---|---|---|---|
| `gamma` | Brightness of the picture's middle tones; 15 is the game's own 2.4 | `0` to `30` | `15` |
| `lighting` | Quality of the world's lighting | `low`, `medium`, `high`, `ultra` | `medium` |
| `volumetrics` | Quality of fog, haze and the shafts of light through them; max, one past ultra, is the game's own | `low`, `medium`, `high`, `ultra`, `max` | `max` |
| `thin_surfaces` | Light that shines through leaves, cloth and other thin surfaces | `low`, `medium`, `high`, `ultra` | `high` |
| `volumetric_lighting` | How finely lights colour fog and haze | `low`, `medium`, `high`, `ultra` | `medium` |
| `volumetric_full` | Fog and light shafts worked out at full resolution instead of a capped one | `off`, `on` | `off` |
| `time_of_day` | Quality of the sky, the sun and the light that changes through the day | `low`, `medium`, `high`, `ultra` | `medium` |

**Reflections**

| Key | What it changes on screen | Values | Series X |
|---|---|---|---|
| `mirrors` | Detail of what mirrors show | `low`, `medium`, `high`, `ultra` | `high` |
| `screen_samples` | Rays a pixel for the reflections and shading worked out from the picture | `1`, `2`, `4`, `8` | `2` |

**Water**

| Key | What it changes on screen | Values | Series X |
|---|---|---|---|
| `water` | Quality of the water's surface; max, one past ultra, is the game's own | `low`, `medium`, `high`, `ultra`, `max` | `max` |
| `water_lighting` | How finely light falls on and under water | `low`, `medium`, `high`, `ultra` | `high` |
| `water_reflection_width` | Width of the picture water reflects | `256`, `512`, `1024`, `2048` | `512` |
| `water_reflection_height` | Height of the picture water reflects | `128`, `256`, `512`, `1024` | `256` |
| `water_screen_reflection` | Sharper reflections in water of what the picture shows | `off`, `on` | `on` |
| `water_simulation` | Detail of the waves and wakes the water works out | `low`, `medium`, `high`, `ultra` | `high` |
| `water_waves` | Detail of the small waves on the water's surface | `low`, `medium`, `high`, `ultra` | `high` |
| `water_tessellation` | How finely the water's surface near the camera is shaped | `low`, `medium`, `high`, `ultra` | `low` |

**Textures**

| Key | What it changes on screen | Values | Series X |
|---|---|---|---|
| `decoration_shift` | Halvings of the size of decoration textures; 0 is full size | `0`, `1`, `2`, `3` | `0` |
| `texture_upgrades` | Textures that may sharpen in one frame; more brings detail in sooner | `1`, `2`, `5`, `10`, `20`, `40` | `5` |
| `texture_streaming` | How eagerly detailed textures are loaded as the camera moves | `low`, `medium`, `high`, `ultra` | `medium` |
| `vehicle_textures` | Highest texture quality of vehicles | `low`, `medium`, `high`, `ultra` | `ultra` |
| `weapon_textures` | Highest texture quality of weapons | `low`, `medium`, `high`, `ultra` | `medium` |
| `level_bias` | Below 0 textures look sharper, above 0 softer | `-2`, `-1`, `-0.5`, `0`, `0.5`, `1` | `0` |

**Detail distances**

| Key | What it changes on screen | Values | Series X |
|---|---|---|---|
| `grass_distance` | How far away grass is still drawn in detail | `0.25`, `0.5`, `0.75`, `1`, `1.5`, `2`, `4` | `1` |
| `object_distance` | How far away objects keep their detailed models | `0.25`, `0.5`, `0.75`, `1`, `1.5`, `2`, `4` | `1` |
| `texture_distance` | How far away every texture keeps its detail | `0.25`, `0.5`, `0.75`, `1`, `1.5`, `2`, `4` | `1` |
| `texture_distance_fine` | How far away the finest materials keep their texture detail | `0.0625`, `0.125`, `0.1875`, `0.25`, `0.375`, `0.5`, `1` | `0.25` |
| `texture_distance_middle` | How far away middle materials keep their texture detail | `0.125`, `0.25`, `0.375`, `0.5`, `0.75`, `1`, `2` | `0.5` |
| `texture_distance_coarse` | How far away coarse materials keep their texture detail | `0.25`, `0.5`, `0.75`, `1`, `1.5`, `2`, `4` | `1` |
| `texture_distance_buildings` | How far away buildings keep their texture detail | `0.25`, `0.5`, `0.75`, `1`, `1.5`, `2`, `4` | `1` |
| `texture_distance_objects` | How far away objects keep their texture detail | `0.25`, `0.5`, `0.75`, `1`, `1.5`, `2`, `4` | `1` |
| `texture_distance_detailed` | How far away detailed models keep their texture detail | `0.25`, `0.5`, `0.75`, `1`, `1.5`, `2`, `4` | `1` |
| `texture_distance_lone` | How far away detailed models with no coarser model keep their texture detail | `0.25`, `0.5`, `0.75`, `1`, `1.5`, `2`, `4` | `1` |
| `texture_distance_distant` | How far away the coarser models of distant scenery keep their texture detail | `0.5`, `1`, `1.5`, `2`, `3`, `4`, `8` | `2` |
| `texture_distance_far1` | How far away the nearest far scenery keeps its texture detail | `1`, `2`, `3`, `4`, `6`, `8`, `16` | `4` |
| `texture_distance_far2` | How far away the second level of far scenery keeps its texture detail | `2`, `4`, `6`, `8`, `12`, `16`, `32` | `8` |
| `texture_distance_far3` | How far away the third level of far scenery keeps its texture detail | `4`, `8`, `12`, `16`, `24`, `32`, `64` | `16` |
| `texture_distance_far4` | How far away the farthest scenery keeps its texture detail | `8`, `16`, `24`, `32`, `48`, `64`, `128` | `32` |
| `small_cull` | Size below which small distant objects are not drawn | `0`, `0.5`, `1`, `2`, `4` | `1` |
| `trees` | Quality of trees and bushes | `low`, `medium`, `high`, `ultra` | `medium` |
| `tree_tessellation` | Finer shapes of trees near the camera | `off`, `on` | `off` |
| `stand_ins` | Quality of the flat stand-ins drawn for far objects | `low`, `medium`, `high`, `ultra` | `medium` |
| `vehicle_bias` | Below 0 vehicles keep detailed models further away, above 0 they lose them sooner | `-1`, `-0.5`, `0`, `0.5`, `1` | `0` |
| `detailed_vehicles` | Vehicles shown in full detail at once | `0`, `1`, `2`, `3`, `4`, `6`, `8` | `2` |

**Effects**

| Key | What it changes on screen | Values | Series X |
|---|---|---|---|
| `particles` | Quality of smoke, sparks, dust and other particles | `low`, `medium`, `high`, `ultra` | `medium` |
| `tessellation` | How finely surfaces near the camera are shaped | `low`, `medium`, `high`, `ultra` | `high` |
| `damage_models` | Dents and breakage on vehicles and objects | `off`, `on` | `on` |
| `decals` | Quality of marks, dirt and damage drawn onto surfaces | `low`, `medium`, `high`, `ultra` | `high` |
| `deep_surfaces` | Detail of snow, mud and sand that wheels and feet press into | `low`, `medium`, `high`, `ultra` | `high` |
| `lens_flare_shift` | Halvings of the screen lens flares are drawn at; more is softer | `0` to `4` | `2` |
| `motion_blur` | Blur of what moves fast across the picture | `off`, `on` | `on` |
| `motion_blur_limit` | Longest streak motion blur draws | `4`, `8`, `12`, `16`, `24`, `32` | `16` |
| `motion_blur_scale` | Strength of motion blur; 1 is the game's own | `0.25`, `0.5`, `0.75`, `1`, `1.5`, `2` | `1` |
| `parallax` | Depth of bumpy surfaces such as brick and cobbles | `low`, `medium`, `high`, `ultra` | `medium` |
| `variable_rate` | Shades parts of the picture at lower rates where detail goes unseen | `off`, `on` | `off` |

**Hair and fur**

| Key | What it changes on screen | Values | Series X |
|---|---|---|---|
| `fur` | Quality of animals' fur | `low`, `medium`, `high`, `ultra` | `medium` |
| `hair_memory` | Card memory hair may take; more keeps more hair in full detail | `low`, `medium`, `high`, `ultra` | `high` |
| `hair_simulation` | How finely hair moves and settles | `low`, `medium`, `high`, `ultra` | `high` |

**People**

| Key | What it changes on screen | Values | Series X |
|---|---|---|---|
| `subsurface` | How light spreads under skin and other soft surfaces | `low`, `medium`, `high`, `ultra` | `medium` |
| `people_textures` | Highest texture quality of people | `low`, `medium`, `high`, `ultra` | `ultra` |
| `prop_textures` | Highest texture quality of the hats, glasses and other props people wear | `low`, `medium`, `high`, `ultra` | `ultra` |

**Other**

| Key | What it changes on screen | Values | Series X |
|---|---|---|---|
| `temporal_aa` | Smoothing of edges over frames; 0 turns it off | `0`, `1`, `2` | `2` |
| `async_compute` | Lets the game run work on the card's second queue beside its drawing | `off`, `on` | `on` |
| `render_scale` | Part of the output size the game draws its scene at before scaling it up | `1/1`, `1/2`, `2/3`, `3/4`, `4/5`, `5/6`, `7/8`, `9/10`, `11/12`, `14/15`, `29/30` | `1/1` |
| `transfer_queues` | Lets the game move data on the card's copy queues | `off`, `on` | `on` |
| `map_multisampling` | Smoothed edges on the map | `off`, `on` | `off` |

`[graphics]` takes Ravana's own settings for the picture:

| Graphics setting | What it does |
|---|---|
| `vram_limit` | How much of the card's memory Ravana plans for. `auto` takes what Windows reports for your card. Set it lower if other programs need the card too |
| `upscaling` | How the picture is brought to the output's size. `auto`, the default, takes DLSS on an NVIDIA RTX card once DLSS's files are here (`ravana get dlss`, or D on the launch screen): Performance on a card with under 12 GB of its own memory, as cards are sold, the line from which `texture_detail` keeps every texture whole, and Balanced on one with 12 GB or more or whose memory is not known; the game's own upscaler otherwise; the launch screen and the in-game menu say which and why; `game`, `dlaa`, `dlss-quality`, `dlss-balanced`, `dlss-performance` and `dlss-ultra-performance` choose one, and so do `fsr-native`, `fsr-quality`, `fsr-balanced`, `fsr-performance` and `fsr-ultra-performance`, AMD FSR from `ravana get fsr`'s files, on any card; a choice saved wins. A change takes hold at the next start |
| `dlss_preset` | The model DLSS rebuilds the picture with, one of NVIDIA's presets. `auto`, the default, takes M, the second-generation transformer and the sharpest, on RTX 40 and 50 cards, where it runs cheaply, and leaves DLSS its own choice on RTX 20 and 30, where M costs far more; `default` is DLSS's own, and `e`, `f`, `j`, `k`, `l` and `m` name a preset. A preset saved wins on every card. A change takes hold at the next start |
| `sharpening` | How much NVIDIA Image Scaling (NIS) sharpens the picture DLSS makes, the step the console's upscaler leaves out. `auto`, the default, leaves it out too, whatever the upscaling, and so does `off`; a strength from 0.25 to 1 is kept as saved and sharpens whenever the upscaling that runs is DLSS in any mode, DLAA too. Higher brings out more detail and can ring at hard edges and make thin, far detail such as railings and leaves flicker. The launch screen reads what `auto` comes to, and in the in-game menu a change takes hold at once while DLSS runs |
| `frame_generation` | Frames shown between the game's own; `off`, the default, on every card. DLSS's follow the card: `dlss-2x` on RTX 40, and `dlss-2x` to `dlss-6x` on RTX 50 (Multi Frame Generation; `dlss-dynamic`, DLSS choosing, is listed there but not in this build yet), while RTX 20 and 30 cards, other cards and an RTX card whose series its name does not tell make none. A choice saved that the card cannot make is held to what it makes, and read so: DLSS 4x on an RTX 40 reads `2x on this card` and runs two. `fsr-2x`, AMD FSR's, shows two on any card, made from the depth and motion vectors of a DLSS or FSR upscaling, so not beside the game's own upscaler, and presented by AMD's own swap chain. Each needs its files, `ravana get dlss` or `ravana get fsr`, and the runtime still holds DLSS's to what the card answers |
| `ray_tracing` | How the game's traced light, reflections and shadows are made. `off`, the default, lights the world without rays and fills dark areas in (`dark_areas` below); `software` runs the game's own rays on the shader cores, the console's picture but slow; `hardware` traces the game's light, shadows and reflections on the card's RT cores through DXR, against structures Ravana builds on the card. The first start with `hardware` builds about 7,400 pipelines before play, against about 2,900 with ray tracing off, so it takes a while; later starts build only what is new. A change takes hold at the next start |
| `texture_detail` | How much of each streamed texture the card holds. `auto`, the default, keeps every level on a card with 12 GB of its own or more, and on a smaller one asks for a level fewer of every streamed texture while the card's memory runs short, keeping it only if that frees memory, and a second while it is past its budget once the first did, giving them back as room returns, so a big scene stays on the card rather than slowing to a crawl; `on-demand` does that on any card, and `all` always keeps every level the game asks for |
| `dark_areas` | How much light shaded places get where the game's traced light would reach them: while Ravana builds no ray-tracing structures the game's rays find nothing, and Ravana fills that light in from an estimate it works out from the light around them each frame. 0.8 unless set, up to 4; lower is darker, and at 0 they keep the game's own light, which leaves black or blocky patches indoors. Not used with `ray_tracing = "hardware"`: Ravana builds the structures then, and the game's own traced light reaches those places |

Unknown keys are refused with a clear message rather than silently ignored.
A key in `[game]` that names none of the game's settings, or a value its
setting does not take, is refused by the launch screen, and one written by hand
is named in the game's log and left out.
When the same setting is given in more than one place, the most specific
place wins:

| Setting | Command line | Environment variable | `ravana.toml` |
|---|---|---|---|
| Game folder | `--game-dir` | [`RAVANA_GAME_DIR`](FLAGS.md#folders-settings-and-the-game) | `[paths] game_dir`, if neither the folder `ravana.exe` is in nor the current folder holds the game |
| Ravana's folder | `--home` | [`RAVANA_HOME`](FLAGS.md#folders-settings-and-the-game) | `[paths] home` |
| Console | `--console` | [`RAVANA_CONSOLE`](FLAGS.md#folders-settings-and-the-game) | `[game] console` |
| Output size | | [`RAVANA_OUTPUT`](FLAGS.md#folders-settings-and-the-game) | `[game] output` |
| HUD and menus at 16:9 | | [`RAVANA_HUD_SHAPE=0`](FLAGS.md#the-card-and-the-display) | `[game] hud = "16:9"` |
| Monitor | | [`RAVANA_MONITOR`](FLAGS.md#the-window-and-the-picture) | `[game] monitor` |
| Resolution | | [`RAVANA_RESOLUTION`](FLAGS.md#the-window-and-the-picture) | `[game] resolution` |
| Refresh rate | | [`RAVANA_REFRESH`](FLAGS.md#the-window-and-the-picture) | `[game] refresh` |
| Card memory to plan for | | [`RAVANA_VRAM_BUDGET_MB`](FLAGS.md#the-window-and-the-picture), in MB (6144 for 6 GB) | `[graphics] vram_limit`, in GB |
| Light in dark areas | | [`RAVANA_AMBIENT`](FLAGS.md#light) | `[graphics] dark_areas` |
| Sharpening of DLSS's picture | | [`RAVANA_SHARPENING`](FLAGS.md#the-window-and-the-picture), 0 to 1 | `[graphics] sharpening` |
| In-game panels' size | | [`RAVANA_OVERLAY_SIZE`](FLAGS.md#the-card-and-the-display) | `[overlay] size` |
| Settings file | `--config` | [`RAVANA_CONFIG`](FLAGS.md#folders-settings-and-the-game) | |
| Log detail, when a bug report asks for it | | [`RAVANA_LOG`](FLAGS.md#logs) | |
| Start in a window | | [`RAVANA_WINDOWED=1`](FLAGS.md#the-window-and-the-picture) | `[game] display = "windowed"` |
| The game's own settings | | [`RAVANA_GAME_SETTINGS`](FLAGS.md#the-window-and-the-picture), `key=value` pairs | `[game]`, a key each |
| No Ravana logo on the start screen | | [`RAVANA_LOGO=0`](FLAGS.md#the-window-and-the-picture) | |

After `--game-dir` and [`RAVANA_GAME_DIR`](FLAGS.md#folders-settings-and-the-game), the game folder is looked for in the
folder `ravana.exe` is in, then in the current folder, and only then taken from
`ravana.toml`. Those two count only when they hold the game's
`MicrosoftGame.Config` and the program it names. A folder you name that doesn't
hold the game is an error, never passed over. `ravana paths`, `ravana doctor`,
the run's banner and its log all say where the folder came from.

The other environment variables Ravana reads are its [switches](FLAGS.md).

## Switches

A switch is an environment variable that changes one thing Ravana, or the game
under it, does. The defaults are right for play, and switches are for testing
and troubleshooting. Every switch, the values it takes, its default and what it
does is in [FLAGS.md](FLAGS.md), grouped by what it touches:

- [The launcher and the runtime](FLAGS.md#the-launcher-and-the-runtime)
- [The runtime](FLAGS.md#the-runtime)
- [The shader translator](FLAGS.md#the-shader-translator)
- [Set by Ravana itself](FLAGS.md#set-by-ravana-itself)

Set one in the Command Prompt you start Ravana from, and the `ravana run` that
follows there takes it:

```cmd
set RAVANA_LOGO=0
ravana run
```

A switch lasts until that Command Prompt is closed, and one you set wins over
the setting in `ravana.toml` that does the same thing.

## Controls

Xbox controllers work as on the console: the game sees one controller,
always connected, made of every Xbox controller on the PC (up to four, and any
pad that works as one) and the keyboard and mouse, all at once. Use whichever
is in your hands; both work at any moment. The game's vibration reaches every
connected controller.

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
included. Hints follow the same actions: each names the key the tables
below give the game's own action it is for (getting into a car shows
<kbd>F</kbd>, the handbrake <kbd>Space</kbd>), and a hint the game gives no
action for, or one of an action of another situation than yours, names the
key of its button where you are.

| | Works today | Still to come |
|---|---|---|
| Menus and the first screens | Keys (<kbd>Enter</kbd> accepts, <kbd>Esc</kbd> goes back, the arrows move), a left click to accept, a right click to go back, the wheel to scroll | A pointer that hovers over items: the game's menus read none, so the full map's own pointer comes first |
| Playing | Every key below, each placed on the game's own pad layout and tested against it | The mouse turning the camera one to one: on by default, [`RAVANA_MOUSE_CAMERA=0`](FLAGS.md#input) turns it through the right stick instead |
| Prompts | Every hint drawn as *your* key in the game's own icon style while you use the keyboard and mouse, and the game's controller buttons while you use a controller, switching on screen the moment you pick up the other: the letter or word on the cap, the signs a keyboard prints (↵ Enter, ⇧ Shift, ⟵ Backspace, ↹ Tab, ⇪ Caps Lock, the arrows), the mouse with its button or wheel filled. Checked in menus and in play | |
| Changing keys | `[controls]` in `ravana.toml`, applied while you play | A controls page in Ravana's <kbd>F4</kbd> menu; one in the game's own settings menu is being looked into |

Keys count only while the game's window is in front, and Ravana never keeps
or logs what you type anywhere else.

#### Default keys

| On foot | | Driving a car, boat or motorbike | |
|---|---|---|---|
| Move | <kbd>W</kbd> <kbd>A</kbd> <kbd>S</kbd> <kbd>D</kbd> | Accelerate · brake and reverse | <kbd>W</kbd> · <kbd>S</kbd> |
| Sprint · jump · crouch | <kbd>Shift</kbd> · <kbd>Space</kbd> · <kbd>Ctrl</kbd> | Steer · lean | <kbd>A</kbd> <kbd>D</kbd> · <kbd>Shift</kbd> <kbd>Ctrl</kbd> |
| Enter a vehicle, interact | <kbd>F</kbd> or <kbd>E</kbd> | Handbrake · get out | <kbd>Space</kbd> · <kbd>F</kbd> |
| Take cover · melee | <kbd>Q</kbd> · <kbd>R</kbd> | Horn · headlights | <kbd>E</kbd> · <kbd>H</kbd> (hold <kbd>X</kbd> to duck) |
| Fire · aim | Left mouse · right mouse | Vehicle menu (hold) | <kbd>Q</kbd> |
| Holster (tap) · weapon wheel (hold) | <kbd>Tab</kbd> | Fire from the vehicle | Left mouse |
| Look behind · camera view | <kbd>C</kbd> · <kbd>V</kbd> | Indicators | <kbd>←</kbd> <kbd>→</kbd> |
| Phone · radar · detonate | Middle mouse or <kbd>↑</kbd> · <kbd>Z</kbd> · <kbd>G</kbd> | **Riding a bicycle** |  |
| Character wheel (hold) | <kbd>Left Alt</kbd> | Pedal · rear brake · front brake | <kbd>W</kbd> · <kbd>S</kbd> · <kbd>Q</kbd> |
| Rest | <kbd>X</kbd> | Hop · get off · bell | <kbd>Space</kbd> · <kbd>F</kbd> · <kbd>E</kbd> |
| Pause · map | <kbd>Esc</kbd> or <kbd>P</kbd> · <kbd>M</kbd> |  |  |
| D-pad | Arrow keys |  |  |

| Flying | | Menus | |
|---|---|---|---|
| Throttle up · down | <kbd>W</kbd> · <kbd>S</kbd> | Accept · back | <kbd>Enter</kbd> or left click · <kbd>Esc</kbd>, <kbd>Backspace</kbd> or right click |
| Turn left · right | <kbd>A</kbd> · <kbd>D</kbd> | Options | <kbd>Space</kbd> · <kbd>Tab</kbd> |
| Pitch · roll | <kbd>Num8</kbd> <kbd>Num5</kbd> · <kbd>Num4</kbd> <kbd>Num6</kbd> (or <kbd>I</kbd> <kbd>K</kbd> · <kbd>J</kbd> <kbd>L</kbd>) | Tabs · pages | <kbd>Q</kbd> <kbd>E</kbd> · <kbd>Page Down</kbd> <kbd>Page Up</kbd> |
| Fire · landing gear | Left mouse or <kbd>Space</kbd> · <kbd>G</kbd> | Move | Arrow keys or <kbd>W</kbd> <kbd>A</kbd> <kbd>S</kbd> <kbd>D</kbd> |
|  |  | Scroll | The wheel (sideways with <kbd>Shift</kbd>) |

Aiming has keys of its own (<kbd>G</kbd> throws, the wheel zooms a scope)
that take over once Ravana reads when the game aims; until then aiming uses
the keys above, with <kbd>Q</kbd> always a quick tap so it never throws.
Swimming and under a parachute the same keys press the same buttons:
<kbd>Shift</kbd> swims fast and opens the parachute. <kbd>Left Alt</kbd> never opens
the character wheel as part of <kbd>Alt</kbd>+<kbd>Tab</kbd> or <kbd>Alt</kbd>+<kbd>Enter</kbd>, and the arrow
keys tap or hold the d-pad as the controller does.

On the weapon and radio wheels the mouse points at a slot and the mouse
wheel steps through its items. `ravana controls` prints every key of every
situation, what it presses, and which of them your `[controls]` changed.

#### The mouse

While you play and in menus the pointer is hidden and kept in the game's
window, so a click never lands on the desktop. It is let go whenever the
window is behind another, moved, sized or minimised, or stops answering, and
on screens the game pauses for that Ravana does not know as menus.
<kbd>F9</kbd> lets it go and takes it back; clicking in the window takes it
back too, and that click does not reach the game.

In play the mouse turns the camera through the right stick, pushed as far as
the mouse's speed over each frame the game draws asks: a flick turns the
camera at the game's full stick speed, a slow sweep slowly, and no motion is
lost between frames, however low the frame rate. The camera turns no faster
than the game's full stick turns it. `sensitivity` sets how far a speed
pushes the stick (all the way at 600 counts a second at the default 4),
`aiming` and `vehicles` multiply it while you aim and in any seat of a
vehicle, and `invert_y` swaps up and down.

With [`RAVANA_MOUSE_CAMERA=1`](FLAGS.md#input) the mouse turns the camera itself instead, one to
one, at any speed and any frame rate: a count turns `sensitivity` times 0.022
degrees (a whole turn in 4091 counts at the default 4, about 13 cm of an 800
dpi mouse and half that at 1600 dpi, whatever the screen's resolution and
refresh), times `aiming` while you aim and `vehicles` in a vehicle, and the
game's zoom slows it while you aim through a sight or scope unless
`zoom_slows` is off. In a vehicle the
camera swings back behind it once the mouse has been still for
`recentre_after` seconds with `recentre = "after_idle"`, never while you drive
with `"never"`, and as soon as the game would with `"always"`.

Ravana also turns off the shortcut that opens the Sticky Keys dialog when you
press <kbd>Shift</kbd> five times. It changes this only for your current
Windows session, never in your saved settings, so the shortcut is back once
you sign out or restart.

#### Ravana's own keys

<kbd>F1</kbd> to <kbd>F4</kbd> open Ravana's panels and menu over the game
and never reach it; <kbd>F9</kbd> frees the mouse, as above. Each panel has
its key and shows on its own, so they may show together: the counter in the
top left corner, the full panel under it, the extended figures beside the
full panel and the menu beside them, never one over another and never past
the screen's edge.

| Key | What it does |
|---|---|
| <kbd>F1</kbd> | Shows or hides the counter, a small pill in the top left corner: `30 FPS`, the frame rate the game draws, and only while frame generation makes frames `, 61 FG (x2)`, the rate it shows and the frames it shows for each one drawn; its dot is gold at 30 or more, ember below and crimson below 20 |
| <kbd>F2</kbd> | Shows or hides the full panel |
| <kbd>F3</kbd> | Shows or hides the extended figures, beside the full panel: where the frame goes, as a bar of the submitting thread's preparing with its longest parts in rows, a list thread's time, the list threads' shared among them, and a call's cost, and the card's busy time; the card's clock and its memory's, its temperature, the power it draws against the limit its driver holds it to, and what holds its clocks down (power, heat or the hardware's slowdown, in ember), read from NVIDIA's driver once a second and blank on other cards; where the card's memory goes, as a bar of textures, the room in their blocks and the pieces resting there until the card is past them, Ravana's buffers on the card, what was made apart and the rest against the budget, the clamps' buffers kept for the next lists, the card's memory Windows moved into the PC's memory for want of budget (spilled, which the card reads over the bus), Ravana's own memory in the PC's memory against all the card reads there, and the copies against Ravana's line on the card; the submission line, with a bar of its thread's time on submissions, presents, page mappings and fences against the frame and how much the questions asked ahead of submissions covered; with the second queue, a bar of the runs on each queue and the waits for each other by reason; what goes up to the card and comes back with the reading from disk and the sends ahead of the lists; what held a frame, with the workers added while the game waits for pipelines and the slots kept on their old pictures; the draws, any left out and the staged views found and made and the scratch slots refused; and with ray tracing on the RT cores, the structure work in the air, its measured cost against the estimate, the slow chunks and the instances that named a structure not built yet; and while the full panel is not beside them, the picture: the output's shape, the monitor frames go to, the mode it shows and the route frames take |
| <kbd>F4</kbd> | Opens or closes the settings menu, a panel like the others at the top in the middle of the picture, or beside the other panels when they show; on a controller, press both sticks together. While it is open the game gets no keys, mouse or controller |

The full panel stands in the top left corner, about half as wide as it is
tall, a row for each fact with its title in full at the left and its value at
the right, in sections under gold titles: the frame rate, frame time and
longest frame of the last second, what holds the frame rate down below 30 (the
GPU, named GPU HEAT or GPU POWER where NVIDIA's driver says its heat or its
power limit holds its clocks, the submitting thread, the list threads, the
card's memory or the PC's;
the card's busy time, the submitting thread's preparing and one list thread's
share of the list threads' time, each the time one worker had in the frame)
and the one thing to cut first in it, such as the submitting thread's longest
part or the card's largest pool; the console and the game's build; the output
and its shape, the monitor frames go to, the mode it shows and whether frames
go straight out to it or Windows composes them first, the upscaler, the
resolution it draws at, frame generation and ray tracing;
the milliseconds a frame the card's 3D engine works and its load, how long the
game waits for the card, the draws a frame and any dropped; the game's memory
in the PC, without the card's memory Windows also counts in it, the card's
memory against its budget and the shared GPU memory; the processors, the PC's
free memory, the commit left and whether the pipelines are ready, or how many
the warm beside the game still has to build; the PC itself in lines of its own;
and history strips of the frame rate, the processors and both memories. Each
figure has one home: while both panels show, the extended figures leave out
every row the full panel shows, its frame time, the card's busy time, the waits
for the card and the draws among them, and what its cut first names. At its
foot, as at the foot of the
extended figures and the menu, stand Ravana's name and version and, at the
right where the line has room, MADE WITH ♥ IN SRI LANKA. Every line's text is
as large as a row's, titles and names included, and the rows' text is as
large as text at the display's own scale in Windows: on a 16-inch 2560x1600
laptop at 150 to 175 per cent a line is about 3.5 mm tall. `[overlay] size` in `ravana.toml`
makes it a little smaller or larger. When the panels would not fit the screen
the extended figures fold into two columns first, where the width allows,
rather than have the letters shrink below the size the full panel gets on its
own; then they shrink together to ten points; then a panel too tall folds into
two columns where the width allows, the panels and the menu narrow to their lines,
and the least useful sections give way, the PC's lines first, then the
history, the game, the picture and the system, the frames and the limit never;
only past that do the letters get smaller still. The colours are Ravana's own,
gold and sapphire on a warm near-black: gold for the frame rate and the
titles, ember near a limit and crimson past it. The card's busy time counts
its 3D engine alone, as Ravana keeps the card's clocks up with work on a
compute engine of its own. The panels are drawn on a thread of their own at
the lowest priority and copied over the picture from the card, the counter's
pill laid over it by the card's blender, so showing one costs the game no
frames.

#### Changing keys

Put a `[controls]` table in `ravana.toml` and list only what you change, by
situation and action. Up to four keys an action; the first is the one prompts
show; `[]` unbinds it. A situation that builds on another follows your changes
there unless you change it too: aiming, a passenger seat, swimming, the
parachute, close combat and `unknown` follow on foot button for button; driving
takes on foot's keys for the actions both have; the bicycle and aircraft build
on driving, and the map on menus. Keys a situation has by default of its own
stay its own.

```toml
[controls]
prompts = "auto"          # whose buttons prompts show: auto, keyboard or controller
menu_cursor = "hidden"    # or "free" to let the pointer go in menus
view_button = "camera"    # what the game's View button does in its own settings: camera or map
layout = "experimental"   # the controller layout to start with: experimental (the game's own), standard or experimental-left
aim = "hold"              # or "toggle"
hold_time = 0.5           # seconds a long press holds its button at least, 0.25 to 2

[controls.mouse]
sensitivity = 4.0         # how fast the mouse turns the camera
aiming = 1.0              # times the sensitivity while aiming
vehicles = 1.0            # times the sensitivity in vehicles
invert_y = false          # true: moving the mouse up looks down
zoom_slows = true         # the game's zoom slows the mouse as it slows the stick
recentre = "after_idle"   # when a vehicle's camera swings back: after_idle, never or always
recentre_after = 1.5      # seconds the mouse is still before it does
wheel_cursor = 1.0        # how fast it moves the pointer on the weapon and radio wheels

[controls.on_foot]
jump = ["Space", "Mouse4"]
cover = ["T"]

[controls.driving]
handbrake = ["Space"]
```

`view_button` tells Ravana what you chose for the View button in the game's
own settings menu: when you change it there, change it here too. The
controller layout needs nothing set. Ravana follows the layout the game is in,
on foot and in vehicles apart, from the buttons the game's own prompts name: a
layout chosen in the game's menu reaches the keys as soon as the game draws a
prompt that tells it, and the log says which layout the keys took. It keeps
the layouts it saw in `cache\controls-layout.toml` in its folder, and the next
start begins with them; before it has seen one, it starts with `layout`, the
game's own unless you name another. In every layout <kbd>Shift</kbd> sprints,
<kbd>Space</kbd> jumps, <kbd>Ctrl</kbd> ducks and <kbd>F</kbd> gets in and out
of vehicles.

The situations are `on_foot`, `aiming`, `passenger`, `driving`, `bicycle`,
`aircraft`, `swimming`, `parachute`, `melee`, `unknown`, `wheel`, `phone`,
`menu` and `map`. `unknown` holds the keys used when Ravana cannot read the
game, as with a build it does not know: those of on foot, with
<kbd>Backspace</kbd> to go back. Ravana does not yet read when the game aims,
swims, falls under a parachute, fights at close quarters or shows the phone.
Until it does, the keys of on foot, or of the seat you are in, stay in use, and
changes to `aiming`, `swimming`, `parachute`, `melee` and `phone` take effect
only once it reads them.

Keys are named as on a US keyboard: letters, digits, `F5` to `F12`, `LShift`,
`RCtrl`, `LAlt`, `Space`, `Enter`, `Tab`, `CapsLock`, `Grave`, `Minus`, `Num0`
to `Num9`, `Up`, `PageDown`, `Mouse1` to `Mouse5`, `WheelUp`, `WheelDown` and
so on; the keys sit where they do on any layout. <kbd>F1</kbd> to
<kbd>F4</kbd>, <kbd>F9</kbd>, the Windows keys and <kbd>Print Screen</kbd> are
Ravana's own. A key doing two things in one situation, a long press on a wheel
notch, one of Ravana's own keys, or <kbd>Enter</kbd> or <kbd>Esc</kbd> given
another job in a menu is refused with its line and column, before the game
starts. In menus <kbd>Enter</kbd> always accepts and <kbd>Esc</kbd> always goes
back, whatever else you list. Edits made while playing apply within a second;
a file with a mistake is not applied, and the keys stay as they were.

## Optional extras

Ravana fetches each download only when you ask, with `ravana get` or, but for
the crash dump library, from its row on the launch screen, straight from the
company that makes it, but for the BCPack tables, which come from inside
`ravana.exe` or Ravana's own GitHub release; on an RTX
card that lacks DLSS's files the launch screen says so and <kbd>D</kbd> fetches
them. DLSS upscaling and DLAA run from `ravana get dlss`'s files, and with them
here the upscaling left to Ravana is DLSS Performance on an RTX card with
under 12 GB of its own memory and DLSS Balanced on one with more; DLSS's
picture is sharpened by NVIDIA Image Scaling only when
`[graphics] sharpening` asks for it, from NVIDIA's NIS shader, which is
part of Ravana and needs no download. FSR upscaling runs from `ravana get
fsr`'s files once you choose an FSR mode, and so does FSR frame generation,
beside DLSS or FSR upscaling. The BCPack tables are different: the game
needs them, beta releases carry them inside `ravana.exe`, and the first start
puts them in `%LOCALAPPDATA%\Ravana\data`.

| Command | What you get | From | Size | Checked by |
|---|---|---|---|---|
| `ravana get dlss` | NVIDIA DLSS upscaling and DLAA, for any RTX card, and frame generation: 2x on RTX 40, up to 6x or dynamic on RTX 50 | NVIDIA's GitHub (Streamline v2.14.16) | ~67 MB | NVIDIA's signature on every file |
| `ravana get fsr` | AMD FSR upscaling and frame generation for any card: AMD's ML upscaling on Radeon RX 6000 and newer (ML frame generation on RX 9000 with Windows 11), FSR 3.1 on other cards | AMD's GitHub (FSR SDK v2.4.0) | ~83 MB | AMD's signature and a known SHA-256 hash on every file |
| `ravana get d3d12` | Microsoft's newer Direct3D 12 runtime, only for older Windows builds | nuget.org (Agility SDK 1.614.1) | ~3 MB | Known SHA-256 hashes and Microsoft's signature |
| `ravana get aftermath` | NVIDIA's Nsight Aftermath library, for [`RAVANA_AFTERMATH`](FLAGS.md#stability-and-reports)'s dumps of a lost graphics card; for bug reports, on NVIDIA cards only | NVIDIA's developer site (Nsight Aftermath SDK 2026.3.0), which asks no login | ~5 MB | Known SHA-256 hashes and NVIDIA's signature |
| `ravana get bcpack` | Microsoft's BCPack decoder tables, which the game's streamed textures need | Inside `ravana.exe` in beta releases, else Ravana's GitHub (release bcpack-tables) | 76 KB | Its known size and SHA-256 hash |
| `ravana get bcpack <file>` | The same tables, from your own copy | The file you name; nothing is downloaded | 76 KB | Its known SHA-256 hash |

The game streams textures packed as BCPack, the console's lossless texture
packing. Its decoder tables are Microsoft's data, not part of Ravana's code.
Beta releases carry them inside `ravana.exe`, and the first start copies them
into `%LOCALAPPDATA%\Ravana\data`; `ravana get bcpack` does the same, or
downloads them where `ravana.exe` carries none. You can also put your own
copy, `bcpack-tables.bin`, there, or import it with `ravana get bcpack
<file>`, which copies it there. Ravana uses it only when
its size and SHA-256 hash match the ones it knows. The launch screen's row and
`ravana doctor` tell you whether the tables are in place.

```text
> ravana get bcpack D:\Files\bcpack-tables.bin
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.3.0-beta1 · get bcpack                        BCPack decoder tables │
├──────────────────────────────────────────────────────────────────────────────┤
│ from      D:\Files\bcpack-tables.bin                                         │
│ into      %LOCALAPPDATA%\Ravana\data                                         │
│ checks    its known SHA-256 hash                                             │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ bcpack-tables.bin                                 76.2 KiB · known SHA-256 │
├──────────────────────────────────────────────────────────────────────────────┤
│ 1 file imported                         the game's streamed textures need it │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯
```

`ravana get dlss` shows a panel in the same look while it downloads, with a row
for each of NVIDIA's eight files, its size and NVIDIA's signature, such as
`sl.interposer.dll` at 637.6 KiB and `nvngx_dlss.dll` at 56.2 MiB; the eight
come to 66.5 MiB.

NVIDIA offers the crash dump library, `GFSDK_Aftermath_Lib.x64.dll`, in the
`lib\x64` folder of its Nsight Aftermath SDK at developer.nvidia.com/nsight-aftermath;
Ravana never ships it. `ravana get aftermath` takes it from there, or put your
own copy beside `ravana.exe`.

Downloads go into `%LOCALAPPDATA%\Ravana\data\redist`, the BCPack tables into
`data` itself. Each maker's licence is saved beside its files; the BCPack tables
come with none. A file that fails a check is deleted, never used.

> [!NOTE]
> Generated frames from DLSS or FSR frame generation never count toward
> Ravana's 30 fps goal; the goal is 30 real frames.

## The in-game menu

| Key | Opens |
|---|---|
| <kbd>F1</kbd> to <kbd>F3</kbd> | The counter, the full panel and the extended figures (see [Ravana's own keys](#ravanas-own-keys)) |
| <kbd>F4</kbd> | The settings menu; on a controller, both sticks pressed together |

The menu is a panel like the full panel, in its letters and colours, at the
top in the middle of the picture, or beside the other panels when they show:
its pages in tabs across the top, the open one joined to the page, with the
keys that turn the page at either end (Q and E, or LB and RB on a controller);
the search line under them, opened with / (Y on a controller), every letter
typing into it until Enter or Esc shuts it; then the rows of the page. Each
row is a setting with its value at the right and, after it, when a change
takes hold: **LIVE** at once, **AT RESET** at the game's next frame reset,
**NEXT START**, **FIXED** when a switch sets it, **NOT YET** when this build
cannot honour it yet. The chosen row is marked `»`, its value in gold between
arrows; under the rows stand what it does and its note, or what the last
change did, then the keys, and at the foot Ravana's name with where it is
made, as on the other panels. **Display**, **Graphics**, **Lighting**
and **Performance** hold the settings the launch screen offers, read the same
way for your PC; a change is saved to `ravana.toml` at once and takes hold at
the next start, but the sharpening of DLSS's picture takes hold at once while
DLSS runs; the dark areas' light says when it takes hold only with ray
tracing off. **Game** holds the game's own settings in groups under gold
titles, as the launch screen's game settings page groups them, the console's
value marked `console`; a change is saved to `[game]` at once and the game
takes it while you play, **LIVE** where it reads the setting at once and **AT
RESET** where it rebuilds its renderer for it at the frame reset it then asks
for, and the line the change leaves says which took place. With
[`RAVANA_LIVE_SETTINGS=0`](FLAGS.md#the-window-and-the-picture) they wait for the next start. **Stats** shows or
hides the three panels and sets their size, at once and saved too; **About**
tells Ravana's version, the console, the game's build, the card, the processor
and the memory.

| | Keyboard | Mouse | Controller |
|---|---|---|---|
| Choose a row | <kbd>↑</kbd> <kbd>↓</kbd>, <kbd>Page Up</kbd> <kbd>Page Down</kbd>, <kbd>Home</kbd> <kbd>End</kbd> | Click it; the wheel scrolls | D-pad or left stick |
| Change its value | <kbd>←</kbd> <kbd>→</kbd> or <kbd>Enter</kbd> | Click the arrows by the value | D-pad or left stick left and right, or A |
| Turn the page | <kbd>Q</kbd> <kbd>E</kbd>, or <kbd>Tab</kbd>, with <kbd>Shift</kbd> back | Click its tab or a key at either end; the wheel over the tabs | LB and RB |
| Search every page | <kbd>/</kbd>, then type; <kbd>Backspace</kbd> takes a letter off, <kbd>Enter</kbd> keeps what was found, <kbd>Esc</kbd> clears it | Click the search line | Y, then type on the keyboard |
| Close | <kbd>Esc</kbd> (first leaves a search) or <kbd>F4</kbd> | | B, Menu, or both sticks |

Its **Saves** page will list the game's saves with their dates and let you back
up, restore, import, export, or start the game straight into a save.

## Your files and privacy

- **Your game folder is read-only to Ravana.** One safeguard refuses to create
  any of Ravana's folders inside it. Another sits underneath the game itself
  and refuses every write the game tries to make there, or anywhere else
  outside Ravana's folder, whichever way the path is spelled. Both hold with
  `ravana.exe` inside the game folder too: nothing is written beside it.
- **Offline.** Ravana never contacts online services, and neither can the
  game: its network calls fail as on a console with no connection, so its
  crash uploader never sends anything. The only network traffic is
  `ravana get`, or <kbd>Enter</kbd> on a get row of the launch screen and
  <kbd>D</kbd> there for DLSS, when you ask for it.
- **Everything Ravana writes** lives in one folder, `%LOCALAPPDATA%\Ravana`,
  or the one you chose with `--home` or `home` in `ravana.toml`:

  | Folder | What's in it | Safe to delete? |
  |---|---|---|
  | `cache` | Prepared program copy, translated shaders, the book of pipelines the game made and what play has taught Ravana about them, scratch space | Yes. It is rebuilt when needed; the book then takes a few runs to fill again |
  | `data` | The game's saves and its own stored settings, in a folder named by the game's title ID (`saves` and `storage`), optional downloads (`redist`), your copy of the BCPack tables, `bcpack-tables.bin` | Only if you no longer want your saves |
  | `logs` | Run logs and crash reports; Ravana keeps the ten newest runs' logs | Yes |

- **To remove Ravana completely,** delete `ravana.exe`, that folder and any
  `ravana.toml` you made.

## FAQ

<details>
<summary><b>Do I need an Xbox?</b></summary>

You need your own dump of the game's Xbox Series version. Ravana does not
include game files and does not help obtain them.
</details>

<details>
<summary><b>Where are my saves?</b></summary>

In `%LOCALAPPDATA%\Ravana\data`, under `saves` in the folder named by the
game's title ID. Each save is a folder of versions: a new version is written
whole beside the last and put in place with one rename, so a crash or a power
cut leaves the old version or the new one, never a mix. The game's own
settings live in `storage` beside it. Your game folder is never written to.
</details>

<details>
<summary><b>Will it run on AMD or Intel graphics?</b></summary>

Ravana is designed and tuned for NVIDIA RTX cards, and that is where it is
tested. AMD Radeon RX 6000 cards and newer run in testing: no AMD card is at
hand here, so players' reports decide what works. An RX 5000 or an older card
lacks the mesh shaders the game draws its world with. On an AMD card:

- The shaders are translated for AMD's waves of 64 lanes, a few of them in
  forms AMD's driver needs, each with a switch of its own under
  [the shader translator](FLAGS.md#the-shader-translator).
- The view heap holds a million views, as on NVIDIA's cards, so the shaders
  bind as they do there and Ravana's own faster shaders run.
- At most eight threads build pipelines at once, a pipeline AMD's driver fails
  to build inside its compiler is dropped rather than ending the game, and the
  breakable glass's depth pass, which AMD's driver cannot build on RX 7000 and
  9000 cards, is left out.
- AMD Radeon Anti-Lag 2 runs while no frames are generated, and AMD FSR
  (`ravana get fsr`) upscales and generates frames.

To test, run `ravana doctor`, then play with the defaults. If the card is lost
or the picture is wrong, send the newest log from `%LOCALAPPDATA%\Ravana\logs`,
the doctor's sheet, the card and its Adrenalin version. Setting one AMD switch
to `0` at a time, or [`RAVANA_HOST_WAVE`](FLAGS.md#the-shader-translator) to
`32`, which translates the shaders as for NVIDIA's cards, shows which form is
at fault. Intel cards with the same
Direct3D 12 features should work, but are not tested.
</details>

<details>
<summary><b>Will the game look the same as on the console?</b></summary>

That is the goal, and it is not there yet. Ravana runs the game's own
rendering, including the console's own upscaler, at the Series X settings, or
the Series S settings if you choose them. One thing changes the look today, on
by default: Ravana's logo on the start screen ([`RAVANA_LOGO=0`](FLAGS.md#the-window-and-the-picture) leaves it out).
Anything else that changes the look, such as DLSS, will be your choice and off
by default.
</details>

<details>
<summary><b>What about ray tracing?</b></summary>

The game traces its bounced light, reflections and shadows itself: its own
shader code walks the scene, and on the console the ray-tracing hardware tests
each box and triangle. The ray tracing row of the launch screen and of the
in-game menu, `ray_tracing` in `[graphics]`, picks how Ravana runs it: `off`,
the default, the game told through its own settings to leave its traced
shadows off, so it lights the world its other ways; `software`, on the shader
cores, the game's own tracing with those tests worked out there too, the
console's picture but slow; or `hardware`, on the RT cores, the same rays
through DirectX Raytracing 1.1, for cards with DXR 1.1, which every GeForce
RTX card has: Ravana builds the game's structures on the card and the RT
cores test them. The first start with `hardware` builds about 7,400
pipelines before play, against about 2,900 with ray tracing off, so it takes
a while; later starts build only what is new. Where Ravana builds no
structures for the game's rays to find, with `off` and with `software`
today, Ravana's estimate of the light that reaches shaded places stands in
for its traced light (`dark_areas` sets how much); with `hardware` the
game's own traced light does.
</details>

<details>
<summary><b>Why is it a single file?</b></summary>

Ravana's runtime, the part that sits inside the game's process, is built into
`ravana.exe` and written to the cache folder when the game starts, so there is
nothing else to keep track of.
</details>

<details>
<summary><b>Is this legal?</b></summary>

Ravana contains no files, artwork or programs from the game, the console or
its platform. To work with the game it holds a few facts about the supported
build: how to recognise it (its ID, its version and its program's hash) and
its start screen; where it keeps some values and what a few of its stops
mean; which button does what; the names or digests of a few of its files,
screens, shaders and icons; and the bytes of the few places it changes,
checked before it changes them. It is not affiliated with any of their
makers. You are responsible for using your own legally obtained copy.
</details>

## Troubleshooting

When the game stops, Ravana says why in plain words and keeps the full log in
`%LOCALAPPDATA%\Ravana\logs`.

| Message | What it means | What to try |
|---|---|---|
| *the game checked something and gave up* | It stopped at a breakpoint, usually a failed assertion | Usually a missing feature in this early version: keep the log for a report |
| *the game read memory that was not there* | An access violation | Usually a missing feature in this early version. Keep the log for a report: it names the last thing Ravana did |
| *a library the game needs was not found* | A file the game's process loads is missing | Windows names the file in a message of its own. Keep that name and the log for a report |
| Windows says `VCRUNTIME140.dll` was not found when you start `ravana.exe` | Microsoft's Visual C++ runtime, which Ravana uses, is not installed | Install the latest Visual C++ Redistributable (x64) from Microsoft, then start again |
| *the PC ran out of memory* or *the PC reached its commit limit* | Windows could not give the game more memory, most often while it loads | Close other programs, and let Windows manage the page file size (*Advanced system settings*, *Performance*, *Virtual memory*). `ravana doctor` shows the memory and commit left |
| *the game's own data check failed* or *damaged game files of the right size* | Files in your dump are cut short, mismatched or damaged | Copy the dump again from where you made it |
| *no game found* | `ravana.exe` is not in your dump's folder, it wasn't started from there, and no folder is named | Put `ravana.exe` in the dump's folder (the one with `MicrosoftGame.Config`) and start it there, or pass `--game-dir`, or set `game_dir` in `ravana.toml` |
| *does not hold the game* | The folder you named has no `MicrosoftGame.Config`, lacks the program it names, or holds another title | Name the folder that holds the game's `MicrosoftGame.Config`; the message says which place named it |
| The game stops at the story's loading screen, and the panel says `no sound device` | Windows has no playback device, and the game's sound code waits for one for ever | Plug in or turn on any output in Windows' *Sound* settings (a virtual one will do), then start again |
| With `ray_tracing = "hardware"`, the game stops with *the card's device was removed* | A known fault of ray tracing on the RT cores in this version: a build of the ray-tracing structures can stop the graphics card, most often at the first frames of the world, when a new area streams in, or after the window loses focus | Use `off` or `software` until a fix is out |
| Graphics look corrupted, or textures are missing | The game is drawing with shaders or pipelines not built yet | Run `ravana warm` once: it builds every shader and pipeline the game draws with. Then start again |
| The launch screen or `ravana doctor` warns of the driver, or the game stops while pipelines are built | An NVIDIA driver older than 621.47, which fails to build some of the game's shaders | Update the driver in the NVIDIA app, then start again |
| On an AMD card, the game stops with *the card's device was removed*, or part of the picture is wrong | A form of the shaders AMD's driver takes badly: AMD cards are in testing | Send the newest log, the `ravana doctor` sheet and the Adrenalin version. Setting one of [the shader translator's](FLAGS.md#the-shader-translator) AMD switches to `0` at a time, or [`RAVANA_HOST_WAVE`](FLAGS.md#the-shader-translator) to `32`, shows which form is at fault |
| On an RX 9000 card, AMD FSR's frame generation stutters, or the card is lost as the world loads | AMD's newest frame generation on these cards | Set [`RAVANA_FSR_FG_VERSION`](FLAGS.md#the-window-and-the-picture) to `3.1` |
| Every start builds pipelines again | The graphics driver keeps a limited cache and drops the oldest | In the NVIDIA Control Panel set *Shader Cache Size* to *Unlimited* (*Manage 3D settings*), then run `ravana warm` once |
| The picture tears | Your display runs at a rate that is not a multiple of the frame rate, so each frame goes out the moment it is ready, but the graphics card is not using variable refresh on it | Set the display to a multiple of the frame rate, such as 60 or 120 Hz at 30 (Windows' *Display* settings, *Advanced display*), which needs nothing else. Or turn on variable refresh. On an NVIDIA card, turn on G-SYNC in the NVIDIA app (*System* > *Displays*; for a display NVIDIA has not validated, turn it on for that display), or in the NVIDIA Control Panel (*Display* > *Set up G-SYNC*) on drivers older than 610, and if the game's program settings set *Monitor Technology* to *Fixed Refresh*, set it to *G-SYNC Compatible*; a FreeSync display needs DisplayPort, or HDMI on an RTX 30 or newer where the display has HDMI 2.1 variable refresh, as FreeSync over HDMI works only with AMD cards. On AMD turn on FreeSync in AMD Software, on Intel Adaptive Sync over DisplayPort. Windows' *Advanced display* page (*Display information*) says whether the driver offers variable refresh for the display. |

For a bug report, send the newest log from `%LOCALAPPDATA%\Ravana\logs`. If
the report asks for more detail, set [`RAVANA_LOG`](FLAGS.md#logs) as it says before running;
the extra lines go to the log file and the panel stays as it is.

When the graphics card is lost, the message says the card's device was
removed, and the log holds what Direct3D's records say of it. For more, on an
NVIDIA card, run `ravana get aftermath` once, set [`RAVANA_AFTERMATH`](FLAGS.md#stability-and-reports) to a folder
(`set RAVANA_AFTERMATH=C:\dumps`) and play to the loss again. Send the
newest log with everything that folder then holds: the `.nv-gpudmp` dump, its
`.json` and the `.nvdbg` files. Unset it afterwards, as it slows shader builds.

## Measured on the reference laptop

GeForce RTX 5070 Laptop GPU (8 GB, Resizable BAR on), Core i9-14900HX
(8 performance and 16 efficiency cores), 32 GB RAM, Windows 11.

How fast the graphics card reads each kind of memory, and how fast the
processor reaches it (`ravana-bench memory`):

| Memory | Graphics card reads | Processor writes | Processor reads |
|---|---|---|---|
| Video memory | 348 GB/s | n/a | n/a |
| Video memory written through Resizable BAR | 300 GB/s | 8.6 GB/s | too slow to use |
| System memory | 24 GB/s | 17 GB/s | 7 GB/s |
| System memory shared in place with the card | 7 to 11 GB/s | 3.5 GB/s | 7.5 GB/s |

What this means: the graphics card reads its own memory more than ten times
faster than the PC's, so anything it reads heavily belongs there. Ravana's
runtime gives the card copies of the game's memory, in video memory where
shaders read most, and sends across only the pages the game wrote since.

Frame rates on this laptop: the game's frame loop holds its own 30 frames per
second through a five-minute test. Windows grants one program 7.0 GiB of the
card's 7.7 GiB; Ravana keeps the game's copies on the card within that, and
the rest in the PC's memory the card reads.

The game ships its shaders only as native console GPU code, most of it written
for 64-wide waves, which NVIDIA cards do not run. It ships 26,084 programs in
25,889 containers. Ravana's translator takes the 25,694 containers with a
vertex, pixel, compute or mesh program and has translated 25,682 of them so
far. Every one passes Microsoft's validator except 71 mesh programs whose
output is larger than the validator's 32 KiB limit for mesh programs.

The game asks for about 71,000 pipelines by the start screen and about 85,000
once the story plays, and draws with a few thousand. Ravana builds them on
background threads, and a draw whose pipeline is not built yet waits for it.
`ravana warm` builds ahead the ones earlier play asked for, and
`ravana warm --all` every one in the book of those the game made. Pipelines that are slow to build are kept
on disk so the next start loads them at once.

---

## For developers

### How it works

Ravana's runtime runs inside the game's process and stands on crates the
program shares with it:

```mermaid
flowchart TD
    game["The game's own x86-64 code<br/>(runs directly on the CPU)"]
    runtime["ravana-runtime<br/>binds every import the game makes"]
    platform["ravana-platform<br/>memory · drives · DirectStorage · game services"]
    graphics["ravana-graphics<br/>console Direct3D 12 on copies of the game's memory"]
    programs["ravana-programs<br/>console GPU code to DXIL, 64-lane waves on 32 lanes"]
    watch["ravana-watch<br/>what the game writes, and when"]
    input["ravana-input<br/>controllers, keyboard and mouse as the console's pad"]
    audio["ravana-audio<br/>the console's audio hardware"]
    formats["ravana-formats<br/>the console GPU's texture tiling · BCPack"]
    d3d["ravana-d3d<br/>PC Direct3D 12"]
    sys["ravana-sys<br/>Windows"]
    game --> runtime
    runtime --> platform
    runtime --> input
    runtime --> graphics
    platform --> audio
    platform --> graphics
    platform --> watch
    platform --> sys
    graphics --> programs
    graphics --> watch
    graphics --> formats
    graphics --> d3d
```

`ravana run` prepares a copy of the game's executable:
- two small sections are added and the entry point is redirected through them,
  and a third holds Ravana's icon;
- the image is pinned to its console base address;
- the copy's only import is Ravana's runtime library.

Windows loads that library first. The library then binds each of the game's
imports to one of four things:
- Ravana's own implementation;
- a function of the game's own libraries, which Ravana loads beside it;
- the PC's version of the function, where it behaves the same;
- a logged stand-in, where nothing exists yet.

Finally it runs the game's start-up code as normal.

<details>
<summary><b>Key design decisions</b></summary>

- **Memory by class.** The game marks every piece of graphics memory with what
  the graphics chip does with it. Ravana's runtime gives shaders copies of the
  game's memory:
  - it follows what the game writes, and sends the card only the pages written
    since;
  - it keeps the copies shaders read most in video memory;
  - it writes back only the bytes shaders changed.
- **Pages by number.** Console physical memory pages are slices of Windows
  sections, so the game can show one page at many addresses. Streamed data is
  written straight into pages by number, without touching the game's address
  space.
- **Descriptors.** The runtime keeps a PC descriptor heap beside each of the
  game's, slot for slot, and remakes a slot when the game writes it.
- **Exact wave translation.** Console shaders keep their own control flow.
  A compute program runs each half of a 64-wide wave as a 32-wide PC wave of
  its own, even where the halves are tied together: they trade what they
  share through group memory to give the console's results. Each PC lane
  carries two console lanes instead where
  the halves would meet inside a loop, which is faster there, and where they
  cannot run apart.
  Work a program can never use, such as the empty upper half of a pixel
  wave, is folded away before the driver sees it. Where the translator
  cannot prove that a program gives the console's result in every lane, it
  marks it: 176 programs today.
- **Pipelines built ahead.** The game's pipelines are built ahead of play from
  the book of those it made, which the runtime keeps: those earlier play asked
  for, or every one with `ravana warm --all`. A pipeline the game asks for that is not built yet is
  built on a background thread while its draw waits, and slow ones are kept on
  disk for the next start.
- **Its own DirectStorage.** The game speaks the console's DirectStorage, which
  is not the PC library: it uses compression the PC library cannot decode and
  writes into console memory pages the PC library knows nothing about. An
  engine of Ravana's own on ordinary Windows file reads, using every core, is
  simpler than translating around the PC one.
</details>

### Repository layout

| Crate | Role | State |
|---|---|---|
| `apps/ravana` | The program: `run`, `warm`, `doctor`, `controls`, `get`, `paths`, `census`, `shaders` | Working |
| `crates/ravana-runtime` | The runtime's library inside the game's process: binds the game's imports, loads its libraries and starts it | Runs the game |
| `crates/ravana-platform` | The runtime's console services: memory manager, drives and files, DirectStorage, sound, the game runtime's services, window, network guard | Runs the game through a five-minute test at 30 frames per second |
| `crates/ravana-graphics` | The runtime's console Direct3D 12 on the PC's: copies of the game's memory, descriptors, lists and draws, textures, pipelines, the picture | Being built; draws the story |
| `crates/ravana-programs` | The shader translator: the console GPU's archives, containers and machine code read, and its programs lowered from 64-lane to 32-lane waves and written as DXIL | 25,682 of 25,694 programs |
| `crates/ravana-watch` | What the game writes to its memory, and when, so the card's copies stay current | Working |
| `crates/ravana-input` | The console's input system: controllers through XInput, and the keyboard and mouse placed on the game's own actions, situation by situation | Working; one-to-one aim next |
| `crates/ravana-prompts` | Button prompts for the keyboard and mouse: pictures of your keys added to the game's own icons, in its style, shown for the situation you are in | Working, in menus and in play |
| `crates/ravana-audio` | The console's audio hardware: co-processor, Opus and XMA2 decoding, effects | Working |
| `crates/ravana-formats` | The console GPU's texture tiling and formats, and BCPack unpacking | Done for textures |
| `crates/ravana-loader` | Prepares the game's executable | Done |
| `crates/ravana-pe` | Read-only PE32+ parsing | Done |
| `crates/ravana-sys` | Windows: memory, sections, files, HTTPS, signatures, processor | Growing |
| `crates/ravana-d3d` | PC Direct3D 12 foundations | Done for current needs |
| `crates/ravana-core` | Settings, write guard, errors, logging, and the shared look of every console screen | Working |
| `crates/ravana-title` | What Ravana knows about the supported build: identity, manifest, finding the game's folder, output size | Working |
| `apps/ravana-bench` | Measurements on the local machine | Working |
| `xtask` | Checks, CI gate and the single-file build | Working |

### Building and checking

```cmd
rem ravana.exe and the runtime library, ravana_runtime.dll, for development
cargo build --release

rem The single-file ravana.exe
cargo xtask dist

rem Formatting, lints, tests and docs, then licence and advisory checks when cargo-deny is installed
cargo xtask ci
```

The tests check the programs Ravana writes with Microsoft's DXIL validator,
`dxil.dll` from the Windows SDK, which Visual Studio's C++ build tools install,
and some of them run on the graphics card. The full check runs more than 2,500
tests.

Two commands look inside the game without changing anything:

| Command | What it does |
|---|---|
| `ravana census [--list]` | Lists what the game's program and libraries ask of the system |
| `ravana shaders [--show <text>] [--check]` | Decodes every shader the game ships and translates it with the runtime's translator; `--show` prints the code of those whose name or digest matches, and `--check` also builds each translated program on this PC's graphics card |

## Forking

> [!CAUTION]
> **A fork of Ravana must keep the game anonymous and credit the original work
> at the top of its README.**

Ravana is free software, and you are welcome to fork it. Every fork keeps
these rules:

1. **Keep the game anonymous.** Never name the game Ravana runs, its series,
   its publisher or its studio, and never use their logos, characters, places
   or other marks: not in code, commits, issues, releases, screenshots or
   documentation. Ravana calls it "the game" or "a supported game"; do the
   same. Never add the game's files, assets or any data taken from it.
2. **Credit the original work.** Put this notice at the very top of your
   fork's README, above everything else, and keep it there:

   ```markdown
   > [!NOTE]
   > This project is a fork of [Ravana](https://github.com/iamsandakelum/ravana),
   > the original work of Sandakelum Senevirathna.
   ```
3. **Say it is a fork.** Never present your fork as Ravana itself, or as
   made, reviewed or endorsed by Ravana's creator: the notice says where it
   came from, and the rest of your README speaks for your fork alone.
4. **Keep the licence.** The fork stays under the GPL-3.0-or-later, with
   `LICENSE` and `NOTICE` as they are, and its source stays open.

**A fork is its own project.** Each fork is run by its owner alone. Ravana's
creator does not review, control, host or endorse any fork, and takes no
responsibility for what one contains or says. A fork that names the game, its
series, its publisher or its studio, uses their marks, or adds any file, code
or data from the game breaks these rules, does so on its owner's own
responsibility, and is not part of Ravana.

**For rights holders.** This repository's code holds no files, code, assets,
keys or names from the game or its platform, as [Legal](#legal) sets out. Its
releases hold one file from the platform, Microsoft's BCPack decoder tables:
beta releases carry them inside `ravana.exe`, and the `bcpack-tables` release
holds them, so the game's streamed textures draw. A concern
about a fork is for that fork's owner, or for GitHub about that fork's own
repository; it does not concern this one.

## Legal

Ravana's code contains no files, assets or programs from the game, the console
or its platform, only the few facts about the supported build that the [FAQ](#faq)
names, and it is not affiliated with or endorsed by the game's publisher,
Microsoft, NVIDIA or AMD. Ravana decrypts nothing and holds no keys: it runs
only a copy of the game you already have, and it names neither the game nor
its makers. Forks are not covered by any of this; see [Forking](#forking). Optional downloads come directly from their makers under their
own licences, which are saved beside the files. Microsoft's BCPack decoder
tables are not part of Ravana's code either, and are the one file from the
platform its releases hold: beta releases carry them inside `ravana.exe` so the
game draws, and a start copies them into place.

**Use at your own risk.** Ravana is an interpreter, not a key. It is a
compatibility layer, written from scratch, that lets software built for one
machine run on another, and the few facts it holds about the build it supports
are there only so that it can do that job. It ships no game, unlocks none and
obtains none, so it cannot run anything you do not already have. What you run
with it, and whether you may, is your decision and your responsibility. Ravana
comes with no warranty of any kind, and its authors accept no liability for how
anyone uses it, as sections 15 and 16 of the [licence](LICENSE) set out.
Nothing in this README is legal advice.

The GPU tiling tables in `crates/ravana-formats` come from AMD's open-source
address library, under the MIT licence; its notice is kept in those files.

The sharpening pass in `crates/ravana-graphics/src/upscale/nis` is NVIDIA's
NIS SDK 1.0.3 shader and header, unchanged, under the MIT licence; NVIDIA's
notice is kept beside them in `LICENSE.txt` and in each file.

The XMA2 audio decoder in `crates/ravana-audio` reads frames as FFmpeg's WMA
Pro decoder does and holds its code books, under the LGPL 2.1 or later, used
here under the GPL as that licence allows; `NOTICE` names their authors.

## License

[GPL-3.0-or-later](LICENSE).
