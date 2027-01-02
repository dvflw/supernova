//! Supernova control plane.
//!
//! This crate is the Laravel for Rust application that serves the dashboard,
//! the public API, GitHub webhooks and (later) the MCP endpoint. The pieces
//! that run tenant workloads live behind the runtime driver described in
//! `docs/architecture.md`.

pub mod alert_channels;
pub mod alerts;
mod app;
pub mod backups;
pub mod bugsink;
pub mod build;
pub mod build_cache;
pub mod capacity;
pub mod certificates;
pub mod cloud;
pub mod cloudflare;
pub mod connections;
pub mod console;
pub mod databases;
pub mod deploy_status;
pub mod deploy_steps;
pub mod digitalocean;
pub mod dns_drift;
pub mod dns_lookup;
pub mod dotenv;
pub mod edge_policy;
pub mod first_deploy;
pub mod github;
pub mod hosting;
pub mod http;
pub mod image_scans;
pub mod installer;
pub mod integrations;
pub mod logs;
pub mod machines;
pub mod mail;
pub mod mailer;
pub mod mcp;
pub mod metrics;
pub mod microvm;
pub mod models;
pub mod oauth;
pub mod overview;
pub mod page_text;
pub mod pr_comments;
mod public_web;
pub mod redirects;
mod routes;
pub mod runtime;
pub mod setup;
pub mod site_rules;
pub mod site_services;
pub mod spaces;
pub mod static_host;
pub mod stopping;
pub mod storage;
pub mod support;
pub mod testing;
pub mod this_server;
pub mod traffic;
pub mod two_factor;
pub mod umami;
pub mod uptime;
pub mod version;
pub mod vitals;
pub mod watch_paths;
pub mod workflows;

pub use app::configure;
