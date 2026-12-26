//! ESSENTIAL PROCESS:
//! Cold-path X.509 TLS/mTLS acceptor builder and zero-dependency ASN.1 DER
//! peer identity extractor (CommonName + SPIFFE URI SAN service account) for
//! dual-mode auto-hello SafeSocket TCP connections in log-server.
//! Failure Policy: Fail-fast at server startup when strict/remote_only TLS
//! credentials are missing or unreadable; reject spoofed HelloMsg identities.
//!
//! DATA FLOW:
//! 1. LocalTLSConfig + BASTIEN_TLS_* -> build_tls_acceptor() -> Option<Arc<TlsAcceptor>>
//! 2. Accepted TlsStream peer cert DER -> extract_verified_peer_identities() -> Vec<String>
//!
//! KEY PARAMETERS:
//! - local_tls: Service-private X.509 cert_file, key_file, ca_file, verify_client.
//! - tls_mode: Active TLS policy ("auto", "remote_only", "strict", "disabled").

use std::fs::File;
use std::io::BufReader;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;

use crate::line_str;
use crate::utils::terminal_ui::print_internal_log;
use microservice_toolbox::config::LocalTLSConfig;
use rustls::server::WebPkiClientVerifier;
use rustls::{RootCertStore, ServerConfig};
use rustls_pki_types::CertificateDer;
use tokio_rustls::TlsAcceptor;

const DEFAULT_SYSTEM_TLS_DIR: &str = "/etc/bastien/tls";

//-----------------------------------------------------------------------------------------------

/// Canonicalizes a TLS mode string, defaulting empty values to BASTIEN_TLS_MODE or "auto".
pub fn normalize_tls_mode(mode: &str) -> String {
    let trimmed = mode.trim().to_ascii_lowercase();
    if !trimmed.is_empty() {
        return trimmed;
    }
    if let Ok(env_mode) = std::env::var("BASTIEN_TLS_MODE") {
        let normalized = env_mode.trim().to_ascii_lowercase();
        if !normalized.is_empty() {
            return normalized;
        }
    }
    "auto".to_string()
}

//-----------------------------------------------------------------------------------------------

/// Normalizes a service identifier to lowercase hyphenated slug form ('_' -> '-').
pub fn normalize_service_slug(raw: &str) -> String {
    raw.trim().to_ascii_lowercase().replace('_', "-")
}

//-----------------------------------------------------------------------------------------------

/// Resolves missing X.509 cert/key/CA file paths from explicit config, env vars,
/// $BASTIEN_TLS_DIR, or /etc/bastien/tls (never implicitly reading ~/.bastien/tls).
pub fn resolve_default_tls_files(service_name: &str, base: &LocalTLSConfig) -> LocalTLSConfig {
    let mut cfg = base.clone();

    if cfg.ca_file.trim().is_empty() {
        if let Ok(v) = std::env::var("BASTIEN_TLS_CA") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                cfg.ca_file = trimmed.to_string();
            }
        }
    }
    if cfg.cert_file.trim().is_empty() {
        if let Ok(v) = std::env::var("BASTIEN_TLS_CERT") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                cfg.cert_file = trimmed.to_string();
            }
        }
    }
    if cfg.key_file.trim().is_empty() {
        if let Ok(v) = std::env::var("BASTIEN_TLS_KEY") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                cfg.key_file = trimmed.to_string();
            }
        }
    }

    let mut dirs: Vec<String> = Vec::with_capacity(2);
    if let Ok(env_dir) = std::env::var("BASTIEN_TLS_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            dirs.push(trimmed.to_string());
        }
    }
    dirs.push(DEFAULT_SYSTEM_TLS_DIR.to_string());

    let slug = normalize_service_slug(service_name);
    for dir in dirs {
        if cfg.ca_file.trim().is_empty() {
            let ca_path = Path::new(&dir).join("ca.crt");
            if ca_path.is_file() {
                cfg.ca_file = ca_path.to_string_lossy().to_string();
            }
        }
        if !slug.is_empty() && cfg.cert_file.trim().is_empty() && cfg.key_file.trim().is_empty() {
            let cert_path = Path::new(&dir).join(format!("{slug}.crt"));
            let key_path = Path::new(&dir).join(format!("{slug}.key"));
            if cert_path.is_file() && key_path.is_file() {
                cfg.cert_file = cert_path.to_string_lossy().to_string();
                cfg.key_file = key_path.to_string_lossy().to_string();
            }
        }
    }

    cfg
}

