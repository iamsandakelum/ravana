//! Draws and dispatches, spec 06 3.6 to 3.10: what a draw or dispatch
//! binds on the PC list, run on the card. So far the parts that stand on
//! their own: rectangle lists expanded on the CPU, thread-counted and mesh
//! dispatches, table plans of translated shaders, the entries of a table
//! its program reads walked in order and those its list makes words for,
//! the pieces of tables made afresh,
//! indirect layouts with their command signatures, the
//! clamp that bounds indirect arguments on the card and its pass that
//! bounds many executions' at once, the user data a
//! stage is given, the binder that sets them, render targets, the draws
//! and dispatches run on the card through them, the texture passes ahead
//! of draws, the scratch memory of PC lists the processor fills, and the
//! pick backlog of slots shaders may pick by index with its table stamps,
//! footprints and heap texture pass, the memory notices that make its
//! slots due and texture memory away from them, what a bind sets where
//! the title gave nothing, the trail of numbered operations a lost
//! device is told by, the calls dropped, counted by why, and the fill
//! light for the bounced light the title's rays find nothing for while
//! no structure is built for them, the tessellation pass's mesh records
//! made whole, the console's quad sample mask, which fades levels of
//! detail into each other, runs of indirect executions of one pipeline
//! recorded as one, the readout of the game's interface composite, what a
//! PC list was given last of the bind state, so a bind sends only what
//! changed, the staged slots a list readied, so it readies each once, the
//! barrier the title leaves out before its exposure
//! histogram's sums, the full barriers an AMD card puts around the light
//! gathers that trace the host's structures, what a draw binds for programs
//! reading buffers and textures through their records, and, for diagnosis,
//! a full barrier before the title's calls and a count of the null views
//! programs read.

pub mod away;
pub mod backlog;
pub mod bake;
pub mod barrier_every;
pub mod batch;
pub mod binder;
pub mod buffers;
pub mod canvas;
pub mod census;
pub mod clamp;
pub mod clamped;
pub mod constants;
pub mod dispatch;
pub mod drops;
pub mod exposure;
pub mod fill_light;
pub mod fold;
pub mod footprints;
pub mod gathers;
pub mod heap_pass;
pub mod images;
pub mod indirect;
pub mod kept_tables;
pub mod listing;
pub mod lists;
pub mod mesh_records;
pub mod notices;
pub mod null_reads;
pub mod past_title;
pub mod plan;
pub mod primitive;
pub mod quad_mask;
pub mod reads;
pub mod records;
pub mod run;
pub mod runs;
pub mod scratch;
pub mod seen;
pub mod sent;
pub mod shader_events;
pub mod stamps;
pub mod stand_ins;
pub mod tables;
pub mod tallies;
pub mod targets;
pub mod trail;
pub mod words;
