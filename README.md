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
<img alt="AMD FSR upscaling and frame generation, in testing" src="https://img.shields.io/badge/AMD%20FSR-in%20testing-D29922?style=flat-square&logo=amd&logoColor=white">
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
| **Graphics card** | Direct3D 12 with shader model 6.6, mesh shaders and resource binding tier 3; 8 GB of video memory, with the Series S profile; on an NVIDIA card, driver 621.47 or newer | NVIDIA GeForce RTX 40 or 50 series with 10 GB or more for the Series X profile, and a current Game Ready driver | NVIDIA GeForce RTX 5070 Laptop GPU, 8 GB, driver 621.47 |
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
  `ravana doctor` watches it.
- **Video memory.** Windows grants one program about 7 GB of an 8 GB card.
  Ravana keeps the game's copies on the card within that, and the rest in the
  PC's memory the card reads.
- **Graphics features.** Every one of them is used on every frame: the console's
  shader programs are recompiled for shader model 6.6, the game draws its world
  with mesh shaders, and the translated programs find their resources in
  directly indexed descriptor heaps. Cards from AMD and Intel that offer the
  same features should work, but only NVIDIA cards are tested so far.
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
- **Output size.** Like a Series X plugged into your display, the game makes
  its picture at 2160p, 1440p or 1080p, whichever the display takes, shown
  pixel for pixel with black bars where the display's shape differs.
  `output` in `ravana.toml` picks one size for every display. With
  `--console series-s`, the game makes the Series S's own 1080p picture on
  every display, and `output` is not used.
- **Laptops.** On battery, laptops slow their processor and graphics card down.
  With a MUX switch set to the NVIDIA card, or Advanced Optimus, which moves
  the display to the NVIDIA card for games its driver recognises, plugged in
  and with no external display, the NVIDIA card drives the display itself,
  which is faster and smoother and lets G-SYNC work.

</details>

`ravana doctor` checks this table on your PC, apart from storage. Its report on
the PC above:

<details>
<summary><b>Sample <code>ravana doctor</code> report</b></summary>

```text
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.2.0-beta1 · doctor                          1.0.2.1 · Xbox Series X │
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
│ » display 1   2560x1600 @ 240 Hz · NE160QDM-NZC · on the NVIDIA GeForce RTX  │
│               5070 Laptop GPU                                                │
│ √ path        the card drives a display itself: frames go straight to it     │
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
- what your graphics card supports, and which card is driving your display;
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
│ RAVANA 0.2.0-beta1 · ready to play                                  1.0.2.1 · Xbox Series X │
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU         display   2560x1600 · 240 Hz           │
├────────────────────────────────────────────────────┬────────────────────────────────────────┤
│   preset              performance                  │ upscaling              auto by default │
│ » upscaling         < auto > · DLSS Performance    │ ● auto                                 │
│   DLSS model          auto · M                     │   the game's own                       │
│   sharpening          auto · off · as the console  │   DLAA                       2560x1440 │
│   frame generation    off                          │   DLSS Quality               1696x960  │
│   ray tracing         off · no rays                │   DLSS Balanced              1472x832  │
│   frame rate          30 a second · as the console │   DLSS Performance           1280x720  │
│   display             fullscreen                   │   DLSS Ultra Performance     853x480   │
│   output              auto · 2560x1440             │   AMD FSR Native AA          2560x1440 │
│   textures            auto · on demand             │   AMD FSR Quality            1696x960  │
│   card memory         auto · 8 GB on this card     │   AMD FSR Balanced           1504x832  │
│   and 7 more                                       │   and 2 more                           │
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
│ RAVANA 0.2.0-beta1 · warming pipelines               1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47                 │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ shaders     ━━━━━━━━━━━━━━━━━━━━━━ 26,503 translated in 1:05               │
│ √ book        ━━━━━━━━━━━━━━━━━━━━━━ 46.1 MiB read in 0.4 s                  │
│ ● pipelines   ━━━━━━━━━━╸─────────── 1,186 of 2,526 built · 6/s · 46%        │
├──────────────────────────────────────────────────────────────────────────────┤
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
them translates nothing.
Beside that the pipelines play asks for first are built, the ones the driver was
slowest with first: every compute pipeline the game ships, the graphics
pipelines play asks for on any PC, a new game's first minutes and the story
beyond them, and those earlier play asked for, each pipeline once, in one
count. A first warm takes several minutes;
after that, pipelines the driver already holds come back in seconds. The game
builds the rest it draws with while it plays, holding a frame back for any one
pipeline at most once. If you close it, it picks up where it
stopped. Then the game starts, and the window becomes its panel:

```text
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.2.0-beta1 · start screen                    1.0.2.1 · Xbox Series X │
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
output = "auto"                   # or "2160p", "1440p", "1080p"
display = "fullscreen"            # or "windowed"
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
| Game folder | `--game-dir` | `RAVANA_GAME_DIR` | `[paths] game_dir`, if neither the folder `ravana.exe` is in nor the current folder holds the game |
| Ravana's folder | `--home` | `RAVANA_HOME` | `[paths] home` |
| Console | `--console` | `RAVANA_CONSOLE` | `[game] console` |
| Output size | | `RAVANA_OUTPUT` | `[game] output` |
| Card memory to plan for | | `RAVANA_VRAM_BUDGET_MB`, in MB (6144 for 6 GB) | `[graphics] vram_limit`, in GB |
| Light in dark areas | | `RAVANA_AMBIENT` | `[graphics] dark_areas` |
| Sharpening of DLSS's picture | | `RAVANA_SHARPENING`, 0 to 1 | `[graphics] sharpening` |
| In-game panels' size | | `RAVANA_OVERLAY_SIZE` | `[overlay] size` |
| Settings file | `--config` | `RAVANA_CONFIG` | |
| Log detail, when a bug report asks for it | | `RAVANA_LOG` | |
| Start in a window | | `RAVANA_WINDOWED=1` | `[game] display = "windowed"` |
| The game's own settings | | `RAVANA_GAME_SETTINGS`, `key=value` pairs | `[game]`, a key each |
| No Ravana logo on the start screen | | `RAVANA_LOGO=0` | |

After `--game-dir` and `RAVANA_GAME_DIR`, the game folder is looked for in the
folder `ravana.exe` is in, then in the current folder, and only then taken from
`ravana.toml`. Those two count only when they hold the game's
`MicrosoftGame.Config` and the program it names. A folder you name that doesn't
hold the game is an error, never passed over. `ravana paths`, `ravana doctor`,
the run's banner and its log all say where the folder came from.

