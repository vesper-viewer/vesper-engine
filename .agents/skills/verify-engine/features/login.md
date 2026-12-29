# Verify local login

Use Linux with Python 3.10 or later, a terminal that supports pseudo-terminals and OpenSSL with `req -addext`. Use disposable data only. No client should contact a grid.

```sh
cargo test --locked -p vesper-engine --test client
scripts/test-login
```

The Rust tests refuse remote login and simulator addresses, malformed responses, duplicate fields and server-directed handoffs. Plain HTTP must never prompt or retry a challenge. Check [local chat](chat.md) separately for a full OpenSimulator session.

The CLI and the Rust test binary must also run inside the pinned OpenSimulator image. After changing TLS or other native dependencies, run `scripts/test-chat` on Linux. A pass on the host alone can miss a newer C library requirement in either binary. On x86-64 and ARM64 GNU/Linux, [Cargo defaults](../../../../.cargo/config.toml) build bundled OpenSSL with GNU C17. C23 conversions can require glibc 2.38, newer than the Bookworm region. If a binary fails to start, inspect its required symbols with `readelf --dyn-syms --wide` and check for overriding target-specific C flags.

The script drives the CLI on loopback. It generates temporary keys and certificates and sets `SSL_CERT_FILE` only for the child process. Leave the system trust store alone. The nine original cases cover the ordinary local login path.

- An untrusted certificate and a trusted certificate for the wrong IP each fail before the client sends the login body.
- A redirect to HTTP receives no follow-up request.
- A piped second line cannot answer a challenge. A malformed code and Ctrl-C at the prompt also stop before a retry.
- A refused code or a second challenge ends the login. Neither produces a third request.
- A successful challenge preserves the leading zero and sends the same password digest to the same endpoint. Only success opens the circuit and gets a matching logout reply.

The script checks both requests for the test channel and version, an empty remembered-device field and the expected token. It checks terminal output for leaks of the disposable password, digest, code and server marker. Temporary files and processes go away at exit.

## Linux terminal rehearsal

The same script checks the arguments and fourteen scenarios for `vesper --rehearse-login <HTTPS port>`. This mode accepts only a port. It uses `https://127.0.0.1:<port>/cgi-bin/login.cgi` and a simulator on that same IP. The ordinary OpenSimulator URL, fields and chat commands stay separate. The blocking `rehearse_login` function checks cancellation before either submission. Each call uses its own session and returns its own logout result without reading any chat client’s events.

- All three standard streams must be terminals. Check the terminal echo flag and typed text at each prompt. Confirmation, username and code appear as typed. The password, digest and reflected server text must never appear.
- A pipe, declined confirmation, Ctrl-C at the username, password or code prompt, or an empty code must stop before the next submission. Verify echo is restored even after canceling a partially entered password.
- Verify that both requests carry the test identity, the synthetic Linux fields and integer zero for both consent flags. Terms, a required notice after the code, HTTP redirects, a protocol handoff and a remote simulator all stop the attempt.
- For a grant with or without a code, expect circuit setup, movement completion and a logout request immediately. Verify there is no chat. The only further packet in the success case acknowledges the logout reply. A different session's reply followed by circuit closure must report an unconfirmed logout and exit with failure.

## Offline verification of the restricted Linux binary

This target is distinct from the rehearsal. Run the following commands on Linux. Never approve a sign-in in an automated check.

```sh
cargo test --locked --workspace --all-features
cargo build --locked -p vesper-cli --features supervised-login --bin vesper-sign-in
scripts/test-sign-in
```

The script builds and runs a consent-only test target. It takes no binary argument and never starts either service executable. It checks argument rejection, piped input and TLS configuration overrides. Both disclosures must appear on the controlling terminal even when standard error goes to a second terminal. The script tries the other command’s phrase and Ctrl-C. Neither path should request account data. The rehearsal exercises the same [terminal reader](../../../../crates/vesper-cli/src/prompt.rs) with synthetic inputs. The supervised CLI unit test checks which field is hidden without approving a real login. The [engine tests](../../../../crates/vesper-engine/src/supervised/tests.rs) inject fake Linux inputs and login responses. They verify the fixed endpoint, protocol fields, single challenge, cancellation, consent handling and simulator address checks before redirecting a validated synthetic grant to a disposable local UDP peer. Verify that a wrong peer or session cannot confirm logout and that silence closes the socket. The ordinary `scripts/test-login` checks the shared HTTPS transport against disposable certificates.

