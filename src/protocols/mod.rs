//! ESSENTIAL PROCESS:
//! Protocols module namespace exposing serialized Cap'n Proto schemas and
//! incoming TCP/gRPC frame decoding handlers for log-server.
//!
//! DATA FLOW:
//! 1. Submodules expose Cap'n Proto readers and protocol message handlers.
//!
//! KEY PARAMETERS:
//! - capnp: Cap'n Proto compiled logger schemas.
//! - handlers: Handshake parser and TCP/gRPC ingestion translators.

pub mod capnp;
pub mod handlers;
