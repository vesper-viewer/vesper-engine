# Verify conferences

A program with the `conferences` feature takes part in a conference, Second Life's private chat with several people. Invitations, the member list and the end of a conference arrive in the region's [event queue](events.md). Lines go both ways as instant messages.

Run these commands on Linux with Python 3.10 or later and OpenSSL. Use local servers only.

```sh
cargo test --locked -p vesper-engine --lib --all-features conference
scripts/test-conference
```

## Unit checks

The [rule tests](../../../../crates/vesper-engine/src/conference/tests.rs) run without a network. The [client tests](../../../../crates/vesper-engine/src/client/conferences/tests.rs) and [teleport tests](../../../../crates/vesper-engine/src/client/teleport/tests/conferences.rs) use scripted regions on loopback. Confirm these results.

| Case | Result |
| --- | --- |
| An invitation arrives before the avatar is in the region | The engine asks for her groups once she is there. `Invited` follows the list. |
| The list arrived before the engine asked, even in the same batch as the invitation | It does not count. The engine asks. |
| The invitation is from one of her groups | No news, and it cannot be accepted |
| No list within a minute, or a list that is unreadable or someone else's | `Unclear`, and it cannot be accepted |
| An invitation claims a group that is not on the list, even a later one | `Unclear`. If she was in, she leaves. |
| A later list contains a conference she is in | She leaves. `Ended` follows. |
| The same invitation arrives again, even after she left | No news. Without a timestamp, this holds for ten minutes. |
| An old close arrives again after she joined the next conference with that ID | Nothing for ten minutes |
| An old member update arrives again after someone left | The count is `None` until they speak or a new update names them. |
| The answer to the accept has no list, and then a member update says that the avatar, the inviter and others entered | The count is `None`, then the number of others. |
| A list names nobody but the avatar, or leaves out someone who invited her, spoke or entered before she accepted and has not left | The count stays `None`. |
| A member update does not name the avatar, says that someone left, or leaves out someone who spoke or entered before | It changes who is there. It is not taken for the whole list. |
| One update says that someone both entered and left | The count is `None` until they speak or a new update names them. |
| She comes back within ten minutes, and the list arrives in an update that names the same people | The count stays `None` until an update with a different whole list arrives. The report ends with `seen before`. |
| An invitation, member update or list is unreadable | An invitation is ignored. After an unreadable update, or an answer that lists someone without a readable ID, the count is `None`. An answer with another unreadable shape counts as one without a list. |
| The grid refuses the accept or does not answer | `Joined(Err(Unavailable))`. She can accept again. |
| She leaves during the accept | `Joined(Err(Closed))` at once. The grid hears that she left after it answers. |
| The conference closes, or she leaves, during a send | The send still gets its one result. |
| The conference closes during the accept, and someone invites her again before the grid answers | She leaves the old one, then the new invitation is sorted. |
| Logout or a crash during an accept or a send | One result for each, then one closing event |
| A teleport | She stays in the conference. A waiting line is `Unconfirmed`. A waiting invitation is sorted in the new region. |

- A line that arrives both as an invitation and as a message within ten seconds is reported once. The same line on one path twice is two lines.
- A line spoken while she joins is reported after `Joined(Ok(()))`.
- Entering, leaving and entering again counts once. A member update that arrives during the accept beats the list in the answer.
- Without listening for region events, nothing is asked and nobody can invite her.

## The stand-in server

OpenSimulator has no conferences and the disposable region has no groups. `scripts/test-conference` therefore runs the [example program](../../../../crates/vesper-engine/examples/conference.rs) against its own HTTPS and UDP server. The program signs in unattended, asks for no region and has no terminal. The script reads every packet and request itself and checks these steps.

1. A conference, a group chat and an odd invitation arrive before the group list. The program shows nothing until the list arrives. It then joins the conference only and reports the odd one as `Unclear`.
2. Ben speaks. The program answers with his name and the number of listeners. It ignores the echo of its own line.
3. Dee enters and speaks, and the next answer has the new count.
4. The same invitations and the latest member update arrive again under new numbers. Nothing happens.
5. The conference closes while a line is waiting. The line still gets its one result.
6. Ben invites her again, twice. The first time the answer has no list, and a member update in the form of the recorded event gives the count. She leaves once when asked and once by signing out. Each time the server must receive the leave before anything else.
7. Each join prints one `MemberReport`, and one more when the first member update arrives.
8. The output at trace level contains no name, text, ID, address, password or hash.

