# Verify sitting

With the `sitting` feature, a program asks the avatar to sit on an object by its ID with `Client::sit` and gets one `Event::Sat`. `Event::Stood` tells it when the avatar no longer sits there.

Run these commands on Linux with Python 3, Docker and Docker Compose. Use disposable accounts and local servers only.

```sh
cargo test --locked -p vesper-proto --lib posture
cargo test --locked -p vesper-proto --lib own_avatar
cargo test --locked -p vesper-engine --lib --all-features sit
cargo test --locked -p vesper-engine --lib --all-features whole_session
scripts/test-chat --sit
```

After a change to the rules, also run the [session model](../../verify-session-rules/SKILL.md). It explores requests, offers, reports and refusals in every order.

## Getting her reported

A region decides what to tell a client. Nothing here works unless it reports the avatar herself. With `sitting` or `outfit`, the engine therefore does the following in every region she enters, by sign-in or teleport. Builds without either feature send none of it.

1. `RegionHandshakeReply` has the flag `4`, which asks for the avatar's own appearance.
2. `AgentThrottle` goes out once, reliably. It allows 360 kbit/s of object reports, 170 kbit/s of land and 150 kbit/s of resent packets, and the recommended least for everything else. OpenSimulator sends map answers with the land. With the least for land, a teleport just after arrival waited nine seconds for one.
3. `AgentUpdate` goes out at once, then every second until she leaves or logs out. It is unreliable, because the next one replaces it. The camera stays where she arrived and sees one meter, the least that is known to work.

`Client::avatar_reports` returns counts for the region she is in: how long she has been there, how many `AgentUpdate` messages went out, when the region first described her, how many reports of each kind arrived, and how many seats were asked for and offered. It has no name, ID, position or text from the region. Print its `Display` line once a minute in a live check, and after each `Event::Sat` and `Event::Outfit`.

## What counts as proof

A request succeeds only when the region has done both of these.

1. It answered with `AvatarSitResponse`, which offers the seat.
2. It sent an `ObjectUpdate` or `ObjectUpdateCompressed` that lists the avatar with a parent object. The report must be newer than the request.

An offer or refusal that is older than the newest packet known at the request does not count. An older report cannot show the new seat, but it can still show what she was attached to when the program asked. If she was attached to nothing when the program asked, the report may come before or after the offer. If she was attached to something, one of these has to hold as well.

- A report since the request says that she stood.
- The newest report from before the offer names a different parent than the newest one after it.

Her reported position is never used.

`Seated::same_object` says whether the offer named the object that the program asked for. An offer can name the root of a linked object instead, and the engine cannot tell that from an offer of an unrelated seat. So it counts as success, but says `false`.

No answer says which request it belongs to. After a request that ended without one, `Client::sit` returns `Busy` for 30 seconds for every object. That covers `NoAnswer`, `NotShown`, a refusal after an offer and a request ended by a teleport that the region then refused. Whatever arrives in that time changes no result. A late offer starts the 30 seconds again, because the region then has `AgentSit` to answer.

Asking again after that must not pull her off a seat. She may sit there although the region never showed it, so the engine sends nothing and answers with a failure at once in these cases, until she arrives in another region or a report settles it. The failure is `NotShown` if an offer arrived within those 30 seconds, and otherwise `NoAnswer`. An offer that comes later is not taken.

- The region offered a seat and has not reported her since it acknowledged `AgentSit`, or since the 30 seconds passed. It can have sent an earlier report before it seated her. This also holds after a refusal, because an alert can be about something else.
- The region has never reported her.
- The region offered nothing, has since reported her attached to something, and the program asks for the same object.

If a late offer and report prove the seat, the next request for it is `Ok` at once. Otherwise the region is asked again.

One gap is accepted. If the region reported her before the request and then nothing of its answer arrives, neither the offer nor the report, the engine asks again and can move her once. The region sends both reliably, so every copy of both has to be lost while the session goes on. Refusing instead would block every later request after a wrong ID, because a region does not report an avatar that stands still.

