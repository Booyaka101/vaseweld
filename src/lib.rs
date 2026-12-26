pub mod bgcode;
#[cfg(not(target_arch = "wasm32"))]
pub mod cli;
pub mod compat;
pub mod error;
#[cfg(not(target_arch = "wasm32"))]
pub mod files;
pub mod parser;
#[cfg(not(target_arch = "wasm32"))]
pub mod preflight;
pub mod preview;
#[cfg(not(target_arch = "wasm32"))]
pub mod slicer;
pub mod threemf;
pub mod validate;
#[cfg(target_arch = "wasm32")]
pub mod wasm;
pub mod weld;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
