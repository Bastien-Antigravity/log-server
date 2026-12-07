//! ESSENTIAL PROCESS:
//! Log server configuration structure holding host, TCP socket port, gRPC port,
//! and dynamic hardware durability barrier (fsync) configuration.
//!
//! DATA FLOW:
//! 1. CLI / Environment / standalone.yaml -> Config::new() -> parse_fsync_config()
//! 2. Config injected into TCP and gRPC Server components and LogWriter
//!
//! KEY PARAMETERS:
//! - name: Service name (default "log_server").
//! - host: Network bind address for TCP server.
//! - port: TCP socket port.
//! - grpc_host: Network bind address for gRPC bridge.
//! - grpc_port: gRPC bridge port.
//! - sync_on_flush: Atomic hardware durability barrier (default false: OS page cache).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use microservice_toolbox::config::loader::AppConfig;
use microservice_toolbox::config::LocalTLSConfig;

pub const DEFAULT_MAX_CONNECTIONS: usize = 1024;

/// Server configuration
#[derive(Clone)]
pub struct Config {
    pub name: String,
    pub version: String,
    pub host: String,
    pub port: u16,
    pub grpc_host: String,
    pub grpc_port: u16,
    pub sync_on_flush: Arc<AtomicBool>,
    pub max_connections: usize,
    pub local_tls: LocalTLSConfig,
    pub tls_mode: String,
}

//-----------------------------------------------------------------------------------------------

impl Config {
    /// Create new server configuration resolving version strictly from VERSION.txt via microservice-toolbox
    pub fn new(name: &str, host: &str, port: u16, grpc_port: u16) -> Self {
        Self {
            name: name.to_string(),
            version: microservice_toolbox::version::get_version(),
            host: host.to_string(),
            port,
            grpc_host: host.to_string(),
            grpc_port,
            sync_on_flush: Arc::new(AtomicBool::new(false)),
            max_connections: DEFAULT_MAX_CONNECTIONS,
            local_tls: LocalTLSConfig::default(),
            tls_mode: "auto".to_string(),
        }
    }

    //-----------------------------------------------------------------------------------------------

    /// Set authoritative service version resolved via AppConfig::get_version()
    pub fn with_version(mut self, version: &str) -> Self {
        self.version = version.to_string();
        self
    }

    //-----------------------------------------------------------------------------------------------

    /// Override the gRPC bind host verbatim
    pub fn with_grpc_host(mut self, grpc_host: &str) -> Self {
        self.grpc_host = grpc_host.to_string();
        self
    }

    //-----------------------------------------------------------------------------------------------

    /// Configure maximum concurrent TCP connections permitted by TcpServer
    pub fn with_max_connections(mut self, max_connections: usize) -> Self {
        self.max_connections = max_connections.max(1);
        self
    }

    //-----------------------------------------------------------------------------------------------

    /// Configure service-private X.509 TLS/mTLS files for dual-mode auto-hello TcpServer
    pub fn with_local_tls(mut self, local_tls: LocalTLSConfig) -> Self {
        self.local_tls = local_tls;
        self
    }

    //-----------------------------------------------------------------------------------------------

    /// Configure TLS enforcement mode ("auto", "remote_only", "strict", "disabled")
    pub fn with_tls_mode(mut self, tls_mode: &str) -> Self {
        let trimmed = tls_mode.trim().to_ascii_lowercase();
        self.tls_mode = if trimmed.is_empty() {
            "auto".to_string()
        } else {
            trimmed
        };
        self
    }

    //-----------------------------------------------------------------------------------------------

    /// Configure hardware durability barrier (fsync)
    pub fn with_sync_on_flush(self, enabled: bool) -> Self {
        self.sync_on_flush.store(enabled, Ordering::SeqCst);
        self
    }

    //-----------------------------------------------------------------------------------------------

    /// Dynamic runtime toggle for hardware durability barrier (fsync)
    pub fn set_sync_on_flush(&self, enabled: bool) {
        self.sync_on_flush.store(enabled, Ordering::Relaxed);
    }

    //-----------------------------------------------------------------------------------------------

    /// Query current hardware durability barrier state
    pub fn is_sync_on_flush(&self) -> bool {
        self.sync_on_flush.load(Ordering::Relaxed)
    }
}

//-----------------------------------------------------------------------------------------------

/// Helper to parse fsync durability setting from AppConfig or environment
pub fn parse_fsync_config(ac: &AppConfig) -> bool {
    let capability = ac
        .cli_args
        .name
        .as_deref()
        .unwrap_or("log_server")
        .replace('-', "_");

    if let Some(val) = ac
        .get_value(&format!("capabilities.{capability}.fsync"))
        .or_else(|| ac.get_value("capabilities.log_server.fsync"))
    {
        if let Some(b) = val.as_bool() {
            return b;
        }
        if let Some(s) = val.as_str() {
            let s = s.trim().to_lowercase();
            return s == "true" || s == "1" || s == "yes";
        }
        if let Some(n) = val.as_i64() {
            return n == 1;
        }
    }

    if let Ok(env_val) = std::env::var("LS_FSYNC") {
        let s = env_val.trim().to_lowercase();
        return s == "true" || s == "1" || s == "yes";
    }

    false
}

//-----------------------------------------------------------------------------------------------

/// Helper to parse max concurrent TCP connections from AppConfig or LS_MAX_CONNECTIONS env
pub fn parse_max_connections_config(ac: &AppConfig) -> usize {
    let capability = ac
        .cli_args
        .name
        .as_deref()
        .unwrap_or("log_server")
        .replace('-', "_");

    if let Some(val) = ac
        .get_value(&format!("capabilities.{capability}.max_connections"))
        .or_else(|| ac.get_value("capabilities.log_server.max_connections"))
    {
        if let Some(n) = val.as_u64().filter(|&n| n > 0) {
            return n as usize;
        }
        if let Some(s) = val.as_str() {
            if let Ok(parsed) = s.trim().parse::<usize>() {
                if parsed > 0 {
                    return parsed;
                }
            }
        }
    }

    if let Ok(env_val) = std::env::var("LS_MAX_CONNECTIONS") {
        if let Ok(parsed) = env_val.trim().parse::<usize>() {
            if parsed > 0 {
                return parsed;
            }
        }
    }

    DEFAULT_MAX_CONNECTIONS
}

//-----------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_new() {
        let config = Config::new("test-server", "127.0.0.1", 9000, 9001);
        assert_eq!(config.name, "test-server");
        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.port, 9000);
        assert_eq!(config.grpc_host, "127.0.0.1");
        assert_eq!(config.grpc_port, 9001);
        assert!(!config.is_sync_on_flush());
    }

    #[test]
    fn test_config_with_grpc_host() {
        let config = Config::new("test-server", "127.0.0.1", 9000, 9001).with_grpc_host("log-server");
        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.grpc_host, "log-server");
        assert_eq!(config.grpc_port, 9001);
    }

    #[test]
    fn test_config_fsync_toggle_on_the_fly() {
        let config = Config::new("test-server", "127.0.0.1", 9000, 9001);
        assert!(!config.is_sync_on_flush());

        // Toggle on the fly
        config.set_sync_on_flush(true);
        assert!(config.is_sync_on_flush());

        // Cloned config shares the same atomic state
        let cloned = config.clone();
        assert!(cloned.is_sync_on_flush());

        cloned.set_sync_on_flush(false);
        assert!(!config.is_sync_on_flush());
    }

    #[test]
    fn test_parse_fsync_config_defaults() {
        let ac_empty = AppConfig::default();
        assert!(!parse_fsync_config(&ac_empty));
    }
}
