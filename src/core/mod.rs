//! ESSENTIAL PROCESS:
//! Core server components and business logic module namespace.
//!
//! DATA FLOW:
//! 1. Aggregates log orchestrator, FIFO writer, formatters, ring buffer, and contracts.
//!
//! KEY PARAMETERS:
//! - log_server, log_writer, log_formatter, ring_buffer, transactional_writer, contracts.

pub mod contracts;
pub mod log_formatter;
pub mod log_server;
pub mod log_writer;
pub mod ring_buffer;
pub mod transactional_writer;

#[cfg(test)]
mod reorder_test;
