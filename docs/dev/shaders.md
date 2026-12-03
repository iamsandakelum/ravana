# Shaders and pipelines

The game's shaders are machine code for the console's RDNA2 GPU. Ravana
translates that machine code into DXIL, the program format Direct3D 12 takes on
the PC, and builds PC pipelines from the result. Everything here is in
`crates/ravana-shader` (decoding and translation) and
`crates/ravana-gpu/src/pipeline` (pipelines, caches and the build threads).

There is no compiler in the loop. Ravana builds each DXIL module in memory,
writes the LLVM bitcode itself, and wraps it in a container under the hash the
Direct3D runtime checks. Microsoft's DXIL validator is used only during
development, when a Windows SDK provides it (`crates/ravana-d3d/src/validate.rs`).
A player's PC never needs it.

## Where the programs come from

The game ships three kinds of shader data, all read from its own archives:

| What | Format | Read by |
|---|---|---|
| shader archives | databases inside the game's packages; each record holds one deflate-packed shader container | `archive.rs` |
| shader containers | DXBC-style containers whose bitcode was stripped, keeping the console compiler's *native* program for each stage | `container.rs`, `native.rs` |
| the pipeline pack | every pipeline the console's driver built for the game, serialized the way the device's `Deserialize*PipelineStateX` methods take them back | `pack.rs` |

The native program is the only executable form left, so it is what Ravana
translates. The containers are named by the digest in their `HASH` part, and a
pipeline names its stages' containers by that digest.

## From RDNA2 to DXIL

```mermaid
flowchart LR
    C[container stage] --> D[decode RDNA2<br/>isa/]
    D --> B[basic blocks<br/>translate/cfg.rs]
    B --> S[SSA values<br/>translate/ssa.rs]
    S --> L[lower each instruction<br/>scalar, vector, memory, image...]
    L --> M[DXIL module<br/>dxil/module.rs]
    M --> W[bitcode + container + hash<br/>dxil/write.rs, dxil/container.rs]
```

The interesting decisions are in how the console's execution model maps onto
the PC's.

### Control flow is kept

An RDNA2 wave branches only on scalar registers (`SCC`, `VCC`, `EXEC`, or a
scalar compare), which every lane of the wave holds alike. So Ravana keeps the
program's own control flow: every PC lane follows the same path the console
wave would. Divergence lives in the execution mask, `EXEC`, which only decides
which lanes' vector registers an instruction writes. There is no
structurisation pass and no per-lane rewrite of the control flow graph.

Lane masks such as `EXEC` and the results of vector compares are 64-bit values
in a console wave of 64, a register pair, and 32-bit in a wave of 32, one
register. On the PC a compare's mask is assembled with a wave ballot, so code
that reads the mask as a number (counts, first-lane searches) sees the same
bits the console would.

### Waves of 64 on a GPU of 32

Most of the game's programs were compiled for waves of 64 lanes. NVIDIA GPUs run
waves of 32. There are two ways to run a console wave of 64:

- **Folded.** One PC wave of 32 carries the whole console wave, each PC lane
  holding console lanes `l` and `l + 32` as two halves. Cross-lane operations
  are exact, because both halves of every lane are in the same PC wave.
- **Split.** Two PC waves of 32 each run one half. This is only correct when
  nothing ties the halves together: no lane reads the other half, no mask is
  read as a number, and no lane meets data-share memory another half's lane used
  since a barrier. `translate/split.rs` proves that per program, and falls back
  to folding when it cannot.

A folded wave of 64 whose second half starts no lane, as in most pixel and
vertex programs, keeps zero in the high word of every mask it computes. Where
a loop starts the translation cannot see that by itself, so
`translate/zeros.rs` finds the scalar registers that are zero on every path
into each block, and the translation writes those zeros where the block
starts. The analysis follows the program's wave size: in a wave of 32 a
compare writes one register and leaves the next one alone. That next register
often holds a saved `EXEC`, so a zero written there would turn every lane off
once the program puts it back.

### Memory

Every global or buffer access goes through Ravana's page directory: the
translated program looks up the 64 KiB page of the game address, finds the
memory window and offset that hold it, and reads or writes there
(`translate/memory.rs`). Addresses stored inside data work unchanged.

### Loops end

Some of the game's loops wait for data another pass writes: a ray walking a
structure the console builds while it plays, a counter a later dispatch fills.
On the console that data is always there in time. On the PC, if it is not, the
loop spins until Windows resets the card. So every translated program counts
each wave's jumps back into a loop and ends the wave once it has made too many
(`translate/mod.rs`):

| Stage | Rounds | Then |
|---|---|---|
| pixel | 2,048 | the pixel is discarded |
| vertex, geometry, mesh | 4,096 | the wave ends |
| compute | 16,384 | the wave ends |

Real work never comes near these counts, so a correct frame is unchanged; a
frame missing its data shows one wrong patch instead of hanging the GPU.

### Colours stay finite

A colour a pixel program writes to a float target, and a float an image store
writes, is 0 where it is a NaN or an infinity, and a colour is held within
±65,024, the largest a 16-bit float target keeps without rounding up to
infinity. One such value reaching the game's bloom, blur or temporal upscaler
spreads into black that stays in its history. The console never produces them
from correct data, but on the PC a pass whose input is missing can, so the
translation stops them where they are written (`colour_bits`, `finite_bits` in
`translate/mod.rs`).

### Rays without structures

The console's ray-tracing structure builder is off by default, so the game's
structures are never built. The node test (`translate/bvh.rs`) then misses
every node without reading memory: a box node enters no child and any other
answers the triangle miss, so every walk ends at its first node. With
`RAVANA_RT_BUILDER=1` the builder runs and the node test is the full one; the
cache is kept apart for each (`ravana_shader::fingerprint`).

### The other pieces

| Module | Handles |
|---|---|
| `scalar.rs`, `vector.rs` | the scalar and vector units' arithmetic and logic |
| `half.rs`, `double.rs`, `sdwa.rs` | 16-bit and mixed precision, 64-bit floats with their rounding mode, sub-dword operand selection |
| `lanes.rs`, `reduce.rs`, `relative.rs` | DPP and cross-lane moves, the compiler's wave reductions, registers indexed at run time |
| `image.rs`, `typed.rs`, `bytes.rs` | sampling, image loads and stores, typed buffer formats, byte and short accesses |
| `places.rs` | where lanes put values in the data share (LDS) |
| `vertex.rs`, `geometry.rs`, `mesh.rs`, `rect.rs`, `export.rs` | the vertex, geometry and mesh stages, the console's rectangle lists, and their exports |
| `pixel.rs` | pixel inputs, interpolation, exports, and primitive-ordered sections as rasterizer-ordered views |
| `bvh.rs` | the ray-tracing node test (`image_bvh_intersect_ray`), in software |

## One root signature

The console passes a stage its root arguments in user-data registers. On the
PC every graphics pipeline shares one root signature, and every compute pipeline
another (`pipeline/root.rs`). Each stage gets one root constant buffer at `b0`,
which holds that stage's 256-byte *context*; resources and samplers are indexed
straight from the descriptor heaps (Shader Model 6.6).

The context is 64 dwords (`pipeline/recipe.rs`):

| Dwords | Contents |
|---|---|
| 0-31 | user data: what the console's driver would load into the program's user registers |
| 32 | the page directory's heap index |
| 34-35 | the program's code address |
| 36 and up | heap indices of samplers the program builds from constants |

A *recipe*, made once per program, says where each root parameter lands, and
fills the context at every draw or dispatch from the list's root arguments.
Parameters past the stage's user-data registers are spilled by the console's
driver to a table in title memory; the recipe fills that table too.

Sharing one root signature means the driver never has to rebuild a pipeline
because two programs declared their roots differently, and switching pipelines
never resets root arguments.

## Pipelines

The game creates about 71,000 pipeline objects in a session and draws with a few
thousand of them. A cold build in the driver can take from milliseconds to
several seconds, and a draw that has to wait for one is a visible hitch. The
strategy is to build early, build only what is used, and never build the same
thing twice.

```mermaid
flowchart TD
    G[game creates a pipeline] --> K[one Ravana pipeline per key<br/>pipeline/make.rs]
    K --> Q{drawn before?}
    Q -- "yes (pipeline/history.rs)" --> BG[background workers<br/>efficiency cores, below normal]
    Q -- "first draw waits" --> FG[urgent worker<br/>normal priority]
    BG --> L{in the pipeline library?}
    FG --> L
    L -- yes --> R[loaded at once]
    L -- no --> D[driver build]
    D -- "took 100 ms or more" --> S[saved to the library]
```

- **One per key.** However often the game creates the same pipeline, and through
  whichever call, Ravana keeps one (`make.rs`). Each stage's program is translated
  once and shared by every pipeline that uses it (`program.rs`).
- **Workers, never the game's threads.** Background workers run on the efficiency
  cores below normal priority and build what earlier runs drew with, waited-for
  ones first. One more worker, at normal priority, builds only what a draw is
  waiting for (`workers.rs`). Background building pauses when it would leave too
  little free memory or commit for the game.
- **Ahead of play.** `ravana warm` builds the pipelines earlier play drew with,
  most-used first, before the game starts. It runs in processes started as the
  prepared game image, so the driver files what it builds under the game's own
  program, where the game's later requests will find it (`warm.rs`).
- **Kept across runs.** Builds that took the driver 100 ms or more are kept in a
  Direct3D 12 pipeline library on disk (`stored.rs`). Each is named by a hash of
  everything the PC pipeline is made of: its programs' code, the root signature
  and the fixed-function state. The library is a series of numbered files: the
  newest is mapped read-only at start, and a save writes the next number, so a
  file a running game has mapped is never replaced under it. The driver refuses
  a library from another card or driver, so a stale one is never used.

## Caches

