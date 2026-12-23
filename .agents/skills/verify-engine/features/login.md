# Verify local login

Use Linux with Python 3.10 or later, a terminal that supports pseudo-terminals and OpenSSL with `req -addext`. Use disposable data only. No client should contact a grid.

```sh
cargo test --locked -p vesper-engine --test client
scripts/test-login
```

The Rust tests refuse remote login and simulator addresses, malformed responses, duplicate fields and server-directed handoffs. Plain HTTP must never prompt or retry a challenge. Check [local chat](chat.md) separately for a full OpenSimulator session.

The CLI and the Rust test binary must also run inside the pinned OpenSimulator image. After changing TLS or other native dependencies, run `scripts/test-chat` on Linux. A pass on the host alone can miss a newer C library requirement in either binary.

The script drives the CLI on loopback. It generates temporary keys and certificates and sets `SSL_CERT_FILE` only for the child process. Leave the system trust store alone. Expect nine passes.

- An untrusted certificate and a trusted certificate for the wrong IP each fail before the client sends the login body.
- A redirect to HTTP receives no follow-up request.
- A piped second line cannot answer a challenge. A malformed code and Ctrl-C at the prompt also stop before a retry.
- A refused code or a second challenge ends the login. Neither produces a third request.
- A successful challenge preserves the leading zero and sends the same password digest to the same endpoint. Only success opens the circuit and gets a matching logout reply.

The script checks both requests for the test channel and version, an empty remembered-device field and the expected token. It checks terminal output for leaks of the disposable password, digest, code and server marker. Temporary files and processes go away at exit.

## What remains unverified

The [MFA protocol note](https://wiki.secondlife.com/wiki/User%3ABrad_Linden/Login_MFA) describes the challenge, retry and optional remembered-device value. The [account guide](https://wiki.secondlife.com/wiki/KB2/Account_credentials) describes the six-digit code. The fixture starts with empty `token` and `mfa_hash` fields, handles `mfa_challenge` once and never saves the returned hash.

The [channel and version rules](https://wiki.secondlife.com/wiki/Channel_and_Version_Requirements) require a distinct channel and a four-part version. The [third-party viewer policy](https://go.secondlife.com/corporate/third-party-viewers) covers chat clients, viewer identity, account data and IP and MAC handling. It also sets disclosure and login and About requirements for distribution. [Directory participation](https://wiki.secondlife.com/wiki/Linden_Lab_Official%3AThird_Party_Policy_and_Viewer_Directory_FAQ) is a separate matter.

Before any live work, confirm authorization, a unique viewer identity, the platform and device fields the service expects, and how the user handles any terms prompt. The [historical login reference](https://wiki.secondlife.com/wiki/Current_login_protocols) lists fields such as `platform`, `mac` and `id0`. It does not establish current mobile requirements. These tests establish no live login, handoff, chat or logout compatibility.
