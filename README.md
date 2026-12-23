# Vesper Engine

Vesper Engine is the planned Rust core for [Vesper Viewer](https://github.com/vesper-viewer/vesper-viewer). It will handle connections to Second Life, friends, and chat independently of the user interface and 3D renderer.

The goal is to share the same core across phones, tablets, and desktops.

## Status

The `vesper-proto` library encodes and decodes Second Life UDP packets for connection setup, acknowledgements, nearby chat, instant messages and disconnects. Its `Session` type runs one avatar's session from login to logout. It resends lost packets, drops repeated ones, and reports whether the simulator acknowledged each message.

The library performs no network I/O. The caller supplies the socket, the login request and the clock. The workspace has no network client yet.

The design separates message formats and connection rules in `vesper-proto` from networking in a future `vesper-engine` crate.

## Development

Install [rustup](https://rustup.rs/). Use its Cargo executable first on your PATH. From the repository root, run the following commands.

```sh
rustup toolchain install --no-self-update
cargo install cargo-deny --version 0.22.3 --locked
git config --local core.hooksPath .githooks
cargo build --locked
scripts/check
```

The check runs rustfmt, Clippy and dependency license checks. GitHub Actions runs the same check and `cargo test --workspace --all-features --locked` on Linux. See [CONTRIBUTING.md](CONTRIBUTING.md) for sign-off instructions.

## License

The source code is available under the [Mozilla Public License 2.0](LICENSE). The license excludes the Vesper name and logo.

---

This software is not provided or supported by Linden Lab, the makers of Second Life.
