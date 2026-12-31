---
name: verify-session-rules
description: Model-check resending, duplicate suppression, session ownership, teleports, sitting and logout after changing Session, Circuit or the packet header rules they depend on.
---

# Verify the session rules

Four promises are easy to break and hard to notice in ordinary tests.

- **Messages.** Each chat or instant message is delivered at most once, and each send ends as acknowledged or unconfirmed. A break shows a message twice, drops it, or tells the user it arrived when it did not.
- **Ownership.** One [`Session`](../../../crates/vesper-proto/src/session.rs) holds at most one login or circuit, and a second circuit only during a teleport or the logout that ends it. A break leaves the avatar online after a cancelled login, or lets two sessions run together.
- **Teleports.** The session is in the region that has the avatar, or it closes. Each attempt ends once, in less than 30 seconds. A send that names a region reaches no other. A break leaves the program talking to a region the avatar left, says an answer to the wrong people, or signs her out for a refusal.
- **Sitting.** Each request to sit ends once, within ten seconds, and succeeds only if the region seated the avatar there. Asking again never takes her off a seat that the region offered and has not shown. A break leaves the program believing in a seat she does not have, or pulls her off one she has.

## When to run it

Run it after any change to `crates/vesper-proto/src/session.rs`, `crates/vesper-proto/src/session/teleport.rs`, `crates/vesper-proto/src/session/posture.rs`, `crates/vesper-proto/src/circuit.rs`, `crates/vesper-proto/src/outcomes.rs`, or the sequence, flag and acknowledgement handling in `crates/vesper-proto/src/lib.rs`.

## Run it

Use the repository root and the pinned Rust toolchain.

```sh
cargo test --locked -p vesper-proto --lib model -- --nocapture
```

Expect twenty passing tests: six for one region, seven for teleports and seven for sitting. Each prints how many states and steps it explored. The searches use the available cores and up to 1 GB of memory each at the checked-in limits.

A search keeps every state in memory, so a small change to its limits can use up the machine. A second free teleport attempt did that once. `MOST_STEPS` in each model file stops a search that grows too large and fails the test. For teleports that is at about 4 GB. Lower the limits instead of raising it. Start from a fixed history, as the later teleport searches do. On a shared machine also run `ulimit -v 16000000` first in the same shell.

