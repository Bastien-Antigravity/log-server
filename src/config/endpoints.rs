//! ESSENTIAL PROCESS:
//! Resolves configured TCP and gRPC network endpoints verbatim from AppConfig
//! and selects the active configuration profile from environment flags.
//!
//! DATA FLOW:
//! 1. resolve_config_profile() -> profile name ("standalone" | "production" | CONFIG_PROFILE)
//! 2. resolve_service_addrs(&AppConfig, name) -> validated ServiceEndpoints (tcp + grpc)
//!
//! KEY PARAMETERS:
//! - CONFIG_PROFILE / DOCKER_ENV: Runtime environment selectors for profile resolution.
//! - Endpoint / ServiceEndpoints: Parsed host and u16 port pairs without silent fallbacks.

use microservice_toolbox::config::loader::AppConfig;

//-----------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ServiceEndpoints {
    pub tcp: Endpoint,
    pub grpc: Endpoint,
}

//-----------------------------------------------------------------------------------------------

/// Resolve TCP and gRPC endpoints verbatim from `AppConfig`.
pub fn resolve_service_addrs(ac: &AppConfig, name: &str) -> Result<ServiceEndpoints, String> {
    let capability = name.replace('-', "_");

    let listen_addr = ac
        .get_listen_addr(name)
        .or_else(|_| ac.get_listen_addr(&capability))
        .map_err(|e| format!("failed to resolve TCP listen address for '{name}': {e}"))?;

    let grpc_listen_addr = ac
        .get_grpc_listen_addr(name)
        .or_else(|_| ac.get_grpc_listen_addr(&capability))
        .map_err(|e| format!("failed to resolve gRPC listen address for '{name}': {e}"))?;

    Ok(ServiceEndpoints {
        tcp: parse_host_port(&listen_addr)?,
        grpc: parse_host_port(&grpc_listen_addr)?,
    })
}

//-----------------------------------------------------------------------------------------------

/// Parse a `host:port` (or `[ipv6]:port`) endpoint string verbatim without silent fallbacks.
pub fn parse_host_port(addr: &str) -> Result<Endpoint, String> {
    let trimmed = addr.trim();
    let (raw_host, raw_port) = trimmed
        .rsplit_once(':')
        .ok_or_else(|| format!("missing ':port' in configured address '{trimmed}'"))?;

    let host = raw_host.trim();
    if host.is_empty() {
        return Err(format!("empty host in configured address '{trimmed}'"));
    }

    let port = raw_port
        .trim()
        .parse::<u16>()
        .map_err(|e| format!("invalid port in configured address '{trimmed}': {e}"))?;

    Ok(Endpoint {
        host: host.to_string(),
        port,
    })
}

//-----------------------------------------------------------------------------------------------

/// Resolves the configuration profile based on `CONFIG_PROFILE` or runtime environment (`DOCKER_ENV=true`).
pub fn resolve_config_profile() -> String {
    if let Ok(profile) = std::env::var("CONFIG_PROFILE") {
        let trimmed = profile.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    let in_docker = std::env::var("DOCKER_ENV")
        .map(|v| v == "true")
        .unwrap_or(false);

    if in_docker {
        return "production".to_string();
    }

    "standalone".to_string()
}

//-----------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_host_port_preserves_host_verbatim() {
        assert_eq!(
            parse_host_port("log-server:19021").unwrap(),
            Endpoint {
                host: "log-server".to_string(),
                port: 19021,
            }
        );
        assert_eq!(
            parse_host_port("127.0.0.2:19020").unwrap(),
            Endpoint {
                host: "127.0.0.2".to_string(),
                port: 19020,
            }
        );
        assert_eq!(
            parse_host_port("[::1]:19021").unwrap(),
            Endpoint {
                host: "[::1]".to_string(),
                port: 19021,
            }
        );
        assert!(parse_host_port(":19021").is_err());
        assert!(parse_host_port("log-server").is_err());
        assert!(parse_host_port("log-server:bad").is_err());
    }

    //-----------------------------------------------------------------------------------------------

    #[test]
    fn test_resolve_service_addrs_preserves_distinct_grpc_host() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("log_server_main_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg_path = dir.join("production.yaml");
        std::fs::write(
            &cfg_path,
            "capabilities:\n  log_server:\n    ip: 127.0.0.1\n    port: '19020'\n    grpc_ip: log-server\n    grpc_port: '19021'\n",
        )
        .expect("write temp config");

        let prev_cfg_path = std::env::var_os("CONFIG_PATH");
        let prev_cfg_mode = std::env::var_os("CONFIG_MODE");
        std::env::set_var("CONFIG_PATH", &cfg_path);
        std::env::set_var("CONFIG_MODE", "LOCAL_ONLY");
        let ac = microservice_toolbox::config::load_config("production").expect("load temp config");
        match prev_cfg_path {
            Some(v) => std::env::set_var("CONFIG_PATH", v),
            None => std::env::remove_var("CONFIG_PATH"),
        }
        match prev_cfg_mode {
            Some(v) => std::env::set_var("CONFIG_MODE", v),
            None => std::env::remove_var("CONFIG_MODE"),
        }
        let _ = std::fs::remove_dir_all(&dir);

        let endpoints = resolve_service_addrs(&ac, "log-server").expect("resolve log_server addrs");
        assert_eq!(endpoints.tcp.host, "127.0.0.1");
        assert_eq!(endpoints.tcp.port, 19020);
        assert_eq!(endpoints.grpc.host, "log-server");
        assert_eq!(endpoints.grpc.port, 19021);
    }

    //-----------------------------------------------------------------------------------------------

    #[test]
    fn test_resolve_service_addrs_fails_fast_when_missing() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("log_server_main_missing_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg_path = dir.join("empty.yaml");
        std::fs::write(&cfg_path, "{}\n").expect("write empty temp config");

        let prev_cfg_path = std::env::var_os("CONFIG_PATH");
        std::env::set_var("CONFIG_PATH", &cfg_path);
        let ac = microservice_toolbox::config::load_config("empty").expect("load empty config");
        match prev_cfg_path {
            Some(v) => std::env::set_var("CONFIG_PATH", v),
            None => std::env::remove_var("CONFIG_PATH"),
        }
        let _ = std::fs::remove_dir_all(&dir);

        assert!(resolve_service_addrs(&ac, "log_server").is_err());
    }
}