| Cache | Location | Keyed by |
|---|---|---|
| translated programs | `cache\shaders\00` … `ff\` | the container digest and stage, filed by the digest's first byte |
| translator mark | `cache\translator.txt` | the translator the programs and pipelines were made by |
| pipeline library | `cache\pipelines\library\` | a hash of the PC pipeline's content |
| warm records | `cache\pipelines\warm-done.txt`, `warm-bad.txt` | lines of the warm's fingerprint and a pipeline record |
| play history | `data\play-history\early-pipelines.txt`, `used.txt`, `derived-*.bin` | which pipelines earlier runs waited for, drew with and derived; kept beside the saves, so clearing the caches keeps it |
| slow builds | `cache\pipelines\slow-pipelines.txt` | a pipeline's key and how many milliseconds the driver took, for builds of a second or more |

The translator fingerprint is a hash of the translator's own source code, taken
at build time (`crates/ravana-shader/build.rs`). `translator.txt` names the one
the cache was made by; when `ravana run` or `ravana warm` finds another, it
deletes the translated programs and everything built from them (the pipeline
library and the warm records) and keeps the play history, so the next warm
rebuilds exactly what play needs. Refusals are cached too: a program the
translator does not take is not retried every run.

`ravana warm`, and a `ravana run` started from a console, first translate every
program the game ships on every core (`apps/ravana/src/shaders.rs`
`keep_all`), writing `shaders\all-kept.txt` once all are kept, then build the
pipelines play waited for (`early-pipelines.txt`); `ravana warm` alone also
builds those it drew with. The game builds the rest while it plays. Builds the
driver took a second or more for are written down (`slow-pipelines.txt`), and
the next warm starts them first, each in a process of its own, so the last
minutes of a warm are not one process working through several of them.

> [!TIP]
> Deleting `cache\shaders` is always safe; programs are translated again as they
> are used. Deleting `cache\pipelines` is safe as well, but the next runs will
> build pipelines in the driver again, and the first of them will hitch.

## Checking the translator

`ravana shaders` reads every program the game ships and decodes its machine
code, without writing anything. With `--check` it also builds a pipeline of every
translated program on this PC's graphics card. That uses every core and several
gigabytes of memory, so run it on a machine you are not using for anything else.

`ravana shaders --show <text>` prints the machine code of the programs whose name
contains the text, or whose digest (as the logs name programs) starts with it.
It also translates each one and says where the PC program's size went: the PC
instructions each console opcode emitted, the costliest first, counted before
the module is folded (casts between integer and float registers, which cost
the card nothing, included). Pair it with `RAVANA_GPU_TIMES=1`, whose log names
the programs the card's time goes to, to see why a pass is slow.

All 26,084 programs in the supported build translate and validate.

### The program form over the whole game

`ravana-bench` measures `ravana-programs` and reads the game's shaders through
it, without writing anything:

| Command | What it does |
|---|---|
| `corpus <game folder> [reference cache]` | Reads each unique container of the shader archive once, decodes every program and builds its program form: blocks, values written once, scalars parked in VGPR lanes taken back to scalar moves. Makes the forms of every wave64 compute program, the lane form of every program, its resource trace and its stage I/O, and the console signatures of the program each container is translated from. Where the front end takes that program, lowers it for an NVIDIA card's float forms, passes the PC program through the validator and translates the same container with the old translator for its size. Then reads the console's ray-tracing structure builder, `XboxBvhBuilder.dll` in the game folder, the same way and replaces its user-table loads. Prints programs by stage and wave width, instructions by encoding, refusals by reason, forms, lane forms with the size of their stores, traces, stage I/O, console signatures, user tables, the containers the front end takes or turns away and why, the programs lowered and the refusals by reason, the validator's verdicts (mesh programs it refuses only for outputs past its 32 KiB, which the drivers take, counted apart), the lowered programs' sizes by stage beside the old translator's (median, 90th and 99th percentiles, largest), the sizes of the programs a reference build's shader cache holds when its folder is named, and the time taken |
| `guards` | Makes the lane form of three made-up programs in a wave of 64, 201 times each: 512 vector instructions under no mask, eight compares into `EXEC` each followed by one instruction, and the same with runs of 64. Prints the median of each, what an instruction costs in the unmasked program, and what one costs past the first of each masked run |
| `fuzz <game folder>` | Damages the first 10,000 unique containers: four copies of each with bytes changed, zeroed or cut off, and four copies of each program's code with words replaced, bits flipped, cut short or run on, sometimes with the wave width or VGPR count changed. Every copy must take the program form or be turned away with a reason; one that takes it also has its user-table loads replaced, its forms made, its lane form made or turned away with a reason, its resources traced with that lane form and without one, and its stage I/O raised. Each program of a damaged container is also prepared whole, as translation does |

Run `corpus` and `fuzz` with the `checked` profile, a release build that checks
integer overflow and unwinds from a panic, so every panic is counted. The release
profile aborts at the first one. Time `guards` with the release profile.

```powershell
cargo run --profile checked -p ravana-bench -- corpus "<game folder>"
cargo run --profile checked -p ravana-bench -- fuzz "<game folder>"
cargo run --release -p ravana-bench -- guards
```

On the supported build all 26,084 programs take the program form and the lane
form, none refused and none panicking. The lowering so far takes compute
programs of the scalar and vector ALU and raw buffer accesses through root
views: 5 of the archive's programs, all of which the validator passes, at 0.85
of the old translator's size for the same containers. Each of the others is
refused with its reason, the commonest a stage the lowering does not take yet
(23,012), then typed and scalar buffer loads, images, LDS and lane reads. The
whole run takes about a minute on the reference laptop.

The fuzz turns away 17,847 of its 44,130 damaged programs, each with a reason,
makes 69,374 forms, 26,283 lane forms, 49,753 traces and 25,396 stage I/Os
from the rest, and panics on none.

The front end judges the program each container is translated from: the first
vertex, pixel, compute or mesh program its part lists. `prepare.rs` runs the
steps for one program in translation's order: the program form of the patched
code, the user-table loads replaced, the lane form, the trace, then the stage
I/O. A trace still runs without a lane form, refusing descriptors chosen in
each lane and leaving waterfalls unproven. When more than one step fails, the
trace's error is the one reported, then the stage I/O's, then the lane form's.
The front end takes 25,694 of the 25,889 containers. The other 195 hold only
the export and geometry programs of a geometry pipeline, which translation
turns away.

A program that needs its waves of 64 run as two PC waves needs a body every
lane walks, for the barriers of its exchanges and data-share accesses. The
front end makes two forms of it for that (`front/forms.rs`):

- **Without early-outs.** A branch that ends the program when no lane is
  left is dropped. The lanes that would have left walk on with `EXEC` clear,
  which masks every vector effect as it would on the console.
- **Without skips.** A branch jumping over a region no lane runs is dropped
  too, when nothing after the join can tell the region ran and no loop in it
  would go round for ever with no lane left. The deep variant compares values
  through scalar copies and passes over joins nothing reads.

Each form is rebuilt from the program's blocks and renamed from scratch. Of the
1,151 wave64 compute programs, 756 have a form without early-outs and 916 one
without skips. Six skips stay because a loop behind them would not end. Making
every form of all of them takes 4.9 seconds on one core.

The structure builder's 52 compute programs read their root parameters from a
table in memory: user-data dwords 0 and 1 hold its address. `front/user_table.rs`
replaces each load from that table with the parameters the layout puts there,
as if they had arrived in SGPRs 16 to 105, and drops the address arithmetic
nothing else reads. On the supported build 120 loads are replaced and every
dword they read lands on a declared parameter.

### One lane's view

On the console a branch is taken by the whole wave, and `EXEC` says which lanes
still run. The lane form (`lanes/form.rs`) sees the program from one lane. For
every block it gives the condition under which a lane gets there; for every
vector instruction, the guard a lane runs it under, or none when getting to the
block already means the lane runs; for every branch, the condition the lane
takes it on; and for every mask a loop carries round, what the mask is on each
way in. A loop that can be entered at two places is refused.

The conditions are reduced ordered decision diagrams in `lanes/bdd.rs`, over
atoms for what a lane cannot know ahead: a compare's result in that lane, a
value the whole wave shares, a mask a loop carries, the other lanes of a quad,
or a constant mask. Masks the compiler builds with moves, saves of `EXEC` and
logic on scalar pairs are followed exactly; anything else is an atom of its
own. A carried mask that is the same on every way a lane can come in counts as a
constant. When a later pass finds a way in where it is not, the form is made
again with that mask left open.

Vector instructions in a row under one `EXEC` share one guard, worked out once
for the run. On the reference laptop an instruction past the first of each run
costs 0.013 µs of lane form, as one in a program with no mask does: eight masks
with runs of 64 take 14.1 µs, with runs of 1 7.8 µs, and 512 instructions under
no mask 6.8 µs.

A store holds at most 2,097,152 nodes. On the supported build the largest lane
form needs 1,230,784. All of them together make 499 million nodes and 2.3
million atoms in 885 seconds of processor time, about 34 ms a program. The
shader cache keeps what comes out, so a program pays this once, the first
time Ravana meets it.

### Where resources come from

A console program reaches its memory through raw addresses: a table's address
in user SGPRs, descriptors loaded from it with `s_load_dwordx8`, buffer
descriptors built around a 64-bit address. The resource trace (`trace/`)
follows each one back to where it starts, so translation can bind it.

Every scalar load or store and every global access gets an address: a base, a
byte offset, and at most one value computed at run time. The base is one of:

- a root parameter of the layout: a table, a root descriptor or a heap;
- the program's own code, for constant tables the compiler put after it and
  reads through `s_getpc_b64`, including two tables joined by control flow and
  an index taken from the first lane;
- title memory, for an address in a compute program that comes from no root
  parameter, read where the instruction points when it runs.

Every descriptor an image, buffer or scalar buffer instruction reads gets the
source of its words:

| Source | Words from |
|---|---|
| `Constant` | moves of constants, such as an immediate sampler built with `s_movk_i32` and `s_bfm_b32` |
| `Loaded` | one `s_load_*`, from a given dword |
| `Built` | a buffer descriptor made around an address, with constant bits in dword 1 and constant dwords 2 and 3 |
| `Join` | one source for each edge into a block |
| `Select` | `s_cselect` or `s_cmov` pairs on one SCC value |
| `Fetched` | `global_load_dword*` in each lane |
| `Lanes` | `v_cndmask_b32` in each lane, by a lane mask |
| `LaneJoin` | one source for each edge a lane takes into a block, none for an edge no lane takes |

The trace follows copies through VGPR lanes, selects and moves to the words'
origins. A buffer descriptor made raw for byte accesses, its stride cleared
and its bounds widened, counts as the one it was loaded as. Any other word
changed after loading is refused.

**Waterfalls.** When each lane holds a descriptor of its own, the console's
compiler loops: it reads the first waiting lane's words with
`v_readfirstlane_b32`, compares them with every lane's, runs the access in the
lanes that match and goes round for the rest. With the lane form, the trace
proves that a loop has exactly that shape. The compares must pick exactly the
lanes whose words match, and the retry must keep exactly the lanes still
waiting. A proven loop runs once on the PC, each lane with its own descriptor.
Heap loads at an offset read from the first lane are proven the same way where
they hold, and left alone where they do not.

**Views.** A descriptor loaded from a table at an index taken from a root
constant, shifted left by a constant or not, is a view. The runtime works out
its heap index when it binds the draw.

On the supported build 25,889 programs trace. Between them they hold 1.27
million accesses and 2.89 million descriptors, with 22,574 waterfall compares,
22,400 first-lane heap loads and 1,528 loads kept for each lane in VGPRs. All
of that takes 31 seconds of processor time. The game indexes its heap, not
tables, so it has no views. The 195 programs refused are all among the
geometry pipelines' programs, which translation turns away before tracing.

### What registers and exports mean

Before a program starts, the console's hardware loads some of its registers,
and its exports go to places named only by number. The stage I/O
(`stage_io/`) gives each a meaning, from the program's stage and the stage
data its container carries.

| Stage | Loaded before it starts |
|---|---|
| Pixel | The VGPRs `SPI_PS_INPUT_ADDR` enables, from v0 in bit order: barycentric weights of seven kinds (two each, three for the pull model), line stipple, position x, y, z and w, front face, the sample id with the other ancillary bits, sample coverage, and the position in fixed point |
| Vertex | The vertex id in v0, the primitive id in v2 and the instance id in v3, then each loaded attribute channel in its VGPR. Where a channel lands on an id's register, the id wins |
| Compute | The thread id from v0, as many components as `COMPUTE_PGM_RSRC2` asks for, then the group id and the thread-group info in the SGPRs after the user ones |
| Mesh | The group's first thread in v5, the same in every lane, and the wave's index in its group in bits 24 to 27 of s3 |

Other stages have no stage I/O of their own: their programs belong to geometry
pipelines, which translation turns away. A mesh program may read v5 only
through `v_readfirstlane_b32`. Any other read is refused, unless it is just
the old value an instruction overwriting v5 keeps in idle lanes. A value that
reaches a join only over an edge no lane takes, the jump of
`s_cbranch_execz` or the fall-through of `s_cbranch_execnz`, does not count.

**Interpolation.** A pixel program interpolates an attribute in two halves.
`v_interp_p1_f32` gives P0 + i × P10, and `v_interp_p2_f32` adds j × P20 to
its accumulator. The 16-bit `v_interp_p1ll_f16` and `v_interp_p2_f16` work the
same way. A second half pairs with the first halves its accumulator comes
from, through joins:

- When its j and their i are the loaded weights of one kind, the PC
  interpolates the pair in one step.
- When the program computed a weight itself, every half is worked out the
  hardware's way, from the attribute's three vertex values.
- A first half left on its own and read by anything is worked out the same
  way.

`v_interp_mov_f32` reads one vertex. These are refused:

- a second half without a first;
- halves of different attributes;
- an attribute the stage data does not list;
- any other interpolation instruction.

**Exports.** Targets 0 to 7 are render targets, 8 depth, stencil and sample
mask, 9 nowhere, 12 to 16 positions and 20 the primitive. Targets 32 to 63 are
parameters, each found among the outputs the stage data lists, a per-primitive
one by bit 7 of its number. A vertex program with no outputs still exports
parameter 0, which nothing reads. Other targets, and parameters the stage data
does not list, are refused.

On the supported build, the stage I/O of 25,694 programs holds:

- 87,439 inputs with a meaning;
- 176,286 interpolated pairs;
- 6,888 vertex reads;
- 38,548 halves worked out from computed weights;
- 132,671 exports.

It takes 4.7 seconds of processor time. The only programs refused are the 390
export and geometry programs of geometry pipelines.

### The node test, stated

`node_test/` states the console's ray-tracing node test,
`image_bvh_intersect_ray`, on the CPU. A lowering of the instruction has to
give its answer dword for dword: the same float operations in the same order,
none fused. It is built only for the tests.

- **Pointers.** A pointer's low three bits give the node's kind. The rest count
  64-byte units past the descriptor's base, which is 40 bits of 256-byte units
  from dword 0 and the low byte of dword 1.
- **Boxes.** The program's inverse direction is held to the finite floats, a
  NaN taken as the negative bound, so a ray running along a face makes no NaN.
  A child is entered when it exists, its min x is not NaN, the ray leaves the
  box no sooner than it enters it or starts, and it enters before the extent.
  When the descriptor asks, a five-compare network puts the nearest child
  first, swapping only on a strictly smaller distance. Bounds of 16-bit boxes
  widen exactly, subnormals and NaN included.
- **Triangles.** The watertight test, so a ray through an edge two triangles
  share hits at least one of them. The answer is the distance, the
  denominator, then the numerators of the I and J weights, or the miss: an
  infinite distance over 1. The node's id byte says which vertex each weight
  is for. Instance and procedural nodes answer the miss.

What the console does is not known for rounding, for boxes entered at the same
distance, for a ray exactly along an edge (here a hit in both triangles) and for
instance and procedural nodes. The tests pin each rule, and check that 81 × 3 × 3
rays through a square's shared diagonal never slip between its triangles, and
that turning the axes changes no answer.

### Building the PC program

`emit/` is where a translation's PC program is put together. Programs target
shader model 6.6 and validator 1.6, which every supported card takes, and keep
one binding contract with the host:

| The program reads | Bound as |
|---|---|
| user data, the console's user SGPRs | root constants, read as constant buffer `b0` in space 0 |
| an immediate sampler | static sampler `s0` to `s63` in space 0 |
| a root parameter of the title's layout | root CBV `b<i>` of 64 KiB, raw SRV `t<i>` or raw UAV `u<i>` in space 1, where `i` is the parameter |
| a descriptor from the heaps | the view or sampler heap by index |
| Ravana's own tables | `t255` strides, `t254` the memory directory, `t252` table strides and `u253` faults, in space 1 |

A sampler index is clamped to 2047, the last sampler a program reaches. A view
index not known to be inside the heap is clamped to the heap's null slot, so an
index past the heap reads a view of nothing. Each handle is made once, in the
entry block, and a constant index is clamped as it is written.

`Program::finish` makes the container:

1. sizes the user data to the words read, in rows of four;
2. tidies the body with the clean-up passes it is given;
3. declares every resource bound by register;
4. derives the shader flags and features from the instructions the body still
   runs, its stage, its signatures and its root views, so they cannot disagree
   with the code;
5. writes the signatures, the validation data (`PSV0`) and the bitcode, under
   the hash the runtime checks.

A pixel program's unread inputs take the interpolation mode of the read ones
packed on their row when the rule allows it: the validator refuses a row whose
elements disagree, and an integer can only be constant.

**Clean-up passes.** `dxil/tidy.rs` holds five passes over a built module.
Each is exact: the module computes the same values and makes the same writes
for every input.

| Bit | Pass | What it does |
|---|---|---|
| 1 | dead | In the blocks control reaches, keeps what writes and what that reads; empties the blocks it never reaches. |
| 2 | fold | Folds integer arithmetic, bit reversals, counts and searches, and comparisons of constants, identities, phis of one value and branches on constants. Float arithmetic is never folded: `x + 0.0` is not `x` when `x` is −0. |
| 4 | reuse | An instruction without effect takes the result of an alike one that dominates it; alike phis of a block merge. |
| 8 | facts | Below a branch that alone leads to a block, its condition is known there, and so, up to eight levels down, are both sides of an `and` that holds, of an `or` that fails, the other side of an `xor` with a constant, and a comparison's negation. |
| 16 | loads | A read of memory or a wave operation repeated in its block, with no write between, takes the first result. |

The bits are the low five of the emitter's optimisation setting
(`emit/switches.rs`), whose bits 32 and 64 belong to the lowering: the
first-lane shortcut, and wide loads that read a console load's dwords four per
call. The default, 63, is everything but wide loads, which the driver joins by
itself.
Fold, reuse, facts and loads run in up to four rounds, each followed by pruning
the branches folded to constants, until a round changes nothing; dead runs
last. Whatever the passes, the writer leaves out the function declarations
nothing calls and the constant tables nothing reads, both of which the
validator refuses.

Each pass has hand cases, and a random test holds them all to what programs
do. It makes 400 structured programs of 2 to 6 registers, with branches and
loops nested three deep and half their instructions left unfolded, and runs
them on one lane over six contents of shared memory. After each of eight pass
sets, a program must write the same values in the same order and still hold
what any module must: phis lead their blocks with one value per edge in, and
every value read is made where it dominates the reader. The arms of the
branches store the outcome of every comparison of a recent pair of operands,
so a wrong fact shows. Over all the programs the counts are pinned: every pass
together leaves 49,000 of 113,068 instructions. The test fails on a load
reused across a write, a wrong negation, a fact learned from the wrong side of
an `and`, `or` or `xor`, subtraction taken as commutative, a reuse that
outlives its branch, and pruning that takes the wrong side or keeps a phi's
entry from an edge it removed.

**Bounds.** `dxil/bounds.rs` answers what the lowering asks of a module while
building it, and changes nothing: the width and bits of an integer constant,
the number a 32-bit float constant holds (or a 32-bit integer constant's bits
taken as a float), and a magnitude bound. A bound is a whole number B such
that the float is a number of magnitude at most 2^B whatever the program
reads. The legacy product asks it twelve levels deep: when both factors are
bounded, neither can be infinite, so the product needs no test for zero.

| Value | Bound |
|---|---|
| a constant k | the least B with \|k\| ≤ 2^B, but no less than −99; none for an infinity or NaN |
| an integer converted | 32, or the integer's width when wider |
| a float taken as bits and back | the float's |
| a product | the sum of the factors' |
| a sum or difference | one more than the larger |
| a choice | the larger of the two arms' |
| saturate | 0, whatever its argument |
| absolute value | its argument's |
| fraction, sine, cosine | 0, when the argument has a bound |
| the four roundings | one more than the argument's, but no less than 0, since a value below a half can round to 1 |
| multiply-add a × b + c | one more than the larger of a's and b's summed and c's |
| maximum, minimum | the larger of the two operands' |
| a clamp, max(min(x, l), k) or min(max(x, l), k), with float constants k and l | the larger of k's and l's, whatever x is |

A constant costs nothing; every other value costs a level, and has no bound
once the levels are used up. A bound of 126 or more is dropped, so nothing
bounded comes near the end of the float range. Reads, halves, doubles and every
other operation have none. The clamp rule holds because the host's maximum and
minimum give the operand that is a number, as DXIL defines them. Each rule has
cases with and without a bound, and the tests fail on each of fourteen bugs
planted in the rules.

**Console signatures.** `console_signature.rs` turns the elements of the
console container's `ISG1`, `OSG1` and `PSG1` parts into PC elements. These are
refused: a minimum precision, a stream other than the first, a 64-bit type, and
a system value the PC does not declare in a signature this way. A 16-bit
element is declared 32-bit and marked, for the lowering to pack and unpack. The
front face is always an unsigned integer.

A pixel program's inputs and every other program's outputs take a default
interpolation:

- positions in screen space;
- float values, barycentrics and clip and cull distances perspective-correct;
- integer values and the front face constant.

A vertex or mesh program's outputs then take the modes the console's `PSV0`
records, matched by kind, row and columns, since a float there can be
explicitly constant; elements packed into one row must share a mode, and a
mesh program's defaults alone can mix a constant integer and a
perspective-correct float in a row, which the validator refuses. A pixel program writing conservative depth reads its position at the
centroid. A mesh program's per-primitive outputs are constant, without the
primitive id and the cull flag.

On the supported build the signatures of all 25,694 programs the front end
takes convert, none refused: 104,317 inputs and 113,822 outputs, 48,568 of
them held in 16 bits on the console. The console's data gives 259 vertex
outputs a mode other than the default. No mesh program declares a
per-primitive output in its signature.

The tests have Microsoft's validator sign every container they make and expect
its digest to equal Ravana's. They then build a pipeline of every stage on the
card, check that the runtime refuses a container whose digest is zeroed or off
by one bit, and run a compute program that reads its user data back from root
constants. Without a `dxil.dll` these tests fail (see `RAVANA_DXIL` in
[switches](switches.md)). Without a Direct3D 12 card, the card steps are
skipped.

**Immediate samplers.** A console program can write a sampler's four words
into its own code. `samplers.rs` turns them into the static sampler the PC's
root signature declares at the slot's register. The words follow the GPU's
public `SQ_IMG_SAMP_WORD0..3` layout:

| Field | Word: bits | On the PC |
|---|---|---|
| address u, v, w | 0: 0–2, 3–5, 6–8 | wrap, mirror, clamp and mirror once as they are; the half-border clamp as clamp and its mirror as mirror once; the border clamp as border and its mirror as mirror once |
| anisotropy | 0: 9–11 | 2 to that power, at most 16 |
| comparison | 0: 12–14 | the same function, numbered one higher |
| reduction | 0: 29–30 | standard, minimum or maximum |
| levels | 1: 0–11, 12–23 | the least and greatest, in 256ths; both 0 with no mip filter |
| bias | 2: 0–13 | signed, in 256ths |
| magnify, minify, mip | 2: 20–21, 22–23, 26–27 | point, linear or anisotropic; no mip, point or linear |
| border colour | 3: 30–31 | transparent black, opaque black or opaque white; a colour from the registers is transparent black |

When magnify or minify is anisotropic the filter is anisotropic with point
mips (`0x54`); otherwise it takes minify's and magnify's linear bits. A linear
mip filter adds 1 either way. A slot that a comparison instruction samples
through compares (`0x80`) whatever reduction the words ask for: the comparison
replaces the reduction, since adding its bit to minimum (`0x100`) would make
maximum (`0x180`). A host whose `D3D12_OPTIONS19` lacks
`AnisoFilterWithPointMipSupported` gets full anisotropic filtering instead of
point mips, comparing, minimum and maximum alike. The tests decode six
samplers as a compiler writes them, every address mode, border, comparison,
anisotropy and level field, and a negative bias.

**Rectangle lists.** The console draws a rectangle from three vertices, three
corners of a rectangle aligned with the screen, and carries every vertex
output on linearly into the fourth corner. The PC has no such topology. The
draw goes out as a triangle list, with a geometry stage from `rectangles.rs`
behind the translated vertex program, so vertex counts, numbers, indices and
indirect arguments stay the title's. The stage:

- reads the vertex program's outputs register for register, every column of
  each, and writes them the same way with their default interpolation;
- adds the primitive id, constant, on the register the pixel program reads it
  from, when the vertex program writes none;
- is refused for an output without a register, no position of four floats, a
  primitive id on a row where another output is not constant or takes its
  column, and over 1024 values to emit for one rectangle.

It reads triangles and emits two strips of three vertices on the first stream.
Three vertices make a rectangle when their w is the same and above 0 and no two
share both x and y. The corner is then the vertex that shares x with one of the
others and y with the other; at most one can. At the fourth corner a float
column takes the other two vertices' sum less the corner's value, and an
integer column keeps the first vertex's. The stage emits v0, v1, then the
fourth corner if v0 is the corner, else v2. The second strip is v0, then v2 if
v1 is the corner, else the fourth corner, then the fourth corner if v1 is the
corner, else v2 if v0 is, else v1. Three vertices that make no rectangle draw
their own triangle; the second strip then has no area.

On the card the tests draw a rectangle over the whole target with the corner
first, second and third, and every texel holds the float carried into it.
Without the stage the triangle leaves at least 24 of the 64 texels undrawn.
Three corners of which one differs in w draw exactly what they draw without
the stage. Two rectangles side by side number their texels 0 and 1 through the
primitive id. The tests fail on each of eighteen bugs planted in the stage.

### Lowering a program

`lower/` turns a program the front end has readied into the PC program,
through the builder above. So far it takes compute programs, their control
flow, the scalar ALU, the vector ALU's integer, float, 16-bit and packed
operations, its moves, compares and the narrowing of doubles, scalar memory,
raw and typed buffer accesses through the title's root views and the views
its tables and heap hold, image loads, stores and size queries, and lane
reads and writes in waves of 32 lanes; any other instruction is turned away
by its name.

The blocks are walked in reverse postorder, and each machine instruction is
emitted in turn into the PC block made for its console block. Every value of
the program form is held in one of three forms: a register dword as a 32-bit
integer, an SCC as a bit, or missing, with the reason the program cannot have
it. A lane mask is never held as a value. It exists only as the lane boolean
the lane form gives it, made in the block that needs it from the facts it
tests: a lane's bit of a compare, an SCC or a dword that is not 0, a mask a
loop carries.

An instruction that cannot be lowered leaves what it writes missing for its
reason, and a missing value costs nothing until something needs it. An effect
the lowering cannot make, such as a store it does not take yet, an export or
a barrier, refuses the program at the instruction. A branch whose condition is missing
refuses it at the branch, with the reason it was missing for, so a branch on
a lane's bit of a compare not yet lowered names the compare.

**Control flow.** Every console block is one PC block, and every branch sends
each lane its own way on the lane form's condition; nothing is structurised.
A condition that is the negation of one fact branches on the fact with the
targets swapped. A forward edge from a branch into a block that more than one
block reaches gets a block of its own, so the join there can tell its edges
apart. An indirect jump and a branch the whole wave takes together are refused
for now.

Every loop header counts the rounds a lane makes: 0 on the way in, one more
along each edge that closes the loop. A lane goes round while its count is
below the stage's limit:

| Stage | Rounds per lane |
|---|---|
| pixel | 128 |
| vertex, geometry, mesh | 256 |
| compute | 4,096 |

Where a branch closes the loop, a lane at the limit leaves by the branch's
other edge; where a jump closes it, the lane leaves by a block that returns.
Unlike the translator's limits above, these count each lane's rounds, and a
genuine loop longer than its limit is cut short too.

**Joins.** A join is made before the values flowing into it are known, and
filled once every block is lowered. A join of lane masks takes each edge's
condition from the lane form. A join of registers takes, from each edge:

1. a value of its own kind, as it is;
2. into a join of numbers, 0 for a missing value no program reads as a
   number, such as a mask's dword outside a compute program;
3. into a join nothing reads, 0 or false for anything else.

Anything else leaves the join missing, for the reason the edge's value is
missing or for the mismatch. A join of `EXEC` is always missing, as the lane
form keeps the lanes, not the mask. When a join something reads is found
missing, the program is lowered again with that join missing from the start,
so whatever reads it sees the reason. A join found missing a second time
refuses the program as "a join that does not settle".

**The scalar ALU.** `scalar.rs` lowers the moves, logic, sums and differences
with their carries, products, shifts, bit fields, bit counts and searches,
comparisons and choices, of 32 and 64 bits, as the ISA defines them. Other
scalar operations leave what they write missing. An SCC is made only where
the program form says the instruction writes one.

- The SCC of a signed sum or difference (`s_add_i32`, `s_sub_i32`,
  `s_addk_i32`) is missing.
- The SCC after `s_min_*` and `s_max_*` is the comparison that chose, and
  after `s_lshl1_add_u32` to `s_lshl4_add_u32` the carry out of the whole
  64-bit sum, as the hardware sets them.
- Writing `EXEC` or a lane mask, and reading a mask's dword as a number,
  leave the value missing as "a lane mask read as data".
- `s_getpc_b64` gives the byte after the instruction, with 0 above, as code
  addresses are offsets into the program's code.
- Of the special operands, `null` reads 0, SCC is widened to 0 or 1, and the
  integer and float inline constants are their values; others leave the
  result missing. The high dword of a 64-bit operand is a pair's high
  register, an integer inline constant's sign, a literal's sign for `_i64`
  operations, and 0 for anything else.

**The vector ALU.** `vector.rs` and `integer.rs` lower the integer
operations as the ISA defines them: logic, sums and differences, products of
32 and 24 bits with their high dwords, shifts, bit fields and masks, bit
counts and searches, minimum, maximum and median of two or three, the funnel
shifts `v_alignbit_b32` and `v_alignbyte_b32`, sums of absolute differences,
the byte permute, 64-bit shifts and `v_mad_u64_u32`. The dot products of
signed bytes use the host's own `dot4AddPacked`; the packed one first takes
each source's halves as `op_sel` and `op_sel_hi` pick them. Every result is
written under the guard, lanes outside it keeping the register's old value,
or 0 where the program cannot have it.

- Sources are read as integers. An absolute value or a negation refuses as
  "integer operand modifiers", and clamp or an output modifier on the result
  as "integer result modifiers".
- SDWA selects a source's byte or word, extended by its sign when the
  instruction says so, and places the result's low byte or word at the
  destination's field, the bits above it zeros, the field's sign or the
  register's old bits as the fill says.
- A carry or borrow out is the lane's bit of the carry mask, whose dwords
  are missing as numbers. A carry in and the mask `v_cndmask_b32` selects by
  must be masks the lane form follows, made by a compare, a carry or `EXEC`.
  Any other mask, in a compute program whose host lanes are the console's,
  gives the lane its own bit of the number; elsewhere it refuses as "a lane
  mask held as a number".
- The relative moves pick by M0: reading, a chain of selects over every VGPR
  from the source on, 0 past the program's last; writing, every VGPR from
  the destination on takes the value where M0 picks it. `v_swap_b32`
  exchanges its two registers, once when they are one.
- A lane read taking back a scalar parked in a VGPR that the program also
  uses otherwise, so the front end leaves the lane moves in place, is the
  scalar.

**Floats.** `float.rs` lowers the float operations and `exact.rs` spells out
the forms in which the console and the host differ. A source is read as the
integer sources are, SDWA selection included, then taken as a float: its
absolute value first, then negated, as the modifiers say. A result is scaled
by the output modifier (×2, ×4 or ×0.5), clamped to [0, 1] by the host's
saturate when the instruction says so, then placed and written under the
guard as an integer result is. `v_mov_b32` with float modifiers is a float
move, and `v_cndmask_b32` with source modifiers a float select. The
conversions that give integers, halves or a byte refuse source modifiers and
modified results as the integer operations do.

Sums, differences, products, reciprocals (`v_rcp_iflag_f32` too), roots,
logarithms, powers, roundings and conversions are the host's own. The
conversions to integers saturate and give 0 for a NaN, as the console's do.
`v_fma_f32`, `v_fmac_f32`, `v_fmaak_f32` and `v_fmamk_f32` are the host's
multiply-add. `v_mad_f32`, `v_mac_f32`, `v_madak_f32`, `v_madmk_f32` and both
legacy multiply-adds are a product and a sum, each rounded. The rest are
spelled out:

| Operation | As the console gives it |
|---|---|
| `v_max_f32`, `v_min_f32`, `v_max3_f32`, `v_min3_f32` | a NaN loses to a number; -0 orders below +0 |
| `v_med3_f32` | the middle of three; with a NaN among them, the least of the others |
| `v_mul_legacy_f32`, `v_fma_legacy_f32`, `v_fmac_legacy_f32` | +0 where either factor is 0, whatever the other |
| `v_fract_f32` | never 1: the largest float below 1 where the host's reaches it |
| `v_sin_f32`, `v_cos_f32` | of turns: whole turns taken off exactly, then +0 at exactly half a turn for the sine or a quarter for the cosine |
| `v_cvt_pkrtz_f16_f32` | two halves rounded toward zero, an overflow the largest half |
| `v_cvt_pk_u8_f32` | rounded to nearest even, clamped to 0..255, written into the byte the second source picks |
| `v_cubeid_f32`, `v_cubesc_f32`, `v_cubetc_f32`, `v_cubema_f32` | the face, the coordinates across and down it, and twice the major axis |
| `v_div_scale_f32`, `v_div_fmas_f32`, `v_div_fixup_f32` | the scaling by 2^64 or 2^-64 and its VCC bit, then the special quotients |

`v_div_fmas_f32` reads VCC as a mask the lane form follows, or as above
the lane's own bit of one it does not follow.

The host facts name the forms the host's own operations already give, and
those are not spelled out:

| Form | Meaning |
|---|---|
| `MAX_MIN` | the host's maximum and minimum order -0 below +0 |
| `LEGACY` | the host's product stands for the legacy product where neither factor can be an infinity or a NaN while the other is 0 |
| `MED3` | the host's clamp stands for a median of a value and two constants |
| `FRACT` | the host's fraction never reaches 1 |
| `ZERO_SIGN` | a legacy product's zero must be exactly +0, so its zero test stays |

An NVIDIA host has `MAX_MIN`, `LEGACY`, `MED3` and `ZERO_SIGN`; an RDNA host
`MAX_MIN`, `LEGACY`, `MED3` and `FRACT`. With `LEGACY`, a value's product
with itself is a plain product. Without `ZERO_SIGN`, so is a product of two
factors that cannot be infinite or a NaN, as the module's magnitude bounds
show, or one with a nonzero constant; where only one factor is bounded, only
it is tested for 0. With `ZERO_SIGN`, a product with a nonzero constant
tests only the other factor.

**Halves.** `half.rs` lowers the 16-bit and packed operations. A 16-bit
source is the low half of its dword, or the high half where `op_sel` or an
SDWA word selection picks it; selecting a byte refuses as "a byte of a 16-bit
operand". A float inline constant is a half there (0.5 is `0x3800`), so its
high half is 0. A float half is widened exactly and worked as a float, its
absolute value taken and then negated as the modifiers say; the result is
scaled by the output modifier, clamped, and rounded once to a half. A
product of halves is exact as a float, and a float holds twice a half's bits
and two more, so a sum or difference rounded to a float first still rounds
to nearest even as it would at once. The half goes to the destination's low
half, or to its high half where `op_sel`'s destination bit or an SDWA word
selection says. The other half is kept unless SDWA's fill clears it, and a
byte destination refuses as "a byte of a 16-bit result".

| Operations | As lowered |
|---|---|
| `v_add_f16`, `v_sub_f16`, `v_subrev_f16`, `v_mul_f16` | the float operation |
| `v_max_f16`, `v_min_f16`, `v_max3_f16`, `v_min3_f16`, `v_med3_f16` | as the float forms above, with the same host facts |
| `v_fma_f16`, `v_fmac_f16` | the host's multiply-add; `v_fmac_f16` adds the destination's half that `op_sel` names |
| `v_rcp_f16`, `v_sqrt_f16`, `v_rsq_f16`, `v_log_f16`, `v_exp_f16` and the roundings | the host's |
| `v_fract_f16` | the largest half below 1 where the host's fraction would round to 1 |
| `v_sin_f16`, `v_cos_f16` | of turns, as the float forms |
| `v_cvt_f16_u16`, `v_cvt_f16_i16` | the 16-bit integer as a half; source modifiers refuse |
| `v_cvt_f32_f16`, `v_cvt_f16_f32` | widened exactly, or rounded |
| `v_cvt_u16_f16`, `v_cvt_i16_f16` | saturated, toward zero, 0 for a NaN |
| `v_cvt_norm_u16_f16`, `v_cvt_norm_i16_f16` | worked in integers and rounded to nearest even, as the console does; as floats the product would round first |
| `v_add_nc_u16`, `v_sub_nc_u16`, `v_mul_lo_u16`, the shifts, `v_max_u16`, `v_min_u16`, `v_max_i16`, `v_min_i16` | the low 16 bits, shifts by the first source's low four bits; modifiers refuse as on the 32-bit integer operations |

By default a 16-bit float result takes the host's conversion,
`legacyF32ToF16`, which rounds toward zero on NVIDIA, so an inexact result
can be one step below the console's in its last place. The `f16_nearest`
switch rounds to nearest even instead, as the console does: from the half
toward zero and the next one up, whichever is nearer. It adds a few
instructions to every such operation. Packed results and the mixed
multiply-adds take the host's conversion either way.

**Packed operations.** A `v_pk_` operation makes both halves of its dword.
Each half of the result reads source k's half that bit k of `op_sel` picks
for the low result and of `op_sel_hi` for the high one; neg negates the low
result's operands and `neg_hi` the high one's.

- The float forms, `v_pk_add_f16`, `v_pk_mul_f16`, `v_pk_max_f16`,
  `v_pk_min_f16`, `v_pk_fma_f16` and `v_pk_fmac_f16`, read inline floats as
  halves and clamp with the host's saturate. `v_pk_fmac_f16` adds the
  destination's same half and refuses a constant operand.
- The integer forms, sums, differences, low products, multiply-adds, shifts,
  maxima and minima, read an inline float as its float's bits. Clamp
  refuses as "integer result modifiers" and a negation as "integer operand
  modifiers".
- `v_fma_mix_f32`, `v_fma_mixlo_f16` and `v_fma_mixhi_f16` are the host's
  multiply-add of three sources, each a float or, where `op_sel_hi` says,
  the half `op_sel` picks, its absolute value taken where `neg_hi` says and
  then negated where neg says. The `lo` and `hi` forms round to the half
  they name and keep the other.
- `v_pack_b32_f16` packs the two halves `op_sel` picks, their modifiers
  taken on the bits; clamp or an output modifier refuses.

NVIDIA's driver folds a multiply-add whose factor and addend are both
constant zeros to 0, even for an infinite or NaN operand, and drops a
constant +0 addend, so -0 × 4 + 0 gives -0 where the console gives +0.
Console code meets this only through constant zeros, such as the high half
of an inline constant that `op_sel` picks; the tests keep clear of it.

**Doubles.** `double.rs` lowers `v_cvt_f32_f64` in 32-bit integers, so the
host needs no doubles. The source is a register pair, inline 0 as 0.0, a
float inline constant as its double, or a literal as the high dword with 0
below; 1/(2π) is the hardware's double, one step below the nearest. Any
other source refuses as "a 64-bit float operand", and SDWA as "SDWA on a
64-bit operand". The absolute value and negation act on the high dword's
sign. The double's exponent field then picks the float:

| Exponent field | Float |
|---|---|
| 897 to 1150 | normal: the fraction's top 23 bits, rounded to nearest even on the 29 below; a carry runs into the exponent, and past the largest float makes an infinity |
| below 897 | subnormal or zero: the significand shifted down by 897 less the exponent, rounded to nearest even |
| 1151 and above | an infinity, or a quiet NaN with the top of its payload where the field is all ones and the fraction is not 0 |

The sign is kept throughout, and the result is scaled and clamped as other
float results are. The console's float mode is not consulted, so subnormal
results are kept.

**Compares.** `compare.rs` lowers `v_cmp_*` and `v_cmpx_*`. A compare makes
only the lane's bit of the mask it writes: its destination SGPR, VCC for the
short encoding, the SGPR SDWA names, or `EXEC` for `v_cmpx`. The mask's
dwords are missing as numbers, and the lane form ANDs the bit with `EXEC`,
so a lane outside it reads 0.

| Compare | Lane's bit |
|---|---|
| float and half: `f`, `lt`, `eq`, `le`, `gt`, `ge`, `o`, `u`, `tru` | false, the ordered tests, ordered, unordered, true; halves widened exactly |
| float and half: `lg` | ordered and unequal: below or above |
| float and half: `nge`, `nlg`, `ngt`, `nle`, `neq`, `nlt` | the negations, so true with a NaN |
| `class` of a float or a half | bit `class` of source 1: 0 a signalling NaN, 1 a quiet one, 2 to 5 -infinity, a negative normal, a negative subnormal, -0, then 6 to 9 their positive forms from +0 up |
| 16- and 32-bit integers | `eq`, `ne`, and the orderings, signed for `i16` and `i32`; `f` and `t` a constant bit |
| 64-bit integers | the high dwords' strict order, or the low dwords' unsigned one where the high ones are equal; equality of both |

Source modifiers take the absolute value and then negate. A float source
is read as the float operations read it, and a half as the 16-bit
operations do, `op_sel` and SDWA's word selections included. A class test
reads its source's bits and works the modifiers on the sign bit, so a NaN
keeps its class; modifiers on its mask refuse as "integer operand
modifiers", as they do on any integer compare. A 64-bit source is a
register pair, an inline integer with its sign above, or a literal with its
sign above for `_i64` and 0 above for `_u64`; SDWA on one refuses as "SDWA
on a 64-bit operand". `f`, `t` and `tru` read no source. Compares of
doubles, and their class test, are refused by name, and a DPP compare as "a
DPP lane shuffle".

The other 64-bit float operations, the other float operations such as
`v_ldexp_f32` and `v_frexp_mant_f32`, the 16-bit and packed operations not
named above, such as `v_mad_u16`, `v_ldexp_f16` and the dot products of
halves, and the cross-lane operations are refused by name for now, and DPP
as "a DPP lane shuffle".

**Buffers.** `buffer.rs` lowers the raw `buffer_load_dword` to `_dwordx4`
and `buffer_store_dword` to `_dwordx4`, and the typed `buffer_load_format_x`
to `_xyzw` and `buffer_store_format_xyzw`, through the resource the trace
says the descriptor comes from. `descriptor.rs` makes that resource:

- A descriptor the code builds around a root descriptor is the root view the
  host binds for that parameter: a raw SRV to read, a raw UAV to read and
  write, a root CBV for constant rows.
- A descriptor loaded from a table or the view heap is the view at its index
  in the host's heap, which keeps the title's order: the table's start, the
  user word the host fills with its byte offset in the heap (0 for the heap
  itself), plus the load's address and the dwords before the descriptor, in
  32-byte console descriptors. The handle is made once a block. Where the
  host keeps raw twins, a raw access, or a constant buffer read from the
  heap, goes to the twin of that slot, past the last title slot the last
  twin.
- A descriptor loaded on each path into a join, the same SGPRs whichever way
  the wave came, is the view at a phi of the index each reached predecessor
  computes at its end. A path whose descriptor is itself such a join gives
  that join's phi, up to eight deep. `joined.rs` fills the phis once every
  block is lowered, as a loop's back edge is lowered after its header. A
  sampler chosen the same way is the sampler at the joined index. A choice
  by an SCC is a select of the two indices.
- Immediate samplers control flow joins, up to eight deep, give one static
  sampler where their words agree. Otherwise each path's words take their
  position among the distinct ones, a phi at the join gives it, and the
  sample runs in a chain of blocks testing it against each position but
  the last, each arm through its own static sampler, the channels joined by
  phis after them.
- A descriptor that differs by lane gives each lane its own index, read
  through a handle not the same in every lane: one each lane fetches with
  a global load, from its own address; one a lane mask chooses, a select by
  the mask's lane boolean; one joined per lane, a phi of each
  predecessor's index, 0 for an edge no lane takes.
- A table entry some `glc` dword buffer load reads a view for writing
  through, its descriptor loaded at a constant address, is coherent: every
  raw access for writing through it goes through a globally coherent
  handle. Other groups write what such a program waits for, and a host
  load in a loop that only waits would otherwise be made once.
- The console's compiler loops over descriptors that differ by lane: a
  pass reads the first lane's, runs the access for the lanes holding the
  same, and leaves the rest for the next pass. The lowering runs the loop
  once with every lane's own descriptor: a load the loop addresses by the
  first lane's offset reads the lane's own entry through a per-lane handle,
  the loop's compares hold in every lane, and its first-lane reads give the
  lane's own value, which needs no other lane.

The byte is the sum of:

- the immediate offset;
- the offset VGPR;
- the scalar offset, unless it is `null` or 0;
- the descriptor's own offset, constant and computed.

An index adds to the byte through a view of one-byte elements, and through
a table entry of elements a whole number of dwords long it adds itself
times their size, so the access stays raw. Through a view picked from the
heap with no entry of the program's, it adds itself times the stride the
host's stride table gives that slot, read once a block. An index into elements of
another size needs a structured view, which a root view is not, and a size
that is not a whole number of dwords is refused.

A typed access reads or writes the element its index picks, 0 without one,
through a view the host makes in the element's format and the program
declares as four floats; the channels' bits are what the view gives. Only a
table or a heap names a typed view: through a root view it is refused as "a
typed root view". A typed load at an offset is refused, "a typed buffer load
at an offset", and so is a typed store of fewer than four channels or at an
offset, "a typed buffer store of some channels or at an offset". A typed
load through a view for writing marks the program as loading typed views
for writing.

16-bit typed accesses (`_format_d16_`) move halves two a dword, low first,
a last odd one alone. A float format's channel is a half: a load narrows
what the view gives, a store widens the half. An integer format's is the
value's low 16 bits, extended by its sign for a signed format on a store.
Which one the view has comes from the host's stride word for its slot:
bit 31 marks an integer format and bit 30 a signed one. Views picked from
the heap read the table at `t255`, views a table holds the same words at
`t252`; a view reached any other way is taken as a float format.

An access through a constant buffer reads its rows at the byte the offsets
give, plus sixteen bytes a row of index, each dword its row and its place
picked by three selects, written under the guard: a load whatever the
instruction's name.

**Atomics.** `atomic.rs` lowers `buffer_atomic_add`, `_sub` (a sum with the
data negated), `_and`, `_or`, `_xor`, `_smin`, `_smax`, `_umin`, `_umax`,
`_swap` and `_cmpswap` (the data swapped in where the next VGPR's comparand
is there) on the dword the address picks, the place found as a raw access
finds it, through a view for writing. The atomic is made in a block only
the lanes the guard holds in enter; with `glc` the old value is written to
the data VGPR, joined after the block with the VGPR's own value, which
lanes outside the guard keep. The atomics the host has no operation for,
such as `_inc` and `_dec`, are refused by name.

**Formats.** `format.rs` lowers `tbuffer_load_format_x` to `_xyzw` and
their `_d16` forms, which name the element's format in the instruction: it
is read raw at the load's byte and decoded in the program. The GFX10
formats are numbered from 1 in families of channel widths, low bits first,
each in its numeric kinds:

| Formats | Widths | Kinds |
|---|---|---|
| 1-6, 14-19, 56-61 | 8; 8, 8; 8, 8, 8, 8 | unorm, snorm, uscaled, sscaled, uint, sint |
| 44-49, 50-55 | 2, 10, 10, 10; 10, 10, 10, 2 | the same |
| 7-13, 23-29, 65-71 | 16; 16, 16; four of 16 | the same and float |
| 30-36, 37-43 | 11, 11, 10; 10, 11, 11 | the same and float |
| 20-22, 62-64, 72-77 | one to four of 32 | uint, sint, float |

An element below 32 bits is the dword holding it shifted down to its first
byte; a wider one is its whole dwords. Integers keep their bits, sign
extended for sint; scaled kinds are the integer as a float; a 16-bit float
widens as a half, an 11- or 10-bit one shifted up to a half's mantissa. A
channel the format lacks reads 0, or 1 for the fourth. A unorm code is its
quotient over `2^w - 1`, a snorm magnitude over `2^(w-1) - 1` with the sign
put back, 1.0 or -1.0 at and past the ends; the top unorm code is exactly
1.0. The quotient must be the float nearest it, as the console's buffer
unit gives it, which the host's division is not: a title truncating `x * d`
back to the code finds the code below where a quotient falls one ulp short.
Its 32 fraction bits are `code * K + floor(code * r / d)` with
`K = floor(2^32 / d)` and `r = 2^32 mod d`, rounded up to 24 significant
bits where the highest bit dropped is set, converted (at most 2^24, so
exactly) and scaled by a power of two; that is the nearest float for every
code of every width but 11 and 12 bits, and an 11-bit normalized channel is
refused. As halves, an integer keeps its low bits, a half or smaller float
its own bits and any other is narrowed, two a dword. A format field naming
no format and a load by index are refused.

`buffer_gl0_inv` and `buffer_gl1_inv` emit nothing. A load is written under
the guard: lanes outside it keep the register's old value, or 0 where the
program cannot have it. A store is made in a block that only the lanes in
the guard enter.

The lowering does not yet take `_d16` accesses of a buffer's own format,
narrow accesses, `tbuffer` stores, structured views of
elements that are not a whole number of dwords, or buffer accesses to the
LDS or with `tfe`. Nor does it take descriptors each lane fetches or chooses, a
condition picks or a join makes of anything but loads, or the root views of
a program with a spilled table, which reaches its views by address.

**Lanes.** `cross.rs` lowers the cross-lane operations of a compute
program in waves of 32 lanes, each console wave one host wave:

| Instruction | Lowering |
|---|---|
| `v_readlane_b32` | `WaveReadLaneAt` of the value at the lane source 1 names, modulo 32, into an SGPR without a guard |
| `v_readfirstlane_b32` | the lane's own value for a waterfall loop's read or a value alike in every lane, in any stage and wave; else `WaveReadLaneFirst`, or under a guard the first lane of its ballot, `FirstbitLo`, read with `WaveReadLaneAt`, into an SGPR without a guard; in a vertex or pixel program the same of the host wave, below |
| `v_writelane_b32` | the value in the lane source 1 names, the old value elsewhere, without a guard |
| `v_mbcnt_lo_u32_b32` | the bits of the mask below the lane counted, plus source 1, under the guard |
| `v_mbcnt_hi_u32_b32` | source 1, as no lane of a wave of 32 has high bits below it |
| `v_permlane16_b32`, `v_permlanex16_b32` | source 0 of the lane of the row of 16, or of the other row for `x16`, that nibble (lane mod 16) of the selector in sources 1 and 2 picks, under the guard |

A value is alike in every lane of the console wave when every value its
VGPR sources reach is:

- a scalar's, an input SGPR's, a VGPR the stage loads nothing into (0), or
  the mesh group's input;
- a join whose every predecessor all lanes enter or none, by SCCs alone,
  and none of them closing a loop, so the whole wave comes from one;
- the result of a vector operation or a buffer or global load that no
  guard narrows, with no lane shuffle, part-dword selection or lane
  operation, whose masks read are set in every lane or none by SCCs
  alone (a select of `EXEC` or 0 by a scalar compare, say). Such an
  operation writes every lane, so its destination's old value counts only
  where an operand names it, or it adds into it (`v_fmac`, `v_mac`, the
  `c` dot products) or keeps a half of it (16-bit results, `_d16` loads).

The console's compiler keeps wave-uniform data in VGPRs and takes it back
with `v_readfirstlane_b32`: a mesh program its output counts, which it
selects by masks of `EXEC` or 0 and reads back for the allocation message,
and pixel programs values loaded from constant addresses. That read is
then the lane's own value and needs no other lane, which a program of any
stage or wave may have.

A vertex or pixel program's first-lane read of a value that differs between
lanes reads its host wave's: the first lane of the guard's ballot, of
either dword, or the host wave's first lane where the guard holds in none.
A pixel program's helper lanes take their own value: the console's
whole-quad mode keeps them in a loop that reads the first lane, while the
host's wave operations leave them out, and a loop of helper lanes alone
would find no lane to match. Its lane read of the lane `s_ff1_i32_*` found
in a mask, which is the host wave's ballot there, reads that host lane
(`WaveReadLaneAt`, modulo the host wave's lanes): the loop the compiler
makes over the distinct values a wave's lanes hold visits each in the host
wave as it did in the console's. The host wave tests draw such a loop on
WARP and on the card: every pixel must end with its own value, visited
once.

`shuffle.rs` lowers the permlanes and DPP, which reads source 0 of a
vector operation from another lane: in a row of 16 by a quad permutation,
a shift left or right, a rotation, either mirror, a lane the row shares or
the lane index masked; or in a group of 8 by eight selects. The operation
then runs on the value read in a copy of the instruction whose source 0 is
a spare register. A host lane on another path of the program cannot be
read, so a read of a lane the console holds inactive is invalid unless the
instruction fetches inactive lanes, which it may only in a block every lane
of the wave runs ("a permlane fetch from lanes outside the host branch");
an active lane is one the guard's ballot holds. An invalid read gives 0 with
bound control or in a group of 8; else the lane keeps its value, as do the
lanes the row and bank masks leave out. A DPP compare, a pattern only waves
of 64 have and a permlane with modifiers are refused.

`quad.rs` reads within the quads of pixel and mesh programs, whose quads
are the host's: a pixel program's is a 2×2 block of pixels on the console
and on the host alike, a mesh program's four threads of consecutive flat
ids. A DPP quad permutation every lane writes, and a `ds_swizzle_b32` that
stays in the quad (its quad mode, or a bitmask keeping the quad's bits and
flipping none outside it), give each quad position the lane it reads. Where
every position reads its own lane the value stands; where all read one
lane, `QuadReadLaneAt` reads it; else each distance between a position and
its lane in use is read across, 1 across x, 2 across y and 3 on the
diagonal (`QuadOp`), and the lane's position (lane index & 3) picks among
them. These need neither the console's lane layout nor the other host wave
of a console wave of 64, and reach a pixel program's helper lanes, which
wave operations leave out. A swizzle gives 0 from a lane the console holds
inactive within the block, and a DPP read of one not fetching inactive
lanes is invalid; a quad read of the guard tells which.

Such a program asks for waves of 32 lanes, which the 5070 has and WARP,
whose waves have 4, does not, and its thread ids are relabelled so the host
lane is the console lane: the wave's first flat id, rounded down to 32,
plus the lane index, divided back into x, y and z.

`ballot.rs` gives such a program its lane masks as numbers. A scalar
operation that writes no mask, or a vector one other than a select or a sum
with a carry in, reading a mask's dword through a source makes the program
one whose lanes are the console's. The dword is the ballot of the mask's
lane boolean, and the SCC a mask operation sets, where that operation
writes `EXEC` or a mask set only in lanes `EXEC` held, is whether some
lane's bit is set (`WaveAnyTrue`). Each is made once, where the mask was
written, as every lane holding a bit of it still runs there; a mask written
in a block not lowered yet, or whose lanes depend on its own number, is
refused.

A vertex or pixel program's host waves stand for the console's: its
pixels and vertices fall into waves of the host's own size. Such a program
reads a lane mask as a number only in an instruction whose result means the
same on any wave size: `s_bcnt1_i32_*` counts, `s_ff1_i32_*` the first
lane, `v_mbcnt_*` the count below a lane, and `s_cmp_eq`/`s_cmp_lg` of 32
or 64 bits. The mask's dwords are the first two words of the host wave's
ballot (`WaveActiveBallot`), made once where it was written. The
allocation idiom (count the wave's lanes, let the first reserve that many
slots, give each lane the base plus the count below it) then gives each
lane a slot of its own, in the host wave's order. `v_mbcnt` there takes
only -1 or a mask, and counts the bits below the host lane, of the low
dword or the high one, on host waves of any size; another number, laid out
as the console's lanes, refuses as "v_mbcnt of a mask that is no ballot
(console lane layout)". Their quad reads are `quad.rs`'s, above. Mesh
programs read no mask as a number, but count
below the console lane: the console's waves hold runs of a group's flat
ids, so a thread's lane is its flat id modulo the console wave, and
`v_mbcnt` of -1 or of a number is exact on host waves of any size. Other
cross-lane operations outside compute are refused, "a cross-lane operation
outside compute", and those in waves of 64 lanes, "a cross-lane operation
in a wave of 64", until the two halves of a console wave exchange.

**Images.** `image.rs` lowers `image_load`, `image_load_mip`, `image_store`,
`image_get_resinfo` and the image atomics through the texture view the
descriptor names in the host's heap, declared by the image's dimension (1D, 2D, 3D, 1D array or
2D array, a cube only for a size query) as four floats, for writing where
the instruction stores or the view used is one for writing. An address
operand is a dword of the address VGPRs, or its own VGPR in the form with
separate addresses; with 16-bit addresses two operands share a dword, the
first in its low half.

- A load reads the texel at its integer coordinates, at level 0, at the
  level its next operand gives for `image_load_mip`, or with no level
  through a view for writing.
- A store writes all four channels, as floats or as halves widened, in the
  lanes the guard holds in.
- A size query gives the width, height, depth or layers and levels of the
  level its first operand names: 1 for a field the kind lacks and for the
  levels of a view for writing.
- An atomic (`add`, `sub` as a sum of the negated value, `and`, `or`,
  `xor`, the signed and unsigned minimum and maximum, `swap` and
  `cmpswap`) is the host's operation on the texel at its integer
  coordinates, through a view of one unsigned integer: 32 bits for a data
  mask of 1 (3 for `cmpswap`), 64 for 3 (15 for `cmpswap`), which joins
  each value's two dwords low first. A `cmpswap` swaps in its first
  value where the texel holds the next. It runs in the lanes the guard
  holds in; with `glc` the texel's old value comes back into the data
  VGPRs, which keep their own value where the guard does not hold.
- A counter is an image the program also does a one-channel 32-bit integer
  atomic on, other than a swap, through the same descriptor. A store of
  one channel to it sets its texel's one 32-bit integer, from a dword or,
  for 16-bit data, from a constant below `0x8000`. An upscaler counts its
  groups in such a texture and sets the count back that way.

Results are the channels the data mask names, in order, each as its bits,
or two halves a dword for 16-bit data, the first in the low half, written
under the guard. Refused: tfe and lwe, "an image access with tfe or lwe";
a load of a cube or any multisampled image, "an image dimension (cube loads
or MSAA)"; `image_store_mip`, "an image store to a mip level"; a store of
fewer than four channels to anything but a counter, "an image store of some
channels"; a counter's 16-bit store of anything else, "a 16-bit image store
of one channel"; atomics of 16-bit data, "a 16-bit image atomic", or of
another data mask, "an image atomic data mask".

**Samples.** `sample.rs` lowers the samples and gathers through the texture
view the descriptor names and a sampler. Constant words are an immediate
sampler: the host binds it as the static sampler of a slot, one slot for
each pair of words and whether a comparison samples through it, numbered by
first use, at most 64. The lowering's output lists each slot's words, and
the finished program says which slots compare. A sampler loaded from a
table or the sampler heap is the one at its index in the host's sampler
heap, 16 bytes a console sampler. A compute program has no derivatives, so
a sample takes its level from the instruction:

- `image_sample`, with a clamp or an offset, and `image_sample_lz` sample
  level 0; `image_sample_b` takes its bias as the level and
  `image_sample_l` its level operand.
- `image_sample_c_lz` compares with its reference at level 0, of one
  channel at 32-bit coordinates.
- `image_sample_d` samples along its x and y gradients, its level at least
  the clamp of `_cl`. A cube's gradients are the face's, so its level is
  log2 of the longer one's length in level-0 texels, at least the clamp.
- `image_gather4_lz` gathers the data mask's one channel of the four texels
  a linear filter would blend, at level 0. `image_gather4_l` of a 2D texture
  loads those four at its level operand, rounded to the nearest whole level
  at least 0, clamped to the level's edges whatever the sampler says, in
  the console's order: (lower x, upper y), (upper x, upper y), (upper x,
  lower y), (lower x, lower y). Gathers of other kinds take level 0.

The address dwords hold, in order, an offset word, a bias, a comparison's
reference, the x and the y gradients, the coordinates, then a level or a
clamp; with 16-bit addresses the gradients, coordinates, level, clamp and
bias are halves, widened. Texel coordinates are divided by the level-0 size
on every axis but a slice. A cube's coordinates are the face's two, each 1
to 2 across it, and the face: with u = 2s - 3 and v = 2t - 3 they become
the direction (1, -v, -u), (-1, -v, u), (u, 1, v), (u, -1, -v), (u, -v, 1)
or (-u, -v, -1) for faces 0 to 5. An offset word's six-bit fields, a byte
apart, are the host's constant offsets where they lie in -8 to 7.

With the `filter_3d` switch, off by default, a sample at level 0 of a
volume through one immediate sampler that filters linearly, with no
anisotropy, comparison or reduction, and clamps on every axis is filtered
by hand: per axis the coordinate in texels less half a texel, the texel at
its floor and the next, both clamped into the volume, and the fraction
between; eight texel loads at level 0 blended along x, then y, then z. The
static sampler stays bound either way. It is an experiment for the final
composite's colour-grading volumes, where some runs came out unfiltered
with every static part right: reads that bypass the sampler say whether
the sampling fails.

Refused: sampling a view for writing, "sampling a UAV"; a comparison at
16-bit coordinates or of several channels; a gather of several channels,
of a 1D or 3D image, or at the level derivatives would give, "a gather with
implicit level"; an offset outside -8 to 7 or computed at run time; a cube
at texel coordinates; more than 64 immediate samplers; a sampler built
around an address, or chosen by an SCC without a bit or a lane mask the lane
form does not follow; and, by name, the
forms that compare at another level, bias a comparison or need derivatives
in a compute program.

**Vertex programs.** The lowering takes the console signatures of the
program's container with it, the PC program's elements declared from
them. `stage.rs` gives a vertex program its inputs and exports. The vertex
id and the instance id are loaded from `SV_VertexID` and `SV_InstanceID`,
which the input signature gets at its next free row where it lacks them;
an attribute's channel is loaded from the input element holding its row
and channel, and one the console holds in 16 bits is missing. An export
stores each channel it has, as a float to a float element: the first
position to `SV_Position`, a parameter to the element its output entry's
row names, the channels no element covers dropped, as nothing reads them.
A 16-bit row's channels hold halves, each stored widened to a float, or
extended for an integer element, in the element its layout gives (see
16-bit rows below). The second and third positions carry the clip and
cull distances, packed as the console packs them: the clip distance
elements by index, then the cull distance ones, each element's rows and
columns in turn, so channel c of position n is the (4 × (n - 1) + c)-th
of them, and a channel past them is dropped. A conditional or compressed
export, the fourth position, distances beside a render target or viewport
index or behind the console's misc vector of point size and indices
(`PA_CL_VS_OUT_CNTL` bit 21), a primitive export and a dword stored to an
element the console holds in 16 bits that the stage data gives 32 are
refused; so is a parameter row no element covers. The clip tests draw on
WARP and on the card: a clip distance of each corner's x clips the pixels
of the target's left half, and a cull distance of -1 at every corner culls
the triangle where one of 1 culls none.

**Pixel programs.** `pixel.rs` gives a pixel program its position input,
loaded from `SV_Position`, its front face, and its interpolation
instructions. The front face is 1 where the primitive faces the viewer and
0 where not, from `SV_IsFrontFace` tested against 0, as the console's code
tests its register. A second
half the hardware interpolates with loaded barycentrics loads its input
in that kind's mode: perspective or linear, at the centre, the centroid or
the sample; a first half on its own gives 0, as the second computes the
whole; the provoking vertex's value loads its input in the constant mode.
An input takes one mode, and a row whose elements, once the unread ones
take the modes of the read ones beside them, are interpolated two ways is
refused, as the validator refuses it. The pull model is refused.

The console interpolates P0 + i (P1 - P0) + j (P2 - P0): i and j weigh
vertices 1 and 2, and the provoking vertex P0 takes the rest. The host's
barycentrics weigh its vertices 0, 1 and 2, vertex 0 the provoking one,
so `weights.rs` reads i and j as channels y and z of `SV_Barycentrics` in
the kind's mode, an element of each mode the program reads, made on first
read so unread barycentrics declare nothing; a third mode is refused. A
row some half weighs with weights the program makes, or whose P10 or P20
(`v_interp_mov_f32` of vertex 0 or 1) is read while it is interpolated, is
read per vertex: its element is declared flat and each vertex's value
taken with `attributeAtVertex`. A weighed first half gives
P0 + i (P1 - P0), a second half its accumulator (the destination's old
value, or a long form's third source) plus j (P2 - P0), each a `FMad`; a
half the hardware interpolates on such a row weighs P0 with the
barycentrics; P10 and P20 are the vertex's value less P0's. P10 or P20 of a
row nothing interpolates, and a weighed half of a 16-bit input, are
refused. A 16-bit
input's half `2 × channel + high` comes from the row and column its
layout gives: `v_interp_p2_f16` narrows the value it loads, scaled and
clamped as it says, into the destination half its `op_sel` names, keeping
the other; `v_interp_mov_f32` at the provoking vertex packs both halves of
the channel, 0 for a half no element holds; other 32-bit forms of a 16-bit
input, 16-bit forms of a 32-bit one and an interpolated half no element
holds are refused. Colour exports go to render targets, or to depth,
stencil and coverage. The console's compiler numbers colour exports over
only the targets the program writes, leaving out the others, so export
*n* goes to the *n*-th render target element of the signature by row: a
program writing targets 0, 2 and 3 exports 0, 1 and 2; a guarded last export discards the pixel in the
lanes its guard leaves out. A sample without a level takes it from the
quad's derivatives (`Sample`, `SampleBias`, `SampleCmp`, each with its
clamp), and `image_get_lod` asks that level (`CalculateLOD` of the spatial
coordinates through the sampler): clamped as the sampler clamps it in
channel 0, not in channel 1, 0 in the others. A level query of a cube is
refused, as in any other stage, where there are no derivatives, by its
name. The program asks the host to test depth before it runs where the
console does, the program writes no depth or stencil and the early-depth
switch is on.

**16-bit rows.** `packed.rs` lays out the 16-bit rows of a pixel
program's inputs and of the per-vertex outputs of vertex and mesh
programs, as the console's data marks them. The console gives every
16-bit element whole dwords. A row alone holds a channel in the low half
of each dword. A parameter packing two rows a dword leads with the first
element of its first row, then the first element of its second, two
columns a dword; an element sharing a register behind another then
follows, by row and column, in the first parameter with whole dwords
left. A half past an element's columns is padding: it reads 0 and is
never stored. The second row is the one a pixel input gives; where its
data leaves it out, and for every output, it is the next 16-bit arbitrary
row after the first that no entry names, taken in row order. The PC
program declares each 16-bit element as 32 bits a channel.

**Mesh programs.** `mesh.rs` takes mesh programs drawing triangles, of at
most 128 threads and 256 vertices and primitives. Where the outputs at the
maxima pass the host's 32 KiB as the validator measures them, 4 bytes a
component of every vertex and primitive element times the maxima rounded
up to multiples of 32, both maxima drop to the thread count, as each lane
writes only its own vertex and primitive. Outputs past 32 KiB even then
keep those maxima: the validator refuses them, but the runtime takes
Ravana's own digest and the drivers build the pipeline, on WARP and on the
5070 alike; the `mesh_output_strict` switch, off by default, refuses them
instead. On the supported build 50 mesh programs are past it, the peds' fire
and decal passes among them. The console's counts come
from one lane's allocation request, which DXIL cannot express, so a
prologue before the body sets the maxima and culls every primitive slot, a
group's worth a pass. A lane writes the vertex and the primitive its flat
thread id names, in a block the lanes the guard holds in enter and, where
the group has more threads than vertices or primitives, only up to those.
A primitive export holds three 10-bit fields, each a 9-bit vertex index
under its edge flag; bit 31, or an index past the vertices a lane writes,
culls it. A mesh program's group input is its group id times its thread
count. `s_barrier` waits nowhere in a mesh program without LDS, nor past its
allocation request, past which lanes the console counts out may have left.

**Shared memory.** `lds.rs` lowers the local data share as an array of
dwords the thread group shares, the size of the title's LDS. A dword's
place is the address VGPR plus the byte offset, over 4; two-address forms
take each offset in elements, 64 apart for the `st64` forms. A read past the
title's dwords gives 0 and a write or atomic there is dropped, as on the
console:

- `ds_read_b32` to `_b128`, `ds_read2*` load every dword, written to their
  VGPRs under the guard; `ds_read_u8`, `_i8`, `_u16`, `_i16` shift the
  dword down to the byte, extended or masked, into the whole VGPR or, for
  `_d16` and `_d16_hi`, into its low or high half, the other kept.
- `ds_write_b32` to `_b128`, `ds_write2*` store each dword in a block the
  lanes the guard holds in, in bounds, enter; `ds_write_b8`, `_b16` and
  their `_d16_hi` forms clear the field and set it by two atomics on the
  dword, so lanes writing other bytes of it keep theirs.
- The atomics `ds_add`, `_sub`, `_and`, `_or`, `_xor`, `_min` and `_max`
  of both signs, `_wrxchg` and `_cmpst` are atomics on the shared dword;
  their old value, 0 out of bounds and the destination's own outside the
  guard, is written where they return one. A difference is a sum of the
  data negated: DXIL takes no atomic difference on shared memory, and a
  card given one removes itself.

`ds_swizzle_b32` reads the address VGPR's value in the lane its offset's
pattern picks within the 32, by quads under bit 15 or else by masks of and,
or and exclusive or on the lane; `ds_bpermute_b32` reads the data VGPR's
value in the lane the address names in bytes. Both read other lanes as the
lane shuffles do, a lane the console holds inactive giving 0, and make the
program one of console lanes. `s_barrier` makes the group wait, fencing
what it shares, and views for writing when the program writes any.

**Scalar memory.** `smem.rs` lowers `s_load_dword` to `_dwordx16` and
`s_buffer_load_dword` to `_dwordx16`; every result is written without a
guard, as the console's scalar loads ignore `EXEC`.

| Load | Lowering |
|---|---|
| `s_load_*` from a table or a heap | Nothing: an instruction using the descriptor makes its handle where it uses it. The dwords are missing as numbers, "a descriptor read only as data" |
| `s_load_*` from the code | The constant table, at the address's constant part and its computed value |
| `s_load_*` from title memory | Title memory by address, through the memory directory (below), four dwords a load, in every lane |
| `s_buffer_load_*` of a descriptor built around the code | The constant table, at the descriptor's address plus the load's offsets |
| `s_buffer_load_*` of a view for reading or writing | Raw loads of one dword a call, or four with the wide-loads bit |
| `s_buffer_load_*` of anything else | A constant buffer of 64 KiB: at a constant byte each 16-byte row is read once for the dwords in it; at a computed byte each dword reads its row and three selects pick its place |
| `s_buffer_load_*` of a buffer picked from the heap with no used resource | The host's stride table, root SRV `t255`, read at the slot: where it gives a buffer view there, raw loads; where it gives 0, a constant buffer at the same index; the two joined per lane |

A load's byte is its immediate offset, the descriptor's own offset and the
scalar offset unless that is `null`. The constant table holds the code's
words from the least address the trace places in the code, rounded down to
a dword, to the code's end, as one constant array; a word past its end, or
before its start, reads its last. A program with no address in its code has
no table, "a code table", and one whose least address is past the code is
refused as "a code table past the code".

**Global loads.** `global.rs` lowers `global_load_dword` to `_dwordx4`,
`_ubyte`, `_sbyte`, `_ushort` and `_sshort` whose address the trace places
in the code: they read the constant table at the byte each lane's address
gives, the base pair or SGPR pair with the lane's VGPR offset and the
immediate offset. A byte or 16-bit load reads the dword holding the field
and takes it out, widened by its sign for the signed forms. Results are
written under the guard.

**Title memory by address.** A global access whose address is title
memory, the pair of VGPRs it names plus its signed immediate offset with
the carry, and a scalar load at its base pair plus its scalar and
immediate offsets, go through the memory directory, root SRV `t254`: two
dwords for each 64 KiB page of the 40-bit address, page `(low >> 16) |
((high & 0xFF) << 16)`, clamped to the last of 2^21. The first dword is
the page's copy, its place past the copies' base in the heap, bit 31
marking a copy only for reading; the second the byte the page starts at
in the copy. The access goes through a non-uniform raw view at host word
`0x100` plus the copy, at that byte plus the address's within the page.
A page without a copy reads zeros through the null view at the base and
drops what is written, and in the lanes the guard holds in it is written
to the fault list, root UAV `u253`, at dword 1 plus the page modulo 4095,
for the host to copy for later frames. A store through a copy only for
reading goes to the null view. Global loads and stores move one to four
dwords and atomics (`add`, `sub` as a sum of the negated value, `and`,
`or`, `xor`, the minima and maxima, `swap`) work on a dword, its old
value written back with `glc`; a scalar base or the local data share, "a
global address with a scalar base", and an address not in a pair of
VGPRs, "a global address not in VGPRs", are refused, and so are the
compare-swap and float atomics, by name. A load of at most four dwords
that reads a buffer view whole at the start of a table entry gives its
dwords 0 and 1, where nothing else gives them, as the view's title address,
host words `0x101` and `0x102` for the table's slot and dword, whether or
not an instruction uses the view, so code that reads memory at a view's
address reaches it this way. Global accesses
through a root view's address are refused for now, "a global access
through a root view".

**Descriptor sizes.** The console's compiler takes sizes from a
descriptor's bits instead of asking the hardware: HLSL's `GetDimensions` is
an `s_bfe_u32` of a texture descriptor's dwords or a buffer descriptor's
record count. `sized.rs` makes such dwords numbers where the descriptor is
loaded, for the dwords some instruction reads other than as a descriptor,
joins followed. The first instruction using the descriptor, one other than
a scalar load if there is one, says what it is: an image of its dimension,
for writing where it stores or the entry is a UAV, or a buffer of its table
entry's stride, typed for a typed access. Nothing using it, a whole load of
eight dwords with some of dwords 1 to 3 read but not dword 4 is a 2D
texture, the title reading the sizes of 2D textures only, and one of four
dwords with dword 2 read is a raw buffer. The view's handle is made at the
load and its dimensions asked there, at level 0 for a texture to read:

| Dword | Image, with w, h, d, L the width, height, depth or layers, levels less one | Buffer |
|---|---|---|
| 1 | w's low two bits at the top | |
| 2 | the rest of w, then h from bit 14 | the record count: the view's size, over the entry's stride for a raw view of elements |
| 3 | the identity swizzle `0xFAC`, L from bit 16, the type from bit 28 | |
| 4 | d | |

A view for writing has one level; a 1D image has no height and a 2D one no
depth, and a 1D array's layers are its depth. An address or a format has no
host value and stays missing, "a descriptor's address or format read as
data", and so does every dword of a load nothing tells the kind of, "a
descriptor read only as data". A constant buffer's descriptor, a cube's
and a multisampled image's are refused when read as numbers.

**Words the host fills.** Some values exist only once the host binds the
program. Each is a user word past the layout's own dwords, listed in the
program's user data with what it holds, and the host writes it beside the
root constants. A word takes the first free index past the last parameter's
dwords, one for each kind, parameter and dword. A raw view starts on 16
bytes, but a console root view may start anywhere. So every access through a
root UAV adds the skew the host writes for it: the bytes, 0 to 15, by which
the view it bound starts before the title's address.

The tests run 93 cases over every operation, its SCC and its operands. On
constants the builder folds each program down to its answer, which must be
the hardware's. With the inputs read from user data nothing folds, and a
branch on what the case writes keeps it alive, so the validator must take
the whole program, with the clean-up passes and without. Further tests
check the program counter, the user data a program reads, loops closed by a
branch and by a jump, the block on a critical edge, a join found missing
and lowered again, and where a program is refused. The buffer tests copy one
to four dwords inside a root UAV on WARP and on the card, with every way of
building the descriptor and with a skew, and must move exactly the dwords
named. Further buffer tests cover an indexed access and what is refused.

The vector tests hold every integer operation to a model of the ISA written
apart from the lowering. On constants each folds to the model's answer; on
WARP and on the card every lane of a group loads its own four dwords through
a root view, runs the operation and stores the result, which must match the
model lane by lane. Edge values come first, then seeded random dwords, with
selector bytes for the permute and zero bytes for the masked sum. Both
encodings of an operation are run where it has two, and further cases cover
SDWA, chained carries, 64-bit results, the relative moves with M0 in and out
of range, swaps, a parked scalar and writes under a guard, and, folded
only, a carry in a wave of 64 lanes. The three-source minima, maxima and
medians run over every triple of 0, 1 and the dwords at each sign's
edges. The scalar cases the card must run take their operands from root
constants: the quad masks of both widths with the SCC they set, a signed
field of a whole dword and of fields running past it, and SCC kept across
a branch to its own fall-through. Each refusal must name its reason.

The float tests run every float operation on WARP and on the card, lowered
for a host with no forms. On an NVIDIA card they also run lowered with
NVIDIA's forms, and the validator must take the RDNA lowering. Each lane is
held to a model of the ISA:

- Exact: sums, products, roundings, conversions and the spelled-out forms.
- Within a few steps of the true function: the host's reciprocals, roots,
  logarithms and powers.
- Within 3.8e-6: sines and cosines.
- Either rounding: the host's multiply-add, rounded once or twice.

WARP rounds an unsigned dword of 2^31 or more twice, first to 25 bits; the
card rounds once. The lanes begin with zeros of both signs, infinities,
NaNs, the largest half and one past it, and the floats either side of 1,
then mix a pool of short and extreme numbers. Further cases cover both
encodings with every modifier, SDWA, a select by a carry mask, and the
division helpers with tiny, huge, zero and infinite operands. Folded on
constants, the VCC bit of `v_div_scale_f32` and `v_div_fixup_f32` must be
the model's. A size test checks that each host form shortens the program
where it stands in, and each refusal must name its reason.

The half tests run every 16-bit and packed operation on WARP and on the
card the same way. The lanes begin with edges of the 16-bit integers and of
halves (zeros of both signs, infinities, NaNs, the largest half, the least
normal and subnormal ones, the halves either side of 1), then every pair
from a pool of 34 halves, then seeded random dwords. A rounded result may
be the host's toward zero or to nearest even; with `f16_nearest`, only to
nearest even. Reciprocals, roots, logarithms and powers are held within a
few steps, sines and cosines as the float ones. The 16-bit integer
operations, `v_pack_b32_f16` and the normalized conversions also fold on
constants to the model's answer. Further cases cover both encodings with
every modifier, sources and results in either half, SDWA's word selections
and fills, `op_sel`, `op_sel_hi`, neg and `neg_hi`, the accumulating forms,
the mixed multiply-adds with sources of both kinds, and halves of floats
about the largest half, the least one and the ties beside 1. Packed sums
with 1/(2π) must give the card's dwords: 0x31183118 or 0x00003118 as
`op_sel_hi` picks, and the float's bits 0x3E22F983 for the integer form;
and an output modifier must scale a sum before clamp takes it. Each
refusal must name its reason.

The scalar memory tests run on WARP and on the card, tidied and untidied,
with a root constant buffer or a root view for reading bound beside the lane
programs' own view. Every lane must store what scalar buffer loads of one,
two, four, eight and sixteen dwords read at constant bytes, across a row's
end, and at bytes a root constant adds to, one dword a call and four; and
what scalar loads read from the constant table at constant and computed
bytes and past its end. Descriptors loaded from a table must make one heap
handle and read the table's start as a user word, with and without raw
twins, and each refusal must name its reason. A heap test picks a buffer
from the heap at a slot a root constant names, the host's stride table
bound beside it, and must read raw dwords where the table gives a buffer
view and a constant buffer's rows where it gives 0. Global loads from the
constant table at a byte each lane's offset adds must read two dwords, a
16-bit field zero-extended and an 8-bit field sign-extended.

The title memory tests run on WARP and on the card with copies of pages
in the host's heap past the copies' base, the memory directory and a
fault list bound. Every lane must store what scalar and global loads read
through a page's copy, 0 from a page without one, which the fault list
then records and nothing else; what a store wrote through a copy for
writing, read back; what a copy only for reading still holds after a
store to it; the old value an atomic sum returns; and what a scalar and a
global load read at a buffer view's address a table holds, its stride
masked away.

The waterfall tests run on WARP and on the card: the console compiler's
loop over the table entry each lane's offset names, a pass narrowing `EXEC`
to the lanes of the first lane's offset, and a loop over descriptors each
lane fetches with global loads, a pass narrowing `EXEC` by 64-bit compares
of the first lane's dwords and keeping the rest by `s_andn2_wrexec` or by
`s_andn2` into `EXEC`, and a loop over the descriptor a compare's mask
picks for each lane of two loaded ones, and a loop over descriptors an if
sets for some lanes over the one every lane holds, joined per lane, both
with their compares combined by AND and `EXEC` saved, narrowed and the rest
kept by an XOR, must leave every lane reading its own entry's texture.

The heap tests run on WARP and on the card, the host's heap holding views
at the slots a descriptor table names. Every lane must store what typed
loads of four channels of floats and of one channel of halves read at the
element its index picks, what a typed store of four channels wrote, read
back two channels at a time through the view for writing, what raw loads
read of a table entry of 16-byte elements at the index and at an immediate
offset, what a raw store wrote, and what scalar and buffer loads read of a
constant buffer at constant and computed bytes. A raw buffer picked from
the heap must be read by each lane at its element, the index counted in the
stride the host's table gives the slot, 16 bytes and 8. A `glc` load
through a table entry for writing must make a program other than the
plain load's, and both must read the same dword. 16-bit typed loads
of four channels and of one, and a 16-bit typed store read back, must
give the halves themselves, two a dword, through views of halves the
host's tables mark as of a float format. Each typed refusal must name its
reason.

The image tests run on WARP and on the card with textures of four floats
in the host's heap. Every lane must store what loads read at its texel of a
2D texture and of a 2D array: four channels, the first and third, four as
halves, at 16-bit coordinates and at level 0 given as an operand; what a
size query of a 2D array gives; and what stores of four floats and of four
halves wrote, read back. On a texture of one 32-bit integer, a lane's
atomics on its texel must each return the old value: a sum, a maximum, a
difference, a compare-swap that swaps and one that misses, and ors of 0
reading it. A counter a lane adds 3 to, sets to 9 by a store of one
channel, a dword or a 16-bit constant, then adds 1 to must return 9 and
read 10. 64-bit atomics must take the validator. Each refusal must name its
reason.

The format tests hold the quotient's float form, on the CPU, to the float
nearest every code of every width the normalized channels divide by but 11
bits. On WARP and on the card, every lane must store what a `tbuffer` load
of each family gives of its element of a raw buffer, against a model of the
formats: every kind of 16-bit pairs, their missing channels and their
halves; 8-bit singles at an odd byte, pairs at a half dword and fours;
16-bit singles and fours; packed 11- and 10-bit floats, 10-bit and 2-bit
channels; and 32-bit channels of one to four dwords. The elements hold
zeros, ones, the edges of 16-bit and 8-bit codes, halves of every class
and a scramble. WARP widens a NaN half to its canonical NaN, where the card
and the console keep its sign and payload, and a NaN channel may read that
there. Each refusal must name its reason.

The stage tests take a vertex program exporting its position and a
parameter row, of which the signature holds two channels, made from its
vertex id, and pixel programs writing a render target from a pair the
hardware interpolates and a provoking vertex's value, one discarding the
lanes a guarded last export leaves out, through the validator tidied and
untidied, a vertex program reading back the first lane of a value alike
in every lane, whose first-lane read of its vertex id is refused, a mesh
group of 32 threads writing three vertices and a triangle through its
prologue, a pixel program counting its host wave's lanes and the lanes
below its own in -1 and in `EXEC`, a vertex program exporting a 16-bit row
alone and a parameter packing two, a pixel program interpolating two
channels of a 16-bit row into the halves of one register and moving a
packing parameter's dword, a pixel program sampling a table's texture
at the level the quad's derivatives give, with a bias and a comparison,
and asking that level, whose level query a vertex program refuses, and a
pixel program writing its front face to colour exports 1 and 0 under a
signature holding targets 0 and 2, where a colour export 2 is refused, and
a pixel program weighing a row with halved barycentrics it reads as data,
and interpolating another while reading its P10, both rows read per
vertex. The layout tests check a row alone, a packing parameter whose
elements behind others follow in it and in the next, and the rows
packing outputs take. Each refusal must name its reason.

The shared memory tests run a group of one 32-lane wave with 512 bytes of
LDS. On WARP and on the card every lane must store what it reads of the
dwords the group wrote before a barrier: its neighbour's dword, pairs at
two offsets and 64 dwords apart, a 128-bit read; bytes and halves read
whole, signed and into either half; what each atomic returns and makes on
a dword of its own, a compare-store, and a counter every lane adds to; 0
for reads past the LDS, where writes are dropped. On the card, what
swizzles in quads and by masks and a back-permute read of other lanes.
Each refusal must name its reason.

The atomic tests run on WARP and on the card with a raw buffer for writing
in the host's heap. Every lane must store the old value each operation
returns with `glc` on a dword of its own and the dword read back after it;
what a compare-swap that matches in alternate lanes returns and makes; the
data an atomic without `glc` leaves alone; what an atomic under an `EXEC`
narrowed to even lanes makes, which odd lanes neither make nor see; and,
adding 1 to one counter, old values that are each count from 0 to 31 once.

The size tests run on WARP and on the card. Every lane must store the
fields of a 2D texture of four levels and of a 2D array of two layers an
image load uses, rebuilt from the host views, the height a bit-field
extract takes from them, a raw buffer's record count over its entry's
stride, and the same sizes of a texture and a buffer nothing uses. Each
refusal must name its reason.

The join tests run on WARP and on the card with two raw buffers in the
host's heap. Every lane must store what it reads through the table entry a
uniform branch loaded, on each side of the branch, and the sum of what it
reads in the two rounds of a loop whose first round loads the second entry
for the next.

The sample tests run on WARP and on the card with a 2D texture of four
levels, a texture of depths and a cube of two levels in the host's heap,
through immediate samplers and a sampler heap of a point and a linear
sampler. Every lane must store what samples give at its texel: points at
its centre at level 0 and at level 1 given as an operand or a bias, a
linear filter at the corner between four texels, an offset of one across
and one up, 16-bit coordinates and halves; a comparison with a quarter,
gathers of one channel at level 0 and of another at level 1 by hand; a
cube's texel on each face, at level 0 and along face gradients two texels
long; 2D samples along gradients, with and without a clamp; and a corner
sampled through the heap sampler a uniform branch loaded, and through the
immediate sampler a uniform branch set, the point one or the linear one; the
same words on both paths make one static sampler. A sampler used plain and
compared takes two slots of the same words. A 4×4×4
volume whose texel (x, y, z) holds (x, 10y, 100z, 1), sampled at level 0
through the colour-grading sampler at four points, must give the
trilinear value within 1% of 1 plus its size both through the sampler and
filtered by hand, the hand-filtered program larger and its static sampler
the same. Each refusal must name its reason.

The lane tests run where the host's waves have 32 lanes, the card here.
Every lane must store what a lane write left in it, the bits of a mask
below it counted, and what lane reads gave: of a lane an SGPR or a constant
names, of the wave's first lane, and of the first lane `EXEC` holds after a
`v_cmpx`; and what masks read as numbers give: a compare's mask moved to a
VGPR and its bits counted, an empty mask's count, the SCC of a save of
`EXEC`, and the saved `EXEC`. A program reading other lanes must ask for
waves of 32 lanes and one in waves of 64 must be refused.

The quad tests draw a pixel program over a target of 16 by 8 pixels on
WARP and on the card, a lowered vertex program's triangle covering it,
each pixel storing blocks of four VGPRs at its place in a root view. Every
pixel, in console waves of 64 lanes and of 32, must read the pixel of its
quad that each DPP quad permutation and quad-local swizzle names for its
place: across x, across y, on the diagonal, mixed distances, one lane for
all and each its own. Under a guard holding the left column of each quad, a
swizzle reading the right column must give 0. A mesh program's quad-local
swizzle and permutation take the validator; a swizzle leaving the quad is
refused.

The shuffle tests run there too, against a model of the ISA under `EXEC`
masks a compare narrows to every lane, alternate lanes, the upper row, the
first lane and none. Every lane must store what both permlanes give for
five selectors, fetching inactive lanes or not, with bound control or not;
and what DPP moves give for each row pattern, bound and unbound, with row
and bank masks and fetching inactive lanes, a sum of a lane's value and its
row neighbour's, and reversals of groups of 8. Each refusal must name its
reason.

The double tests hold the float `v_cvt_f32_f64` makes of each lane's two
doubles to the nearest one, on WARP and on the card and folded on
constants. The doubles are zeros and subnormal doubles, the ties beside 1,
the largest float and the tie past it, infinities and NaNs with payloads,
the edges of the subnormal floats, ties with and without a lower bit for
every exponent that makes a subnormal float, then random doubles about the
floats' range. Further cases cover both encodings, a pair starting on an
odd register, the sign modifiers, each output modifier and clamp on doubles
whose floats stay normal, the inline constants and a literal, and the two
refusals.

The compare tests hold each lane's bit of every compare to a model of the
ISA, read back through a `v_cndmask_b32` select by the mask, on WARP and on
the card. Every test of each kind runs in the short encoding, the long one
with modifiers and `op_sel`, and SDWA with selections, signs and an SGPR
destination, over every pair from a pool of edge values: zeros of both
signs, extremes, infinities, NaNs quiet and signalling, subnormals, the
integers about each sign and width. A class test meets a value of every
class with each class's bit alone, all of them, none and only bits above
them. WARP flushes subnormal floats as a float compare reads them, so a run
may give the bit of the flushed operands where that differs. Further cases
cover constant sources and masks, `v_cmpx` narrowing `EXEC` with `EXEC`
saved and restored, a compare under a narrowed `EXEC`, a store guarded by
two `v_cmpx`, and, folded only, masks in a wave of 64 lanes. Integer and
class compares fold on constants to the model's bit; float compares fold
where no modifier changes a sign, as the host's absolute value and negation
do not fold, and a half widened does not fold. Each refusal must name its
reason.