[Stateright](https://github.com/stateright/stateright) explores every order of steps. It calls the real `Session` and the real packet codec, so there is no second description of the rules to keep in step. The simulator is [scripted](../../../crates/vesper-proto/src/session/tests/simulator.rs) to follow OpenSimulator.

## What it covers

Datagrams can arrive in any order or never. "Deliveries" is how often each one can arrive after it is sent or resent. Time moves only to the next deadline.

| Test | Steps in any order | Deliveries | Time limit |
| --- | --- | --- | --- |
| `sends_survive_loss_repeats_and_reordering` | Two identical chats from the viewer | 2 | 5 s |
| `failed_chat_entry_keeps_the_grant_until_logout` | One chat login with missing or late replies. Automatic logout preserves the entry failure. Late replies cannot activate chat. | 1 | 9 s |
| `single_send_settles_without_retransmission` | One viewer chat with retries disabled, logout and circuit closure. Count actual transmissions before network duplication. | 2 | 10 s |
| `incoming_chat_survives_loss_repeats_and_reordering` | Two identical chats from the region and two resends | 2 | 1 s |
| `logout_settles_sends_first` | One chat each way, a logout, and the region closing the circuit | 2 | 10 s |
| `logins_never_overlap` | Two logins that succeed or fail. The first can be cancelled or logged out at any step | 1 | 5 s |

The [teleport model](../../../crates/vesper-proto/src/session/tests/teleport_model.rs) adds a second scripted region. It tracks which region really has the avatar, separately from what the session believes. The old region can agree, refuse or stay silent. One wrong belief is allowed: on a retry, if a refusal of the other request is all that arrives before the limit, the session stays in the old region even though the new one has the avatar. The old circuit then closes or times out. The new region can admit the avatar, close the circuit or never answer. Each datagram arrives at most once.

| Test | Steps in any order | Waits |
| --- | --- | --- |
| `a_teleport_settles_chat_once` | One attempt from the map search on, with one chat each way | 0 |
| `a_teleport_survives_losing_the_old_region` | One attempt from the request on, with one chat each way. The old region can close at any step. | 1 |
| `a_teleport_and_a_logout_can_cross` | One attempt from the request on, one chat and a logout at any step | 1 |
| `a_late_answer_does_not_disturb_the_next_teleport` | A second attempt after an unanswered one. The first can still be answered or refused, and each refusal arrives up to twice. | 1 |
| `a_late_refusal_does_not_disturb_any_later_teleport` | A third attempt after an unanswered one and one that got a late refusal. The second can still be answered or refused. | 1 |
| `a_teleport_ends_a_waiting_request_to_sit` | One attempt from the request on, with a request to sit before it | 0 |
| `an_answer_stays_in_the_region_it_names` | One attempt from the request on, with one chat that names the old region. The old region can close at any step. | 1 |

"Waits" is how many separate deadlines can pass before the rest of the attempt is silent. With one wait, the first search grows from 150,000 states to 2.5 million. The model does not return to a region or log out with an answer to give. The [scenario tests](../../../crates/vesper-proto/src/session/tests/visits.rs) do. It does not cover an offline or unknown region, a kick, the engine's sockets or a third region. The [teleport checks](../verify-engine/features/teleport.md) cover those.

The [sitting model](../../../crates/vesper-proto/src/session/tests/posture_model.rs) tracks where the avatar really sits, separately from what the program was told. Public documentation does not say when a region seats her, so each search runs three times: the region seats her after its offer, as OpenSimulator does, before it, or when the offer is taken. The region can also refuse or unseat her at any step. In four searches it can also repeat a report that she sits, twice at most. No search repeats a report that she stands. Each datagram arrives at most once.

| Test | Steps in any order |
| --- | --- |
| `sitting_settles_once_whatever_ends_it` | One request, a logout and the region closing the circuit |
| `seats_can_be_changed` | Two seats, one after the other |
| `a_seat_that_was_left_can_be_taken_again` | From the first seat to another and back |
| `a_seat_the_region_chose_is_not_mistaken_for_another` | The region can move her to a stool by itself before the last request. She stands first in one search and sits in the other. A false success is allowed only if nothing that has arrived can tell that news from the new seat. |
| `an_alert_that_could_be_about_an_attachment_ends_no_request_to_sit` | Two seats, one after the other, while the program also waits for an attachment. The region refuses that once, at any step, with an alert that mentions sitting too. |
| `asking_again_after_silence_cannot_unseat_her` | A second request, for the same seat or another, once the first has ended without an answer and 30 seconds have passed. Packets of the first can arrive after it ended. Whatever has not arrived after the 30 seconds is lost. |
| `asking_again_after_an_offer_cannot_unseat_her` | The same for someone who sat elsewhere first. She asks for the offered seat again, or for her old one. The region can repeat a report of the old seat. It ends with the last request. It checks only seats whose offer arrived, because the loss of a whole answer is an accepted gap. The region numbers its acknowledgements, as OpenSimulator does not. Without numbers there is a known gap, described in the [sitting guide](../verify-engine/features/sit.md). |

A request that may still be answered blocks the next one for 30 seconds. Every search assumes that a copy of a request does not reach the region after a later request. The model does not cover any other alert about something else that mentions a seat, or an offer that names another object.

The properties are in `Limits::properties` in [model.rs](../../../crates/vesper-proto/src/session/tests/model.rs), [teleport_model.rs](../../../crates/vesper-proto/src/session/tests/teleport_model.rs) and [posture_model.rs](../../../crates/vesper-proto/src/session/tests/posture_model.rs). Each name states the rule. The model records when the caller first gets a logout request, even if the packet never arrives. It checks the four-second send limit and the five-second reply limit separately. A cancelled login that succeeds must send movement completion and logout in the same step without becoming active. The login search has no chat actions. Check [send rejection](../verify-engine/features/sessions.md) separately. OpenSimulator needs a root agent to clear grid presence. The model checks the outgoing messages. The [chat walkthrough](../verify-engine/features/chat.md) verifies offline status and immediate reentry on the actual server. No time passes while the model waits for the login result.

At every state, the model compares `can_answer_challenge` with its own record of a pending, uncancelled login. It does not simulate the prompt or TLS. See [login verification](../verify-engine/features/login.md) for those checks.

The engine throws a `Session` away if the thread that drives it panics. [`Outcomes`](../../../crates/vesper-proto/src/outcomes.rs) survives and names what the app is still owed. At every state, the model asks what losing the session there would report. The answer must be each send without an outcome, then one closing reason. Without an open session it must be nothing. The model does not panic a real thread. The [crash tests](../verify-engine/features/chat.md) do that.

The one-region model checks that a confirmed logout follows a matching logout reply. The teleport model checks that the region with the avatar received the request. Both can deliver a circuit close first. The scenario tests also cover `DisableSimulator` during logout.

The `sometimes` properties fail if the search never reaches a case it is meant to cover, such as an unanswered logout.

A pass says nothing about larger counts, longer sessions, malformed packets, sockets or a live grid. The model checks one outcome per send ID, but compares only the total acknowledgements with the number of messages the region heard. It cannot detect a swap of two send IDs.

Single sends request an acknowledgement and wait up to four seconds without retransmission. Other sends retain their normal retry schedule. The model drops the viewer's own pings, so the resend delay stays at one second. Retries alone can finish within four seconds. Use the slow-circuit scenario to verify the four-second cutoff independently of the retry schedule. The model ignores the resent flag and the sequence number of each acknowledgement packet. It keeps the list of acknowledged packets. The scripted region acknowledges each packet at once, while OpenSimulator can wait up to half a second. The [scenario tests](../../../crates/vesper-proto/src/session/tests.rs) cover the resent flag, slower circuits, the 60-second timeout and restarted numbering. Only in `asking_again_after_an_offer_cannot_unseat_her` do acknowledgements have numbers, as on Second Life. A search is too short for the session to forget a received packet. The [record tests](../../../crates/vesper-proto/src/session/tests/received.rs) cover that, and `two_days_in_a_region_leave_nothing_behind` compares the size of the whole session over two simulated days of updates, pings, chat and reports of her, with one unanswered request to sit.

## Read a failure

The test prints a path to the broken rule. A shorter path may exist. Each line is one step, such as `viewer receives #2: PacketAck([3])`. Read the steps from top to bottom.

- **A real bug.** Every step can happen on a network, and `Session` broke the rule. Fix the code. Keep the property.
- **A modeling error.** The scripted simulator did something no simulator does, or the caller skipped a step that the `Session` documentation requires. Fix the test, and cite the source for the behavior.
- **"Not found".** A `sometimes` property was unreachable. The limits are too small, or the code can no longer reach that case.

## Prove it can still fail

After you change the model, break the code in a scratch copy and confirm that the check fails. These changes each break one rule.

| Change in the code | Rule that fails |
| --- | --- |
| Give a resend a new sequence number | The region hears a send at most once |
| Return repeated messages from `Circuit::receive` | Each chat that arrives is shown once |
| Drop packets older than the newest one | Each chat that arrives is shown once |
| Omit `Event::Unconfirmed` when a session closes | Each send gets one outcome |
| Keep a send in `Outcomes` after it settles | Losing the session settles the remaining sends and closes once |
| Leave `Outcomes` open after it closes | Losing the session settles the remaining sends and closes once |
| Send the logout request without waiting for pending sends | Logout is sent only after every send settles |
| Omit movement completion when cancelling an opening circuit | Cancelled sessions send movement for presence cleanup |
| Wait for the circuit acknowledgement on a cancelled login | A late success requests logout immediately |
| Close an unreachable chat entry without requesting logout | A failed chat entry requests logout before closing |
| Treat a circuit close as a successful logout | Only a matching reply confirms logout |
| Increase the reply wait to six seconds | The reply wait lasts at most five seconds |
| Let a cancelled login answer a challenge | Only a pending, uncancelled login can answer a challenge |
| Go offline at once when a login is cancelled | One login or circuit at a time |
| Accept `start_login` during an open session | One login or circuit at a time |
| Forget a region handshake that arrives early | An admitted avatar becomes active |
| Close when a region-entry packet runs out of resends | Lost acknowledgements never end an active session |
| Stay in the old region when the deadline passes after a request to enter | The region it names is the one that has the avatar |
| Treat every refusal as an answer to the current teleport | A refusal of an earlier attempt does not end this one |
| Trust the next refusal after one that may be late | A refusal of an earlier attempt does not end this one |
| Trust refusals after a late one was reported at the limit | A refusal of an earlier attempt does not end this one |
| Forget the old region's sends on arrival | Each send gets one outcome before the session closes |
| Allow a teleport 35 seconds | Each attempt gets one result within 30 seconds |
| Ignore the region that a send names | An answer is never heard in a region it does not name |
| Report the old region as left while a teleport can still be refused | An answer comes back only once its region is left for good |
| Log out only the new region halfway | Logout is confirmed only by the region that has the avatar |
| Keep the old circuit after arrival | Two circuits exist only during a move or logout |
| Allow a request to sit while an earlier one can still be answered | A refusal of an earlier request does not end this one |
| Let an alert that could be about an attachment end a request to sit | A refusal of an earlier request does not end this one |
| Let a report that still names the old seat prove the new one | Success means that the region seated her there since the request |
| Answer at once for a seat she was told to leave | Success means that the region seated her there since the request |
| Let a report from before the offer prove a new seat while she leaves an old one | Success means that the region seated her there since the request |
| Drop a standing report that arrives after a newer report | She is not left waiting once she sits there and all news has arrived |
| Take the offer alone as proof | She sits where the program thinks once all news has arrived |
| Drop `Event::Stood` | She sits where the program thinks once all news has arrived |
| Let an old report replace a newer one | She sits where the program thinks once all news has arrived |
| Wait 12 seconds for a seat | Each request to sit gets one result in ten seconds |
| Ask the region again although it never showed the seat it offered | Asking again never takes a seat from her that the region has not shown |
| Let any report after the offer settle where she is, before the region has acknowledged `AgentSit` | Asking again never takes a seat from her that the region has not shown |
| Leave a request to sit waiting during a teleport | A request to sit gets one result before the old region is asked |
| Name a residence after logout begins | Who is nearby comes from the region that admitted the avatar |

## Keep it current

No search turns on `report_own_avatar`, because an `AgentUpdate` every second would multiply the deadlines. Run `cargo test --locked -p vesper-proto --lib own_avatar` for its timing, counts and lost updates.

The searches cover circuit ownership, delivery, teleports, sitting and logout. They model UDP sends only. Run `cargo test --locked -p vesper-proto capability_requests_share` separately. A capability request takes a distinct ID during an active session without sending a datagram, generating an acknowledgement or delaying logout. They do not generate presence notifications or reports of who is nearby, but they check which region `Session::residence` names. Check per-avatar packet ordering and late name replies separately using [friends verification](../verify-engine/features/friends.md), and the reports using [nearby avatars](../verify-engine/features/nearby.md). After an intended change to the covered files, compare the properties and the table above with the new rules and rerun the check. Record the tested revision with the results.
