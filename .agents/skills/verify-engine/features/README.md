# Vesper Engine verification

[Build the Rust library](build.md) covers the contributor workflow.

[Verify Second Life UDP packets](packets.md) covers the public codec, independent wire samples and malformed input.

[Verify the local OpenSimulator region](opensim.md) covers readiness, isolation and cleanup after changes to `tools/opensim`.

[Verify a session](sessions.md) covers entering a region, message delivery on a bad network and logout.

[Verify login](login.md) covers local HTTPS, the test viewer identity, one verification challenge and offline checks of the Linux sign-in prompts.

[Verify iPhone sign-in offline](ios-login.md) covers the device-only route, identity, challenge and connected session.

[Verify unattended sign-in](unattended.md) covers the stored password hash, automatic acceptance of terms and notices, refusal reasons and secrets in logs.

[Verify chat](chat.md) covers login, CLI commands, nearby and direct messages, typing, profile lookups, send outcomes and logout.

[Verify region events](events.md) covers the region's event queue, its failures, stopping, idle processor use and an hour on a local region.

[Verify a teleport](teleport.md) covers going to a region by name, refusals, broken moves, the time until she can chat again and answers that stay in the region where they belong.

[Verify conferences](conferences.md) covers a private chat with several people, telling it from a group chat, counting listeners and leaving, against a stand-in server.

[Verify friends and offline messages](friends.md) covers roster identity, name resolution, presence ordering and stored IMs across sign-ins.

[Verify display names](names.md) covers asking for any avatar's name, failures, remembered names, a teleport during a lookup and lookup speed.

[Verify nearby avatars](nearby.md) covers who is in the region, rough positions, arrivals and departures, a teleport, a full region and processor use.

[Verify sitting](sit.md) covers sitting on an object by ID, refusals, standing up and a teleport from a seat.

[Verify the outfit](outfit.md) covers saved, worn and missing attachments, asking for the missing ones, and a report by position without names.

[Rehearse terminal chat](chat-rehearsal.md) covers the opt-in Linux client, one test peer and explicit sends with local fixtures.

[Verify the private Linux chat candidate](supervised-chat.md) covers the separate build, offline checks and the approval required before a human session.
