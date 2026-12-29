# Verify iPhone sign-in offline

Run these commands on Linux with the [workspace prerequisites](../../../../README.md#development). The tests supply synthetic credentials and responses in memory. The session tests use a disposable UDP peer on loopback. No account, mobile device or service login is needed.

```sh
cargo check --locked -p vesper-engine --features ios-login
cargo check --locked -p vesper-engine --features ios-login-proof
cargo test --locked -p vesper-engine --features ios-login,ios-login-proof ios_tests
scripts/test-login
```

Check the [iOS cases](../../../../crates/vesper-engine/tests/ios/client.rs) and the [shared HTTPS checks](login.md). Expect the following results.

- The host refuses device login before calling the prompt. Only the arm64 iOS device build can submit a login. The separate Linux and macOS proof feature checks both serialized requests against an expected synthetic digest. It has no transport.
- Both requests use the same fixed HTTPS URL and identity. The challenge preserves leading zeros. Missing identity, a repeated challenge, cancellation and a loopback simulator address stop the attempt. The HTTPS fixtures test untrusted certificates, unexpected names, redirects and login handoffs.
- A late grant goes straight to logout. A normal session exchanges Nearby and direct messages, ignores misaddressed IMs and reports the pending send outcome before closing. Only a matching logout reply confirms sign-out.

## App contract

Call `Client::log_in_ios` off the UI thread. Supply first and last names separately, using `Resident` for a single username. Return one six-digit code or `LoginError::Cancelled` from the prompt. To cancel, call `log_out` and release any waiting prompt. Wait for `Event::Active` before sending or calling `start_inbox`. Keep reading events until `Closed` after a grant. Report unconfirmed logout separately from entry failure.

Use the current [Apple vendor identifier](https://developer.apple.com/documentation/uikit/uidevice/identifierforvendor) on each attempt. If unavailable, wait until the device is unlocked and offer a retry. The app hashes the UTF-8 prefix `org.vesper-viewer.Vesper:id0:v1:` followed by the lowercase hyphenated UUID with SHA-256. Pass the first 16 bytes to Rust. Only their lowercase hexadecimal encoding goes into `id0`. Keep the raw UUID in the app. Never log or store either identifier, credentials, codes or request bodies. Do not substitute a MAC address or retry with another identity.

The device channel is `Vesper Viewer iOS` version `0.1.0.1`. It reports `ios`, `iOS` and a 64-bit address size, omitting unavailable MAC data. Login and the challenge use only `https://login.agni.lindenlab.com/cgi-bin/login.cgi` with native trust and no proxy or redirects. The user reviews terms and required notices. The engine never accepts them here. Only [unattended Linux sign-in](unattended.md) accepts them automatically. Only the authenticated grant selects a [permitted simulator](login.md#offline-verification-of-the-restricted-linux-binary). The client uses the assigned UDP circuit for chat and scoped HTTPS capabilities for display names and explicitly requested profile pictures. UDP does not authenticate the sender cryptographically.

The [published protocol](https://wiki.secondlife.com/wiki/Current_login_protocols) does not establish which iOS fields the service accepts. The project owner has confirmed that live sign-in and chat work on an iPhone. Device trust has no recorded live check. These tests establish no registration or distribution permission.

## Resume after suspension

The queued-packet tests advance time ten minutes with an active session. When the idle timeout is due, the first queued acknowledgement can keep chat active and confirm a pending send. A queued kick or circuit close ends the session with the simulator's reason. An empty socket or only unreadable input still times out. The worker checks timers after at most 64 queued simulator datagrams. Entry and logout deadlines still apply.

A packet can have waited on the socket during suspension. Reading it resets the silence timer, so a lost connection can appear active for another 60 seconds. A send can expire before its acknowledgement is read, for example after a shorter pause or when a ping arrives first. Report that send as unconfirmed. These tests cannot guarantee that iOS keeps the socket alive.

## Optional device trust

Use `log_in_ios_with_trust` for the [documented device grant](https://wiki.secondlife.com/wiki/User%3ABrad_Linden/Login_MFA). Supply no saved value unless the user has opted in and the grant belongs to this account, device and grid. The app checks expiry before login. Send the saved value only on the initial request. If challenged, invalidate it and always prompt for a fresh code. The second request omits the previous grant value.

`IosLogin.new_trust` is an optional opaque value returned after a successful challenge. The user can opt in during that challenge. Save it only for a still-current active session with consent, in device-only secure storage for up to 30 days from issue. Reuse never extends that deadline. Clear it on sign-out, expiry, account or device change and opt-out. Never save the code. The engine does no storage. The ordinary, terminal and original `log_in_ios` APIs expose no grant.

For synthetic inputs on Linux, macOS or the iOS Simulator, enable `ios-login-fixture` and call `log_in_ios_fixture` with a disposable HTTPS server's port. The host must already trust its certificate for 127.0.0.1. This route never reads a vendor identifier and only accepts a loopback simulator. Never supply a service grant or real credentials. Test opt-out, expiry, changed account, changed device, cancellation and sign-out in the app as well as testing the wire exchange in Rust.

## Friend names

The device uses the authenticated [seed capability](https://wiki.secondlife.com/wiki/SeedCapability) to request [GetDisplayNames](https://wiki.secondlife.com/wiki/GetDisplayNames). A seed and its returned directory URL must each use HTTPS on a simulator host under `agni.secondlife.io` or `agni.lindenlab.com`, on port 443 or 12043. See the [current simulator example](https://wiki.secondlife.com/wiki/SimulatorFeatures) and [capability format](https://wiki.secondlife.com/wiki/Current_Sim_Capabilities). This is a conservative client policy. Unsupported hosts or paths leave names unavailable. Never log these URLs. Use a separate native-trust client without login credentials, cookies, redirects or device grants. The local fixture stays on its original loopback origin. Only a [picture request](friends.md#visible-friend-pictures) can use the fixed HTTPS Picture Service for a thumbnail. For legacy textures, check that the seed’s `GetTexture` or `ViewerAsset` URL points to an allowed simulator or the exact HTTPS asset CDN root. Neither the CDN nor the Picture Service can supply a seed, directory or profile capability.

The offline tests inject a grant and synthetic capability responses without opening a grid connection. Verify a 41-friend roster splits into requests for 40 IDs and one ID. Check partial results, two identical Unicode display names, conflicting rows for one avatar, changed names, invalid hosts, and a response after logout. Keep names keyed by avatar ID. Never substitute a username or show a raw identifier in an iPhone label. Resort online and offline groups by full display name in the app when names or presence change. The [local CLI](friends.md) retains account-name fallback.
