// SPDX-License-Identifier: MPL-2.0
use super::*;
use vesper_engine::{PictureError, SendId};

// Synthetic one-pixel JPEG 2000 codestream. The consumer performs image decoding.
const SAMPLE: &[u8] = &[
    255, 79, 255, 81, 0, 41, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0,
    0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 7, 1, 1, 255, 82, 0, 12, 0, 0, 0, 1, 0, 0, 4, 4, 0, 1,
    255, 92, 0, 4, 64, 64, 255, 100, 0, 37, 0, 1, 67, 114, 101, 97, 116, 101, 100, 32, 98, 121, 32,
    79, 112, 101, 110, 74, 80, 69, 71, 32, 118, 101, 114, 115, 105, 111, 110, 32, 50, 46, 53, 46,
    48, 255, 144, 0, 10, 0, 0, 0, 0, 0, 17, 0, 1, 255, 147, 192, 33, 7, 255, 217,
];

fn online(client: &Client, events: &Receiver<Event>, ids: &[Uuid]) -> (UdpSocket, Server) {
    let (region, server) = inbox_region(client, events, ids);
    assert!(matches!(
        events.recv_timeout(WAIT),
        Ok(Event::Friends(Some(_)))
    ));
    lookup(&server).respond(names(ids, "Shared Name")).unwrap();
    for _ in ids {
        assert!(matches!(
            events.recv_timeout(WAIT),
            Ok(Event::FriendChanged(_))
        ));
    }
    assert!(server.try_recv().unwrap().is_none());
    (region, server)
}

fn logout(client: &Client, events: &Receiver<Event>, region: &UdpSocket) {
    client.log_out();
    assert_eq!(
        receive_reliable(region).message,
        Message::LogoutRequest { agent: AGENT }
    );
    logout_reply(region);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed(CloseReason::LoggedOut)
    );
}

fn ask(client: &Client, server: &Server, region: &UdpSocket, avatar: Uuid) -> SendId {
    let request = client.request_friend_picture(avatar).unwrap();
    let mut seed = server.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(seed.url(), "/CAPS/seed/");
    let mut body = String::new();
    seed.as_reader().read_to_string(&mut body).unwrap();
    assert!(body.contains("<string>GetTexture</string>"));
    assert!(body.contains("<string>ViewerAsset</string>"));
    seed.respond(Response::from_string(format!(
        "<llsd><map><key>GetTexture</key><string>http://{}/image</string></map></llsd>",
        server.server_addr()
    )))
    .unwrap();
    let packet = receive_reliable(region);
    assert_eq!(
        packet.message,
        Message::AvatarPropertiesRequest {
            agent: AGENT,
            avatar_id: avatar.into_bytes()
        }
    );
    reply(region, 0, Message::PacketAck(vec![packet.sequence]));
    request
}

fn answer(region: &UdpSocket, avatar: Uuid, image: Uuid, sequence: u32) {
    let mut p = properties(avatar, "", "");
    p.image_id = image.into_bytes();
    p.first_life_image_id = [0x77; 16];
    reply(region, sequence, Message::AvatarPropertiesReply(p));
}

fn texture(server: &Server, image: Uuid) -> tiny_http::Request {
    let asset = server.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(asset.url(), format!("/image?texture_id={image}"));
    assert!(
        asset
            .headers()
            .iter()
            .any(|h| h.field.equiv("Accept") && h.value == "image/x-j2c")
    );
    assert!(
        !asset
            .headers()
            .iter()
            .any(|h| h.field.equiv("Authorization") || h.field.equiv("Cookie"))
    );
    asset
}

