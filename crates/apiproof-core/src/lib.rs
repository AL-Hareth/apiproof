//! Core library for apiproof.
//!
//! Holds the collection model, lint, JSONPath, templating, assertions and the
//! runner. This crate never prints and has no CLI code, so other front ends
//! (the CLI today, an MCP server later) can reuse it. See `docs/SPEC.md` for
//! the file formats it reads and writes.

/// The apiproof version, taken from the workspace manifest.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
