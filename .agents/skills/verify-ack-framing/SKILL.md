---
name: verify-ack-framing
description: Check every LLUDP appended ACK count and trailer truncation for a zero-coded ping after changing packet boundaries or zero decoding.
---

# Verify appended acknowledgements

An ACK trailer must never supply missing bytes to the message decoder. A wrong split can change a ping or acknowledge the wrong packet.

## Run

Use the repository's pinned Rust toolchain. Run this command at the repository root.

```sh
cargo test --locked -p vesper-proto --test framing all_ack_counts_keep_the_trailer_out_of_the_body -- --exact
```

Confirm that one test ran and passed. The test exhausts the finite set below against the public decoder. It needs no separate model or service.

- The body is a zero-coded `CompletePingCheck` with ping ID zero. The sequence is one. There is no extra header.
- For each count from 1 through 255, the trailer contains the sequence numbers 1 through that count in network order. The test checks every decoded ACK and the ping.
- For each count, the test keeps every shorter prefix of that trailer and restores the count byte. Each truncated packet must return an error.

This covers every count and truncation length for that packet family. It does not exhaust payloads, ACK values or the rest of the protocol.

## Diagnose and maintain

For a failure, compare the count and prefix length with the [packet layout](https://wiki.secondlife.com/wiki/Packet_Layout#Appended_Acks). Each ACK takes four bytes. A split inside the zero run leaves a partial ping. A complete ping with the wrong ACKs points to the order or boundaries of the trailer.

The check covers `Packet::decode` and `expand` in `crates/vesper-proto/src/lib.rs`, plus ping decoding in `src/message.rs` in that crate. The test is in `crates/vesper-proto/tests/framing.rs`. Last checked at `7ef99b59b5a5`. After changing these paths, compare the bounds with the wire format and rerun the command. Update the revision only after confirming the check still matches the code.