//-----------------------------------------------------------------------------------------------

/// Builds an optional mTLS/TLS TlsAcceptor once on the cold path before binding TcpListener.
pub fn build_tls_acceptor(
    service_name: &str,
    local_tls: &LocalTLSConfig,
    tls_mode: &str,
) -> Result<Option<Arc<TlsAcceptor>>, String> {
    let mode = normalize_tls_mode(tls_mode);
    if mode == "disabled" {
        return Ok(None);
    }

    let resolved = resolve_default_tls_files(service_name, local_tls);
    let cert_file = resolved.cert_file.trim();
    let key_file = resolved.key_file.trim();
    let ca_file = resolved.ca_file.trim();
    let require_tls = mode == "strict" || mode == "required" || mode == "remote_only";

    if cert_file.is_empty() && key_file.is_empty() {
        if require_tls {
            return Err(format!(
                "log-server TLS mode '{mode}' requires cert_file and key_file"
            ));
        }
        return Ok(None);
    }

    if cert_file.is_empty() || key_file.is_empty() {
        return Err("log-server TLS requires both cert_file and key_file".to_string());
    }

    let cert_exists = Path::new(cert_file).is_file();
    let key_exists = Path::new(key_file).is_file();
    if !require_tls && !cert_exists && !key_exists {
        print_internal_log(
            "INFO",
            service_name,
            "tls.rs",
            "build_tls_acceptor",
            line_str!(),
            &format!(
                "TLS cert/key files ({cert_file}) not found on disk in '{mode}' mode; accepting local plaintext tcp-hello only"
            ),
        );
        return Ok(None);
    }

    let cert_f = File::open(cert_file)
        .map_err(|e| format!("failed to open TLS cert file {cert_file}: {e}"))?;
    let mut cert_reader = BufReader::new(cert_f);
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("failed to parse TLS cert PEM {cert_file}: {e}"))?;
    if certs.is_empty() {
        return Err(format!("TLS cert file {cert_file} contains no certificates"));
    }

    let key_f = File::open(key_file)
        .map_err(|e| format!("failed to open TLS key file {key_file}: {e}"))?;
    let mut key_reader = BufReader::new(key_f);
    let key = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|e| format!("failed to parse TLS key PEM {key_file}: {e}"))?
        .ok_or_else(|| format!("TLS key file {key_file} contains no private key"))?;

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("failed to configure TLS protocol versions: {e}"))?;

    let server_config = if !ca_file.is_empty() && resolved.should_verify_client() {
        let ca_f = File::open(ca_file)
            .map_err(|e| format!("failed to open TLS CA file {ca_file}: {e}"))?;
        let mut ca_reader = BufReader::new(ca_f);
        let ca_certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut ca_reader)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("failed to parse TLS CA PEM {ca_file}: {e}"))?;
        if ca_certs.is_empty() {
            return Err(format!("TLS CA file {ca_file} contains no certificates"));
        }

        let mut root_store = RootCertStore::empty();
        for cert in ca_certs {
            root_store
                .add(cert)
                .map_err(|e| format!("failed to add CA cert from {ca_file}: {e}"))?;
        }
        let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(root_store), provider)
            .build()
            .map_err(|e| format!("failed to build mTLS client verifier: {e}"))?;
        builder
            .with_client_cert_verifier(verifier)
            .with_single_cert(certs, key)
            .map_err(|e| format!("failed to build mTLS ServerConfig: {e}"))?
    } else {
        builder
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|e| format!("failed to build TLS ServerConfig: {e}"))?
    };

    Ok(Some(Arc::new(TlsAcceptor::from(Arc::new(server_config)))))
}

//-----------------------------------------------------------------------------------------------

