//! ESSENTIAL PROCESS:
//! Log Server library root crate. Defines module boundaries and clean public
//! exports for centralized Cap'n Proto TCP and tonic gRPC logging services.
//!
//! DATA FLOW:
//! 1. Ingestors (TCP / gRPC) -> protocols::handlers -> LogPacket
//! 2. MPSC FIFO Channel -> Single-Authority core::LogWriter Task
//! 3. LogWriter Task -> Transactional Disk Persistence (_main.log) & LogRingBuffer
//!
//! KEY PARAMETERS:
//! - config, core, models, protocols, servers, transport, utils.

pub mod config;
pub mod core;
pub mod models;
pub mod protocols;
pub mod servers;
pub mod transport;
pub mod utils;

// Re-export main components
pub use config::Config;
pub use core::log_server::LogServer;
pub use core::log_writer::{LogWriter, WriterConfig};

#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
