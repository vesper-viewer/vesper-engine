# Verify display names

A program with the `display-names` feature asks for any avatar's display name and username with `Client::request_display_name`. The engine uses the lookup that already names friends. One thread per session works through requested names first, then friends.

Run these commands on Linux with Python 3, Docker and Docker Compose. Use disposable accounts and local servers only.

```sh
cargo test --locked -p vesper-engine --lib --all-features names
cargo test --locked -p vesper-engine --lib --all-features whole_session
scripts/test-chat
scripts/test-chat --teleport
scripts/test-chat --names
```

## Unit checks

The [client tests](../../../../crates/vesper-engine/src/client/names/tests.rs) use a scripted region on loopback. Confirm these results.

| Case | Result |
| --- | --- |
| The avatar chose a name | `Chosen` with the name, trimmed |
| The service marks the name as the default | `NotSet` with the account name |
| Either of these comes with a username | The same username, trimmed |
| The username is missing, empty, multiline, ID-like, over 255 bytes, not text, given twice or different in a repeated row | The display name as usual, with `None` for the username, even if the service gives a first and last name |
| The service leaves the avatar out, or gives an empty, multiline, ID-like or conflicting name | `Unavailable` for that request |
| The seed or name service fails, or its answer is unreadable or over 512 KiB | `Unavailable`, and the next request works |
| The service stays silent | Chat continues. An HTTP request stops after 10 seconds. A name request ends within 60. |
| Logout, a closed circuit or a crash | `Closed` for each waiting request, before the closing event |

- 46 waiting names, most asked for twice, take three lookups of 1, 40 and 5 different avatars. Nobody is looked up twice. After a teleport the new region can be asked while the old one still holds its lookup.
- A friend and a request for the same avatar share one lookup. A failed request does not end the lookup of friends.
- A row for an avatar that nobody asked about is ignored. Its names reach no request.
- An answer that arrives after a new login is dropped. If a logout or a teleport comes between finding the service and asking it, it is not asked.
- A name is remembered only until the earlier of `display_name_expires` and the HTTP `max-age`, less the `Age` of the answer. It is not remembered if neither is given, the date is unreadable or the answer says `no-store` or `no-cache`. A remembered answer has the same username, or none, and sends no request. At most 1,000 answers are kept, for one session. One with a display name over 255 bytes is not.

The [teleport tests](../../../../crates/vesper-engine/src/client/teleport/tests/names.rs) arrive in a second region with its own web server during a lookup. The new region answers the request and the old region's late answer is dropped. If the lookup fails during a teleport, it is repeated once the teleport ends, in whichever region she is then.

The `whole_session` test asks for a name that is found and one that is not. The name, the username, the avatar ID and the service's path may not appear in the log, errors or `Debug` output.

## The disposable region

1. `scripts/test-chat` runs `look_up_strangers_in_region`. Ada has no friends. Ben's name must be `NotSet` with `Ben Resident`, which is also the username that OpenSimulator gives. An avatar that does not exist is `Unavailable`.
2. `scripts/test-chat --teleport` asks for names over and over during each move. Every accepted request must get one answer with the name.
3. `scripts/test-chat --names` uses a [region](opensim.md#optional-display-name-fixture) where Cal has a chosen name. Ada, who is not Cal's friend, must get `Chosen` with the username `Cal Resident`.

## Speed

`scripts/test-chat --names` also prints three measurements. CI does not run it, so run it after a change to lookups or to the send or receive path.

- Lookups per second when each waits for the last. The region's web server sets this rate.
- Names per second when 10,000 are asked for at once, from a scripted server.
- Delivery times for 400 messages, first alone and then while both avatars look up names nonstop. It fails above 5 ms at the 95th percentile.

## Protocol evidence and limits

- [GetDisplayNames](https://wiki.secondlife.com/wiki/GetDisplayNames) takes several `ids` in one request. It asks for reasonable lengths and gives no number, so the engine keeps its existing 40. It marks a name that was never set with `is_display_name_default`.
- The example on that page has the `username` `stone.linden` for Stone Linden. Second Life's page on [avatar names](https://wiki.secondlife.com/wiki/Category:LSL_Avatar/Name) gives the username as the first and last name in lowercase with a period between them, or as the first name alone if the last name is `Resident`. [llGetUsername](https://wiki.secondlife.com/wiki/LlGetUsername) says the same about `Resident`. No page shows this service's answer for such an account.
- The service also gives `legacy_first_name` and `legacy_last_name`. The engine does not return them. They add only capital letters and the word `Resident` to the username.
- A username can change. [llRequestUsername](https://wiki.secondlife.com/wiki/LlRequestUsername) gives only the current one.
- The GetDisplayNames page does not describe an expiry. OpenSimulator sends `display_name_expires`, one month ahead, and the engine respects it if Second Life sends it too.
- Second Life says that a display name has [at most 31 characters, is not unique and can take a day to change everywhere](https://lindenlab.freshdesk.com/support/solutions/articles/31000135215-display-names).
- OpenSimulator has no display names and reports `First Last` as the default. It gives [the same text](https://github.com/opensim/opensim/blob/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Region/ClientStack/Linden/Caps/BunchOfCaps/BunchOfCaps.cs#L2237-L2240) as the username. It leaves out an avatar that it does not know. Its [SQLite provider](https://github.com/opensim/opensim/blob/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Data/SQLite/SQLiteUserAccountData.cs) also leaves out an existing one whose name the region has not cached. `Unavailable` therefore does not prove that an avatar is unknown.

Nothing here has contacted Second Life. How the live service behaves is unverified.
