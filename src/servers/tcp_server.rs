//! ESSENTIAL PROCESS:
//! High-throughput TCP server handling SafeSocket-framed Cap'n Proto log streams
//! from universal-logger instances across the microservice ecosystem.
//!
//! DATA FLOW:
//! 1. TCP Stream -> SafeSocket framing -> Cap'n Proto deserialization
//! 2. LogEntry -> LogPacket -> writer_tx (sequenced authoritatively in LogWriter)
//!
//! KEY PARAMETERS:
//! - host / port: Socket bind address (default 0.0.0.0:9020).
//! - writer_tx: Channel to single-authority FIFO async file writer task.

use crate::models::log_packet::LogPacket;
use std::sync::Arc;
use std::time::Instant;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Semaphore};
use tokio::task::JoinSet;
use tokio::time::{timeout, Duration};

use crate::config::config::Config;
use crate::core::protocol_handlers::{handle_tcp_message, identify_client_from_handshake};
use crate::line_str;
use crate::transport::safe_socket::SafeSocket;
use crate::utils::terminal_ui::print_internal_log;

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// TCP server for Cap'n Proto log messages
pub struct TcpServer {
    config: Config,
}

// -----------------------------------------------------------------------------

impl TcpServer {
    /// Create new TCP server
    pub fn new(config: &Config) -> Self {
        Self {
            config: config.clone(),
        }
    }

    /// Get server name
    pub fn name(&self) -> &str {
        &self.config.name
    }

    // -----------------------------------------------------------------------------

    /// Detect containerized execution from DOCKER_ENV or CONTAINER env markers
    pub fn is_docker_runtime() -> bool {
        std::env::var("DOCKER_ENV").ok().as_deref() == Some("true")
            || std::env::var("CONTAINER").ok().as_deref() == Some("true")
    }

    /// Resolve hybrid server timeouts: (idle_read_timeout, heartbeat_interval, heartbeat_write_timeout)
    pub fn resolve_hybrid_server_timeouts(is_docker: bool) -> (Duration, Duration, Duration) {
        if is_docker {
            (
                Duration::from_secs(180),
                Duration::from_secs(30),
                Duration::from_secs(5),
            )
        } else {
            (
                Duration::from_secs(600),
                Duration::from_secs(30),
                Duration::from_secs(5),
            )
        }
    }

    // -----------------------------------------------------------------------------

    /// Run the TCP server, tracking all accepted client tasks in a JoinSet so
    /// aborting or dropping `run()` cleanly aborts active client loops and releases all `writer_tx` handles.
    pub async fn run(
        &self,
        writer_tx: mpsc::Sender<LogPacket>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let addr = format!(
            "{host}:{port}",
            host = self.config.host,
            port = self.config.port
        );
        let listener = TcpListener::bind(&addr).await?;
        let max_conns = self.config.max_connections.max(1);
        let conn_semaphore = Arc::new(Semaphore::new(max_conns));

        print_internal_log(
            "INFO",
            &self.config.name,
            "tcp_server.rs",
            "run",
            line_str!(),
            &format!("TCP server listening on {} (max_connections={})", addr, max_conns),
        );

        let mut client_tasks = JoinSet::new();

        // Main server loop
        loop {
            tokio::select! {
                accept_res = listener.accept() => {
                    let (socket, addr) = match accept_res {
                        Ok(pair) => pair,
                        Err(e) => {
                            print_internal_log(
                                "WARNING",
                                &self.config.name,
                                "tcp_server.rs",
                                "run",
                                line_str!(),
                                &format!("Transient TCP accept error (backing off 100ms): {e}"),
                            );
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        }
                    };

                    let _ = socket.set_nodelay(true);
                    let permit = match conn_semaphore.clone().try_acquire_owned() {
                        Ok(p) => p,
                        Err(_) => {
                            print_internal_log(
                                "WARNING",
                                &self.config.name,
                                "tcp_server.rs",
                                "run",
                                line_str!(),
                                &format!("[client: {addr}] Connection rejected: max_connections limit ({max_conns}) reached"),
                            );
                            drop(socket);
                            continue;
                        }
                    };

                    let writer_tx = writer_tx.clone();
                    let client_address = addr.to_string();
                    let server_name = self.config.name.clone();

                    client_tasks.spawn(async move {
                        let _permit = permit;
                        if let Err(e) =
                            Self::handle_tcp_connection(socket, writer_tx, &client_address, &server_name)
                                .await
                        {
                            print_internal_log(
                                "ERROR",
                                &server_name,
                                "tcp_server.rs",
                                "run",
                                line_str!(),
                                &format!("[client: {client_address}] connection handler failed: {e}"),
                            );
                        }
                    });
                }
                Some(_) = client_tasks.join_next(), if !client_tasks.is_empty() => {
                    // Reap completed client tasks so JoinSet stays bounded
                }
            }
        }
    }