## Protocol evidence and limits

Second Life's documentation settles little of this. The engine was written from the sources below, and no code comes from them.

- The [ImprovedInstantMessage page](https://wiki.secondlife.com/wiki/ImprovedInstantMessage) gives dialog 17 for a message to a session and 18 for leaving one.
- The [EventQueueGet page](https://wiki.secondlife.com/wiki/EventQueueGet) names the events and leaves their contents empty. The [ChatSessionRequest page](https://wiki.secondlife.com/wiki/ChatSessionRequest) does not describe accepting an invitation.
- The [message template](https://github.com/secondlife/master-message-template/blob/master/message_template.msg) describes `AgentDataUpdateRequest` as asking for an update without changing anything.
- The fields and the accept request come from [LibreMetaverse](https://github.com/cinderblocks/libremetaverse/tree/549a2458fd6579b56f9bfa9375e7da4035916fba) and [node-metaverse](https://github.com/CasperTech/node-metaverse/tree/9c0652c876aa405f1b587912fd8426e99eb9b549), and the event shapes also from [OpenSimulator](https://github.com/opensim/opensim/tree/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d).

- LibreMetaverse's [message source](https://github.com/cinderblocks/libremetaverse/blob/549a2458fd6579b56f9bfa9375e7da4035916fba/LibreMetaverse.Protocol/Messages/LindenMessages.cs#L3627) quotes a recorded `ChatterBoxSessionAgentListUpdates` and calls it the first one after joining. It gives two people as `ENTER`, in both `agent_updates` and `updates`. The next event has a row without a transition.
- [SLNG](https://github.com/ClifHofmann/SLNG/tree/4ab6689e8d9575253051f53a8591c251dbf2666a), an MIT-licensed client, reports from Second Life that lines reached nobody without the region's ID and a one-byte bucket. It sends lines and leaves to the inviter and leaves before it logs out, because the grid kept old members.

These are guesses until someone checks them on Second Life.

| Guess | If it is wrong |
| --- | --- |
| The region answers `AgentDataUpdateRequest` with a complete, current `AgentGroupDataUpdate`, also for an avatar without groups | Every invitation is `Unclear` |
| An invitation to a conference has `from_group` unset | Conferences are `Unclear` |
| The accept request is right | `Unavailable` |
| The list arrives in the answer, or in one member update that also says the avatar entered | The count is always `None` |
| A list that names everyone the engine has heard of names everyone else too | The count is too low until the others speak or an update names them |
| Lines and leaves need the region's ID, a one-byte bucket and the inviter's address | The region acknowledges them and nobody sees them |
| The grid can send one line both as an invitation and as a message, seconds apart | The second of two equal lines can be lost |
| Member updates arrive for everyone who enters or leaves, also after a teleport | The count is wrong |
| Nobody leaves and returns within ten minutes, or they speak when they do | The count is `None` for longer than needed |
| A later conference with the same people has the same ID | Repeats are easier to tell apart than the engine assumes |
| A teleport keeps her in the conference | She stops hearing it and gets no `Ended` |
| The grid keeps an avatar in a conference after logout unless she leaves | The leave at logout is not needed |
| `ForceCloseChatterBoxSession` ends a conference. `ChatterBoxSessionEventReply` reports a failure without ending it. | `Ended` is missing, or she stays in a closed conference |

After a crash, a lost connection or a logout in the moment between two regions, nothing tells the grid that she left. The same holds if she logs out during an accept and the grid lets her in after it handled her leave. A program can avoid that by waiting for `Joined` before it logs out. [Issue 21](https://github.com/vesper-viewer/vesper-engine/issues/21) stays open until someone checks it on Second Life. She may still count as a member, and the grid may not invite her again until the others start a new conference.

An old group list that the region repeats just after the engine asked looks like the answer. If she joined a group since then, a conference with that group's ID could be accepted until the real list arrives, and then she leaves.

None of these checks contacts Second Life.
