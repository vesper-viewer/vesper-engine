# Verify region events

A region sends teleport results and conference chat through its event queue, a long HTTP request that the region answers when it has news. A program asks for it with the `region-events` feature and `Client::listen_for_region_events`. Teleport events have an effect only while a program's [teleport](teleport.md) is under way. [Conference](conferences.md) events have an effect only with the `conferences` feature. The engine ignores the others.

Run these commands on Linux with Python 3, Docker and Docker Compose. Use disposable accounts and local servers only.

```sh
cargo test --locked -p vesper-engine --lib --all-features events
cargo test --locked -p vesper-engine --lib --all-features whole_session
scripts/test-chat
```

## Unit checks

The [queue tests](../../../../crates/vesper-engine/src/events/tests.rs) read a scripted server on loopback.

- Events arrive in order. Each batch is acknowledged by the next request. A batch with the number just handled is dropped. A lower number is a restarted count, not a repeat.
- An answer that is unreadable, oversized or not HTTP is not acknowledged. One bad event or a byte that is not UTF-8 does not hide the other events.
- An empty wait, a server error and an ended queue are retried. Quick answers are spaced 1, 2, 4 and then 8 seconds apart. An answer that took 8 seconds or more is followed at once.
- A queue address on another server and a redirect are refused.
- Stopping interrupts a held request, a half-sent answer and a pause.

The [client tests](../../../../crates/vesper-engine/src/client/region_events/tests.rs) use a scripted region.

- A client that does not ask never contacts the queue. After a refused login, the next one listens.
- Logout, a failed region entry, a close, a dropped client and a crash of the network thread each stop the listener. An event from an old region cannot reach the next session.
- A queue failure leaves chat working.
- A panic on the listening thread gives every pending send one outcome, then one `Closed`. The test panics while holding the session state and while not holding it. The network thread also ends at once.

The `whole_session` test is described in [unattended sign-in](unattended.md#unit-checks). With this feature it also looks for each region's port, the queue address and event text in the log. Remove the `max_level` features of `log` and the assertions in `events.rs` and `unattended.rs` in a scratch copy. This test must then fail.

## The disposable region

`scripts/test-chat` ends with `hold_in_region`. Ada listens and Ben does not. They exchange IMs, Ada receives an event, and both log out. The listening thread must be gone, and the region must log both logouts as in the [chat walkthrough](chat.md). OpenSimulator loses about half of its logout replies with or without a listener, so `LogoutUnconfirmed` is also accepted.

After a change to the listener, keep it open for an hour. Measure the same clients without listening for comparison.

```sh
scripts/test-chat --events 3600
scripts/test-chat --events 60 --deaf
```

The probe prints processor use and memory for both clients together. It fails above 1% of one core. After the wait it makes the region queue one more event, then checks chat and logout.

## Protocol evidence and limits

- The [EventQueueGet page](https://wiki.secondlife.com/wiki/EventQueueGet) describes the request, the answer and the retry rules. An idle wait can end as a 499 or 502, so the engine treats an error status as an empty wait. A 404 means that the region ended the queue.
- Linden Lab describes the [30-second wait](https://github.com/secondlife/viewer/issues/5569) and asks clients to retry slow failures at once and to slow down after quick ones. The simulator queues at most 100 events, and a teleport expires about 17 seconds after its result is queued. This is why the longest pause is 8 seconds.
- OpenSimulator holds an idle request for [58 seconds](https://github.com/opensim/opensim/blob/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Region/ClientStack/Linden/Caps/EventQueue/EventQueueGetModule.cs). It starts numbering at random and ignores the acknowledgement, so it never repeats a batch. Only the scripted server covers repeats.
- A region can send an old event again under a new number. The engine cannot detect that. Code that acts on an event must accept a duplicate.
- A stop during a name lookup or a TCP connection can leave the thread running for up to 10 seconds. It handles nothing in that time.

Nothing here has contacted Second Life. How the live service behaves is unverified.
