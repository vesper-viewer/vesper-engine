# Verify chat

Run from the repository root on native Linux with Python 3, Docker and Compose. Use only disposable accounts. The [region walkthrough](opensim.md) covers isolation and readiness separately.

```sh
cargo test --locked -p vesper-engine -p vesper-cli
cargo run --locked --bin vesper -- --help
scripts/test-chat
```

The Cargo tests exercise a delayed login and a scripted region over loopback HTTP and UDP. Check that a canceled login sends the circuit code, movement completion and logout in one batch. Two identical sends get distinct IDs. Acknowledging only the second and disconnecting reports the first as unconfirmed before closure. A reply after the logout deadline must leave logout unconfirmed. For profiles, verify that a new selection supersedes the previous request. A reply for a previous selection of a different avatar or a mismatched agent must never fill the selected profile. Sign back in with the same client and request the same avatar. Check that the request ID changes and a different region cannot supply the result. The port selection test offers a newly retired port first. The next socket must use a different port to keep delayed replies from the same region out of the new login during the one-minute reply window. Within a circuit the protocol cannot distinguish successive replies for the same avatar. The CLI tests cover malformed IM commands and terminal control characters. Try `/im`, `/IM`, `/msg` and `/MSG` with and without a space before a UUID, followed by text. Only lowercase `/im` with a space should send an IM. The other seven inputs must print usage without sending nearby text. For nearby chat, a scripted region sends each volume, both fully and partly audible, and values the engine does not know. Check that every line arrives. An unknown volume must be `Other` and an unknown audible value must not count as fully heard. With the CLI piped to a reader that closes after the first line, check that the next write initiates logout and the process exits without a panic.

The script runs two copies of the built command inside a fresh region with no published ports. Check the transcript for these results.

- Ada enters Welcome Area before Ben signs in. Each speaker keeps the same ID in nearby chat and IMs.
- Each client sees typing start and stop in both conversations. Each intentional repeat appears twice per client. An extra echo or missing copy fails the check.
- Each avatar asks for the other’s profile. Verify the returned ID, empty About and Born On date. The unknown avatar must produce an unavailable result.
- After the region logs that it removed Ben’s capabilities, Ada sees a system reply with Ben’s ID for the undeliverable IM. Malformed commands, oversized text and a wrong password produce errors.
- For each logout the region must log the request, offline status and removal. OpenSimulator can close the circuit before the reply arrives. A confirmed logout exits successfully. An unconfirmed one must print the warning and exit with failure even when the region removed the avatar.
- The script runs the otherwise ignored `cancel_in_region` test in the same region. Canceling before the login response must close the session without activating it. OpenSimulator briefly registers a root agent to clear grid presence. Check the new log entries for the logout request, offline status, root agent removal and capability removal. The same previously used account must sign back in on its first attempt. A child agent removal alone can leave the account online.
- The [unattended example](unattended.md) signs in to the same region from a stored hash with no terminal. It then meets a wrong password and an avatar who is still online.
- The script runs `loudness_in_region`. Ada whispers, talks and shouts. Ben must see `Whisper`, `Say` and `Shout`, each fully heard. An IM must have no volume. OpenSimulator marks all chat fully audible and sends nothing to avatars out of range, so only the scripted region covers partly heard chat.
- The script runs `look_up_strangers_in_region`, which asks for the [display name](names.md) of an avatar who is not a friend.
- The script then runs `crash_in_region`, which makes Ada's network thread panic while Ben is online. Check that her pending message is unconfirmed, one closing event follows and nothing comes after it. OpenSimulator refuses her first new login and removes the old avatar. When a retry succeeds, she hears Ben again. Ben's session must never close or lose a message.

The unit tests in [crash_tests.rs](../../../../crates/vesper-engine/src/client/crash_tests.rs) force the same panic during region entry, with several requests pending and during logout. They panic both while waiting for a packet and while holding the session state.

After a change to the send or receive path, time delivery with `scripts/test-chat --delivery`. It prints the typical, 95th percentile and slowest times for 400 messages from the call to `send` until the other avatar's event. It fails above 5 ms at the 95th percentile. Compare with the base revision on the same machine, because CI does not run this check. After a change to login, time it with `scripts/test-chat --sign-in`. It alternates 20 ordinary and 20 unattended sign-ins, from the call until the avatar can chat. It fails above 150 ms at the 95th percentile.

Save the transcript and check that Compose removed the named container and image, including after a failure. The script needs a fresh region for every run.
