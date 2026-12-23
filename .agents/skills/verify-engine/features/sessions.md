# Verify a session

A session enters a region, exchanges messages over a network that loses, repeats and reorders packets, and logs out. The library does no I/O, so these checks need no account or simulator.

```sh
cargo test --locked -p vesper-proto --lib session::tests -- --skip model::
```

The [scenario tests](../../../../crates/vesper-proto/src/session/tests.rs) act as a library caller joined to a scripted region. Confirm these results.

- The region name arrives before `Event::Active`.
- A lost message from the ordinary client is resent with the same number and arrives once. The supervised chat check and its rehearsal use `send_once` instead. Verify one transmission even when the acknowledgement is lost.
- Two identical messages stay two messages in both directions.
- Repeated and reordered packets each show one message.
- During an active session, the ordinary client reports a missing acknowledgement after three resends. A single-send message becomes unconfirmed after four seconds.
- Lost acknowledgements do not end an active session.
- Logout allows pending messages up to four seconds to settle. On a slow circuit, a late acknowledgement cannot override `Unconfirmed` or restart retries. Repeating logout does not reset the timer.
- The logout request starts a separate five-second reply wait. Only a matching `LogoutReply` confirms logout. Silence, `CloseCircuit` or `DisableSimulator` while waiting for that reply produces `LogoutUnconfirmed`.
- If a chat check never receives a circuit acknowledgement or movement completes without a greeting, verify logout starts on the same circuit. A late greeting must never open chat. The ordinary client still reports an unreachable region after its usual retry budget.
- If a cancelled login succeeds, the first batch contains the circuit code, movement completion and logout request in that order. No second login can start before it ends.

Then run the [model check](../../verify-session-rules/SKILL.md). The login search checks that only a pending login can answer a challenge and that cancellation removes this permission immediately. A cancelled login never becomes active. See [login verification](login.md) for the actual prompt and requests. It generates no chat attempts. To verify send rejection, try nearby chat and an IM while login is pending, after cancellation and after a late success during logout. Each attempt must return `NotActive`.
