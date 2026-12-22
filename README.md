> [!IMPORTANT]
> **The goal:** 30+ real, native frames per second on GPUs with 8 GB of VRAM, with no frame generation doing the heavy lifting. Every frame you see should be one the game actually rendered. Alongside that, Ravana aims for far leaner use of VRAM and RAM, so an 8 GB laptop GPU still has room to breathe, and it keeps improving from there. Ravana is the work of one person, built over many sleepless nights.
>
> **The console's picture by default.** Ravana gets its frame rate from doing the work efficiently, not from lower quality. If you prefer frames over texture detail, set `textures` to `larp mode` in the launch screen: it lowers textures by your GPU's memory, as other builds do.
>
> **Always build from a release's source code, from [Releases](https://github.com/iamsandakelum/ravana/releases).** Releases are versions that have been checked end to end. They carry the source code only, so you build `ravana.exe` yourself; [Building](#building) says how. The main branch is my workbench: experiments land there every day, some of them half-finished. I break things there on purpose, so they don't break on your PC. Better be safe.

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="crates/ravana-graphics/src/output/logo/logo.png">
  <img alt="Project Ravana" src=".github/logo-ink.png" width="520">
</picture>

<h3>Play your own Xbox Series copy of a supported game, natively on Windows, and on Linux in testing.</h3>

No virtual machine and no streaming: one program, <code>ravana.exe</code>, runs the
game's own code on your PC.

<img alt="Windows 11, native" src="https://img.shields.io/badge/Windows%2011-native-0078D4?style=flat-square&logo=windows11&logoColor=white">
<img alt="Linux, in testing" src="https://img.shields.io/badge/Linux-in%20testing-FCC624?style=flat-square&logo=linux&logoColor=black">
<img alt="Direct3D 12, shader model 6.6" src="https://img.shields.io/badge/Direct3D%2012-shader%20model%206.6-107C10?style=flat-square">
<img alt="NVIDIA RTX 40 and 50 series" src="https://img.shields.io/badge/NVIDIA%20RTX-40%20%C2%B7%2050%20series-76B900?style=flat-square&logo=nvidia&logoColor=white">
<img alt="AMD Radeon RX 6000, 7000 and 9000 series, in testing" src="https://img.shields.io/badge/AMD%20Radeon-RX%206000%20%C2%B7%207000%20%C2%B7%209000%20%C2%B7%20in%20testing-ED1C24?style=flat-square&logo=amd&logoColor=white">
<img alt="Works offline" src="https://img.shields.io/badge/works-offline-2EA043?style=flat-square">
<img alt="Licence GPL-3.0 or later" src="https://img.shields.io/badge/licence-GPL--3.0--or--later-A42E2B?style=flat-square">
<a href="https://github.com/iamsandakelum/ravana/releases"><img alt="The latest release, source code" src="https://img.shields.io/badge/latest%20release-source%20code-2EA043?style=flat-square"></a>

<sub><b>WORKS TODAY</b></sub><br>
<img alt="DLSS 4.5 Super Resolution and DLAA" src="https://img.shields.io/badge/DLSS%204.5-Super%20Resolution%20%C2%B7%20DLAA-2EA043?style=flat-square&logo=nvidia&logoColor=white">
<img alt="DLSS Frame Generation, 2x on RTX 40 and up to 6x on RTX 50" src="https://img.shields.io/badge/DLSS%20Frame%20Generation-2%C3%97%20to%206%C3%97-2EA043?style=flat-square&logo=nvidia&logoColor=white">
<img alt="NVIDIA Image Scaling" src="https://img.shields.io/badge/NVIDIA%20Image%20Scaling-sharpening-2EA043?style=flat-square&logo=nvidia&logoColor=white">
<img alt="NVIDIA Reflex, low latency with boost" src="https://img.shields.io/badge/NVIDIA%20Reflex-low%20latency%20%2B%20boost-2EA043?style=flat-square&logo=nvidia&logoColor=white">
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
<img alt="Native DualSense, DualSense Edge and DualShock 4 over USB and Bluetooth, in testing" src="https://img.shields.io/badge/DualSense%20%C2%B7%20DualSense%20Edge%20%C2%B7%20DualShock%204-native%20HID%20%C2%B7%20USB%20%26%20Bluetooth%20%C2%B7%20in%20testing-0070D1?style=flat-square&logo=playstation&logoColor=white">
<img alt="DualSense rumble, lightbar and adaptive triggers, in testing" src="https://img.shields.io/badge/DualSense-rumble%20%C2%B7%20lightbar%20%C2%B7%20adaptive%20triggers%20%C2%B7%20in%20testing-0070D1?style=flat-square&logo=playstation&logoColor=white">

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

Ravana runs the Xbox Series version of a supported game on Windows. The game's own x86-64 code runs directly on your CPU. Ravana handles everything around it. It implements the console's system services, translates Direct3D 12 calls and shaders for your GPU, and adds keyboard and mouse support.

