# Vesper Engine

Vesper Engine is the Rust core for [Vesper Viewer](https://github.com/vesper-viewer/vesper-viewer). It has no user interface or renderer. The workspace includes a terminal client for testing chat.

## Status

Two clients can sign in to a local OpenSimulator region, exchange nearby chat and instant messages, show typing, look up a nearby avatar’s profile and log out. The client accepts IPv4 loopback addresses only. Use disposable test accounts. The login request uses plain HTTP. Real Second Life login, friends, group chat and offline storage are outside this version.

- `vesper-proto` encodes and decodes UDP packets. Its `Session` handles region entry, acknowledgements, retransmission, duplicate packets and logout without network I/O.
- `vesper-engine` runs login and the UDP connection. It delivers events in arrival order and requests no textures.
- `vesper-cli` builds the `vesper` command.

## Try local chat

After [setup](#development), run `scripts/test-chat` on Linux with Python 3, Docker and Docker Compose. The script builds a fresh region and runs the clients on its isolated loopback network. It creates temporary accounts, prints their conversation and removes the project. The first build downloads OpenSimulator and dependencies.

For an interactive session with your own disposable loopback region, run the following command in the same network namespace as the region. Replace the names with an existing test avatar.

```sh
cargo run --locked --bin vesper -- http://127.0.0.1:9000/ Ada Resident
```

Enter the password at the prompt. Piped input uses the first line for the password. Wait for the region name. Type a line for nearby chat or use `/im <avatar ID> <text>` with the UUID shown beside a speaker. The CLI prints usage for `/IM` and `/msg`. It also rejects `/im` or `/msg` joined directly to a UUID, regardless of case. Other unrecognized commands can appear in nearby chat. Use `/profile <avatar ID>` to read the avatar’s About and Born On fields. Send `/typing on` and `/typing off` nearby or append the peer UUID to either command for an IM. Use `/quit`, Ctrl-D or Ctrl-C to log out.

## Use the engine

Call `Client::new()` for a client and its event receiver. Call `log_in` off the UI thread with the URL and `Credentials` containing the first name, last name and password. The caller splits the name. Login returns the avatar ID and name or a displayable `LoginError`. The session never receives the password. Wait for `Event::Active { region }` before sending.

Call `send` with `Conversation::Nearby` or `Conversation::Im(peer)` and up to 1,023 bytes of UTF-8 text without a zero character. Display each accepted send once. Repeated text gets a new `SendId` and the engine filters the avatar’s own echoes. Messages and typing events include the conversation, speaker ID, name and kind.

Call `request_profile(avatar)` only when the user chooses to view a profile. Use the same `SpeakerKind::Avatar` speaker ID as for an IM. Keep the returned request ID and compare it and the avatar ID with `Event::Profile` before displaying a result. The event replaces a chat acknowledgement for this request.

A successful lookup returns optional About and Born On text. An empty field means the region supplied no value. A newer selection supersedes a pending request. Logout ends it. The engine reports an unavailable profile if the region returns its unknown-avatar placeholder, the request goes unconfirmed or no matching reply arrives within a minute. The protocol identifies the requesting agent and the selected avatar. It carries no session ID or request number. Each login uses a new socket. Within the same process, the engine avoids reusing a closed circuit’s port for one minute, the profile reply window. It cannot distinguish successive replies about the same avatar on one circuit, or an older reply that arrives after the port is reused.

Each accepted chat send gets one outcome. `Acknowledged` means the region received the packet. An offline recipient can still produce a system message in the same conversation. `Unconfirmed` means the acknowledgement never arrived. Retrying can create a duplicate.

Call `log_out` to cancel a login or end a session. A late success queues circuit setup, movement completion and logout together. OpenSimulator briefly registers the avatar so it can clear the online status. The canceled client never becomes active. An active session allows up to four seconds for pending sends and five more for the logout reply. Keep reading until `Closed` after any successful login. Only a matching logout reply confirms logout. If the circuit closes while waiting for that reply, the client reports an unconfirmed logout. A failed login returns an error without a closing event.

## Development

Install [rustup](https://rustup.rs/). Use its Cargo executable first on your PATH. From the repository root, run the following commands.

```sh
rustup toolchain install --no-self-update
cargo install cargo-deny --version 0.22.3 --locked
git config --local core.hooksPath .githooks
cargo build --locked
scripts/check
```

The check runs rustfmt, Clippy and dependency license checks. GitHub Actions runs the same check, `cargo test --workspace --all-features --locked` and `scripts/test-chat` on Linux. See [CONTRIBUTING.md](CONTRIBUTING.md) for sign-off instructions.

## License

The source code is available under the [Mozilla Public License 2.0](LICENSE). The license excludes the Vesper name and logo.

---

This software is not provided or supported by Linden Lab, the makers of Second Life.
