# Verify a session

A session enters a region, exchanges messages over a network that loses, repeats and reorders packets, and logs out. The library does no I/O, so these checks need no account or simulator.

```sh
cargo test --locked -p vesper-proto --lib session::tests -- --skip model::
```

The [scenario tests](../../../../crates/vesper-proto/src/session/tests.rs) act as a library caller joined to a scripted region. Confirm these results.

- The region name arrives before `Event::Active`.
- A lost message is resent with the same number and arrives once.
- Two identical messages stay two messages in both directions.
- Repeated and reordered packets each show one message.
- A message with no acknowledgement is reported after three resends.
- Lost acknowledgements do not end an active session.
- Logout waits for a lost message, then reports `LoggedOut`. It reports `LogoutUnconfirmed` when nothing answers.
- A cancelled login logs out without entering the region. No second login can start before it ends.

Then run the [model check](../../verify-session-rules/SKILL.md), which covers every order of a small number of steps.
