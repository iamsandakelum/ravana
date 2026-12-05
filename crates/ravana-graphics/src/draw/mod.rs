//! Draws and dispatches, spec 06 3.6 to 3.10: what a draw or dispatch
//! binds on the PC list, run on the card. So far the parts that stand on
//! their own: rectangle lists expanded on the CPU, thread-counted and mesh
//! dispatches, table plans of translated shaders, the pieces of tables
//! made afresh, indirect layouts with their command signatures, and the
//! clamp that bounds indirect arguments on the card, the user data a
//! stage is given, the binder that sets them, render targets, the draws
//! and dispatches run on the card through them, the texture passes ahead
//! of draws, the scratch memory of PC lists the processor fills, and the
//! pick backlog of slots shaders may pick by index with its table stamps,
//! footprints and heap texture pass, the memory notices that make its
//! slots due and texture memory away from them, what a bind sets where
//! the title gave nothing, the trail of numbered operations a lost device
//! is told by, and the fill light for the bounced light the title's rays
//! find nothing for while no structure is built for them.

pub mod away;
pub mod backlog;
pub mod bake;
pub mod binder;
pub mod buffers;
pub mod clamp;
pub mod dispatch;
pub mod fill_light;
pub mod footprints;
pub mod heap_pass;
pub mod indirect;
pub mod notices;
pub mod plan;
pub mod primitive;
pub mod run;
pub mod scratch;
pub mod stamps;
pub mod stand_ins;
pub mod tables;
pub mod targets;
pub mod trail;
pub mod words;
