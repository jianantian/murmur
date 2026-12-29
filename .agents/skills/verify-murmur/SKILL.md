---
name: verify-murmur
description: Verify Murmur Native capture, editing, login, account isolation and media cleanup after changes to the NSH client, murmur-core or Axum server.
---

## Launch

Run from the repository root on macOS with stable Rust and rg. Read [the feature map](features/README.md). Run the doctor first, then execute `scripts/verify-murmur.sh smoke`. Each test launches the NSH app with a new SQLite directory. The guest timeline is ready when 写下第一个念头 appears and murmur.sqlite3 exists. The account tests inject a fixture account and wait for its records. No persistent app or sign-in is required.

## Doctor

Run `scripts/verify-murmur.sh doctor`. Require exit zero for Rust, workspace manifests and the Emblem boundary. This does not check cached dependencies or database access. Cargo needs the locked private Emblem revision cached or authorized Git access.

## Drive

Use the feature recipes to inspect the exact actions and assertions. Run `scripts/verify-murmur.sh native` for formatting, strict Clippy and all headless journeys. Run `scripts/verify-murmur.sh full` for server or client-core changes. Full needs initdb, pg_ctl and psql on PATH, shared memory and loopback TCP. It creates a private Unix-socket PostgreSQL cluster, overrides TEST_DATABASE_URL inside the run and exercises local Axum and OIDC fixtures. Never substitute production credentials.

## Evidence

Keep the printed debug/verification directory. Report the revision, dirty paths, journey names, assertions reached and exit status from run.log. Check each selected test actually ran. Distinguish a blocked prerequisite from a failed assertion. Headless UI uses real views and SQLite, with simulated remote accounts. Full uses mock external models and in-memory object storage. Neither proves live cloud, signing or microphone behavior.

## Cleanup

Test fixtures own temporary data and loopback listeners. Full stops only its own cluster and removes its scratch directory on exit. Keep logs. Never stop system PostgreSQL. If interrupted, check the specific scratch path in the launch log before cleaning up.

## Helpers

`scripts/verify-murmur.sh` defaults to smoke. Run one suite at a time to avoid CPU contention on UI deadlines. All modes except doctor retain evidence under a unique directory.