/// Reports whether a peer IP address is local to this host (loopback or matches explicit local bind IP).
pub fn is_local_peer_ip(peer_ip: IpAddr, bind_host: &str) -> bool {
    if peer_ip.is_loopback() {
        return true;
    }
    let trimmed = bind_host.trim().trim_matches(&['[', ']'][..]);
    if let Ok(bind_ip) = trimmed.parse::<IpAddr>() {
        if !bind_ip.is_unspecified() && bind_ip == peer_ip {
            return true;
        }
    }
    false
}

//-----------------------------------------------------------------------------------------------

/// Parses DER length field starting at `data[pos]`, returning `(length, next_pos)`.
fn parse_der_length(data: &[u8], pos: usize) -> Option<(usize, usize)> {
    let first = *data.get(pos)?;
    if first < 0x80 {
        return Some((first as usize, pos + 1));
    }
    let num_bytes = (first & 0x7f) as usize;
    if num_bytes == 0 || num_bytes > 4 || pos + 1 + num_bytes > data.len() {
        return None;
    }
    let mut len: usize = 0;
    for i in 0..num_bytes {
        len = (len << 8) | (*data.get(pos + 1 + i)? as usize);
    }
    Some((len, pos + 1 + num_bytes))
}

//-----------------------------------------------------------------------------------------------

/// Steps over a single DER TLV starting at `pos`, returning `(tag, content_slice, next_pos)`.
fn read_der_tlv(data: &[u8], pos: usize) -> Option<(u8, &[u8], usize)> {
    let tag = *data.get(pos)?;
    let (len, content_start) = parse_der_length(data, pos + 1)?;
    let content_end = content_start.checked_add(len)?;
    let content = data.get(content_start..content_end)?;
    Some((tag, content, content_end))
}

//-----------------------------------------------------------------------------------------------

/// Walks X.509 Certificate -> TBSCertificate (RFC 5280 §4.1.2) and returns the exact Subject DER slice
/// so Issuer CommonName attributes can never be mistaken for the leaf Subject CommonName.
fn extract_x509_subject_slice(cert_der: &[u8]) -> Option<&[u8]> {
    let (cert_tag, cert_body, _) = read_der_tlv(cert_der, 0)?;
    if cert_tag != 0x30 {
        return None;
    }
    let (tbs_tag, tbs_body, _) = read_der_tlv(cert_body, 0)?;
    if tbs_tag != 0x30 {
        return None;
    }

    let mut pos = 0;
    // Optional explicit [0] version tag (0xa0)
    if tbs_body.get(pos) == Some(&0xa0) {
        let (_, _, next) = read_der_tlv(tbs_body, pos)?;
        pos = next;
    }
    // Skip serialNumber, signature, issuer, validity (4 mandatory TLVs)
    for _ in 0..4 {
        let (_, _, next) = read_der_tlv(tbs_body, pos)?;
        pos = next;
    }
    // 5th TLV after optional version is Subject (SEQUENCE 0x30)
    let (subj_tag, subj_body, _) = read_der_tlv(tbs_body, pos)?;
    if subj_tag != 0x30 {
        return None;
    }
    Some(subj_body)
}

//-----------------------------------------------------------------------------------------------

