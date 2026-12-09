#![forbid(unsafe_code)]
//! `sona` — Pure-Rust, zero-dependency declarative procedural audio, SFX & music
//! synthesis engine built for AI agents (CLI + MCP Server + Visual Proof + Web Studio).

pub mod analysis;
pub mod dsl;
pub mod dsp;
pub mod json;
pub mod mcp;
pub mod png;
pub mod presets;
pub mod studio_server;
pub mod wav;
