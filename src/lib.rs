//! Supernova control plane.
//!
//! This crate is the Laravel for Rust application that serves the dashboard,
//! the public API, GitHub webhooks and (later) the MCP endpoint. The pieces
//! that run tenant workloads live behind the runtime driver described in
//! `docs/architecture/README.md`.

mod app;
pub mod http;
mod routes;
pub mod testing;

pub use app::configure;
