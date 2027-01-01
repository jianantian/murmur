<div align="center">

# Murmur · 念念

**Capture fleeting thoughts in seconds. Let AI quietly weave them into evolving threads.**

*Local-first, pure Rust across native clients and server.*

[![CI](https://github.com/jianantian/murmur/actions/workflows/ci.yml/badge.svg)](https://github.com/jianantian/murmur/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-141416.svg)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024_Edition-141416.svg)](https://www.rust-lang.org/)

**English** · [简体中文](README.zh-CN.md)

</div>

---

## Philosophy

Most note-taking apps turn a five-second idea into a filing chore. Murmur flips the contract:

- **Frictionless Capture** — Chat-speed input for text, press-and-hold voice, and photos. Works offline out of the box with zero account required.
- **Quiet Organization** — Auto-titling, tagging, entity extraction, and topic clustering happen asynchronously in the background—never blocking your flow.
- **Resurfacing with Agency** — Instead of burying notes in folders, Murmur connects recurring thoughts into **Spines** with verbatim quote provenance and asks for your confirmation before restructuring anything.

---

## Features

| Area | Highlights |
| :--- | :--- |
| **Instant Capture** | Permanent floating Liquid Glass capture capsule on mobile; always-live composer on desktop. Supports multiline text, continuous capture mode, press-and-hold voice (real-time streaming or Opus/WAV batch), and photo attachments (picker, drag-and-drop, clipboard paste, gallery). |
| **Spines (脉络)** | Long-running conceptual threads distilled from your own words. Trace how an idea evolved over time, inspect verbatim evidence quotes, chat with a spine, or review human-in-the-loop rename / merge / split proposals. |
| **Review & Rhythm (回顾)** | Scrubbable **21-day Acoustic Rhythm** waveform paired with automated daily and weekly AI digests grounded in your original notes. |
| **Topics & Search** | Auto-clustered topic feeds, instant keyword & `#tag` search with highlighted snippets, calendar date picker, and media filters. |
| **Local-First & Sync** | SQLite-backed offline storage (`murmur.sqlite3`), optimistic writes, conflict resolution (local vs. cloud diff), and **Afterthoughts (余念)**—a 30-day soft-delete trash with instant undo. |
| **Native Craft & Privacy** | Pure Rust UI powered by [NSH](https://github.com/longbridge/nsh) (*Obsidian & Silver* Liquid Glass design system), reactive **English / 简体中文** i18n, Face ID / Touch ID **Privacy Lock** (iOS & macOS), and full unencrypted ZIP export (`records.json` + Markdown + original images). |

---

## Architecture

Murmur separates low-latency local capture from server-side AI understanding, sharing one Rust ecosystem across every layer:

```mermaid
flowchart LR
    subgraph Client["Native Client (Pure Rust)"]
        UI["native/<br/>NSH 0.10.1 UI<br/>(iOS · macOS · Android · Desktop)"]
        Core["crates/murmur-core/<br/>SQLite · Sync Queue · Capture"]
        VoiceClient["galac-voice 0.4.0<br/>CPAL · Silero VAD · Opus"]
        UI --> Core
        Core --> VoiceClient
    end

    subgraph Auth["Identity"]
        Emblem["Emblem OIDC<br/>PKCE S256 · RS256<br/>Canonical UUIDv7"]
    end

    subgraph Backend["Resource Server (Pure Rust)"]
        API["server/<br/>Axum · SQLx · PostgreSQL"]
        Orchest["Orchest 0.11.0<br/>AgentRun (Enrichment · Spines)"]
        VoiceCloud["galac-voice 0.4.0<br/>Streaming & Batch ASR"]
        API --> Orchest
        API --> VoiceCloud
    end

    Core -- "System Browser OAuth" --> Emblem
    Core -- "HTTPS / WebSocket (Bearer JWT)" --> API
    API -- "JWKS Verification" --> Emblem
```

### Core Stack

| Layer | Technology |
| :--- | :--- |
| **Native UI** | Rust 2024 + [NSH](https://github.com/longbridge/nsh) `0.10.1` (`iOS`, `macOS`, `Android`, `Linux`, `Windows`) |
| **Client Core** | `murmur-core` (Tokio, bundled SQLite `rusqlite`, `emblem-native 0.1.0`, `galac-voice 0.4.0`) |
| **API Server** | Axum `0.8`, Tokio, SQLx `0.8` + PostgreSQL (schema v8) |
| **AI & Voice** | [Orchest](https://crates.io/crates/orchest) `0.11.0` (`AgentRun`) + [Galac Voice](https://crates.io/crates/galac-voice) `0.4.0` (DeepSeek LLM & DashScope Qwen Audio ASR) |
| **Authentication** | [Emblem](crates/murmur-core/README.md#emblem-原生认证) OAuth 2.0 / OIDC (no local passwords; strict `account_id` UUIDv7 isolation) |

---

## Repository Structure

```text
murmur/
├── native/              # Pure Rust NSH app (UI, design system, zh/en i18n, headless tests)
├── crates/murmur-core/  # Shared Rust client core (SQLite, sync engine, voice, Emblem auth)
├── server/              # Axum OAuth resource server (PostgreSQL, Orchest AI, streaming ASR)
├── tools/asr-eval/      # Cross-platform leakage-free ASR evaluation framework
├── scripts/             # Verification harness, boundary guards, and zero-drift server deploy
└── docs/                # Design & architecture documentation index
```

---

## Quick Start

### Prerequisites

- **Rust** stable toolchain (Rust 2024 edition)
- **CMake** and a C compiler (required to build Opus codec bindings in `galac-voice`; on Linux also install `libasound2-dev` and `pkg-config`)
- **NSH CLI** `0.10.1` (for mobile/desktop bundling; see [NSH installation](https://nsh.dev/docs/installation.md))
- *For cloud sync & AI (optional)*:
  - **PostgreSQL** (CI tests against PostgreSQL 18)
  - A running **Emblem** OIDC issuer (defaults to `http://127.0.0.1:4444` in local dev)
  - `DEEPSEEK_API_KEY` (LLM understanding) and `DASHSCOPE_API_KEY` (voice transcription)

### 1. Try the Native App Immediately (Offline Guest Mode)

You do **not** need PostgreSQL, Emblem, or any API keys to run Murmur locally in guest mode:

```bash
cd native
cargo run
```

For live-reload desktop/mobile targets via NSH CLI:

```bash
cd native
nsh run --target macos   # or ios / android
```

### 2. Run the Server & Connect a Self-Hosted Build

Start the Axum server locally:

```bash
cd server
createdb -h localhost murmur   # first time only
cp .env.example .env           # configure DATABASE_URL, DEEPSEEK_API_KEY, DASHSCOPE_API_KEY
cargo run --locked
```

To point the native client at your self-hosted HTTPS Emblem issuer and Murmur server, pass the compile-time environment variables when building (see [native/README.md](native/README.md#emblem-登录和时间线同步) for full details):

```bash
cd native
MURMUR_EMBLEM_ISSUER=https://auth.example.com \
MURMUR_API_ORIGIN=https://api.example.com \
MURMUR_PRIMARY_CALLBACK=https://api.example.com/oauth/callback \
MURMUR_OAUTH_CALLBACK=com.murmur.app:/oauth/callback \
cargo run
```

> **Production builds** must use an HTTPS Universal Link / App Link registered in Hydra and the corresponding OS domain association files. For local loopback OIDC + Axum integration testing without HTTPS setup, use `scripts/verify-murmur.sh full`.

---

## Verification & Testing

Run the unified verification script from the repository root (requires Rust stable and `rg`):

```bash
scripts/verify-murmur.sh doctor   # Read-only toolchain, Cargo manifest, and auth boundary checks
scripts/verify-murmur.sh smoke    # Fast headless guest & auth smoke journeys
scripts/verify-murmur.sh native   # Formatting, strict Clippy (-D warnings), and all headless UI tests
scripts/verify-murmur.sh full     # Native + Core + Server + cross-tier integration (private temp Postgres)
```

- `full` spins up an isolated temporary PostgreSQL cluster via `initdb` / `pg_ctl` / `psql`, executes local Axum + OIDC + mock-model integration tests, and cleans up on exit.
- Every run preserves structured logs under `debug/verification/`.
- For cross-platform voice recognition benchmarking (CER/MER, In-Vocab vs. OOV recall, TTFT & tail latency), see [tools/asr-eval/README.md](tools/asr-eval/README.md).

---

## Security, Privacy & Operations

- **Strict Identity Boundary**: Murmur delegates authentication to Emblem (RS256 JWTs, PKCE S256, canonical lowercase UUIDv7 `sub`). It never stores user passwords or provider-specific IDs.
- **Privacy by Default**: Local SQLite stores guest/account data per account; server runtime telemetry is disabled by default; voice data backflow can be toggled off in-app (keeping only anonymous basic counters).
- **Zero-Drift Server Releases**: Production server deployments and rollbacks are standardized through `scripts/deploy-server.sh` (clean-tree check, locked offline release build, PostgreSQL backup, smoke verification, and `--rollback`).

---

## Documentation

| Document | Scope |
| :--- | :--- |
| [native/README.md](native/README.md) | Native app workflows, voice capture, build targets, and packaging |
| [native/DESIGN.md](native/DESIGN.md) | *Obsidian & Silver* Liquid Glass UI/UX specification & platform rules |
| [crates/murmur-core/README.md](crates/murmur-core/README.md) | Rust client SDK API, SQLite sync state machine, conflict recovery, and Emblem auth |
| [server/README.md](server/README.md) | Axum API contracts, PostgreSQL schema v8, Orchest agents, and environment variables |
| [tools/asr-eval/README.md](tools/asr-eval/README.md) | Leakage-free cross-platform ASR evaluation suite |
| [CLAUDE.md](CLAUDE.md) | Contributor conventions, architectural invariants, and dev commands |

---

## License

[MIT](LICENSE) © 2026 Murmur Contributors
