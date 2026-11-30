//! Console data layouts: how the console GPU tiles textures in memory and
//! what each format stores, and the BCPack packing of block-compressed
//! textures. The graphics device and the console's texture layout library
//! both size and address textures here; storage requests unpack BCPack.

pub mod bcpack;
pub mod format;
pub mod gfx;
pub mod layout;
mod patterns;
pub mod swizzle;
pub mod texture;

pub use format::{Format, format};
pub use layout::{Desc, Error, Layout, Mip, Tail};
pub use swizzle::{Dimension, Order, Pipes, Swizzle};
pub use texture::{Plane, Texture, TextureDesc, swizzle_for};
