# Verify Second Life UDP packets

## Run the codec as a library caller

Run these commands at the repository root. Both suites use only public types and methods.

```sh
cargo test --locked -p vesper-proto --test packets
cargo test --locked -p vesper-proto --test framing
```

The first suite compares decoded fields and encoded bytes for more than 40 messages. It covers circuit setup, movement, sending rates, region handshakes, pings, acknowledgements, nearby chat, instant messages, avatar profile requests and replies, online and offline notifications, map searches, teleport requests, cancellations and refusals, UUID name lookups, stored IM requests, group list requests and disconnects. It checks each shorter prefix against the allowed endings and flips each bit in turn.

The second suite checks malformed packets, lengths, zero coding, unknown messages, extensions and 8,192 deterministic random inputs. See [ACK framing](../../verify-ack-framing/SKILL.md) for the exhaustive trailer check and its limits.

## Check the independent samples

The hex strings in `crates/vesper-proto/tests/packets.rs` came from [node-metaverse 0.8.24](https://www.npmjs.com/package/@caspertech/node-metaverse/v/0.8.24), an MIT-licensed implementation. No JavaScript is needed to run the tests.

To reproduce a sample, use that version's message class with the fields beside the hex string. Encode text as UTF-8 with a final zero byte. Set the packet sequence to `0x01020304`. Set reliable delivery except for pings and PacketAck. Use the default zero coding, no extra header and no appended ACKs. Compare the hex output of `Packet.writeToBuffer` with the fixture. Never derive expected bytes from the Rust encoder.

Check extensions separately against the [Second Life packet layout](https://wiki.secondlife.com/wiki/Packet_Layout). The extra header follows the message number. The offset counts expanded bytes. Appended ACKs are outside zero coding. Older senders can omit a final variable block count. Newer ones can append fields.

These checks use synthetic data. They establish packet compatibility without testing delivery, login or a live region.
