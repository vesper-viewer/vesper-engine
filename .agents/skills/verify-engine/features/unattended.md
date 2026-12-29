# Verify unattended sign-in

Run these commands on Linux with Python 3.10 or later, OpenSSL and Docker Compose. Use disposable accounts and local servers only. Never call `Destination::SecondLife` in a check.

```sh
cargo test --locked -p vesper-engine --lib --features unattended-login unattended
scripts/test-unattended
scripts/test-chat
```

## Unit checks

The [tests](../../../../crates/vesper-engine/src/unattended/tests.rs) answer the login in memory or on loopback.

- The first request sends integer zero in both consent flags. A flag changes to one only after the server asks for terms or for the notice, and stays that way. Asking again for the same thing ends the login. Canceling before the next request leaves the latest demand unaccepted.
- Each request to the fixed Second Life address carries the channel `Vesper Linux Bot`, the caller's version and the Linux fields. A local server receives no device fields.
- Every refusal gets its own reason. An unknown code appears only if it has no digits, because a hash, session ID or seed that the server echoed has digits.
- A whole session over loopback runs with a logger that records every level. The password, hash, session ID, circuit code, seed and region ports must not appear in the log, the errors or `Debug` output. Remove both `max_level` features of `log` and the assertion in `unattended.rs` in a scratch copy. This test must then fail.

## The built program

`scripts/test-unattended` runs the [example](../../../../crates/vesper-engine/examples/unattended.rs) with no controlling terminal and no input. It uses a disposable HTTPS server that only the child process trusts. Check these results.

- The program signs in directly, after terms and a notice, and after a notice and terms. It prints what it accepted.
- A wrong password, an avatar who is still online, a repeated demand and a code request each print a different reason. The report includes terms accepted before the refusal.
- An untrusted certificate stops the program before it sends the login.
- The program prints every log message. None contains the password, hash, session ID or seed.

`scripts/test-chat` then runs the same program inside the disposable OpenSimulator region. The hash must work there, a wrong password must return `WrongPassword`, and an account that another client holds must return `StillOnline`. The program exits successfully once the avatar has entered the region. An unconfirmed logout prints `Closed: LogoutUnconfirmed` and does not change the exit code, unlike the `vesper` command.

## Protocol evidence and limits

- The [login parameters](https://wiki.secondlife.com/wiki/Current_login_protocols) list `passwd` as `$1$` and an MD5, `agree_to_tos` and `read_critical`. The page does not describe refusals. The [MFA note](https://wiki.secondlife.com/wiki/User%3ABrad_Linden/Login_MFA) shows that a refusal has a `reason` and a `message_id`.
- The [published viewer](https://github.com/secondlife/viewer/blob/702f3a290c8c8c50898c1e7acc01f0d51b5aa3f1/indra/newview/lllogininstance.cpp) keeps an accepted flag for the rest of the attempt. It sends `extended_errors` as integer one to ask for `message_id`, and so does this client. Without that code, an earlier session that is still closing can look like a wrong password. Its [strings](https://github.com/secondlife/viewer/blob/702f3a290c8c8c50898c1e7acc01f0d51b5aa3f1/indra/newview/skins/default/xui/en/strings.xml) name the refusals that `Route::refusal` sorts. The spelling `LoginFailedAcountSuspended` is theirs. These are observed facts. No code comes from the viewer.
- OpenSimulator uses `key` for [region and inventory faults](https://github.com/opensim/opensim/blob/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Services/LLLoginService/LLLoginResponse.cs#L62-L89) as well as a wrong password. It uses `presence` for restricted logins and unverified accounts as well as an avatar who is already online. For a local server only, the engine reads the message to tell them apart, and reports the others as `Unavailable`.
- The channel follows the [naming rules](https://wiki.secondlife.com/wiki/Channel_and_Version_Requirements). An account that a program mainly operates must be marked as a [scripted agent](https://wiki.secondlife.com/wiki/Linden_Lab_Official:Scripted_Agent_Policy) by its owner.

Nothing here has contacted Second Life. Which of these codes the live service sends is unverified.
