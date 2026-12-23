---
name: verify-engine
description: Verifies the Vesper Engine Rust workspace and the disposable OpenSimulator region.
---

# Verify Vesper Engine

## Launch

Follow [Development](../../../README.md#development) from the repository root. Use a separate checkout for each run. The library checks need no account or service. Changes to `tools/opensim` also require Docker and Compose.

## Doctor

Run `cargo metadata --locked --no-deps --format-version 1`. Check that `vesper-proto` is a library in this checkout and the target directory belongs to this run.

## Drive

Follow the [feature map](features/README.md). Run `scripts/check` and `cargo test --workspace --all-features --locked`. An empty test suite proves no user behavior.

## Evidence

Save the revision, working tree status, commands, exit codes and observed artifacts under `target/verification/`. Attach the relevant results to the pull request.

## Cleanup

For region checks, confirm that the [OpenSimulator walkthrough](features/opensim.md) removed its Compose project. Keep the evidence until handoff. Do not clean a shared target directory.
