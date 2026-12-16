//! Supernova control plane.
//!
//! This crate is the Laravel for Rust application that serves the dashboard,
//! the public API, GitHub webhooks and (later) the MCP endpoint. The pieces
//! that run tenant workloads live behind the runtime driver described in
//! `docs/architecture.md`.

mod app;
pub mod build;
pub mod cloudflare;
pub mod console;
pub mod dns_drift;
pub mod github;
pub mod http;
pub mod mail;
pub mod models;
mod routes;
pub mod sendgrid;
pub mod runtime;
pub mod static_host;
pub mod support;
pub mod testing;
pub mod two_factor;
pub mod version;
pub mod workflows;

pub use app::configure;
