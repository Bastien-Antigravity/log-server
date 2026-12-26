---
microservice: log-server
type: session-state
status: active
tags:
  - '#service/log-server'
  - '#type/session-state'
  - '#state/active'
  - '#zone/3-fleet'
---

# AI Session State: log-server

Mission-ID: MISSION-AUTONOMOUS-001
Trace-ID: TRACE-AUTONOMOUS-001
Status: Active / Ready

## Phase 3.1 External Audit Remediation (2026-11-22)
- **Single-Authority FIFO Sequencing (`src/facade/log_writer.rs`, `src/core/protocol_handlers.rs`, `src/utils/terminal_ui.rs`)**: Removed pre-channel `AtomicU64::fetch_add` sequencing race and `BTreeMap` reorder/gap-timeout/late-packet machinery. `LogWriter::writer_task` is now the single serialization and sequence authority, draining burst packets via `rx.try_recv()` up to `batch_size`, persisting batches transactionally to `_main.log`, and publishing committed entries to `LogRingBuffer` in exact persistence order.
- **Shutdown Hang Fix (`src/facade/log_writer.rs`)**: Replaced `Some(packet) = rx.recv()` + `else => break` with explicit `match maybe_packet { Some(first_packet) => ..., None => break }` so `writer_task` drains and exits cleanly when all `writer_tx` senders are dropped instead of hanging indefinitely on the periodic interval timer.
- **Transactional Handle Recovery (`src/core/transactional_writer.rs`)**: Updated `recover_poisoned_handle` to propagate `set_len(checkpoint_offset).await?` and `seek(SeekFrom::End(0)).await?` errors and verify `self.file_size == checkpoint_offset`.
- **Tests & Documentation (`src/core/reorder_test.rs`, `ARCHITECTURE.md`, `README.md`, `TODO.md`, `quick-overview/`)**: Updated regression and 1,000-message multi-producer concurrency tests and architecture documentation.

## Wave 2: SoC Architecture Restructuring (2026-12-03)
- **Facade Inversion Removed**: Relocated `log_server.rs` and `log_writer.rs` from `src/facade/` into `src/core/`, and moved protocol dispatch from `src/core/protocol_handlers.rs` into `src/protocols/handlers.rs` (`src/protocols/mod.rs`, `src/servers/{tcp_server,grpc_server}.rs`, `src/lib.rs`).
- **Config & Entrypoint Decomposition**: Split `src/config/config.rs` into `src/config/settings.rs` and `src/config/endpoints.rs` (housing the 3 endpoint parsing tests moved out of `src/main.rs`) and slimmed `src/main.rs` to bootstrap wiring.
- **Verification**: `cargo test` (49 unit + 1 integration test passing), `cargo test --test integration_tests`, and `validate-compliance log-server --strict-imports --strict-lean` (`ALL CLEAR`).

---

## 2026-12-06 — Hybrid Distributed Security Phase 3 (Dual-Mode `tokio-rustls` SafeSocket)
- Added `src/transport/tls.rs` (cold-path `TlsAcceptor` + strict RFC 5280 `TBSCertificate.subject` CN & SPIFFE URI SAN extractor) and zero-box `Plain`/`Tls` stream halves in `src/transport/safe_socket.rs`.
- Upgraded `src/servers/tcp_server.rs` (`:9020`) with 1-byte `0x16` peeking for simultaneous local `127.0.0.1` `tcp-hello` and remote mTLS `tls-hello` with cryptographic `HelloMsg` identity binding.
- Added 3 unit/integration TLS tests (`53/53 PASS` offline) and verified `validate-compliance log-server --strict-imports --strict-lean` (`ALL CLEAR`, 0 removed tests).

## 2026-12-07 — Native `auto` Mode TLS Startup Fix & Tokio `JoinHandle` Teardown Panic Fix
- Updated `src/transport/tls.rs` (`build_tls_acceptor`) so pre-populated nonexistent `/etc/bastien/tls/*.crt` paths in `auto` mode log an `INFO` checkpoint and boot cleanly for local `tcp-hello` (while `strict`/`remote_only`, partial provisioning, and corrupt PEM files still fail fast).
- Fixed `JoinHandle polled after completion` panic in `src/core/log_server.rs` by tracking `tcp_finished` and `grpc_finished` flags alongside `writer_finished` before aborting/awaiting in teardown.
- Added 2 regression tests (`test_auto_mode_ignores_unprovisioned_prepopulated_cert_paths_and_fails_on_partial` and `test_log_server_run_returns_clean_err_without_joinhandle_panic_on_strict_tls_failure`) and rebuilt debug & release binaries.

## 2026-12-07 — Clippy Redundancy Cleanup
- Eliminated `redundant_clone` on `identity` in `src/servers/tcp_server.rs` and simplified manual range check to `(9..=512).contains(&len)` in `src/transport/tls.rs`.

- **2026-12-09 (Parallel Unit Test `CONFIG_PATH` Serialization)**: Unified module-private `ENV_LOCK` mutexes in `src/core/contracts.rs` and `src/config/endpoints.rs` onto a single crate-wide `crate::TEST_ENV_LOCK` in `src/lib.rs` to eliminate parallel `cargo test` races on process-global `CONFIG_PATH`.


---

## 2026-12-26 (UTC) — Host-Independent Strict TLS Unit Test Isolation (Mission: `WEB-MULTIBRAIN-FLEET-SYNC-2026-12-26`)
- Updated `test_strict_mode_without_certs_fails_fast` (`src/transport/tls.rs`) to test an unprovisioned service slug (`unprovisioned-strict-test-svc`) so `cargo test --locked` remains deterministic even when `BASTIEN_TLS_DIR` or `/etc/bastien/tls` holds host `log-server.{crt,key}` certificates.
