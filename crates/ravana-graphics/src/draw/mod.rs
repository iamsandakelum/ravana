//! Draws and dispatches, spec 06 3.6 to 3.10: what a draw or dispatch
//! binds on the PC list, run on the card. So far the parts that stand on
//! their own: rectangle lists expanded on the CPU, thread-counted and mesh
//! dispatches, table plans of translated shaders, the pieces of tables
//! made afresh, indirect layouts with their command signatures, and the
//! clamp that bounds indirect arguments on the card, the user data a
//! stage is given, the binder that sets them, render targets, the draws
//! and dispatches run on the card through them, the texture passes ahead
//! of draws, and the scratch memory of PC lists the processor fills.

pub mod bake;
pub mod binder;
pub mod buffers;
pub mod clamp;
pub mod dispatch;
pub mod indirect;
pub mod plan;
pub mod primitive;
pub mod run;
pub mod scratch;
pub mod tables;
pub mod targets;
pub mod words;
