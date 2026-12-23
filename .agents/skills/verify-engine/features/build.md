# Build the Rust library

## Sub-features

Build `vesper-proto` with the locked dependencies and generate its public documentation.

## How to get to it (user POV)

Open the repository root in a terminal after setup.

## Driving it with Cargo

```sh
cargo build --locked -p vesper-proto --message-format=json
cargo doc --locked --no-deps -p vesper-proto --message-format=json
```

In each command's output, find the `compiler-artifact` message for `vesper_proto`. Use its `filenames` to check that the built `.rlib` is nonempty and the generated `index.html` contains `vesper_proto`.

## Gotchas

Cargo can put artifacts in a target-specific subdirectory below the root reported by `cargo metadata`. Build success alone says nothing about Second Life connectivity.
