//! ESSENTIAL PROCESS:
//! Configuration module namespace exposing settings and endpoint resolution
//! utilities for log-server.
//!
//! DATA FLOW:
//! 1. Re-exports Config, fsync/connection parsers, and ServiceEndpoints resolution.
//!
//! KEY PARAMETERS:
//! - settings: Core server configuration struct and capability parsers.
//! - endpoints: Network address resolution and profile discovery helpers.

pub mod endpoints;
pub mod settings;

pub use endpoints::*;
pub use settings::*;
