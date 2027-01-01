# Vesper Engine

Vesper Engine is the Rust core for [Vesper Viewer](https://github.com/vesper-viewer/vesper-viewer). It has no user interface or renderer. The workspace includes a terminal client for testing chat.

## Status

Two clients can sign in to a local OpenSimulator region, exchange nearby chat and instant messages, show typing, look up a nearby avatar’s profile and log out. The default client accepts IPv4 loopback addresses only. Use disposable test accounts. Login supports HTTPS with a trusted certificate. Plain HTTP is available for local OpenSimulator tests and cannot answer verification challenges. A separate Linux client completed one supervised Second Life sign-in with a verification code and confirmed immediate logout. The project owner has confirmed that the iPhone app signs in and chats on Second Life. Chat with the Linux terminal client is untested there, and so is [unattended sign-in](#unattended-linux-sign-in). The local client also reads friends, presence, display names and stored IMs, which have no recorded check on Second Life. The engine keeps no message history on disk and does not support group chat. A Linux program can take part in a [conference](#conferences), a private chat with several people.

- `vesper-proto` encodes and decodes UDP packets. Its `Session` handles region entry, acknowledgements, retransmission, duplicate packets and logout without network I/O.
- `vesper-engine` runs login and the UDP connection. It delivers events in arrival order. Only explicit picture requests for friends or direct conversations fetch images.
- `vesper-cli` builds the `vesper` command.

## Try local chat

After [setup](#development), run `scripts/test-chat` on Linux with Python 3, Docker and Docker Compose. The script builds a fresh region and runs the clients on its isolated loopback network. It creates temporary accounts, prints their conversation and removes the project. The first build downloads OpenSimulator and dependencies.

For an opt-in Linux [terminal chat rehearsal](.agents/skills/verify-engine/features/chat-rehearsal.md), use disposable local fixtures only. The separate `vesper-chat-rehearsal` command fixes one peer by UUID and previews each Nearby message or IM before sending. It never opens the inbox. It cannot connect to Second Life.

Run `scripts/test-chat --friends` separately to start a fresh region with two friends and a temporary offline message store. See the [friends walkthrough](.agents/skills/verify-engine/features/friends.md).

Run `scripts/test-chat --delivery` to time 400 messages between two avatars in a fresh region. It fails if more than 5% of them take longer than 5 ms. Run `scripts/test-chat --nearby` to check only who comes and goes, `scripts/test-chat --sit` to check only sitting, or `scripts/test-chat --outfit` to check only attachments.

For an interactive session with your own disposable loopback region, run the following command in the same network namespace as the region. Replace the names with an existing test avatar.

```sh
cargo run --locked --bin vesper -- http://127.0.0.1:9000/ Ada Resident
```

Enter the password at the prompt. Piped input uses the first line for the password. Wait for the region name. Type a line for nearby chat or use `/im <avatar ID> <text>` with the UUID shown beside a speaker. The CLI prints usage for `/IM` and `/msg`. It also rejects `/im` or `/msg` joined directly to a UUID, regardless of case. Other unrecognized commands can appear in nearby chat. Use `/profile <avatar ID>` to read the avatar’s About and Born On fields. Send `/typing on` and `/typing off` nearby or append the peer UUID to either command for an IM. Use `/quit`, Ctrl-D or Ctrl-C to log out.

## Try a verification challenge

Run `scripts/test-login` on Linux with Python 3.10 or later and the OpenSSL command line. It generates a disposable HTTPS server, test inputs and a certificate trusted only by the test client. No account or grid is needed. See [login verification](.agents/skills/verify-engine/features/login.md) for the checks and protocol references.

On Linux, the script also drives `vesper --rehearse-login <HTTPS port>` in a private terminal. This command is for the synthetic server only. The terminal shows confirmation, test username and code as you type. The engine’s `rehearse_login` function returns a separate logout result for each call. Only the password is hidden. A grant triggers immediate logout without chat. Only a matching logout reply gives a successful exit. A terms prompt, required notice or handoff stops the attempt. Never enter real credentials in the rehearsal.

The local channel is `Vesper Offline Test`. Run `vesper --version` to see the channel and four-part version. These identify the fixture only. The default build has no remote login endpoint.

## iPhone sign-in

The optional [`ios-login` feature](.agents/skills/verify-engine/features/ios-login.md) adds `Client::log_in_ios` for a physical iPhone. It connects to Second Life using system certificate verification. The app supplies an app-specific digest of the current vendor identifier and handles at most one verification challenge. Use `log_in_ios_with_trust` for optional remembered verification. The app owns consent and device-only storage. After region entry, use the same chat, inbox and logout API as the local client. The project owner has confirmed live sign-in and chat on an iPhone. The offline checks cover only the exchange with synthetic servers.

## Private Linux sign-in check

The separate `vesper-sign-in` binary requires the nondefault `supervised-login` feature. It is intended for a single authorized, interactive sign-in and immediate sign-out. **This is a real service connection.** Use [offline verification](.agents/skills/verify-engine/features/login.md) for development. Never enter real credentials in a script, agent session, shared log or rehearsal.

Before it reads device identifiers or asks for credentials, the client shows the destination and data on the same terminal that reads the confirmation. Use a private, unrecorded terminal. Confirmation, username and verification code are visible as you type. Only the password is hidden. Empty input or Ctrl-C cancels the prompt. The client accepts no arguments. It sends no chat, follows no redirects, saves no login and accepts no terms on the user's behalf. A challenge allows one code submission. Only a matching simulator reply confirms logout. An uncertain result requires checking account status before any further attempt.

## Private Linux chat check

The optional [private chat candidate](.agents/skills/verify-engine/features/supervised-chat.md) requires a separate `supervised-chat` build. It fixes one peer, previews each public or direct message and sends it once on explicit confirmation. Build it only for private evaluation. A human session requires separate approval. Chat with this Linux client is untested on Second Life.

## Unattended Linux sign-in

The optional [`unattended-login` feature](.agents/skills/verify-engine/features/unattended.md) adds `Client::log_in_unattended` for a Linux program that runs an avatar with nobody at the keyboard. It has not been tried on Second Life.

**Who accepts terms.** In the iPhone app and the Linux terminal clients, a person reviews new Second Life terms and required notices, and the engine never accepts them. A program that calls `log_in_unattended` chooses otherwise. The engine then accepts both on the account owner's behalf, only when the login server asks, and reports what it accepted. The owner is responsible for reading them.

1. Make a hash once with `PasswordHash::of(password)`. Store the text from `to_stored()` as a secret, because it is enough to sign in. It is `$1$` and the 32 lowercase hexadecimal digits of the password's MD5. Read it back with `PasswordHash::from_stored`. The hash covers the whole text you pass, so shorten the password first if the account needs that.
2. Fill in `Login` with the avatar's names, the hash and your program's version as four numbers. The channel is always `Vesper Linux Bot`.
3. Call `log_in_unattended` off the UI thread with `Destination::SecondLife`, or with `Destination::Local(url)` for a test server on IPv4 loopback. It can take three minutes, because it makes up to three requests.
4. Record `accepted` from the result. `SignedIn` and `Refused` both have it, because a login can fail after it accepted new terms.
5. After `SignedIn`, continue as with any login. Read events until `Closed`. Each send goes out once.

| `Refused.reason` | What to do |
| --- | --- |
| `StillOnline` | Wait, then retry. The grid still counts the avatar as online. |
| `Unavailable` | Retry later. The grid or region is not taking this login. |
| `Unreachable` | Retry later. The login server gave no usable HTTP answer, its certificate failed or the region did not connect. The avatar may be online. |
| `InvalidResponse` | Wait before retrying, because the avatar may be online. Report it if it repeats. |
| `WrongPassword` | Stop. The name or password is wrong. |
| `PasswordReset` | Stop until the owner sets a new password. |
| `AccountBlocked` | Stop. The account or computer is suspended or barred. |
| `ProgramBlocked` | Stop. The grid does not admit this program or version. |
| `CodeRequired` | Stop. The account uses verification codes. |
| `AcceptanceIgnored` | Stop. The server asked again for terms or a notice that the login had accepted. |
| `Unrecognized` | Stop and report the code, if there is one. |
| `ClientFailed` | Create a new `Client`, then retry. |
| `Busy`, `Cancelled` | This client is already in use, or your program called `log_out`. |
| `Socket` | Retry later. The system could not open a UDP socket. |
| `CustomTls`, `ComputerUnidentified`, `LocalOnly` | Fix the setup. Nothing was sent. |

A live login sends hashed network and disk identifiers, as the Linux terminal clients do. The program must be able to read `/proc/net/route`, `/proc/sys/kernel/osrelease`, `/sys/class/net` and `/dev/disk/by-uuid` and to run `/usr/bin/getconf`. It stops if the environment replaces the TLS certificates or settings.

The password hash, session IDs and seed never appear in errors, `Debug` output or logs. To keep that true, the feature removes debug and trace messages of the `log` crate from the whole program, because the HTTP client would print addresses and server responses there. A program that enables this feature cannot set a different `max_level` feature of `log`, such as `max_level_debug`. Limit its output when it runs.

## Use the engine

Call `Client::new()` for a client and its event receiver. Call `log_in` off the UI thread with the URL and `Credentials` containing the first name, last name and password. The caller splits the name. Login returns the avatar ID and name or a displayable `LoginError`. The session never receives the password or verification code. Wait for `Event::Active { region }` before sending.

For a local HTTPS server that requests a code, use `log_in_with_mfa` instead. The callback runs once on the calling thread. Return a six-digit string, preserving leading zeros, or `Err(LoginError::Cancelled)`. When cancelling from another thread, call `log_out` and dismiss the prompt so it can return. A cancellation observed during the prompt prevents the retry. A request already in flight follows the late login rules below.

The ordinary loopback chat CLI hides code entry and requires an interactive terminal. Press Enter with an empty code to cancel. Plain `log_in`, piped input and a second challenge return `MfaRequired` on HTTPS. The engine discards remembered-device data. Any future secure storage belongs to the caller.

Call `send` with `Conversation::Nearby` or `Conversation::Im(peer)` and up to 1,023 bytes of UTF-8 text without a zero character. Display each accepted send once. Repeated text gets a new `SendId` and the engine filters the avatar’s own echoes. Messages and typing events include the conversation, speaker ID, name and kind.

A nearby `Event::Message` also has `heard`, which is `None` for an IM. `heard.volume` is `Whisper`, `Say`, `Shout` or `Other`. Objects can use other kinds, such as a message to their owner. `heard.fully` is true only when the region said the avatar could fully hear the line. The engine still delivers a line that was partly heard. To ignore those lines, skip any event whose `heard` has `fully` set to false.

After each `Event::Active`, call `start_inbox()` to load friends and request stored IMs. Repeated calls have no effect during that login. The terminal client does this automatically.

- Replace the roster on `Event::Friends`. An empty vector means no friends. `None` means no list was available. Apply each `Event::FriendChanged` by `Friend.id`, the same UUID used in `Conversation::Im`. Clear the roster on `Closed`. Membership is a login snapshot.
- On Second Life show the full `display_name` or a neutral placeholder if unavailable. The ordinary local CLI can fall back to `account_name` or the UUID. The region may return duplicate labels. Only a positive presence notification sets `online` to true. A false value can also mean the friend has not shared their status.
- Route `Event::OfflineMessage` by `from.id`, preserving the speaker kind, text and Unix timestamp (zero means unknown). Do not collapse identical lines. `OfflineRequestUnconfirmed` means the request lacked an acknowledgement. The protocol has no end-of-inbox marker.

After starting the inbox, call `request_friend_picture(avatar)` for a visible roster entry. For a visible direct conversation, verify the peer against the current account’s one-to-one avatar conversations and call `request_im_picture(peer)`. This includes restored history. The engine has no conversation history and trusts the caller to select the peer. Exclude groups, objects, system messages and arbitrary IDs.

Keep a placeholder while loading. Match `Event::FriendPicture` by current session, request ID and avatar ID. The optional bytes are a JPEG thumbnail, JPEG 2000 codestream or JP2 file, limited to 2 MiB. Decode and downsample off the UI thread. Ignore responses for rows that are no longer visible. Clear pictures and pending requests on sign-out. Each client has four slots across logins. A transfer in progress at logout holds its slot until it finishes or times out, without emitting a new event. On `Busy`, retry later only if the row is still visible. Do not preload the roster. See [picture checks](.agents/skills/verify-engine/features/friends.md#visible-friend-pictures).

Call `request_profile(avatar)` only when the user chooses to view a profile. Use the same `SpeakerKind::Avatar` speaker ID as for an IM. Keep the returned request ID and compare it and the avatar ID with `Event::Profile` before displaying a result. The event replaces a chat acknowledgement for this request.

A successful lookup returns optional About and Born On text. An empty field means the region supplied no value. A newer selection supersedes a pending request. Logout ends it. The engine reports an unavailable profile if the region returns its unknown-avatar placeholder, the request goes unconfirmed or no matching reply arrives within a minute. The protocol identifies the requesting agent and the selected avatar. It carries no session ID or request number. Each login uses a new socket. Within the same process, the engine avoids reusing a closed circuit’s port for one minute, the profile reply window. It cannot distinguish successive replies about the same avatar on one circuit, or an older reply that arrives after the port is reused.

`send` with `Conversation::Nearby` speaks in whichever region the avatar is in now. To answer someone, call `send_in(heard.visit, text)` instead. It [sends nothing](#answer-in-the-same-region) once she has left the region where the line was heard.

Each accepted chat send gets one outcome. `Acknowledged` means the region received the packet. An offline recipient can still produce a system message in the same conversation. `Unconfirmed` means the acknowledgement never arrived. Retrying can create a duplicate.

Call `log_out` to cancel a login or end a session. A late success queues circuit setup, movement completion and logout together. OpenSimulator briefly registers the avatar so it can clear the online status. The canceled client never becomes active. An active session allows up to four seconds for pending sends and five more for the logout reply. Keep reading until `Closed` after any successful login. Only a matching logout reply confirms logout. If the circuit closes while waiting for that reply, the client reports an unconfirmed logout. A failed login returns an error without a closing event.

If the engine's network thread panics, every pending send still gets its one outcome and then `Closed` arrives once. The reason is `TimedOut`, or `LogoutUnconfirmed` if you had called `log_out`. The engine discards the damaged session, so sends and logins on this client return an ordinary error. Create a new `Client` to log in again. Nothing tells the region that the avatar left, so it can refuse the first login. Try again after a pause.

## Region events

The optional [`region-events` feature](.agents/skills/verify-engine/features/events.md) lets a program listen to the region's event queue, which Second Life uses for teleport results and conference chat. The engine uses it for [teleports](#teleport) and [conferences](#conferences). Conference invitations have arrived through it on Second Life.

Call `listen_for_region_events` on a new `Client` before you log in. It needs nothing else, such as a region to go to. It applies to every later login on that client. It uses one more thread and one HTTP connection until the session ends, and one more of each while the avatar moves between regions. A client that does not call it never contacts the queue.

A queue failure never ends the session. The engine retries, waiting up to 8 seconds between attempts. If the listening thread panics, the session ends as it does after a panic on the network thread.

Service addresses and event contents never appear in errors, `Debug` output or logs. The one exception is the reason for a refused teleport, which shows `[hidden]` for anything that could be an address, a code or an ID. This feature removes debug and trace messages of the `log` crate from the whole program, as [unattended sign-in](#unattended-linux-sign-in) does.

## Teleport

With the `region-events` feature, a program can send the avatar to another region without signing in again. This has been tested between local OpenSimulator regions only. See the [teleport checks](.agents/skills/verify-engine/features/teleport.md).

1. Call `listen_for_region_events` before you log in. The region names the next one in its event queue.
2. Compare the name in `Event::Active { region }` with the region you want, ignoring case.
3. Call `teleport("Region name")`. It returns a request ID, or an error if nothing was asked. Only one teleport runs at a time.
4. Read `Event::Teleported { request, result }`. It arrives once, in less than 30 seconds. `Ok` has the name of the region she is in now. She lands near its center. If she was already there, nothing is asked and she does not move.

| `TeleportFailure` | What to do |
| --- | --- |
| `Refused(reason)` | She is still where she was. Show or log the reason, then retry later. After another recent failure, a refusal can take up to 29 seconds to report. |
| `Offline`, `NoAnswer`, `Unreachable` | She is still where she was. Retry later. |
| `UnknownRegion` | She is still where she was. Check the name. |
| `Closed` | `Event::Closed` follows, because you logged out or the move broke halfway. Log in again unless you logged out. |

Once the region agrees, `send` returns `NotActive` until the result, usually for less than a second. A message still waiting when she arrives becomes `Unconfirmed` and is not sent again. A pending profile request ends as unavailable, and a picture that has not arrived can come back empty. Ask again for either.

If she sits on something your program asked for, she [stands up first](#sitting).

The engine follows only the teleports that your program asks for. If someone else moves the avatar, it does not follow her, and the region she left normally closes the session.

### Answer in the same region

An answer can be ready just as a teleport finishes. Name the [visit](GLOSSARY.md) it belongs to, and it cannot be said to people in the next region.

1. Keep `heard.visit` from the nearby `Event::Message` you are answering. For something that answers nobody, use `client.visit()`.
2. Send each part of the answer with `send_in(visit, text)`. A long answer names the same visit for every part.

| Result | Meaning |
| --- | --- |
| `Ok(id)` | The text is on its way to that region and no other. `Acknowledged` or `Unconfirmed` follows, as for `send`. |
| `LeftRegion` | Nothing was sent. She has left, or that login has ended. This is final, so drop the rest of the answer. |
| `NotActive` | Nothing was sent. If a teleport is moving her, try again after `Event::Teleported`, because the visit goes on if it fails. If she is logging out, drop the answer. |

Coming back to a region is another visit, because the people there may have changed. An answer from the earlier one gives `LeftRegion`.

The engine never holds text back for later. Text accepted before the region agrees to a teleport stays with that region. If she leaves before the region confirms it, it becomes `Unconfirmed`.

## Display names

With the optional `display-names` feature, a program can ask what to call any avatar, friend or not, and for the username of its account. This has been tested on local OpenSimulator regions only. See the [display name checks](.agents/skills/verify-engine/features/names.md).

Call `request_display_name(avatar)` while the session is active. It returns a request ID. `Event::DisplayName { request, result }` with that ID arrives once, within a minute. The event has no avatar ID, so keep your own note of who you asked about. Write the note before you read the next event.

| Result | Meaning |
| --- | --- |
| `Ok(AvatarName { display_name, username })` | The name service knows the avatar. |
| `Err(NameError::Unavailable)` | The name service failed or gave no usable name for this avatar. Ask again later. |
| `Err(NameError::Closed)` | The session ended first. |

`display_name` is `Chosen(name)` if the avatar chose this name. It is `NotSet { account_name }` if the avatar has set none, and the grid shows this name instead. Call `text()` when the difference does not matter. Display names are not unique, so identify people by avatar ID.

`username` is what the name service gave for the same avatar ID, whether or not a display name is set. It is `None` if the service gave no usable one. The engine never makes one up.

| Account | Username |
| --- | --- |
| Second Life, first and last name | `first.last` |
| Second Life, single name | `name`, without the last name `Resident` that chat and scripts can show |
| OpenSimulator | `First Last`, or `Name Resident` |

The Second Life rows come from [its wiki](https://wiki.secondlife.com/wiki/Category:LSL_Avatar/Name) and are not yet checked there. To compare a username with a name written in any of these ways, make both lowercase, turn the space into a period and drop `.resident` from the end. Compare names from the same grid only. The owner of an account can [change its username](https://wiki.secondlife.com/wiki/LlRequestUsername), and the service gives only the current one.

- Ask for as many names as you need. The engine looks up 40 at a time and never looks up the same name twice at once in one region. A slow service delays neither chat nor other events.
- The engine remembers a name and its username, or that it had none, only if the service says for how long, and then for no longer. It keeps at most 1,000 names and forgets them when the session ends.
- A name that is still on its way when the avatar arrives in another region is asked for again there. While she crosses, asking returns `NotActive`, as `send` does.
- Requested names, usernames, their avatar IDs and service addresses never appear in errors, `Debug` output or logs. `Debug` output of a `Friend` hides them too. Like [region events](#region-events), this feature removes debug and trace messages of the `log` crate from the whole program.

## Nearby avatars

With the optional `nearby-avatars` feature, a program can see who is in the avatar's region and roughly where. Regions send this without being asked, so the feature adds no network traffic. It has been tested on a local OpenSimulator region only. Second Life may behave differently, so see [what is still a guess](.agents/skills/verify-engine/features/nearby.md#protocol-evidence-and-limits).

Call `nearby_avatars()` at any time. It returns `None` unless the avatar is in a region. Otherwise it has the region's name, the avatar's own position in `me`, which is `None` until the region reports it, and everyone else in `others`. The avatar is never in `others`.

A `Position` has `x` and `y` in whole meters and a `height` in steps of four meters. The height is `None` when the region gives no usable one, which is always so from 1,020 meters up. Do not read it as ground level.

| `Event::Nearby(event)` | Meaning |
| --- | --- |
| `Appeared(avatar)` with `arrived: true` | This avatar seems to have come after yours did. The first 10 seconds of reports did not list it, or it left and came back. |
| `Appeared(avatar)` with `arrived: false` | It was there first, or the reports cannot tell. |
| `Left(id)` | This avatar was missing from every report for 30 seconds, or the list was full. |

- **Arrivals.** Anyone first seen in the first 10 seconds of reports counts as there first. A report of 60 or more avatars may be cut short, so for 10 seconds after one, newcomers also have `arrived: false`. In a region that stays that full, nobody is reported as arriving. If its reports are cut, someone who is still there can also be reported as left.
- **Departures.** Silence proves nothing. If the region stops reporting, nobody leaves until a later report still does not list them. Someone who returns within 30 seconds normally causes no event. After `Left`, coming back is a new `Appeared` under the same arrival rules. The list holds 255 others, counting those missing. When it is full, those missing longest get `Left` sooner.
- **Distance.** An avatar can arrive far away and walk closer. No event reports movement, so call `nearby_avatars()` when you need a distance.
- **Teleport.** The list starts over in another region, without a `Left` for anyone. Drop what you kept when `Teleported` names a new region. A teleport to the region she is already in changes nothing.
- **Session end.** The list ends when logout begins. Drop what you kept on `Closed`.
- The snapshot can be ahead of the events you have read. Compare its `region` with the one you expect.
- Avatars have IDs only. [Ask for a name](#display-names) if you need one. IDs and positions never appear in errors, logs or `Debug` output.

## Sitting

With the optional `sitting` feature, a program can ask the avatar to sit on an object. This works on local OpenSimulator regions. It has not worked on Second Life yet, so see [what is still a guess](.agents/skills/verify-engine/features/sit.md#protocol-evidence-and-limits).

Call `sit(object)` with the ID of an object in the avatar's region. It returns a request ID, or an error if nothing was asked. Only one request runs at a time, and none during a teleport. `Event::Sat { request, result }` with that ID arrives once, within 10 seconds. The object decides where on it she sits. If she already sits there, the last answer comes again at once, unless the engine has told her to stand since. If she sits elsewhere, she stands up first.

`Ok(seated)` means that the region answered with a seat and reported her as attached to an object. Her position plays no part. `seated.same_object` is `false` if the region's offer named a different object. That is normal for one part of a linked object, which a region can name by its root. Otherwise she may be on another seat.

| `SitFailure` | What to do |
| --- | --- |
| `Refused(reason)` | Show or log the reason. An alert after an offer can be about something else, so she may sit there. `sit` then returns `Busy` for 30 seconds, and the next request ends as `NotShown` unless the region has shown where she is. |
| `NoAnswer` | The region offered no seat. Regions often say nothing about an object that is unknown or too far away. Check the ID. |
| `NotShown` | The region offered a seat and never showed her on it. She may sit there. |
| `Interrupted` | A teleport, a logout or the end of the session came first. If the region then refuses the teleport, `sit` returns `Busy` for up to 30 seconds. |

- **Asking again.** After `NoAnswer` or `NotShown` she can still sit down late without another event. For 30 seconds `sit` returns `Busy` for any object, because the engine could not tell a late answer from a new one. A late offer starts those 30 seconds again. After that, the engine asks the region again only if she cannot be on a seat that it offered and has not shown. Until then it sends nothing and `NotShown` comes back at once. If no offer arrived, it is `NoAnswer`, and only when the region has not reported her at all or she may already be on that seat. A new report of her or arriving in another region ends that. One case remains: if the region had reported her before the request and its whole answer was lost, the next request can move her once.
- **Diagnostics.** `avatar_reports()` counts what the region was told and what it reported since she arrived. Its `Display` line has no names, IDs or positions. With `sitting` or `outfit`, the engine sends an `AgentUpdate` every second so that the region reports her.
- **Standing up.** `Event::Stood` arrives when the region reports that she left the seat. This adds no network traffic. There is no event for a seat that `Sat` did not confirm.
- **Teleport.** The engine stands her up just before it asks the region to move her, so `Stood` can arrive before `Teleported`. An unknown or offline destination leaves her seated. If the region refuses to move her, she can be left standing. After a teleport, ask her to sit again.
- **Movement.** She does not walk to the object. Sitting on the ground is not supported.
- Object IDs never appear in errors, logs or `Debug` output.

## Missing attachments

With the optional `outfit` feature, a program can compare the [saved outfit](GLOSSARY.md) with what the region shows on the avatar, and ask for the attachments that are missing. This works on a local OpenSimulator region, and it put missing attachments back at three sign-ins on Second Life. Some of it is [still a guess](.agents/skills/verify-engine/features/outfit.md#protocol-evidence-and-limits).

1. Call `check_outfit()` while the session is active. It returns a request ID, or an error if nothing was asked. Only one check or repair runs at a time, and none during a teleport. It changes nothing.
2. Read `Event::Outfit { request, outfit }`. It arrives once, at once if everything is worn. Otherwise it usually takes about ten seconds after she arrives, longer while attachments still appear, and two minutes at most. `outfit.pieces` lists the attachments in the saved outfit, and `outfit.worn` what the region shows on her.
3. If a piece is `Missing`, call `wear_missing()`. It asks for the missing pieces only, up to three times each. Right after a check it asks at once, unless the region mentioned an object without describing it. Then it asks about that object first. The whole check runs again after 20 seconds, if anything on her changed, if the region's own list got ahead of what it shows, in another region or if the inventory did not answer for every piece. Its one `Event::Outfit` has the result for each piece, in less than 20 minutes.

| `PieceState` | Meaning |
| --- | --- |
| `Worn { point }` | The region shows it on her. If `asks` is above zero, the engine asked for it. |
| `Missing` | The region has shown what she wears, and this was not part of it. After `wear_missing()`, it also means that the repair stopped before it asked for this one. |
| `Refused(reason)` | The region said this when it was asked. The reason can contain an item's name, so do not log it. |
| `NoAnswer` | It was asked for and did not appear. |
| `CameOff` | It was on her and came off during the repair. If the engine had not asked for it, the repair stopped, because someone may be changing her clothes. If `asks` is above zero, the engine asked for it, three times at most, and it did not stay. |
| `Gone` | The saved outfit names an item that the inventory no longer has. |
| `Unknown` | Not seen, but the region has not said enough to call it missing. `outfit.evidence` says what is lacking. |

- **Only adds.** The engine never takes off, replaces or asks for anything she wears, and never changes the saved outfit.
- **Interrupted.** A teleport, a logout or the end of the session ends a check or repair with `outfit.interrupted` set. Ask again in the next region.
- **Nothing else changes.** A failure here never ends the session and never delays chat, teleports or sitting.
- **What it reads.** Only the names of the top folders, the saved outfit's folder and the items it names. After the [iPhone sign-in](#iphone-sign-in) the saved outfit cannot be read, so `pieces` is `None`.
- **Times.** `Worn::after` says how long after her the region first showed each attachment. The `Display` line `Shown after` has the sorted times.
- If a piece stays `Unknown`, [`avatar_reports()`](#sitting) shows whether the region reported the avatar at all.
- `Debug` and `Display` output of an `Outfit` has counts, attachment points and times only, so you can log it. Names, IDs and reasons never appear in errors, logs or `Debug` output. Like [region events](#region-events), this feature removes debug and trace messages of the `log` crate from the whole program.

## Conferences

With the optional `conferences` feature, a program can accept an invitation to a conference, Second Life's private chat with several people. It can then listen, send text, count who is there and leave. This is tested against a stand-in server. In two conferences on Second Life a program got in, but the number of people stayed unknown. Counting from member updates was added for that and has not been tried there. Public documentation leaves much of it open, so see [what is still a guess](.agents/skills/verify-engine/features/conferences.md#protocol-evidence-and-limits).

1. Call `listen_for_region_events` before you log in. Invitations arrive there.
2. Read `Event::Conference(event)`. `event.conference` is the conference's ID and `event.news` is what happened.
3. On `Invited`, call `accept_conference(id)` to join or `leave_conference(id)` to decline. The engine never joins on its own.
4. After `Joined(Ok(()))`, call `send_to_conference(id, text)` and `leave_conference(id)` as you like.

| `ConferenceNews` | Meaning |
| --- | --- |
| `Invited { by, text }` | Someone invites the avatar by saying this. |
| `Unclear` | This may be a group chat. It cannot be accepted, and an avatar who is already in leaves. |
| `Joined(result)` | The one answer to an accepted invitation, in about a minute at most. After `Unavailable`, accept again or leave. |
| `Listeners(count)` | How many others are there, without the avatar. `None` means that the count is unknown. It follows `Joined(Ok(()))` and every change. |
| `MemberReport(report)` | What the grid sent about who is there. It follows `Joined(Ok(()))` and comes once more if the first member update arrives later. Print it to see why a count is unknown. |
| `Message { from, text }` | Someone else said this. Identify speakers by `from.id`. |
| `Refused` | The grid says that something the avatar did here failed. It does not say what. |
| `Ended` | The conference closed or the invitation was withdrawn. |

- **Group chat stays out.** A Second Life group invites in the same way as a conference. For each invitation the engine asks for the avatar's group list and waits up to a minute for it. A list counts only if it arrives after the engine asked. It drops an invitation from one of her groups. If no list arrives, or an invitation claims to be from a group that is not on the list, the news is `Unclear`. If a later list names a conference she is in, she leaves.
- **Results.** Each accepted send gets one `Acknowledged` or `Unconfirmed`, even if the conference ends first. `Acknowledged` means only that the region received the text. It does not show that anyone in the conference saw it.
- **Teleport.** The avatar stays in her conferences, and the count carries over. While she crosses, accepting and sending return `NotActive`. A line still waiting when she arrives becomes `Unconfirmed`.
- **Logout and reconnecting.** `log_out` leaves every conference first. The grid may still count her in if a teleport is just moving her between regions, or if it lets her in only after the leave. `Closed` ends them all without an `Ended`. After a new login she needs a new invitation.
- **Repeats.** An event that the region sends twice changes nothing. `Refused` can be reported again. A later conference can have the same ID, so do not take a known ID for a repeat. Most events carry no date, so for ten minutes the engine takes the same close for a repeat. If someone who left seems to return in the same way as before, the count is `None` until they speak or a new update names them.
- **Counting.** The count is the last word from the grid when you read it. Someone can enter before your next line arrives. It starts from a list in the answer to the accept or in a member update. A list that may leave someone out does not count, and the count stays `None`:
  - Every list must name someone besides the avatar. It must also name everyone the engine heard of before she accepted, such as the inviter, unless the grid said that they left.
  - If the answer lists someone without a readable ID, or an update is unreadable, the count stays `None` until she joins again.
  - A member update must also say that the avatar entered and name everyone who spoke, entered or was mentioned since she accepted. It must not say that anyone left.
  - An update that names the same people as one from the last ten minutes may be a repeat of it, for example after she left and came back.
- **Member report.** Its `Display` text has fixed names and counts only, so you can log it. For an update, `herself` says whether it reports that she entered. `known people left out` counts the people that the engine has heard of, in that update too, and that the list or update does not name as there. For the answer it leaves out people who spoke or entered after she accepted, because the answer can be older. Only a list with 0 can start the count.
- `Debug` output of a `ConferenceEvent` hides IDs, names and text. None of them appear in errors or logs.

## Development

On Linux the TLS dependency builds OpenSSL from source. Install a C compiler, Make and Perl. Install [rustup](https://rustup.rs/). Use its Cargo executable first on your PATH. From the repository root, run the following commands.

```sh
rustup toolchain install --no-self-update
cargo install cargo-deny --version 0.22.3 --locked
git config --local core.hooksPath .githooks
cargo build --locked
scripts/check
```

The check runs rustfmt, Clippy and dependency license checks. GitHub Actions runs the same check, `cargo test --workspace --all-features --locked`, `scripts/test-conference` and `scripts/test-chat` on Linux. See [CONTRIBUTING.md](CONTRIBUTING.md) for sign-off instructions.

## License

The source code is available under the [Mozilla Public License 2.0](LICENSE). The license excludes the Vesper name and logo.

---

This software is not provided or supported by Linden Lab, the makers of Second Life.
