//! Draws and dispatches, spec 06 3.6 to 3.10: what a draw or dispatch
//! binds on the PC list, run on the card. So far the parts that stand on
//! their own: rectangle lists expanded on the CPU, thread-counted and mesh
//! dispatches, table plans of translated shaders, the pieces of tables
//! made afresh, and indirect layouts with their command signatures.

pub mod dispatch;
pub mod indirect;
pub mod plan;
pub mod primitive;
pub mod tables;