    // -----------------------------------------------------------------------------

    /// Handle individual TCP connection
    async fn handle_tcp_connection(
        socket: TcpStream,
        writer_tx: mpsc::Sender<LogPacket>,
        client_initial_name: &str,
        server_name: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let peer_addr = socket.peer_addr()?;
        let local_addr = socket.local_addr()?;
        let peer_ip = peer_addr.ip();
        let peer_port = peer_addr.port();
        let local_ip = local_addr.ip();
        let local_port = local_addr.port();

        let safe_socket = SafeSocket::new(socket);
        let (mut reader, mut writer) = safe_socket.split();

        print_internal_log(
            "DEBUG",
            server_name,
            "tcp_server.rs",
            "handle_tcp_connection",
            line_str!(),
            &format!("[client: {client_initial_name}] TCP connection established from '{peer_ip}' port '{peer_port}' to host '{local_ip}' port '{local_port}'"),
        );

        // 1. Initial Handshake / Identity Detection (Mandatory - FEAT-006)
        // SECURITY: 5-second timeout to prevent connection-holding (Slow-Loris) attacks.
        let first_bytes = match timeout(Duration::from_secs(5), reader.receive_data()).await {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(e)) => {
                print_internal_log(
                    "ERROR",
                    server_name,
                    "tcp_server.rs",
                    "handle_tcp_connection",
                    line_str!(),
                    &format!("[client: {peer_ip}] handshake read error: {e}"),
                );
                return Err(format!("handshake read error from {peer_ip}: {e}").into());
            }
            Err(_) => {
                return Err(format!(
                    "handshake timeout from {peer_ip}. Closing connection."
                )
                .into())
            }
        };
        let actual_client_name;

        if let Some(data) = first_bytes {
            // Unpacked Cap'n Proto messages (like HelloMsg) start with segment count 0 (4 zero bytes)
            if data.len() >= 4 && data[0..4] == [0, 0, 0, 0] {
                if let Ok(identity) = identify_client_from_handshake(&data) {
                    actual_client_name = identity.clone();
                    print_internal_log(
                        "LOGON",
                        server_name,
                        "tcp_server.rs",
                        "handle_tcp_connection",
                        line_str!(),
                        &format!("[client: {actual_client_name}] client identified via handshake"),
                    );
                } else {
                    return Err(format!(
                        "malformed handshake received from {peer_ip}. Closing connection."
                    )
                    .into());
                }
            } else {
                return Err(format!(
                    "mandatory handshake skipped by {peer_ip}. Closing connection."
                )
                .into());
            }
        } else {
            print_internal_log(
                "DEBUG",
                server_name,
                "tcp_server.rs",
                "handle_tcp_connection",
                line_str!(),
                &format!("[client: {peer_ip}] probe disconnected cleanly before handshake"),
            );
            return Ok(());
        }

        let (read_timeout, hb_interval, hb_write_timeout) =
            Self::resolve_hybrid_server_timeouts(Self::is_docker_runtime());

