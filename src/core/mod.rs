//! Core, UI-independent conversion pipeline.

pub mod assets;
pub mod crypto;
pub mod error;
pub mod glb;
pub mod hash;
pub mod import;
pub mod modkit;
pub mod optimize;
pub mod paint;
pub mod rpf;
pub mod rsc7;
pub mod scene;
pub mod source;
pub mod vehicle;
pub mod yft;
pub mod ytd;

#[doc(hidden)]
pub mod testkit;

pub use error::{CoreError, Result};
