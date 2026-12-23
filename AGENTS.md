# Vesper Engine

## What this is

Vesper Engine handles Second Life connections for clients that supply their own interface and rendering.

## How to run it and its one check

Follow the [setup instructions](README.md#development). Run `cargo build --locked` and `scripts/check` from the workspace root.
The editor, pre-push hook and CI use the same check. Enable the hook with `git config --local core.hooksPath .githooks`.

## How it ships

[GitHub](https://github.com/vesper-viewer/vesper-engine) hosts issues, pull requests and CI.
A change is done when the [verification steps](.agents/skills/verify-engine/SKILL.md) pass, review is complete and CI passes on main after merge. There is no published release.

## Where terms live

Add agreed terms to [GLOSSARY.md](GLOSSARY.md).

## Terminal input checks

| Behavior | Enforced by |
| --- | --- |
| In the Linux sign-in and chat checks and their rehearsals, hide only the password. Restore terminal settings on cancellation. | Shared `Field` reader, `scripts/test-login`, `scripts/test-sign-in` and `scripts/test-chat-rehearsal` |

## Rules that no lint, type or test can hold

Keep message formats and connection rules in `vesper-proto`, independent of network and rendering code.
