# Verify sitting

With the `sitting` feature, a program asks the avatar to sit on an object by its ID with `Client::sit` and gets one `Event::Sat`. `Event::Stood` tells it when the avatar no longer sits there.

Run these commands on Linux with Python 3, Docker and Docker Compose. Use disposable accounts and local servers only.

```sh
cargo test --locked -p vesper-proto --lib posture
cargo test --locked -p vesper-engine --lib --all-features sit
cargo test --locked -p vesper-engine --lib --all-features whole_session
scripts/test-chat --sit
```

After a change to the rules, also run the [session model](../../verify-session-rules/SKILL.md). It explores requests, offers, reports and refusals in every order.

## What counts as proof

A request succeeds only when the region has done both of these.

1. It answered with `AvatarSitResponse`, which offers the seat.
2. It sent an `ObjectUpdate` that lists the avatar with a parent object. The report must be newer than the request.

The report normally may come just before the offer. It has to follow the offer in two cases, because it could otherwise be about another seat. The avatar was attached to something when the program asked, or a request for a different object went unanswered in the last 30 seconds. A report that she stands, after the request, also clears the first case. If requests for several different objects went unanswered in that time, asking for one of them again cannot succeed. It ends as `NoAnswer`, or as `Refused` if a refusal arrives. The 30 seconds run separately for each object. Her reported position is never used.

## Unit checks

The [scenario tests](../../../../crates/vesper-proto/src/session/tests/posture.rs) drive the rules without a network. The [client tests](../../../../crates/vesper-engine/src/client/sit/tests.rs) use a scripted region on loopback, and the [teleport tests](../../../../crates/vesper-engine/src/client/teleport/tests/sitting.rs) use two. Confirm these results.

| Case | Result |
| --- | --- |
| The region offers the seat and reports her attached | `Ok` |
| Only one of the two arrives | `NoAnswer` after 10 seconds |
| The region alerts that she cannot sit | `Refused` with its words. IDs, addresses and codes show as `[hidden]`. |
| The region says nothing, as for an unknown object | `NoAnswer` after 10 seconds |
| An offer for another object arrives from an earlier request | Ignored |
| A refusal arrives while an earlier request may still be answered | `Refused`, but only at the 10-second limit |
| She already sits there | `Ok` at once. Nothing is sent. |
| She was just told to leave that seat, for a teleport or another seat that was refused | She is told to stand, then asks again |
| She sits elsewhere | She stands first. `Stood`, then the result. |
| The program asks again before the result, or during a teleport | `Busy` |
| The region stands her up | `Stood` |
| A teleport, logout, closing region or crash | `Interrupted`, before any `Closed` |

A teleport stands her up just before it asks the region to move her. An unknown or offline destination leaves her seated. A session that never asked to sit sends no movement controls.

The `whole_session` test includes a request to sit. The object's ID may not appear in the log or `Debug` output.

## The disposable regions

`scripts/test-chat --sit` starts the [teleport regions](teleport.md#the-disposable-regions) and loads a chair and a fountain from `tools/opensim/seats.xml` into Welcome Area. Check the transcript for these results.

1. Ada sits on a chair about 14 meters away. Ben's list of nearby avatars moves her there. They chat.
2. She teleports to Mesa while seated. She hears `Stood`, then arrives. Ben follows and they chat.
3. Both return. She sits on the chair again and Ben sees her there.
4. The region's console stands her up. She hears `Stood`.
5. One part of a fountain has no surface. The request for it is `Refused` with the region's reason.
6. An object that does not exist gets `NoAnswer` after 10 seconds. The next request for the chair succeeds.
7. Both log out. The region logs both removals as in the [chat walkthrough](chat.md).

Each request prints its result and how long it took.

## Protocol evidence and limits

- Linden Lab's [message template](https://github.com/secondlife/master-message-template) defines `AgentRequestSit`, `AvatarSitResponse`, `AgentSit`, `AgentUpdate`, `ObjectUpdate` and `AlertMessage`. No answer carries a number that ties it to a request.
- The engine sends a zero offset, so an object with a [sit target](https://create.secondlife.com/script-reference/functions/llsittarget/) decides where she sits. The region chooses a spot on an object without one.
- Linden Lab says that a script [cannot teleport a seated avatar](https://create.secondlife.com/script-reference/functions/llteleportagent/). It does not say what happens when a viewer asks, so the engine always stands her up first.
- OpenSimulator [seats her](https://github.com/opensim/opensim/blob/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Region/Framework/Scenes/ScenePresence.cs) as soon as it sends the offer. It names a linked object by its root and says nothing about an unknown object.
- An alert has no field for its subject. The engine takes one as a refusal if it contains "sit", "sits", "sitting", "seat", "seats" or "seated".

Public documentation does not settle the following. Treat each as a guess until a live check.

- Whether the region sends the avatar's own `ObjectUpdate` to a client that never sends its camera position. Without it, every request ends as `NoAnswer`, even if she sits.
- Whether the report comes before or after the offer. If it comes first, a request for a different object within 30 seconds of an unanswered one ends as `NoAnswer`.
- Whether the region needs `AgentSit` after the offer.
- Which ID the offer has for a linked object. If it is the root's, a request for one of its parts can end as `NoAnswer` in the same 30 seconds.
- How the region words a refusal, and whether it uses `AlertMessage`. An unrecognized refusal ends as `NoAnswer`.
- How far away an object can be. The engine does not walk her there.
- Whether a teleport works from a seat, and whether standing first is needed or enough.
- Whether the region reports it when something else stands her up.

Nothing here has contacted Second Life. How the live service behaves is unverified.