#[test]
fn picture_uses_only_the_selected_friends_sl_image_without_displacing_profile_or_chat() {
    let (client, events) = Client::new();
    let a = Uuid::from_u128(3);
    let b = Uuid::from_u128(4);
    let image = Uuid::from_u128(7);
    assert_eq!(
        client.request_friend_picture(a),
        Err(PictureError::NotActive)
    );
    let (region, server) = online(&client, &events, &[a, b]);
    assert_eq!(
        client.request_friend_picture(image),
        Err(PictureError::NotFriend)
    );
    let profile = client.request_profile(b).unwrap();
    let packet = receive_reliable(&region);
    reply(&region, 0, Message::PacketAck(vec![packet.sequence]));
    let request = ask(&client, &server, &region, a);
    assert_eq!(client.request_friend_picture(a), Err(PictureError::Busy));
    let mut wrong = properties(a, "", "");
    wrong.agent_id = [5; 16];
    wrong.image_id = [6; 16];
    reply(&region, 7, Message::AvatarPropertiesReply(wrong));
    answer(&region, b, Uuid::from_u128(8), 8);
    assert!(
        matches!(events.recv_timeout(WAIT),Ok(Event::Profile{request:id,avatar,result:Ok(_)}) if id==profile && avatar==b)
    );
    answer(&region, a, image, 9);
    let asset = texture(&server, image);
    let chat = client.send(Conversation::Nearby, "still here").unwrap();
    let sent = receive_reliable(&region);
    reply(&region, 10, Message::PacketAck(vec![sent.sequence]));
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Acknowledged(chat)
    );
    asset.respond(Response::from_data(SAMPLE)).unwrap();
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::FriendPicture {
            request,
            avatar: a,
            image: Some(SAMPLE.to_vec())
        }
    );
    reply(&region, 11, Message::CloseCircuit);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed(CloseReason::ClosedBySimulator)
    );
}

#[test]
fn pictures_are_bounded_and_cancelled_on_session_change() {
    let (client, events) = Client::new();
    let ids: Vec<_> = (1..=5).map(Uuid::from_u128).collect();
    let (old, server) = online(&client, &events, &ids);
    for id in &ids[..4] {
        ask(&client, &server, &old, *id);
    }
    assert_eq!(
        client.request_friend_picture(ids[4]),
        Err(PictureError::Busy)
    );
    answer(&old, ids[0], ids[4], 7);
    let delayed = texture(&server, ids[4]);
    answer(&old, ids[1], Uuid::nil(), 8);
    assert!(
        matches!(events.recv_timeout(WAIT),Ok(Event::FriendPicture{avatar,image:None,..}) if avatar==ids[1])
    );
    ask(&client, &server, &old, ids[4]);
    logout(&client, &events, &old);
    let (current, current_server) = online(&client, &events, &ids);
    let request = ask(&client, &current_server, &current, ids[0]);
    delayed.respond(Response::from_data(SAMPLE)).unwrap();
    answer(&current, ids[0], Uuid::nil(), 7);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::FriendPicture {
            request,
            avatar: ids[0],
            image: None
        }
    );
    reply(&current, 11, Message::CloseCircuit);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed(CloseReason::ClosedBySimulator)
    );
}

#[test]
fn downloads_still_in_progress_count_toward_the_client_limit_after_relogin() {
    let (client, events) = Client::new();
    let ids: Vec<_> = (1..=4).map(Uuid::from_u128).collect();
    let (old, server) = online(&client, &events, &ids);
    ask(&client, &server, &old, ids[0]);
    answer(&old, ids[0], ids[1], 7);
    let delayed = texture(&server, ids[1]);
    logout(&client, &events, &old);

    let (current, current_server) = online(&client, &events, &ids);
    for &avatar in &ids[..3] {
        ask(&client, &current_server, &current, avatar);
    }
    assert_eq!(
        client.request_friend_picture(ids[3]),
        Err(PictureError::Busy)
    );
    delayed.respond(Response::from_data(SAMPLE)).unwrap();
    // An old worker frees capacity without publishing into the new session.
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        match client.request_friend_picture(ids[3]) {
            Ok(_) => break,
            Err(PictureError::Busy) if std::time::Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            result => panic!("expected a free picture slot, got {result:?}"),
        }
    }
    reply(&current, 11, Message::CloseCircuit);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed(CloseReason::ClosedBySimulator)
    );
}