The private channel is provisionally `Vesper Linux Terminal` with version `0.1.0.1`. The client requires a unique lowest-metric active IPv4 default route, a unicast MAC address, at least one disk UUID, the kernel release and glibc version. The terminal must show what is sent before it asks for confirmation. An unavailable identifier stops the attempt before credentials. The only trusted source for the simulator IP and port is the authenticated login response. The client refuses [special-use IPv4 destinations](https://www.iana.org/assignments/iana-ipv4-special-registry/iana-ipv4-special-registry.xhtml), multicast and ports outside the [documented UDP range](https://wiki.secondlife.com/wiki/How_do_I_configure_my_software_firewall_%28such_as_Norton_Internet_Security%2C_McAfee_Personal_Firewall%2C_or_ZoneAlarm%29%3F) of 12000 through 29999. This is a routing precaution. UDP itself provides no cryptographic proof of the sender.

## Protocol evidence and limits

The following references describe behavior. The fixture makes no request to the main grid and never reads a host interface or disk identifier.

- The [published viewer's grid definition](https://github.com/secondlife/viewer/blob/702f3a290c8c8c50898c1e7acc01f0d51b5aa3f1/indra/newview/llviewernetwork.cpp#L68) identifies `https://login.agni.lindenlab.com/cgi-bin/login.cgi` for Agni. The [login request](https://github.com/secondlife/viewer/blob/702f3a290c8c8c50898c1e7acc01f0d51b5aa3f1/indra/newview/lllogininstance.cpp#L204-L280) uses `login_to_simulator`. The [XML-RPC adapter](https://github.com/secondlife/viewer/blob/702f3a290c8c8c50898c1e7acc01f0d51b5aa3f1/indra/newview/llxmlrpclistener.cpp#L212-L234) encodes the initial false consent flags as integers. The rehearsal never sets either flag to true. Only [unattended sign-in](unattended.md) sets them, after the server asks. The rehearsal blocks [server-directed handoffs](https://github.com/secondlife/viewer/blob/702f3a290c8c8c50898c1e7acc01f0d51b5aa3f1/indra/viewer_components/login/lllogin.cpp#L187-L203) to avoid forwarding credentials.
- The current [Linux platform key](https://github.com/secondlife/viewer/blob/702f3a290c8c8c50898c1e7acc01f0d51b5aa3f1/indra/newview/llappviewer.cpp#L330-L339) is `lnx`. The older [protocol wiki](https://wiki.secondlife.com/wiki/Current_login_protocols) lists `Lin`. The fixture follows the viewer. Its [OS description](https://github.com/secondlife/viewer/blob/702f3a290c8c8c50898c1e7acc01f0d51b5aa3f1/indra/llcommon/llsys.cpp#L313-L410) includes the Linux kernel major and minor numbers and a glibc version. The request also carries the address width. The [host identifier](https://github.com/secondlife/viewer/blob/702f3a290c8c8c50898c1e7acc01f0d51b5aa3f1/indra/newview/app_settings/settings.xml#L3569-L3579) defaults to empty for ordinary clients.
- On Linux, the [machine identifier](https://github.com/secondlife/viewer/blob/702f3a290c8c8c50898c1e7acc01f0d51b5aa3f1/indra/newview/llmachineid.cpp#L470-L475) supplies [six address bytes for the MAC digest](https://github.com/secondlife/viewer/blob/702f3a290c8c8c50898c1e7acc01f0d51b5aa3f1/indra/newview/llhasheduniqueid.cpp#L33-L45). The [disk identifier](https://github.com/secondlife/viewer/blob/702f3a290c8c8c50898c1e7acc01f0d51b5aa3f1/indra/newview/llappviewerlinux.cpp#L534-L560) uses the longest disk UUID entry name, breaking ties in descending lexical order. Both use hexadecimal MD5 for protocol compatibility. Only disposable values go to the fixture. These observations do not establish which fields the service enforces. Never use fixture values on a grid.
- The [MFA note](https://wiki.secondlife.com/wiki/User%3ABrad_Linden/Login_MFA) and [account guide](https://wiki.secondlife.com/wiki/KB2/Account_credentials) describe a six-digit code. The fixture starts with empty `token` and `mfa_hash`, handles one `mfa_challenge` and discards any remembered-device value. A successful login without a challenge does not verify MFA.

## Service and distribution requirements

The [Second Life terms](https://lindenlab.com/legal/second-life-terms-and-conditions) incorporate the [Linden Lab terms](https://lindenlab.com/tos) and [third-party viewer policy](https://go.secondlife.com/corporate/third-party-viewers). Even personal chat clients must follow the policy. Use a compatible protocol, document departures, avoid masking available IP or MAC information and send real account credentials only to Linden Lab. A real release needs a [distinct channel and four-part version](https://wiki.secondlife.com/wiki/Channel_and_Version_Requirements). The test identity makes no registration or uniqueness claim.

The [policy FAQ](https://wiki.secondlife.com/wiki/Linden_Lab_Official%3AThird_Party_Policy_and_Viewer_Directory_FAQ) separates directory listing from access. Distribution adds obligations including disclosures, a privacy policy, terms and update acceptance, and release information at login and in About. The offline suite establishes no distribution permission or live compatibility. The project owner has confirmed live sign-in and chat in the iPhone app. The [step 5 record](https://github.com/vesper-viewer/vesper-engine/issues/1) covers the separate supervised Linux sign-in and logout on `7eab487`. The later change to hide only the password was tested offline.