A second gap needs a region that leaves its acknowledgements unnumbered and seats her only once she takes the offer. If the acknowledgement then overtakes an older report of her and the report of the seat is lost, the engine asks again. No such region is known. OpenSimulator does not number them, but it seats her with the offer.

A teleport or logout ends the whole matter. No late offer is taken after that.

## Unit checks

The [scenario tests](../../../../crates/vesper-proto/src/session/tests/posture.rs) drive the rules without a network. The [client tests](../../../../crates/vesper-engine/src/client/sit/tests.rs) use a scripted region on loopback, and the [teleport tests](../../../../crates/vesper-engine/src/client/teleport/tests/sitting.rs) use two. Confirm these results.

| Case | Result |
| --- | --- |
| She stands. The region offers the seat and reports her attached, in either order. | `Ok` |
| The offer names another object | `Ok` with `same_object: false` |
| The offer arrives and no report shows her there | `NotShown` after 10 seconds |
| A report arrives without an offer | `NoAnswer` after 10 seconds |
| The region alerts that she cannot sit | `Refused` with its words. IDs, addresses and codes show as `[hidden]`. |
| The region says nothing, as for an unknown object | `NoAnswer` after 10 seconds |
| The program asks for any object within 30 seconds of `NoAnswer` or `NotShown` | `Busy`. The engine takes a late offer. A late offer, report or refusal gives no `Sat`. If she still had an earlier seat, a report that she left it gives `Stood`. |
| The region repeats an old report between its offer and the acknowledgement of `AgentSit` | It settles nothing. A later request is `NotShown` at once. |
| The region offers a seat, then sends an alert about a seat | `Refused`, then `Busy` for 30 seconds. A later request is `NotShown` at once, unless a report has settled where she is. |
| The program asks again later and she may sit on a seat that was not shown | `NotShown` or `NoAnswer` at once, depending on whether an offer has arrived. Nothing is sent. |
| The region reports nothing until it gets an `AgentUpdate`, or the first one is lost | She is reported after the next one. `Ok` |
| An offer or refusal arrives that is older than the newest packet known when the program asked | Ignored |
| A report arrives that is older than that | It never counts as the new seat. One that says she stood by then can let a newer report count. |
| She already sits there | `Ok` at once. Nothing is sent. |
| She was just told to leave that seat, for a teleport or another seat that was refused | She is told to stand, then asks again |
| She sits elsewhere | She stands first. `Stood`, then the result. A refusal can come before `Stood`. A report that still names the old seat proves nothing. |
| The program asks again before the result, or during a teleport | `Busy` |
| The region stands her up | `Stood` |
| A teleport, logout, closing region or crash | `Interrupted`, before any `Closed` |

A teleport stands her up just before it asks the region to move her. An unknown or offline destination leaves her seated. A session that never asked to sit sends `AgentUpdate` without movement controls only.

The `whole_session` test includes a request to sit. The object's ID may not appear in the log or `Debug` output.

## The disposable regions

