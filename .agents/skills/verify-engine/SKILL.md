---
name: verify-engine
description: Verifies the Vesper Engine Rust workspace and the disposable OpenSimulator region.
---

# Verify Vesper Engine

## Launch

Follow [Development](../../../README.md#development) from the repository root. Use a separate checkout for each run. Cargo tests need no external service. The chat walkthrough requires Linux, Python 3, Docker and Compose.

## Doctor

Run `cargo metadata --locked --no-deps --format-version 1`. Check that `vesper-proto` and `vesper-engine` are libraries and `vesper` is a binary in this checkout and the target directory belongs to this run.

## Drive

Follow the [feature map](features/README.md). Run `scripts/check` and `cargo test --workspace --all-features --locked`. An empty test suite proves no user behavior.

## Evidence

Save the revision, working tree status, commands, exit codes and observed artifacts under `target/verification/`. Attach the relevant results to the pull request.

## Cleanup

For both region and chat checks, confirm that each walkthrough removed its own Compose project. Keep the evidence until handoff. Do not clean a shared target directory.
