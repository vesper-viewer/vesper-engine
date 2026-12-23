# Private Linux chat check

This optional executable can connect to Second Life. **Build only.** Do not run it for automation or offline development. A prior sign-in check does not authorize chat. The private Linux identifier is provisional. Verify clearance, service requirements, the test location and one consenting peer before any human session.

## Offline verification

```sh
cargo build --locked -p vesper-cli --features supervised-chat --bin vesper-chat
cargo test --locked --workspace --all-features
cargo test --locked -p vesper-proto --lib session::tests::model -- --nocapture
scripts/test-login
scripts/test-sign-in
scripts/test-chat-rehearsal
scripts/test-chat-rehearsal --opensim
```

The default build, the immediate sign-out feature alone and the rehearsal feature alone must each refuse to build this target. The [login tests](login.md) cover HTTPS trust and routing with synthetic inputs. The supervised socket must have no local port until the simulator is known. A child process checks that running out of descriptors stops the attempt before credentials. Run as an ordinary user to check worker creation failure too. Linux exempts root from the process limit. The engine tests exercise cancellation and self-selection using a synthetic grant and a loopback socket. The session model checks that the single-send API never retransmits when the acknowledgement is lost and that pending sends resolve before logout. Use the [rehearsal](chat-rehearsal.md) for the shared terminal and two local avatars.

The consent check exercises the shared prompts and guards in a test target with no login step. It does not exercise the service entry points. The rehearsal runs the same draft, confirmation and single-send logic against synthetic HTTPS and UDP peers. Check that a queued line, a bracketed paste and a wrong destination cannot authorize a send. Verify the delayed and missing acknowledgement cases and both receivers in the disposable region. See the [rehearsal results to expect](chat-rehearsal.md#automated-walkthrough).

These checks leave the service executables unstarted. There is no runtime endpoint or trust override in the supervised client. Keep only outcomes in test evidence.

## Human walkthrough after separate approval

1. Use a private, unrecorded Linux terminal with bracketed paste support. Start `vesper-chat` with no arguments. Enter the agreed peer's full avatar UUID. Verify the recipient, data disclosure and fixed login address before typing `CHAT ONCE`.
2. Enter the username and password. Only the password is hidden. If asked, enter one verification code. Stop on any terms request, refusal or uncertain login. There is no automatic acceptance or follow-up attempt.
3. Check both avatar IDs. Type `/nearby wave` only where a public message is appropriate. Read the public preview. Type the full `SEND NEARBY` phrase with its fresh digits, or `cancel`. For `/im hello`, verify the UUID and text before typing the displayed `SEND IM` phrase with its digits. Never paste commands. The digits belong only to that preview.
4. Check receipt with the peer in both directions. Only the selected peer's messages and related notices are displayed. Nearby remains public. A region acknowledgement cannot confirm recipient delivery. An unconfirmed send may have arrived.
5. Type `/quit` or press Ctrl-C. Empty input or a full terminal input buffer also ends the chat without sending the draft. Wait for pending results and the logout report. Check session status separately after any uncertainty. Do not retry. Close the terminal to discard scrollback.

The command does not fetch stored messages or save a transcript. Other participants and services can keep messages. Offline proof cannot establish live delivery, permission or service compatibility.