/// Extracts normalized service identities from an X.509 DER certificate:
/// - Leaf Subject CommonName (OID 2.5.4.3 strictly within TBSCertificate.subject)
/// - SPIFFE URI SAN service accounts (`[6] IMPLICIT IA5String`, tag `0x86`, `spiffe://.../sa/<svc>`)
pub fn extract_verified_peer_identities(cert_der: &[u8]) -> Vec<String> {
    let mut identities: Vec<String> = Vec::new();
    let mut push_unique = |raw: &str| {
        let slug = normalize_service_slug(raw);
        if !slug.is_empty() && !identities.contains(&slug) {
            identities.push(slug);
        }
    };

    // 1. Extract CommonName attributes strictly from TBSCertificate.subject (never Issuer)
    const CN_OID: [u8; 5] = [0x06, 0x03, 0x55, 0x04, 0x03];
    if let Some(subject_der) = extract_x509_subject_slice(cert_der) {
        let mut i = 0;
        while i + CN_OID.len() < subject_der.len() {
            if subject_der[i..i + CN_OID.len()] == CN_OID {
                let tag_pos = i + CN_OID.len();
                if let Some(&tag) = subject_der.get(tag_pos) {
                    if matches!(tag, 0x0c | 0x13 | 0x16) {
                        if let Some((len, start)) = parse_der_length(subject_der, tag_pos + 1) {
                            if let Some(val_bytes) =
                                subject_der.get(start..start.saturating_add(len))
                            {
                                if let Ok(cn_str) = std::str::from_utf8(val_bytes) {
                                    push_unique(cn_str);
                                }
                            }
                        }
                    }
                }
                i += CN_OID.len();
            } else {
                i += 1;
            }
        }
    }

    // 2. Extract SPIFFE URI SANs (context-specific [6] IA5String tag 0x86 starting with "spiffe://")
    let mut j = 0;
    while j + 2 < cert_der.len() {
        if cert_der[j] == 0x86 {
            if let Some((len, start)) = parse_der_length(cert_der, j + 1) {
                if (9..=512).contains(&len) {
                    if let Some(uri_bytes) = cert_der.get(start..start.saturating_add(len)) {
                        if let Ok(uri_str) = std::str::from_utf8(uri_bytes) {
                            if uri_str.starts_with("spiffe://") {
                                if let Some(sa) = extract_spiffe_service_account(uri_str) {
                                    push_unique(sa);
                                }
                            }
                        }
                    }
                }
            }
        }
        j += 1;
    }

    identities
}

//-----------------------------------------------------------------------------------------------

fn extract_spiffe_service_account(uri: &str) -> Option<&str> {
    let parts: Vec<&str> = uri.split('/').collect();
    for idx in 0..parts.len().saturating_sub(1) {
        if parts[idx] == "sa" && !parts[idx + 1].trim().is_empty() {
            return Some(parts[idx + 1].trim());
        }
    }
    None
}

//-----------------------------------------------------------------------------------------------

/// Checks whether a claimed Cap'n Proto HelloMsg identity (e.g. "notif-server@node-b" or "notif_server")
/// matches any verified X.509 certificate identity (CN or SPIFFE URI SAN service account).
pub fn matches_verified_identity(claimed: &str, verified: &[String]) -> bool {
    let base = claimed.split('@').next().unwrap_or(claimed);
    let norm = normalize_service_slug(base);
    if norm.is_empty() || verified.is_empty() {
        return false;
    }
    verified.iter().any(|v| normalize_service_slug(v) == norm)
}

