# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Product Context

Murmur（念念）is an AI-powered thought capture and organization app. Core philosophy:
- **Frontend**: Minimal friction input (text, voice, images, links)
- **Backend**: Heavy AI processing (auto-tagging, clustering, summarization)
- **Value**: Not just capture, but "resurfacing" - helping users rediscover connections

Key concepts:
- **Fragments**: Raw user inputs (thoughts, voice notes, screenshots)
- **Threads**: AI-grouped related fragments forming themes
- **Entities**: Structured objects (people, projects, decisions, habits)
- **Resurfacing**: Proactive reminders of related/recurring content

Design principles:
- Chat-like input, not document editing
- No manual organization required
- "Warm, light, non-pressuring" UX tone

## Architecture

### v1.0 Scope (Current)
- Native: Rust + NSH in `native/` (iOS + Android + macOS + Linux + Windows)
- Core: Shared Rust client library in `crates/murmur-core/`
- Server: Rust + Axum (async-first)

### Separation of Concerns
- **Client (`native/` + `crates/murmur-core/`)**: Capture, local SQLite cache, upload queue, display threads/summaries/spines
- **Server**: All AI processing (understanding, tagging, clustering, summarization)

### Server Tech Stack
- Rust stable, Axum, Tokio, SQLx and PostgreSQL (schema v8). Run Cargo from server/.
- Orchest 0.11.0 (crates.io) AgentRun for fragments, threads, summaries and spines (`orchest`, `orchest-provider`, `orchest-storage`). The organizer projects validated context between isolated runs. Transcription goes through galac-voice 0.4.0 (crates.io) `cloud` engine, Orchest provider underneath.
- Production server releases run exclusively via `scripts/deploy-server.sh` (zero-drift git clean check, clippy + unit tests, locked vendor sync, Postgres backup, offline release build, smoke checks, `--rollback`).
- Load server/.env before Tokio starts. Process variables take precedence.
- ASR uploads map to a galac-voice `Format` (from the file extension, default `m4a`); formats the SDK cannot express, such as `amr`, return 415. Empty transcripts surface as the SDK's `NoSpeech` and return 422. The default model is `qwen-audio-3.1-asr-flash`.
- Timezone: DB timestamps are stored as UTC ISO strings; daily/weekly summary boundaries, summary date keys and scheduler times (daily 23:50, weekly Sunday 23:55) use local time in `TIMEZONE` via `src/library.rs`. Never compute a "day" from `Utc::now()`.
- Fragment enrichment (title/tags/type/entities/thread) runs synchronously in the create request (no job queue) and never fails the request: the outcome is stored in `enrichment_status` (`pending`/`done`/`failed`) + `enrichment_error`. Transient LLM errors (`src/model.rs`) get a bounded retry with backoff in `src/fragments.rs`; failed fragments are retried via `POST /fragments/{id}/reprocess` and `POST /fragments/reprocess-failed`. Extracted `entities` are stored as a JSON list on the fragment.
- `threads.fragment_count` is always recomputed from the fragments table (`db::recount`) in the same transaction as the fragment change, never incremented; a thread with no fragments is deleted. `db::open()` runs an idempotent repair of counts/empty threads on every start.
- Summaries store a `source_hash` of their period's fragments (id + content); `GET /summaries/today` / `this-week` and the scheduler regenerate only when it changes (`POST /summaries/generate` with `force: true` always regenerates). Schema lives in `server/src/schema.sql`. No legacy migrations.

## Development Workflow

通用研发流程、分支规范、Agentic 开发原则、文档规范已配置在用户级 `~/.claude/CLAUDE.md`，所有项目自动生效。

## Code Standards

### File Structure
```
crates/murmur-core/  # Shared Rust client core (SQLite, auth, voice, sync)
native/src/          # NSH pure Rust client UI & host
server/src/
  main.rs, lib.rs     # startup, middleware and routing
  auth.rs, db.rs      # OIDC and PostgreSQL
  fragments.rs, library.rs, spines.rs, spines/domain.rs
  model.rs, prompts/  # providers and prompts
  tests.rs            # local HTTP contract tests
```

## Development Commands

**Note**: This is a monorepo — always `cd` into the correct subdirectory before running commands.

### Server
```bash
cd server
createdb -h localhost murmur  # once
createdb -h localhost murmur_test  # once
export TEST_DATABASE_URL=postgresql://localhost/murmur_test
cp .env.example .env
cargo run --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

### Running Single Tests
```bash
# Server - single test
cd server && cargo test --locked idempotency
```

### CI
Run applicable checks locally for development, PRs and merges. Pushing or
merging does not authorize GitHub CI. Reserve hosted minutes for necessary
pre-release verification or a specific gap explicitly approved by the owner.
Run only the necessary workflow after local checks. Diagnose failures locally
and avoid automatic retries. Documentation-only changes use no GitHub CI.

Manual runs default to `purpose=skip`. Use `release` for necessary release
checks or `approved-exception` for an approved verification gap. Selecting
a purpose does not grant approval. Both `ci.yml` and `quality.yml` are manual only.

### Native (NSH)
```bash
cd native
cargo check --all-targets
cargo test
cargo run                      # desktop dev host (macOS / Linux / Windows)
```

## Documentation Standards

模板: `docs/TEMPLATE.md`（文档规范详见用户级配置）

## MVP Scope

**Must have (v1.0)**:
- Text + voice input with chat-style timeline
- Auto title generation
- 2-4 auto tags per fragment
- Content type recognition
- Basic thread grouping
- Daily/weekly summaries

**Explicitly out of scope**:
- Complex folder systems
- Heavy text editor
- Knowledge graph visualization
- Manual configuration
- Agent auto-execution
- Social features