The other environment variables Ravana reads are its [switches](#switches).

## Switches

A switch is an environment variable that changes one thing Ravana, or the game
under it, does. The defaults are right for play, and switches are for testing
and troubleshooting. Set one in the Command Prompt you start Ravana from, and
the `ravana run` that follows there takes it:

```cmd
set RAVANA_LOGO=0
ravana run
```

A switch lasts until that Command Prompt is closed, and one you set wins over
the setting in `ravana.toml` that does the same thing.

<details>
<summary><b>The launcher and the runtime</b></summary>

**Folders, settings and the game**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_GAME_DIR` | a folder | the folder `ravana.exe` is in, then the current folder, then `[paths] game_dir` | The game folder, as `--game-dir` names it. Tests that read the game's own files run only when it is set |
| `RAVANA_HOME` | a folder | `[paths] home`, else `%LOCALAPPDATA%\Ravana` | Ravana's own folder for caches, saves and logs, as `--home` names it |
| `RAVANA_CONFIG` | a file | the first `ravana.toml` found | The settings file, as `--config` names it. The game is handed the file read, for its keys |
| `RAVANA_CONSOLE` | `series-x`, `series-s` | `[game] console`, else `series-x` | The console the game is told it runs on, as `--console` names it: its memory budget, output size and texture layouts follow. An unknown name is refused |
| `RAVANA_OUTPUT` | `auto`, `2160p`, `1440p`, `1080p` | `[game] output`, else `auto` | The size the game makes its picture at; `auto` is the largest the display takes. Only a Series X on the supported build changes size: a Series S keeps its own 1080p |
| `RAVANA_SAVES` | a folder | `data` in Ravana's folder | Keeps the game's saves there instead, and its stored settings too, so test runs never touch your own. The launch screen lists the saves of the same folder |

**The window and the picture**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_WINDOWED` | `1` | off: full screen | Starts the game in a window fitted to the screen at the game's shape; <kbd>Alt</kbd>+<kbd>Enter</kbd> still switches. The launcher sets it for `display = "windowed"` in `[game]` |
| `RAVANA_VRR` | `auto`, `on`, `off` | `[game] vrr`, else `auto` | Whether frames go to the display at a variable refresh: `auto` only where the display's refresh is not a whole multiple of the frame rate, `on` wherever the display has it, `off` never presents between refreshes, though frames that wait for the refresh still go out at a variable refresh while the driver has it on, so a fixed refresh needs it off in the driver too. With `frame_rate = "unlimited"` frames take the variable refresh where the display has one in use, and otherwise go out at once and tear, so nothing holds them to the refresh; `off` still waits for each refresh. The launcher sets it from the file |
| `RAVANA_VRR_DRIVER` | `0` | on | `0` leaves the driver unasked whether variable refresh is on for a display, NVIDIA's through its driver interface, so that the measure of the display's refreshes alone judges it |
| `RAVANA_RAY_TRACING` | `off`, `software`, `hardware` | `[graphics] ray_tracing`, else `off` | How the game's traced light, reflections and shadows are made: `off` sets the game's own settings to leave its traced shadows off and its structures, global illumination and reflections at their lowest quality in every block it applies, its structures not built, while the fill light lights the rooms and reflections the game's traced passes then leave dark; `software` runs the game's own tracing wholly on the shader cores, node tests too; `hardware` builds the game's structures on the host with DXR 1.1 (as `RAVANA_HOST_STRUCTURES=1` does) and runs the walks of the listed trace programs as ray queries on the card's RT cores against them, the fill light off, the programs that resolve traced hits kept, its pipelines warmed apart from the other modes', so the first start with it builds them before play; the game's own ray-tracing settings stay as it sets them, and a listed program whose walks fail a check keeps them, told in the log. With a known build, a line each second tells the game's probe lighting gate, its startup state and the structure builder's dispatches and drops in the second |
| `RAVANA_RAY_TRACING_OFF_DEEP` | `0` | on | With ray tracing off, the game's ray-tracing structures', global illumination's and reflections' quality go to its lowest level beside its traced shadows going off; `0` turns off the shadows alone, which leaves its global illumination and reflections on their traced paths, finding nothing |
| `RAVANA_GAME_SETTINGS` | `key=value` pairs, apart by commas | the game's settings `[game]` holds, else none | Writes the game's own settings, by the keys and values of the tables under [Settings](#settings), into every block of settings it applies, before anything reads them; at the first block the log gives every setting as the game holds it, then each value put in beside the game's own. The launcher sets it from `[game]`. Ray tracing, the output size and the frame rate keep their own switches. A save of the game's settings made meanwhile may keep what was put in: name the game's own value to put it back |
| `RAVANA_LIVE_SETTINGS` | `0` | on | The game's own settings change while it runs: a change made in the in-game menu is handed to the game's settings manager the way its own menu pages hand one over, on the game's own thread, as a copy of the settings in force with the change written in. A setting the game reads at once takes effect in the same frame; one it rebuilds its renderer for waits for the frame reset the game then asks for itself. The log says what was handed over and whether the game took it. With `0`, or a build whose settings code differs from the known one, changes wait for the next start |
| `RAVANA_UPSCALING` | `game`, `dlaa`, `dlss-quality`, `dlss-balanced`, `dlss-performance`, `dlss-ultra-performance`, `fsr-native`, `fsr-quality`, `fsr-balanced`, `fsr-performance`, `fsr-ultra-performance` | `[graphics] upscaling`, else Ravana's choice for the card; `game` for the runtime started on its own | How the picture is brought to the output's size: the game's own upscaler, or DLSS or FSR in a mode. The launcher sets it from the file or, with `upscaling` left to Ravana, to `dlss-performance` on an NVIDIA RTX card with under 12 GB of its own memory whose DLSS files are here, `dlss-balanced` on one with 12 GB or more, and `game` otherwise, and the runtime runs a DLSS or FSR mode once its files are here, AMD's checked for AMD's signature and loaded from their own folder. With DLSS the level-of-detail bias the game's upscaler gives its textures is the one DLSS asks for, the log2 of the scene's width over the output's, where the game takes one more off it, as FSR asks: -0.8 at DLSS Balanced in place of -1.8, 0 with DLAA; FSR keeps the game's. A Series S upscales through the game's FidelityFX path at its own sizes, and there `game` runs DLSS in place of the console's network where its files are here and the card runs it, else AMD FSR where AMD's files are, and the network itself otherwise; `RAVANA_CONSOLE_FSR4` moves the network ahead of AMD FSR or keeps it always |
| `RAVANA_CONSOLE_FSR4` | `1`, `2` | off | Where the console's own upscaler, its FidelityFX network run on the card as it is, answers `game` upscaling on a Series S. Unset, DLSS answers the game's upscale calls where its files are here and the card runs it, else AMD FSR where its files are, and the network only where neither starts. `1` puts the network after DLSS and ahead of AMD FSR, so FSR never answers. `2` keeps the network always, where DLSS would answer too, for comparing the two on one card. A start line tells why DLSS did not answer where something else does |
| `RAVANA_SHARPENING` | a strength from 0 to 1 | `[graphics] sharpening`, `auto` coming to 0; 0 for the runtime started on its own | How much NVIDIA Image Scaling sharpens each picture DLSS makes: above 0, NIS's sharpen-only pass from NVIDIA's NIS SDK 1.0.3 runs behind DLSS in the same list, in its SDR mode at NVIDIA's constants for the strength; 0 runs nothing. The game's upscaler works in high dynamic range, before the game's exposure and tone mapping, where sunlit edges lie far past the 0 to 12.5 NIS's HDR mode is tuned for, so each value NIS reads there is bounded to 0 to 1, x / (1 + x), and each value it writes is opened again, y / (1 - y), held between the least and the most of the pixels around it: flat parts come back as they were and edges are made steeper without a brighter rim. The launcher sets it from the file, the in-game menu changes it as the game runs, and a pass the card refuses, a format it cannot write among them, is named once in the log and left off for the run, the picture staying as DLSS made it |
| `RAVANA_SHARPENING_LINEAR` | `1` | off | NIS sharpens a picture of high dynamic range in NVIDIA's linear HDR mode, unclamped, on the values DLSS made, as before they were bounded, to compare the two |
| `RAVANA_STREAMLINE_DIR` | a folder | `data\redist\nvidia-streamline-v2.14.16` in Ravana's home | Where DLSS's Streamline files are loaded from. `sl.interposer.dll` must carry NVIDIA's valid signature, checked without going online, or DLSS stays off and the game's own upscaler runs |
| `RAVANA_STREAMLINE_LOG` | a folder | none | Streamline writes its own detailed log into the folder |
| `RAVANA_DLSS_PRESET` | `default`, `e`, `f`, `j`, `k`, `l`, `m` | `[graphics] dlss_preset`, else `m` on RTX 40 and 50 and `default` on other cards; `default` for the runtime started on its own | The DLSS model for every mode; `default` lets DLSS pick its own. The launcher sets it from the file or, with `dlss_preset` left to Ravana, by the card's series |
| `RAVANA_DLSS_JITTER` | `x,y`, two numbers | `1,1` | Multiplies the jitter DLSS is given each way, to try the other sign when the picture shimmers |
| `RAVANA_DLSS_MV` | `x,y`, two numbers | `1,1` | Multiplies the motion vectors' scale DLSS is given each way, to try the other sign when moving things smear |
| `RAVANA_DLSS_FG_CAMERA` | `0` | on | While DLSS Frame Generation runs on the supported build, it is given the game's own camera, read from the game's view record as each upscale call is recorded: the camera's projection, place and axes, and the motion of its clip space since the camera of the frame before, worked out in double precision. A camera is taken only when its axes are of length one and at right angles and its planes and field of view are the upscale call's; frame generation's line counts the frames given it and those whose camera was not read or not taken, which keep the stand-in camera, and a frame with no camera before it starts generation's history again. `0` keeps the stand-in camera at the origin, whose motion lies in the motion vectors |
| `RAVANA_DLSS_FG_MARKERS` | `0` | on | While DLSS Frame Generation runs, its latency markers stand where the game's frame loop does what they name: the game's present call ends its frame's render submission, the call's return starts the next frame's simulation, and the game's next frame start or submission ends that simulation and starts its render submission; Ravana's present sets its present start and end and anything of its frame still missing, each marker with a token of its own. Frame generation's line counts the frames the game's side marked and those the present did. `0` sets every marker at Ravana's present, as before |
| `RAVANA_DLSS_REACTIVE` | `0` | on | `0` leaves the game's reactive mask out of what DLSS reads |
| `RAVANA_RENDER_GRID` | `0` | on | DLSS and FSR take the scene at a size on 16-pixel lines: the game's size for the mode, down to the last line at or below it, so the game's targets of a half, a quarter and a sixteenth of the scene come out whole and of one size. DLSS Balanced at 2560x1440 draws 1472x832 rather than 1484x835, whose odd rows gave its half-size targets two heights. DLSS Quality and Balanced and every FSR mode below native go on the lines; DLSS Performance and Ultra Performance keep the one size DLSS takes for each, and DLAA and native the output's. The launch screen shows the sizes drawn. `0` keeps the game's own size |
| `RAVANA_FRAME_GENERATION` | `off`, `dlss-2x`, `dlss-3x`, `dlss-4x`, `dlss-5x`, `dlss-6x`, `dlss-dynamic`, `fsr-2x` | `[graphics] frame_generation`, else `off` | Frames made between the game's own, and how many are shown for each it draws. The launcher sets it from the file, held to what the card's series makes (two on RTX 40, none on older cards), and the runtime takes it once frame generation runs. DLSS's is given copies of the depth and motion vectors the upscaling read, the picture without the game's interface where Ravana has it, and the interface itself, which it lays back over the frames it makes, so text and the map stay sharp. FSR's is given the same copies of the upscaling's depth and motion vectors with its camera at each present, through a swap chain AMD's FidelityFX makes for the window, its pacing set so no core is kept spinning; a present with no upscaling since the last is shown alone |
| `RAVANA_GENERATION_BLUR` | `1` | off | While DLSS Frame Generation runs, gives the game its motion blur strength divided by the frames shown for each one drawn, as NVIDIA asks, so frames made between the game's own carry less blur. Off by default: the game keeps its settings where it saves them, so saving its settings while generation runs could keep the divided strength as yours |
| `RAVANA_LOGO` | `0` | on | `0` leaves Ravana's logo off the start screen |
| `RAVANA_VRAM_BUDGET_MB` | MiB, 2048 or more | what Windows grants, or `[graphics] vram_limit` | Caps the card memory Ravana plans for, to leave room for other programs or to try a smaller card |
| `RAVANA_HELD_LEVELS` | `0` | on | A streamed texture's copy on the card holds only the detail levels from the first one its views show. `0` keeps every level, which takes more card memory |

**Pipelines**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_PIPELINE_WORKERS` | 1 to 64 | two thirds of the logical processors, 2 to 16, or three quarters, 2 to 8, with 32 GiB of memory or less | How many background threads build pipelines, besides two for passes over the whole screen. Lower it if building makes the game stutter |
| `RAVANA_HOLD_WORKERS` | `0` | on | While the loading screen is held for pipelines, on a first start or by `RAVANA_PHASES_HOLD`, more background threads join those `RAVANA_PIPELINE_WORKERS` gives until three quarters of the logical processors build pipelines, a quarter of them at most on the slowest ones, and they stop once the hold ends. `0` leaves the hold to the usual threads |
| `RAVANA_SCREEN_WAIT_MS` | milliseconds | 10000 | How long a frame waits in all for passes over the whole screen whose pipelines are still building, as the game may draw such a pass only once. |
| `RAVANA_COMPUTE_WAIT_MS` | milliseconds | unset: dispatches share the 500 ms of `RAVANA_PIPELINE_WAIT_MS` | Gives a frame's dispatches a wait of their own for pipelines still building, as the game may run a compute pass only once; `0` never waits. |

**Stability and reports**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_TITLE_WATCHDOG` | `1` | off | Leaves the game's own hang watchdog alone, so the game ends itself after any 30-second stall, a long pipeline build included. Ravana otherwise tells it to quit, on the supported build |
| `RAVANA_DRED` | `0` | on | Keeps Direct3D 12's removal records, so a lost graphics device is logged with whether it hung or faulted, how far each list got and the page it faulted on. Set it before reproducing a device-removed crash for a report |
| `RAVANA_D3D12_DEBUG` | `1` or `2` | off | Turns on Direct3D 12's debug layer, from Windows' optional Graphics Tools, which checks every call: what it refuses is logged after each submission, and the first error goes into the crash report, naming the call when the device was removed over one. Runs far slower; with `2` the layer also checks the card's work as it runs, its GPU-based validation, slower still |
| `RAVANA_AFTERMATH` | a folder | off | Has NVIDIA's Nsight Aftermath keep the graphics driver's own dump of a lost card in that folder, a relative one in Ravana's home: `ravana-<pid>-<date>_<time>.nv-gpudmp`, its decode as a `.json` of the same name and the shaders' line tables as `shader-<id>.nvdbg`, which Nsight Graphics opens together. The crash report then names the files and the fault in one line: its kind, the card address, the resource there by Ravana's name for it, still alive or already destroyed, and the shaders at work. Needs an NVIDIA card and NVIDIA's `GFSDK_Aftermath_Lib.x64.dll` (`ravana get aftermath`); the driver then builds every shader with its line tables and tracks every resource, so shader builds and loading are slower. Unset, nothing of NVIDIA's is loaded |
| `RAVANA_AFTERMATH_PATH` | a folder | beside `ravana.exe`, else `data\redist\nvidia-aftermath-2026.3.0` in Ravana's home | Where `RAVANA_AFTERMATH` loads `GFSDK_Aftermath_Lib.x64.dll` from. It must carry NVIDIA's valid signature, checked without going online, or the dumps stay off and the log says why |
| `RAVANA_STACKS` | seconds after the start, comma-separated | off | Logs every thread's stack at that time, every thread's line kept, named by module and offset as crash reports are, to see where a game that stopped moving waits |
| `RAVANA_CAPTURE` | frame numbers, comma-separated, such as `30,60,120` | none | Saves the frames shown at those numbers as PNG files in the logs folder, and logs a hash of each and whether it is all one colour. |
| `RAVANA_CAPTURE_EVERY` | a number of frames | `0`: none | Also saves every n-th frame. Shows when a black or frozen picture starts |
| `RAVANA_CAPTURE_TARGETS` | any value but `0` | off | Each saved frame also saves every texture it rendered to, held depth in, wrote or copied into, as PNG files beside it, in the order first written, scaled to show what they hold, and a list of its calls with what each one binds and reads: tables, constants, and every view by format, size, levels and slices, buffers by address; each indirect execution's first record is also read back, as title memory held it, as the card held it and as the clamp let it run; and `frame-<process>-<frame>-nonfinite.txt` counts the NaN and infinite texels of each texture, naming the first that holds any, in the order first written, with the call that first wrote it. Copying them back stalls the frame |
| `RAVANA_CAPTURE_AT` | programs' short hashes, comma-separated, as the calls list names them | none | With `RAVANA_CAPTURE_TARGETS`, each draw or dispatch of a saved frame whose pipeline has one of those programs also saves, just before it and just after it, every texture it reads or writes and the targets it renders to, with the stencil of depth textures, as PNG files named by the call, so what a pass found and what it left can be told apart. Copying them back stalls the frame |
| `RAVANA_CAPTURE_WORLD_AFTER` | frame counts, comma-separated, such as `30,80` | none | Saves the frames that many frames after the first frame of 1,000 draws or more, so captures of two runs land at the same point of play whatever frame it starts at |
| `RAVANA_CAPTURE_WORLD` | a number of frames | `0`: none | Saves the frame after every n-th frame of 1,000 draws or more, up to 24 of them, so captures land in play whatever frame it starts at |
| `RAVANA_CAPTURE_BURST` | `seconds,frames`, such as `100,30` | none | Saves that many frames in a row as PNG files in the logs folder, from the first shown at or after that many seconds after the game opens its input, the clock `RAVANA_PRESS` counts from, at most 120, so a scene can be measured for flashing frame to frame with `ravana-bench flicker`. Each frame kept waits for the card |
| `RAVANA_FRAME_RECORDS` | `1` | off | Keeps a record of what each frame cost, from one present to the next, and writes every frame shown 100 ms or more after the one before, with the two frames before it, each once, a line a frame, to `frames-<process>.tsv` in the logs folder: the frame, its present gap, and for the submitting line's work, the streams of the game's list calls applied on Ravana's threads, the relay's waits for the card, the draws and dispatches waiting for their pipelines, the scratch descriptor slots waited for, the memory made resident, the card's mappings waited for, the streamed levels' drains and the write watch's kernel calls in submissions, each the count, the milliseconds in all and the longest, then the calls dropped by why. For finding what makes a long frame; off, nothing is counted |
| `RAVANA_FRAME_WATCH` | `0` | on | Measures every picture the game presents, on the card in the present's own list, about 10 microseconds a frame: 64 columns by 36 rows of its pixels in six bands from the top, read back a few frames later and never waited for. A frame of 1,000 draws or more that turns mostly black, in the whole picture or in its upper third where the sky is, right after three normal ones, or that holds NaN or infinity right after three that held none, is logged in one warning: the frame, what fell and by how much, the bands' light before and now, and the exposure the game's upscale call gave. The first such frame in a minute, at most three a session, has the frame after next saved whole, as `RAVANA_CAPTURE_TARGETS` saves one, which stalls that frame. While DLSS or FSR answers the game's upscaling, whose call names the game's depth, the watch reads that depth at the same points too: the sky is the points whose depth is exactly 0, the pixels the game's sky pass fills, and a frame whose sky keeps a fifth of its light or less while it holds its share of the picture, after three frames that showed it lit, is logged and saved as the sky's fall, whatever the light of the rest; each such fall within a minute of the one before lets the session save one more, up to ten. Every warning names the calls dropped by why since the frame before. `0` turns the watch off |

**Input**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_PROMPTS` | `keyboard`, `controller` | `[controls] prompts` | Pins whose buttons the prompts show, whatever the setting says |
| `RAVANA_NO_CAPTURE` | `1` | off | Never keeps the pointer in the game's window |
| `RAVANA_KEEP_ACCESSIBILITY` | `1` | off | Leaves the Sticky Keys shortcut on while the game runs |
| `RAVANA_INPUT_TRACE` | `1`, `2` | off | `1` logs each change of situation with the signals behind it, each pad the keys make and how long the game took to read it, changes of device and the screens shown, and while the mouse turns the camera itself a line a second of the frames it turned, its counts and the degrees turned; `2` also the game's own input values for menus and the pointer. Keys are never logged by name |
| `RAVANA_MOUSE_CAMERA` | `1` | off | The mouse turns the game's camera itself, one to one, on the supported build: each frame the game's look input fills a camera's turn from the stick, Ravana adds the mouse's motion since the last frame, as `[controls.mouse]` scales it and slowed by the camera's zoom as the stick is, with no top speed and nothing lost at a low frame rate. While the mouse moves the camera counts the player as looking around, as with a held stick, and in a vehicle, for as long as `recentre` says, the game's swing back is held, so the camera stays where the mouse put it. On the wheels, in menus and on the map the mouse does what it did, and while no camera has asked for a turn for two seconds, as in a cutscene, it pushes the right stick. Off until a run proves it; meanwhile the mouse pushes the right stick |
| `RAVANA_PROMPT_TRACE` | `1` | off | Logs each hint the game draws while the keyboard and mouse are in use, once for each hint, button, situation and key: the game's own input the hint names when it names one, the button the game drew, the situation the keys follow, the key shown, and whether that key is the input's action's or the button's |
| `RAVANA_PRESS` | presses such as `A@12,key:Enter@46,mouse:Left@52+0.5` | none | Presses at set seconds after the game opens its input, for runs nobody sits at: pad buttons, sticks (`LS-Up`, `RS-Down`) and triggers (`LT`, `RT`), keys (`key:`), mouse buttons (`mouse:`), the wheel (`wheel:Down*3`) and motion (`move:+300,0`). After `+` comes a hold in seconds |

**Logs**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_LOG` | a filter, such as `debug` or `info,pipelines=debug` | `info` | How much the game's log file gets. Set it when a bug report asks; the panel stays as it is |
| `RAVANA_LOG_ALL` | anything but `0` | off | Keeps every line. Otherwise a place that logs the same line over and over is held to four lines a second after a burst of 64 |
| `RAVANA_PANEL_COPY` | a file | none | Writes each frame of the launcher's panel to that file without colour, for checking the panel from a script |

</details>

<details>
<summary><b>The runtime</b></summary>

**The card and the display**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_ADAPTER` | text in the card's name, any case | the card with the most video memory | Picks the graphics card whose name holds the text, on a PC whose largest card is the wrong one. A name no card has falls back to the largest |
| `RAVANA_DISPLAY_MODE` | `<width>x<height>`, 640x360 to 7680x4320 | `3840x2160` | The resolution the game is told its display has. For testing; the output size is `RAVANA_OUTPUT`'s |
| `RAVANA_DISPLAY_REFRESH` | 61 to 240 (Hz) | 60 Hz alone | Adds a second refresh rate beside 60 Hz to the display modes the game is told of. For testing |
| `RAVANA_HDR_INFO` | `1`, or `<darkest>,<brightest>,<brightest full screen>` in nits | the game's own range | The display range the game is given when it asks for HDR; `1` gives 0.01, 1000 and 1000. Frames are still presented in SDR |
| `RAVANA_HDR_ENABLED` | `1` | off | Tells the game its HDR request succeeded, though frames stay SDR. For tests |
| `RAVANA_KEEP_AWAKE` | `0` | on | `0` lets Windows sleep the PC and the display while the game runs. They stay awake by default, as a controller alone does not reset Windows' idle timer |
| `RAVANA_OVERLAY` | `0` | on | `0` turns Ravana's in-game panels and menu off: <kbd>F1</kbd> to <kbd>F4</kbd> then show nothing. Hidden, the panels cost the game nothing either way |
| `RAVANA_OVERLAY_SIZE` | `small`, `medium`, `large` | `[overlay] size`, else `medium` | How large the in-game panels' text is: `medium` is the size of text at the display's own scale in Windows (about 3.5 mm a line on a 16-inch 2560x1600 laptop at 150 to 175 per cent), `small` a little smaller and `large` a little larger. The panels shrink together to fit the screen, never below ten points |

**Frames and pacing**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_FRAME_INTERVAL_MS` | milliseconds, 0 to 1000, fractions allowed | the game's own; `frame_rate` in `[game]` sets 25 for 40, 16.667 for 60, 11.111 for 90, 8.333 for 120 and 0 for `"unlimited"` | The time between frames, the game's own frame-rate reads changed to match. The game measures time itself, so a shorter interval raises the frame rate without speeding the game up; `0` waits for nothing |
| `RAVANA_FRAME_INTERVAL_US` | microseconds, 1000 to 1000000 | unset | The same interval in microseconds, used only when `RAVANA_FRAME_INTERVAL_MS` is unset. It paces frames but leaves the game's frame-rate reads alone |
| `RAVANA_TITLE_FPS` | a rate, 0 to 1000, or `off` | 1000 divided by the interval | The rate the game's frame-rate reads are given under `RAVANA_FRAME_INTERVAL_MS`; `off` leaves them alone |
| `RAVANA_LATE_WAITS` | `1` | off | A frame wait whose tick has already passed sleeps to the next tick instead of ending at once. For strict pacing tests |
| `RAVANA_TEARING` | `0` | on | Frames may go out between refreshes where pacing asks for it. `0` always waits for the refresh |
| `RAVANA_FIRST_HOLD` | `0` | on | On a first start, with no pipelines known yet, frames are drawn but not shown while 64 or more pipelines wait to be built, for two minutes at most, so the loading screen stays up instead of black frames. `0` shows every frame |
| `RAVANA_GPU_LOAD_MS` | milliseconds | 0 | The GPU times the game reads are written once a frame's work is done, so each start and end pair says the card took no time. A number makes each pair span that long, to test what the game does with a busy card |
| `RAVANA_EFFICIENCY_MODE` | `1` | off | Lets Windows run the game in efficiency mode. Ravana otherwise opts out, so the game runs at full speed |
| `RAVANA_PROCESS_PRIORITY` | `normal` or `0` | above normal | Keeps the process at normal priority. Above normal stops a busy program from starving the game's streaming thread |
| `RAVANA_TITLE_PRIORITIES` | `0` | on | `0` leaves the game's threads at the priorities they ask for. By default a thread asking for idle up to lowest gets below normal, as on a busy PC such a thread ran about once in four seconds |

**Pipelines**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_PIPELINE_BOOK` | `0` | on for every game the launcher starts | Records every pipeline the game creates in `known-shaders.bin` and `known-pipelines.bin` beside the pipeline library, for `ravana warm` to build ahead. `0` stops the recording |
| `RAVANA_PIPELINE_WAIT_MS` | milliseconds | 500 | How long a frame waits in all for graphics pipelines still building, passes over the whole screen aside; a draw whose pipeline is not ready by then is left out of that frame. Lower it for less stutter, at the cost of missing draws |
| `RAVANA_PIPELINE_WAIT_FIRST` | `1` | off | A draw waits for a pipeline still building only in the frame the pipeline was first asked for in, within that frame's waits (`RAVANA_PIPELINE_WAIT_MS`, `RAVANA_SCREEN_WAIT_MS`); in every later frame such a draw is left out at once, rather than holding the threads that apply the game's list calls frame after frame |
| `RAVANA_PIPELINE_WAIT_SHARED` | `0` | on | One pipeline wait takes all that is left of the frame's wait, so other threads of the frame do not wait too. `0` counts only the time each wait took |
| `RAVANA_PIPELINE_LOWEST` | `0` | on | Pipeline workers run at the lowest priority. `0` runs them below normal, building faster at the game's cost |
| `RAVANA_PIPELINE_SLOW` | `0` | on | Pipelines an earlier run took a second or more to build are built by at most a quarter of the workers at once. `0` lifts the limit |
| `RAVANA_PIPELINE_RUSH` | `0` | on | A pipeline draws have waited 30 seconds for goes to the front of the workers' queue, with a worker more while all of them are busy, and its draws are left out until it is built, so the threads recording the game's frames never build one. `0` has the waiting draw build it itself, which holds the frames for as long as that takes |
| `RAVANA_RESIDENCY_LIMITED` | `1`, `0` | on with 32 GiB of memory or less | Forces the rules of a PC with little memory on or off: how many pipeline workers run, and texture uploads held to 128 MiB a window (`RAVANA_UPLOAD_STAGE_MB`) |
| `RAVANA_EARLY_ALL` | `1` | off | Starts building every pipeline as the game creates it, not only those earlier runs drew with |
| `RAVANA_PHASES_HOLD` | `0` | on | When the game makes its render phases, once after the start press, it waits as well until no pipeline is queued for building, for `RAVANA_PHASES_HOLD_S` seconds at most, so the world starts with the pipelines earlier play drew with built and its first frames neither wait for one nor drop a draw; the loading screen stays up meanwhile, and the log says how many pipelines the phases created, how many of them were started at once, and how many were queued, built and left |
| `RAVANA_PHASES_HOLD_S` | seconds | `300` | The longest the render phases' hold lasts |
| `RAVANA_LIBRARY_STATIC_SAMPLERS` | `0` or `1` | those whose samplers the list places | Which pipelines whose root signatures hold static samplers go into the pipeline library. By default those whose samplers are all in `static-samplers.txt`, which every process makes first and in its order, so each sampler has the same place in the driver's table everywhere; their places are part of the name they are kept under. `1` lets every one in, `0` none, as the driver numbers such samplers in the order each process makes them |
| `RAVANA_LIBRARY_SAVE_BUSY_S` | seconds | 180 | How often the pipeline library is saved while pipelines are still waiting to be built. It is also saved when they are all built, at most every 20 s, and when the game ends. A save holds up the pipelines being kept while it writes. A library past 256 MiB, which each save writes whole, is saved only when they are all built, at most every 3 minutes, and when the game ends, so a game that crashes keeps what it built up to then |
| `RAVANA_LIBRARY_CAP_MB` | MiB | 1536 | The pipeline library stays when Ravana's translator changes, as every pipeline is kept under a name made of its own programs and state, so it grows. Past this size, and half as much again as the last time, the warm's last stage makes it again from the pipelines its books say were built, and the library then holds only those |
| `RAVANA_SAMPLER_ORDER` | `0` | on | Every process makes static samplers in the order kept in `static-samplers.txt`, so the driver's cache finds the pipelines `ravana warm` built. `0` turns this off; `ravana warm` reads it too |
| `RAVANA_LEAVE_OUT` | short hashes of programs, 16 hex digits each, comma-separated; empty or `none` for none | `02384a60fda6f2d0,731a39171b568298` | Pipelines with a program the list names are never built, and their draws and dispatches are dropped, in place of the default two: a heap-compaction pass that costs 11.85 ms of the card's time a frame, and a heat-haze pass that reads distances the glass pass spoils. List the defaults too to keep them out |
| `RAVANA_RUN_LEFT_OUT` | short hashes of programs and sets, comma-separated: `heap-relocation`, `heat-haze`, `listed`, `resolves`, `probe-rays`, `all` | none | Lets programs run again that a rule leaves out: those the list names (the two defaults by their own names, or every one with `listed`), the hit resolves left out while no structures are built (`resolves`, or one by its hash), the screen probes' rays switched off. A longer meter line tells the pipelines left out that calls asked for and the calls a frame each rule left out |
| `RAVANA_RT_RESOLVE` | anything but `0` | off | Keeps the programs that resolve the hits of traced rays, left out while no structures are built, neither by the game's structure builder nor on the host |
| `RAVANA_BVH_BUILDER` | `1` | off | Lets the game's ray-tracing structure builder run, all or none: its programs run only once every one of them has a PC pipeline, all made at its first dispatch, and a dispatch of it that cannot be bound rests it for that frame and the next. Off, its draws and dispatches are dropped, and the programs that resolve traced rays' hits are left out unless `RAVANA_RT_RESOLVE` keeps them; the game's own node tests then miss, as `RAVANA_NODES_MISS` says |
| `RAVANA_NODES_MISS` | `0` | on | While the game's structure builder does not run, its structures are never built and their memory holds whatever was there, so a walk of it finds stray hits and brings back stray light: every node test of the game's own walks then misses at once and reads nothing, and each walk ends at its first node. The pixels' shadow rays, traced from what the shadow maps leave in shade, meet a stand-in triangle near their end instead, their walks starting at a stand-in box whatever the structure's memory holds, so shaded places stay shaded rather than lighting up in dots. The walks of the shaders Ravana lists for its ray queries are skipped as over empty structures, reading nothing of them. Walks that run as ray queries against structures Ravana builds are not touched. Part of the translation: a change translates the shaders again. `0` walks whatever the memory holds, as before |
| `RAVANA_SKIP_BVH_SKIN` | `1` | off | While no ray-tracing structures are built (neither the game's builder nor host structures, nor the resolves kept by `RAVANA_RT_RESOLVE`), the game's pass that skins the vertices its structures are built from, which it records every frame without asking, runs nothing; wherever structures are built it runs as the game has it. Settled once the card is known, on the supported build, its code checked first. Off until runs show it right |
| `RAVANA_HOST_STRUCTURES` | `1` | off | Builds the game's ray-tracing structures with DXR 1.1 in Ravana's own card memory as the game records them: bottom levels from its triangles, the console's packed indices and quantised positions unpacked on the card first, top levels from its instances, updates in place, rehydrates and copies, each ending when the game gives its memory back. Ray tracing `hardware` builds them without this switch and traces against them; a lifted program's structure view binds the top level built at its address, or an empty one. Nothing is built on a card below DXR 1.1 or with ray tracing off; the log tells builds, binds and refusals |
| `RAVANA_RT_POSITIONS_MB` | 1 to 4095 | 1024 | The most card memory, in MiB, Ravana's copies of the triangles of the structures it builds may take, which lifted programs read their hits' corners from, and of each top level's instances. The copies take it 4 MiB at a time as they need it: always up to a sixteenth of the line texture copies are kept under, which the texture copies give way to, and past that only while the card's use stays under that line; a structure whose copy finds no room is built without one, its hits' corners read as zeros |
| `RAVANA_RT_BUILDS_PER_FRAME` | a count; `0` | 256 | With host structures and `RAVANA_RT_COST_BUDGET=0`, the most builds and rehydrates of bottom levels a frame gives the card, with at most 64 MiB of the indices and positions they read and at most 2,048 updates; the rest wait, oldest first, for the next frame's calls, the instances naming one name none meanwhile, so a whole area streaming in never makes one submission that keeps the card busy past the two seconds Windows allows once the game's window leaves the front. A frame's first build always goes, a copy of one waiting has it built at once, and top levels never wait. `0` gives every build at once, with the cost budget too |
| `RAVANA_RT_COST_BUDGET` | `0` | on | With host structures, a frame gives the card at most 6 ms of the time its structure work is estimated to take: a bottom level built whole 15 us and 20 ns a triangle, an update 5 ns a triangle where a structure built for updates stands at its source, a top level 50 ns an instance, a copy or a compaction its bytes at 20 GB/s; top levels, the game's copies and Ravana's own compactions always go but are counted. A bottom level past what is left waits, oldest first, for a later frame, unless no bottom level went yet that frame, when one of up to 250 ms goes alone; one estimated past 250 ms is not built, refused and told. A level's builds go in chunks of at most 64 builds, 32 MiB of scratch and 8 ms of estimate with a wait between them, every chunk's scratch from the start of one buffer. Each chunk's time on the card is measured: the ratio of measured to estimated, at least 1, is learnt an eighth at a time and multiplies every estimate after it; a chunk past 100 ms halves the frame's share for 10 s and is told, and a build that alone kept the card past 250 ms is not built again that run, the instances naming it naming none. Each list counts its structure work's estimate for the submission line. `0` gives `RAVANA_RT_BUILDS_PER_FRAME`'s counts instead, a level's chunks 64 builds each, nothing measured |
| `RAVANA_RT_HOST_SCRATCH` | `0` | on | Where the card answers DXR, the sizes the game asks of a structure before building it tell the host's own scratch for its build and for its update beside the host's size, remembered for the structure's shape, so the game's batching of builds by the scratch it holds paces them as against a builder that needs it; Ravana builds with scratch of its own either way. `0` tells 256 bytes of scratch for both, as before |
| `RAVANA_STRUCTURE_PACING` | `0` | on | With host structures, the submission line keeps the card's time the ray-tracing structure work of its submissions is estimated to take to 50 ms: submissions are prepared together only while their structure work stays within it and neither holds an item estimated past it, which goes to the card alone once every flight in the air has landed, and a submission whose structure work would take that of the flights in the air past it waits for them to land first. A line a second tells the most work in the air, the waits with their milliseconds and the longest, those for an item alone, and the submissions not prepared together; the flights' line counts the waits as structure |
| `RAVANA_RT_OWN_COMPACTION` | `0` | on | With host structures, the bottom levels the game builds neither for updates nor to be compacted are built to be compacted and copied compacted once the card has written their compacted size, at most 64 a call; top levels built after that name the smaller copy and those built before keep the old one alive. `0` keeps them as built |
| `RAVANA_ORDERED_NAMES` | `0` | on | With host structures, what a list does to them, a structure built, copied or compacted at an address or taken out there, is seen by other lists only once Ravana sends the list to the card, in the order it sends lists, and a top level's table of the bottom levels its instances name is filled then, so no top level names a bottom level the card builds after it; a dispatch recorded before the list building its top level again is sent reads the one standing before. Every full build and copy takes memory of its own, as lists sent before may still read the old. The line of what goes ahead of a submission tells the milliseconds a frame spent sending them. `0` changes them as the game records the work, as before |
| `RAVANA_RAY_LIFT` | `0` | on | With ray tracing `hardware`, keeps every listed trace program's walks of the game's structures, the host structures still built and bound, to tell a fault in the builds from one in the queries |
| `RAVANA_ACTIVATE_RAYS` | `0` | on | `0` leaves out the pass that activates the screen probes' rays, its dispatches dropped |
| `RAVANA_WARM_LIBRARY` | `1` | off | A `ravana warm` process keeps the pipelines it builds in the pipeline library and saves it when it ends, so a start loads them from there. For the one process that fills the library |
| `RAVANA_WARM_NAMES` | `0` | on | The warm finds the pipelines it built before by their names, made of their programs, root signatures and states with nothing compiled, kept in `built-pipelines.txt` for this card, driver and game folder: a new Ravana, translator or ray tracing mode then builds only the pipelines whose bytes changed, and records of one pipeline are built once. The first book with pipelines found so builds up to 20 of them first, and builds them all when a fifth of those build slowly, as when the driver's own cache was cleared. `0` builds every record not marked for this translator and mode |
| `RAVANA_WARM_AS_START` | `1` | off | `ravana warm` builds what a start's warm before play builds, and nothing more, without starting the game: for timing the warm a start makes |
| `RAVANA_WARM_THREADS` | count | every logical processor | The threads a process of the warm serves on; the warm sets it for each one: every logical processor to name records, 8 for each of its builders, fewer when `--jobs` or the battery asks for fewer compiles, and 2 while the game plays |
| `RAVANA_WARM_KEEP` | `0` | on | The warm's last stage puts every pipeline it built and the pipeline library does not hold yet into the library, one process making them again from the driver's cache and saving the library once, so a start loads them from there. `0` leaves the library to the pipelines play makes |
| `RAVANA_WARM_DURING_PLAY` | `1` | off | While the game plays, what the warm before play left of the pipelines the game ships is built in the background, those earlier play asked for first and the slowest first among them: one builder on two threads, below every other program, on the efficiency cores at their lowest clocks, given a pipeline at a time and none while the game's frames fall behind, ended at once as the game ends. Off, they are left to the next warm |
| `RAVANA_WARM_ONLY` | `1` | off | `ravana run --plain` ends after the warm before play and starts no game, to check what a start builds on a home |
| `RAVANA_WARM_QUIET` | `1` | set by the warm while the game plays | A warm process runs on the efficiency cores at their lowest clocks, so it never takes a core from the game |
| `RAVANA_WARM_SHIPPED` | `0` | on | `ravana warm` and the warm before play also build the pipelines the game ships, with no earlier run, from books written once for each build of the game: every compute pipeline of its shader archive and executable, and the graphics pipelines of its pipeline pack, of which the warm before play builds only those play asks for: earlier play's, and on every PC those a new game's first minutes and the story beyond them ask for, so a first start builds before play what its play asks for, and never waits for them all; of the book of created pipelines it builds those too once play has recorded the book. A pipeline two books hold is built once. Before play every book's pipelines are counted together, in one count on the run's panel |
| `RAVANA_RECORD_BOOK` | `1` | off | The game records the book of pipelines and closes itself, once the book has taken nothing new for 20 s after the first frame or after 4 minutes. `ravana warm` sets it when the book is empty, so a warm on a cleared cache needs no play first |
| `RAVANA_REPLACE` | `0` | on | Programs of Ravana's own, built in, take the place of the translations of some of the game's slowest programs: each does its program's work as the console's code does it, written to run well on a PC card, and is taken only for the translation it was written against, so one whose translation now declares another interface, binds otherwise or runs another group is left out, with the log saying why. Only on a card whose view heap holds a million views, as NVIDIA's does. `ravana warm` builds the pipelines again whenever the set changes. `0` runs every translation as it is |
| `RAVANA_D3D12_BACKGROUND` | `0` | the driver's choice | `0` turns off the driver's background shader compiling, to measure frame times without it |
| `RAVANA_ROOT_SRV_DIRECT` | any value | off | Binds the game's root shader-resource and unordered-access views as root views instead of tables of one view; reads past a buffer's end then no longer give zeros, and a draw or dispatch whose view has no copy is dropped. For diagnosis |

**Light**

While the game's ray-tracing structure builder is off, the game's rays find
nothing, and the light they would have brought is filled in from an estimate
Ravana works out from the light the visible surfaces send out.

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_AMBIENT` | a share above 0; `0` or `off`; `constant:` and a level | `[graphics] dark_areas`, else 0.8; off when nothing sets it | The share of the estimate places get where the game's traced light found nothing, raised after the game resolves it, or an even light of that level shaded in creases; `off` leaves the game's own light. The sky is never raised and lends no light to what stands before it: a place takes the estimate only from points of the same surface, within 3 m or a twentieth of its distance, so a frond, a wire or a far rim against the sky or a far wall keeps the game's own light, and the depth is read with the game's own near plane and field of view. The estimate takes what a place's surroundings send towards it as seen from there: a surface's own plane and the far side of a figure lend it next to nothing, so the underside of an arm over sunlit ground takes the ground's light, never more than the share of it. The game's own light is held under four times the estimate, as without rays its sky light reaches under roofs and indoors, but never below the share of the sky the place sees, of eight ways spread over its surface those that reach the sky on the screen, so open ground under the sky keeps the game's light however dark what is around it. The creases' ring and where the estimate is read are turned and moved at each pixel by interleaved gradient noise, which the upscaler averages away, so neither leaves a pattern on the screen. Off whatever it says where Ravana builds the game's structures (ray tracing `hardware`, or `software` with `RAVANA_HOST_STRUCTURES=1`, on a card with DXR 1.1), as the game's own traced light then reaches those places, and under `RAVANA_GI_FALLBACK=1` unless `RAVANA_AMBIENT_FALLBACK=1`, as the game's fallback light does. The launcher sets it from the file |
| `RAVANA_AMBIENT_FLOOR` | a level above 0, up to 2 | off | A floor of light every place gets after the game resolves its diffuse light: an even, slightly warm light of that level, shaded in creases as the estimate is, which the estimate then adds to, so a room nothing on screen lights, at night, is still seen in its shapes and corners. Only while the game's structures are not built on the host, as with ray tracing off, and not under the game's fallback light. Off until runs show it right |
| `RAVANA_AMBIENT_AIR` | a multiple above 0 | 1.5 from the launcher; off when nothing sets it | Holds the light the air scatters under that multiple of the light around, as without traced rays the air of a room takes the sky's light. Off where Ravana builds the game's structures, or under the game's fallback light |
| `RAVANA_AMBIENT_SPECULAR` | `<share>` or `<share>,<sky>`, the sky 0 to 1 | 1 from the launcher; off when nothing sets it | Reflections whose rays found nothing take that share of the estimate along the reflected direction in place of the sky; `<sky>` keeps that much of the sky's light, made no brighter than the estimate. A reflection texel keeps the sky only where every pixel it covers shows the sky. Off whatever it says where Ravana builds the game's structures, or under the game's fallback light |
| `RAVANA_AMBIENT_SPECULAR_ALPHA` | `0` | on | `0` leaves the reflections of see-through surfaces as the game made them |
| `RAVANA_AMBIENT_SHADE` | `<strength>,<metres>` | `1,0.6` | How dark the estimate makes creases and how far around a point it looks for them; a strength of 0 leaves creases out |
| `RAVANA_AMBIENT_ONCE` | `1` | off | The estimate counts only the game's own light, not the estimate's own light that lit surfaces send back, which brightens pale rooms |
| `RAVANA_GI_FALLBACK` | `1` | off | Where no ray-tracing structures are built to trace against (neither the game's builder nor host structures, nor the resolves kept by `RAVANA_RT_RESOLVE`), the game is told its structures do not stand, so its light takes its own fallback programs, which trace none, instead of walking empty structures, and the loops that resolve traced hits skip their work; its traced shadows and reflection traces go too. Settled once the card is known, on the supported build, its code checked first. The fill light then stays off unless `RAVANA_AMBIENT_FALLBACK=1`. Off until runs show it right |
| `RAVANA_AMBIENT_FALLBACK` | `1` | off | Keeps the fill light on beside the game's fallback light under `RAVANA_GI_FALLBACK=1` |

**Copies of the game's memory for the card**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_CARD_BUFFERS` | `0` | on | Copies of the game's memory that shaders read most get a buffer in video memory beside the one in system memory. `0` has shaders read the system memory copies: slower, but lighter on video memory |
| `RAVANA_CARD_BUFFERS_MB` | MiB; `0` for none | by the card's budget: up to 12 GiB, 18% of it, 512 to 2048; under 20 GiB, 2048; above, a quarter, up to 8192; 512 when the budget is unknown | The most all such card buffers take together. Lower it when textures run short of video memory |
| `RAVANA_CARD_BUFFERS_MIN_MB` | MiB, 1 or more | 64 KiB, every copy | The smallest copy given a card buffer. Raise it on a card short of memory |
| `RAVANA_CARD_BUFFERS_MIN_KB` | KiB | 64 | The same in KiB, for sizes under a mebibyte; above 0 it replaces `RAVANA_CARD_BUFFERS_MIN_MB` |
| `RAVANA_CARD_ALL` | `1` | off | Gives every copy a card buffer however small, within the other limits |
| `RAVANA_CARD_ROOM_FOR_BUFFERS` | `0` | on | Card buffers are granted until the card is 97% full, and texture copies leave room for those not made yet, up to 1 GiB less those made or turned down. `0` stops them at 80% and keeps no room, leaving more for everything else |
| `RAVANA_CARD_WINDOWS_MB` | MiB; `0` for none | none under an 8 GiB budget, else 9% of it, up to 1024 | The most that card buffers for copies outside buffer objects take together |
| `RAVANA_WINDOWS_MAPPED` | `1` | off | On a card with GPU upload heaps, a copy of the game's memory outside buffer objects lies in the card's own memory, which the processor maps and writes, while the card has room: shaders read it at the card's speed rather than over the bus, and it takes nothing of the PC's memory and needs no card buffer or sends. Off until runs show it right |
| `RAVANA_WINDOWS_MAPPED_MB` | MiB | a sixteenth of the card's budget, at most 1024 | With `RAVANA_WINDOWS_MAPPED=1`, the most such copies take together in the card's memory; while the card is over its line, those standing idle two seconds go back and are made again in the PC's memory |
| `RAVANA_LIGHT_REFRESH` | `0` | on | Refreshes of the copies take shortcuts: memory proven unwritten since a copy took it is skipped without asking Windows, and copies note the whole ranges they took. `0` checks every page each time; slow, for chasing stale copies |
| `RAVANA_NOTE_PARTS` | `0` | on | A copy of the game's memory that takes only part of a 64 KiB page notes the 4 KiB parts it took, so a later refresh reaching only those parts takes nothing unless Windows says one of them was written since, where it took them again at every refresh. Nothing written is ever skipped. The refreshes line's `fresh_partial_mb` says how much there is to save |
| `RAVANA_ASK_GAP_BLOCKS` | blocks of 64 KiB, 1 or more | 128 | How far apart two ranges of a submission's question to Windows may lie and still be asked in one call, which walks the pages between them too: fewer calls walking more pages, or more calls walking fewer. For measuring |
| `RAVANA_WIDE_REFRESH` | `0`, `1` | on with 4 logical processors or more | A submission's copies are brought up to date on the helper threads, 32 copies to a thread at a time, and a megabyte or more of one copy in quarter-megabyte parts. `0` brings them up one after another on the submitting thread; `1` spreads them on any PC |
| `RAVANA_WIDE_THREADS` | 1 to 32 | three eighths of the logical processors, 2 to 8 | How many helper threads Ravana keeps for the work it spreads, such as bringing copies up to date |
| `RAVANA_WIDE_SPIN` | microseconds | 0 | How long a helper thread, and a thread waiting for the helpers, stays awake looking for work before it sleeps |
| `RAVANA_PASSES_HOT` | microseconds; `0` for never | 1 | Each submission wakes the helper threads as its preparing begins, and an idle helper stays awake this long after its last work while it lasts |
| `RAVANA_LAND_ECHO` | `0` | on | What shaders wrote, once put into the game's memory, is not sent up to the card again: a refresh compares the pages it landed in and takes only those the game changed too. `0` takes and sends them like any other written page |
| `RAVANA_LATE_WAIT` | `0`, `1`, `2`, `3` | `3` | The game's submissions go to the card without a wait for each; a thread of their own brings back what their shaders wrote as the card finishes them, the game's fence signals given meanwhile are set behind them, and a submission reaching memory they may write waits until those that may write it have landed. At `3` a present waits for none of them: its picture goes to the card behind them and is shown as the card reaches it, and once a second a submission waits for them so that idle copies can go. From `2` the game's newer bytes in memory they may write go into the copies under their writes rather than waiting, where it can. `1` and `2` make a present wait until they have all landed, and `0` waits for each submission |
| `RAVANA_LATE_WAIT_LISTS` | `128` | `256` | With `RAVANA_LATE_WAIT`, the most of Ravana's lists that may be on the card at once; a submission sent past it waits until enough have landed. At least 1 |
| `RAVANA_LANDER` | `0` | on | The thread that lands submissions sets the game's fence signals behind each as soon as what title memory shows of it has landed, and leaves the rest, its lists recycled and its upload memory given back, to a thread of its own, so no signal waits for it |
| `RAVANA_RELAY_COPY` | `0` | on, with `RAVANA_LATE_WAIT` | What shaders wrote is fetched for the game's memory on a copy queue of its own, as soon as the submissions that wrote it are done, rather than behind every submission sent since on the queue that draws. `0` fetches on the queue that draws |
| `RAVANA_WIDE_BACK` | `0` | on | The copies of the game's memory that stay with the processor take their snapshots before a submission's lists, and are compared with them after, on the helper threads in pieces of about a mebibyte. `0` does both on one thread |
| `RAVANA_LAND` | `0` | on | What shaders wrote and the card brought back is put into the game's memory in jobs of about 256 KiB, each holding whole 64 KiB blocks, on the thread that lands submissions and helpers of its own. `0` puts it in piece by piece on the landing thread |
| `RAVANA_LAND_THREADS` | 1 to 16 | a quarter of the logical processors, 1 to 4 | How many threads put what shaders wrote into the game's memory, the landing thread among them |
| `RAVANA_LAND_LATE` | `1` | off | What shaders wrote goes into the game's memory at the game's first touch of it rather than after each submission, beside read-back objects (`RAVANA_READBACKS`): a landing puts the card's bytes into the copy at once, keeps them out of the game's memory and holds the pages they fall on out of its reach, one protection change for a run of pages; the game's first read or write of a held run, or one of Ravana's own, puts them in and runs on, and memory the game frees lets its runs and their bytes go. The read-back rings land at once through their own class, and so do blocks touched in the last 30 frames, windows the card reads where they lie, and pages the watch will not hold, view memory among them. What shaders write into write-combined copies that keep it on the card (`RAVANA_WC_NO_BACK`) is held too, with nothing kept for it, so the touches of it, which that switch's premise says the game's processor never makes, are counted, the game's by reads and writes and Ravana's own apart, and run on over the game's memory as before; a range with a block touched in the last 30 frames is left alone. A line a second counts the landings held, the touches that landed one, by the game and by Ravana, the bytes landed late, what went in at once and why, and the touches of writes left on the card; the first sixteen touches are told with their addresses, and the first touches of writes left on the card are warned of. Off until runs show it right |
| `RAVANA_HEAP_FEED` | `0` | on | Once the hooks of the game's statements that a range of its graphics heap is written are all in, the heap is one buffer on the card that every buffer in it shares, filled once and then fed at those statements through a copy queue ahead of each submission; nothing there is brought up, compared or brought back. `0` gives its buffers copies of their own, as the rest of the game's memory |
| `RAVANA_FINALS` | `0` | on | The game's buffers in its write-combined heap are final from the end of a write of the game's to the next, as its locks and unlocks tell: a copy takes such a buffer once and then neither asks the write log about it nor copies it again until the game locks it for writing, releases it or makes another buffer there. `0` leaves those calls alone and the buffers watched as before |
| `RAVANA_CLASS_COUNTS` | `0` | on | The copies of the game's memory are counted by the class of memory they cover (its graphics heap, alias pool, the streaming pager's pool, write-combined heap, coherent heaps, windows and the rest), and a line a second gives each class's work a frame: refreshes and their megabytes, ranges asked of the write log, those of them meeting a buffer object, and ranges guarded, ranges declared written, megabytes sent to card sides, pieces compared and fetched, snapshot megabytes. `0` counts nothing |
| `RAVANA_FINALS_INITIAL` | `0` | on | A buffer of the write-combined heap made with initial data is final from its making's return until its next write lock, its release or another making over it. `RAVANA_FINALS_CHECK=1` tells a write of the game's to one outside a lock. `0` leaves it watched until the end of its first write |
| `RAVANA_FINALS_CHECK` | `1` | off | Each final range of title memory is digested at its first take and again, once a frame, as copies pass over it and as a write lock opens over it: one found changed is a write of the game's outside its calls, counted, told and no longer final |
| `RAVANA_BUFFER_OBJECTS` | `0` | on | Buffers the game writes and the card only reads, in its write-combined heap or memory it reads coherently, are decided as the game makes them and get a copy in the card's memory at their first use, their whole bytes going up on the copy queue then and at each close of a write lock on them, with nothing asked of the write log for them; one read back, written by shaders, by a copy or by Ravana leaves for good and the slots made on its copy are made again. `0` copies them as any other buffer |
| `RAVANA_EARLY_SENDS` | `0` | on | A thread of Ravana's sends the fed graphics heap's copies and the buffer objects' uploads up on the copy queue as they come, every two milliseconds, where they all went up from the thread that submits the frames, ahead of each submission's lists: a submission then sends only what came since, still ahead of its lists and in the order the bytes were taken, waiting for a send the thread has begun. The line on what goes ahead of a submission's lists counts the thread's passes that sent anything |
| `RAVANA_SENDS_ASIDE` | `0` | on | With the early sends' thread running, it does all of the sending, the streamed buffers' allotments too, so the thread that submits the frames sends nothing up and never waits for bytes other threads are still taking: a submission is promised the thread's next pass, which takes everything cut before it, wakes it, and its lists wait on the card for that pass, the copy queue's fence signalled once behind each pass. The copy queue's line counts the passes promised and those that had nothing to send |
| `RAVANA_BUFFER_OBJECTS_COUNT` | `1` | off | With buffer objects on, they are registered and counted only, their buffers copied as before |
| `RAVANA_BUFFER_OBJECTS_CHECK` | `1` | off | With buffer objects on, each buffer object's bytes are digested at its registration, at every upload and at a close before its first use, and up to 16 MiB of objects with no lock open are digested again each frame: bytes changed with no lock or upload between are a write of the game's outside its locks, counted and told |
| `RAVANA_LOCKED_PARTS` | `0` | on | With buffer objects on, an object goes up whole at its first use and after that only in the parts its write locks reached since its last upload, at a lock's close and when a list reads it under a lock still open, where it went up whole each time: a ring the game writes a part at a time sends that part. The buffer objects line counts what was left out as `parts_saved_kib`. Never with `RAVANA_BUFFER_OBJECTS_CHECK` |
| `RAVANA_WRITTEN_PARTS` | `0` | on | With buffer objects on, an object goes up whole at its first use and after that only in the 4 KiB parts the write log found written since its last upload, asked over the object alone, at a lock's close and when a list reads it under a lock still open: a buffer the game locks whole and writes a part of sends that part. Where the log cannot say, counted as `written_unknown`, the parts its write locks reached go up as `RAVANA_LOCKED_PARTS` sends them, or the whole object; what was left out counts in `parts_saved_kib`. Never with `RAVANA_BUFFER_OBJECTS_CHECK`. |
| `RAVANA_OPEN_USES_ONCE` | `0` | on | With buffer objects on, an object several lists of one prepared group read under a lock still open goes up once for all of them, where each such list took its bytes again, the takes after the first going up whole; the group's lists all go to the card after it. The line of what goes ahead counts the repeated uses as `open_repeats`, with the switch or without. |
| `RAVANA_TAKEN_BUFFERS` | `0` | on | Buffers of the game's write-combined heap the card writes (bound for unordered access or a copy's destination, of the heap's own processor kinds, neither a texture nor marked as read back, and no ring's member unless one of the four makers of rings the card writes makes it) are the card's from their making to their release: their copy in the card's memory is the buffer, nothing asks the write log about them, brings them up, compares them or brings them back, and what shaders write stays there; the processor's bytes go up whole only from their initial data and at each close of a write lock on them. A line a second counts them, their uploads, and every read of their title memory on the processor (read locks, fills, title copies, refreshes of other copies), which should stay at none: a fill or title copy over one goes on the card, reading its copy there, and a window or other copy refreshed over one leaves its bytes alone and takes them from its copy on the card first, counted as overlays. A read lock takes the buffer out for good, as one the processor reads back is not the card's alone: before the lock returns, what the card wrote there comes into its title memory, behind everything on the card's queue, counted as `untaken` with the time it took, and from then on it is copied as any other buffer. Their copies are made in the card's own memory while its use stays under four fifths of its budget, and past it in the PC's memory the card reads, counted as `copies_in_pc`, so they never push the card past its budget |
| `RAVANA_READBACKS` | `0` | on | Buffers the card writes and the game reads back (bound for unordered access, marked as read back and no texture, in the write-combined heap or memory the card reads coherently) are the card's from their making to their release: nothing asks the write log about them, brings them up, compares them or merges them back. What a submission's shaders are declared to write in one is copied behind it and written into the game's memory once it has run, so the game's read two or three frames later finds it without waiting. Their bytes go up once when their copy is made, and again whenever the close of a lock on one finds the game changed them. A line a second counts them, the copies sent and landed, what read locks found and what closes found. `0` copies them as any other buffer |
| `RAVANA_TEXTURE_READBACKS` | `0` | on | Textures the card writes and the game reads on the processor get a buffer of their own: the game's views of them, the ocean's region maps, the water targets and the water query's items, take the buffer where they took the texture's memory, and behind each submission whose lists wrote one, its first level is copied into its buffer, row by row at 256 bytes, in the list read-back buffers are copied in, so a read finds the frame's picture without waiting and nothing lands in the game's memory. The game's own locks of such a texture for reading, its exposure targets and trail maps among them, are answered with the buffer too, read from the texture's start. A texture of several samples, or whose copy does not start at its first level, has none. A read-back item the game makes over such a texture reads a block of its own holding the item's level, row by row at the item's pitch, through the layout of the item's own description; the item's copy fills the block from the texture in the game's list where the game records it, and the block goes with the item. Items over other textures go on as before, and items take blocks only with the stream arena on (`RAVANA_STREAM_ARENA`). A line a second counts the textures kept, the copies and their kibibytes, the locks answered and those left with the game's memory, by why, and the items' blocks, their copies and those that found no texture to copy. Off until runs show it right |
| `RAVANA_OWNED_POOL` | `0` | on | Buffers the game makes in its alias pool, the memory it aliases its passes' scratch over and only the card uses, are the card's: their copy in the card's memory is the buffer, nothing asks the write log about them, refreshes them, compares them or brings them back, and what shaders write stays there. Buffers over the same pool memory no longer see each other's bytes through the game's memory. A line a second counts them and every read of the pool's memory on the processor (fills, title copies, refreshes of other copies), which should stay at none. Windows over the pool stay as they are. Its copies are made in the card's own memory while its use stays under four fifths of its budget, and past it in the PC's memory the card reads, counted as `in_pc` |
| `RAVANA_CONSTANTS_ALIGNED` | `0` | on | The game's uploads of constant buffers ask its transient pool for blocks on 256 bytes, where the console needs 16: before the game runs, the six places that pass the pool their alignment are rewritten, each checked first, and an unknown build keeps its own. A constant view of a table a draw makes afresh is then bound where its copy holds it whenever that lies on 256 bytes with room for the view, as root constant views are, instead of being copied into the list's scratch at submission, which also spares the waits for submissions in the air before those copies. A line a frame counts the views bound in place and those still copied, by why, and the tables made afresh and found again. |
| `RAVANA_TABLE_FILLS` | `0` | on | The game's fills of descriptor tables are heard: code after each of the two fills, for graphics and for compute, leaves the filling thread a note of the table and its layout, and the bind of that table on the same thread takes it. For now this only counts, a line a frame: the fills, the binds that found their note and those that found none, a table bound again or one of the game's persistent tables. Later steps build on it. |
| `RAVANA_TABLE_FILLS_ROUNDS` | `0` | on | With `RAVANA_TABLE_FILLS=1`, each table a bind found its fill's note for is told to the next round of the game's placed descriptor heaps, which then neither reads nor compares nor makes its slots: the draws that read the table make each slot they read, and nothing writes the table again. The fills' line counts the tables told and the slots left to the draws. |
| `RAVANA_STREAMED_FINALS` | `0`, `1` | on with Ravana's arena, the default; off with the game's own pager | The physical chunks of the game's streamed resources are final from their placement to their release: every placement ends in the pager's write-back, after which the game writes nothing there until it gives the chunk back, so a copy takes a chunk's bytes once and neither asks the write log about them nor copies them again, and a submission's question to the write log leaves them out. A vertex copy the game fills afterwards has its bytes taken again. With the game's own pager or with Ravana's arena in its place, where it is on unless `0`. A line a frame counts the placements, the chunks made final and their megabytes, the releases and the fills. Off with the game's own pager until runs show it right |
| `RAVANA_STREAMED_BUFFERS` | `0` | on | With Ravana's arena in the streaming pager's place, a buffer the game places in streamed memory is read by the card from an allotment of one of Ravana's own buffers on the card, named by an address of a range of its own: its bytes go up once at its making and again when the game fills a vertex copy, and nothing asks about, guards or refreshes them, where a window over the arena took them before. Its buffers of allotments are made in the card's own memory while its use stays under four fifths of its budget, and past it in the PC's memory the card reads, counted as `in_pc`. A line a second counts the allotments made, sent again and let go, those let go while a submission given its number before was not yet sent counted as `behind` (they wait for it too), and those living |
| `RAVANA_COMPARE_STORES` | `0` | on | The card's look at what a submission's shaders changed also keeps what it found, so the next submission's look finds only what that one changed, nothing is brought back twice and what was brought back is not sent up again. `0` looks without keeping |
| `RAVANA_CARD_STEPS` | `0`, `1` | constant buffers and game copies, with `RAVANA_LATE_WAIT` at `2` or `3` | A submission whose constant buffers or buffer copies read or write memory a submission still on the card may write has them done on the card behind that submission, with every copy or constant buffer in their way, through a buffer of its own its tables are pointed at, rather than waiting for it to come back; a copy's destination reaches the game's memory when the submission comes back. Anything else reading that memory still waits. `1` does constant buffers alone; `0` always waits |
| `RAVANA_STATE_LISTS_OUT` | `0` | on | A title list whose recording held nothing but state, the pipeline, root arguments, buffer views, viewports, scissors, blend factor, stencil reference and targets, with no draw, dispatch, copy, clear, barrier or query, does nothing on the card and stays out of its submission's queue call, its lead-in kept, so the card starts no list for it. The lead-ins' line counts such lists a frame as `state_only`. `0` sends every list |
| `RAVANA_JOIN_LEAD_INS` | `0` | on | The lead-ins of each title submission's lists go into one list in front of its first list where the order lets them: a list's uploads, depth twins brought up and moves join it when no list before it in the submission names a texture they upload, bring up or move, and any other lead-in stays in front of its own list. The lead-ins line counts the lists whose lead-in joined as `joined`. Off while the title's barriers are passed with their layouts. `0` gives each list a lead-in of its own, as before |
| `RAVANA_LATE_READ_WAIT` | `0` | on | A submission whose steps the card cannot take waits for the flights its processor steps reach list by list, just before each list's steps, the lists before it done meanwhile, and for those its texture uploads and snapshots reach just before its lead-ins, rather than for all of them before its first step. `0` waits for all of them before its first step, as before |
| `RAVANA_CARD_STEP_EACH` | `0` | on | With `RAVANA_LATE_READ_WAIT`, a submission whose steps on the card cannot all go has them taken group by group: each group of fills and copies that clash with one another goes to the card whole when it could go alone, and one that cannot stays with the processor whole, its lists waiting only for the flights that stop it, rather than every step of the submission staying. `0` keeps every step of such a submission with the processor, as before |
| `RAVANA_CARD_STEPS_ORDERED` | `0` | on | A copy the card does at its place in one of the game's lists keeps a submission's steps off the card only when a step that would go there stands behind it and reaches its bytes, and a fill behind it that reads only bytes it writes reads them where the copy takes them from, so it goes on the card instead of the submission waiting. Refusals for such a copy are noted now and then with the step that met it. `0` keeps any such copy in the way of every step on the card, as before |
| `RAVANA_FILL_TRUE_SIZE` | `0` | on | The steps on the card and the waits for flights take a table fill of a constant view by the bytes the game's view reads, not the 256-byte room the PC's view takes, so a fill behind a copy at its place that writes all the view reads is taken from the copy's source on the card instead of waiting for the flights; the room's other bytes, which no shader reads, are left as they are |
| `RAVANA_MET_BY_FLIGHTS` | `0` | on, with `RAVANA_LATE_WAIT` | A queue's wait for a value in memory that a submission still on the card will write counts as met, so the work behind it goes to the card behind that submission rather than waiting for it to come back. `0` waits until the value is in memory |
| `RAVANA_SWEEP_SETTLE_MS` | milliseconds; `0` for every sweep | `5000` | With submissions in the air, the sweep of idle memory waits for all of them to land at most once in this many milliseconds and is left for later between, as each wait stalls the submitting thread until the card has run them all, 18 to 28 ms on the user's save; idle memory is then let go up to that much later. With `0` it waits whenever a sweep is due, about once a second. A sweep with nothing in the air is not held |
| `RAVANA_SUBMIT_SPLIT` | `0` | on, with `RAVANA_LATE_WAIT` and `RAVANA_RELAY_COPY` | A submission is prepared on the line's thread and sent by a thread of its own, so the next one is prepared meanwhile: the sender waits for its descriptor records, makes again the slots that waited for textures, puts its lists on the card and signals it, while everything else Ravana puts on the card waits until the published ones are sent. `0` prepares and sends on one thread |
| `RAVANA_OFF_LINE` | `0` | on, with `RAVANA_SUBMIT_SPLIT` | The constant buffers the steps on the card point a submission's tables at are written by the sender rather than by the thread that prepares. `0` writes them as they are planned |
| `RAVANA_JOIN_PARTS` | a number, 1 or more | `8`, with `RAVANA_LATE_WAIT` | How many of a queue's submissions, cut apart by its waits for values in memory, are prepared as one: a submission joins those before it when it reads nothing they write and copies nothing in the game's memory, and the waits and signals between them are met by them or already. Each still goes to the card in a call of its own. `1` prepares each alone |
| `RAVANA_JOIN_COPIES` | `1` | off | A copy within the game's memory that goes on, at both ends, where the one before it in the same list ended is joined to it and done as one, with one call into the kernel where there were two. `0` does each on its own |
| `RAVANA_JOIN_LISTS` | a number, 1 or more | `48` | With `RAVANA_JOIN_PARTS`, the most lists submissions prepared as one may hold |
| `RAVANA_ASYNC_COMPUTE` | `0` | on | The game's compute queues' work runs on a second queue of the card's beside its graphics queue's, as the console runs them side by side. A compute run goes behind everything given the main queue before it; a graphics run goes behind a compute run the card may still be running only where the two meet: a texture both name, game memory both reach, or a memory wait of the game's passed because that compute run writes the value. Runs of one game queue keep their order whichever queue they went to, Ravana's own work on the main queue goes behind every compute run, and Ravana's own sends ahead of a compute run go on the main queue, the run behind them. A line a second tells the runs on each queue and the waits by reason. `0` runs everything on one queue |
| `RAVANA_JOIN_QUEUES` | `0` | on | With `RAVANA_JOIN_PARTS`, a submission prepared with what follows it of its own queue also takes along, by the same rule, the first entries of the game's other queues that are submissions free to run and were given before the first present in the line, a queue's next entry offered once its first is taken, as every one of the game's queues runs on the one queue that draws; a queue whose work a group took along counts as being done until the group is, so a signal or mapping given meanwhile waits behind it. The submission line counts the submissions so taken as `across`. `0` joins a queue's own submissions only |
| `RAVANA_SEND_CHANGED` | any value but `0` | off | Every copy with a card buffer takes and sends up only the dwords the game changed, as copies that shaders store into by address always do. Off, the others send up whole the pages the game wrote |
| `RAVANA_SEND_OWN` | `0` | on | What goes up to the card buffers before each submission is taken out of the system memory copies into memory of its own as the submission is prepared, on several threads, and the card copies it from there, so it carries the bytes of that moment; runs of 256 bytes or less go up as single words. `0` has the card copy every run from the system memory copies when it gets to them |
| `RAVANA_COPIES_IN_PLACE` | `0` | on | The game's buffer copies run on the card at their place in its command lists, so a copy of what a shader wrote earlier in the same submission takes what the shader wrote, and draws before and after it read the bytes as they stand there. `0` does every buffer copy on the processor before the submission's lists run, as before |
| `RAVANA_PLACED_NO_WAIT` | `0` | on | A copy the card does at its place in one of the game's lists whose source or destination a submission still on the card may write no longer waits for it on the processor: the card copies from the source's copy behind it, and title memory at the destination is left to that copy's landing, unless something the processor does later in the submission reads it |
| `RAVANA_SCRATCH_POOL` | `0` | on | Command lists share their scratch memory through up to 128 MiB of spare chunks, given back when a list is reset. `0` lets each list keep its own, which takes more memory |
| `RAVANA_SCRATCH_WB` | `0` | on | Scratch memory lies in write-back memory, written through the processor's cache. `0` uses the upload heap |
| `RAVANA_UPLOAD_LOW` | `0` | on | Upload memory the game takes from its command allocators lies between 4 GiB and 128 GiB, where translated shaders read it by address: first in 512 MiB kept for it at start, then wherever that range has room, and past that higher up, said in the log, rather than failing the game. `0` lets it lie anywhere, and above 1 TiB it then reads as zeros. For diagnosis |
| `RAVANA_DIRECTORY_ON_CARD` | `1` | off | The directory translated shaders look title memory up in by address, 16 MiB, lies in the card's own memory the processor maps, where the card has it, instead of upload memory in the PC's, which every lookup crosses the bus for; the processor keeps a copy of its own of every entry and reads that, as reading the card's memory back crosses the bus too, and writes each entry to both, one eight-byte store where the card reads it. A card without such memory keeps the directory in upload memory. The start line says where it lies. Off until runs show it right |
| `RAVANA_PLACED_BUFFERS` | `0` | on | Buffers that only Ravana's later lists use and that are written before they are read (upload buffers, send memory, scratch, buffers copies pass through) are cut from heaps of 128 MiB that stay, each made resident once, in pieces of 64 KiB up to 32 MiB, instead of each being a committed buffer with its own allocation and residency call; a piece comes back when its buffer goes and is used again once the card is done with it. `0` makes each a committed buffer again |
| `RAVANA_MEMORY_KEEPER` | `0` | on | A thread of its own makes memory ahead of need, so the threads that record and send the game's lists never make memory resident or wait for its mapping in play: it keeps half a heap or more free in every heap of buffers in use and a block's worth in the card's texture blocks, made resident and mapped there, and buffers descriptors may name are cut from heaps of their own instead of each being committed with its own residency call and mapping wait, their pieces cleared by the thread before they are used again, so each holds zeros as a committed buffer does. Nothing is made ahead for memory the sweep is giving back. A line a second tells what it made and cleared, and the residency line counts its calls as made ahead. |
| `RAVANA_QUICK_IDLE` | `1` | off | Copies of the game's textures and windows on its memory that stand idle go after the shorter times of before: textures after a second and a half above the card's line, five seconds near it and five at most while the PC is short of memory, windows after two to ten seconds with under 12 GiB of memory free. By default those times are three times as long, so a look back finds them still there rather than making and uploading them again. For comparison |
| `RAVANA_UPLOAD_TRIM` | `1` | off | The pool of upload buffers Ravana sends textures and buffers through is trimmed to 16 MiB while the PC is short of memory, rather than keeping up to 256 MiB; each buffer made again then costs a kernel allocation and a residency call. For comparison |
| `RAVANA_WAIT_RESIDENT` | `0`, `heaps` | on | New card memory is made resident, and its mapping waited for, before anything names it, which stops faults on fresh memory. `heaps` does that only for heaps and for memory descriptors may name, and makes buffers that only Ravana's later lists use resident as they are made, with no residency call of their own; `0` skips it all, for diagnosis |

**The game's memory**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_ALLOCATOR` | `system` | mimalloc | Puts Ravana's own allocations on the process heap instead of mimalloc. The game's memory is not affected |
| `RAVANA_SOFT_VIEWS` | `copies`, `1`, `pool`, `0` | `copies` | Which views of the game's physical pages are kept only in Ravana's books until something touches them, saving a map and an unmap each: those of the card's page-mapping copies (`copies`), the game's own mapping calls too (`1`), those alone (`pool`), or none (any other value). `0` also hands the game's `VirtualQuery` and `VirtualProtect` straight to Windows |
| `RAVANA_LAZY_VIEWS` | `1` | off | The older scheme: the game's own mapping calls kept in the books and made real by the fault handler alone |
| `RAVANA_MAP_THREADS` | 1 to 32, or `auto` | 1 | How many threads make Windows' calls for a group of up to 64 one-page mapping changes; `auto` gives 16 while mapping is busy and 1 otherwise. Only when `RAVANA_SOFT_VIEWS` keeps no views in the books |
| `RAVANA_MAP_RUNS` | `1` | off | Maps each run of consecutive pages of one section through one view, where by default each page gets a view of its own |
| `RAVANA_MAP_LEAN` | `0` | on | Mapping skips the splits and commits it knows it does not need. `0` gives every view its own, as before |
| `RAVANA_SECTION_WINDOW` | `0` | on | Keeps one standing view of each section of physical pages. `0` keeps none, and every DirectStorage page write maps a view of its own |
| `RAVANA_STREAM_PRIORITY` | `0` | on | A thread at lowest or below-normal priority that maps memory, as the game's streaming thread does, is raised above normal. `0` leaves it where the game put it |
| `RAVANA_STREAM_BUDGET_MB` | a number | the game's, lowered on a Series X for a card with less memory than its GPU memory | The pool budget for streamed memory, in MiB, in place of the game's when lower, its category budgets lowered in the same ratio. Unset, on a Series X a card whose memory budget is under the console's GPU-optimal memory lowers the game's in their ratio, so the game streams less rather than the card running over; a Series S keeps no memory apart for its GPU, so the game keeps its own budget, as on the console, and the band choice of streamed textures holds the card's copies under its budget; `0` keeps the game's |
| `RAVANA_TITLE_USED` | `own` | the process's | What the game reads as its memory in use when it asks its memory budget, which it sizes its streaming by: by default the whole process's private commit, Ravana's and the driver's included, as the console's own count holds only the game's; with `own` the game's own committed memory alone, as a console counts it, from the walk of the process's address space every ten seconds (the line on the process's private memory). For a run that compares the two |
| `RAVANA_LEVEL_COUNTS` | `1` | off | Watches the game's mip streaming without changing it: a line each second tells the swaps that load, drop or keep levels, reversals within 120 frames, job entries added or refused, eligibility answers, cap lowerings with what they saved, records, handles and bands, and the pool's use against its budget |
| `RAVANA_STREAM_ARENA` | `0` | on, beside the card levels and loaded textures on the card | The game's streaming pager is replaced by one arena of plain memory that both of its windows name: memory for streamed resources is committed where the pager would map pool pages and given back where it would unmap them, never more than the pool the game asked for, with no page mapping at all, and a line each second tells what was handed out and given back. The arena's placed chunks are final (`RAVANA_STREAMED_FINALS`), as Windows would otherwise be asked about its plain memory page by page at every submission. With `RAVANA_CARD_LEVELS=0` or `RAVANA_LOADED_ON_CARD=0` the game keeps its own pager: the arena beside the game's own levels and textures stopped the game on an assertion of its own |
| `RAVANA_CARD_LEVELS` | `0` | on | The game's streamed texture levels live on the card instead of in its memory: the parts of its mip streaming that put levels into memory, give memory back, read it or point views at it are taken over together, each checked against the known build first, or none at all. Levels read from disk land in buffers of their own, are laid out for the card there and copied into textures of their own ahead of the next submission, the levels a change keeps copied on the card. A line each second tells what moved: level sets handed out, grown, shrunk and given back, reads and their megabytes, card copies, views and textures exchanged. With Ravana's arena (`RAVANA_STREAM_ARENA`) |
| `RAVANA_LOADED_ON_CARD` | `0` | on | With the card levels, the textures the game places from a streamed resource's memory go to the card at their placement and live there alone: the game's readers of such textures on the processor are taken over together, or none at all, and read plain images of their levels instead. A line each second tells the textures taken, refused and let go, the levels read back, and the pages given up |
| `RAVANA_LOADED_PAGES` | `0` | on | With loaded textures on the card and Ravana's arena, the pages they were placed in are given up at the end of each placement, the system dropping their contents; `0` keeps them |
| `RAVANA_KEPT_LEVELS` | `0` | on | With `RAVANA_CARD_LEVELS=1`, streamed levels no texture shows any more stay on the card while its budget leaves room under the line copies of the game's memory are kept under, the least recently kept going first, and a texture streamed again takes them with no read. A line each second tells what was answered, kept and dropped, beside the card's use against the line it is kept under. `0` lets them go at once |
| `RAVANA_KEPT_CHECK` | `1` | off | With kept levels, the levels a kept texture answers are still read, laid out and compared with it piece by piece, the kept line telling the pieces that matched and those that differed. For finding faults; it costs the reads kept levels save |
| `RAVANA_LEVELS_AHEAD` | `0` | on | With `RAVANA_CARD_LEVELS=1`, the texture streamed levels are copied into is made by the thread that read and laid out their last bytes, while the card has room, so the copies sent ahead of the next submission only record their copies and barriers; the line of tokens tells the textures made so and those still made there. |
| `RAVANA_PORT_CONSTANTS` | `1` | off | Gives out the pages of the game's 32-bit heap in address order, so the reservation becomes one stretch of its section. Only fresh pages move |

**What the game writes**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_STREAM_NOTICE` | `0` | on | DirectStorage's writes into the game's memory are told to the write watch as the kernel's, so copies taken before the data came are made again. `0` tells them as plain page writes, which `RAVANA_PAGE_WRITES` then decides about |
| `RAVANA_PAGE_WRITES` | `guards`, `slots`, `1`, `all`, `0` | `guards` | With `RAVANA_STREAM_NOTICE=0`, what a page write the guards cannot see does: `guards` opens the guarded memory under it and keeps the range for the next skin and decoration bake; `slots` makes the textures there due again two frames on instead, opening nothing; `1` opens the memory and makes them due; `all` does as `1` for finished plain file reads too; `0` nothing |
| `RAVANA_WRITE_SITES` | a file | none | A list of the game's stores that keep writing what is already there. While the game runs, a store is added once it has done so 256 times with few changes; at the next start each listed store is rewritten to compare before it writes, saving a fault and a copy each time. Learns nothing with `RAVANA_STORE_BESIDE=0` |
| `RAVANA_STORE_BESIDE` | `0` | on | A store by the game that faults on guarded memory is done through Ravana's own view of the page, which stays guarded; a store that would change nothing is skipped. `0` opens the memory instead, at about 5 µs a time |
| `RAVANA_COPY_BESIDE` | `1` | off | Lets the game's memory copies write their guarded parts beside the guards. Only tests reach it so far |
| `RAVANA_LAND_BESIDE` | `0` | on | What the card wrote lands in the game's memory through Ravana's own view of the page, opening no guard and taking no fault. `0` lands at the game's address |
| `RAVANA_LAND_ANYTIME` | `0` | on | Lands through Ravana's own views even while a mapping change is under way. `0` lands at the game's address meanwhile |
| `RAVANA_VIEW_GUARD` | `0` | on | A page the game shows at several addresses is guarded at all of them, so a write through any one is seen. `0` guards only the address refreshed |
| `RAVANA_OPEN_ONE_VIEW` | `0` | on | A write fault on a page shown at several addresses opens only the address written through. `0` opens them all, and such faults then take the guard lock |
| `RAVANA_GUARD_REST` | microseconds; `0` for none | 3000 | How long memory a write fault opened stays open before it may be guarded again, so memory written over and over does not fault each time |
| `RAVANA_GUARD_HOT` | milliseconds; `0` for none | 50 | How much longer such memory rests when a fault opens it again within its rest |
| `RAVANA_GUARD_HOLES` | `0` | on | When deciding whether a range is view memory, holes are passed over until a region decides. `0` lets a hole say no, leaving the range to the kernel's write watch |
| `RAVANA_KNOWN_HOLES` | `0` | on, with `RAVANA_LIGHT_REFRESH` | Holes in placeholders, which only a mapping can fill, are remembered until Ravana allocates or commits there, instead of being asked about at every guarding. `0` asks every time |
| `RAVANA_GUARD_ASK` | `1` | off | Asks Windows every time whether a range is view memory, rather than trusting the guard book, and turns the guard batch off |
| `RAVANA_GUARD_BATCH` | `0` | on | Guards every range of view memory a submission refreshes under one hold of the guard lock, right after the submission's question to the write log. `0` guards each as its refresh asks |
| `RAVANA_FAULT_UNLOCKED` | `0` | on | Write faults open their memory without the guard lock, the next holder of the lock settling them. `0` makes every fault take the lock |
| `RAVANA_FAULT_ASK` | `1` | off | Faults ask Windows whether the address is writable, waiting up to 100 µs while another thread opens it, rather than trusting Ravana's own marks |
| `RAVANA_PAGE_PARTS` | `0` | on | The write log keeps which 4 KiB parts of a 64 KiB page were written, so copies take only those. `0` keeps whole pages |
| `RAVANA_TAKE_PARTS` | `0` | on | The trackers of the card's descriptor heaps hand out what was written by 4 KiB parts. `0` hands out whole 64 KiB pages |
| `RAVANA_ASK_ONCE` | `0` | on | Every range a submission's refreshes cover is asked of the write log in one query, before its lists are prepared. `0` lets each refresh ask the kernel itself, at 30 to 70 µs a call |
| `RAVANA_ASK_FIRST` | `0` | on | Begins a submission's query on a thread of its own; `0` runs it on the submitting thread. Only the bench tool and tests reach it so far |
| `RAVANA_ASK_AHEAD` | `0` | on | A submission's ranges are asked of Windows' write watch on a thread of its own as the game submits it, once its lists are translated, and its preparation takes each range as answered when the question began after the game's last chance to write it: the submit, or a later wait of its queue's. What is left is asked as it is prepared. Takes the waits for that question, and the long kernel calls, off the submitting thread. `0` asks as the preparation begins |
| `RAVANA_ASK_HOLD_ALL` | `1` | off | Each query of the write log holds all memory against other queries rather than only its pages, so queries run one at a time. For diagnosis |
| `RAVANA_HELPER_PRIORITY` | -2 to 2 | 1: above normal | The priority Ravana's helper threads take: those that share a submission's preparing, a record round's or a landing's work, and those applying the game's list calls |
| `RAVANA_FAST_CORES` | 0 to 3 | 2 | From 1 up, the threads serving the submission line and the record rounds keep to the performance cores of a hybrid processor; from 2 up, the helper threads too |

**Descriptors**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_DYNAMIC_SLOTS` | a number of view slots, 262,144 or more | 262,144 on cards capped at a million views, the rest of the heap kept for the game's own views; elsewhere what the game's heap leaves, up to 1,048,576 | How many slots of the card's view heap are kept for the tables Ravana builds for each draw. A list holds the slots its tables read until the card has run it. On a capped card more for the tables leaves fewer for the game's views: raise it only if the log says *no free scratch descriptor slots* even with `RAVANA_SCRATCH_WAIT`. There translated shaders are told the slots it leaves the game, so a change translates every shader again |
| `RAVANA_SCRATCH_WAIT` | milliseconds, 0 to 1,000 | 100 | When a draw's table finds no run of free slots for the tables Ravana builds, it waits up to this long for slots to come back rather than dropping the draw, while they can come back without it: lists the card is running hold enough, or the submission line is sending lists to the card. It never waits for what nothing will give back, and for a moment after a wait ran out its whole time no draw waits again. `0` drops it at once. A line a minute says how many of those slots are kept, taken, the most taken at once and off the card, held by lists on the card, refused, waited for and held back by `RAVANA_SCRATCH_RESERVE`; a line each second any are names the programs whose calls were dropped for want of them |
| `RAVANA_SCRATCH_RESERVE` | a number of view slots | an eighth of the slots `RAVANA_DYNAMIC_SLOTS` keeps, at most half | Lists the game is still recording, which no submission waits for yet, leave this many of the slots for the tables Ravana builds free for the lists the submission line waits for, so those always find room; they take them too when nothing can give slots back in time. While any draw waits for slots, the line sends each submission on its own as soon as it is prepared |
| `RAVANA_SAME_RECORDS` | `0` | on | Descriptor copies write only the slots that differ. `0` copies every slot whole |
| `RAVANA_COPIES_TO_ROUNDS` | `0` | on | Descriptor copies, which the game makes for every draw from its render threads, leave the card's views to the pass before the next submission and to the draws that read them, as the views it copies as bytes into its placed heaps are, instead of making them on the copying thread, where each waited behind Ravana's own threads. A line a frame counts the copies, their slots, the time the copying threads spent in them and the views those passes made from copies into Ravana's own heaps. |
| `RAVANA_BUFFER_VIEWS_FOR_DRAWS` | `1` | off | Constant and buffer views the game writes, or copies into its heaps, are made only for the draws that read them: nothing is looked up for them before, no copy of the game's memory is found or made for them nor its window on the card, and the slot reads nothing until a draw asks for it. Off until runs show it right |
| `RAVANA_TABLES_BY_RECORDS` | `0` | on | A table the game fills anew for a call that is made afresh for the card, one holding a constant view, is found again by its records alone, wherever the game filled them, so the list's later calls reading the same views share the slots made for the first; before, only a table at the same place was found again |
| `RAVANA_FIND_MEMO` | `0` | on | The copies of the game's memory a list's binds find by address are kept for the list's later binds while what the copies answer for has not moved, so a buffer read by many calls is looked up once a list, where each look took locks the threads recording lists meet on |
| `RAVANA_FIND_MEMO_CHECK` | `1` | off | With `RAVANA_FIND_MEMO`, every kept copy used is looked up again and the one found used, a difference counted on its line and said |
| `RAVANA_ANSWERS_BY_REGION` | `0` | on | Copies of title memory kept by a list's binds, and the ranges the buffer pass keeps, stand while no change of what the memory table answers came over their own memory, each change kept against the 64 KiB regions it touches, where any change anywhere let them go; a copy of the fed heap stands while the heap is fed; a change of the buffer table or of the fed heap reaches every one, and an answer at an allotment's address stands only while nothing moved. |
| `RAVANA_ANSWERS_BY_REGION_CHECK` | `1` | off | With `RAVANA_ANSWERS_BY_REGION`, every answer standing by its regions alone is found again and compared, the one found used, a difference counted on the regions' line and said |
| `RAVANA_KEPT_VIEWS` | `1` | off | The card's view of each of the game's descriptor records is made once and kept, and every slot made from that record later copies it, where it was made anew each time; a kept view goes when what it shows can change. Off until runs show it right |
| `RAVANA_KEPT_VIEWS_CHECK` | `1` | off | With `RAVANA_KEPT_VIEWS`, every kept view used is made again too and the one made used, a difference in its bytes counted and said |
| `RAVANA_VIEW_TABLE_UNLOCKED` | `0` | on | Descriptor records are decoded with no lock, from entries kept again for it, where every decode took the view table's lock, which the threads binding draws met on dozens of times a call. `0` decodes them under the lock |
| `RAVANA_VIEW_TABLE_CHECK` | `1` | off | Every record decoded with no lock is decoded under the lock too, the locked one used, a difference counted and said |
| `RAVANA_READY_ONCE` | `0` | on | A list makes the view of each of the game's descriptor records readable once, its copy wanted in the state shaders read it and its memory asked up to date, rather than at every call reading it, while nothing that rests on moves: the list moving a copy to another state or writing a depth copy's twins, its own writes of the game's memory, what the copies of that memory answer for, and slots made again by events |
| `RAVANA_VIEW_INLINE` | `0` | on | Constant views and views of placed memory are written whole into their slots instead of the shared view table. `0` puts every view in the table |
| `RAVANA_PLACED_NORMAL` | `0` | on | Views of placed memory are cleared of stray bytes, so views of one buffer ring at many offsets count as one. `0` keeps them as given, and the view table grows without end |
| `RAVANA_HEAP_SYNC_ASIDE` | `0` | on | The views the game copies into its placed descriptor heaps are made on a thread of their own while a submission is prepared. `0` makes them on the submitting thread |
| `RAVANA_HEAP_SYNC_AT_SUBMIT` | `0` | on | Each submission asks for those views to be made as the game submits it, so they are made while it waits its turn, and waits only for that, or for a later pass where something it waited on or an earlier submission changed the heaps. `0` asks as it is prepared, as before |
| `RAVANA_SYNC_IN_PLACE` | `0` | on | Those passes read the game's records where they lie, each once, rather than copying their pages first. `0` copies them first |
| `RAVANA_SYNC_FINE` | `0` | on | The passes over the views the game copies into its heaps read two pages and make 64 views a job, so a pass of a dozen pages spreads over all its threads. `0` reads eight pages and makes 256 views a job |
| `RAVANA_HEAP_SYNC_EARLY` | milliseconds; `0` turns it off | 4 | While submissions come, that thread also makes what the game copied in after this long idle, so a submission's own turn finds less |
| `RAVANA_KEEP_VIEWS` | `0` | on | A descriptor the game rewrites with a texture view that cannot be made yet goes on showing what it showed until the new view is made, as the console's card would still read the texture there. `0` shows nothing in the meantime |
| `RAVANA_KEEP_SHOWN` | `0`, `1`, `2` | `1` | How alike the new view must be for the old one to stay: `1` a view of the same texture, of one of the same description placed elsewhere, or of the same format and shape in another size, as the game streams a texture with more or fewer levels; `2` any view of the same dimension; `0` only the same texture |

**Textures**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_EARLY_TEXTURES_MS` | milliseconds a frame; `0` turns it off | 16 | Time a frame may spend at its first draw bringing up the textures shaders pick by index. Lower it if frames stall on texture uploads |
| `RAVANA_TEXTURE_CATCHUP` | `1` | off | With 1,024 or more textures waiting, a frame's texture passes take three times their time and bytes while the card has room and the PC is not short of memory |
| `RAVANA_FRAME_TEXTURES_MS` | milliseconds a frame; `0` turns it off | 16 | Time a frame may spend bringing up those textures again where its first shader picking buffers by index binds, within the frame's staging bytes (`RAVANA_UPLOAD_STAGE_MB`) less what its earlier passes asked |
| `RAVANA_TEXTURE_PASSES_MS` | milliseconds a frame; `0` for none | 8 | Time those two passes take together in a frame, twice that on a card of more than 12 GiB with room while the PC is not short of memory; the textures left wait for the next frame. `0` gives each its own time |
| `RAVANA_TEXTURE_POOL` | `0` | on | Copies of the game's own textures are cut from blocks of 64 MiB on the card and 16 MiB in the PC instead of each being made on its own; `0` makes each its own |
| `RAVANA_TEXTURE_PACK` | `0` | on | Copies of the game's textures cut from the card's blocks come from the fullest block with room for them rather than the first, so the emptier blocks drain as textures go and are let go, and the card keeps one empty block, none while its memory in use stands at its budget. `0` takes the first block with room and keeps 64 empty blocks under 85 % of the budget and 2 above it. The meter's line of blocks shows what lies free in them |
| `RAVANA_TEXTURE_BLOCK_MB` | a power of two from 8 to 256 | 64 | The size of the card's blocks those copies are cut from |
| `RAVANA_SMALL_TEXTURES` | `0` | on | A copy of a texture of 128 KiB or less is placed on 4 KiB where the card allows it, rather than taking 64 KiB, as the game streams tens of thousands of small textures; such copies are cut from blocks of their own, so their coming and going leaves the larger copies' blocks whole spaces. `0` places every copy on 64 KiB |
| `RAVANA_TEXTURE_EVENTS` | `0` | on | Textures the game places in memory are made when it makes or changes their views, holding the levels each view shows, so a texture programs pick by index, as smoke and other particles do, shows once its upload lands rather than once the texture pass reaches it. Until then a slot the game rewrote keeps what it showed, its old picture or nothing, never grey; a draw's own textures and a bake's show at once, their uploads in their own submission. `0` leaves such textures to the texture pass |
| `RAVANA_BAKE_TEXTURES_MS` | milliseconds a frame; `0` turns it off | 1500 | Time a frame may spend bringing up the textures read by the draws that bake characters' skin and decorations while the game loads. With `0`, a source not yet on the card bakes as nothing for the rest of the run |
| `RAVANA_BAKE_EXACT` | `0` | on | After a frame's first draw, the texture pass ahead of a bake runs only when there is texture news. `0` runs it ahead of every bake draw, which is slower |
| `RAVANA_BAKE_SOURCE_WAIT_MS` | milliseconds; `0` turns it off | 400 | How long a bake waits for the memory of a texture it reads that the game has not mapped all of yet, so skin and decorations, baked once for the run, are not baked from black; a frame's bakes wait two and a half times that at most together (1000 ms by default), and a texture whose wait ran out once is not waited for again. A texture already uploaded whose memory is partly gone keeps what it holds. `0` bakes from what is there, black for the rest |
| `RAVANA_BAKE_COARSER` | `1` | off | A texture a bake reads whose finer levels the game has not mapped is read from its finest levels that are there, blurred rather than black, and a copy already filled from them is kept for the bake rather than replaced by one with black where pages are missing; skin and decorations are baked once for the run. Off, a bake reads the levels its view asks and waits for them as `RAVANA_BAKE_SOURCE_WAIT_MS` says |
| `RAVANA_BAKE_SOURCES_ONLY` | `1` | off | Only a bake's own sources, the textures its draw reads, wait for their memory as `RAVANA_BAKE_SOURCE_WAIT_MS` says and take the blank their material chooses when none of it is there; the other textures brought up while a bake records, by the pass over textures picked by index and the texture events' drain, are left out as a draw's are while their memory is not there, reading a neutral grey until it comes, with no wait and never zeros. Off, every texture brought up while a bake records is treated as one of its sources |
| `RAVANA_BAKE_DATA_GREY` | `1` | off | A data map a bake reads from its material (BC7 in plain colour: roughness, specular and masks) that has nothing of its memory there reads the specular colour of skin, 30 of 255 with a middling alpha, rather than zeros; never grey, which skin reads as a lacquer. Decoration layers still read zeros, so they add nothing. Whatever the switch, a bake's colour base that is not there reads grey, its material and specular bases zeros, and its normal base a flat normal |
| `RAVANA_UNORDERED_NOW_KB` | KiB; `0` turns it off | 1024 | A texture only shaders write, up to this size, gets its card copy as soon as a view of it is written rather than at a draw |
| `RAVANA_TEXTURE_AWAY_MS` | milliseconds | 3000 | How long a texture whose memory the game has unmapped keeps showing before its slot goes blank, so textures the game moves do not flash black |
| `RAVANA_SHOW_AFTER` | `0` | on | A texture the texture pass brings in for programs that pick it by index shows mid grey until its upload is in, so nothing flashes black while uploads wait their turn; a draw's own textures show at once, their uploads in the draw's submission. `0` shows every texture at once, before it is filled |
| `RAVANA_STALE_TEXTURES` | `overlap`, `0` | starts within 4 KiB | When a newly written texture view makes an older view of nearby memory stale: by default when their starts lie within 4 KiB of each other, with `overlap` when they overlap at all, with `0` never |
| `RAVANA_QUEUE_HOST_TEXTURES` | `1` | off | The texture pass also queues textures the card writes: render targets, depth and textures shaders write. Off, it queues only those the game fills |
| `RAVANA_QUEUE_MARKS` | `0` | on | The texture backlog keeps each slot's write number where it can be read without a lock. `0` makes every look take the lock, for diagnosis or measuring |
| `RAVANA_TABLED_TEXTURES` | `1` | off | Keeps slots that draws read through their tables in the texture backlog too |
| `RAVANA_TABLED_REREAD` | `0` | on | Takes a slot out of the texture backlog at every table read in a frame, not just the first, for slots the game writes again between draws. `0` takes it out at the first read only |
| `RAVANA_TABLED_MARKS` | `1` | off | A table's read of a slot waiting in the texture backlog, and a slot made again showing no texture to bring up, mark it taken at its write with no lock, where each took the backlog's lock, the lock every thread binding draws meets on; a marked slot counts as not waiting from then on, and the texture pass takes the marked ones out at its next look. Off until runs show it right |
| `RAVANA_TABLED_MARKS_CHECK` | `1` | off | With `RAVANA_TABLED_MARKS`, one slot in 16 marked taken is found again the locked way: the backlog's lock is taken and what it holds of the slot compared with what its shadow says, a difference counted on the marks' line and said |
| `RAVANA_KEPT_TABLES` | `0` | on | A table a draw's list makes afresh, whose views all stand on their own (none left null or showing a stand-in, no constant view over bytes filled into the list's scratch), is kept in a heap of the processor's by its records, and a list making a table of the same records later copies its views in at once with one copy, where it made each view. A kept table stands while what its views show stands, as a view kept per record does. |
| `RAVANA_KEPT_TABLES_CHECK` | `1` | off | With `RAVANA_KEPT_TABLES`, one kept table copied in 16 is made again into slots of its own and compared, every view's bytes and every entry's stride and hold, a difference counted on the kept tables' line and said and the table let go; the list's slots show the views made |
| `RAVANA_TABLE_CENSUS` | `1` | off | A line a second on what the binds' tables hold and read: per frame the calls and the tables bound made afresh, read where the title put them or read where they lie for want of room, the slots made afresh and the descriptors programs read from tables and pick by a root constant, each also per call; the constant entries of tables made afresh whose bytes lie in the title's graphics heap fed on the card and those elsewhere, and the tables by the same; the distinct records the tables made afresh name in the last frame, the most in a frame this second and so far, and those of the second; the entries programs read other than whole as a descriptor, and the programs that do. For sizing tables bound as lists of slots; costs a bit set for each entry made afresh |
| `RAVANA_SPANS_QUICK` | `0` | on | A view written into a slot that holds no placed texture view, and may hold none, leaves the lock of the heap's placed views alone. `0` takes it for every view written |
| `RAVANA_HEAP_SPREAD` | `0` | on | The pass over buffers shaders pick by index looks at a sixteenth of them each frame, and at any new ones. `0` looks at all of them every frame |
| `RAVANA_BUFFER_KEEP` | `0` | on | The pass over buffers shaders pick by index keeps the range of title memory a buffer slot reads, where it found it again each time it looked: while the slot's record is the one its range came from and still names a view, and what finding it rested on stands, the title's graphics heap while it is fed, else every answer the memory table gives; a range that fell back to the copy holding its buffer is never kept. The ranges are joined by copy as they change, where the pass joined them all each frame. |
| `RAVANA_BUFFER_KEEP_CHECK` | `1` | off | With `RAVANA_BUFFER_KEEP`, the first of every 16 ranges a pass keeps is found again and compared, a difference counted on its line and said, the range found taken |
| `RAVANA_BUFFER_PASS_JOB` | `0` | on | The pass over buffers shaders pick by index runs as a job on a helper thread from the frame's first bind of a heap's stride table, its looks over 1,024 slots or more spread over the helpers free to help, while the list that bound it goes on; the ranges it finds are brought up to date with that list's submission, at the place among its steps where the pass began, the submission waiting only while the job is unfinished. A line a second tells the jobs, their time and the waits. |
| `RAVANA_DEPTH_TWINS` | `0` | on | Depth textures that shaders also write get a colour twin for those writes; one with a stencil plane gets one for each plane, the stencil copied through a buffer, a 32-bit float depth plane copied and a 24-bit one drawn back from its twin when the list closes. Only the list that wrote a twin gives it back. `0` makes none |
| `RAVANA_TEXTURE_GUARD` | `0` | on | Textures whose guarded memory saw no write are still checked for changes every 8 frames, as the game also writes them through other views of their pages. `0` checks them only when a write was seen |
| `RAVANA_TEXTURE_HOT` | `0` | on | Such textures are checked at every use for 64 frames from their first, and again after a change was found the guards missed. `0` keeps to every 8 frames |
| `RAVANA_PASS_LOOKS` | `0` | on | The pass that brings up textures where a shader picks them by index looks, as it asks, whether a texture that has a picture changed, by the write guards and a digest of its memory, and asks only what changed; a frame's first uploads that may wait go ahead of its lists, and several asks of one texture in a frame are joined. `0` asks every such texture and decides as the frame is sent, the first ask standing and nothing going ahead from there, as before |
| `RAVANA_TEXTURES_IN_PC` | `0` | on | While the card is full, copies of textures that are only read may be made in system memory and brought to the card later. `0` keeps every copy on the card |
| `RAVANA_TEXTURE_ROOM_PERCENT` | percent, 50 to 97 | the budget less 768 MiB or a twentieth of it, whichever is more, never under 90% | The share of the card's budget that texture copies are kept under; idle copies are let go as use nears it. Until texture copies the game fills take a quarter of the budget, up to 2 GiB, they always have room |
| `RAVANA_TEXTURE_DETAIL` | `auto`, `on-demand`, `all` | `auto` | How many levels of each streamed texture the game asks for, as the settings' textures row sets it. With `on-demand` a drop must earn its keep: one level fewer of every streamed texture while the card's memory in use stands over the target the kept textures keep it under, given back ten seconds on, and not taken again that run, unless the use fell by 256 MB or more by then; a second level only after a first that freed memory, while the use stands past halfway from the target to the budget, before it reaches the budget, on the same terms; and a level that freed memory given back once the use with what it freed fits under the target again. The game drops the levels and reads them back itself, and with the card levels they leave the card and come back to it. `auto` is on demand on a card with less than 12 GB of its own and `all` on a larger one; `all` leaves the game its own choice. A line says each drop, what it freed when its ten seconds end, and each give-back, with `freed_mib`, the fall of the use, and `emptied_mib`, the fall of what the card holds outside the free space of the blocks textures are cut from |
| `RAVANA_CARD_ROOM_FOR_TARGETS_MB` | MiB, at most 8192; `0` for none | 3072 times the share of the screen DLSS renders when it runs (about 1030 for Balanced); 1536 for the Series S, whose game keeps its own sizes whatever upscales them | Room texture copies leave on the card for the render targets the game has not made yet, as those are made whatever the room |
| `RAVANA_CARD_ROOM_FOR_TARGETS_SETTLE_MS` | milliseconds; `0` keeps the room for the run | 20000 | Once render targets hold half that room and have not grown for this long, their room is given back to texture copies until they grow again |
| `RAVANA_ROOM_REAL` | `0` | on | No new texture copies while the card's use is within 256 MiB of its budget, whatever its line. `0` goes by the line alone |
| `RAVANA_REUPLOAD_WHEN_FULL` | `0` | on | While neither the card's memory nor system memory has room for more texture copies, textures that have their copies are still refreshed. `0` turns them away with the rest |
| `RAVANA_FULL_CARD_PASS` | `0` | on | While there is no room for more texture copies, the texture pass holds back the textures it turns away, until there is room or for 16 to 256 frames, fewer the longer since its last run, and stops after 1,024 of them. `0` leaves them due and stops after 256 |
| `RAVANA_POOL_GIVE_BACK` | `0` | on | While the card stands past its line, each sweep gives back the two emptiest blocks of texture copies whose pieces only copies unused for two seconds hold: those copies are let go, to be made again at their next use, and the emptied blocks leave the card rather than stand all but empty. A copy a slot shows is never let go |
| `RAVANA_POOL_LEAVE` | `0` | on | While the card's memory in use stands past the kept textures' target (6,410 MiB of a 7,123 MiB budget), each second the emptiest blocks textures are cut from, half full or less, leave the card: one for every 128 MiB past the target and one more, four a second and eight at once at the most, while the other blocks keep free the room the next textures need. The streamed textures in a block leaving are made again in the free space of the blocks that stay and copied there on the card, 512 a second or 2,048 past the budget, kept ones are dropped and idle copies let go, and the block is given back once empty; one not empty in 20 seconds stays and is not chosen again for a minute, as does one a texture no other block has room for is cut from, before a block is made for it. Neither the blocks nor the card's kept heaps keep an empty one past the target. So the holes the game leaves as it drops textures, at a cut to another place or a lower texture detail, go back to the card instead of standing as free space Windows counts in use. The line on the card's memory says each second the blocks, what their pieces hold, the room free and resting in them, those leaving, left and staying, and the textures moved |
| `RAVANA_POOL_BUDGET` | `0` | on | The card's blocks of texture copies grow only while the card's use with another block stays under its line, as one budget for the card: past it a copy takes the free space of the blocks there are, and one that finds none is made from its levels that fit 256 KiB and grows once a block fits again. A texture that still finds no free piece, as the card levels of streamed textures, which have no smaller form, has a block made all the same rather than an allocation of its own, which takes 64 KiB however small the texture |
| `RAVANA_SHOWN_ALWAYS` | `0` | on | No texture the game shows is turned away for room: while neither the card's memory nor system memory has room for more copies, the texture pass makes each from its levels that fit 256 KiB, 512 a pass, as every copy made while the card is full starts then, and they grow to every level once there is room, so a camera cut shows blurred surfaces for a moment rather than missing ones. A cut's burst of 256 or more waiting textures takes three times the pass's time and bytes. The room kept for buffer copies and render targets stays theirs: a texture with no room outside it is made small rather than taking it |
| `RAVANA_UPLOAD_STAGE_MB` | MiB, 1 or more | by the card memory texture copies are kept under: 96 up to 6 GiB, 192 up to 12 GiB or when unknown, 256 under 20 GiB, 384 from 20 GiB; 128 at most with 32 GiB of memory or less | How much texture data one window, a frame or 33 ms at most, stages for upload while the game presents frames. Its first upload always goes; the rest wait for the next submission. While no frames come, everything due is staged at once |
| `RAVANA_ROOT_UAV_WRITES` | `0` | on | What a shader stores through a root unordered view counts as written over the rest of its buffer's copy, so it is brought back into the game's memory and no refresh puts older bytes over it before then. `0` leaves such stores out, as before |
| `RAVANA_WC_NO_BACK` | `0` | on | `0` brings back what shaders write into write-combined memory, which the game's processor writes and its card reads and never the other way; by default those writes stay on the card |
| `RAVANA_WC_KEEP_STORES` | `1` | off | Copies of the game's write-combined memory whose shader writes stay on the card send up only the bytes the game changed, so a refresh no longer puts older bytes over what shaders wrote there |
| `RAVANA_WC_NO_BACK_MIN_KB` | KiB | 1024 | The least size of a copy of write-combined memory whose shaders' writes stay on the card |
| `RAVANA_EXACT_POOL_MB` | MiB, `0` for none | 320, or 256 with limited RAM | The most memory kept for reuse by the pool of exact copies of buffer views; the sweep trims it, and drains it while the PC is short of memory. `0` keeps no pool |
| `RAVANA_UPLOAD_AHEAD` | `0` | on | While unfilled textures show grey, the first upload of a texture that shaders pick by index is read, detiled and copied by two threads of their own on a copy queue of their own instead of with the frame that asked for it, at most 96 MiB at a time, and the texture shows once it is there. `0` uploads it in the asking frame's lists, within the staging budget, as before |
| `RAVANA_REUPLOAD_AHEAD` | `1` | off | A texture the texture pass finds changed in memory after its upload is read and detiled by a thread of its own while the frame is still being recorded, and the frame's submission takes those bytes rather than read the texture again, as long as its memory still holds them; the copy itself is still made by the submission, so nothing shows an older picture. Off, it is read in the submission |
| `RAVANA_LEVELS_BY_VIEWS` | `0` | on | A copy of a placed texture holds only the levels the game's views in its descriptor heaps show: made from their lowest level where another view asked for the whole texture, and made again from there when it holds levels below every level viewed, so levels whose memory the game never streamed are not uploaded as black. `0` keeps a copy whole once any view asked for level 0 |
| `RAVANA_PARTIAL_UPLOADS` | `1` | off | A texture whose memory the game has not mapped all of yet is never uploaded with black where pages are missing: its copy holds the coarser levels whose memory is all there, shown blurred rather than black or patched, and grows to the finer levels within a few frames of their memory coming; a texture none of whose memory is there yet, as at a cut, reads a neutral grey (a flat normal for normal maps, a middling roughness, cover just under a half so hair and leaves stay unseen rather than grey sheets) until its smallest levels come. `1` uploads what can be read with black for the rest, fills an unfilled copy with black, and lets grey textures show whatever their copies hold once their wait is over, as before |
| `RAVANA_TEXTURE_HOLDS` | `0` | on | A texture slot the game rewrites with the same texture, at the same address with the same description, keeps showing its old picture until the texture's new copy is filled, as after the game streams a texture out and back, for 120 frames at most; a slot rewritten with any other texture shows the new one at once, but for those `RAVANA_TEXTURE_EVENTS` serves, which keep their old picture whatever it was. `0` shows the new copy at once, grey or blank until it fills |
| `RAVANA_TEXTURE_REGISTRY` | `1`, `2` | off | Placed textures taken at the game's own view writes, as the game says their levels are complete: at `1` in shadow, their levels read and detiled on a texture thread of their own and let go, counted on a line each second, nothing shown; at `2` their host textures are filled by one copy list ahead of each frame's lists and shown by their slots once no earlier frame can read them unfilled, with no uploads asked of the frame's lists, and bakes read them as filled. Entries leave when the game gives their memory back, heard at its streaming pager's releases or the arena's, or after a while unseen. At `2` a view slot the game frees is held back from its pool, showing what it showed, until three frames have begun and the work sent by then has finished, and a texture the game fills is uploaded again when its lock that may write is closed and, for video, at each frame the player writes back, with every texture the game fills at the address of a texture object the game made there itself; views of memory where such an object or a texture the card writes lies are left to those textures, and a slot still showing a texture whose memory the game gave back goes empty two frames later, once the work sent by then has finished |
| `RAVANA_UPLOAD_STAGE_MS` | milliseconds, 1 or more | 8 | How long staging texture uploads may take in one window |
| `RAVANA_STAGING_CAP_MB` | MiB; `0` turns it off | 256 | The most texture data staged for upload that submissions still on the card may hold. Past it, a submission that must upload a texture first waits until enough of them have come back, and uploads that may wait go with a later submission; a submission over it alone still goes. A line a second tells what was staged, what was held then and at most, and the waits with the longest |
| `RAVANA_STAGING_WIDE` | `0` | on | The uploads of textures that may wait for a later submission, their first uploads with a stand-in shown meanwhile, are staged a round of eight at a time on the helper threads with the uploads that may not, the staging budget looked at between rounds, where the submitting thread staged them one by one |
| `RAVANA_STAGING_BATCH` | `0` | on | The textures a submission's lead-ins stage are asked of the write log in one batched question before they are staged, the textures lying near each other in one call to the kernel, so the question staging asks for each, one 64 KiB block at a time after the submission's own question has ended, is answered from the log. The lead-ins line counts the uploads and those the batch answered for, as `uploads` and `batched`. |

**Draws, lists and queues**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_THREAD_DIMENSIONS` | `0` | on | A dispatch the game counts in threads is turned into thread groups by the program's group size. `0` takes the counts as groups |
| `RAVANA_INDIRECT_WIDE` | `0` | on, on AMD and NVIDIA cards | The check that bounds indirect draw arguments runs up to 1,048,576 thread groups in one dispatch, as the game's tile passes ask for more than 65,535, and a direct dispatch that is not folded runs as wide. `0` holds it to 65,535, as on other cards, where a pass whose shader reads its thread group's number is folded into rows of groups the card takes instead, so no tile is left undone |
| `RAVANA_CLAMP_TOGETHER` | `0` | on | The check that bounds indirect draw arguments takes the game's executions of one record together, in one pass from the first until anything may have written what they read (the game waiting after a dispatch, by a barrier, a pipeline sync or an indirect draw, a draw whose program stores, or a copy or clear of the game's), where `0` checks each alone, a pass and two waits on the card for every execution. A line a second tells how the executions were checked |
| `RAVANA_THIN` | `0` | on | The game's list calls are written down and applied on Ravana's own threads beside the game's, as a console list call only writes words its card reads later: each call returns at once, with what it points at copied at the call, the render-target and depth views among them, and on a queue with the submission line a submission waits there for its lists' calls rather than in the game's call. `0` applies each call inside the game's |
| `RAVANA_THIN_THREADS` | 1 to 32 | 8 | The threads that apply the written-down list calls |
| `RAVANA_THIN_COSTS` | `1` | off | The threads that apply the game's list calls time each call and tell a line a second of the twenty kinds of call they spent longest on, named by the method that wrote each down, with milliseconds and calls a frame and microseconds a call, and a line of the parts of running draws, mesh dispatches, dispatches and indirect executions: asking the pipeline, depth twins, finding and clamping indirect records, binding, recording and what follows, then binding's own parts (the pass ahead of a draw, the binder, a draw's buffers), the binder's (heaps, table plans, tables read where they lie, tables made afresh, title memory by address, user words, root views, top levels) and the texture passes ahead of draws and buffer passes over view heaps. For finding what makes applying slow |
| `RAVANA_THIN_BAKE` | 0 to 2 | 2 | While list calls are written down, how a list that binds a bake pipeline is applied: 0 on Ravana's threads like any other; 1 at the game's calls from that bind until it binds another pipeline, once its own written-down calls are applied; 2 as 1, once every list's calls written down before are applied too |
| `RAVANA_CLAMP_PAST_DISPATCHES` | `0` | on | The checks' shared pass stays open past the game's dispatches until it waits for them, by a barrier, a pipeline sync or an indirect draw, as what a dispatch writes is not there for later commands before such a wait; `0` closes the pass at every dispatch, many more passes, each a wait on the card |
| `RAVANA_CLAMP_QUIET` | `0` | on | A pass bounding the game's indirect records writes places of its own, which no execution before it read, where the card takes enhanced barriers, rather than moving the list's one set of places to be written and read again, which held each pass behind every execution of the passes before it; it waits for what may have written records only when a dispatch or a storing draw came since the list last waited for every write, and one barrier after it orders the executions after its writes |
| `RAVANA_CLAMP_SHARED` | `0` | on | The buffers that bound the game's indirect records, a list's budget and the read-back buffer its words come back in, its scratch, the places of its passes and the buffers of its quiet passes, go back once the card has run the list, and the next list that bounds records takes the smallest that fits, where every list kept its own across recordings, about 425 MB of the card's memory in a city drive. At most 64 MB are kept so; a line a second tells those taken, made, given back and let go. `0` has every list keep its own |
| `RAVANA_CLAMP_MADE` | `0`, `dispatches`, `all` | on, every kind but mesh | The game's indirect executions of one record with no count are run from the record where it lies, as the game made it, with no check bounding it first, every kind but mesh dispatches unless set or with `1`, and only the dispatches with `dispatches`; mesh dispatches stay checked, as the game's mesh records name only their X groups and the check runs them as X by one by one: one barrier orders them after what may have written their records until anything may write them again, where the card takes enhanced barriers; elsewhere they are checked as before. Nothing bounds those records then, neither the list's budget nor the cuts to what the card takes, so a record left as garbage runs as it is. With `all` mesh dispatches run as made too, but only where `RAVANA_MESH_RECORDS=1` makes the tessellation pass, the one writer whose mesh records leave Y and Z at 0, store its records as X by one by one; then no mesh dispatch goes through the checks, and none runs together with others (`RAVANA_CLAMP_RUNS`). On by default: in the prison's sunlit rooms the checks took three quarters of the card's time, about 750 ms a frame |
| `RAVANA_CLAMP_TITLE_ORDERS` | `1` | off | Records run as made (`RAVANA_CLAMP_MADE`) take a barrier of the game's own as their order where it orders the argument fetch after shaders' writes, with none of Ravana's recorded for them: one whose work before writes through unordered views or has any access, and whose work after holds every stage or the argument fetch with any access or the argument read, as the game's barrier groups and waits are passed with their own scopes (`RAVANA_TITLE_BARRIERS` 1 or 2). It stands until what may write records comes, as Ravana's own barrier did. The clamps' line counts the executions it stood for as title_ordered. Off until runs show it right |
| `RAVANA_MERGE_BARRIERS` | `0` | on | The game's barrier calls passed with their own scopes (`RAVANA_TITLE_BARRIERS` 1) that come back to back, with nothing recorded between them, go to the card as one call: a list holds a call's barriers until anything else is recorded into it, and a call coming meanwhile joins them, with, for each earlier barrier whose work after meets a later one's work before, one barrier from the earlier one's work before to the later one's after, the order the second call waiting for the first gave; a call holding a full barrier, or more than 32 barriers, makes one full barrier. The barriers' line counts the calls merged a frame. `0` records each call as it comes |
| `RAVANA_TITLE_BARRIERS` | `0` or `2` | `1` | The game's barrier groups are read and passed to the card with their own scopes, where the card takes enhanced barriers: each buffer and texture entry becomes a global barrier of its own syncs and accesses, so the card waits only for what the game waits for, where every group was a wait for every unordered access; an entry that orders nothing is dropped, a value the game's own mappings do not give or a group not read becomes one full barrier, and an access pair no global barrier may have keeps its syncs with any access. Textures keep the states Ravana moves their copies to at each use. The game's cache actions record nothing and its waits for earlier work one barrier from all work to all work. With `0` every group is one wait for every unordered access again. A line a second counts the calls and what their entries came to. With `2`, where the card also makes textures in a layout, the copies of textures the game writes, its targets, depth targets and unordered textures, are made in the layout the game made them in and its texture barriers move them as it states, with no move of Ravana's own at each use, while copies of textures the game only fills stay in the common layout, which holds all their uses; a depth texture's twin is given its texels at the barriers into and out of unordered access; Ravana's own work on a laid copy, its uploads, read-backs, the present, the frame capture, DLSS and the plain scale, takes it to a layout of its own and back; a line a second counts the texture barriers, the twins, the brackets and any barrier that found its copy in another layout, which should stay 0, and the first eight such barriers are told with the copy's format, size and flags, the layout stated and the one it was in; entries whose stages or accesses the game's mappings do not give are told as they come; frame generation is told a laid copy's layout as the state that stands for it, and the layouts no state stands for exactly, a direct queue's, are counted and told. At start a line says the level asked for and the one in use, with whether the card takes enhanced barriers and makes resources in a layout |
| `RAVANA_UNFOLDED_INDIRECT` | `0` | on | On an AMD or NVIDIA card whose driver runs dispatches past D3D12's documented 65,535 groups along an axis, the game's indirect dispatches of programs that read their group's number run by the dispatch's own signature: one of one record with no count runs from the record as made, as other dispatches do, rather than through the clamps' pass, which took some 260 a frame and 3.3 ms of the card's time in the prison. Nothing checks an indirect record against that limit, so this holds only because such a driver takes wider ones; any other card, or `RAVANA_INDIRECT_WIDE=0`, keeps the clamp folding those dispatches into rows |
| `RAVANA_CLAMP_PASS_CALLS` | `1` | off | The checks' shared pass closes on every call of the game's that records, its barriers and the state it sets among them, as it did before it closed on the game's copies and clears alone: many more passes, each a wait on the card, to set beside the default |
| `RAVANA_CLAMP_EMPTY` | `0` | on | An indirect execution the checks' shared pass bounded reads its count from the pass as well as its record: the pass writes 1 after a record that runs anything and 0 after one that runs nothing (no vertices, no instances, no groups along an axis, or run empty past the list's budget), so the card skips an empty execution where it would run it with nothing to do. The count comes from the record the pass wrote, so a record with any work always runs. Mostly the game's mesh dispatches, as other kinds run as made (`RAVANA_CLAMP_MADE`). The budget's line a second tells the records a frame the passes wrote empty, on or off. `0` runs every such execution, the empty ones too |
| `RAVANA_CLAMP_RUNS` | `0` | on | The game's indirect executions of one record that the checks' shared pass bounds, mostly its mesh dispatches, run together: an execution by the same pipeline and of the same kind as the one before it in the list, with nothing recorded between them and nothing else it binds changed, joins it in one execution on the card whose command signature sets each record's root constants and constant buffer views before its draw or dispatch. The pass writes each record of a run whole, those root arguments with it, and in front of the run's first record how many of its records run, so the first execution of a run is recorded at once and a later one joins by adding its record: nothing is held back. With `RAVANA_CLAMP_EMPTY` the count stops at the last record that asks for any work. A line a second tells the runs begun, the executions joined, those run alone and why the others did not join. `0` runs each execution alone |
| `RAVANA_CARD_AWAKE` | `0`, `turns` | on | Keeps the card's clocks up between the game's submissions: while one went out in the last quarter second, a small counting program runs on a compute queue of its own, so the driver never sees the card idle and lowers its clocks. `turns` keeps it on and off by turns of 20 seconds, said in the log at each change, to compare the two in one run |
| `RAVANA_CARD_STAMPS` | `1` | off | Stamps each submission with the card's own clock and tells a line a second of how long the card worked on our submissions and stood between them, a frame, apart from the time Windows takes to hand each over, which the frame line's card time holds |
| `RAVANA_CARD_LEDGER` | `1` | off | Ravana counts each of its own buffers, textures made apart from the pool's blocks and colour twins by the line of code that asked for it, until it goes, whatever this says; with it, lines of their own tell every five seconds where the card's memory goes by each such line: the pool's blocks, each maker's mebibytes and objects, the descriptor heaps, ray tracing's slabs, frame generation's estimate and what none of them names (the driver's own, the libraries' and the swap chain's), beside the game's alias pool size; the alias pool's copies beside the title memory they stand for, and the allotments' buffers by how full they are; and what holds the texture blocks: blocks by how full they are, their largest free ranges, and the bytes copies in use, idle copies and streamed levels hold in them. For finding what holds the card's memory |
| `RAVANA_CARD_TIMES` | `1` | off | Stamps the card's clock in the game's lists each time the program their work runs changes, and tells a line a second of the forty programs the card spent longest on, by their stages' short hashes, with milliseconds and calls a frame and their share of the card time measured; Ravana's fill light counts as one. A list's start counts from its reset to what it records first, Ravana's lead-in lists, their uploads and the moves of the copies their lists name, count as `lead-in`, and the game's barriers before a list's first work count apart as `title barriers before work`, and those after it, up to the work after them, as `title barriers between work`; the line also tells the lists started and the lead-ins a frame. Each list carries the game's queue it was sent on, and a second line tells the card's time a frame by that queue, named by the kind of list it runs and its address, with its lists a frame. Read a frame or two late, for finding what holds the card |
| `RAVANA_CARD_TIMES_WINDOW` | `seconds,length`, such as `140,150` | none | With `RAVANA_CARD_TIMES=1`, sums every program's card time by the game's render phase from that many seconds after the game opens its input, the clock `RAVANA_CAPTURE_BURST` counts from, for that long, and writes it at the window's end to `card-times-<process>.tsv` in the logs folder: a line a phase and program, the card's longest first, with its milliseconds and calls a frame and its share of the window's card time, where the line a second tells only the forty longest. Phases are told apart with `RAVANA_PHASE_TIMES=1`, `-` without |
| `RAVANA_TITLE_WAITS` | `1` | off | Times where the game's own threads wait, on the supported build: at each frame's end for the frame before, for every frame in flight, at the present, in flushes that wait for the card, synchronous read-backs, drains and waits for all queues, and on a list ring with no list free; its submissions and async batches too, and every wait on the card's fences, inside those or outside them. A line a second tells the calls and milliseconds of each, a frame, and the faults taken on the console's monitor and wait instructions the card waits spin on, for finding what the game stands behind |
| `RAVANA_FENCE_SLEEP` | `0` | on | The game's waits on its card fences sleep until the fence's value is reached, woken the moment it is set, instead of the game's own loop, which watches the value with the console's monitor and wait instructions, two faults Ravana answers on each pass, and never gives its processor core away for the whole wait, the frame-end wait included. A lost device still goes to the game's own wait, which reports it. On the supported build, its code checked first. |
| `RAVANA_PHASE_TIMES` | `1` | off | Tells the game's render phases apart, on the supported build: each list call carries the phase the game was recording when it made it, and a line a second tells the phases that made the most calls, each with its calls, draws, dispatches and, with `RAVANA_CARD_TIMES=1`, card milliseconds a frame, `-` for calls made outside every phase |
| `RAVANA_SKIP_PHASES` | phase numbers, comma-separated | none | For measured comparisons only: the phases named record nothing but their begin and end, as the game's own empty phases do, so what they would draw keeps what an earlier frame left. The picture changes |
| `RAVANA_ML_GRAPH` | `skip`, `half` | the game's own | For measured comparisons only, on the supported build: the game's compute graph of small tensor operations, 300 to 1,400 tiny dispatches a frame in one render phase, records none of the jobs queued for it (`skip`) or every other frame's only (`half`), its waits kept; the models that queued the jobs read what the jobs last wrote. A line a second tells the jobs held back and recorded a frame. What reads the models' results is not known, so the picture may change |
| `RAVANA_GAME_SPLIT` | `1` | off | Splits the game's own time for a run to read before any of it is cut. The game's render thread, the one longest in its render phases, else the busiest thread the game started, is sampled about 500 times a second: frozen for a few microseconds, its registers and stack words read, and run again. Each sample counts as the game's own code, a call into Ravana running or waiting, a fault being handled, a wait the game made by the place in its code, the system's code, other libraries or nothing known. The phases are timed without the phases they call, with the share entered on the processor's fastest cores. Every thread of the process is read once a second for its processor time, name, whose code started it and the kind of core it would rather run on. Two lines a second: the render thread's frame in milliseconds by what it did, its longest waits and phases, how many samples and how long each froze it; and every thread's processor time a frame, by the game's, Ravana's and others', the busiest named. It also times the game's waits as `RAVANA_TITLE_WAITS=1` does. Off, nothing samples |
| `RAVANA_TITLE_PACE` | `0` | on | Lets the opening's movie cards play to their end below 30 frames a second, on the supported build: a silent card's movie moves one frame a game frame while the scene that shows it runs by the clock, so at 15 frames a second the card closed halfway, before the game's name. While a card the game's scenes show plays (a movie a scene made, or a timeline clip's movie), every timeline moves at most a thirtieth of a second a frame, so the card waits for its movie; at 30 frames a second or more nothing changes. The movies the game plays by itself in free play never hold the timelines, and neither does a card that has stood at its last frame for 90 frames. A line a second tells the frames held and the card that held them with its frame, and a card that stops is told with the frame it reached |
| `RAVANA_RAIN_RANGE` | `0` | on | In rain, builds the weathering's height map, which keeps sheltered ground dry and lays the ground fog, with the height range of the rain's own depth map, on the supported build: the game copies the depth map's view for its draws at the frame's hand-over but reads the range when the map is built, by when the next tick may have moved it, so for a frame whenever it moved, sheltered and open ground swapped their wetness and the ground fog jumped. The range is copied with the view and the build reads the copy; once a minute it did, a line tells how often, and how often the game's own range had moved on by then. `0` reads it as the game leaves it |
| `RAVANA_TITLE_SYNC` | `0` | on | Keeps the opening's movie cards in time on the supported build, the game's name at the end of the name card among them: a silent card's movie moved one frame each time the movie thread ran, so below 30 frames a second the scene closed it halfway. Each card's movie is given a time source through the game's own call, as the game's other systems give theirs, and its player decodes forward to the frame that time asks for, dropping the frames it is late for: a timeline clip's movie keeps the time since the clip's window opened, and a movie the movie system plays for a scene the time since it first played. Every card is told as it ends, with the frame it reached against its frames, the states its player went through and the frame it showed each second. `0` leaves the movies at the game's own pace |
| `RAVANA_HOLD` | `seconds,length`, such as `98,6` | none | Holds every timeline still for that many seconds from that many seconds after the game opens its input, so a cutscene's camera and people stop while its frames are still drawn, for measuring how the picture changes when nothing moves. The start and the end are logged. It works through the movie cards' pacing, so `RAVANA_TITLE_PACE=0` turns it off too |
| `RAVANA_WEATHER` | a weather type's name, `0x` and its hash, or `wettest` | none | A test tool: the game holds that weather type every frame, on the supported build, through the forced type its own weather cycle applies, from the moment it has its weather types and again after every load, so a scene has the same weather every run; `wettest` takes the type with the most rain. The types are told once with their hashes and rain, and a line each second tells the previous and next types and their blend, the forced type, rain, wetness, puddles and dust |
| `RAVANA_WETNESS` | `0` to `1` | none | A test tool: holds the wetness and the puddles the game's scripts can set, on the supported build, so roads are wet from the first frame rather than after the game's rise; below 0 leaves the game its own |
| `RAVANA_RAIN` | `0` to `1` | none | A test tool: holds the intensity of the card's rain, on the supported build, whatever the game finds at the camera; below 0 leaves the game its own |
| `RAVANA_TITLE_SYNC_TRACE` | `1` | off | Traces the movie cards' playback for finding stutter: each pass the movie thread makes over a card in its first six seconds, with the frame, the frames it moved on and the pass's milliseconds, and a line a second while a card plays with its passes, their average and longest milliseconds, the frames they moved on, the most in one pass and the passes that moved it on by none |
| `RAVANA_SCISSOR_TEST` | `full` | the game's scissors | Widens every scissor to the whole target, to tell geometry that is clipped from geometry never drawn |
| `RAVANA_QUAD_MASK` | `0` | on | Draws keep to the pixels the game's quad sample mask keeps, as on the console: the game fades one level of an object's detail into the next by drawing both with complementary masks over each 2x2 block of pixels, a quarter more of the new one every few frames, and fades things in and out the same way. A draw under such a mask runs a copy of its pipeline whose pixel shader drops the pixels the mask leaves out, made the first time it is needed and drawn whole until then, and a draw keeping no pixel is skipped; every other draw is untouched. A line a second counts these draws. `0` draws them whole, both levels at once, which shows as speckled, flickering distant trees, railings and edges |
| `RAVANA_COLOUR_EXPORTS` | `0` | on | Pixel shaders hand colour to render targets of 16 bits a channel or fewer as the console has them do: as 16-bit floats, each rounded toward zero, which an 8-bit or 10-bit target, the game's picture and many of its lighting inputs among them, then rounds to its nearest step, so such a target holds what the console's does, where the PC's own rounding of 32-bit values lands about one value in twenty of an 8-bit target's upper half, and one in four of a 10-bit one's, a step higher. Float targets hold the same either way. A pixel shader is translated once more for each set of target formats it draws into, a few dozen of the game's. `0` hands every target 32-bit values for the PC to convert, as before |
| `RAVANA_NAN_SCRUB` | `0` | on | A pixel shader's float colours, and the floats any shader works out and stores to a texture or a typed buffer, 16-bit ones too, also where they reach the store through a branch, a join or a choice of such floats, land as 0 where they are not a number or infinite, so one such value does not spread through the game's exposure, blurs and the upscaler's history into black patches that stay. The console has no such guard. Words a shader packs or moves as integers, the sky's packed light and its -1 markers among them, and what a shader stores to its own raw buffers, are stored as they are. `0` stores every value as worked out |
| `RAVANA_LIST_POOL` | `0` | on | Command lists that have run are reset and kept, up to 512. `0` makes a new one every time, which costs tens of milliseconds a frame |
| `RAVANA_FRESH_OPEN` | `0` | on | Each submission leaves a game list's fresh card list open and empty for the game's next reset. `0` closes it at once |
| `RAVANA_QUEUE_WAIT` | `0` | on | Queues honour the game's fence waits and the memory waits its lists record. `0` ignores both, only for finding a hang |
| `RAVANA_SPLIT_WAITS` | `0` | on | A submission's lists are split at their memory waits. `0` drops the waits |
| `RAVANA_CUT_WAITS` | `0` | on | Lists are cut into parts at their memory waits. `0` drops the waits |
| `RAVANA_WAIT_FORCE` | `0` | on | At each present, queue waits that nothing has met are passed, as waits are not kept across frames. `0` keeps them, which can stall the picture |
| `RAVANA_SUBMIT_LINE` | `0` | on | The game's queues put their submissions, signals, waits and presents into one line, which a thread of Ravana's works through in order, so the game's threads never stand behind a wait or a card's run. `0` has the game's threads run their work themselves, holding a queue's work behind its waits |
| `RAVANA_SUBMIT_DEPTH` | a number, 1 or more | 64 | How many submissions may stand in the line when a submission returns. Past it the game's thread waits for room, unless everything in the line stands at a wait |
| `RAVANA_SUBMIT_FRAMES` | a number | 1 | How many presents may stand in the line when a present returns: with 1 the frame before must have been shown, with 0 this one too |
| `RAVANA_MAPPINGS_IN_ORDER` | `0` | on | The game's page mappings keep their queue's place, as on the console: they wait behind what the queue was given before them, in the line or behind its wait, and behind what is on the card that may write where they map. `0` maps them at once, as before |
| `RAVANA_MAPPING_SOURCES` | `0` | on | The pool pages each of the game's page mappings takes are looked up when the game asks for it and again when it is made; a line each second counts the mappings and those whose pages moved while they waited, and the first 32 such mappings, then every power of two, are named with the pool, the first moved copy and how many pages moved. `0` looks them up once, when the mapping is made |
| `RAVANA_WAIT_ASK` | `1` | off | A list's wait on memory that is not committed counts as met, asking Windows each time. For a list that waits on memory the game has freed |

**Streaming**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_DSTORAGE_IO` | `handles`, `one`, `overlapped`, `direct` | `handles` | How DirectStorage reads the game's files: a handle for each logical processor, so reads run side by side; `one` the game's handle alone; `overlapped` one overlapped handle; `direct` unbuffered, whole sectors at a time |
| `RAVANA_DSTORAGE_WORKERS` | a number above 0 | the logical processors | How many threads run DirectStorage requests |
| `RAVANA_DSTORAGE_PRIORITY` | -2 to 2 | -1: below normal | The priority of DirectStorage's threads |
| `RAVANA_DSTORAGE_STAGING_MB` | MiB | 256 | The least staging limit: the game's own is raised to it, and it caps how much compressed data is in flight at once |
| `RAVANA_DSTORAGE_HALF` | `1` | off | Submits a queue once half its capacity is enqueued, rather than when the game submits it or it fills |
| `RAVANA_DSTORAGE_RETRIES` | a number | 12 | How many times pages Windows would not take are written again, the wait doubling from 2 ms to 128 ms, before a request fails |
| `RAVANA_DSTORAGE_LOG` | a file | none | Writes a streaming log there: a tab-separated line for each read, each status written and first seen done, each file opened, and each second's mapping costs |
| `RAVANA_WALLS_TRACE` | `1`, `2` | off | Logs every failed DirectStorage request (`1`) or every request (`2`): its source, offset, sizes, options, time taken and result |

**The game's services**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_GAMERTAG` | letters, digits and spaces, 15 at most | `Player` | The name the game shows for its signed-in player |

**Reports and diagnosis**

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_TRAIL` | `0` | on | Keeps the last 96 things done to the card's objects, for the crash report when the card fails. `0` saves a little time a call |
| `RAVANA_LOG_CREATES` | `1` | off | Logs every graphics object the game creates and every one freed at its last release, with where the game called from. For a crash on a freed object |
| `RAVANA_KEEP_FREED` | `1` | off | Keeps graphics objects whole after their last release, so a run shows whether the game used one after letting it go. Memory grows |
| `RAVANA_SHADER_SAVE` | a folder | none | Writes each shader the game uses there as `<hash>.<stage>.cdxil`, its translation as `<hash>.<stage>.dxil` and what that binds as `<hash>.<stage>.txt`, for reporting one that draws wrongly or writing its replacement |
| `RAVANA_SHADER_REPLACE` | a folder | none | Takes each `<hash>.<stage>.dxil` there, a compiled program binding only what that shader's translation binds, in place of the translation's code, before the replacements built into Ravana and whatever `RAVANA_REPLACE` says; the log says each one taken or refused, with what the translation binds |
| `RAVANA_IMAGE_WATCH` | `<name>=<offset>[:<bytes>]`, comma-separated, offsets in hex | none | Reads those words of the game's program image once a second and logs each change, to compare two runs' counters |

</details>

<details>
<summary><b>The shader translator</b></summary>

The translator makes the shaders for the runtime, for `ravana shaders` and for
`ravana warm`. Every switch in the first
table is part of its translation fingerprint, so a change translates every
shader again.

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_WIDE_LOADS` | `0` | on | A scalar load of two to sixteen dwords through a raw view reads them four a call, as bit 64 of `RAVANA_SHADER_OPT` does. `0` reads one dword a read |
| `RAVANA_CONSTANT_ROWS` | `0` | on | A load of constants at a byte the program computes reads each 16-byte row its dwords lie in once, their place in it found once, as bit 128 of `RAVANA_SHADER_OPT` does. `0` reads a row and makes three compares a dword |
| `RAVANA_SHADER_OPT` | bits: 1 dead code, 2 constant folding, 4 reuse of alike results, 8 branch facts, 16 reuse of loads, 32 the first-lane shortcut, 64 wide loads, 128 constant rows | 255 | Which clean-ups and shortcuts the translator takes; `0` none |
| `RAVANA_STRICT_JOINS` | any value | off | Needs a value for every join that feeds one a program reads, not only for those read. Stricter, for chasing translation faults; a program that cannot meet it is refused |
| `RAVANA_F16_NEAREST` | `1` | off | Rounds 16-bit float results to nearest even, as the console does, rather than by the PC's own conversion |
| `RAVANA_EARLY_DEPTH` | `0` | on | A pixel program that the console depth-tests before it runs, and which writes no depth or stencil, asks the PC for the same, so hidden pixels are not shaded first. `0` shades them first |
| `RAVANA_FILTER_3D` | `1` | off | A sample at level 0 of a volume texture through a linear, clamping sampler reads eight texels and blends them in the program, rather than through the sampler |
| `RAVANA_MESH_OUTPUT_STRICT` | any value | off | Refuses a mesh program whose outputs pass the PC's 32 KiB even at its thread count, rather than giving it those limits |
| `RAVANA_GROUP_SYNC` | `0`, `1` | every barrier waits | How far barriers wait for the whole thread group: `0` they only fence, `1` they wait only where every lane runs them |
| `RAVANA_LDS_LOOP_ATOMICS` | `0` | on | Group-memory atomics in a loop take a fence where the two halves of a console wave would otherwise meet. `0` leaves it out |
| `RAVANA_MESH_RECORDS` | `1` | off | The tessellation pass stores its mesh dispatch records as X by one by one, and the records it stores run where they lie rather than through the indirect clamp, while every other writer's mesh records are clamped as before; each view a call binds over those records is counted and the first few named by program in the log, so a run shows whether anything reads them |
| `RAVANA_FIRSTLANE_ALIKE` | `0` | on | A first-lane read of a value the same in every lane, made of scalars, constants and loads from addresses made of them, does not make a compute program run with the console's lanes, so a 64-lane program with no other read of other lanes, such as the shadow tiles' classification, keeps the PC's lanes rather than running each console wave as two PC waves that claim thread numbers and meet. `0` counts such a read as a read of other lanes, as before |
| `RAVANA_WAVE_BASES` | `0` | on | A compute program of 32-lane waves that reads other lanes, in a thread group of more than 32 threads, has each PC wave take its threads' console numbers from a counter the group shares, as the card need not give a wave 32 thread numbers in a row: it packs a group whose sides are both even in squares of four threads, two rows at a time, so each of the two waves of a group of 32 by 2 holds half of both rows. `0` takes them from the thread numbers, as before, which runs some threads twice and others never where the card does not |
| `RAVANA_FIRSTLANE_OWN` | `1` | off | A first-lane read where not every lane of a 64-lane console wave runs takes the PC wave's own first lane, rather than being refused |
| `RAVANA_LDS_FIRST_THREAD` | `0` | on | The constants a thread group's first thread alone stores to its shared memory, for the other threads to start from, are stored even where that thread's lane has already left, so the group starts from them rather than from what an earlier group left there. `0` stores them only where the lane still runs, as the console does |
| `RAVANA_INDIRECT_FOLD` | `0` | on | A dispatch of more than 65,535 thread groups along X, past what a card takes along an axis, whose shader reads its thread group's number, runs folded into rows the card takes, each group finding its own number; for indirect dispatches this is past the widest the card runs. `0` cuts such dispatches at 65,535 |
| `RAVANA_WAVE_LOCAL` | `0`, `idiom` | on | Whether a 64-lane program may run as two 32-lane waves that never meet: `idiom` only where that is proven exact, `0` never |
| `RAVANA_WAVE_WIDE` | `ruled`, `scenes`, `kernels`, `1`, `0`, any other value | `ruled` | Which programs stuck otherwise take their branches as a whole console wave, exact but slower, as every such branch costs the card a meeting of its two waves: `ruled` widens first only the programs whose console wave is their unit of work, a few more after their exact forms, and every other program only last of all, after the approximate local forms; `scenes` the earlier order, the programs widened whole by name, the scene kernels and every program whose other forms would give a lane otherwise than the console, where widening it is exact; `kernels` that without the exact widenings; `1` every one, `0` none, any other value only programs that read a lane mask as data |
| `RAVANA_WAVE_WIDE_SKIP` | short keys, sixteen hex digits each, commas between | none | Programs taken out of widening, by the short key the logs name them by: each runs as it did before the whole-wave table and the exact widenings, widened only where it reads a lane mask as data, so one suspect program can be cut alone |
| `RAVANA_START_MASKS` | `0` | on | Where each console wave's two halves meet on their own, a lane mask the program starts with, read as a number, is exchanged in its first block; `0` refuses it there as before, so programs such as the tiled cascade shadows run in local waves |
| `RAVANA_SECTION_JOINS` | `0` | on | A whole-wave section's value leaves it through a join only where something reads that join; `0` counts every join, as before, so sections such as the water volumetrics' sums are not followed |
| `RAVANA_EXACT_FIRST` | `0` | on | A compute program whose first form reads a first lane where not every lane of a console wave runs, which the two halves cannot exchange, takes the first of its forms without early-outs, without skips or, where its waves only allocate, in local waves that is exact; `0` keeps the first form |
| `RAVANA_WAVE_DEEP_SKIPS` | `0` | on | Tries a program without its skips, scalars followed, before taking branches as a whole wave. `0` leaves that form out |
| `RAVANA_WAVE_FORMS` | `idiom`, `pairs`, `marks`, commas between, or `1` for every one | none | Further forms for 64-lane compute programs on a 32-lane card: `idiom` proves more programs exact as two 32-lane waves that never meet where their waves only reserve slots, so they take that form rather than an approximate one or a widening: a lane's place sized by a multiply-add, a value written under a lane condition and read under the same one, and, for the triangle collections and decal trails, slots reserved on a counter in the group's shared memory, the group's own barriers ordering it; the two triangle collections, which no other form runs, take all of it without the switch; `pairs` runs the thirteen tiled shadow renderers whose wave-wide tests pick one filter for a block with two console lanes on each PC thread, so a 32-lane wave holds a whole console wave and needs no meeting, rather than widened; `marks` keeps, in the forms of fifty-one programs that leave out the branches a console wave takes when it has no lane left, each such branch as a mark, so that such a wave ends at an early-out or walks the skipped code without loading, storing or going round its loops, where it walked it on whatever its registers held |
| `RAVANA_LOOPS_WAVE` | `0`, `2` | compute programs in 64-lane waves on a 32-lane card | Which compute programs are tried again with their loops' branches taken by each PC wave: `0` none, `2` every one |
| `RAVANA_HOST_FLOAT` | bits: 1 the order of -0 and +0 in min and max, 2 the legacy multiply, 4 median as a clamp, 16 the legacy multiply's +0 where something can show its sign; `0` none | `0x17`: all four | On NVIDIA cards, which of the console's float behaviours come from the card's own instructions instead of exact, slower code. `0` makes every one exact, for a shader that computes wrong values |
| `RAVANA_ZERO_SIGNS` | `0` | on | A shader's legacy multiply whose result is only compared, turned into an integer or multiplied again, so that nothing can show whether a zero it makes is +0 or -0, is the card's plain multiply, without the test that makes the console's +0. `0` keeps the test on every one |
| `RAVANA_RDNA_FLOAT` | bits: 1, 2 and 4 as above, 8 fractions below 1; `0` none | 15: all four | The same on AMD RDNA cards |
| `RAVANA_RAW_VIEWS` | `0` | on | Where the card holds 4,194,304 views, every view gets a raw twin that translated shaders read bytes through. `0` keeps 2,097,152 views without twins |
| `RAVANA_PAST_READS` | `1` | off | On a card that caps its view heaps at a million views, translated shaders count, a wave at a time, the views they pick at the game's slots from 606,783 on, past those a heap keeping 393,216 slots for tables would show, and among them those past the 737,855 it keeps, which read as nothing; the line a second of tables and reads at the game's slots past the heap's then gives them by shader. A diagnostic for measured runs: off, the shaders carry none of it. Pixel shaders whose depth test does not come before them count nothing, as a write would move it after |

The tools that check the programs Ravana writes:

| Switch | Values | Default | What it does |
|---|---|---|---|
| `RAVANA_DXIL` | the path of a `dxil.dll` | the newest Windows SDK's, then the one Windows finds | The DXIL validator that checks and signs the programs Ravana writes, for `ravana shaders --check`, tests and tools |
| `RAVANA_PC_DXC` | the path of a `dxc.exe` | the newest Windows SDK's | The PC shader compiler that tests and `ravana-bench` compile HLSL with, and the build compiles Ravana's replacement programs with |
| `RAVANA_BENCH_LIST` | a folder | none | `ravana-bench lift` writes there the console listing of each program it translates, and of each `RAVANA_BENCH_KEYS` names, as `<key>.txt` |
| `RAVANA_BENCH_KEYS` | program keys, 16 hex digits each, comma-separated | none | Programs whose console listings `ravana-bench lift` writes as well, untranslated, to the folder `RAVANA_BENCH_LIST` names, and whose containers, translations and interfaces `ravana-bench corpus --exact` writes to the folder `RAVANA_BENCH_SAVE` names |
| `RAVANA_BENCH_SAVE` | a folder | none | `ravana-bench corpus --exact` writes there each program `RAVANA_BENCH_KEYS` names as `RAVANA_SHADER_SAVE` does in a run, `<key>.<stage>.cdxil`, `.dxil` and `.txt`, for writing a replacement without running the game |

</details>

<details>
<summary><b>Set by Ravana itself</b></summary>

Ravana sets these for the game's process or for its own build. Leave them
alone.

| Switch | What it carries |
|---|---|
| `RAVANA_BUILD` | The hash of the game's program, so keys and prompts find what they read in the supported build |
| `RAVANA_LOG_FILE` | The file the game's process writes its log to |
| `RAVANA_LOG_COLOUR` | `1` when the console the game's lines go to takes colour |
| `RAVANA_PANEL_PIPE` | The pipe down which the game's process sends its log lines and vitals to the launcher's panel |
| `RAVANA_WARM` | Set by `ravana warm` on the processes it starts, which build the pipelines asked for and exit instead of running the game. `ravana run` clears it |
| `RAVANA_RELAUNCHED_FROM` | When the game asks to be started again, the old process, which the new one waits up to 30 seconds to end |
| `RAVANA_EMBED_RUNTIME` | Set by `cargo xtask dist`: the runtime library it built, for `ravana.exe`'s build to carry inside it |
| `RAVANA_RUNTIME_PATH` | The same library, handed to the compiler by `ravana.exe`'s build script |
| `RAVANA_EMBED_TABLES` | Set by `cargo xtask dist` when the data folder of the home that builds holds the BCPack tables: that file, for `ravana.exe`'s build to carry inside it |
| `RAVANA_TABLES_PATH` | The same file, handed to the compiler by `ravana.exe`'s build script |
| `RAVANA_PROGRAMS_SOURCE`, `RAVANA_PROGRAMS_SWITCHES` | Made by the new translator's build: a hash of its code, its tests, comments and layout left out, and the switches its code reads, for the translation fingerprint; a build whose translator changed only in its tests or comments keeps the translations and the pipeline library already made |

</details>

`cargo xtask switches`, part of `cargo xtask ci`, fails when the code names a
switch that has no row here, or this section names one the code no longer
does.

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
| Playing | Every key below, each placed on the game's own pad layout and tested against it | The mouse turning the camera one to one as the default: built, and on with `RAVANA_MOUSE_CAMERA=1` until a run proves it (until then it turns it through the right stick) |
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

With `RAVANA_MOUSE_CAMERA=1` the mouse turns the camera itself instead, one to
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
| <kbd>F3</kbd> | Shows or hides the extended figures, beside the full panel: where the frame goes, as a bar of the submitting thread's preparing with its longest parts in rows, a list thread's time, the list threads' shared among them, and a call's cost, and the card's busy time; where the card's memory goes, as a bar of textures, the room in their blocks and the pieces resting there until the card is past them, Ravana's buffers on the card, what was made apart and the rest against the budget, the clamps' buffers kept for the next lists, the card's memory Windows moved into the PC's memory for want of budget (spilled, which the card reads over the bus), Ravana's own memory in the PC's memory against all the card reads there, and the copies against Ravana's line on the card; the submission line, with a bar of its thread's time on submissions, presents, page mappings and fences against the frame and how much the questions asked ahead of submissions covered; with the second queue, a bar of the runs on each queue and the waits for each other by reason; what goes up to the card and comes back with the reading from disk and the sends ahead of the lists; what held a frame, with the workers added while the game waits for pipelines and the slots kept on their old pictures; the draws, any left out and the scratch slots refused; and with ray tracing on the RT cores, the structure work in the air, its measured cost against the estimate, the slow chunks and the instances that named a structure not built yet |
| <kbd>F4</kbd> | Opens or closes the settings menu, a panel like the others at the top in the middle of the picture, or beside the other panels when they show; on a controller, press both sticks together. While it is open the game gets no keys, mouse or controller |

The full panel stands in the top left corner, about half as wide as it is
tall, a row for each fact with its title in full at the left and its value at
the right, in sections under gold titles: the frame rate, frame time and
longest frame of the last second, what holds the frame rate down below 30 (the
GPU, the submitting thread, the list threads, the card's memory or the PC's;
the card's busy time, the submitting thread's preparing and one list thread's
share of the list threads' time, each the time one worker had in the frame)
and the one thing to cut first in it, such as the submitting thread's longest
part or the card's largest pool; the console and the game's build; the output,
the upscaler, the resolution it draws at, frame generation and ray tracing;
the milliseconds a frame the card's 3D engine works and its load, how long the
game waits for the card, the second queue's runs a frame, the draws a frame and
any dropped; the game's memory,
the card's memory against its budget and the shared GPU memory; the
processors, the PC's free memory, the commit left, whether the pipelines are
ready and how long draws waited for theirs; the PC itself in lines of its own; and history strips of the frame
rate, the processors and both memories. At its foot, as at the foot of the
extended figures and the menu, stand Ravana's name and version and, at the
right where the line has room, MADE WITH ♥ IN SRI LANKA. Every line's text is
as large as a row's, titles and names included, and the rows' text is as
large as text at the display's own scale in Windows: on a 16-inch 2560x1600
laptop at 150 to 175 per cent a line is about 3.5 mm tall. `[overlay] size` in `ravana.toml`
makes it a little smaller or larger. When the panels would not fit the screen
they shrink together to ten points; then a panel too tall folds into two
columns where the width allows, the panels and the menu narrow to their lines,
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
| `ravana get aftermath` | NVIDIA's Nsight Aftermath library, for [`RAVANA_AFTERMATH`](#switches)'s dumps of a lost graphics card; for bug reports, on NVIDIA cards only | NVIDIA's developer site (Nsight Aftermath SDK 2026.3.0), which asks no login | ~5 MB | Known SHA-256 hashes and NVIDIA's signature |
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
│ RAVANA 0.2.0-beta1 · get bcpack                        BCPack decoder tables │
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
`RAVANA_LIVE_SETTINGS=0` they wait for the next start. **Stats** shows or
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
tested. Cards from AMD and Intel with the same Direct3D 12 features should
work, but only NVIDIA cards are tested so far.
</details>

<details>
<summary><b>Will the game look the same as on the console?</b></summary>

That is the goal, and it is not there yet. Ravana runs the game's own
rendering, including the console's own upscaler, at the Series X settings, or
the Series S settings if you choose them. One thing changes the look today, on
by default: Ravana's logo on the start screen (`RAVANA_LOGO=0` leaves it out).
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
| Every start builds pipelines again | The graphics driver keeps a limited cache and drops the oldest | In the NVIDIA Control Panel set *Shader Cache Size* to *Unlimited* (*Manage 3D settings*), then run `ravana warm` once |
| The picture tears | Your display runs at a rate that is not a multiple of the frame rate, so each frame goes out the moment it is ready, but the graphics card is not using variable refresh on it | Set the display to a multiple of the frame rate, such as 60 or 120 Hz at 30 (Windows' *Display* settings, *Advanced display*), which needs nothing else. Or turn on variable refresh. On an NVIDIA card, turn on G-SYNC in the NVIDIA app (*System* > *Displays*; for a display NVIDIA has not validated, turn it on for that display), or in the NVIDIA Control Panel (*Display* > *Set up G-SYNC*) on drivers older than 610, and if the game's program settings set *Monitor Technology* to *Fixed Refresh*, set it to *G-SYNC Compatible*; a FreeSync display needs DisplayPort, or HDMI on an RTX 30 or newer where the display has HDMI 2.1 variable refresh, as FreeSync over HDMI works only with AMD cards. On AMD turn on FreeSync in AMD Software, on Intel Adaptive Sync over DisplayPort. Windows' *Advanced display* page (*Display information*) says whether the driver offers variable refresh for the display. |

For a bug report, send the newest log from `%LOCALAPPDATA%\Ravana\logs`. If
the report asks for more detail, set `RAVANA_LOG` as it says before running;
the extra lines go to the log file and the panel stays as it is.

When the graphics card is lost, the message says the card's device was
removed, and the log holds what Direct3D's records say of it. For more, on an
NVIDIA card, run `ravana get aftermath` once, set `RAVANA_AFTERMATH` to a folder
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
