# Verify a session

A session enters a region, exchanges messages over a network that loses, repeats and reorders packets, and logs out. The library does no I/O, so these checks need no account or simulator.

```sh
cargo test --locked -p vesper-proto --lib session::tests -- --skip model::
```

The [scenario tests](../../../../crates/vesper-proto/src/session/tests.rs) act as a library caller joined to a scripted region. Confirm these results.

- The region name arrives before `Event::Active`.
- A lost message from the ordinary client is resent with the same number and arrives once.
- Two identical messages stay two messages in both directions.
- Repeated and reordered packets each show one message.
- The [record of received packets](../../../../crates/vesper-proto/src/session/tests/received.rs) stays small. A region that numbers its pings leaves a gap in the record every five seconds. After a simulated week the session must take no more room than after an hour.
- A packet is remembered until at least 31 of the engine's own pings, or 155 seconds, have passed without another copy of it. OpenSimulator repeats a packet every three seconds at the slowest. The [Second Life documentation](https://wiki.secondlife.com/wiki/Packet_Accounting) describes three resends. The count stands still while the device sleeps, so a copy that waited on the socket is still recognized.
- A gap filled late, a copy from before the numbering restarted and a packet without a number each keep their place in the order. OpenSimulator sends its pings and acknowledgements without a number, so only these tests cover numbered pings.
- During an active session, the ordinary client reports a missing acknowledgement after three resends.
- Lost acknowledgements do not end an active session.
- Logout allows pending messages up to four seconds to settle. On a slow circuit, a late acknowledgement cannot override `Unconfirmed` or restart retries. Repeating logout does not reset the timer.
- The logout request starts a separate five-second reply wait. Only a matching `LogoutReply` confirms logout. Silence, `CloseCircuit` or `DisableSimulator` while waiting for that reply produces `LogoutUnconfirmed`.
- If movement completes without a region greeting, the ordinary client reports `TimedOut` at the 60-second entry deadline. The chat check requests logout and retains the entry failure even after confirmed cleanup.
- If the circuit code goes unacknowledged, the ordinary client reports `Unreachable` after exhausting its retry budget.
- If a cancelled login succeeds, the first batch contains the circuit code, movement completion and logout request in that order. No second login can start before it ends.

Then run the [model checks](../../verify-session-rules/SKILL.md). Confirm these additional results.

- `single_send_settles_without_retransmission` checks the `send_once` API used by supervised chat and its rehearsal. Without an acknowledgement, the send becomes unconfirmed within four seconds. The client transmits the message only once.
- `failed_chat_entry_keeps_the_grant_until_logout` checks that a missing circuit acknowledgement triggers logout. Late replies cannot open chat once logout starts.
- `logins_never_overlap` checks that only a pending login can answer a challenge. Cancellation removes this permission immediately and prevents the login from becoming active.

The login model generates no chat attempts. To verify send rejection, try nearby chat and an IM while login is pending, after cancellation and after a late success during logout. Each attempt must return `NotActive`. See [login verification](login.md) for the actual prompt and requests.