#[test]
fn oversized_redirected_and_non_image_responses_leave_the_placeholder() {
    let (client, events) = Client::new();
    let a = Uuid::from_u128(3);
    let image = Uuid::from_u128(6);
    let (region, server) = online(&client, &events, &[a]);
    let mut oversized = SAMPLE.to_vec();
    oversized.resize(2 * 1024 * 1024 + 1, 0);
    let other = Server::http("127.0.0.1:0").unwrap();
    for (i, response) in [
        Response::from_data(oversized),
        Response::from_data(b"not an image"),
        Response::from_data(SAMPLE)
            .with_status_code(302)
            .with_header(
                tiny_http::Header::from_bytes(
                    "Location",
                    format!("http://{}/other", other.server_addr()),
                )
                .unwrap(),
            ),
    ]
    .into_iter()
    .enumerate()
    {
        let request = ask(&client, &server, &region, a);
        answer(&region, a, image, 7 + u32::try_from(i).unwrap());
        let _ = texture(&server, image).respond(response);
        assert_eq!(
            events.recv_timeout(WAIT).unwrap(),
            Event::FriendPicture {
                request,
                avatar: a,
                image: None
            }
        );
    }
    assert!(other.try_recv().unwrap().is_none());
    reply(&region, 11, Message::CloseCircuit);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed(CloseReason::ClosedBySimulator)
    );
}

fn profile_request(server: &Server, avatar: Uuid) -> tiny_http::Request {
    let mut seed = server
        .recv_timeout(WAIT)
        .unwrap()
        .expect("missing profile capability request");
    assert_eq!(seed.url(), "/CAPS/seed/");
    let mut body = String::new();
    seed.as_reader().read_to_string(&mut body).unwrap();
    assert!(body.contains("<string>AgentProfile</string>"));
    seed.respond(Response::from_string(format!(
        "<llsd><map><key>AgentProfile</key><uri>http://{}/cap/profile/</uri>\
         <key>ViewerAsset</key><string>http://{}/unused</string></map></llsd>",
        server.server_addr(),
        server.server_addr()
    )))
    .unwrap();
    let request = server.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(request.url(), format!("/cap/profile/{avatar}"));
    assert!(
        request
            .headers()
            .iter()
            .any(|h| h.field.equiv("Accept") && h.value == "application/llsd+xml")
    );
    request
}

fn profile(avatar: Uuid, image: Uuid) -> String {
    format!(
        "<llsd><map><key>id</key><uuid>{avatar}</uuid>\
    <key>fl_image_id</key><uuid>{}</uuid><key>sl_image_id</key><uuid>{image}</uuid></map></llsd>",
        Uuid::from_u128(55)
    )
}

#[test]
fn picture_uses_agent_profile_without_waiting_for_legacy_metadata() {
    let (client, events) = Client::new();
    let friend = Uuid::from_u128(3);
    let image = Uuid::from_u128(7);
    let (region, server) = online(&client, &events, &[friend]);
    let request = client.request_friend_picture(friend).unwrap();
    profile_request(&server, friend)
        .respond(Response::from_string(profile(friend, image)))
        .unwrap();
    let thumbnail = server.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(thumbnail.url(), format!("/{image}/100x100.jpg"));
    let jpeg = [0xff, 0xd8, 0xff, 0xe0, 0xff, 0xd9];
    thumbnail.respond(Response::from_data(jpeg)).unwrap();
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::FriendPicture {
            request,
            avatar: friend,
            image: Some(jpeg.to_vec())
        }
    );
    logout(&client, &events, &region);
}

#[test]
fn restored_direct_peer_uses_the_same_picture_limit_without_joining_the_roster() {
    let (client, events) = Client::new();
    let peer = Uuid::from_u128(25);
    assert_eq!(
        client.request_im_picture(peer),
        Err(PictureError::NotActive)
    );
    let friend = Uuid::from_u128(3);
    let (region, server) = online(&client, &events, &[friend]);
    for id in [Uuid::nil(), Uuid::from_bytes(AGENT.agent_id)] {
        assert_eq!(
            client.request_im_picture(id),
            Err(PictureError::Unavailable)
        );
    }
    assert_eq!(
        client.request_friend_picture(peer),
        Err(PictureError::NotFriend)
    );
    let request = client.request_im_picture(peer).unwrap();
    let profile_request = profile_request(&server, peer);
    assert_eq!(client.request_im_picture(peer), Err(PictureError::Busy));
    let mut held = Vec::new();
    for p in 26..29 {
        client.request_im_picture(Uuid::from_u128(p)).unwrap();
        held.push(server.recv_timeout(WAIT).unwrap().unwrap());
    }
    assert_eq!(
        client.request_friend_picture(friend),
        Err(PictureError::Busy)
    );
    let image = Uuid::from_u128(7);
    profile_request
        .respond(Response::from_string(profile(peer, image)))
        .unwrap();
    let jpeg = [0xff, 0xd8, 0xff, 0xe0, 0xff, 0xd9];
    let thumbnail = server.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(thumbnail.url(), format!("/{image}/100x100.jpg"));
    thumbnail.respond(Response::from_data(jpeg)).unwrap();
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::FriendPicture {
            request,
            avatar: peer,
            image: Some(jpeg.to_vec())
        }
    );
    assert_eq!(
        client.request_friend_picture(peer),
        Err(PictureError::NotFriend)
    );
    logout(&client, &events, &region);
    drop(held);
}

