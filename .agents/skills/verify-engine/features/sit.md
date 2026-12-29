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

An offer or refusal that is older than the newest packet known at the request does not count. An older report cannot show the new seat, but it can still show what she was attached to when the program asked. If she was attached to nothing when the program asked, the report may come before or after the offer. If she was attached to something, one of these has to hold as well.

- A report since the request says that she stood.
- The newest report from before the offer names a different parent than the newest one after it.

Her reported position is never used.

`Seated::same_object` says whether the offer named the object that the program asked for. An offer can name the root of a linked object instead, and the engine cannot tell that from an offer of an unrelated seat. So it counts as success, but says `false`.

No answer says which request it belongs to. After a request that ended without one, `Client::sit` returns `Busy` for 30 seconds for every object. That covers `NoAnswer`, and a request ended by a teleport that the region then refused. Whatever arrives in that time changes no result.

## Unit checks

The [scenario tests](../../../../crates/vesper-proto/src/session/tests/posture.rs) drive the rules without a network. The [client tests](../../../../crates/vesper-engine/src/client/sit/tests.rs) use a scripted region on loopback, and the [teleport tests](../../../../crates/vesper-engine/src/client/teleport/tests/sitting.rs) use two. Confirm these results.

| Case | Result |
| --- | --- |
| She stands. The region offers the seat and reports her attached, in either order. | `Ok` |
| The offer names another object | `Ok` with `same_object: false` |
| Only one of the two arrives | `NoAnswer` after 10 seconds |
| The region alerts that she cannot sit | `Refused` with its words. IDs, addresses and codes show as `[hidden]`. |
| The region says nothing, as for an unknown object | `NoAnswer` after 10 seconds |
| The program asks for any object within 30 seconds of `NoAnswer` | `Busy`. A late offer, report or refusal gives no `Sat`. If she still had an earlier seat, a report that she left it gives `Stood`. |
| An offer or refusal arrives that is older than the newest packet known when the program asked | Ignored |
| A report arrives that is older than that | It never counts as the new seat. One that says she stood by then can let a newer report count. |
| She already sits there | `Ok` at once. Nothing is sent. |
| She was just told to leave that seat, for a teleport or another seat that was refused | She is told to stand, then asks again |
| She sits elsewhere | She stands first. `Stood`, then the result. A refusal can come before `Stood`. A report that still names the old seat proves nothing. |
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
6. She sits on a cushion that is linked to the chair. The region names the chair, so `same_object` is `false`.
7. An object that does not exist gets `NoAnswer` after 10 seconds. The next request is `Busy`, and chat still works.
8. Both log out. The region logs both removals as in the [chat walkthrough](chat.md).

Each request prints its result and how long it took.

## Protocol evidence and limits

- Linden Lab's [message template](https://github.com/secondlife/master-message-template) defines `AgentRequestSit`, `AvatarSitResponse`, `AgentSit`, `AgentUpdate`, `ObjectUpdate` and `AlertMessage`. No answer carries a number that ties it to a request.
- The engine sends a zero offset, so an object with a [sit target](https://create.secondlife.com/script-reference/functions/llsittarget/) decides where she sits. The region chooses a spot on an object without one.
- Linden Lab says that a script [cannot teleport a seated avatar](https://create.secondlife.com/script-reference/functions/llteleportagent/). It does not say what happens when a viewer asks, so the engine always stands her up first.
- OpenSimulator [seats her](https://github.com/opensim/opensim/blob/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Region/Framework/Scenes/ScenePresence.cs) as soon as it sends the offer. It names a linked object by its root and says nothing about an unknown object.
- An alert has no field for its subject. The engine takes one as a refusal if it contains "sit", "sits", "sitting", "seat", "seats" or "seated".

One false success remains possible. The region itself moves her to another seat just before the request, and that news is delayed. If nothing newer had arrived before the request, or if only a repeat of the news has arrived when the request is decided, it can count as proof. `Stood` follows once the region reports the seat she asked for.

Public documentation does not settle the following. Treat each as a guess until a live check.

- Whether the region sends the avatar's own `ObjectUpdate` to a client that never sends its camera position. Without it, every request ends as `NoAnswer`, even if she sits.
- Whether the report comes before or after the offer. Either order works if she stands, or once the region reports that she stood up. Otherwise the offer has to come first.
- Whether the region needs `AgentSit` after the offer.
- Which ID the offer has, for a linked object or any other. Check `same_object` for the seat she normally takes. If the region offers an unrelated seat, a success with `same_object: false` is wrong and this rule has to change.
- How the region words a refusal, and whether it uses `AlertMessage`. An unrecognized refusal ends as `NoAnswer`. An alert about something else that mentions a seat ends a waiting request as `Refused`. So does a second alert about an earlier refusal.
- How far away an object can be. The engine does not walk her there.
- Whether a teleport works from a seat, and whether standing first is needed or enough.
- Whether the region reports it when something else stands her up.

Nothing here has contacted Second Life. How the live service behaves is unverified.
