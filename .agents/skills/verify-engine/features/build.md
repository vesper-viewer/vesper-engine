# Build the Rust library

## Sub-features

Build `vesper-proto` with the locked dependencies and generate its public documentation.

## How to get to it (user POV)

Open the repository root in a terminal after setup.

## Driving it with Cargo

Run `cargo build --locked -p vesper-proto`, then `cargo doc --locked --no-deps -p vesper-proto`. Check that Cargo produces a nonempty `target/debug/libvesper_proto.rlib` and open `target/doc/vesper_proto/index.html` as text to confirm the crate name.

## Gotchas

If Cargo reports another target directory, use the location from `cargo metadata`. Build success alone says nothing about Second Life connectivity.