`scripts/test-chat --sit` starts the [teleport regions](teleport.md#the-disposable-regions) and loads a chair and a fountain from `tools/opensim/seats.xml` into Welcome Area. Check the transcript for these results.

1. Ada sits on a chair about 14 meters away. Ben's list of nearby avatars moves her there. They chat. The line from `avatar_reports` says that she was reported and is attached, with one seat requested and one offered.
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
- Linden Lab's [`AgentUpdate` page](https://wiki.secondlife.com/wiki/AgentUpdate) says that the message is required "on a regular basis" and that objects beyond its view distance are not sent. The template says that the region starts to send objects after `RegionHandshakeReply`. The page on [server-side appearance](https://wiki.secondlife.com/wiki/Project_Sunshine-Server_Side_Appearance) says that a region holds back the avatar's own appearance until the reply shows that the viewer supports it. It does not name the flag. `4` is `SelfAppearanceSupport` in [LibreMetaverse](https://github.com/cinderblocks/libremetaverse).
- A client that sends these three messages, looks one meter far and sends an `AgentUpdate` every second has been seen to get reports of its own avatar on Second Life. That is an observation of another client, not a test of this engine. Which of the three the region needs is unknown.
- OpenSimulator reports her without any of this, so the disposable regions cannot show that it helps. The scripted regions that stay silent until an `AgentUpdate` show only that the engine sends it.
- The engine sends a zero offset, so an object with a [sit target](https://create.secondlife.com/script-reference/functions/llsittarget/) decides where she sits. The region chooses a spot on an object without one.
- Linden Lab says that a script [cannot teleport a seated avatar](https://create.secondlife.com/script-reference/functions/llteleportagent/). It does not say what happens when a viewer asks, so the engine always stands her up first.
- OpenSimulator [seats her](https://github.com/opensim/opensim/blob/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Region/Framework/Scenes/ScenePresence.cs) as soon as it sends the offer. It names a linked object by its root and says nothing about an unknown object.
- An alert has no field for its subject. The engine takes one as a refusal if it contains "sit", "sits", "sitting", "seat", "seats" or "seated". Once a [repair of the outfit](outfit.md) has asked for a piece, an alert that also has a word about attaching ends no request to sit until the repair is over. A real refusal in such words then ends as `NoAnswer`, or as `NotShown` after an offer.

One false success remains possible. The region itself moves her to another seat just before the request, and that news is delayed. If nothing newer had arrived before the request, or if only a repeat of the news has arrived when the request is decided, it can count as proof. `Stood` follows once the region reports the seat she asked for.

Another needs no lost packet. The region offers a seat but never seats her, and it does not report her again. The request ends as `NotShown`, or as `Refused` after an alert. If something else seats her later, the next request for the first seat is `Ok`.

Public documentation does not settle the following. Treat each as a guess until a live check.

- Whether Second Life reports the avatar to this engine now. Without a report, every offered seat ends as `NotShown`, even if she sits.
- How slow `AgentUpdate` can be. One a second costs about 70 bytes a second. A slower one could be too rare for the region, and no public source says where that starts.
- Whether a request to sit that is repeated, or an animation that nothing finishes after she arrives, can make her disappear for others.
- Whether the report comes before or after the offer. Either order works if she stands, or once the region reports that she stood up. Otherwise the offer has to come first.
- Whether the region needs `AgentSit` after the offer.
- Which ID the offer has, for a linked object or any other. Check `same_object` for the seat she normally takes. If the region offers an unrelated seat, a success with `same_object: false` is wrong and this rule has to change.
- How the region words a refusal, and whether it uses `AlertMessage`. An unrecognized refusal ends as `NoAnswer`. An alert about something else that mentions a seat ends a waiting request as `Refused`. If the offer comes only after that alert, it is ignored, and asking again can stand her up from that seat. So does a second alert about an earlier refusal.
- How far away an object can be. The engine does not walk her there.
- Whether a teleport works from a seat, and whether standing first is needed or enough.
- Whether the region reports it when something else stands her up.

### What a live check can settle

A live check needs the account owner's approval. Use one sign-in and one request to sit, and print the line from `avatar_reports` before the request, after its result and once a minute.

| Line and result | Meaning |
| --- | --- |
| Own avatar never reported, `AgentUpdate` count grows | The region wants something else. Look at whether any object report arrived. Do not ask for a seat again. |
| Own avatar never reported, no object reports, undecodable or unreadable above zero | Reports arrive and the decoder does not read them. |
| `Ok`, attached: yes | The seat works. |
| `NotShown`, one offered | The region offered a seat and did not show her on it. Have someone look at her. |
| `NoAnswer`, none offered | The region said nothing. Check the object's ID and her distance. |

If she disappears for others, stop asking, keep the last line and log out.

The engine with sitting has been tried on Second Life once, before it sent any `AgentUpdate`. No request got proof and she was never reported. This version is unverified there.
