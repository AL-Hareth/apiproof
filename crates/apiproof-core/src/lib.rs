//! Core library for apiproof.
//!
//! Holds the collection model, lint, JSONPath, templating, assertions and the
//! runner. This crate never prints and has no CLI code, so other front ends
//! (the CLI today, an MCP server later) can reuse it. See `docs/SPEC.md` for
//! the file formats it reads and writes.
//!
//! Collections are stored as the loaded `serde_json::Value` tree, which is
//! what gets written back; [`model`] parses a typed view of it.

pub mod assert;
pub mod check;
pub mod clock;
pub mod config;
pub mod diagnostic;
pub mod diff;
pub mod execute;
pub mod http;
pub mod init;
pub mod json;
pub mod jsonpath;
pub mod lint;
pub mod matcher;
pub mod model;
pub mod positions;
pub mod record;
pub mod redact;
pub mod report;
pub mod runlog;
pub mod runner;
pub mod safety;
pub mod save;
pub mod site;
pub mod vars;

pub use diagnostic::{Diagnostic, Severity};

/// The apiproof version, taken from the workspace manifest.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
