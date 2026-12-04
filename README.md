<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="crates/ravana-gpu/src/splash/logo.png">
  <img alt="Project Ravana" src=".github/logo-ink.png" width="520">
</picture>

<h3>Play your own Xbox Series copy of a supported game, natively on Windows.</h3>

No virtual machine and no streaming: one program, <code>ravana.exe</code>, runs the
game's own code on your PC.

<img alt="Windows 11, native" src="https://img.shields.io/badge/Windows%2011-native-0078D4?style=flat-square&logo=windows11&logoColor=white">
<img alt="Direct3D 12, shader model 6.7" src="https://img.shields.io/badge/Direct3D%2012-shader%20model%206.7-107C10?style=flat-square">
<img alt="NVIDIA RTX 40 and 50 series" src="https://img.shields.io/badge/NVIDIA%20RTX-40%20%C2%B7%2050%20series-76B900?style=flat-square&logo=nvidia&logoColor=white">
<img alt="Works offline" src="https://img.shields.io/badge/works-offline-2EA043?style=flat-square">
<img alt="Licence GPL-3.0 or later" src="https://img.shields.io/badge/licence-GPL--3.0--or--later-A42E2B?style=flat-square">

<sub><b>WORKS TODAY</b></sub><br>
<img alt="DirectStorage with zlib and BCPack" src="https://img.shields.io/badge/DirectStorage-zlib%20%2B%20BCPack-2EA043?style=flat-square">
<img alt="Xbox controllers" src="https://img.shields.io/badge/Xbox%20controllers-supported-2EA043?style=flat-square&logo=xbox&logoColor=white">
<img alt="Keyboard and mouse in menus" src="https://img.shields.io/badge/keyboard%20%26%20mouse-menus-2EA043?style=flat-square">
<img alt="2160p, 1440p or 1080p output, as the display takes" src="https://img.shields.io/badge/output-2160p%20%C2%B7%201440p%20%C2%B7%201080p-2EA043?style=flat-square">
<img alt="G-Sync and VRR" src="https://img.shields.io/badge/G--Sync%20%2F%20VRR-supported-2EA043?style=flat-square&logo=nvidia&logoColor=white">
<img alt="Hybrid processors, performance and efficiency cores" src="https://img.shields.io/badge/hybrid%20CPUs-P%20%2B%20E%20cores-2EA043?style=flat-square">

<sub><b>ON THE WAY</b></sub><br>
<img alt="A steady 30 frames per second in the story, in progress" src="https://img.shields.io/badge/30%20fps%20in%20the%20story-in%20progress-D29922?style=flat-square">
<img alt="Key prompts that show your keys, in progress" src="https://img.shields.io/badge/key%20prompts-in%20progress-D29922?style=flat-square">
<img alt="DLSS 4 (310.9) Super Resolution and DLAA, planned" src="https://img.shields.io/badge/DLSS%204-Super%20Resolution%20%C2%B7%20DLAA-6E7681?style=flat-square&logo=nvidia&logoColor=white">
<img alt="DLSS Frame Generation 2x to 6x, planned" src="https://img.shields.io/badge/DLSS%20Frame%20Generation-2%C3%97%20to%206%C3%97-6E7681?style=flat-square&logo=nvidia&logoColor=white">
<img alt="NVIDIA Reflex, planned" src="https://img.shields.io/badge/NVIDIA%20Reflex-planned-6E7681?style=flat-square&logo=nvidia&logoColor=white">
<img alt="FSR 3.1, planned" src="https://img.shields.io/badge/FSR%203.1-planned-6E7681?style=flat-square&logo=amd&logoColor=white">

<b><a href="#getting-started">Get started</a></b> ·
<a href="#what-you-need">What you need</a> ·
<a href="#controls">Controls</a> ·
<a href="#settings">Settings</a> ·
<a href="#faq">FAQ</a> ·
<a href="#troubleshooting">Troubleshooting</a> ·
<a href="#status">Status</a> ·
<a href="#for-developers">For developers</a>

</div>

<br>

<div align="center">

### One person. 26,000 shaders. No shortcuts.

</div>