//-----------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::protocols::capnp::logger_msg as capnp_protocol;
    use crate::servers::tcp_server::TcpServer;
    use rustls::ClientConfig;
    use rustls_pki_types::ServerName;
    use std::path::PathBuf;
    use std::process::Command;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::mpsc;
    use tokio::time::{timeout, Duration};
    use tokio_rustls::TlsConnector;

    struct TempTlsDir(PathBuf);

    impl TempTlsDir {
        fn new(suffix: &str) -> Self {
            let unique = format!(
                "log_server_tls_{}_{}",
                suffix,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            );
            let dir = std::env::temp_dir().join(unique);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempTlsDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn generate_openssl_mtls_bundle(dir: &Path) -> (String, String, String, String, String) {
        let ca_key = dir.join("ca.key");
        let ca_crt = dir.join("ca.crt");
        let ca_status = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                &ca_key.to_string_lossy(),
                "-out",
                &ca_crt.to_string_lossy(),
                "-days",
                "1",
                "-subj",
                "/CN=bastien-log-test-ca",
            ])
            .status()
            .expect("openssl ca generation failed to spawn");
        assert!(ca_status.success(), "openssl ca generation failed");

        let sign_leaf = |slug: &str, ext_content: &str| -> (String, String) {
            let key = dir.join(format!("{slug}.key"));
            let csr = dir.join(format!("{slug}.csr"));
            let crt = dir.join(format!("{slug}.crt"));
            let ext = dir.join(format!("{slug}.ext"));
            std::fs::write(&ext, ext_content).unwrap();

            let csr_status = Command::new("openssl")
                .args([
                    "req",
                    "-newkey",
                    "rsa:2048",
                    "-nodes",
                    "-keyout",
                    &key.to_string_lossy(),
                    "-out",
                    &csr.to_string_lossy(),
                    "-subj",
                    &format!("/CN={slug}"),
                ])
                .status()
                .expect("openssl req failed");
            assert!(csr_status.success(), "openssl req failed for {slug}");

            let sign_status = Command::new("openssl")
                .args([
                    "x509",
                    "-req",
                    "-in",
                    &csr.to_string_lossy(),
                    "-CA",
                    &ca_crt.to_string_lossy(),
                    "-CAkey",
                    &ca_key.to_string_lossy(),
                    "-CAcreateserial",
                    "-out",
                    &crt.to_string_lossy(),
                    "-days",
                    "1",
                    "-extfile",
                    &ext.to_string_lossy(),
                ])
                .status()
                .expect("openssl x509 sign failed");
            assert!(sign_status.success(), "openssl sign failed for {slug}");

            (
                crt.to_string_lossy().to_string(),
                key.to_string_lossy().to_string(),
            )
        };

        let (srv_crt, srv_key) = sign_leaf(
            "log-server",
            "subjectAltName=IP:127.0.0.1,DNS:localhost,URI:spiffe://bastien-antigravity/ns/obsidian-brain/sa/log-server/node/node-a\nextendedKeyUsage=serverAuth,clientAuth\n",
        );
        let (cli_crt, cli_key) = sign_leaf(
            "notif-server",
            "subjectAltName=IP:127.0.0.1,URI:spiffe://bastien-antigravity/ns/obsidian-brain/sa/notif-server/node/node-b\nextendedKeyUsage=clientAuth\n",
        );
        (
            ca_crt.to_string_lossy().to_string(),
            srv_crt,
            srv_key,
            cli_crt,
            cli_key,
        )
    }

    fn build_hello_frame(from_name: &str, hostname: &str) -> Vec<u8> {
        let mut hello = capnp::message::Builder::new_default();
        {
            let mut root = hello.init_root::<capnp_protocol::logger_msg::Builder>();
            root.set_timestamp(from_name);
            root.set_hostname(hostname);
        }
        let mut payload = Vec::new();
        capnp::serialize::write_message(&mut payload, &hello).unwrap();
        let mut framed = Vec::with_capacity(4 + payload.len());
        framed.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        framed.extend_from_slice(&payload);
        framed
    }

    fn build_packed_log_frame(service_name: &str, message: &str) -> Vec<u8> {
        let mut msg = capnp::message::Builder::new_default();
        {
            let mut b = msg.init_root::<capnp_protocol::logger_msg::Builder>();
            b.set_timestamp("2026-12-06T20:00:00Z");
            b.set_hostname("node-b");
            b.set_logger_name(service_name);
            b.set_level(capnp_protocol::Level::Info);
            b.set_message(message);
            b.set_service_name(service_name);
        }
        let mut payload = Vec::new();
        capnp::serialize_packed::write_message(&mut payload, &msg).unwrap();
        let mut framed = Vec::with_capacity(4 + payload.len());
        framed.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        framed.extend_from_slice(&payload);
        framed
    }

    #[test]
    fn test_der_extract_cn_and_spiffe_identities() {
        let tmp = TempTlsDir::new("der");
        let (_ca, _srv_crt, _srv_key, cli_crt, _cli_key) = generate_openssl_mtls_bundle(tmp.path());

        let f = File::open(&cli_crt).unwrap();
        let mut reader = BufReader::new(f);
        let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut reader)
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let identities = extract_verified_peer_identities(certs[0].as_ref());

        assert!(
            identities.contains(&"notif-server".to_string()),
            "expected notif-server in extracted identities, got {identities:?}"
        );
        assert!(
            !identities.contains(&"bastien-log-test-ca".to_string()),
            "issuer CN must never be included in verified leaf identities, got {identities:?}"
        );
        assert!(matches_verified_identity("notif_server@node-b", &identities));
        assert!(matches_verified_identity("notif-server", &identities));
        assert!(!matches_verified_identity("watchdog-agent@node-b", &identities));
        assert!(!matches_verified_identity("bastien-log-test-ca", &identities));
    }

    #[test]
    fn test_strict_mode_without_certs_fails_fast() {
        let res = build_tls_acceptor(
            "unprovisioned-strict-test-svc",
            &LocalTLSConfig::default(),
            "strict",
        );
        assert!(res.is_err(), "strict TLS without certs must fail fast");
    }

    #[tokio::test]
    async fn test_dual_mode_tcp_server_local_plaintext_mtls_and_spoof_rejection() {
        let probe = match TcpListener::bind("127.0.0.1:0").await {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                eprintln!("Skipping dual-mode TLS test: PermissionDenied in restricted sandbox");
                return;
            }
            Err(e) => panic!("bind failed: {e}"),
        };
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        let tmp = TempTlsDir::new("dual");
        let (ca_crt, srv_crt, srv_key, cli_crt, cli_key) = generate_openssl_mtls_bundle(tmp.path());

        let cfg = Config::new("log-server", "127.0.0.1", port, port + 1)
            .with_local_tls(LocalTLSConfig {
                cert_file: srv_crt,
                key_file: srv_key,
                ca_file: ca_crt.clone(),
                verify_client: Some(true),
            })
            .with_tls_mode("auto");

        let server = TcpServer::new(&cfg);
        let (writer_tx, mut writer_rx) = mpsc::channel(32);
        let server_handle = tokio::spawn(async move {
            let _ = server.run(writer_tx).await;
        });
        tokio::time::sleep(Duration::from_millis(60)).await;

        // 1. Plaintext 127.0.0.1 tcp-hello client succeeds on dual-mode port
        let mut plain = match TcpStream::connect(("127.0.0.1", port)).await {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                server_handle.abort();
                eprintln!("Skipping dual-mode TLS connect assertions: PermissionDenied in sandbox");
                return;
            }
            Err(e) => {
                server_handle.abort();
                panic!("plaintext connect failed: {e}");
            }
        };
        plain
            .write_all(&build_hello_frame("local-svc", "node-a"))
            .await
            .unwrap();
        plain
            .write_all(&build_packed_log_frame("local-svc", "hello-local"))
            .await
            .unwrap();
        plain.flush().await.unwrap();
        let pkt_local = timeout(Duration::from_secs(2), writer_rx.recv())
            .await
            .expect("timed out waiting for local plaintext log packet")
            .expect("channel closed");
        assert_eq!(pkt_local.entry.message, "hello-local");
        drop(plain);

        // Build tokio-rustls mTLS client connector using notif-server cert
        let mut ca_reader = BufReader::new(File::open(&ca_crt).unwrap());
        let mut root_store = RootCertStore::empty();
        for cert in rustls_pemfile::certs(&mut ca_reader) {
            root_store.add(cert.unwrap()).unwrap();
        }
        let mut cli_cert_reader = BufReader::new(File::open(&cli_crt).unwrap());
        let cli_certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cli_cert_reader)
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let mut cli_key_reader = BufReader::new(File::open(&cli_key).unwrap());
        let cli_priv = rustls_pemfile::private_key(&mut cli_key_reader)
            .unwrap()
            .unwrap();
        let client_cfg = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(root_store)
        .with_client_auth_cert(cli_certs, cli_priv)
        .unwrap();
        let connector = TlsConnector::from(Arc::new(client_cfg));

        // 2. Valid mTLS tls-hello client with matching HelloMsg ("notif-server@node-b") succeeds on the EXACT SAME port
        let tcp_mtls = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let server_name = ServerName::try_from("localhost").unwrap();
        let mut tls_stream = connector.connect(server_name.clone(), tcp_mtls).await.unwrap();
        tls_stream
            .write_all(&build_hello_frame("notif-server", "node-b"))
            .await
            .unwrap();
        tls_stream
            .write_all(&build_packed_log_frame("notif-server", "hello-mtls"))
            .await
            .unwrap();
        tls_stream.flush().await.unwrap();
        let pkt_mtls = timeout(Duration::from_secs(2), writer_rx.recv())
            .await
            .expect("timed out waiting for mTLS log packet")
            .expect("channel closed");
        assert_eq!(pkt_mtls.entry.message, "hello-mtls");
        drop(tls_stream);

        // 3. Adversarial: Spoofed HelloMsg ("watchdog-agent") presenting notif-server.crt MUST be rejected
        let tcp_spoof = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut spoof_stream = connector.connect(server_name, tcp_spoof).await.unwrap();
        spoof_stream
            .write_all(&build_hello_frame("watchdog-agent", "node-b"))
            .await
            .unwrap();
        spoof_stream.flush().await.unwrap();
        let mut buf = [0u8; 8];
        let close_res = timeout(Duration::from_secs(2), spoof_stream.read(&mut buf)).await;
        assert!(
            matches!(close_res, Ok(Ok(0)) | Ok(Err(_))),
            "expected server to close connection on spoofed mTLS HelloMsg identity, got {close_res:?}"
        );

        server_handle.abort();
    }

    #[test]
    fn test_auto_mode_ignores_unprovisioned_prepopulated_cert_paths_and_fails_on_partial() {
        let missing_dir = TempTlsDir::new("missing");
        let nonexistent_cfg = LocalTLSConfig {
            cert_file: missing_dir.path().join("log-server.crt").to_string_lossy().to_string(),
            key_file: missing_dir.path().join("log-server.key").to_string_lossy().to_string(),
            ca_file: missing_dir.path().join("ca.crt").to_string_lossy().to_string(),
            verify_client: None,
        };

        // 1. Auto mode boots cleanly over local plaintext when pre-populated paths do not exist yet
        let auto_res = build_tls_acceptor("log-server", &nonexistent_cfg, "auto");
        assert!(
            matches!(auto_res, Ok(None)),
            "expected Ok(None) for nonexistent pre-populated TLS files in auto mode, got {:?}",
            auto_res.err()
        );

        // 2. Strict and remote_only modes MUST still fail fast when files do not exist
        assert!(build_tls_acceptor("log-server", &nonexistent_cfg, "strict").is_err());
        assert!(build_tls_acceptor("log-server", &nonexistent_cfg, "remote_only").is_err());

        // 3. Partial provisioning (cert exists on disk, key missing) MUST fail fast even in auto mode
        let partial_crt = missing_dir.path().join("partial.crt");
        std::fs::write(&partial_crt, b"not-a-valid-cert").unwrap();
        let partial_cfg = LocalTLSConfig {
            cert_file: partial_crt.to_string_lossy().to_string(),
            key_file: missing_dir.path().join("partial.key").to_string_lossy().to_string(),
            ca_file: String::new(),
            verify_client: None,
        };
        assert!(
            build_tls_acceptor("log-server", &partial_cfg, "auto").is_err(),
            "partial TLS provisioning must fail fast even in auto mode"
        );
    }

    #[tokio::test]
    async fn test_log_server_run_returns_clean_err_without_joinhandle_panic_on_strict_tls_failure() {
        let missing_dir = TempTlsDir::new("strict_teardown");
        let cfg = Config::new("log-server-teardown-test", "127.0.0.1", 0, 0)
            .with_local_tls(LocalTLSConfig {
                cert_file: missing_dir.path().join("log-server.crt").to_string_lossy().to_string(),
                key_file: missing_dir.path().join("log-server.key").to_string_lossy().to_string(),
                ca_file: missing_dir.path().join("ca.crt").to_string_lossy().to_string(),
                verify_client: Some(true),
            })
            .with_tls_mode("strict");

        let server = crate::core::log_server::LogServer::new_with_config(cfg, false, None)
            .await
            .expect("LogServer construction should succeed before TcpServer::run");
        let res = server.run().await;
        assert!(
            res.is_err(),
            "expected LogServer::run() to return Err cleanly (without JoinHandle panic) on strict TLS failure"
        );
    }
}
