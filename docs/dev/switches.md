# Environment variables for developers

Players set Ravana up through `ravana.toml` and the few variables the README names. The variables
here are the rest: the ones the launcher hands the game's process, the ones a build reads, and the
ones that exist for tests and diagnostics. `cargo xtask ci` checks that every `RAVANA_*` name the
code reads is named in the README or under `docs/`, and that every name written there is read.

## Set by the launcher for the game's process

| Variable | What it carries |
|---|---|
| `RAVANA_BUILD` | the hash of the game's executable, which names the build to the runtime |
| `RAVANA_GAME_FROM` | where the game folder came from, for the runtime's log |
| `RAVANA_PANEL_PIPE` | the handle of the pipe the runtime relays its records to the launcher's live panel on |
| `RAVANA_WARM` | asks the game's process to build pipelines instead of playing: the request the warm-up sends |
| `RAVANA_WARM_PACK` | the shader pack the warm-up shares with the processes it starts |
| `RAVANA_WARM_DERIVED` | the derived pipelines the warm-up shares with the processes it starts |

## While the fresh runtime is written

| Variable | What it does |
|---|---|
| `RAVANA_RUNTIME=fresh` | makes `ravana run` and `ravana warm` prepare the game for the fresh runtime (`ravana_runtime.dll`, its own image folder) and start it on that. Without it the game runs on the runtime it has run on so far. The variable goes when the fresh runtime takes over |

## Read when Ravana is built

| Variable | What it carries |
|---|---|
| `RAVANA_EMBED_RUNTIME` | set by `cargo xtask dist`: the runtime library to build into `ravana.exe` |
| `RAVANA_EMBED_FRESH_RUNTIME` | set by `cargo xtask dist`: the fresh runtime library to build into `ravana.exe` |
| `RAVANA_RUNTIME_PATH` | set by `apps/ravana/build.rs`: the runtime library `ravana.exe` embeds |
| `RAVANA_FRESH_RUNTIME_PATH` | set by `apps/ravana/build.rs`: the fresh runtime library `ravana.exe` embeds |

## Input

| Variable | What it does |
|---|---|
| `RAVANA_PROMPTS` | pins the key prompts to the keyboard or to a pad, as `prompts` in `[controls]` does |
| `RAVANA_KEEP_ACCESSIBILITY=1` | leaves Windows' Sticky Keys and other accessibility shortcuts as they are while the game runs |
| `RAVANA_NO_CAPTURE=1` | never takes the mouse pointer for the game |

## Tests and diagnostics

| Variable | What it does |
|---|---|
| `RAVANA_ABC_OUT` | a path the tiling tests write the address-library tables they derive to |
| `RAVANA_DXIL` | the `dxil.dll` the shader tests validate and sign programs with; without it they take the newest Windows SDK's, else the one the search path finds. When none loads, `ravana-shader`'s tests skip the check and `ravana-programs`' fail |
| `RAVANA_ICON_MOVIE` | the game's prompt movie, for the test that splices key caps into it |
| `RAVANA_PREVIEW` | a file the prompt art is drawn into, to look at the key caps without the game |
