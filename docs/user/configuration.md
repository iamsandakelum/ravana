# Configuration

Ravana needs to know two things: where your game dump is, and where it may keep
its own files. Everything else has a default that is right for most PCs. You can
set things in three places, and when the same thing is set in more than one,
the first in this list wins:

1. a flag on the command line, such as `--game-dir`;
2. an environment variable, such as `RAVANA_GAME_DIR`;
3. the settings file, `ravana.toml`.

## The settings file

`ravana.toml` is optional. Ravana reads the first of these that exists:

- the file named by `--config <file>`;
- the file named by the `RAVANA_CONFIG` environment variable;
- `ravana.toml` in the folder you run `ravana.exe` from;
- `ravana.toml` beside `ravana.exe`;
- `ravana.toml` in Ravana's home, `%LOCALAPPDATA%\Ravana`.

A file named with `--config` or `RAVANA_CONFIG` that does not exist is an
error, not a silent fallback, so a typo does not quietly run with other
settings.

A complete file looks like this:

```toml
[paths]
game_dir = 'D:\Games\MyDump'    # your dump; Ravana never writes here
home = 'E:\RavanaData'          # optional: where Ravana keeps its own files

[game]
console = "series-x"            # or "series-s"
output = "auto"                 # or "2160p", "1440p", "1080p"
```

A `[controls]` table holds your key bindings; the README's
[Controls](../../README.md#controls) section describes it. Changes to it apply
while the game runs.

Use single quotes around Windows paths. In TOML, double-quoted strings treat
`\` as an escape character, and `"D:\Games"` will not parse.

Unknown keys are errors. A misspelt setting is reported when Ravana starts
instead of being ignored.

## Settings

| Setting | Flag | Environment | File | Default |
|---|---|---|---|---|
| Game folder | `--game-dir <folder>` | `RAVANA_GAME_DIR` | `[paths] game_dir` | the folder `ravana.exe` is in, or the current folder, when it holds the game |
| Ravana's home | `--home <folder>` | `RAVANA_HOME` | `[paths] home` | `%LOCALAPPDATA%\Ravana` |
| Settings file | `--config <file>` | `RAVANA_CONFIG` | | the first `ravana.toml` found, as above |
| Console | `--console <name>` | `RAVANA_CONSOLE` | `[game] console` | `series-x` |
| Output size | | `RAVANA_OUTPUT` | `[game] output` | `auto` |
| Windowed start | | `RAVANA_WINDOWED=1` | | full screen |
| Wait for refresh | | `RAVANA_PRESENT=vsync` | | automatic |
| Saves folder | | `RAVANA_SAVES` | | `<home>\data\saves` |
| Start-screen logo | | `RAVANA_LOGO=0` leaves it out | | shown |
| Keys | | | `[controls]` | the series' PC keys |

### Game folder

The folder that holds the game's executable and its archives, as you dumped it.
The simplest setup is to put `ravana.exe` in it and double-click it. Ravana
looks in this order, and takes the first that applies:

1. `--game-dir`, then `RAVANA_GAME_DIR`;
2. the folder `ravana.exe` is in;
3. the current folder;
4. `[paths] game_dir` in `ravana.toml`.

Places 2 and 3 count only when they hold the game: its `MicrosoftGame.Config`
and the program it names. A folder you name in 1 or 4 that does not hold the
game is an error, never passed over. `ravana paths`, `ravana doctor` and the
run's banner say where the folder came from.

Ravana only ever reads it. It prepares a copy of the executable in its own cache
and runs that, and the game itself cannot write to this folder either: its
writes go to Ravana's home.

### Ravana's home

Everything Ravana writes lives here: the prepared copy of the game's program,
the shader and pipeline caches, your saves, and the logs. The default,
`%LOCALAPPDATA%\Ravana`, is right unless that drive is short of space. The cache
can grow to several gigabytes. Ravana refuses a home inside the game folder.

`ravana paths` prints where everything is:

```text
.\ravana.exe paths
```

### Console

The game has a render profile for each console. `series-x` gives you the Series X
picture: its resolution, its effects, its upscaler. `series-s` is the smaller
profile, useful on a weaker GPU. Pick the one closest to what your PC can hold
at 30 fps.

### Output size

The size the game draws its final picture at. The game was made for a 4K
television, and its menus and on-screen text are laid out for 2160p.

| Value | What you get |
|---|---|
| `auto` | the largest of the three that fits your display: 2160p on a 4K display, 1440p on a 1440p or 2560×1600 one, 1080p below that |
| `2160p` | the console's 4K output, scaled to your display |
| `1440p` | a 2560×1440 output |
| `1080p` | a 1920×1080 output |

On a 2560×1600 laptop panel, `auto` picks `1440p` and the picture is drawn
pixel for pixel, with thin black bars above and below. It measured as fast as
`2160p`.

The setting applies to the Series X profile. With `series-s` the game uses the
Series S's own 1920×1080 output. On a build of the game Ravana does not
recognise, the game keeps its own 3840×2160, because the change that sets the
output is specific to the known build.

### Window

The game opens full screen and borderless on its display. Frames go to the
display directly, without the desktop composing them, which is the fastest path
on laptops with a MUX switch. `RAVANA_WINDOWED=1` opens it in a window sized
to fit the screen instead. **Alt+Enter** switches between the two at any time.

### Frame pacing

You should not need to change this. When your display's refresh rate is a whole
multiple of the game's frame rate, such as 60, 120 or 240 Hz for a 30 fps
game, every frame is held for the same number of refreshes and the motion is
even. When it is not, and your display supports variable refresh (G-Sync or
FreeSync), frames go out as soon as they are ready. `RAVANA_PRESENT=vsync`
forces the first behaviour everywhere.

### Saves

Your saves live under Ravana's home, in `data\saves`. Each update is all or
nothing: the new file is written aside, the previous one is kept as a backup,
and one rename puts the new one in place, so a crash during a save cannot leave
you with a broken file. `RAVANA_SAVES` points a run at another folder, which is
handy for keeping a test playthrough apart from your real one.

## Logs

Each run writes one log to `<home>\logs\game-<time>.log`. If something goes
wrong, that file is what to look at and what to send. `RAVANA_LOG` changes how
much is written, using the usual filter syntax:

```text
set RAVANA_LOG=info,d3d12=debug
```

More detail costs a little speed, so leave it unset for normal play. The
developer documentation lists the targets and the diagnostic switches.

The folder looks after itself. Before each run it keeps the ten newest game
logs and at most 4 GB of files, frame captures included, and deletes the
rest. A log stops growing at 512 MB, and a line the game repeats over and
over is held back to a few a second; the next one that gets through says how
many were left out (`left_out=`).
