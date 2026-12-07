//! ESSENTIAL PROCESS:
//! Log Server main executable entry point. Bootstraps the distributed runtime,
//! resolves network addresses via microservice-toolbox, and starts the LogServer
//! TCP and gRPC logging daemons.
//!
//! DATA FLOW:
//! 1. Runtime environment -> resolve_config_profile() -> load_config(profile)
//! 2. resolve_service_addrs() + Config::new() -> LogServer::new_with_config() -> run()
//!
//! KEY PARAMETERS:
//! - production.yaml / standalone.yaml: Listen host/port (TCP) and grpc_ip/grpc_port (gRPC).
//! - CONFIG_PROFILE / DOCKER_ENV: Active configuration profile selection.

use std::sync::Arc;

use microservice_toolbox::config::loader::AppConfig;

use log_server::config::{
    parse_fsync_config,
    parse_max_connections_config,
    resolve_config_profile,
    resolve_service_addrs,
    Config,
};
use log_server::utils::terminal_ui::print_internal_log;
use log_server::{line_str, LogServer};

//-----------------------------------------------------------------------------------------------

fn main() {
    let profile = resolve_config_profile();
    let ac = match microservice_toolbox::config::load_config(&profile) {
        Ok(ac) => ac,
        Err(e) => {
            print_internal_log(
                "CRITICAL",
                "log_server",
                "main.rs",
                "main",
                line_str!(),
                &format!("Error loading configuration: {e}"),
            );
            std::process::exit(1);
        }
    };

    let name = ac.cli_args.name.as_deref().unwrap_or("log_server");
    let identity = name.to_string();
    let version = ac.get_version();
    if version.trim().is_empty() {
        print_internal_log(
            "CRITICAL",
            &identity,
            "main.rs",
            "main",
            line_str!(),
            "Fatal: AppConfig::get_version() returned empty string (missing VERSION.txt)",
        );
        std::process::exit(1);
    }

    let endpoints = match resolve_service_addrs(&ac, name) {
        Ok(addrs) => addrs,
        Err(e) => {
            print_internal_log("CRITICAL", &identity, "main.rs", "main", line_str!(), &e);
            std::process::exit(1);
        }
    };

    print_internal_log(
        "INFO",
        &identity,
        "main.rs",
        "main",
        line_str!(),
        &format!(
            "starting log server (version {}) with profile: {}",
            version,
            ac.profile
        ),
    );

    let enable_grpc = true;
    print_internal_log(
        "INFO",
        &identity,
        "main.rs",
        "main",
        line_str!(),
        "Log Bridge enabled",
    );

    let fsync_enabled = parse_fsync_config(&ac);
    let max_connections = parse_max_connections_config(&ac);
    let local_tls = ac.get_local_tls_config(name);
    let tls_mode = ac
        .get_value("local.tls.mode")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("BASTIEN_TLS_MODE").ok())
        .unwrap_or_else(|| "auto".to_string());

    let config = Config::new(
        &identity,
        &endpoints.tcp.host,
        endpoints.tcp.port,
        endpoints.grpc.port,
    )
    .with_version(&version)
    .with_grpc_host(&endpoints.grpc.host)
    .with_sync_on_flush(fsync_enabled)
    .with_max_connections(max_connections)
    .with_local_tls(local_tls)
    .with_tls_mode(&tls_mode);

    if let Err(e) = run_server(config, Arc::new(ac), enable_grpc) {
        print_internal_log(
            "ERROR",
            &identity,
            "main.rs",
            "main",
            line_str!(),
            &format!("server starting failed - {e}"),
        );
        std::process::exit(1);
    }
}

//-----------------------------------------------------------------------------------------------

fn run_server(
    config: Config,
    app_config: Arc<AppConfig>,
    enable_grpc: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Runtime::new()?;

    runtime.block_on(async {
        let server = LogServer::new_with_config(config, enable_grpc, Some(app_config)).await?;
        server.run().await
    })
}