> [!TIP]
> **Thank you for being here.** Ravana is the work of one developer, and none of it
> was rushed.
>
> The console's graphics chip runs more than **26,000 shader programs**, almost
> **44 million machine instructions**, and not one of them can run on a PC as it is.
> Each is taken apart instruction by instruction and rebuilt for your graphics card,
> matching the console's arithmetic, rounding, half-precision maths and texture
> formats wherever a PC card can. The whole set is translated again after every
> change, and every translated program is checked by Microsoft's own shader
> validator. Today the new translator turns 25,682 of the 25,694 programs it takes
> into PC shaders, and all of them pass except 71 mesh programs whose output is
> larger than the validator allows. The last 12 are being worked on now.
>
> Nothing is taken on trust. **More than 1,900 tests** check Ravana, and all of
> them pass. Hundreds of them run the translated code on a software GPU and on a
> real RTX card and compare it lane by lane and pixel by pixel with a model of the
> console's chip: exactly for sums, products, rounding and conversions, and closely
> for the few functions, such as square roots and sines, that a PC card works out
> its own way. Pipelines are built on background threads, never on the game's own,
> and the ones your play waited for are built before your next start. Pacing
> follows the game's own frame rate, and the new runtime, being built now, gives
> the graphics card its own copies of the game's memory, so each kind of data sits
> where it runs fastest.
>
> In a world full of vibe-coded ports thrown together over a weekend, Ravana is, as
> far as I know, the first AI-assisted port built the slow way: careful design,
> measurement and testing at every step, so that it can run smoothly and play like
> it was made for the PC.
>
> If Ravana matters to you and you recognise the work behind it, please
> **[give it a star](https://github.com/iamsandakelum/ravana)**. Every star keeps
> one person's project going.

<div align="center">

<a href="https://github.com/iamsandakelum/ravana"><img alt="Star Ravana on GitHub" src="https://img.shields.io/github/stars/iamsandakelum/ravana?style=for-the-badge&logo=github&label=star%20ravana&color=E3B341"></a>

</div>

> [!IMPORTANT]
> **Ravana is in early development and the story is not playable yet.** Today the
> game boots on Ravana and plays its intro video, start screen and first-start
> setup screens at a steady 30 frames per second, with sound, a controller or the
> keyboard and mouse. It now loads into the story and draws the world, but only at
> a few frames a minute to a frame or two a second, with visual faults, and at the
> limit of an 8 GB card.
>
> A new runtime is being built to play the story at a steady 30 frames per second,
> with less memory and no stutter. It already runs the game through a five-minute
> test at the game's own 30 frames per second without a crash, and it now draws
> the game's menus and plays the intro video. Loading into the story on it is
> what is being fixed now. [Status](#status) lists exactly what works.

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
| Controllers only | Controllers, keyboard and mouse, with on-screen prompts that show your keys (in progress) |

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
| **Memory (RAM)** | 24 to 46 GB | Aims for **12 GB**; over 20 GB once the story loads today, which the new runtime is built to cut |
| **Gaming laptops** | Run in a window, so the laptop keeps routing every frame through its slower built-in graphics | **Real fullscreen on the NVIDIA card**, so the laptop switches its display straight to it |
| **Processor** | A fixed 8 to 16 worker threads, with one thread doing most of the work | **Every core used:** frame work on performance cores, background work on efficiency cores |
| **Keyboard and mouse** | Mouse movement turned into a pretend thumbstick | **The mouse will aim the camera one-to-one**; for now it turns the camera through the game's stick. In menus the mouse clicks and scrolls, and on-screen prompts show *your* keys |
| **Settings** | Dozens to hundreds of hidden switches | One short settings file now, and a full in-game menu planned |
| **Your game folder** | Some write their own files into it | **Never written to**, even when `ravana.exe` sits in it; two separate safeguards block it |
| **Going online** | Varies | **Never.** Ravana downloads something only when you ask, and only from the maker of the file |

> [!NOTE]
> Ravana's column describes how Ravana is built. On today's runtime the game loads
> into the story but runs it at a frame or two a second at best, so the frame rate
> in play is still a goal, and a new runtime is being built to reach it. Each goal
> rests on the [measurements](#measured-on-the-reference-laptop) taken so far, and
> the [status list](#status) shows what is done.

## What you need

| | Minimum | Recommended | Tested on (ASUS ROG Strix G16) |
|---|---|---|---|
| **Windows** | Windows 11, 64-bit (build 22000 or newer) | Windows 11 with this month's updates | Windows 11 Pro 26H2, build 26300 |
| **Graphics card** | Direct3D 12 with shader model 6.7, mesh shaders, resource binding tier 3, enhanced barriers, Resizable BAR, and in-place heaps over memory (`ID3D12Device13`); 8 GB of video memory | NVIDIA GeForce RTX 40 or 50 series with 8 GB or more and a current Game Ready driver | NVIDIA GeForce RTX 5070 Laptop GPU, 8 GB, driver 621.47 |
| **Processor** | 64-bit with AVX2, FMA3, BMI2, F16C and MOVBE | 8 or more fast cores, like the console's 8 | Intel Core i9-14900HX: 8 performance and 16 efficiency cores |
| **Memory (RAM)** | 24 GB for the start screen and menus; 32 GB to load the story today | 32 GB | 32 GB |
| **Page file** | Room for the game's commit: about 15 GB to the start screen and over 20 GB once the story loads today; a system-managed page file gives this | System-managed, on an SSD | System-managed, 67.6 GiB commit limit |
| **Storage** | 209 GB for your dump, plus about 4 GB for Ravana's caches and room on the system drive for the graphics driver's shader cache | An NVMe SSD for both | NVMe SSD |
| **Display** | Any display the graphics card drives | A refresh rate that is a multiple of 30 (60, 90, 120 or 240 Hz), which needs nothing set; at other rates, G-SYNC or G-SYNC Compatible, so 30 frames per second never judder | The laptop's own 2560x1600 display at 240 Hz, with G-SYNC: 8 refreshes a frame, nothing to set |
| **Gaming laptops** | Plugged in | Plugged in, with a MUX switch or Advanced Optimus, so the NVIDIA card drives the display directly | Advanced Optimus: frames go straight to the display |
| **The game** | Your own dump of the supported Xbox Series build, version 1.0.2.1, with the BCPack tables imported once (`ravana get bcpack`) | The same | Version 1.0.2.1, tables imported |

<details>
<summary><b>Why these numbers</b></summary>

- **Memory.** The console gives the game 13.5 GB. On Ravana it holds about
  9 GB at the start screen and up to about 21 GB once the story loads today,
  and Windows needs its share beside it, so 16 GB machines run out and the
  story needs 32 GB for now. Ravana's target is 12 GB, and `ravana doctor`
  watches it.
- **Video memory.** Windows grants one program about 7 GB of an 8 GB card, and
  the game on Ravana uses nearly all of it today.
- **Graphics features.** Every one of them is used on every frame: the console's
  shader programs are recompiled for shader model 6.7, the game draws its world
  with mesh shaders, and the first runtime opens the game's graphics memory on
  the card in place rather than copying it. Cards from AMD and Intel that offer
  the same features should work, but only NVIDIA cards are tested so far.
- **Processor instructions.** The game's own code runs directly on your
  processor and uses AVX2 and its companions. On other processors, Ravana does
  the work of the few instructions only AMD processors have when the game
  reaches them, and rewrites the busy ones into ordinary code.
- **Storage.** The game streams its world from disk as you play. An NVMe SSD
  keeps that as quick as the console's own drive. Leave room on the system
  drive for the graphics driver's shader cache too: it keeps the pipelines
  Ravana builds, and that takes several GB.
- **Display.** At 60, 90, 120 or 240 Hz every frame of the game's 30 shows for
  the same time, with nothing to set. At other rates (100, 144 or 165 Hz),
  turn on G-SYNC, or G-SYNC Compatible for a FreeSync display, in the NVIDIA
  Control Panel; where it will not allow that, set the display to 60 or
  120 Hz.
- **Output size.** Like a Series X plugged into your display, the game makes
  its picture at 2160p, 1440p or 1080p, whichever the display takes, shown
  pixel for pixel with black bars where the display's shape differs.
  `output` in `ravana.toml` picks one size for every display. With
  `--console series-s`, the game makes the Series S's own 1080p picture on
  every display, and `output` is not used.
- **Laptops.** On battery, laptops slow their processor and graphics card down.
  With a MUX switch or Advanced Optimus, Ravana's full screen lets the NVIDIA
  card drive the display itself, which is faster and smoother.

</details>

`ravana doctor` checks this table on your PC, apart from storage. Its report on
the PC above:

<details>
<summary><b>Sample <code>ravana doctor</code> report</b></summary>

```text
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 1.0.0 · doctor                                1.0.2.1 · Xbox Series X │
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
│ √ card        NVIDIA GeForce RTX 5070 Laptop GPU · 7.7 GiB · driver 591.44   │
│ » other card  Intel(R) UHD Graphics · 128.0 MiB · driver 32.0.101.7076       │
│ √ shaders     model 6.8 · the translated shaders need 6.7                    │
│ √ mesh        tier 1 · the world is drawn with mesh shaders                  │
│ √ binding     tier 3 · directly indexed descriptor heaps need it             │
│ » waves       32 lanes · programs written for 64 lanes are lowered           │
│ √ heaps       the game's graphics memory opens in place on the card          │
│               (ID3D12Device3)                                                │
│ √ ranges      finer heaps in place over address ranges (ID3D12Device13)      │
│ √ upload      Resizable BAR on: the processor writes the card's memory       │
│               directly                                                       │
│ √ barriers    enhanced barriers                                              │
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
│ 27 checks                               everything Ravana checks is in order │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯
```

</details>

## Getting started

### 1. Get `ravana.exe`

Ready-made downloads will appear on the Releases page once the game is
playable. Until then, build it yourself in a few minutes:

```powershell
# One-time setup: Git, Rust, and Visual Studio's C++ build tools
winget install Git.Git
winget install Rustlang.Rustup
winget install Microsoft.VisualStudio.2022.BuildTools --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended --passive"

# Then, in a new terminal so git and cargo are found, build the single-file program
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

### 3. Import the BCPack tables

The game's streamed textures are packed with Microsoft's BCPack, and Ravana
cannot ship its decoder tables. Import your own copy once:

```powershell
.\ravana.exe get bcpack D:\Files\bcpack-tables.bin
```

[Optional extras](#optional-extras) says what the file is. `doctor` shows
whether the tables are in place.

### 4. Run the game

Double-click `ravana.exe` in your dump's folder, or type `ravana` in a terminal
there. The launch screen shows your graphics card, display, game and saves, then
every setting with what it comes to on your PC. Enter starts the game with the
settings shown, your last start's or the ones chosen for your PC the first time;
Esc closes, S opens the saves page and L the log page. Each change is saved to
`ravana.toml` as you make it. `ravana run` starts the game at once:

```powershell
.\ravana.exe                                       # the launch screen
.\ravana.exe run                                   # straight into the game
.\ravana.exe --game-dir "D:\Games\MyDump" run      # from anywhere else
```

Started by a double-click, its window stays open after an error or a crash,
with the reason, until you press a key. When you quit the game, the window
closes.

Ravana prepares a working copy of the game's program in its own cache folder.
Before the game starts, it translates the game's shaders and builds the
pipelines (its shaders, compiled by the driver for your graphics card) that
earlier play on this PC waited for, so the game does not wait for those again
while you play. After a new graphics driver it builds them again. A live panel
shows how far it is:

```text
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 1.0.0 · warming pipelines                     1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 591.44                 │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ shaders     ━━━━━━━━━━━━━━━━━━━━━━ 26,503 translated in 1:05               │
│ √ pack        ━━━━━━━━━━━━━━━━━━━━━━ 392.6 MiB read in 1.4 s                 │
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

First every shader the game ships is translated on every core, about a minute
on this laptop, and again only when a new Ravana translates them differently.
Then the pipelines earlier play waited for are built, a few thousand, the ones
the driver was slowest with first. A first warm takes several minutes; after
that, pipelines the driver already holds come back in seconds. The game builds
the rest it draws with while it plays; the very first run has none yet and
builds what it draws as it goes, holding a frame back for any one pipeline at
most once. If you close it, it picks up where it stopped. Then the game starts,
and the window becomes its panel:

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
│ 0:24 elapsed · L shows the log         Ctrl+C here closes the game and saves │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯
```

The panel fills its window, as the launch screen does, and is drawn again a few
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
| `ravana run [--no-warm] [--verbose] [--plain]` | Starts the game with Ravana underneath, as `ravana` with no command does, with its live panel in the window and the full log saved to a file. First it translates the game's shaders and builds the pipelines earlier play waited for; `--no-warm` starts at once and leaves them to be built while the game plays. Nothing is printed above the panel: <kbd>L</kbd> switches to the log view and back, `--verbose` starts in it, `--plain` prints the log's lines instead of the panel |
| `ravana warm [--all] [--jobs <n>] [--for <seconds>] [--most <n>] [--again]` | Translates every shader the game ships and builds ahead of play the pipelines earlier play drew with or waited for, with a live panel, and picks up where an earlier one stopped. `--all` builds every pipeline the game has instead, which takes hours. `--jobs` sets how many build at once. `--for` and `--most` stop it after a time or a number of pipelines, to warm a little at a time; `--again` builds every one again |
| `ravana doctor` | Checks your PC and your dump. Changes nothing |
| `ravana paths` | Shows where Ravana reads the game, where it keeps its own files, and which settings file it read |
| `ravana controls [--defaults]` | Prints the settings of `[controls]`, then every key of every situation and what it presses on the controller, with your changes from `[controls]` marked (`--defaults` leaves them out) |
| `ravana get dlss` · `fsr` · `d3d12` | Downloads an [optional extra](#optional-extras) from its maker |
| `ravana get bcpack <file>` | Imports the [BCPack decoder tables](#optional-extras) the game's streamed textures need, from a file you have. Nothing is downloaded |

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

[graphics]
vram_limit = "auto"               # or the card memory to plan for, 6 to 24 (GB)
texture_detail = "auto"           # or "all", or "on-demand"
dark_areas = 0.8                  # how much of the light estimate dark areas get, 0 to 4
```

| Graphics setting | What it does |
|---|---|
| `vram_limit` | How much of the card's memory Ravana plans for. `auto` takes what Windows reports for your card. Set it lower if other programs need the card too |
| `texture_detail` | `all` keeps every texture whole on the card from the moment it is first shown: the sharpest picture, for cards with 12 GB or more. `on-demand` brings detail in as there is room: less card memory, and a texture can look blurred or plain grey for a moment until its detail arrives. `auto` picks `all` when Windows reports 12 GB or more on the card and `on-demand` below. A card sold as 12 GB can report a little less, so set `all` on one to be sure |
| `dark_areas` | Ray tracing is off, so the light that bounces into shade is estimated from the picture. This is how much of that estimate is used: 0 leaves only the game's own light (dark interiors and shadows), 0.8 is the default, higher values lift shade further |

Unknown keys are refused with a clear message rather than silently ignored.
When the same setting is given in more than one place, the most specific
place wins:

| Setting | Command line | Environment variable | `ravana.toml` |
|---|---|---|---|
| Game folder | `--game-dir` | `RAVANA_GAME_DIR` | `[paths] game_dir`, if neither the folder `ravana.exe` is in nor the current folder holds the game |
| Ravana's folder | `--home` | `RAVANA_HOME` | `[paths] home` |
| Console | `--console` | `RAVANA_CONSOLE` | `[game] console` |
| Output size | | `RAVANA_OUTPUT` | `[game] output` |
| Card memory to plan for | | `RAVANA_VRAM_BUDGET_MB`, in MB (6144 for 6 GB) | `[graphics] vram_limit`, in GB |
| Texture detail | | `RAVANA_TEXTURE_DETAIL` | `[graphics] texture_detail` |
| Light in dark areas | | `RAVANA_AMBIENT` | `[graphics] dark_areas` |
| Settings file | `--config` | `RAVANA_CONFIG` | |
| Log detail, when a bug report asks for it | | `RAVANA_LOG` | |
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
included.

| | Works today | Still to come |
|---|---|---|
| Menus and the first screens | Keys (<kbd>Enter</kbd> accepts, <kbd>Esc</kbd> goes back, the arrows move), a left click to accept, a right click to go back, the wheel to scroll | A pointer that hovers over items: the game's menus read none, so the full map's own pointer comes first |
| Playing | | Trying every key below in play, once the story runs at a playable frame rate: each is already placed on the game's own pad layout and tested against it. The mouse turning the camera one-to-one (until then it turns it through the right stick) |
| Prompts | Every hint drawn as *your* key in the game's own icon style while you use the keyboard and mouse, and the game's controller buttons while you use a controller, switching on screen the moment you pick up the other: the letter or word on the cap, the signs a keyboard prints (↵ Enter, ⇧ Shift, ⟵ Backspace, ↹ Tab, ⇪ Caps Lock, the arrows), the mouse with its button or wheel filled. Checked in menus and the first screens | Checking the prompts in play, once the story runs at a playable frame rate |
| Changing keys | `[controls]` in `ravana.toml`, applied while you play | A controls page in Ravana's <kbd>F1</kbd> menu, which is planned; one in the game's own settings menu is being looked into |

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

Ravana also turns off the shortcut that opens the Sticky Keys dialog when you
press <kbd>Shift</kbd> five times. It changes this only for your current
Windows session, never in your saved settings, so the shortcut is back once
you sign out or restart.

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
layout = "standard"       # the game's controller layout: standard, experimental or experimental-left
aim = "hold"              # or "toggle"
hold_time = 0.5           # seconds a long press holds its button at least, 0.25 to 2

[controls.mouse]
sensitivity = 4.0         # how fast the mouse turns the camera
wheel_cursor = 1.0        # how fast it moves the pointer on the weapon and radio wheels

[controls.on_foot]
jump = ["Space", "Mouse4"]
cover = ["T"]

[controls.driving]
handbrake = ["Space"]
```

`layout` and `view_button` tell Ravana what you chose in the game's own
settings menu. When you change either there, change it here too, or keys press
the wrong buttons.

The situations are `on_foot`, `aiming`, `passenger`, `driving`, `bicycle`,
`aircraft`, `swimming`, `parachute`, `melee`, `unknown`, `wheel`, `phone`,
`menu` and `map`. `unknown` holds the keys used when Ravana cannot read the
game, as with a build it does not know: those of on foot, with
<kbd>Backspace</kbd> to go back. Ravana does not yet read when the game aims,
swims, falls under a parachute, fights at close quarters or shows the phone.
Until it does, the keys of on foot, or of the seat you are in, stay in use, and
changes to `aiming`, `swimming`, `parachute`, `melee` and `phone` take effect
only once it reads them.

Keys are named as on a US keyboard: letters, digits, `F4` to `F12`, `LShift`,
`RCtrl`, `LAlt`, `Space`, `Enter`, `Tab`, `CapsLock`, `Grave`, `Minus`, `Num0`
to `Num9`, `Up`, `PageDown`, `Mouse1` to `Mouse5`, `WheelUp`, `WheelDown` and
so on; the keys sit where they do on any layout. <kbd>F1</kbd> to
<kbd>F3</kbd>, <kbd>F9</kbd>, the Windows keys and <kbd>Print Screen</kbd> are
Ravana's own. A key doing two things in one situation, a long press on a wheel
notch, one of Ravana's own keys, or <kbd>Enter</kbd> or <kbd>Esc</kbd> given
another job in a menu is refused with its line and column, before the game
starts. In menus <kbd>Enter</kbd> always accepts and <kbd>Esc</kbd> always goes
back, whatever else you list. Edits made while playing apply within a second;
a file with a mistake is not applied, and the keys stay as they were.

## Optional extras

Ravana fetches each download only when you ask, straight from the company that
makes it. Nothing uses them yet: they are ready for the DLSS and FSR options
that are planned. The BCPack tables are different: the game needs them, and
you import them from a file you have.

| Command | What you get | From | Size | Checked by |
|---|---|---|---|---|
| `ravana get dlss` | NVIDIA DLSS upscaling and frame generation, for RTX cards | NVIDIA's GitHub (Streamline v2.14.16) | ~67 MB | NVIDIA's signature on every file |
| `ravana get fsr` | AMD FSR 3.1 upscaling and frame generation, for any card | AMD's GitHub (FidelityFX SDK v2.4.0) | ~83 MB | AMD's signature on every file, and known SHA-256 hashes for two of the three |
| `ravana get d3d12` | Microsoft's newer Direct3D 12 runtime, only for older Windows builds | nuget.org (Agility SDK 1.614.1) | ~3 MB | Known SHA-256 hashes and Microsoft's signature |
| `ravana get bcpack <file>` | Microsoft's BCPack decoder tables, which the game's streamed textures need | A file you already have; nothing is downloaded | 76 KB | Its known SHA-256 hash |

The game streams textures packed as BCPack, the console's lossless texture
packing. Its decoder tables are Microsoft's data, not part of Ravana, so you
import your own copy once; Ravana keeps it only when its SHA-256 hash matches
the one it knows. `ravana doctor` tells you whether the tables are in place.

```text
> ravana get bcpack D:\Files\bcpack-tables.bin
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 1.0.0 · get bcpack                              BCPack decoder tables │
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
> Ravana's 30 fps goal; the goal is 30 real frames.

## The in-game menu (planned)

| Key | Opens |
|---|---|
| <kbd>F1</kbd> | The settings menu: display, graphics, ray tracing, performance, controls, audio, saves |
| <kbd>F2</kbd> | *What limits my frame rate?* It names the bottleneck in plain words and the setting most likely to help |
| <kbd>F3</kbd> | A live stats panel: frame rate and lows, a frame-time graph, CPU and GPU time, video memory, RAM, streaming |

The menu will work with mouse, keyboard or controller, with search, a one-line
description on every item, and changes that apply as you make them; the few
that need a restart will offer a single button. Its **Saves** page will list
the game's saves with their dates and let you back up, restore, import, export,
or start the game straight into a save.

## Your files and privacy

- **Your game folder is read-only to Ravana.** One safeguard refuses to create
  any of Ravana's folders inside it. Another sits underneath the game itself
  and refuses every write the game tries to make there, or anywhere else
  outside Ravana's folder, whichever way the path is spelled. Both hold with
  `ravana.exe` inside the game folder too: nothing is written beside it.
- **Offline.** Ravana never contacts online services, and neither can the
  game: its network calls fail as on a console with no connection, so its
  crash uploader never sends anything. The only network traffic is
  `ravana get`, when you run it.
- **Everything Ravana writes** lives in one folder, `%LOCALAPPDATA%\Ravana`,
  or the one you chose with `--home` or `home` in `ravana.toml`:

  | Folder | What's in it | Safe to delete? |
  |---|---|---|
  | `cache` | Prepared program copy, translated shaders, pipeline cache, scratch space | Yes. It is rebuilt when needed |
  | `data` | Saves (`saves`), the game's own stored settings (`storage`), what play has taught Ravana about the game's pipelines (`play-history`), optional downloads (`redist`), the BCPack tables you imported | Only if you no longer want your saves. The play history then takes a few runs to learn again |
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
tested. Cards from AMD and Intel with the same Direct3D 12 features should
work, but only NVIDIA cards are tested so far.
</details>

<details>
<summary><b>Will the game look the same as on the console?</b></summary>

That is the goal, and it is not there yet: the world, which now loads, still
draws with visible faults. Ravana runs the game's own rendering, including the
console's own upscaler, at the Series X settings, or the Series S settings if
you choose them. Three things change the look today, all on by default:
Ravana's logo on the start screen (`RAVANA_LOGO=0` leaves it out), an estimate
of the light the game's rays would find (`dark_areas = 0` in `[graphics]`
turns it off), and, on cards under 12 GB, textures brought in as there is
room, so one can look blurred or grey for a moment (`texture_detail` in
`[graphics]` sets it). Anything else that changes the look, such as DLSS, will
be your choice and off by default.
</details>

<details>
<summary><b>What about ray tracing?</b></summary>

The game ray traces some of its lighting with its own shaders, and the
console's ray-tracing instructions are translated like the rest of its code.
Today, though, the game's own builder of the structures those rays travel
through stays off, as it stalled the graphics card on the way into the world.
So the rays find nothing, and Ravana lights what they would have lit with an
estimate taken from the frame itself; `dark_areas` in `[graphics]` sets how
much. Whether to run the game's ray tracing in full, or switch to its own
non-ray-traced lighting where that can be done without visual glitches, will
be decided from side-by-side comparisons with the console.
</details>

<details>
<summary><b>Why is it a single file?</b></summary>

Ravana's runtime, the part that sits inside the game's process, is built into
`ravana.exe`, and so is the new runtime being built beside it. The one the
game runs on is written to the cache folder when the game starts, so there is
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
| *the game checked something and gave up* | It stopped at a breakpoint, usually a failed assertion | Usually a missing feature in this early version: keep the log for a report. If it stops within its first seconds, start it again first: now and then a start fails when Windows has no room left below 4 GB for the game's graphics memory |
| *the game read memory that was not there* | An access violation | Usually a missing feature in this early version. Keep the log for a report: it names the last thing Ravana did |
| *a library the game needs was not found* | A file the game's process loads is missing | Windows names the file in a message of its own. Keep that name and the log for a report |
| Windows says `VCRUNTIME140.dll` was not found when you start `ravana.exe` | Microsoft's Visual C++ runtime, which Ravana uses, is not installed | Install the latest Visual C++ Redistributable (x64) from Microsoft, then start again |
| *the PC ran out of memory* or *the PC reached its commit limit* | Windows could not give the game more memory, most often while the story loads | Close other programs, and let Windows manage the page file size (*Advanced system settings*, *Performance*, *Virtual memory*). `ravana doctor` shows the memory and commit left |
| *the game's own data check failed* or *damaged game files of the right size* | Files in your dump are cut short, mismatched or damaged | Copy the dump again from where you made it |
| In the story the picture changes only every few seconds, and the panel says *no new frame for* a few seconds | The world draws at a few frames a minute to a frame or two a second today, using nearly all of an 8 GB card | Nothing to change on your side. This is the main work in progress: see [Status](#status) |
| *no game found* | `ravana.exe` is not in your dump's folder, it wasn't started from there, and no folder is named | Put `ravana.exe` in the dump's folder (the one with `MicrosoftGame.Config`) and start it there, or pass `--game-dir`, or set `game_dir` in `ravana.toml` |
| *does not hold the game* | The folder you named has no `MicrosoftGame.Config`, lacks the program it names, or holds another title | Name the folder that holds the game's `MicrosoftGame.Config`; the message says which place named it |
| The game stops at the story's loading screen, and the panel says `no sound device` | Windows has no playback device, and the game's sound code waits for one for ever | Plug in or turn on any output in Windows' *Sound* settings (a virtual one will do), then start again |
| Every start builds pipelines again | The graphics driver keeps a limited cache and drops the oldest | In the NVIDIA Control Panel set *Shader Cache Size* to *Unlimited* (*Manage 3D settings*), then run `ravana warm` once |
| The picture tears | Your display runs at a rate that is not a multiple of 30 Hz, so each frame goes out the moment it is ready, but the graphics card is not using variable refresh on it | Set the display to 60 or 120 Hz (Windows' *Display* settings, *Advanced display*), which needs nothing else. Or, for a FreeSync display on an NVIDIA card, turn on G-SYNC Compatible in the NVIDIA Control Panel (*Display* > *Set up G-SYNC*: enable it for full screen and for the selected display). Or set `RAVANA_PRESENT=vsync` to wait for each refresh, which judders a little instead |

For a bug report, send the newest log from `%LOCALAPPDATA%\Ravana\logs`. If
the report asks for more detail, set `RAVANA_LOG` as it says before running;
the extra lines go to the log file and the panel stays as it is.

## Status

`ravana run` plays on the first runtime today. A new runtime is being built
beside it to play the story at a steady 30 frames per second, and will take
its place.

**What plays today** *(the first runtime)*
- [x] The game boots on Ravana, as its own process at its console address, with Ravana's runtime inside it
- [x] The intro video, the start screen and the first-start setup screens at a steady 30 frames per second, with sound
- [x] Controllers, and the keyboard and mouse in menus and the first screens, every key changeable in `ravana.toml`
- [x] Full screen on the NVIDIA card at the display's own resolution, with frames straight to the display
- [x] Saves, kept safe in Ravana's data folder
- [ ] **The story** ← it loads and draws the world, but only at a few frames a minute to a frame or two a second, with visual faults, and at the limit of an 8 GB card. The new runtime below is being built to fix this

<details>
<summary><b>The first runtime in detail</b></summary>

**Booting the game** *(done)*
- [x] Console memory manager: virtual memory, physical memory pages, page mapping, memory budget
- [x] Console drives `G:` and `T:`, with the game folder write-protected
- [x] Console DirectStorage: queues, priorities, zlib decompression, every core, writes straight into game memory
- [x] Input system: one controller that is your controllers, keyboard and mouse together
- [x] Graphics device: queues, command lists, fences, resources, root signatures and the frame clock, with memory taken from the game's own allocator as on the console
- [x] Network kept off: the game never reaches the internet, not even its crash uploader
- [x] Crash reports that name the game address and known causes
- [x] Console texture layouts: the GPU's tiling for every mode on both consoles, and the console's texture computer
- [x] The console processor's own instructions that the PC's lacks (CLZERO, MONITORX and MWAITX, RDPRU and SSE4a): Ravana does their work when they fault, and turns the busy ones into PC code
- [x] Console audio hardware: the audio co-processor, its Opus and XMA2 audio streams, and the effects processor
- [x] The game's own libraries, loaded and started by Ravana
- [x] Console game services, offline and all Ravana's own: task queues, one signed-in player, saves, local storage on drive `S:`, the game's installation and its parts, networking, display and narration
- [x] The game runs its frame loop at a steady 30 frames per second
- [x] The game keeps its pace beside other busy programs

**Graphics**
- [ ] **Console Direct3D 12 translated to PC Direct3D 12** ← the story loads and draws the world, but only at a few frames a minute to a frame or two a second, with visual faults, and at the limit of an 8 GB card
  - [x] The game's graphics memory opened on the card where it lies
  - [x] Texture views, buffer views and samplers written the way translated shaders read them
  - [x] The game's pipelines built from its own pipeline pack on background threads, so the game's calls return at once; a draw whose pipeline is not built yet waits for it
  - [x] Pipelines built ahead of play: `ravana warm` builds those earlier play drew with or waited for, `ravana warm --all` builds every one, and each `ravana run` first builds those earlier play waited for
  - [x] The game's command lists recorded and run on the card: the intro video, the start screen and the setup screens at 30 frames per second
  - [x] Textures the game places in its own memory without a resource, and pipelines it derives from others
  - [x] Textures uploaded by background workers on a copy queue of their own, so the game never waits on them
  - [x] Textures made only once the game has loaded them, holding only the levels the game shows, a small copy shown while the card is full, and let go when the game streams them out
  - [ ] The story within the 8 GB card's budget: today it runs at the card's limit
- [x] Every shader the game ships read and its console graphics code decoded, with nothing unknown (`ravana shaders`)
- [x] PC shader programs written entirely by Ravana (no Microsoft compiler needed), accepted by Direct3D 12 and run on the graphics card
- [x] Shader recompiler: every one of the game's GPU programs becomes a PC shader (the new runtime's translator is listed with the new runtime)
- [x] True fullscreen presentation on the discrete GPU
  - [x] Borderless full screen on the game's display at its own resolution, <kbd>Alt</kbd>+<kbd>Enter</kbd> for a window
  - [x] Frames straight to the display from the discrete GPU, the route logged
  - [x] The game's output at the size the display takes (2160p, 1440p or 1080p), shown pixel for pixel, with its menus and HUD laid over it as the console's display does
  - [x] The game keeps its own pace while its window can't be seen: minimised, behind the lock screen or on a display that is off

**Platform**
- [x] The console's texture packing, BCPack, unpacked bit for bit for every format the game uses, once you import its tables
- [x] Sound from your speakers
- [x] Controllers through XInput, and the keyboard and mouse through the menus and the first screens, every key changeable in `ravana.toml`
- [ ] The keyboard and mouse checked in play, one-to-one mouse aim, prompts checked in play, and a controls page in a menu
- [x] Saves, kept safe in Ravana's data folder (importing older saves is planned)
- [x] The store's queries, answered as an offline console: the game is owned outright, with no add-ons
- [ ] The console's dialogs: for now a player's profile card closes at once, and text entry takes the text the game suggests

</details>

**The new runtime** *(in progress)*

Built to play the story at a steady 30 frames per second, with less memory and
no stutter. `ravana run` does not use it by default yet.

- [x] **Console services**: memory, drives and files, DirectStorage, sound, the game runtime's services, the window and the network guard
  - [x] The game runs on them through a five-minute test without a crash, its frame loop at 30 frames per second
- [ ] **Shader translator**: the console's 64-lane programs lowered to the PC's 32-lane waves
  - [x] 25,682 of the 25,694 programs it takes are translated
  - [x] Every translated program passes Microsoft's validator, except 71 mesh programs whose output is larger than the validator's 32 KiB limit for mesh programs
  - [ ] The last 12 programs (in progress)
- [ ] **Graphics** ← being built; it draws the game's menus and the intro video, and the story's load is next
  - [x] Device, queues, fences and command lists
  - [x] The game's memory copied for the card, refreshed with only what the game wrote since
  - [x] Descriptor heaps on the card, with render-target, depth and buffer views
  - [x] Texture copies on the card, with the game's clears and barriers
  - [x] Pipelines built by background workers
  - [x] Screen output, with the frame rate, the time a frame takes and the draws a frame in the window's title
  - [ ] The game's draws on the card: draws, dispatches, copy commands and memory read by address are in; the passes that bind resources by index are being written (in progress)

**The program and its screens**
- [x] PC and dump check (`ravana doctor`)
- [x] Double-click `ravana.exe` in the dump's folder to play: it finds the game itself
- [x] Live panel while the game runs: frame pacing, memory, pipelines, streaming and news in plain words, then a summary of the run
- [x] Clear, coloured log with a start-up banner, in the window when run from a script
- [x] Live progress panel for long work: a bar, counts, speed and time left for every stage
- [x] Single-file build (`cargo xtask dist`)
- [x] Optional downloads with signature and hash checks (`ravana get`)
- [ ] Every screen of `ravana.exe` in the live panel's look
  - [x] `ravana doctor`, `ravana paths`, `ravana controls`, `ravana get`, `ravana census`, `ravana shaders` and the error screens
  - [x] The warm-up panel, and the run's log view: nothing above the panel, <kbd>L</kbd> switches to every line above a compact panel and back, and a line that repeats shows once with its count
  - [ ] The help (in progress)
- [x] A launch screen when you double-click `ravana.exe` or type `ravana`: Ravana's settings, your saves and your logs

**What comes after**
- [ ] The first picture on the new runtime: the start screen
- [ ] Whole runs measured on the new runtime, side by side with the first
- [ ] The story at a steady 30 fps on the reference laptop
- [ ] One-to-one mouse aim, and every key and prompt checked in play
- [ ] Every shader and pipeline prepared before first play
- [ ] Ray tracing decision and visual comparison with the console
- [ ] In-game menu (<kbd>F1</kbd>), frame-rate advisor (<kbd>F2</kbd>) and stats (<kbd>F3</kbd>)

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
faster than the PC's, so anything it reads heavily belongs there. The first
runtime opens the game's memory in place for the card, which then reads it
across the bus. The new runtime gives the card copies of the game's memory
instead, in video memory where shaders read most, and sends across only the
pages the game wrote since.

Frame rates on this laptop: the intro, the start screen and the setup screens
hold 30 frames per second on the first runtime; in the story it draws a few
frames a minute to a frame or two a second. Windows grants one program 7.0 GiB
of the card's 7.7 GiB, and the story runs close to that. The first runtime also
keeps about 11 GB of the game's graphics memory pinned in the PC's memory; the
new runtime is built to need less.

The game ships its shaders only as native console GPU code, most of it written
for 64-wide waves, which NVIDIA cards do not run. It ships 26,084 programs in
25,889 containers, and the first runtime's translator turns every one into a
PC shader. The new translator takes the 25,694 containers with a vertex,
pixel, compute or mesh program and has translated 25,682 of them so far. Every
one passes Microsoft's validator except 71 mesh programs whose output is larger
than the validator's 32 KiB limit for mesh programs, and its programs are a
fifth to two fifths the size of the first translator's.

The game asks for about 71,000 pipelines by the start screen and about 85,000
once the story plays, and draws with a few thousand. Ravana builds them on
background threads, and a draw whose pipeline is not built yet waits for it.
`ravana warm` builds ahead the ones earlier play drew with or waited for, and
`ravana warm --all` builds every one. Pipelines that are slow to build are kept
on disk so the next start loads them at once.

---

## For developers

### How it works

Two runtimes live side by side, and both stand on the same shared crates. The
first is what `ravana run` uses today. The new one is being built to replace it
and does not draw a picture yet; to try it, set `RAVANA_RUNTIME=fresh` before
`ravana run`.

```mermaid
flowchart TD
    game["The game's own x86-64 code<br/>(runs directly on the CPU)"]
    subgraph first["The first runtime, what ravana run uses"]
        rt["ravana-rt<br/>binds every import the game makes"]
        hle["ravana-hle<br/>memory · drives · DirectStorage · game services"]
        gpu["ravana-gpu<br/>console Direct3D 12 on the PC's"]
        shader["ravana-shader<br/>console GPU code to DXIL"]
    end
    subgraph fresh["The new runtime, being built"]
        runtime["ravana-runtime<br/>binds every import the game makes"]
        platform["ravana-platform<br/>memory · drives · DirectStorage · game services"]
        graphics["ravana-graphics<br/>console Direct3D 12 on copies of the game's memory"]
        programs["ravana-programs<br/>console GPU code to DXIL, 64-lane waves on 32 lanes"]
        watch["ravana-watch<br/>what the game writes, and when"]
    end
    input["ravana-input<br/>controllers, keyboard and mouse as the console's pad"]
    audio["ravana-audio<br/>the console's audio hardware"]
    formats["ravana-formats<br/>the console GPU's texture tiling · BCPack"]
    d3d["ravana-d3d<br/>PC Direct3D 12"]
    sys["ravana-sys<br/>Windows"]
    game --> rt
    game -.-> runtime
    rt --> hle
    rt --> input
    rt --> audio
    rt --> gpu
    gpu --> formats
    gpu --> shader
    gpu --> d3d
    gpu --> sys
    hle --> sys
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
  the graphics chip does with it. The first runtime opens the game's memory in
  place for the card and moves onto the card only the pieces the card writes
  and the processor never reads. The new runtime gives shaders copies of the
  game's memory instead:
  - it follows what the game writes, and sends the card only the pages written
    since;
  - it keeps the copies shaders read most in video memory;
  - it writes back only the bytes shaders changed.
- **Pages by number.** Console physical memory pages are slices of Windows
  sections, so the game can show one page at many addresses. Streamed data is
  written straight into pages by number, without touching the game's address
  space.
- **Descriptors.** In the first runtime, console resource descriptors are
  resolved on the graphics card from their contents, so copying them costs
  nothing. The new runtime keeps a PC descriptor heap beside each of the
  game's, slot for slot, and remakes a slot when the game writes it.
- **Exact wave translation.** Console shaders keep their own control flow.
  A compute program runs each half of a 64-wide wave as a 32-wide PC wave of
  its own, even where the halves are tied together: they trade what they
  share through group memory to give the console's results. Each PC lane
  carries two console lanes instead where
  the halves would meet inside a loop, which is faster there, and where they
  cannot run apart.
  Work a program can never use, such as the empty upper half of a pixel
  wave, is folded away before the driver sees it. Where the new translator
  cannot prove that a program gives the console's result in every lane, it
  marks it: 176 programs today.
- **Pipelines built ahead.** The game's pipelines are built ahead of play from
  its own pipeline pack: those earlier play used, or every one with
  `ravana warm --all`. A pipeline the game asks for that is not built yet is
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
| `crates/ravana-rt` | The first runtime's library inside the game's process, the one `ravana run` uses | Working |
| `crates/ravana-hle` | Console system services and the game runtime's services, for the first runtime | Working into the story |
| `crates/ravana-gpu` | The first runtime's console Direct3D 12: the game's memory on the card, views, textures, command lists, pipelines, presentation | Working: menus at 30 frames per second; the story at a few frames a minute to a frame or two a second |
| `crates/ravana-shader` | The console GPU's shaders: archives, containers, native programs, machine code decoder and disassembler; the first runtime's translator, writing PC programs as DXIL | Translates every program |
| `crates/ravana-runtime` | The new runtime's library inside the game's process: binds the game's imports, loads its libraries and starts it | Runs the game; not used by `ravana run` by default yet |
| `crates/ravana-platform` | The new runtime's console services: memory manager, drives and files, DirectStorage, sound, the game runtime's services, window, network guard | Runs the game through a five-minute test at 30 frames per second |
| `crates/ravana-graphics` | The new runtime's console Direct3D 12 on the PC's: copies of the game's memory, descriptors, lists and draws, textures, pipelines, the picture | Being built; draws the menus and the intro |
| `crates/ravana-programs` | The new shader translator: console GPU programs lowered from 64-lane to 32-lane waves and written as DXIL | 25,682 of 25,694 programs |
| `crates/ravana-watch` | What the game writes to its memory, and when, so the card's copies stay current | Working |
| `crates/ravana-input` | The console's input system: controllers through XInput, and the keyboard and mouse placed on the game's own actions, situation by situation | Working; one-to-one aim next |
| `crates/ravana-prompts` | Button prompts for the keyboard and mouse: pictures of your keys added to the game's own icons, in its style, shown for the situation you are in | Working in menus; in play not checked yet |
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

```powershell
cargo build --release        # ravana.exe plus both runtime libraries, ravana_rt.dll and ravana_runtime.dll, for development
cargo xtask dist             # the single-file ravana.exe
cargo xtask ci               # formatting, lints, tests and docs, then licence and advisory checks when cargo-deny is installed
```

The tests check the programs Ravana writes with Microsoft's DXIL validator,
`dxil.dll` from the Windows SDK, which Visual Studio's C++ build tools install,
and some of them run on the graphics card. The full check runs more than 1,900
tests.

Two commands look inside the game without changing anything:

| Command | What it does |
|---|---|
| `ravana census [--list]` | Lists what the game's program and libraries ask of the system |
| `ravana shaders [--show <text>] [--check]` | Decodes every shader the game ships and translates it with the new translator; `--show` prints the code of those whose name or digest matches, and `--check` also builds each translated program on this PC's graphics card |

## Legal

Ravana contains no files, assets or programs from the game, the console or its
platform, only the few facts about the supported build that the [FAQ](#faq)
names, and it is not affiliated with or endorsed by the game's publisher,
Microsoft, NVIDIA or AMD. Optional downloads come directly from their makers under their
own licences, which are saved beside the files. Microsoft's BCPack decoder
tables are not part of Ravana either: you import your own copy.

The GPU tiling tables in `crates/ravana-formats` come from AMD's open-source
address library, under the MIT licence; its notice is kept in those files.

The XMA2 audio decoder in `crates/ravana-audio` reads frames as FFmpeg's WMA
Pro decoder does and holds its code books, under the LGPL 2.1 or later, used
here under the GPL as that licence allows; `NOTICE` names their authors.

## License

[GPL-3.0-or-later](LICENSE).
