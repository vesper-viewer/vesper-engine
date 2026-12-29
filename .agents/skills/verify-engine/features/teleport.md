# Verify a teleport

A program with the `region-events` feature asks for a region by name with `Client::teleport`. The engine finds the region on the world map, asks the current region for it, connects to the new one and continues the same session there.

Run these commands on Linux with Python 3, Docker and Docker Compose. Use disposable accounts and local servers only.

```sh
cargo test --locked -p vesper-proto --lib teleport
cargo test --locked -p vesper-engine --lib --all-features teleport
cargo test --locked -p vesper-engine --lib --all-features whole_session
scripts/test-chat --teleport
scripts/test-chat --answers
```

## Unit checks

The [scenario tests](../../../../crates/vesper-proto/src/session/tests/teleport.rs) drive the rules without a network. The [client tests](../../../../crates/vesper-engine/src/client/teleport/tests.rs) use two scripted regions on loopback. Each region has its own UDP port and web server, as on two machines. Confirm these results.

| Case | Result | Where she is afterward |
| --- | --- | --- |
| She arrives | `Ok` with the region's name | In the new region. Chat, events and the address for names and pictures move to it. |
| The region refuses, by UDP or event queue | `Refused` with the region's words | In the old region |
| The map lists the region as down | `Offline` | In the old region |
| No region has the name | `UnknownRegion`, up to four seconds after the map's last answer | In the old region |
| No answer | `NoAnswer` after 25 seconds | In the old region |
| The new region never acknowledges the connection | `Unreachable` | In the old region |
| The move breaks after the new region was asked to admit her, and no refusal arrives | `Closed`, then one closing event | Signed out |

- Every attempt has one result in less than 30 seconds. A late or repeated refusal does not end a later attempt.
- For 30 seconds after an attempt without a clear answer, and for 10 seconds after a refusal, another refusal may be an old one. The engine then goes on and reports it only at the limit, 25 seconds from asking or 29 once the region has agreed. She stays where she was. A caller that asks every 30 seconds can therefore wait up to 29 seconds for a refusal.
- Only the region she is leaving can refuse a move.
- A message waiting in any of these cases gets one outcome and is never sent again by the move.
- Packets and events from the region she left are ignored.
- A second teleport during the first returns `Busy`. Sending returns `NotActive` from the moment the region agrees until the result.
- A crash or logout during a move reports the teleport as `Closed`, then closes once. Halfway, both regions are asked to log her out. Both must confirm it.
- An address that is not on loopback is refused in a local session. In a Second Life session it must be a public address on a simulator port, as for a login, with a service address on the grid.
- A region's refusal keeps its plain words and numbers of up to three digits. `[hidden]` replaces everything else, because it could be an address, a code or an ID. A host name made only of letters and hyphens still shows, as does a port of up to three digits.

### Answers that name a visit

A program can name the visit its nearby answer belongs to with `Client::send_in`. The [scenario tests](../../../../crates/vesper-proto/src/session/tests/visits.rs) and [client tests](../../../../crates/vesper-engine/src/client/teleport/tests/visits.rs) cover these moments.

| When | Result for an answer from the old region |
| --- | --- |
| Before the region agrees to the teleport | Sent there. If she arrives before it is confirmed, it is `Unconfirmed`. |
| Between the regions | `NotActive`, or `LeftRegion` once the old region has closed the connection |
| After a refusal | Sent there. The visit went on. |
| After she arrives | `LeftRegion` |
| After she comes back | `LeftRegion`. This is another visit. |
| While she logs out | `NotActive` |
| After the session closes, after the next login, or on another client | `LeftRegion` |

- Every part of a long answer names the same visit. Check that no part, and no later copy of one, goes to the new region.
- A line that arrives from the new region before she does names the new visit. An answer to it is `NotActive` until she arrives.
- `send` without a visit behaves as before.

The `whole_session` test includes a teleport. Neither region's service path or port may appear in the log or `Debug` output, nor may the session ID or circuit code.

The [model](../../verify-session-rules/SKILL.md) explores the same rules in every order.

## The disposable regions

`scripts/test-chat --teleport` starts one OpenSimulator process with three regions. Harbor touches Welcome Area. Mesa is ten regions away. Each has its own UDP port and shares the web port. The run takes about a minute after the image is built. Check the transcript for these results.

1. Ada and Ben go to Harbor, Mesa and Welcome Area. They exchange nearby chat and IMs in each.
2. Ada goes to Harbor again and straight back. OpenSimulator normally refuses this once, 25 seconds later. She can still chat, and the next attempt succeeds. The check also accepts an arrival on the first attempt.
3. The script takes Mesa offline. The request is `Refused` and chat continues. A region that never existed is `UnknownRegion` and chat continues.
4. Both log out. The region logs both removals as in the [chat walkthrough](chat.md).

The avatar who moves also asks for the other's [display name](names.md) over and over on the way. Every accepted request must get one answer.

Each move prints the time from asking until she arrives and until her next message reaches the other avatar and is acknowledged. The check fails above 5 seconds. Half a second is typical.

### Answers during a move

`scripts/test-chat --answers` starts the same regions. Ben stays in Welcome Area and Cal in Mesa. Ada travels between them 20 times. Each time she answers someone where she was, from the moment she asks for the teleport until the engine returns `LeftRegion`. While she is between the regions she tries again every tenth of a millisecond, so one attempt comes right after she arrives. Check the transcript for these results.

1. Neither listener ever hears an answer meant for the other region. Each hears a line meant for their own on every trip.
2. On one more trip she sends without naming a visit. That line must be heard in the wrong region. This proves that the listeners would notice.

Ada waits two seconds between trips, because OpenSimulator refuses her while it still has a copy of her there. With `send` alone, every trip puts a line in the wrong region.

## Protocol evidence and limits

- The [message template](https://github.com/secondlife/master-message-template/blob/master/message_template.msg) defines the map, teleport and circuit messages. None of them numbers a teleport, so the engine uses the time since the last attempt to judge whether a refusal is late. A repeated agreement for the same region counts for the current attempt.
- LibreMetaverse names map access values 254 as down and 255 as nonexistent. OpenSimulator ends a map search with a block at zero coordinates that repeats the requested name.
- Second Life [expires a teleport](https://github.com/secondlife/viewer/issues/5569) about 17 seconds after it reports the destination.
- After it agrees, OpenSimulator waits 25 seconds for the avatar, then refuses and keeps her. The engine waits up to 29 seconds from asking, so this refusal arrives first if the region agreed within about four seconds.
- OpenSimulator keeps a copy of an avatar in a region she left, for about a minute in a neighbor and for about a second elsewhere. The engine uses a new UDP port for each region, and [this version](https://github.com/opensim/opensim/blob/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Region/ClientStack/Linden/UDP/LLUDPServer.cs) fails while it replaces the copy. How Second Life treats a quick return is unverified.
- The live check proves moves between regions of one server process, both neighboring and distant. Only the scripted regions cover a different web server. Neither covers a different machine.
- The engine never follows a teleport that it did not ask for. If someone else moves the avatar, it relies on the old region to close the circuit.
- While the move is under way, the new region's chat and presence updates are already shown.
- A name lookup that is under way when she arrives is asked again in the new region. A picture transfer finishes with the region she left and can come back empty.

Nothing here has contacted Second Life. How the live service behaves is unverified.
