# Verify friends and offline messages

Use only local synthetic accounts. The supervised sign-in client does not open an inbox.

## Packet and client fixtures

Run from the workspace root.

```sh
cargo test --locked -p vesper-proto --test packets
cargo test --locked -p vesper-engine --test client
```

Compare the five new [wire samples](packets.md) for presence, account names and offline retrieval. Check the following behavior on the loopback server.

- Calling `start_inbox` twice requests stored IMs once. An omitted list differs from an empty list. Closing before acknowledgement produces a separate offline request warning. Start logout with the request still pending. Withhold its acknowledgement and confirm logout. The warning must precede the confirmed logout event.
- The roster excludes self, duplicate and nil IDs. Two friends with the same display name retain separate presence, even when an earlier notification arrives after a newer one. An unrelated ID in a name response or presence notification never creates a friend.
- Name resolution requests only `GetDisplayNames` from the seed. A name service on another port receives no request. Only an account name reply for a listed ID supplies a fallback.
- Hold the first name response across a disconnect. After signing back in, release it and answer the current request with a different label. Only the second label should appear.
- Drop misaddressed, group and typing packets from the stored direct IM stream. Repeating a packet number must not show another line. Repeating the text with new packet numbers must preserve sender order and timestamps, even when two senders have the same name. A stored message from an object owned by the recipient must arrive as an object message. An avatar echo with the same sender ID must stay hidden.

## Two local clients

Run the [ordinary chat check](chat.md) and then `scripts/test-chat --friends`. Each starts and removes a separate isolated region. The second uses the friends build target. It inserts reciprocal rows into the disposable friends database before either avatar signs in. OpenSimulator's [offline module](https://github.com/opensim/opensim/blob/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Region/CoreModules/Avatar/InstantMessage/OfflineMessageModule.cs) calls an in-memory XML store on the container's loopback interface. The test supplies storage only. The simulator reports presence, saves the IMs and sends them back over UDP.

1. Ada sees Ben offline by account name. The pinned [SQLite provider](https://github.com/opensim/opensim/blob/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d/OpenSim/Data/SQLite/SQLiteUserAccountData.cs) cannot look up an uncached name in a batch. Ben sees Ada's display name from the region. Expect one friend each, with the other avatar's exact login ID.
2. Ben signs in, leaves and returns. Check Ada's online and offline events. Two identical IMs sent while Ben is away each produce a system storage notice. Neither notice changes the roster.
3. Ben receives both stored messages from Ada with nonzero timestamps. Sign in again and check for an empty retrieval and no replay. Verify all four sessions went offline and Compose removed its resources.

This checks the local protocol and an ephemeral backing store. It does not establish durable grid storage, live name behavior or Second Life delivery. Those require separately authorized supervised accounts.

## Visible friend pictures

Run `cargo test --locked -p vesper-engine --all-features picture` with no real account or service connection. Use synthetic profiles and loopback hosts. The tests check JPEG signatures and a one-pixel JPEG 2000 codestream. Verify actual decoding separately in the viewer.

### Grid profiles

- Request a visible friend without sending a UDP properties reply. The seed request must include [AgentProfile](https://wiki.secondlife.com/wiki/Current_Sim_Capabilities). Expect a GET on the returned simulator capability with the avatar UUID appended as a path component. Check the [profile fields](https://github.com/secondlife/viewer/blob/20c063d9f94775d9f01e268f9a18e6ebfd356ce3/indra/newview/llavatarpropertiesprocessor.cpp#L279-L307) in an LLSD XML map. Accept UUID or string values for `id` and `sl_image_id`. Ignore `fl_image_id`. Missing, duplicate, nil or mismatched identity data must leave the placeholder.
- With a valid Agni profile the engine requests only the selected texture’s [100×100 JPEG](https://wiki.secondlife.com/wiki/Picture_Service) from `https://picture-service.secondlife.com`. The host receives the texture UUID in the path. The engine sends no avatar name, account credentials, device grant or capability URL. Verify the destination offline. For loopback, serve `/<texture-uuid>/100x100.jpg` on the original origin. Check that redirects and HTML error pages fail and a profile delayed past logout starts no download.
- Ask for a nonfriend via the roster API and expect `NotFriend`. Use `request_im_picture` for a verified restored IM peer without prior traffic. Check the same ID cannot be queued twice and both APIs share the four slots. Confirm the peer stays off the roster.

### Legacy regions

When the seed omits `AgentProfile`, exercise the legacy path. A failed or invalid modern response must never trigger a second lookup through UDP.

- Wait for the roster. Confirm no image is requested automatically. Ask for a visible friend and check the simulator request contains that avatar ID. Only a reply for the signed-in agent and selected avatar supplies the Second Life `image_id`. Ignore the first life image. A missing image leaves a placeholder.
- Keep a profile lookup and chat active during a delayed download. Neither depends on its success. Refuse nonfriends, duplicates and a fifth concurrent request. Deliver an old response after a new login with the same friend. It must never replace the new picture.
- Check both the seed and returned asset capability. Local fixtures stay on the exact login origin. The grid accepts HTTPS on the [Agni simulator hosts](ios-login.md#friend-names) and the exact HTTPS asset CDN root for returned texture capabilities only. The [HTTPS root](https://www.rfc-editor.org/rfc/rfc9110.html#section-4.2.3) accepts an empty path or `/`, with or without the default port `443`. Both resolve to the same fixed address. Reject HTTP, other ports, extra paths, queries and fragments on the CDN. Never log capability URLs or picture bytes.
- The client includes `GetTexture` and `ViewerAsset` in the seed request. The [HTTP texture request](https://wiki.secondlife.com/wiki/HTTP_Texture) carries only the image ID and ordinary HTTP headers. No login credentials, saved grants, redirects or world downloads. Allow up to ten seconds each for metadata, discovery and download. Reject oversized responses and unexpected formats. The engine checks the signature. The app must validate and downsample the image when decoding it.
- Network work already in progress can finish after logout. The engine drops late results and clears pending requests. Hold a download open across logout and sign back in on the same client. Only three more requests can start until the old transfer finishes. Check that its slot then becomes available without a stale picture event. Legacy UDP replies identify the avatar but carry no request number. Two requests for the same avatar on one circuit can share a reply. After a timeout, a delayed reply can supply an older picture to a new lookup for that avatar. Request IDs distinguish completed downloads across logins, but cannot date a UDP reply.

These checks establish no live service or device decoding result.
