# Verify friends and offline messages

Use only local synthetic accounts. The supervised sign-in client does not open an inbox.

## Packet and client fixtures

Run from the workspace root.

```sh
cargo test --locked -p vesper-proto --test packets
cargo test --locked -p vesper-engine --test client
```

Compare the five new [wire samples](packets.md) for presence, account names and offline retrieval. Check the following behavior on the loopback server.

- Calling `start_inbox` twice requests stored IMs once. An omitted list differs from an empty list. Closing before acknowledgement produces a separate offline request warning. Start logout with the request still pending. Withhold its acknowledgement and confirm logout. The warning must precede the confirmed logout event.
- The roster excludes self, duplicate and nil IDs. Two friends with the same display name retain separate presence, even when an earlier notification arrives after a newer one. An unrelated ID in a name response or presence notification never creates a friend.
- The engine requests only `GetDisplayNames` from the seed. A name service on another port receives no request. Only an account name reply for a listed ID supplies a fallback.
- Hold the first name response across a disconnect. After signing back in, release it and answer the current request with a different label. Only the second label should appear.
- Drop misaddressed, group and typing packets from the stored direct IM stream. Repeating a packet number must not show another line. Repeating the text with new packet numbers must preserve sender order and timestamps, even when two senders have the same name. A stored message from an object owned by the recipient must arrive as an object message. An avatar echo with the same sender ID must stay hidden.

## Two local clients

Run the [ordinary chat check](chat.md) and then `scripts/test-chat --friends`. Each starts and removes a separate isolated region. The second uses the friends build target. It inserts reciprocal rows into the disposable friends database before either avatar signs in. OpenSimulator's [offline module](https://github.com/opensim/opensim/blob/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Region/CoreModules/Avatar/InstantMessage/OfflineMessageModule.cs) calls an in-memory XML store on the container's loopback interface. The test supplies storage only. The simulator reports presence, saves the IMs and sends them back over UDP.

1. Ada sees Ben offline by account name. The pinned [SQLite provider](https://github.com/opensim/opensim/blob/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Data/SQLite/SQLiteUserAccountData.cs) cannot look up an uncached name in a batch. Ben sees Ada's display name from the region. Expect one friend each, with the other avatar's exact login ID.
2. Ben signs in, leaves and returns. Check Ada's online and offline events. Two identical IMs sent while Ben is away each produce a system storage notice. Neither notice changes the roster.
3. Ben receives both stored messages from Ada with nonzero timestamps. Sign in again and check for an empty retrieval and no replay. Verify all four sessions went offline and Compose removed its resources.

This checks the local protocol and an ephemeral backing store. It does not establish durable grid storage, live name behavior or Second Life delivery. Those require separately authorized supervised accounts.
