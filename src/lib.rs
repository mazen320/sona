#![forbid(unsafe_code)]
//! `sona` — Pure-Rust, zero-dependency declarative procedural audio, SFX & music
//! synthesis engine built for AI agents (CLI + MCP Server + WASM + Visual Proof + Web Studio).

pub mod analysis;
pub mod ddsp;
pub mod decompile;
pub mod dsl;
pub mod dsp;
pub mod json;
pub mod judge;
pub mod machine;
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp;
#[cfg(not(target_arch = "wasm32"))]
pub mod pack;
pub mod png;
pub mod presets;
pub mod reverse;
#[cfg(not(target_arch = "wasm32"))]
pub mod studio_server;
pub mod wav;
