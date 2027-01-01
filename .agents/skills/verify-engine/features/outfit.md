# Verify the outfit

With the `outfit` feature, a program compares the attachments in the saved outfit with what the region shows on the avatar. `Client::check_outfit` changes nothing. `Client::wear_missing` also asks the region for what is missing. Each gives one `Event::Outfit`.

Run these commands on Linux with Python 3, Docker and Docker Compose. Use disposable accounts and local servers only.

```sh
cargo test --locked -p vesper-proto --lib objects
cargo test --locked -p vesper-engine --lib --all-features outfit
cargo test --locked -p vesper-engine --lib --all-features whole_session
scripts/test-chat --outfit
```

`scripts/test-chat --outfit 38` does the same with 38 attachments.

The region has to report the avatar and her attachments first. [Getting her reported](sit.md#getting-her-reported) says what the engine sends for that, with either feature, and how `Client::avatar_reports` shows what came of it.

## What counts as proof

A piece is **worn** when the region describes an object that names the piece's inventory item and has the avatar as its parent. The name is the object's `AttachItemID`. The parent is the avatar's own number in the region, so the region has to describe her first.

A piece is **missing** only if it is not worn and all of this holds. Otherwise it is **unknown**.

- The region described her at least 10 seconds ago, and at least one attachment on her. While the region's own list of what she wears names more than it has shown, it takes 60 seconds.
- Nothing on her changed for 5 seconds, and the inventory answered at least 5 seconds ago.
- Each attachment on her names its item.
- Every object of hers that the region only mentioned was described when asked, or removed. The engine asks twice, 10 seconds apart.
- No report was unreadable, and there was room to keep all of them.
- The region has not removed her since it first described her.

A check that finds every piece ends at once. Otherwise it ends as soon as the evidence is complete, or after 120 seconds without it. The program can read what was lacking in `Outfit::evidence`.

The [live sign-ins](#protocol-evidence-and-limits) below are the basis for 10 and 5 seconds. The last piece that came by itself was there after 4 seconds, and the longest gap between two was 2 seconds. Each wait is 2.5 times that. Every new piece starts the 5 seconds again, so a slow region gets more time. If the region's list is ahead, a piece is probably on its way, and a program that compares the two would not repair anything.

`Worn::after` is the time from the region's first report of her to its first report of the object on her. A repeated report keeps it, also when it adds the item or changes the attachment point. A piece that comes off and goes back on gets the later time. If it is the same object with the same number and the report of its removal arrives last, it keeps the earlier time. In the next region, or after the region removed her, all times start again. `Display` prints them sorted, for example `Shown after: 0.3, 0.9, 81.2 s.`.

A piece is **gone** if the inventory answered the request for its item without the item. A request that failed leaves it unknown.

## What a repair does

A repair goes on from the last check and asks at once if all of this holds. Otherwise it starts over, reads the inventory again and waits for the evidence above.

- The check was in this region, and no other check or repair began since.
- It ended less than 20 seconds ago with complete evidence and a piece missing.
- The inventory answered for every piece, also if the answer was that it has no such item.
- Nothing on her changed since, and the evidence is still complete.

The repair then uses the saved outfit as that check read it. If the region mentioned objects and never described them, the engine first asks about them again, as above.

It asks for one missing piece at a time with `RezSingleAttachmentFromInv`, at the attachment point where the piece was last worn. The flag `0x80` tells the region to add it to what is there. Each piece gets 10 seconds. After a round over the missing pieces there is a pause of 30 seconds, a second round, 90 seconds, a third round and 20 seconds for late answers. A repair ends early when nothing is missing or when a piece of the saved outfit that it did not ask for comes off. A piece that it did ask for and that comes off again is asked for in the next round, three times in all. It asks for nothing later than 17 minutes after it began. These times are product choices. Second Life publishes none.

Before each request, the engine has the region describe everything that it only mentioned, as above. If an object that could be on her stays undescribed, the repair ends without asking for more.

If the region removes her after it has described her, the engine no longer knows for certain what is on her. Nothing is called missing or asked for until she arrives in a region again, even if she is reported again.

Reports can arrive in another order than the region sent them. Whether a piece is `Missing` depends on the order in which they were sent. After a removal of her, a piece that she wears can still read `Unknown` when the removal arrives last.

A piece can also arrive by itself after she asked for it. She then wears it, and it is not asked for again. If the region adds a second copy, it is one piece in `pieces` and two entries in `worn`. If the region swaps one copy for another, the repair goes on.

An attempt is sent once and never resent by the packet layer. No message that removes an attachment or changes the inventory exists in the engine.

## What is kept

The engine keeps attachments and unidentified candidates for one avatar, never the objects around her. The limits are 256 attachments, 1,024 candidates and 4,096 objects that were announced and not described. Beyond one of them, nothing is called missing. The engine also remembers the numbers of the latest objects that were removed or not on her, 8,192 at most, so that a delayed older report does not count. Beyond that it asks the region about an object again before it believes such a report. A saved outfit with more than 512 entries counts as unreadable.

## Unit checks

The [rules](../../../../crates/vesper-engine/src/outfit/tests.rs) run without a network. The [inventory](../../../../crates/vesper-engine/src/inbox/outfit/tests.rs) has scripted answers. The [client](../../../../crates/vesper-engine/src/client/outfit/tests.rs) and [teleport](../../../../crates/vesper-engine/src/client/teleport/tests/outfit.rs) tests use scripted regions on loopback. Confirm these results.

| Case | Result |
| --- | --- |
| Everything is worn | `Worn` for each, at once |
| One piece is not shown | `Missing` once the evidence is complete |
| During a repair, the region mentions an object of hers and never describes it | Nothing more is asked for. A piece that was not asked for is `Unknown`. |
| It is shown late, before that | `Worn` |
| Pieces keep arriving | Nothing is missing or asked for until 5 seconds after the last one |
| The region first reports her after 40 seconds | The 10 seconds start then |
| The region's list names a piece that it has not shown | It gets up to 60 seconds |
| A missing piece arrives by itself during a repair | `Worn`, and not asked for if it was not its turn yet |
| A piece that was asked for arrives twice, or is swapped for another copy | One piece, `Worn`. The repair goes on. |
| A piece that was asked for comes off again, each time | `CameOff` after three requests |
| A repair right after that check | Asked for at once, without reading the inventory |
| The same, and the region mentioned an object without describing it | It is asked about first. A piece that turns out to be worn is not asked for. |
| A repair 20 seconds after the check, after a change on her, in the next region or without an answer for every piece | It looks again first |
| The region reports nothing until it gets an `AgentUpdate` | `Worn` |
| The avatar, or anything on her, was never reported | `Unknown` after 120 seconds |
| The inventory cannot be read | `pieces: None`. `worn` still lists what is on her. |
| The region says that it cannot attach a piece | `Refused` with its words. IDs, addresses and codes show as `[hidden]`. |
| An alert has words about attaching and about sitting, such as `Cannot attach Sit HUD.`, while a request to sit waits too | It refuses neither. Each ends by its own answer or time limit. |
| The region says nothing | `NoAnswer` after three requests |
| It answers during a pause | `Worn` |
| A piece that was not asked for comes off during a repair | `CameOff`. The repair ends and does not put it back. |
| A link leads to an item that no longer exists | `Gone`. It is never asked for. |
| Two links lead to one item | One piece |
| The saved outfit has clothing, body parts, gestures, animations or folders | Left out |
| Up to four reports arrive in any order | Nothing is `Missing` that would not be in the order sent |
| The region removes her, then reports her again | A piece that was never seen on her and never asked for is `Unknown` for the rest of this visit. The next arrival starts afresh, also in the same region. |
| A large outfit with nothing on her but one piece | Ends within the time limit |
| The program asks again before the result, or during a teleport | `Busy` |
| A teleport, logout, closing region or crash | `interrupted: true` with the last known states, before any `Closed`. Chat, teleports and sitting go on as before. |

The `whole_session` test includes a check and a repair. No item name, item ID or avatar ID may appear in the log or `Debug` output.

## The disposable region

`scripts/test-chat --outfit` fills Ada's saved outfit before the region starts. It has eight boxes, a second link to one of them, a link to an item that does not exist and a shirt. Check the transcript for these results.

1. Ada puts the boxes on and logs out. When she returns, the region puts them back by itself.
2. The check finds eight pieces worn and one gone. The shirt and the second link are not listed.
3. The test takes the third box off. The next check waits until the evidence is complete and reports only that piece missing. Ada and Ben chat.
4. `wear_missing` asks once and the box comes back in less than 5 seconds. The other seven are the same objects as before. Ada and Ben chat.
5. She logs out before the region has saved that change, so the region does not restore the third box next time.
6. The [`outfit` example](#check-an-outfit-by-position) signs in with `--wear`. It reports the third piece missing, asks once and reports it worn. No name or ID is in its output. After each report it prints the line from `avatar_reports`.

The local region cannot show these parts.

- **A refusal or no answer.** OpenSimulator says nothing when it cannot attach a piece. Scripted regions cover both.
- **An attachment that the region believes she wears and does not show.** OpenSimulator ignores a request for such a piece. The result would be `NoAnswer`.
- **The region's own list.** OpenSimulator does not list attachments in `AvatarAppearance`, so `listed` is always `None`.

## Check an outfit by position

The `outfit` example signs in, prints one report and signs out. It prints counts, a numbered line for each piece, the sorted times and the line from `avatar_reports`, never a name or an ID.

```sh
cargo run --locked -p vesper-engine --example outfit \
  --features outfit,region-events,unattended-login -- \
  http://127.0.0.1:9000/ Ada Resident <hash file>
```

The numbers follow the inventory's order. They stay the same between runs while the saved outfit does, as long as the inventory keeps its order. Add `--wear` to ask for what is missing after the first report. `second-life` in place of the address signs in to the live service. That needs the account owner's approval each time.

Compare two numbers in the evidence line. `listed` is the region's own count of what she wears. If it is higher than `listed_and_worn`, treat every `Missing` as doubtful. The example then asks for nothing, even with `--wear`. The example compares only the report it has just printed. `wear_missing` never compares the two, so a program has to do that itself, and a list that arrives later stops nothing. If `listed` is `None`, the report had no such cross-check.

| Report | Meaning |
| --- | --- |
| A piece is `Worn` | The region has it on her. If nobody sees it, the piece itself or how it is drawn is the cause, and asking for it cannot help. |
| `Missing`, then `Worn` with `--wear` | The region did not restore it, and asking works. |
| `Missing`, then `NoAnswer` or `Refused` | The region did not restore it and will not attach it. The program can show the reason of a refusal. |
| `Gone` | The saved outfit points to an item that is no longer there. Save the outfit again in a viewer. |
| The piece is not in the list | The saved outfit does not contain it. |
| `Unknown` | Read the evidence line. It says what the region did not report. |

## Protocol evidence and limits

- Linden Lab's [message template](https://github.com/secondlife/master-message-template) defines `ObjectUpdate`, `ObjectUpdateCompressed`, `ObjectUpdateCached`, `RequestMultipleObjects`, `KillObject`, `RezSingleAttachmentFromInv` and the attachment list in `AvatarAppearance`. It does not define `AttachItemID` or the contents of a compressed update.
- Linden Lab's [Inventory API](https://wiki.secondlife.com/wiki/Inventory_API) and [login protocols](https://wiki.secondlife.com/wiki/Current_login_protocols) pages define the folder and item requests, the link types and `inventory-root`. The page on inventory is from 2013.
- [OpenSimulator](https://github.com/opensim/opensim/tree/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d) and [LibreMetaverse](https://github.com/cinderblocks/libremetaverse), both under BSD licenses, agree on `AttachItemID`, on the attachment point in the object's state and on `0x80`.
- With this feature the engine names `ObjectAnimation` among the services it asks a region for. OpenSimulator leaves out animated attachments for a client that does not. It never uses that service.
- An alert has no field for its subject. The engine takes one as a refusal if it arrives while a piece is asked for and contains a word such as "attach" or "wear". If it also has a word about sitting while a request to sit waits, it counts for neither. An alert that only names a piece, with a word such as "sit" in the name and none about attaching, still counts as a refused seat.
- The iPhone sign-in does not ask for the inventory's root folder. After it, `pieces` is always `None`.

Two kinds of report are not used as evidence. OpenSimulator describes an object in full first. There is no public evidence either way for Second Life.

- A short movement update (`ImprovedTerseObjectUpdate`) about an object that was never described. It says neither whose the object is nor what it came from.
- An object without an attachment point and without an item, described as attached to her number before she is described.

If a region sent only such a report for something on her, the piece could read `Missing`, and a repair could ask for it although she wears it.

A removal of her can also go unnoticed. The region would have to describe her, remove her and describe her again, and the first of these reports would have to arrive after more than 8,192 other objects were removed or not on her. A piece could then read `Missing` and be asked for.

Public documentation does not settle the following. Treat each as a guess until a live check.

- Whether Second Life describes the avatar and her attachments to this engine now. A view of one meter is known to be enough for another client to see its own avatar. Whether it is enough for attachments is unknown. If she is reported and `worn` is empty, widen the view before anything else. Without reports, every piece not shown is `Unknown`.
- Whether `listed` has a value now. The region held it back while the reply to its handshake had no flag.
- Whether 10 and 5 seconds are long enough for a slow region. The `Shown after` lines of live checks help to judge that. A piece that comes after the check is not in its line, only in that of a later report, so one short list does not prove that the waits are long enough.
- Whether the region reports `AttachItemID` for every attachment.
- Whether the region ever sends only one of the two reports above for something that she wears.
- Whether the region always leaves part of the outfit to the viewer. Another viewer's [measured sign-ins](https://github.com/Aurora-Viewer/Aurora-Viewer/pull/1209) had the region put back one object for each attachment point and nothing that was added on top.
- What the region does when asked for a piece that is on its way. No public page says. For scripts, [attaching what is already attached](https://wiki.secondlife.com/wiki/LlAttachToAvatar) does nothing. OpenSimulator ignores the request. The same measured sign-ins had two problems with requests during the region's own restore: many at once were partly refused, and the region took off an object that was added to a point before its own. She waits for quiet and asks for one piece at a time.
- Whether a piece stays on after the repair has ended. If the region takes it off later, only another check shows that.
- How it words a refusal, and whether it uses `AlertMessage`. The engine does not read `AgentAlertMessage`. An unrecognized refusal ends as `NoAnswer`. An alert about something else that mentions wearing or attaching ends the current attempt as `Refused`.

Before the engine sent any `AgentUpdate`, a check on Second Life got no report of the avatar in two minutes. Since then, three sign-ins showed 5 of 8 saved attachments, and a repair put back the other 3 each time. Two of them were timed with the earlier wait of 60 seconds. The last three times are the pieces that were asked for, and they came within about 1.3 seconds.

- `Shown after: 0.0, 2.0, 2.4, 2.8, 4.0, 61.0, 61.1, 61.3 s.`
- `Shown after: 0.0, 0.0, 0.3, 0.3, 0.3, 60.2, 60.4, 60.6 s.`

The same three pieces were missing both times. This version with the shorter waits is unverified there.
