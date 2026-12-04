//! apiproof docs viewer (docs/SPEC.md §15): the UI assets from `ui/`,
//! embedded at compile time, a small HTTP server on
//! `tokio::net::TcpListener` for `apiproof serve`, and the static export for
//! `apiproof build`.
//!
//! The data comes from [`apiproof_core::site`]; this crate only serves and
//! writes it.

pub mod assets;
pub mod export;
pub mod server;

pub use export::{BuildReport, build_static};
pub use server::{Server, bind};
