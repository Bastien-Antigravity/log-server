---
microservice: log-server
type: note
status: active
tags:
- '#service/log-server'
- '#type/note'
- '#state/active'
- '#zone/1-core'
---

# 🧬 Project DNA: log-server

## Metadata
- Version: 0.0.1
- Classification: Level 1 Microservice

## 🎯 High-Level Intent (BDD)
- **Goal**: High-performance log aggregation and storage using Rust and Cap'n Proto.
- **Key Pattern**: **Aggregator Pattern / Structured Logging**.

## 🛠 Technical Constraints
- **Language**: Rust
- **Protocols**: Cap'n Proto, gRPC.
- **Architecture Standard**: Adheres to the ecosystem-wide standards in `ARCHITECTURE.md` and `AGENTS.md`.

## 👥 Roles & Responsibilities
- **Architect**: 
    - Optimize log compression and query speeds.
- **Developer**:
    - Use the established Rust coding standards.
    - Reference `web-interface` for log-viewer UI consistency.