        // Spawn background heartbeat task, bounded by hb_write_timeout and guarded by AbortOnDrop
        let heartbeat_client_name = actual_client_name.clone();
        let heartbeat_server_name = server_name.to_string();
        let _heartbeat_guard = AbortOnDrop(tokio::spawn(async move {
            loop {
                tokio::time::sleep(hb_interval).await;
                match timeout(hb_write_timeout, writer.send_heartbeat()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        if e.kind() != tokio::io::ErrorKind::BrokenPipe
                            && e.kind() != tokio::io::ErrorKind::ConnectionAborted
                        {
                            print_internal_log(
                                "DEBUG",
                                &heartbeat_server_name,
                                "tcp_server.rs",
                                "heartbeat_task",
                                line_str!(),
                                &format!("[client: {heartbeat_client_name}] Heartbeat failed: {e}"),
                            );
                        }
                        break;
                    }
                    Err(_) => {
                        print_internal_log(
                            "DEBUG",
                            &heartbeat_server_name,
                            "tcp_server.rs",
                            "heartbeat_task",
                            line_str!(),
                            &format!("[client: {heartbeat_client_name}] Heartbeat write timed out after {hb_write_timeout:?}"),
                        );
                        break;
                    }
                }
            }
        }));

        // 2. Main Message Loop
        loop {
            let bytes_read = match timeout(read_timeout, reader.receive_data()).await {
                Ok(Ok(bytes)) => bytes,
                Ok(Err(e)) => {
                    print_internal_log(
                        "ERROR",
                        server_name,
                        "tcp_server.rs",
                        "handle_tcp_connection",
                        line_str!(),
                        &format!("[client: {actual_client_name}] socket read error: {e}"),
                    );
                    break;
                }
                Err(_) => {
                    print_internal_log(
                        "WARNING",
                        server_name,
                        "tcp_server.rs",
                        "handle_tcp_connection",
                        line_str!(),
                        &format!("[client: {actual_client_name}] connection idle for {read_timeout:?}. Pruning zombie."),
                    );
                    break;
                }
            };

            let Some(data) = bytes_read else {
                print_internal_log(
                    "LOGOUT",
                    server_name,
                    "tcp_server.rs",
                    "handle_tcp_connection",
                    line_str!(),
                    &format!("[client: {actual_client_name}] TCP connection has been closed"),
                );
                break;
            };

            if data.is_empty() {
                // Heartbeat frame. Loop again to reset the read timeout.
                continue;
            }

            let res = if microservice_toolbox::wiretap::is_enabled() {
                let start = Instant::now();
                let frame_len = data.len() as u64;
                let res = handle_tcp_message(&data, &writer_tx, &actual_client_name).await;
                let latency_ms = start.elapsed().as_secs_f64() * 1000.0;
                microservice_toolbox::wiretap::record_event(
                    &actual_client_name,
                    server_name,
                    "SAFESOCKET",
                    "Cap'n Proto Packed",
                    "LoggerMsg",
                    "stream",
                    "inbound",
                    None,
                    frame_len,
                    latency_ms,
                    res.is_err(),
                    false,
                );
                res
            } else {
                handle_tcp_message(&data, &writer_tx, &actual_client_name).await
            };

            if let Err(e) = res {
                print_internal_log(
                    "ERROR",
                    server_name,
                    "tcp_server.rs",
                    "handle_tcp_connection",
                    line_str!(),
                    &format!("[client: {actual_client_name}] message handling failed: {e}"),
                );
                break;
            }
        }

        Ok(())
    }
}

//-----------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_hybrid_server_timeouts() {
        let (read_nat, hb_nat, write_nat) = TcpServer::resolve_hybrid_server_timeouts(false);
        assert_eq!(read_nat, Duration::from_secs(600));
        assert_eq!(hb_nat, Duration::from_secs(30));
        assert_eq!(write_nat, Duration::from_secs(5));

        let (read_doc, hb_doc, write_doc) = TcpServer::resolve_hybrid_server_timeouts(true);
        assert_eq!(read_doc, Duration::from_secs(180));
        assert_eq!(hb_doc, Duration::from_secs(30));
        assert_eq!(write_doc, Duration::from_secs(5));
    }

    #[tokio::test]
    async fn test_semaphore_bounds_concurrent_connections_and_probe_disconnect() {
        let probe_listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                eprintln!("Skipping test_semaphore_bounds_concurrent_connections_and_probe_disconnect: PermissionDenied in sandbox");
                return;
            }
            Err(e) => panic!("Failed to bind ephemeral port: {e}"),
        };
        let port = probe_listener.local_addr().unwrap().port();
        drop(probe_listener);

        let cfg = Config::new("log-server-test", "127.0.0.1", port, port + 1).with_max_connections(2);
        let server = TcpServer::new(&cfg);
        let (writer_tx, _writer_rx) = mpsc::channel(16);

        let server_handle = tokio::spawn(async move {
            let _ = server.run(writer_tx).await;
        });

        // Wait briefly for server socket bind
        tokio::time::sleep(Duration::from_millis(50)).await;

        let c1 = match TcpStream::connect(("127.0.0.1", port)).await {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                server_handle.abort();
                eprintln!("Skipping connect assertion: PermissionDenied in sandbox");
                return;
            }
            Err(e) => {
                server_handle.abort();
                panic!("Client 1 connect failed: {e}");
            }
        };
        let c2 = TcpStream::connect(("127.0.0.1", port)).await.unwrap();

        // 3rd concurrent connection exceeds max_connections=2 and should be closed promptly
        if let Ok(mut c3) = TcpStream::connect(("127.0.0.1", port)).await {
            let mut buf = [0u8; 8];
            let res = timeout(
                Duration::from_millis(500),
                tokio::io::AsyncReadExt::read(&mut c3, &mut buf),
            )
            .await;
            assert!(
                matches!(res, Ok(Ok(0)) | Ok(Err(_))),
                "Expected rejected 3rd connection to close cleanly"
            );
        }

        // Dropping idle connections simulates clean TCP probes disconnecting pre-handshake
        drop(c1);
        drop(c2);
        tokio::time::sleep(Duration::from_millis(50)).await;

        // Server must still accept a new probe connection without exiting run()
        let probe = TcpStream::connect(("127.0.0.1", port)).await;
        assert!(probe.is_ok(), "Server should remain alive after probe disconnect");

        server_handle.abort();
    }
}
