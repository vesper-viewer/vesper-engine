# Verify nearby avatars

With the `nearby-avatars` feature, a program sees who is in the avatar's region and roughly where with `Client::nearby_avatars`. `Event::Nearby` tells it who comes and goes. The engine reads reports that every region already sends, so it asks for nothing.

Run these commands on Linux with Python 3, Docker and Docker Compose. Use disposable accounts and local servers only.

```sh
cargo test --locked -p vesper-proto locations
cargo test --locked -p vesper-engine --lib --all-features nearby
cargo test --locked -p vesper-engine --lib --all-features whole_session
scripts/test-chat --nearby
```

After a change to `Session::residence`, also run the [session model](../../verify-session-rules/SKILL.md).

## Unit checks

The [crowd tests](../../../../crates/vesper-engine/src/nearby/tests.rs) feed reports to one region's list. Confirm these results.

| Case | Result |
| --- | --- |
| A raw height of 0 or 255 | The height is `None`. Others are multiples of 4 meters. |
| Listed before the avatar was admitted, or in the first 10 seconds of reports after it | `Appeared` with `arrived: false` |
| First listed after that | `arrived: true` |
| First listed within 10 seconds of a report with 60 or more avatars | `arrived: false`, because such a list may be cut short |
| Missing from every report for 30 seconds | `Left`, with the first report after that. Coming back is a new `Appeared`. |
| Missing for 29 seconds, or missing once with no report after it | No event |
| Many come and go before the avatar is admitted | One `Appeared` for each who is there then |
| A report older than the last one, or with unequal numbers of positions and avatars | Ignored |
| Every report lists 254 new avatars | At most 255 others are kept. Those missing longest get `Left`. |

The [region tests](../../../../crates/vesper-engine/src/client/teleport/tests/nearby.rs) use two scripted regions.

- During a teleport the list stays that of the old region. Reports from the new region wait. On arrival `Teleported` comes first, then the new region's avatars. Late reports from the old region change nothing.
- A refused teleport keeps the list.
- A timeout check that runs while reports are waiting gives nobody up.
- Logout ends the list at once. The next login starts over.

The [packet test](../../../../crates/vesper-proto/tests/packets.rs) uses a hand-written sample. A report that cannot be read is still acknowledged and never ends the session. Its content is not kept. The `whole_session` test looks for IDs and positions in the log, errors and `Debug` output.

## The disposable region

`scripts/test-chat --nearby` takes about a minute after the image is built. The ordinary `scripts/test-chat` ends with the same check. The test moves both avatars with a teleport inside the region, which the engine itself never asks for. Check the transcript for these results.

1. Ada sees Ben arrive. Ben sees that Ada was there first.
2. They stand 50 meters apart. Each must measure 48 to 52, because positions are in whole meters.
3. At 3,000 meters Ben's height is unknown.
4. Ben logs out and returns within 30 seconds. Ada hears nothing. He logs out again, and about 30 seconds later she hears `Left`. He returns and she hears that he arrived.

## Speed

Measure a region of 100 made-up avatars with and without the feature, at least five times each.

```sh
cargo test --locked -p vesper-engine --test client -- --ignored --exact processor_time_in_a_full_region --nocapture
cargo test --locked -p vesper-engine --features nearby-avatars --test client -- --ignored --exact processor_time_in_a_full_region --nocapture
```

It prints the processor time per report and fails above 1% of one core at OpenSimulator's rate. After a change to the receive path, also run `scripts/test-chat --delivery`.

## Protocol evidence and limits

- Linden Lab's [message template](https://github.com/secondlife/master-message-template) defines `CoarseLocationUpdate`. A position has a resolution of one meter. `You` and `Prey` are -1 when they do not apply.
- The height is in units of four meters. In 2012 Linden Lab [announced](https://list-archives.secondlife.com/opensource-dev/2012-January/008553.html) that a region sends 255 for any height above 1,020 meters. It used to send 0.
- OpenSimulator [sends](https://github.com/opensim/opensim/tree/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Region) a report about every 0.45 seconds with at most 60 avatars. It includes the avatar herself and uses 0 for a height of 1,024 meters or more.

Public documentation does not settle the following. Treat each as a guess until a live check.

- How often Second Life reports, and whether it does when nobody moves. If it does not, `Left` comes late.
- Whether the avatar is always in her own list under her own ID.
- How many avatars a report lists in a full region, and which ones are left out.
- Whether the reports are complete within 10 seconds of the first. If not, someone who was there first can have `arrived: true`.
- Whether someone still in the region can be missing for 30 seconds.
- Whether an unknown height is still 255.
- Where a seated avatar is reported. OpenSimulator reports the seat, as the [sitting check](sit.md) shows.

Nothing here has contacted Second Life. How the live service behaves is unverified.
