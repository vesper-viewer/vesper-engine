# Rehearse terminal chat on Linux

This is a local test. Use disposable avatars and synthetic messages. Do not enter real credentials, codes or avatar IDs. The command accepts no grid address and uses the Vesper Offline Test identity. It has no production route.

## Automated walkthrough

Run from the workspace root on Linux with Python 3.10 or later, OpenSSL, Docker and Compose. Run one region at a time.

```sh
scripts/test-chat-rehearsal
scripts/test-chat-rehearsal --opensim
```

The first command creates a disposable HTTPS login service, trusted only by the child, and a UDP simulator. It drives the terminal through a pseudo-terminal. Check the following results.

- Declining, entering a nil peer or piping input stops before login. A redirect, handoff, terms request, repeated challenge or remote simulator ends the attempt. The challenge accepts a single six-digit test code, including a leading zero.
- A grant after cancellation triggers immediate logout. Choosing your own avatar never opens a draft. If the simulator ignores circuit setup, the client requests logout. Even if Ctrl-C arrives during cleanup and logout succeeds, the failed entry must be reported and the command must exit with a nonzero status.
- Messages from strangers, groups and objects and IMs for someone else stay out of the exchange. Control characters in the peer's text are escaped. Queued lines and bracketed pastes of the exact confirmation do not send.
- Canceling at the preview sends only logout. A pending message is sent once. A late acknowledgement or a missing one must produce a send result before logout. A wrong-session reply cannot confirm logout. Losing the circuit after sending yields an unconfirmed send and an unconfirmed logout.

The second command creates two test accounts in a disposable region without external networking. It runs two copies of the rehearsal client. Verify public and private messages in both directions, rejection of bare text and incorrect confirmations, cancellation of a draft, a system notice after the peer leaves, and removal of both sessions and the Compose project.

## Human walkthrough

Inside an isolated test region, use a private terminal for each test avatar. Build the binary with `cargo build --locked --bin vesper-chat-rehearsal --features chat-rehearsal`. Run `vesper-chat-rehearsal --opensim` inside the region's network namespace. It uses plain HTTP at 127.0.0.1 port 9000 for test accounts only. The alternative `--https PORT` requires a trusted synthetic login service on 127.0.0.1.

1. Verify the displayed endpoint and type `REHEARSE CHAT`. Enter the other test avatar's full lowercase UUID, then your own test username and password. Only the password is hidden. Answer a test code prompt only on HTTPS.
2. Compare the peer ID with the other terminal's own ID. Only the selected peer's messages and related system notices appear. Nearby remains public to everyone in range.
3. Enter `/nearby wave`. Check the public preview and type `SEND NEARBY` followed by the six digits shown. Enter `/im hello`, verify the full recipient ID and text, then type `SEND IM` followed by its new digits. Enter `cancel` to discard a preview. Repeat from the other terminal and verify actual receipt on each side.
4. Enter `/quit` or press Ctrl-C. Wait for the logout result. A region acknowledgement does not establish peer receipt. An unconfirmed message may have arrived. Check session status after an uncertain logout. Never retry automatically.

The command does not retrieve stored IMs or save a transcript. Use an unrecorded terminal and close it after testing. This exercise establishes no live service behavior, permission or account eligibility.
