//! rpf2glb core library: GTA V RPF7 archive reading, RSC7 resources, YTD textures,
//! YFT vehicle fragments and glTF 2.0 binary (.glb) export.
//!
//! The library is UI-agnostic; the `RPF2GLB` binary layers an eframe/three-d UI on top.

pub mod branding;
pub mod core;

pub use crate::core::*;