On Linux, the same `ravana.exe` runs through Wine or Proton, with Direct3D 12 on vkd3d-proton. Linux is in testing: see [On Linux](#on-linux).

You need your own legally obtained copy of the game. Ravana contains no game files and never will. It works offline and never writes to the game folder.

> [!IMPORTANT]
> Ravana is in early development. The story plays, but not smoothly everywhere yet: on the reference laptop (RTX 5070 Laptop GPU), light scenes run at about 36 fps, the city at a median of about 26, and the busiest scenes fall to about 19. The current goal is a steady 30 fps without frame generation.

## Contents

- [What you need](#what-you-need)
- [Getting started](#getting-started)
  - [On Linux](#on-linux)
- [Using Ravana](#using-ravana)
- [Controls](#controls)
- [Settings](#settings)
- [Optional extras](#optional-extras)
- [Mods](#mods)
- [Your files and privacy](#your-files-and-privacy)
- [Troubleshooting](#troubleshooting)
- [FAQ](#faq)
- [Performance](#performance)
- [For developers](#for-developers)
- [Forking](#forking)
- [Legal](#legal)
- [License](#license)

## What you need

| | Minimum | Recommended |
|---|---|---|
| **Windows** | Windows 11 64-bit, build 22000 or later | Current updates |
| **Linux** (in testing) | A 64-bit distribution with Wine or Proton, and vkd3d-proton. Linux 6.7 or later, and `vm.max_map_count` of 1048576 or more | Linux 6.14 or later. NVIDIA's own driver, or the open-source AMD driver 26.1 or later |
| **GPU** | Direct3D 12 with shader model 6.6, mesh shaders and resource binding tier 3 | NVIDIA GeForce RTX 40 or 50 series |
| **VRAM** | 8 GB, with the Series S profile | 10 GB or more for the Series X profile |
| **GPU driver** | NVIDIA 621.47 or later | Current Game Ready driver |
| **CPU** | x86-64 with AVX2, FMA3, BMI2, F16C and MOVBE | 8 or more fast cores |
| **RAM** | 16 GB. Below 32 GB, Windows moves parts of the game to the page file, which can cause hitches | 32 GB |
| **Page file** | System-managed, or set by hand with its initial size equal to its maximum. The game commits about 15 GB by the start screen and up to 24 GB in the city | System-managed, on an SSD |
| **Storage** | 209 GB for the dump, about 4 GB for Ravana's cache, several GB for the driver's shader cache | NVMe SSD |
| **Display** | Any | A refresh rate that is a multiple of 30 Hz, or variable refresh |
| **Laptop** | Plugged in | MUX switch or Advanced Optimus |
| **Software** | Microsoft Visual C++ Redistributable (x64) | Hardware-accelerated GPU scheduling on, for DLSS Frame Generation |
| **Game** | Your own dump of the supported build, version 1.0.2.1 | |

Only NVIDIA GPUs are tested on Ravana's own machine. AMD Radeon RX 6000, 7000 and 9000 GPUs are in testing; see the [FAQ](#does-it-work-on-amd-or-intel-gpus). Reference laptop: ASUS ROG Strix G16, RTX 5070 Laptop GPU (8 GB), Core i9-14900HX, 32 GB RAM, Windows 11 Pro 26H2.

> [!NOTE]
> **8 GB of VRAM or less: Series S by default.** The Series X profile plans for 13.5 GB of console memory and renders at up to 2160p. On an 8 GB GPU, Windows grants one program about 7 GB, so VRAM spills into system memory and the frame rate drops. The Series S profile plans for 7.6 GB and renders at 1080p. Ravana picks it on GPUs with 8 GB or less until you choose a console in the launch screen's `console` row or with `console = "series-s"` or `"series-x"` under `[game]`.

### Displays and laptops

The game runs at 30 fps. For even frame pacing, set the display to a multiple of 30 Hz: 60, 90, 120, 180, 240, 360 or 480. At other rates, use variable refresh. Its range should reach at least twice its minimum, such as 48 to 100 Hz.

- **NVIDIA:** turn on G-SYNC in the NVIDIA app (**System > Displays**), or in the NVIDIA Control Panel on drivers older than 610. FreeSync displays work as G-SYNC Compatible over DisplayPort, or over HDMI 2.1 on RTX 30 and newer. If **Monitor Technology** is **Fixed Refresh** for the game, set it to **G-SYNC Compatible**.
- **AMD:** turn on FreeSync in AMD Software.
- **Intel:** turn on Adaptive-Sync, over DisplayPort.
- **Laptops:** stay plugged in, because the CPU and GPU slow down on battery. With a MUX switch set to the NVIDIA GPU, or with Advanced Optimus, the NVIDIA GPU drives the built-in display directly in fullscreen. This is faster and lets G-SYNC work. `ravana doctor` shows which GPU drives each display.

## Getting started

Run these commands in Command Prompt, in the folder that holds `ravana.exe`.

### 1. Build ravana.exe

Releases carry the source code only, with no ready-made `ravana.exe`. Build it from the latest release on the [Releases page](https://github.com/iamsandakelum/ravana/releases), as [Building](#building) says. The result is `target\dist\ravana.exe`.

Copy `ravana.exe` into the game folder, the one that contains `MicrosoftGame.Config`, and it finds the game by itself. To keep it elsewhere, use `--game-dir` or `[paths] game_dir`.

### 2. Check your PC

```cmd
ravana doctor

rem From another folder, name the game folder
ravana --game-dir "D:\Games\MyDump" doctor
```

The doctor checks Windows, the CPU, memory, the page file, power, the sound device, the GPU and its driver, each display, the game dump and the BCPack tables. It changes nothing, and it marks anything that needs attention.

<details>
<summary><b>Sample report</b></summary>

```text
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta3 · doctor                          1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ windows     Windows 11 Pro 26H2 · build 26300.10075                        │
│ » processor   Intel(R) Core(TM) i9-14900HX · 16 performance and 16           │
│               efficiency threads · the game's busy threads stay on           │
│               performance cores                                              │
│ √ extensions  AVX2 · FMA3 · BMI2 · F16C · MOVBE                              │
│ » amd-only    CLZERO · MONITORX/MWAITX · RDPRU · SSE4a absent: Ravana        │
│               rewrites them before the game runs                             │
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
│ √ scheduling  hardware-accelerated GPU scheduling on                         │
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

### 3. The BCPack tables

The game's streamed textures need Microsoft's BCPack decoder tables: one file, `bcpack-tables.bin`, 77,982 bytes. Without it, faces, bodies and much of the world render black.

Ravana does not ship or download this file. Bring your own copy and import it once, before your first start:

```cmd
ravana get bcpack "D:\Files\bcpack-tables.bin"
```

- Ravana checks the file's size and SHA-256 and refuses any other file.
- It copies the file to `%LOCALAPPDATA%\Ravana\data\bcpack-tables.bin`, where every start reads it. Copying the file there yourself works too.
- `ravana doctor` then shows the tables as ready.
- Without the tables, a start stops and says what to do.

<details>
<summary><b>Sample import</b></summary>

```text
> ravana get bcpack D:\Files\bcpack-tables.bin
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta3 · get bcpack                        BCPack decoder tables │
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

</details>

### 4. Start the game

```cmd
rem Open the launch screen
ravana

rem Start the game without the launch screen
ravana run
```

Double-clicking `ravana.exe` also opens the [launch screen](#launch-screen). Press Enter there to play. The first start takes several minutes to translate shaders and build pipelines (see [First start](#first-start)). The game opens fullscreen, and Alt+Enter switches to a window and back.

> [!TIP]
> If graphics look corrupted or textures are missing, run `ravana warm` once, then start again.

### On Linux

Linux is in testing. The same `ravana.exe` runs through Wine or Proton. Direct3D 12 runs on vkd3d-proton. There is no Linux build of `ravana.exe` yet: build it on Windows as [step 1](#1-build-ravanaexe) says, then copy it to the Linux PC.

1. Put `ravana.exe` beside `linux/ravana.sh` from the release's source code, or name it with [`RAVANA_EXE`](FLAGS.md#linux).
2. Name the command that runs Windows programs, and the game's folder, in the script's settings file. Settings the layer itself needs go in the same file.

    ```bash
    mkdir -p ~/.config/ravana
    cat > ~/.config/ravana/linux.env <<'EOF'
    RAVANA_LAYER="/path/to/the/command/that/runs/windows/programs"
    RAVANA_GAME_DIR="/path/to/the/game"
    EOF
    ```

3. Check the PC, import your BCPack tables, build the pipelines and start:

    ```bash
    ./linux/ravana.sh doctor
    ./linux/ravana.sh get bcpack ~/bcpack-tables.bin
    ./linux/ravana.sh warm
    ./linux/ravana.sh run
    ```

For the first runs, turn ray tracing off with `ray_tracing = "off"` under `[graphics]`, then try it on the RT cores.

The script keeps Ravana's folder in `~/.local/share/ravana/home`, hands on your shell's folder so `./file` arguments are found, and returns `ravana.exe`'s exit code.

What Linux changes:

- In a terminal, the launch screen and Ravana's panels show as on Windows: the script hands the layer pipes in place of the terminal, and passes on your keys and the terminal's size. Run elsewhere, as from another program, Ravana prints plain lines and `ravana` starts the game at once.
- Linux places Ravana's threads on the CPU's cores.
- The game's memory keeps its bytes while Ravana maps it again: a game thread that touches it then waits a moment.
- Ravana's own helper shaders come compiled with the build, as the layer's own compiler leaves out their root signatures.
- vkd3d-proton keeps its shader cache in Ravana's folder, never in the game folder, and compiled pipelines in Ravana's pipeline library.
- On NVIDIA GPUs, Ravana avoids what faults are reported with under vkd3d-proton: no tiled resources, ray tracing structures built for updates are never compacted, structure copies wait on every stage, raw buffer offsets stay below 2 GiB, and the layer's descriptor heap path is off.
- On AMD GPUs, the workarounds for AMD's own Windows driver are off, as the open-source driver builds the pipelines.
- The translated shaders take the forms vkd3d-proton's own translator needs: every loop is gone back to from one block and every shader returns from one block, as the PC's compiler writes them; a compute shader whose group's width no wave divides declares its group as one row; and a texel used as an integer is read as one.
- Every ten seconds the game's log says what mapping the game's memory cost.

Not done yet:

- A Linux build of `ravana.exe`.
- Frame rate, DLSS, Frame Generation and ray tracing are not measured on Linux yet.

## Using Ravana

### Launch screen

The launch screen shows your PC and game, and lists Ravana's settings with the value each comes to on your PC. Changes are saved as you make them. Until `textures` is set to `larp mode`, a box under the facts says how to trade texture detail for frames.

```text
╭─────────────────────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta3 · ready to play                                  1.0.2.1 · Xbox Series X │
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU         display   2560x1600 · 240 Hz           │
├─────────────────────────────────────────────────────────────────────────────────────────────┤
│ Ravana keeps the console's picture and gets its frame rate from efficient work.             │
│ Prefer frames? Set textures to larp mode, lowered by GPU memory as other builds do.         │
├────────────────────────────────────────────────────┬────────────────────────────────────────┤
│   preset              performance                  │ upscaling              auto by default │
│ » upscaling         < auto > · DLSS Performance    │ ● auto                                 │
│   DLSS model          auto · M                     │   the game's own                       │
│   sharpening          auto · off · as the console  │   DLAA                       2560x1600 │
│   frame generation    off                          │   DLSS Quality               1696x1056 │
│   ray tracing         DXR hardware acceleration    │   DLSS Balanced              1472x928  │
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

| Key | Action |
|---|---|
| <kbd>↑</kbd> <kbd>↓</kbd> | Select a row. <kbd>Home</kbd>, <kbd>End</kbd>, <kbd>Page Up</kbd> and <kbd>Page Down</kbd> jump to the first or last. |
| <kbd>←</kbd> <kbd>→</kbd> | Change the value |
| <kbd>Enter</kbd> | Play, or run the selected `get` row |
| <kbd>D</kbd> | Download DLSS on an RTX GPU, or AMD FSR on an AMD GPU, when its files are missing |
| <kbd>G</kbd> or <kbd>Tab</kbd> | Game settings page |
| <kbd>S</kbd> | Saves page |
| <kbd>L</kbd> or <kbd>Shift</kbd>+<kbd>Tab</kbd> | Log page |
| <kbd>R</kbd> | Reset Ravana's settings to this PC's defaults |
| <kbd>Esc</kbd> or <kbd>Q</kbd> | Quit |

- **Settings page:** Ravana's settings, then a `get` row that finds your copy of the BCPack tables, and `get` rows for DLSS, FSR and the Direct3D 12 Agility runtime.
- **Game settings page:** the game's own settings. `console` marks the Series X value, and <kbd>R</kbd> restores the game's defaults.
- **Saves page:** back up the saves, restore a backup (<kbd>Enter</kbd> twice) or open the saves folder. Each start from the launch screen also backs up changed saves first, keeping the 10 newest automatic backups.
- **Log page:** open a log or the logs folder.

The `preset` row sets upscaling, frame generation and textures together. The `as the console` preset uses the game's own upscaler. The `quality`, `balanced` and `performance` presets use the DLSS mode of that name on an RTX GPU, and the AMD FSR mode of that name on other GPUs. `performance` also loads textures on demand. All presets turn frame generation off.

On an RTX 40 or 50 GPU, DLSS Frame Generation needs hardware-accelerated GPU scheduling. When it is off, the launch screen opens with a warning and shows `scheduling off` beside the driver. The DLSS choices of the `frame generation` row say they need it, and the row warns while it is set to DLSS. Turn on **Hardware-accelerated GPU scheduling** in **Settings > System > Display > Graphics**, then restart the PC. On Windows 11 23H2 and older, the switch is under **Change default graphics settings** on that page. AMD FSR frame generation runs without it.

### First start

Before play, Ravana prepares the game:

1. It copies the game's executable into its cache and prepares the copy.
2. It translates the game's shaders on all CPU cores, in about two minutes on the reference laptop. This repeats only when an update changes the translator.
3. It records the pipelines the game makes. The game opens by itself in a small window behind a cover that says it is not gameplay, muted, and goes past its first screens on its own from a copy of your profile. The window never takes the front, so you can keep working in other windows. The cover shows a progress bar, the current step, the pipelines learned and the time left. The console shows the same. Your keys, mouse and pads are ignored meanwhile. It closes itself after a minute or two. This happens once.
4. It builds every pipeline: the game's shipped ones and the ~88,000 it makes. This takes several minutes the first time, and seconds later unless the GPU driver changed.

A warm-up you stop resumes where it stopped.

One row of workers follows the step at hand: the workers busy, the count done, the rate and the time left. On a narrow console the rate and the time left give way first.

```text
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta3 · warming pipelines               1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47                 │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ shaders     ━━━━━━━━━━━━━━━━━━━━━━ 26,503 translated in 1:05               │
│ √ book        ━━━━━━━━━━━━━━━━━━━━━━ 46.1 MiB read in 0.4 s                  │
│ ● pipelines   ━━━━━━━━━━━━━━━━━━━━━╸ 7,674 ready · 1,200 of 1,510 built      │
├──────────────────────────────────────────────────────────────────────────────┤
│ ● building    ■■■■■■■■■■■■           24 of 24 busy · 1,200 of 1,510 built    │
├──────────────────────────────────────────────────────────────────────────────┤
│ 4:18 elapsed                        Ctrl+C here stops; the next warm goes on │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯
```

The window then shows the run panel:

```text
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta3 · start screen                    1.0.2.1 · Xbox Series X │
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

The run panel shows the frame rate, memory, pipelines, streaming and start-up events. In the frame graph, `┴` and `┸` mark late frames and `╂` marks a stall. Press <kbd>L</kbd> for the full log, which is also saved in `%LOCALAPPDATA%\Ravana\logs`. `--verbose` starts in the log view, and `--plain` prints plain log lines instead of the panel.

### In-game overlay

| Key | Function |
|---|---|
| <kbd>F1</kbd> | Frame counter. While frame generation runs, it also shows the displayed frame rate. |
| <kbd>F2</kbd> | Full panel: frame rate, the session's 1% and 0.2% lows and what limits the frame rate, picture settings, GPU, memory, CPU and history graphs |
| <kbd>F3</kbd> | Extended figures: frame-time breakdown, GPU clock, NVIDIA Reflex, temperature and power (NVIDIA only), VRAM use, submission thread, uploads, draws and ray-tracing work |
| <kbd>F4</kbd> | Settings menu. On a controller, press View and Menu together. |
| <kbd>F7</kbd> | First-person view on or off |
| <kbd>F9</kbd> | Release or capture the mouse |

These keys never reach the game. Panel text follows Windows' display scaling, and `[overlay] size` adjusts it. <kbd>Alt</kbd>+<kbd>F4</kbd> still closes the game.

### Settings menu

The F4 menu changes settings during play. The game gets no input while it is open.

| Page | Contents |
|---|---|
| Display | Display mode, monitor, resolution, refresh rate, output, HUD and menus, frame rate |
| Graphics | Preset, upscaling, DLSS model, sharpening, frame generation, textures, VRAM limit, console |
| Lighting | Ray tracing, dark areas |
| Performance | Pipeline warm-up |
| Game | The game's own settings, by group |
| Stats | Show or hide F1 to F3, panel size |
| About | Ravana version, console, game build, GPU, CPU and memory |

Each row shows when a change applies. **LIVE** applies at once, **AT RESET** when the game rebuilds its renderer, and **NEXT START** at the next start. **FIXED** means a switch sets the value, and **NOT YET** means this build does not support it. Ravana's own settings apply at the next start, except sharpening, which applies at once while DLSS runs. Showing or hiding a panel is not saved.

| Action | Keyboard | Controller |
|---|---|---|
| Move | <kbd>↑</kbd> <kbd>↓</kbd>, <kbd>Page Up</kbd> <kbd>Page Down</kbd>, <kbd>Home</kbd> <kbd>End</kbd> | D-pad or left stick |
| Change the value | <kbd>←</kbd> <kbd>→</kbd> or <kbd>Enter</kbd> | D-pad left and right, or A |
| Change page | <kbd>Q</kbd> <kbd>E</kbd>, or <kbd>Tab</kbd> and <kbd>Shift</kbd>+<kbd>Tab</kbd> | LB and RB |
| Search all pages | <kbd>/</kbd>, then type | Y, then type on the keyboard |
| Close | <kbd>Esc</kbd> or <kbd>F4</kbd> | B, Menu, or View and Menu together |

With the mouse, click a row, the arrows beside a value, or a tab. The wheel scrolls.

### Commands

| Command | Description |
|---|---|
| `ravana` | Opens the launch screen. From a script or with `--plain`, it works like `ravana run`. |
| `ravana run [--no-warm] [--verbose]` | Starts the game, building missing pipelines first unless `--no-warm` is given or `[play] warm = false`. `--verbose` opens the log view. |
| `ravana warm [--jobs N] [--for SECONDS] [--most N] [--again]` | Builds every pipeline the game makes ahead of play, as the launch screen does before a start. `--again` rebuilds them. `--jobs` sets parallel builds (default: three quarters of the CPU threads, a quarter on battery). `--for` and `--most` stop after a time or a count. |
| `ravana doctor` | Checks the PC and the game dump |
| `ravana paths` | Shows the game folder, Ravana's folder and the settings file in use |
| `ravana controls [--defaults]` | Lists every key binding. `--defaults` leaves out your changes. |
| `ravana get dlss` · `fsr` · `d3d12` · `aftermath` | Downloads an [optional extra](#optional-extras) |
| `ravana get bcpack [FILE]` | Imports your own copy of the BCPack tables from `FILE`. Without `FILE`, says where your copy goes. |

Until the pipeline records are complete, `ravana warm` first starts the game by itself to record them.

Every command accepts `--game-dir FOLDER`, `--home FOLDER` (Ravana's folder), `--config FILE`, `--console series-x` or `series-s`, and `--plain` (text lines instead of panels). `ravana help <command>` shows the details.

## Controls

Xbox controllers work as on the console. Up to four controllers and the keyboard and mouse act as one always-connected controller, and vibration reaches every controller. When the controller you play with is switched off or unplugged, the game pauses on its own screen for it until you use the keyboard or mouse or connect a controller. `RAVANA_PAD_DROP=0` keeps playing.

DualSense, DualSense Edge and DualShock 4 pads are read directly over USB or Bluetooth, without Steam Input or DS4Windows. This is new and not yet confirmed on real pads: if you have one, please report whether its buttons, rumble, light bar and the DualSense's adaptive triggers work.

- Keys follow the situation: on foot, driving, flying or in menus. Each maps to one of the game's own actions, so taps and holds behave like the controller buttons.
- On-screen prompts show your keys in the game's icon style. They switch to controller buttons as soon as you use a controller, and to PlayStation buttons when that controller is a DualSense or DualShock 4. `RAVANA_PLAYSTATION_PROMPTS=0` keeps the Xbox buttons.
- The mouse turns the camera one to one: no stick acceleration and no top speed, slowed when you zoom in as the stick is. In a vehicle the camera stays where you put it. On the wheels the mouse points at a slot, and while no camera asks for a turn, as in cutscenes, it pushes the right stick. When the game holds the camera still on foot, as for a safe's dial or a lock, the mouse points the right stick instead. `RAVANA_MOUSE_CAMERA=0` has it push the right stick for the camera too.
- Hold <kbd>Mouse4</kbd> or <kbd>Right Alt</kbd> on foot and the mouse points the right stick, as on the wheels, for a dial, a lock or a reel Ravana does not catch on its own. Let go and it turns the camera again.
- With empty hands on foot, a left click punches. Set `unarmed_click = "attack"` under `[controls.mouse]` to keep it to attacking.
- The mouse can fly in the pilot's seat and steer at the wheel instead of turning the camera. Set `flight = "stick"` or `steering = "stick"` under `[controls.mouse]`. While it flies or steers, hold <kbd>Mouse4</kbd> or <kbd>Right Alt</kbd> to look around.
- In menus the Windows pointer shows, and the item under it is selected as you move it. <kbd>Enter</kbd> or a left click accepts, <kbd>Esc</kbd>, <kbd>Backspace</kbd> or a right click goes back, the wheel scrolls and the side buttons switch tabs. `RAVANA_MENU_HOVER=0` keeps the pointer hidden there.
- When the game asks for text, such as a name, a box shows over the picture. Type it and press <kbd>Enter</kbd>, or <kbd>Esc</kbd> to back out. `RAVANA_TEXT_ENTRY=0` takes the game's suggestion instead.
- On the full map the map's own cursor follows the mouse, and the Windows pointer is hidden. A left click selects what is under the cursor, a left or middle drag pans the map, and the wheel zooms around the pointer. A right click or <kbd>M</kbd> goes back and closes the map, and the side buttons switch tabs. `RAVANA_MAP_MOUSE=0` turns this off.
- <kbd>Esc</kbd> goes back on the game's pop-up screens, as the game's own keys have it. In play it always pauses. `RAVANA_ESC_BACK=0` has it pause on pop-ups too.
- Keys count only while the game window has focus. Ravana never keeps or logs what you type elsewhere.

### Default keys

| On foot | | Driving a car, boat or motorbike | |
|---|---|---|---|
| Move | <kbd>W</kbd> <kbd>A</kbd> <kbd>S</kbd> <kbd>D</kbd> | Accelerate · brake and reverse | <kbd>W</kbd> · <kbd>S</kbd> |
| Sprint · jump · crouch | <kbd>Shift</kbd> · <kbd>Space</kbd> · <kbd>Ctrl</kbd> | Steer · lean | <kbd>A</kbd> <kbd>D</kbd> · <kbd>Shift</kbd> <kbd>Ctrl</kbd> |
| Enter a vehicle, interact | <kbd>F</kbd> or <kbd>E</kbd> | Handbrake · get out | <kbd>Space</kbd> · <kbd>F</kbd> |
| Take cover · melee | <kbd>Q</kbd> · <kbd>R</kbd> | Horn · headlights | <kbd>N</kbd> or <kbd>E</kbd> · <kbd>H</kbd> (hold <kbd>X</kbd> to duck) |
| Fire · aim | Left mouse · right mouse | Vehicle menu (hold) | <kbd>Q</kbd> |
| Holster (tap) · weapon wheel (hold) | <kbd>Tab</kbd> | Fire · aim from the vehicle | Left mouse · right mouse |
| Look behind · camera view | <kbd>C</kbd> · <kbd>V</kbd> | Indicators | <kbd>←</kbd> <kbd>→</kbd> |
| Phone · radar · detonate | Middle mouse or <kbd>↑</kbd> · <kbd>Z</kbd> · <kbd>G</kbd> | **Riding a bicycle** |  |
| Character wheel (hold) | <kbd>Left Alt</kbd> | Pedal · rear brake · front brake | <kbd>W</kbd> · <kbd>S</kbd> · <kbd>Q</kbd> |
| Rest | <kbd>X</kbd> | Hop · get off · bell | <kbd>Space</kbd> · <kbd>F</kbd> · <kbd>E</kbd> |
| Pause · map | <kbd>Esc</kbd> or <kbd>P</kbd> · <kbd>M</kbd> |  |  |
| D-pad | Arrow keys |  |  |
| Look around (for stick prompts) | <kbd>I</kbd> <kbd>J</kbd> <kbd>K</kbd> <kbd>L</kbd> |  |  |
| Special ability (both sticks) | <kbd>Caps Lock</kbd> |  |  |
| Walk (hold) | <kbd>B</kbd> |  |  |
| Next · previous weapon | Wheel down · wheel up |  |  |

| Flying | | Menus | |
|---|---|---|---|
| Throttle up · down | <kbd>W</kbd> · <kbd>S</kbd> | Accept · back | <kbd>Enter</kbd> or left click · <kbd>Esc</kbd>, <kbd>Backspace</kbd> or right click |
| Pitch down · up | <kbd>Shift</kbd> · <kbd>Ctrl</kbd> (or <kbd>Num8</kbd> · <kbd>Num5</kbd>, <kbd>I</kbd> · <kbd>K</kbd>) | Options | <kbd>Space</kbd> · <kbd>Tab</kbd> |
| Roll · turn left and right | <kbd>A</kbd> <kbd>D</kbd> (or <kbd>Num4</kbd> <kbd>Num6</kbd>, <kbd>J</kbd> <kbd>L</kbd>) · <kbd>Q</kbd> <kbd>E</kbd> | Tabs · pages | <kbd>Q</kbd> <kbd>E</kbd> or the side buttons · <kbd>Page Down</kbd> <kbd>Page Up</kbd> |
| Fire · landing gear | Left mouse or <kbd>Space</kbd> · <kbd>G</kbd> | Move | Arrow keys or <kbd>W</kbd> <kbd>A</kbd> <kbd>S</kbd> <kbd>D</kbd> |
|  |  | Scroll | The wheel (sideways with <kbd>Shift</kbd>) · <kbd>I</kbd> <kbd>J</kbd> <kbd>K</kbd> <kbd>L</kbd> |

- While you aim (right mouse held or latched, or the aim trigger pulled halfway), <kbd>G</kbd> throws at once, the mouse wheel zooms a scope and <kbd>X</kbd> switches the shoulder.
- At the wheel <kbd>A</kbd> and <kbd>D</kbd> turn the wheel smoothly over a tenth of a second rather than fully at once. `RAVANA_SMOOTH_STEERING=0` turns it at once.
- <kbd>F5</kbd> in a vehicle's seat switches to the keys on foot, for a scene or a minigame that reads them there. <kbd>F5</kbd> again, or leaving the vehicle, gives the seat its keys back. `RAVANA_FOOT_KEY=0` turns this off.
- In a boat <kbd>Space</kbd> jumps, as on foot, rather than working a handbrake. `RAVANA_BOAT_KEYS=0` drives a boat as a car.
- In the standard layout, holding <kbd>Shift</kbd> while you move taps the sprint for you, about six times a second, for a full sprint. `RAVANA_SPRINT_TAPS=0` holds it instead.
- On foot the mouse wheel switches weapons. At the wheel of a car or a boat the right button aims out of it, without braking or opening the weapon wheel. Both reach the game through its own keyboard device. `RAVANA_WHEEL_WEAPONS=0` and `RAVANA_VEHICLE_AIM=0` turn them off.
- A key held holds its button for as long as you hold it, as the controller's does, so a prompt that asks you to hold a key works with the key it shows, such as <kbd>Q</kbd> to scan a vehicle with the phone camera. `RAVANA_TAP_KEYS_HOLD=0` makes a key that only taps a button tap it however long it is held, as before.
- <kbd>U</kbd> and <kbd>O</kbd> pull the left and right triggers halfway while held, for the game's trigger puzzles and a gentle throttle. While one is held, <kbd>7</kbd> and <kbd>8</kbd> ease the left trigger off and on, and <kbd>9</kbd> and <kbd>0</kbd> the right; each press starts again at half. Their actions are `squeeze_lt`, `squeeze_rt`, `squeeze_lt_less`, `squeeze_lt_more`, `squeeze_rt_less` and `squeeze_rt_more`.
- The mouse buttons pull the triggers fully, as a pad's quick press does, also when a puzzle reads both at once. For a drill's partial pressure, U and O hold a trigger halfway and 7 to 0 move it, or `RAVANA_TRIGGER_PAIRS=1` has the mouse buttons raise each trigger gradually.
- Swimming and parachuting reuse these keys. <kbd>Shift</kbd> swims fast and, with <kbd>Space</kbd>, opens the parachute, and in the water <kbd>Ctrl</kbd> dives, as <kbd>Q</kbd> does.
- <kbd>Left Alt</kbd> does not open the character wheel during <kbd>Alt</kbd>+<kbd>Tab</kbd> or <kbd>Alt</kbd>+<kbd>Enter</kbd>.
- On the weapon and radio wheels, the mouse points at a slot and the mouse wheel steps through its items. The middle button, <kbd>E</kbd>, or the mouse wheel tilted right or turned down with <kbd>Shift</kbd> held turns to the next panel; <kbd>Q</kbd>, or the wheel tilted left or turned up with <kbd>Shift</kbd>, to the one before, on foot and in every vehicle.
- In a car, boat or motorbike, hold <kbd>Q</kbd> for the radio and vehicle menu. Flick the mouse up or down, or press <kbd>↑</kbd> or <kbd>↓</kbd>, to change tab: Vehicle, Radio or On Demand. Each flick moves one tab. The mouse wheel steps through the stations. <kbd>Space</kbd> turns the radio on.

### Mouse

The pointer is hidden and kept inside the game window, and shows in the game's menus. Ravana releases it when the window loses focus, moves, resizes, minimises or stops responding, and on pause screens it does not recognise. <kbd>F9</kbd> releases and recaptures it. A click in the window also recaptures it, without reaching the game.

Each mouse count turns the camera `sensitivity` × 0.022 degrees. At the default of 4, a full turn is 4,091 counts, about 13 cm at 800 dpi. On a game build Ravana does not recognise, the mouse moves the right stick instead.

Ravana turns off the Sticky Keys shortcut while the game runs, and restores it afterwards.

### Changing keys

Add a `[controls]` table to `ravana.toml` with only what you change:

```toml
[controls]
prompts = "auto"          # auto, keyboard, controller or playstation
menu_cursor = "hidden"    # or "free"
view_button = "camera"    # or "map", to match the game's own View button setting
layout = "experimental"   # first controller layout: experimental, standard or experimental-left
aim = "hold"              # or "toggle"
hold_time = 0.5           # seconds a long press holds its button, 0.25 to 2
walk_scale = 0.4          # how far the walk key lets the left stick go, 0.1 to 1
first_person = false      # the game's first-person view; F7 switches it during play

[controls.mouse]
sensitivity = 4.0         # 0.05 to 100
aiming = 1.0              # multiplier while aiming, 0.05 to 20
vehicles = 1.0            # multiplier in vehicles, 0.05 to 20
invert_y = false
zoom_slows = true         # the game's zoom slows the mouse
recentre = "after_idle"   # when a vehicle camera swings back: after_idle, never or always
recentre_after = 1.5      # idle seconds before it swings back, 0 to 30
wheel_cursor = 1.0        # pointer speed on the weapon and radio wheels, 0.05 to 20
flight = "camera"         # or "stick": the mouse flies in the pilot's seat
steering = "camera"       # or "stick": the mouse steers at the wheel
unarmed_click = "melee"   # or "attack": with empty hands on foot, a left click punches

[controls.on_foot]
jump = ["Space", "Mouse4"]
cover = ["T"]

[controls.driving]
handbrake = ["Space"]
```

- Each action takes up to four keys. Prompts show the first, and `[]` unbinds the action.
- The situations are `on_foot`, `aiming`, `passenger`, `driving`, `bicycle`, `aircraft`, `swimming`, `parachute`, `melee`, `unknown`, `wheel`, `phone`, `dialog`, `menu`, `map`, `text_entry` and `overlay`. `unknown` applies when Ravana cannot read the game's state. `dialog` applies over the situation beneath on the game's pop-up screens and further pauses, where <kbd>Enter</kbd> or a left click accepts and <kbd>Backspace</kbd>, <kbd>Esc</kbd> or a right click goes back; every other key does what it does beneath.
- `aiming`, `passenger`, `swimming`, `parachute`, `melee` and `unknown` inherit changes to `on_foot`. `driving` inherits the `on_foot` actions it shares. `bicycle` and `aircraft` inherit from `driving`, and `map` from `menu`.
- A situation keeps the keys of every button its own layout leaves out, from the situation it inherits from. In the water, <kbd>F</kbd> still takes what the game offers on its interact button.
- `swimming` applies while the game reads its dive, as in the water: <kbd>Ctrl</kbd> or <kbd>Q</kbd> dives, <kbd>Space</kbd> surfaces and <kbd>Shift</kbd> swims fast. `parachute` applies while the game reads its parachute's controls: <kbd>Space</kbd> or <kbd>Shift</kbd> opens it. `melee` applies with `RAVANA_FIGHT_KEYS=1` in a fight the game holds that reads its melee attacks and not its attack, as a scripted fight does: a left click or <kbd>R</kbd> attacks, <kbd>Space</kbd> dodges, a right click locks on and <kbd>F</kbd> grapples. By default the keys stay as on foot there, and a left click still attacks. The phone's keys apply while its screen shows: <kbd>Backspace</kbd> goes back, <kbd>Delete</kbd> takes the extra option, and the arrows or the wheel move through its lists. Every other key does what it does beneath, so the keys prompts show keep working with the phone up, in its camera too.
- Key names follow a US layout, such as `LShift`, `RCtrl`, `Num0`, `PageDown`, `Mouse4` and `WheelUp`. <kbd>F1</kbd> to <kbd>F5</kbd>, <kbd>F7</kbd>, <kbd>F9</kbd>, the Windows keys and <kbd>Print Screen</kbd> are reserved for Ravana.
- Ravana reports errors with their line and column before the game starts: a key your file uses twice in one situation, a reserved key, a long press on a wheel notch, or <kbd>Enter</kbd> or <kbd>Esc</kbd> reassigned in menus. A file with an error is not applied.
- A key you bind takes the place of a default that used it in that situation, so new default keys never break your file. The log names each key taken and any action left with none.
- Edits apply within a second, during play too.

Ravana reads the controller layout the game is set to from its live controls, on foot and in vehicles, within half a second. Until it can, it learns the layout from the game's prompts. It keeps the layout in `cache\controls-layout.toml`.

## Settings

Ravana reads the first `ravana.toml` it finds: the file named with `--config`, then the current folder, the folder that holds `ravana.exe`, and Ravana's folder (`%LOCALAPPDATA%\Ravana`, or the one set with `--home`). `ravana paths` shows which file it read.

The launch screen and the F4 menu save changes to that file, or create one in Ravana's folder. They never write a `ravana.toml` inside the game folder, so keep yours elsewhere.

```toml
[paths]
game_dir = 'D:\Games\MyDump'

[game]
console = "series-x"
motion_blur = "off"

[graphics]
upscaling = "dlss-balanced"
```

> [!TIP]
> Ravana keeps the console's picture by default and gets its frame rate from doing the work efficiently. If you prefer frames over texture detail, set `texture_detail = "larp mode"`: it lowers textures by your GPU's memory, as other builds do.

| Key | Values | Default and notes |
|---|---|---|
| `[paths] game_dir`, `home` | Folders | The game folder, and Ravana's folder (default `%LOCALAPPDATA%\Ravana`) |
| `[game] console` | `series-x`, `series-s` | `series-s` on GPUs with 8 GB of VRAM or less, else `series-x`. Series S renders at 1080p and ignores `output`. |
| `[game] output` | `auto`, `2160p`, `1440p`, `1080p`, `WxH` | `auto` matches the display's size and shape, from 4:3 to 32:9, up to 2160 lines and 3840x2160's pixel count. Other displays get the largest of 2160p, 1440p and 1080p that fits, with black bars. `WxH` sides must be multiples of 8, with 720 to 2160 lines. |
| `[game] hud` | `wide`, `"16:9"` | `wide` places the HUD and menus at the picture's edges. `"16:9"` keeps them centred. |
| `[game] display` | `fullscreen`, `windowed` | `fullscreen` |
| `[game] monitor`, `resolution`, `refresh` | `auto`, or a monitor, mode or rate | `auto` is the main display at its desktop mode. A chosen monitor is remembered, and the main display stands in while it is disconnected. `refresh` applies in fullscreen only. |
| `[game] frame_rate` | `30`, `40`, `60`, `90`, `120`, `"unlimited"` | `30`, the game's own rate. Other rates are untested. |
| `[game] vrr` | `auto`, `on`, `off` | `auto` uses variable refresh only when the refresh rate is not a multiple of the frame rate. |
| `[graphics] upscaling` | `auto`, `game`, `dlaa`, `dlss-quality`, `dlss-balanced`, `dlss-performance`, `dlss-ultra-performance`, `fsr-native`, `fsr-quality`, `fsr-balanced`, `fsr-performance`, `fsr-ultra-performance` | `auto` uses DLSS on an RTX GPU with the DLSS files, and AMD FSR on an AMD GPU with the FSR files: Performance below 12 GB of VRAM, Balanced from 12 GB. Otherwise it uses the game's own upscaler. On AMD GPUs, FSR 4 is used where the GPU and the files support it, otherwise FSR 3.1. |
| `[graphics] dlss_preset` | `auto`, `default`, `e`, `f`, `j`, `k`, `l`, `m` | `auto` is M on RTX 40 and 50, and DLSS's own choice on RTX 20 and 30. |
| `[graphics] sharpening` | `auto`, `off`, `0` to `1` | `auto` is none, as on the console. NVIDIA Image Scaling sharpens DLSS and DLAA output only. |
| `[graphics] frame_generation` | `off`, `dlss-2x` to `dlss-6x`, `fsr-2x` | `off`. DLSS makes 2x on RTX 40, up to 6x on RTX 50, and none on older GPUs. A higher choice is lowered to what the GPU supports. `fsr-2x` works on any GPU, with DLSS or FSR upscaling. |
| `[graphics] ray_tracing` | `off`, `software`, `hardware` | `hardware` traces the game's own rays on the RT cores with DXR hardware acceleration and gives the game's own lighting. It is the default on a GPU that supports DXR 1.1; on other GPUs the default is `off`. `off` turns off the game's traced shadows and lowers its reflections and ray tracing structures; global illumination keeps the game's own quality. The lighting is then Ravana's approximation, and some places, such as underwater, can look wrong; the launch screen marks it. `software` gives the console's picture on the shader cores, slowly. |
| `[graphics] texture_detail` | `auto`, `all`, `on-demand`, `larp mode` | `auto` is the best way to get the console experience: full texture detail, kept on demand below 12 GB. `on-demand` keeps the console's full texture detail, lowered only while the GPU's memory is short. `all` keeps every level. `larp mode` reduces texture quality by your GPU's memory, as other builds do: two levels down at 6 GB or less, one at 8 or 10 GB, full at 12 GB or more. It also keeps 512 MB more VRAM free on GPUs with 8 GB or less, and lets go of Ravana's caches in VRAM before it fills. |
| `[graphics] vram_limit` | `auto`, `6` to `24` | `auto` uses what Windows reports. Lower it, in GB, to leave VRAM for other programs. |
| `[graphics] dark_areas` | `0` to `4` | `0.8`. Estimated light added to shaded areas without hardware ray tracing, less smooth than the console's traced light. `0` leaves black or blocky patches indoors. |
| `[graphics] vignette`, `depth_of_field`, `heat_haze`, `dark_edges` | `true`, `false` | `true` keeps each of the game's screen effects. `false` leaves it out, for taste; the depth of field and heat haze then skip their passes, which saves their GPU time. The next start translates only the shaders that draw it again. |
| `[graphics] tree_distance` | `1` to `10` | `1`. How many times the game's distance trees keep their full detail out to; the fade to their far version ends by 500 m. Higher values cost GPU and CPU time. |
| `[play] warm` | `true`, `false` | `true` builds missing pipelines before each start. |
| `[overlay] size` | `small`, `medium`, `large` | `medium` |

- Settings take effect at the next start, except sharpening and the game's own settings, which can apply during play.
- Unknown keys are refused with an error. Invalid game settings are refused on the launch screen, or logged and skipped when written by hand.
- Command-line options override [switches](#switches), which override `ravana.toml`.
- The game folder comes from `--game-dir`, `RAVANA_GAME_DIR`, the folder of `ravana.exe`, the current folder, then `[paths] game_dir`. The two folders count only if they hold the game. A named folder without the game is an error.

### Game settings

`[game]` also takes the game's own settings. A setting you leave out keeps the game's value, which on the Series X profile is the console's (last column).

<details>
<summary><b>All 76 game settings</b></summary>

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

</details>

### Switches

Switches are environment variables for testing and troubleshooting. The defaults are right for play. [FLAGS.md](FLAGS.md) lists every switch and explains how to set one.

## Optional extras

Ravana downloads these only when you ask, with `ravana get` or a `get` row on the launch screen. Every file is checked, and a file that fails its check is deleted.

| Command | Provides | Source | Size | Checked by |
|---|---|---|---|---|
| `ravana get dlss` | NVIDIA DLSS upscaling, DLAA and Frame Generation | Streamline v2.14.16, NVIDIA's GitHub | 67 MB | NVIDIA's signature |
| `ravana get fsr` | AMD FSR upscaling and frame generation | FSR SDK v2.4.0, AMD's GitHub | 83 MB | AMD's signature and SHA-256 |
| `ravana get d3d12` | Direct3D 12 Agility runtime, for older Windows builds only | Agility SDK 1.614.1, nuget.org | 3 MB | SHA-256 and Microsoft's signature |
| `ravana get aftermath` | NVIDIA Nsight Aftermath, for GPU crash dumps | Nsight Aftermath SDK 2026.3.0, NVIDIA's developer site | | SHA-256 and NVIDIA's signature |
| `ravana get bcpack FILE` | BCPack decoder tables | Your own copy. Ravana ships and downloads none. | 76 KB | Size and SHA-256 |

Downloads go to `%LOCALAPPDATA%\Ravana\data\redist`, with each maker's licence. NVIDIA Image Scaling is built in. Aftermath is not on the launch screen, and your own `GFSDK_Aftermath_Lib.x64.dll` beside `ravana.exe` also works.

## Mods

Ravana loads `.asi` and `.dll` mods into the game just before the game's own code starts. Use only mods you trust: a mod runs code on your PC with your permissions.

1. Make a folder named `mods` beside `ravana.exe`, or in Ravana's folder (`%LOCALAPPDATA%\Ravana\mods`).
2. Copy the mod's `.asi` or `.dll` files into it, with any files the mod needs beside them.
3. Start the game. The launch screen lists the mods it will load, and the log says for each one whether it loaded.

| Rule | How it works |
|---|---|
| Order | `RAVANA_MODS_DIR` first, if set, then `mods` beside `ravana.exe`, then `mods` in Ravana's folder. Within a folder, files load by name. |
| Same name twice | The file in the earlier folder loads. The later one is skipped. |
| Plugin hosts | When a folder holds a plugin host Ravana knows, one that loads the `.asi` files beside it itself, Ravana loads the host first and leaves those files to it. If the host fails to load, Ravana loads them itself. |
| Script extender | A script extender Ravana knows, started by its own `xinput1_4.dll`, goes beside `ravana.exe` with its plugin and script folders. Ravana starts it before the other mods. |
| Turning a mod off | Move it out of the folder, or rename it so it no longer ends in `.asi` or `.dll`, such as `.asi.off`. |
| Turning all mods off | Set `RAVANA_MODS=0`. |
| First start | No mods load while Ravana records the game's pipelines on a first start. |

Mods patch the game's code, so they must be made for build 1.0.2.1. A mod made for another build can crash the game. Ravana never writes to the mods folders or the game folder.

## Your files and privacy

- **Game folder:** never written to, even with `ravana.exe` inside it. One guard stops Ravana creating folders there, and another refuses every write the game makes outside Ravana's folder.
- **Network:** Ravana works offline, and the game's network calls fail. Only `ravana get` and the launch screen's `get` rows download anything.
- **Ravana's folder:** everything else goes to `%LOCALAPPDATA%\Ravana`, or the folder set with `--home` or `[paths] home`.
- **On Linux:** the script keeps Ravana's folder in `~/.local/share/ravana/home`, outside Wine's or Proton's own folders, so your saves stay when those are made again. NVIDIA's shader cache goes to `cache/nvidia` in it, and vkd3d-proton's to `cache/layer`.

| Path | Contents | Safe to delete |
|---|---|---|
| `cache` | Prepared executable, translated shaders, pipeline records, controls layout | Yes. The next start rebuilds it and takes longer. |
| `data` | Saves and the game's stored settings (`<title ID>\saves`, `<title ID>\storage`), `save-backups`, downloads in `redist`, `bcpack-tables.bin` | Only if you no longer need your saves |
| `logs` | Run logs and crash reports: the 10 newest game logs, up to 4 GiB | Yes |
| `mods` | Mods you added, if you put them here | Yes. The game starts without them. |
| `ravana.toml` | Your settings, if the launch screen created the file here | Yes. Settings return to their defaults. |

To uninstall, delete `ravana.exe`, Ravana's folder and any `ravana.toml` you created.

## Troubleshooting

When the game stops, Ravana shows the reason and saves the log in `%LOCALAPPDATA%\Ravana\logs`.

| Problem | Cause | Fix |
|---|---|---|
| `VCRUNTIME140.dll` was not found | Visual C++ runtime missing | Install the Visual C++ Redistributable (x64): `winget install Microsoft.VCRedist.2015+.x64` |
| *no game found* | No game folder found or named | Move `ravana.exe` into the game folder, or use `--game-dir` or `[paths] game_dir`. |
| *does not hold the game* | The named folder lacks `MicrosoftGame.Config` or its program | Name the folder that contains `MicrosoftGame.Config`. |
| A start is refused for missing BCPack tables | Tables not in place | Run `ravana get bcpack <file>` with your own copy. Ravana ships and downloads none. |
| Corrupted graphics or missing textures | Pipelines not built yet | Run `ravana warm`, then start again. |
| Pipelines are rebuilt on every start | The NVIDIA shader cache is full | In the NVIDIA Control Panel, under **Manage 3D settings**, set **Shader Cache Size** to **Unlimited**. Then run `ravana warm`. |
| A driver warning, or a stop while pipelines build | NVIDIA driver older than 621.47 | Update the driver. |
| A stop at the story's loading screen with *no sound device* | No playback device in Windows | Turn on any playback device. A virtual one works. |
| *the PC ran out of memory* or *the PC reached its commit limit* | Not enough commit | Close other programs and use a system-managed page file. |
| `ravana doctor` warns in the `page file` row | A page file set by hand starts below its maximum, so Windows must grow it during play and refuses memory meanwhile. Or, with 16 GB of memory, the page file is too small or its drive is nearly full | Set its initial size to its maximum. With 16 GB, let Windows manage the page file size, on a drive with 20 GB or more free. |
| *the game's own data check failed* or *damaged game files of the right size* | Incomplete or damaged dump | Copy the dump again. |
| *the card's device was removed* with `ray_tracing = "hardware"` | A structure build stopped the GPU in earlier tests; hours of play since ran without it | Send the log and a crash dump (below). `off` or `software` avoids it. |
| DLSS Frame Generation does not run | Hardware-accelerated GPU scheduling is off | Turn on **Hardware-accelerated GPU scheduling** in **Settings > System > Display > Graphics**, then restart the PC. The `scheduling` row of `ravana doctor` shows its state. |
| The picture tears | Refresh rate not a multiple of 30, without variable refresh | See [Displays and laptops](#displays-and-laptops). |
| *the game checked something and gave up*, *the game read memory that was not there* or *a library the game needs was not found* | Usually a feature Ravana lacks | Report it with the log. |

### Reporting a bug

Send the newest log from `%LOCALAPPDATA%\Ravana\logs`. If asked for more detail, set [`RAVANA_LOG`](FLAGS.md#logs) as requested.

For a lost GPU (*the card's device was removed*) on NVIDIA, capture a crash dump:

```cmd
ravana get aftermath
set RAVANA_AFTERMATH=C:\dumps
ravana run
```

Reproduce the crash, then send the log with the `.nv-gpudmp`, `.json` and `.nvdbg` files from that folder. Close that Command Prompt afterwards, because Aftermath slows pipeline builds.

### Reporting a problem on Linux

Send the newest game log from `~/.local/share/ravana/home/logs`. Its first lines say what Wine or Proton and Linux report: the layer's version, the kernel, the memory map limit, the fast cores and NVIDIA's driver. Lines after them name:

- any Windows function Ravana or the game imports that the layer leaves unimplemented, as a call of one ends the game;
- vkd3d-proton's device: the GPU, the Vulkan driver and its version, and the layer's settings;
- warnings about known driver problems.

After a crash or a lost GPU, send the kernel log too:

```bash
journalctl -k -b | grep -iE "xid|nvrm|amdgpu|gpuvm|ring"
```

| Problem | Fix |
|---|---|
| *RAVANA_LAYER is not set* | Name the command that runs Windows programs in `~/.config/ravana/linux.env`. |
| `ravana doctor` warns in the `memory maps` row | Raise the limit, then keep it in a file under `/etc/sysctl.d`: `sudo sysctl -w vm.max_map_count=1048576` |
| AMD: the GPU is lost after 10 to 90 minutes, with a compute ring timeout in the kernel log | Add `memory_allocator_skip_clear` to vkd3d-proton's options. |
| AMD RDNA 4 with ray tracing on the open-source driver 26.2 | Update the driver to 26.3, or turn ray tracing off. |
| Corruption or a hang only on starts after the first | Start with [`RAVANA_PIPELINE_LIBRARY=0`](FLAGS.md#pipelines-1). |
| Crashes at once with the open-source AMD driver | Use the newest build of Wine or Proton: older builds crash it. |

## FAQ

### Do I need an Xbox?

You need your own dump of the game's Xbox Series version. Ravana does not include game files and does not help obtain them.

### Where are my saves?

In `%LOCALAPPDATA%\Ravana\data\<title ID>\saves`. Each save is written in full and swapped in with one rename, so a crash leaves the old or the new version. Backups are in `data\save-backups`.

### Does it work on AMD or Intel GPUs?

AMD Radeon RX 6000, 7000 and 9000 GPUs are supported and in testing. They are not tested on Ravana's own machine, so reports from testers decide what works. Ravana translates the shaders for AMD's 64-lane waves and works around known AMD driver faults. With the FSR files, `upscaling = "auto"` uses AMD FSR, and AMD Radeon Anti-Lag 2 is on by default.

To test an AMD GPU, run `ravana doctor`, press <kbd>D</kbd> on the launch screen to get FSR, then play with the defaults. On an AMD GPU the doctor also runs a few small shaders: it shows the wave sizes the driver picks and whether translated shaders read lanes and do float math as the console does. If the GPU is lost or the picture is wrong, send the newest log, the output of `ravana doctor`, the GPU model and the AMD Software version. Setting one `RAVANA_AMD_*` switch to `0` at a time, or `RAVANA_HOST_WAVE=32`, shows which change is at fault.

Intel GPUs with the required Direct3D 12 features should work, but are not tested. `ravana doctor` warns on GPUs other than NVIDIA.

### Does it work on Linux?

In testing. The same `ravana.exe` runs through Wine or Proton, with Direct3D 12 on vkd3d-proton. A tester's AMD Radeon RX 6600 XT built all 28,184 pipelines there with the open-source AMD driver. The first reports' crash at the game's start, the garbled console and the files not found by `./` paths are fixed. The game has not been played end to end on Linux yet. See [On Linux](#on-linux).

### Does the game look the same as on the console?

Ravana runs the game's own renderer at Series X or Series S settings. These defaults differ from the console:

- `upscaling = "auto"` uses DLSS on RTX GPUs with the DLSS files, and AMD FSR on AMD GPUs with the FSR files. `game` uses the console's upscaler.
- On a GPU without DXR 1.1, ray tracing is `off` by default: the game's traced shadows are off, and `dark_areas` adds estimated light instead. This is an approximation of the console's lighting: the game lights its world with rays, so some places, such as underwater, can look wrong. `software` gives the console's picture at a lower frame rate. On a GPU with DXR 1.1, the default, `hardware`, gives the game's own lighting.
- Ravana's logo appears on the start screen. [`RAVANA_LOGO=0`](FLAGS.md#the-window-and-the-picture) hides it.

### Why is it a single file?

The runtime DLL is built into `ravana.exe` and written to the cache when the game starts. Apart from your own copy of the BCPack tables, there is nothing else to install.

### Is this legal?

Ravana contains no files, artwork or programs from the game, the console or its platform. To run the supported build, it holds facts about it:

- Its identity: ID, version and program hash
- Its start screen
- Where it keeps some values, and what some of its error codes mean
- Which button does what
- Names or digests of some of its files, screens, shaders, pipelines and icons
- The original bytes at each place Ravana changes, checked before the change

Ravana is not affiliated with any of their makers. You are responsible for using your own legally obtained copy.

## Performance

| Reference laptop | Today | Goal |
|---|---|---|
| Frame rate in the story | About 36 fps in light scenes, a median of about 26 in the city, about 19 in the busiest | A steady 30 fps without frame generation |
| RAM used by the game | About 11 GB, up to 16 GB | 12 GB |
| Pipeline stalls | Every pipeline is built before play | None |

Today's figures are from 97 minutes of play in a two-hour session with 0.9.0-beta3, mostly in the city: Series S profile, DLSS Performance, ray tracing on the hardware, frame rate capped at 60. Menus and loading screens are left out. The game ran at 30 fps or more for 29% of that time, and the session's 1% low was 12.4 fps. These scenes are busier than those of the earlier figures: a median of 5,500 draws a frame, 8,800 in the busiest tenth.

In the busiest scenes the GPU waits on the CPU, not the other way round: on Ravana's threads that apply the game's command lists, and on the game's own threads, which spend part of their time in Ravana's code.

On NVIDIA GPUs, NVIDIA Reflex is on by default, in low latency mode with boost. Boost keeps the GPU's clocks up while the CPU holds the frame back, so the GPU's share of each frame stays short. The game's 30 fps pacing is unchanged. With DLSS Frame Generation, Reflex runs through Streamline. The full panel (<kbd>F2</kbd>) shows the Reflex mode. `set RAVANA_REFLEX=0` turns it off; see [the switches](FLAGS.md#frames-and-pacing).

Frames from frame generation do not count toward the 30 fps goal.

## For developers

### How it works

`ravana.exe` is the launcher. The runtime, `ravana_runtime.dll`, is built into it and runs inside the game's process.

1. **Prepare.** The loader copies the game's executable to the cache. It adds sections for an entry stub, the runtime import and Ravana's icon. It pins the image to its console base address and detaches TLS callbacks. The game's DLLs are prepared the same way.
2. **Start.** The runtime reserves address space below 4 GiB for the game's 32-bit allocations. It installs fault handlers and hooks, maps the images, applies patches and calls the game's entry point.
3. **Bind.** Each import resolves to Ravana's implementation of a console module, a Windows DLL or the game's own DLLs. Any other import gets a stub that logs the call and stops the process.

| Area | Approach |
|---|---|
| CPU | Native execution. AMD-only instructions (CLZERO, MONITORX/MWAITX, RDPRU, SSE4a) are rewritten into native code before the game runs, and emulated where one cannot be. About 90 game functions are hooked after a byte-for-byte check, and four small ones the game runs many times a frame are replaced whole by faster code of Ravana's own. |
| Memory | Game memory sits at the game's own addresses. Console physical pages are slices of Windows sections. Shaders read copies of game memory, refreshed from a write log, with the busiest copies in VRAM. |
| Graphics | Console Direct3D 12 is translated to PC Direct3D 12, with each shader-visible descriptor heap mirrored slot for slot. |
| Shaders | RDNA 2 (GFX10.3) machine code is translated to DXIL. Wave64 programs run as two 32-lane halves that share data through group memory. |
| Pipelines | Worker threads build them. A draw waits up to 500 ms per frame for its pipeline, then is skipped for that frame. Built pipelines go to the Direct3D 12 pipeline library. |
| Storage | Ravana's own DirectStorage on Win32 file reads, with zlib and BCPack decoded on all cores |
| Ray tracing | In `hardware` mode, the console's BVH builds become DXR builds. |
| Upscaling | Ravana switches the game to its FidelityFX upscaling path and runs DLSS (through Streamline) or FSR in its place. NIS sharpening is built in. |
| Input | GameInput as one merged controller: XInput pads plus Raw Input keyboard and mouse |
| Audio | The console's audio co-processor, XMA2, Opus and DSP |
| Guards | Two write guards protect the game folder. A network guard allows loopback only. |

### Repository layout

| Path | Role |
|---|---|
| `apps/ravana` | `ravana.exe`: launch screen and commands |
| `apps/ravana-bench` | Local measurements and translator tools |
| `crates/ravana-runtime` | `ravana_runtime.dll`: start-up, import binding, hooks, patches |
| `crates/ravana-platform` | Console system services: kernel, memory, files, DirectStorage, saves, window, audio, network guard |
| `crates/ravana-graphics` | Console Direct3D 12 on PC Direct3D 12: memory copies, descriptors, pipelines, ray tracing, presentation, overlay, upscalers |
| `crates/ravana-programs` | Shader translator, GFX10.3 to DXIL |
| `crates/ravana-watch` | Write tracking for game memory |
| `crates/ravana-input` | Controller, keyboard and mouse input, `[controls]` |
| `crates/ravana-prompts` | Keyboard and mouse button prompts |
| `crates/ravana-audio` | Audio co-processor, XMA2, Opus, DSP |
| `crates/ravana-formats` | GPU texture tiling and formats, BCPack |
| `crates/ravana-loader` | Prepares the game's executable and DLLs |
| `crates/ravana-pe` | Read-only PE32+ parsing |
| `crates/ravana-sys` | Windows wrappers: CPU, memory, files, displays, power, HTTPS, signatures, NVAPI, NVML |
| `crates/ravana-d3d` | DXGI and Direct3D 12 wrappers, capability checks |
| `crates/ravana-core` | Settings, switches, write guard, logging, console panels |
| `crates/ravana-title` | Facts about the supported build: identity, patch sites, hooks, game settings |
| `xtask` | Repository checks, CI, single-file build, git hooks |

### Building

Install the tools once:

```cmd
winget install Git.Git
winget install Rustlang.Rustup
winget install Microsoft.VisualStudio.2022.BuildTools --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended --passive"
```

Then download **Source code (zip)** from the [latest release](https://github.com/iamsandakelum/ravana/releases/latest) and unpack it. In a new Command Prompt, in the unpacked folder, build it:

```cmd
cargo xtask dist
```

The result is `target\dist\ravana.exe`, a single file with the runtime built in. It contains no BCPack tables: import your own copy before the first start, as [The BCPack tables](#3-the-bcpack-tables) says.

- `rust-toolchain.toml` pins Rust 1.100.1. Rustup installs it on the first build.
- The build compiles three HLSL shaders with the Windows SDK's `dxc.exe`, which the C++ build tools install.
- Builds target `x86-64-v3`, so the result needs a CPU with AVX2.

For development, work in a clone of the main branch:

```cmd
git clone https://github.com/iamsandakelum/ravana
cd ravana

rem ravana.exe and ravana_runtime.dll, which must stay side by side
cargo build --release

rem Every check
cargo xtask ci
```

`cargo xtask ci` stops at the first failure. It runs the repository policy, comment, stale-code and switch checks. Then it runs `cargo fmt --check`, `cargo clippy`, `cargo test` and `cargo doc`, with warnings as errors, and `cargo deny check` if it is installed.

A profile-guided release is optimised with counts taken in play. It needs the toolchain's LLVM tools once:

```cmd
rustup component add llvm-tools

rem 1. A build that counts the paths its code runs; its version says instrumented, never release it
cargo xtask dist --pgo-generate

rem 2. Play with target\x86_64-pc-windows-msvc\dist\ravana.exe, then merge the counts
cargo xtask pgo-merge

rem 3. The release, optimised with the merged profile
cargo xtask dist --pgo-use %LOCALAPPDATA%\Ravana\pgo\ravana.profdata
```

- The instrumented build writes its counts to the `pgo` folder of Ravana's home every minute and when Ravana ends the game.
- `pgo-merge` takes `--from FOLDER` and `--to FILE`. It refuses to write a profile into the repository.
- Both profile-guided builds land in `target\x86_64-pc-windows-msvc\dist`.

### Tests

- The workspace has over 3,400 unit tests.
- Tests that validate translated shaders need `dxil.dll` from the Windows SDK.
- GPU tests run on WARP, and on the GPU when one is present.
- Tests that read game files run only when `RAVANA_GAME_DIR` names a dump.
- `ravana census [--list]` lists what the game imports.
- `ravana shaders` translates every shader into Ravana's cache. `--show NAME` prints the code of matching shaders, and `--check` also builds each one on this GPU.
- `ravana-bench layer GAME_DIR --translator COMMAND` gives every shader, translated as for Linux, to vkd3d-proton's own translator built as a program of its own, one at a time with a time limit, and names those it fails, crashes on or takes too long on. `--validator COMMAND` also checks its output.

### Contributing

- Run `cargo xtask ci` before you send a change.
- Give every item a doc comment, and keep comments out of function bodies.
- Workspace lints deny missing docs, `unwrap`, `expect` and `panic`.
- Add a FLAGS.md row for every new switch.
- Never add game files, the game's name or personal paths. `cargo xtask policy` refuses binaries, game data and personal paths.

## Forking

> [!CAUTION]
> **A fork of Ravana must keep the game anonymous and credit the original work at the top of its README.**

Ravana is free software, and forks are welcome. Every fork follows these rules:

1. **Keep the game anonymous.** Never name the game, its series, its publisher or its studio. Never use their logos, characters, places or other marks in code, commits, issues, releases, screenshots or documentation. Call it "the game" or "a supported game". Never add the game's files, assets or data taken from it.
2. **Credit the original work.** Put this notice at the very top of the fork's README and keep it there:

   ```markdown
   > [!NOTE]
   > This project is a fork of [Ravana](https://github.com/iamsandakelum/ravana),
   > the original work of Sandakelum Senevirathna.
   ```

3. **Say it is a fork.** Never present the fork as Ravana itself, or as made, reviewed or endorsed by Ravana's creator.
4. **Keep the licence.** The fork stays under GPL-3.0-or-later, with `LICENSE` and `NOTICE` unchanged, and its source stays open.

A fork is its own project, run by its owner alone. Ravana's creator does not review, control, host or endorse any fork, and takes no responsibility for what one contains or says. A fork that breaks these rules does so on its owner's responsibility and is not part of Ravana.

**For rights holders.** This repository contains no files, assets or keys from the game or its platform, and it does not name the game. It holds only the facts about the supported build listed in the [FAQ](#is-this-legal). Ravana does not ship or download Microsoft's BCPack decoder tables. Each user supplies their own copy. A concern about a fork is for that fork's owner, or for GitHub about that fork's repository.

## Legal

Ravana's code contains no files, assets or programs from the game, the console or its platform. It holds only the facts about the supported build listed in the [FAQ](#is-this-legal). Ravana is not affiliated with or endorsed by the game's publisher, Microsoft, NVIDIA or AMD. It decrypts nothing and holds no keys. It runs only a copy of the game you already have, and names neither the game nor its makers. Forks are not covered by this section (see [Forking](#forking)).

Optional downloads come from their makers under their own licences, which are saved beside the files. Microsoft's BCPack decoder tables are not part of Ravana. Ravana does not ship or download them, and each user supplies their own copy.

**Use at your own risk.** Ravana is a compatibility layer, written from scratch, that lets software built for one machine run on another. It is not a key. The facts it holds about the supported build are there only so it can do that job. It ships, unlocks and obtains no game, so it cannot run anything you do not already have. What you run with it, and whether you may, is your decision and your responsibility. Ravana comes with no warranty of any kind, and its authors accept no liability for how anyone uses it, as sections 15 and 16 of the [licence](LICENSE) set out. Nothing in this README is legal advice.

Third-party code:

- The GPU tiling tables in `crates/ravana-formats` come from AMD's open-source address library, under the MIT licence. Its notice is kept in those files.
- The sharpening pass in `crates/ravana-graphics/src/upscale/nis` is NVIDIA's NIS SDK 1.0.3 shader and header, unchanged, under the MIT licence. NVIDIA's notice is in `LICENSE.txt` beside them and in each file.
- The XMA2 audio decoder in `crates/ravana-audio` reads frames as FFmpeg's WMA Pro decoder does and holds its code books. They are under the LGPL 2.1 or later, used here under the GPL as that licence allows. `NOTICE` names their authors.

## License

[GPL-3.0-or-later](LICENSE).