#[test]
fn missing_misaddressed_or_ambiguous_profiles_never_trigger_an_asset_request() {
    let (client, events) = Client::new();
    let friend = Uuid::from_u128(3);
    let image = Uuid::from_u128(7);
    let (region, server) = online(&client, &events, &[friend]);
    for xml in [
        profile(image, friend),
        profile(friend, Uuid::nil()),
        profile(friend, image).replace("sl_image_id", "unrelated"),
        profile(friend, image).replace("fl_image_id", "sl_image_id"),
        profile(friend, image).replace("fl_image_id", "id"),
        String::from("<llsd><map/></llsd>"),
    ] {
        let request = client.request_friend_picture(friend).unwrap();
        profile_request(&server, friend)
            .respond(Response::from_string(xml))
            .unwrap();
        assert_eq!(
            events.recv_timeout(WAIT).unwrap(),
            Event::FriendPicture {
                request,
                avatar: friend,
                image: None
            }
        );
        assert!(server.try_recv().unwrap().is_none());
    }
    logout(&client, &events, &region);
}

#[test]
fn delayed_agent_profile_cannot_start_a_download_after_logout() {
    let (client, events) = Client::new();
    let friend = Uuid::from_u128(3);
    let image = Uuid::from_u128(7);
    let (region, server) = online(&client, &events, &[friend]);
    client.request_friend_picture(friend).unwrap();
    let held = profile_request(&server, friend);
    logout(&client, &events, &region);
    let (second, next) = online(&client, &events, &[friend]);
    let request = client.request_friend_picture(friend).unwrap();
    let current = profile_request(&next, friend);
    held.respond(Response::from_string(profile(friend, image)))
        .unwrap();
    current
        .respond(Response::from_string(profile(friend, Uuid::nil())))
        .unwrap();
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::FriendPicture {
            request,
            avatar: friend,
            image: None
        }
    );
    assert!(
        server
            .recv_timeout(Duration::from_millis(100))
            .unwrap()
            .is_none()
    );
    logout(&client, &events, &second);
}

#[test]
fn thumbnail_rejects_redirects_and_error_pages_without_forwarding_credentials() {
    let (client, events) = Client::new();
    let friend = Uuid::from_u128(3);
    let image = Uuid::from_u128(7);
    let (region, server) = online(&client, &events, &[friend]);
    let other = Server::http("127.0.0.1:0").unwrap();
    for response in [
        Response::from_data(b"<html>Unavailable</html>"),
        Response::from_data([0xff, 0xd8, 0xff])
            .with_status_code(302)
            .with_header(
                tiny_http::Header::from_bytes(
                    "Location",
                    format!("http://{}/other", other.server_addr()),
                )
                .unwrap(),
            ),
    ] {
        let request = client.request_friend_picture(friend).unwrap();
        let info = profile_request(&server, friend);
        let private = |r: &tiny_http::Request| {
            r.headers()
                .iter()
                .any(|h| h.field.equiv("Authorization") || h.field.equiv("Cookie"))
        };
        assert!(!private(&info));
        info.respond(Response::from_string(
            profile(friend, image).replace("uuid", "string"),
        ))
        .unwrap();
        let thumbnail = server.recv_timeout(WAIT).unwrap().unwrap();
        assert!(!private(&thumbnail));
        assert_eq!(thumbnail.url(), format!("/{image}/100x100.jpg"));
        let _ = thumbnail.respond(response);
        assert_eq!(
            events.recv_timeout(WAIT).unwrap(),
            Event::FriendPicture {
                request,
                avatar: friend,
                image: None
            }
        );
    }
    assert!(other.try_recv().unwrap().is_none());
    logout(&client, &events, &region);
}
