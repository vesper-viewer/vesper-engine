// SPDX-License-Identifier: MPL-2.0
use std::{net::UdpSocket, sync::mpsc::Receiver, thread, time::Duration};
use tiny_http::{Response, Server};
use vesper_engine::{
    Client, CloseReason, Conversation, Credentials, Event, Heard, LoginError, Profile,
    ProfileError, SendError, Speaker, SpeakerKind, Uuid, Volume,
};
use vesper_proto::{AgentData, AvatarProperties, Message};

mod support;
use support::{
    AGENT, WAIT, activate, credentials, enter_opensim, grant, logout_reply, receive,
    receive_reliable, region_password, reply,
};

fn login(client: &Client, cancel: bool) -> UdpSocket {
    let region = UdpSocket::bind("127.0.0.1:0").unwrap();
    login_with(client, cancel, &region, |_| String::new());
    region
}

fn login_with(
    client: &Client,
    cancel: bool,
    region: &UdpSocket,
    fields: impl FnOnce(u16) -> String,
) {
    let login = Server::http("127.0.0.1:0").unwrap();
    region.set_read_timeout(Some(WAIT)).unwrap();
    let port = region.local_addr().unwrap().port();
    let url = format!("http://{}/", login.server_addr());
    thread::scope(|threads| {
        let attempt = threads.spawn(|| client.log_in(&url, credentials()));
        let mut request = login.recv_timeout(WAIT).unwrap().unwrap();
        let mut body = String::new();
        request.as_reader().read_to_string(&mut body).unwrap();
        assert!(body.contains("A&amp;B"));
        assert!(body.contains("<string>buddy-list</string>"));
        assert!(!body.contains("test-only"));
        assert!(matches!(
            client.log_in(&url, credentials()),
            Err(LoginError::Busy)
        ));
        if cancel {
            client.log_out();
        }
        request
            .respond(Response::from_string(
                grant("127.0.0.1", port)
                    .replace("</struct>", &format!("{}</struct>", fields(port))),
            ))
            .unwrap();
        let person = attempt.join().unwrap().unwrap();
        assert_eq!(person.id, Uuid::from_bytes(AGENT.agent_id));
        assert_eq!(person.name, "A&B Resident");
    });
}

#[test]
fn cancelled_login_opens_and_logs_out_without_waiting_for_an_ack() {
    let (client, events) = Client::new();
    let region = login(&client, true);
    assert_eq!(
        receive_reliable(&region).message,
        Message::UseCircuitCode {
            agent: AGENT,
            circuit_code: u32::MAX
        }
    );
    assert_eq!(
        receive_reliable(&region).message,
        Message::CompleteAgentMovement {
            agent: AGENT,
            circuit_code: u32::MAX
        }
    );
    assert_eq!(
        receive_reliable(&region).message,
        Message::LogoutRequest { agent: AGENT }
    );
    logout_reply(&region);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed(CloseReason::LoggedOut)
    );
}

fn enter() -> (Client, Receiver<Event>, UdpSocket) {
    let (client, events) = Client::new();
    let region = enter_region(&client, &events);
    (client, events, region)
}

fn enter_region(client: &Client, events: &Receiver<Event>) -> UdpSocket {
    activate(login(client, false), events)
}

#[test]
fn accepted_sends_have_individual_outcomes_before_close() {
    let (client, events, region) = enter();
    let next = || events.recv_timeout(WAIT).unwrap();
    let say = |text: &str| client.send(Conversation::Nearby, text);
    assert_eq!(say("no\0zero"), Err(SendError::InvalidText));
    assert_eq!(say(&"🌊".repeat(256)), Err(SendError::TooLong));
    let text = "a".repeat(1023);
    let first = say(&text).unwrap();
    let second = say(&text).unwrap();
    assert_ne!(first, second);
    let packet = receive_reliable(&region);
    assert!(matches!(packet.message, Message::ChatFromViewer { message, .. } if message == text));
    let other = receive_reliable(&region);
    client.log_out();
    assert_eq!(say("late"), Err(SendError::NotActive));
    reply(&region, 6, Message::PacketAck(vec![other.sequence]));
    assert_eq!(next(), Event::Acknowledged(second));
    reply(&region, 7, Message::CloseCircuit);
    assert_eq!(next(), Event::Unconfirmed(first));
    assert_eq!(next(), Event::Closed(CloseReason::ClosedBySimulator));
}

#[test]
fn nearby_chat_says_how_loud_it_was_and_whether_it_was_fully_heard() {
    let (client, events, region) = enter();
    let speaker = Uuid::from_u128(3);
    let visit = client.visit().unwrap();
    let cases = [
        (0, 1, Volume::Whisper, true),
        (1, 1, Volume::Say, true),
        (2, 1, Volume::Shout, true),
        (0, 0, Volume::Whisper, false),
        (1, 0, Volume::Say, false),
        (2, 0, Volume::Shout, false),
        (1, 255, Volume::Say, false),
        (1, 2, Volume::Say, false),
        (3, 1, Volume::Other, true),
        (8, 1, Volume::Other, true),
        (255, 255, Volume::Other, false),
    ];
    for (sequence, (chat_type, audible, volume, fully)) in (6..).zip(cases) {
        let line = format!("kind {chat_type}, audible {audible}");
        reply(
            &region,
            sequence,
            Message::ChatFromSimulator {
                from_name: "Ada Resident".into(),
                source_id: speaker.into_bytes(),
                owner_id: speaker.into_bytes(),
                source_type: 1,
                chat_type,
                audible,
                position: [0.; 3],
                message: line.clone(),
            },
        );
        assert_eq!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Message {
                conversation: Conversation::Nearby,
                from: Speaker {
                    id: speaker,
                    name: "Ada Resident".into(),
                    kind: SpeakerKind::Avatar,
                },
                text: line,
                heard: Some(Heard {
                    volume,
                    fully,
                    visit
                }),
            }
        );
    }
}

#[test]
fn failed_login_releases_the_client_and_never_opens_a_circuit() {
    let (client, events) = Client::new();
    assert!(matches!(
        client.log_in("http://192.0.2.1:9000/", credentials()),
        Err(LoginError::LocalOnly)
    ));
    let server = Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr());
    thread::scope(|threads| {
        for body in ["not XML", "<struct/>"] {
            let attempt = threads.spawn(|| client.log_in(&url, credentials()));
            server
                .recv_timeout(WAIT)
                .unwrap()
                .unwrap()
                .respond(Response::from_string(body))
                .unwrap();
            assert!(matches!(
                attempt.join().unwrap(),
                Err(LoginError::InvalidResponse(_))
            ));
        }
    });
    assert_eq!(
        client.send(Conversation::Nearby, "hello"),
        Err(SendError::NotActive)
    );
    assert!(events.try_recv().is_err());
}

#[test]
#[ignore = "scripts/test-chat supplies the isolated region and disposable account"]
fn cancel_in_region() {
    let credentials = Credentials {
        first_name: "Cal".into(),
        last_name: "Resident".into(),
        password: region_password(),
    };
    let (client, events) = Client::new();
    let gate = Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", gate.server_addr());
    thread::scope(|threads| {
        let attempt = threads.spawn(|| client.log_in(&url, credentials));
        let mut request = gate.recv_timeout(WAIT).unwrap().unwrap();
        let mut body = String::new();
        request.as_reader().read_to_string(&mut body).unwrap();
        client.log_out();
        let response = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .new_agent()
            .post("http://127.0.0.1:9000/")
            .content_type("text/xml")
            .send(body)
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap();
        request.respond(Response::from_string(response)).unwrap();
        let person = attempt.join().unwrap().unwrap();
        println!("Late login for {} ({})", person.name, person.id);
    });
    let closed = events.recv_timeout(Duration::from_secs(10)).unwrap();
    println!("{closed:?}");
    assert!(matches!(
        closed,
        Event::Closed(CloseReason::LoggedOut | CloseReason::LogoutUnconfirmed)
    ));
}

#[test]
#[ignore = "scripts/test-chat --delivery supplies the isolated region and disposable accounts"]
fn delivery_time_in_region() {
    const LIMIT: Duration = Duration::from_millis(5);
    let password = region_password();
    let enter = |name| enter_opensim(name, &password).unwrap();
    let (ada, ada_events, _) = enter("Ada");
    let (ben, ben_events, ben_id) = enter("Ben");
    let mut times = Vec::new();
    for round in 0..400 {
        let to = [Conversation::Nearby, Conversation::Im(ben_id)][round % 2];
        let line = format!("message {round}");
        let sent = std::time::Instant::now();
        ada.send(to, &line).unwrap();
        loop {
            match ben_events.recv_timeout(WAIT).unwrap() {
                Event::Message { text, .. } => {
                    assert_eq!(text, line);
                    break;
                }
                other => assert!(!matches!(other, Event::Closed(_)), "{other:?}"),
            }
        }
        times.push(sent.elapsed());
        thread::sleep(LIMIT);
    }
    for (client, events, sent) in [(ada, ada_events, times.len()), (ben, ben_events, 0)] {
        client.log_out();
        let mut acknowledged = 0;
        loop {
            match events.recv_timeout(WAIT * 2).unwrap() {
                Event::Acknowledged(_) => acknowledged += 1,
                Event::Closed(_) => break,
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(acknowledged, sent);
    }
    times.sort_unstable();
    let [typical, slow, slowest] = [200, 379, 399].map(|index| times[index]);
    println!(
        "Delivered 400 messages. Typical {typical:?}, 95% within {slow:?}, slowest {slowest:?}"
    );
    assert!(slow <= LIMIT, "95% of messages took up to {slow:?}");
}

/// Built by hand so that an engine without this message can run the same measurement.
#[cfg(unix)]
fn full_region_report(sequence: u32) -> Vec<u8> {
    const AVATARS: u8 = 100;
    let mut datagram = vec![0];
    datagram.extend(sequence.to_be_bytes());
    datagram.extend([0, 0xff, 6, AVATARS]);
    for avatar in 0..AVATARS {
        datagram.extend([avatar, sequence as u8, 6]);
    }
    datagram.extend([0, 0, 0xff, 0xff, AVATARS]);
    datagram.extend(AGENT.agent_id);
    for avatar in 1..AVATARS {
        datagram.extend([100 + avatar; 16]);
    }
    datagram
}

#[cfg(unix)]
#[test]
#[ignore = "run it alone, with and without the nearby-avatars feature"]
fn processor_time_in_a_full_region() {
    use rustix::time::{ClockId, clock_gettime};
    const REPORTS: u32 = 2000;
    let engine_time = || {
        let [all, this_thread] = [ClockId::ProcessCPUTime, ClockId::ThreadCPUTime]
            .map(|clock| Duration::try_from(clock_gettime(clock)).unwrap());
        all.checked_sub(this_thread).unwrap()
    };
    let (client, events, region) = enter();
    let before = engine_time();
    for number in 0..REPORTS {
        region.send(&full_region_report(100 + number)).unwrap();
        thread::sleep(Duration::from_millis(5));
    }
    let last = Message::StartPingCheck {
        ping_id: 7,
        oldest_unacked: 0,
    };
    reply(&region, 100 + REPORTS, last);
    while receive(&region).message != (Message::CompletePingCheck { ping_id: 7 }) {}
    let used = engine_time().checked_sub(before).unwrap();
    let each = used / REPORTS;
    let share = each.as_secs_f64() * 2.2 * 100.;
    println!("{each:?} per report, {share:.4}% of one core at 2.2 reports per second");
    assert!(share < 1.);

    #[cfg(feature = "nearby-avatars")]
    {
        let nearby = client.nearby_avatars().unwrap();
        assert_eq!(nearby.others.len(), 99);
        let row = (99 + REPORTS) as u8;
        assert!(nearby.others.iter().all(|other| other.position.y == row));
        assert_eq!(events.try_iter().count(), 99);
    }
    #[cfg(not(feature = "nearby-avatars"))]
    assert_eq!(events.try_iter().count(), 0);
    drop(client);
}

fn properties(avatar: Uuid, about: &str, born_on: &str) -> AvatarProperties {
    AvatarProperties {
        agent_id: AGENT.agent_id,
        avatar_id: avatar.into_bytes(),
        about: about.into(),
        born_on: born_on.into(),
        image_id: [0; 16],
        first_life_image_id: [0; 16],
        partner_id: [0; 16],
        first_life_about: String::new(),
        profile_url: String::new(),
        charter_member: Vec::new(),
        flags: 0,
    }
}

#[test]
fn only_the_selected_avatar_completes_a_profile_request() {
    let (client, events, region) = enter();
    let next = || events.recv_timeout(WAIT).unwrap();
    let a = Uuid::from_bytes([3; 16]);
    let b = Uuid::from_bytes([4; 16]);
    let ask = |avatar: Uuid| {
        let id = client.request_profile(avatar).unwrap();
        let packet = receive_reliable(&region);
        assert_eq!(
            packet.message,
            Message::AvatarPropertiesRequest {
                agent: AGENT,
                avatar_id: avatar.into_bytes()
            }
        );
        reply(&region, 0, Message::PacketAck(vec![packet.sequence]));
        id
    };
    let first = ask(a);
    let second = ask(b);
    assert_ne!(first, second);
    assert_eq!(
        next(),
        Event::Profile {
            request: first,
            avatar: a,
            result: Err(ProfileError::Superseded)
        }
    );
    reply(
        &region,
        6,
        Message::AvatarPropertiesReply(properties(a, "stale", "")),
    );
    let mut wrong = properties(b, "for another viewer", "");
    wrong.agent_id = [9; 16];
    reply(&region, 7, Message::AvatarPropertiesReply(wrong));
    reply(
        &region,
        8,
        Message::AvatarPropertiesReply(properties(b, "  Builds boats 🌊  ", "1/2/2020")),
    );
    assert_eq!(
        next(),
        Event::Profile {
            request: second,
            avatar: b,
            result: Ok(Profile {
                about: Some("Builds boats 🌊".into()),
                born_on: Some("1/2/2020".into())
            })
        }
    );
    reply(
        &region,
        9,
        Message::AvatarPropertiesReply(properties(b, "duplicate", "")),
    );
    let third = ask(a);
    reply(
        &region,
        11,
        Message::AvatarPropertiesReply(properties(a, "", "   ")),
    );
    assert_eq!(
        next(),
        Event::Profile {
            request: third,
            avatar: a,
            result: Ok(Profile {
                about: None,
                born_on: None
            })
        }
    );
    let pending = ask(b);
    client.log_out();
    assert_eq!(
        next(),
        Event::Profile {
            request: pending,
            avatar: b,
            result: Err(ProfileError::Closed)
        }
    );
    reply(
        &region,
        12,
        Message::AvatarPropertiesReply(properties(b, "too late", "")),
    );
    assert!(matches!(
        receive_reliable(&region).message,
        Message::LogoutRequest { .. }
    ));
    logout_reply(&region);
    assert_eq!(next(), Event::Closed(CloseReason::LoggedOut));
    assert_eq!(client.request_profile(a), Err(SendError::NotActive));
}

#[test]
fn a_lost_profile_request_does_not_report_a_lost_chat_message() {
    let (client, events, region) = enter();
    let avatar = Uuid::from_bytes([5; 16]);
    let request = client.request_profile(avatar).unwrap();
    assert_eq!(
        events.recv_timeout(Duration::from_secs(8)).unwrap(),
        Event::Profile {
            request,
            avatar,
            result: Err(ProfileError::Unavailable)
        }
    );
    reply(&region, 6, Message::CloseCircuit);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed(CloseReason::ClosedBySimulator)
    );
}

#[test]
fn signing_back_in_does_not_revive_a_profile_request() {
    let (client, events, old) = enter();
    let next = || events.recv_timeout(WAIT).unwrap();
    let avatar = Uuid::from_bytes([7; 16]);
    let first = client.request_profile(avatar).unwrap();
    let packet = receive_reliable(&old);
    reply(&old, 6, Message::PacketAck(vec![packet.sequence]));
    client.log_out();
    assert_eq!(
        next(),
        Event::Profile {
            request: first,
            avatar,
            result: Err(ProfileError::Closed)
        }
    );
    assert!(matches!(
        receive_reliable(&old).message,
        Message::LogoutRequest { .. }
    ));
    logout_reply(&old);
    assert_eq!(next(), Event::Closed(CloseReason::LoggedOut));

    let current = enter_region(&client, &events);
    let second = client.request_profile(avatar).unwrap();
    assert_ne!(first, second);
    let packet = receive_reliable(&current);
    reply(&current, 6, Message::PacketAck(vec![packet.sequence]));
    old.connect(current.peer_addr().unwrap()).unwrap();
    reply(
        &old,
        7,
        Message::AvatarPropertiesReply(properties(avatar, "old", "")),
    );
    reply(
        &current,
        8,
        Message::AvatarPropertiesReply(properties(avatar, "current", "")),
    );
    assert_eq!(
        next(),
        Event::Profile {
            request: second,
            avatar,
            result: Ok(Profile {
                about: Some("current".into()),
                born_on: None
            })
        }
    );
    reply(&current, 9, Message::CloseCircuit);
    assert_eq!(next(), Event::Closed(CloseReason::ClosedBySimulator));
}

#[test]
fn only_local_endpoints_can_open_a_circuit() {
    let (client, events) = Client::new();
    for url in [
        "https://192.0.2.1:443/",
        "https://example.invalid:443/",
        "https://127.0.0.1:443@192.0.2.1:443/",
        "https://127.0.0.1:443/?next=elsewhere",
        "ftp://127.0.0.1:9000/",
    ] {
        assert!(matches!(
            client.log_in(url, credentials()),
            Err(LoginError::LocalOnly)
        ));
    }
    let server = Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr());
    thread::scope(|threads| {
        let attempt = threads.spawn(|| client.log_in(&url, credentials()));
        let request = server.recv_timeout(WAIT).unwrap().unwrap();
        request
            .respond(Response::from_string(grant("192.0.2.1", 9000)))
            .unwrap();
        assert!(matches!(
            attempt.join().unwrap(),
            Err(LoginError::LocalOnly)
        ));
    });
    assert!(events.try_recv().is_err());
}

#[test]
fn http_never_prompts_or_follows_a_challenge() {
    let (client, events) = Client::new();
    let server = Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr());
    let challenge = r#"<member><name>login</name><value>false</value></member>
        <member><name>reason</name><value>mfa_challenge</value></member>"#;
    thread::scope(|threads| {
        for (case, fields) in [
            ("challenge", challenge.to_owned()),
            ("duplicate", challenge.repeat(2)),
            (
                "failure",
                r#"<member><name>login</name><value>false</value></member>
                <member><name>reason</name><value>private-marker</value></member>
                <member><name>message</name><value>private-marker</value></member>"#
                    .to_owned(),
            ),
            (
                "redirect",
                r#"<member><name>login</name><value>indeterminate</value></member>
                <member><name>next_url</name><value>private-marker</value></member>"#
                    .to_owned(),
            ),
        ] {
            let attempt = threads.spawn(|| {
                client.log_in_with_mfa(&url, credentials(), || panic!("unexpected prompt"))
            });
            let request = server.recv_timeout(WAIT).unwrap().unwrap();
            request.respond(Response::from_string(format!(
                "<methodResponse><params><param><value><struct>{fields}</struct></value></param></params></methodResponse>"
            ))).unwrap();
            let error = attempt.join().unwrap().unwrap_err();
            assert!(!format!("{error} {error:?}").contains("private-marker"));
            match case {
                "challenge" => assert!(matches!(error, LoginError::MfaRequiresHttps)),
                "failure" => assert!(matches!(error, LoginError::Rejected { .. })),
                _ => assert!(matches!(error, LoginError::InvalidResponse(_))),
            }
            assert!(server.try_recv().unwrap().is_none());
            assert!(events.try_recv().is_err());
        }
    });
}

#[test]
fn cancellation_after_password_stops_rehearsal_before_connecting() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let result = vesper_engine::rehearse_login(
        server.local_addr().unwrap().port().try_into().unwrap(),
        credentials(),
        || true,
        || panic!("unexpected prompt"),
    );
    assert!(matches!(result, Err(LoginError::Cancelled)));
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

fn inbox_region(client: &Client, events: &Receiver<Event>, ids: &[Uuid]) -> (UdpSocket, Server) {
    // The seed capability and the UDP circuit must share the advertised port.
    let (region, server) = loop {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        match UdpSocket::bind(listener.local_addr().unwrap()) {
            Ok(region) => break (region, Server::from_listener(listener, None).unwrap()),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => continue,
            Err(error) => panic!("binding the region socket failed: {error}"),
        }
    };
    login_with(client, false, &region, |port| {
        let buddies: String = ids
            .iter()
            .map(|id| {
                format!(
                    "<value><struct><member><name>buddy_id</name>\
                <value><string>{id}</string></value></member></struct></value>"
                )
            })
            .collect();
        format!(
            "<member><name>buddy-list</name><value><array><data>{buddies}</data></array></value></member><member><name>seed_capability</name><value>http://127.0.0.1:{port}/CAPS/seed/</value></member>"
        )
    });
    let region = activate(region, events);
    client.start_inbox().unwrap();
    client.start_inbox().unwrap();
    let fetch = receive_reliable(&region);
    assert_eq!(fetch.message, Message::RetrieveInstantMessages(AGENT));
    reply(&region, 6, Message::PacketAck(vec![fetch.sequence]));
    (region, server)
}

fn lookup(server: &Server) -> tiny_http::Request {
    let mut seed = server.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(seed.url(), "/CAPS/seed/");
    let mut request = String::new();
    seed.as_reader().read_to_string(&mut request).unwrap();
    assert_eq!(
        request,
        if cfg!(feature = "outfit") {
            "<llsd><array><string>GetDisplayNames</string><string>ObjectAnimation</string></array></llsd>"
        } else {
            "<llsd><array><string>GetDisplayNames</string></array></llsd>"
        }
    );
    seed.respond(Response::from_string(format!(
        "<llsd><map><key>GetDisplayNames</key><string>http://{}/names</string></map></llsd>",
        server.server_addr()
    )))
    .unwrap();
    server.recv_timeout(WAIT).unwrap().unwrap()
}

fn names(ids: &[Uuid], name: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let rows: String = ids
        .iter()
        .map(|id| {
            format!(
                "<map><key>id</key><uuid>{id}</uuid>\
            <key>display_name</key><string>{name}</string></map>"
            )
        })
        .collect();
    Response::from_string(format!(
        "<llsd><map><key>agents</key><array>{rows}</array></map></llsd>"
    ))
}

#[test]
fn same_names_and_reordered_presence_stay_with_the_right_friend() {
    use vesper_engine::Friend;
    let (client, events) = Client::new();
    assert_eq!(client.start_inbox(), Err(SendError::NotActive));
    let next = || events.recv_timeout(WAIT).unwrap();
    let a = Uuid::from_u128(3);
    let b = Uuid::from_u128(4);
    let stranger = Uuid::from_u128(5);
    let (region, server) = inbox_region(
        &client,
        &events,
        &[b, a, a, Uuid::nil(), Uuid::from_bytes(AGENT.agent_id)],
    );
    let friend = |id, online, display_name: Option<&str>| Friend {
        id,
        online,
        account_name: None,
        display_name: display_name.map(str::to_owned),
    };
    assert_eq!(
        next(),
        Event::Friends(Some(vec![friend(a, false, None), friend(b, false, None)]))
    );
    let request = lookup(&server);
    assert_eq!(request.url(), format!("/names?ids={a}&ids={b}"));
    reply(
        &region,
        12,
        Message::OnlineNotification(vec![a.into_bytes(), stranger.into_bytes()]),
    );
    assert_eq!(next(), Event::FriendChanged(friend(a, true, None)));
    reply(
        &region,
        15,
        Message::OnlineNotification(vec![a.into_bytes()]),
    );
    reply(
        &region,
        14,
        Message::OfflineNotification(vec![a.into_bytes()]),
    );
    reply(
        &region,
        13,
        Message::OnlineNotification(vec![b.into_bytes()]),
    );
    assert_eq!(next(), Event::FriendChanged(friend(b, true, None)));
    request.respond(names(&[stranger, b, a], "同名")).unwrap();
    for id in [b, a] {
        assert_eq!(next(), Event::FriendChanged(friend(id, true, Some("同名"))));
    }
    reply(
        &region,
        16,
        Message::OfflineNotification(vec![a.into_bytes()]),
    );
    assert_eq!(next(), Event::FriendChanged(friend(a, false, Some("同名"))));
    client.log_out();
    assert_eq!(
        receive_reliable(&region).message,
        Message::LogoutRequest { agent: AGENT }
    );
    logout_reply(&region);
    assert_eq!(next(), Event::Closed(CloseReason::LoggedOut));
}

#[test]
fn delayed_names_do_not_cross_relogin_and_only_addressed_offline_ims_arrive() {
    use vesper_engine::{Speaker, SpeakerKind};
    let (client, events) = Client::new();
    let peer = Uuid::from_u128(3);
    let next = || events.recv_timeout(WAIT).unwrap();
    let (old, first) = inbox_region(&client, &events, &[peer]);
    let snapshot = next();
    let delayed = lookup(&first);
    reply(&old, 7, Message::CloseCircuit);
    assert_eq!(next(), Event::Closed(CloseReason::ClosedBySimulator));
    let (region, second) = inbox_region(&client, &events, &[peer]);
    assert_eq!(next(), snapshot);
    delayed.respond(names(&[peer], "Old")).unwrap();
    lookup(&second).respond(names(&[peer], "New")).unwrap();
    assert!(
        matches!(next(),Event::FriendChanged(f) if f.id==peer && f.display_name.as_deref()==Some("New") && !f.online)
    );
    let message = vesper_proto::InstantMessage {
        agent: AgentData {
            agent_id: peer.into_bytes(),
            session_id: [0; 16],
        },
        from_group: false,
        to_agent_id: AGENT.agent_id,
        parent_estate_id: 0,
        region_id: [0; 16],
        position: [0.; 3],
        offline: 1,
        dialog: 0,
        id: [9; 16],
        timestamp: 123,
        from_agent_name: "Ada Resident".into(),
        message: "Same".into(),
        binary_bucket: vec![],
        estate: None,
    };
    let send = |seq, im| reply(&region, seq, Message::ImprovedInstantMessage(im));
    send(
        7,
        vesper_proto::InstantMessage {
            to_agent_id: [8; 16],
            ..message.clone()
        },
    );
    send(
        8,
        vesper_proto::InstantMessage {
            from_group: true,
            ..message.clone()
        },
    );
    send(
        9,
        vesper_proto::InstantMessage {
            dialog: 41,
            ..message.clone()
        },
    );
    let other = Uuid::from_u128(4);
    for (seq, sender) in [(11, peer), (11, peer), (12, other), (13, peer)] {
        let mut line = message.clone();
        line.agent.agent_id = sender.into_bytes();
        send(seq, line);
    }
    for sender in [peer, other, peer] {
        assert_eq!(
            next(),
            Event::OfflineMessage {
                from: Speaker {
                    id: sender,
                    name: "Ada Resident".into(),
                    kind: SpeakerKind::Avatar
                },
                timestamp: 123,
                text: "Same".into()
            }
        );
    }
    let mut own = message;
    own.agent.agent_id = AGENT.agent_id;
    send(14, own.clone());
    own.dialog = 19;
    own.from_agent_name = "Mailbox".into();
    send(15, own);
    reply(&region, 16, Message::CloseCircuit);
    assert_eq!(
        next(),
        Event::OfflineMessage {
            from: Speaker {
                id: Uuid::from_bytes(AGENT.agent_id),
                name: "Mailbox".into(),
                kind: SpeakerKind::Object
            },
            timestamp: 123,
            text: "Same".into(),
        }
    );
    assert_eq!(next(), Event::Closed(CloseReason::ClosedBySimulator));
}

#[test]
fn names_stay_on_the_region_origin_and_missing_labels_fall_back_by_id() {
    let (client, events) = Client::new();
    let next = || events.recv_timeout(WAIT).unwrap();
    let id = Uuid::from_u128(23);
    let (region, server) = inbox_region(&client, &events, &[id]);
    assert!(matches!(next(),Event::Friends(Some(list)) if list.len()==1));
    let other = Server::http("127.0.0.1:0").unwrap();
    server
        .recv_timeout(WAIT)
        .unwrap()
        .unwrap()
        .respond(Response::from_string(format!(
            "<llsd><map><key>GetDisplayNames</key><string>http://{}/names</string></map></llsd>",
            other.server_addr()
        )))
        .unwrap();
    let fallback = receive_reliable(&region);
    assert_eq!(
        fallback.message,
        Message::UuidNameRequest(vec![id.into_bytes()])
    );
    assert!(other.try_recv().unwrap().is_none());
    reply(&region, 7, Message::PacketAck(vec![fallback.sequence]));
    reply(
        &region,
        8,
        Message::UuidNameReply(vec![
            ([8; 16], "Unlisted".into(), "Resident".into()),
            (id.into_bytes(), "Alex".into(), "Resident".into()),
        ]),
    );
    assert!(
        matches!(next(), Event::FriendChanged(f) if f.id==id && f.account_name.as_deref()==Some("Alex Resident") && f.display_name.is_none())
    );
    reply(&region, 9, Message::CloseCircuit);
    assert_eq!(next(), Event::Closed(CloseReason::ClosedBySimulator));
}

#[test]
fn absent_and_empty_rosters_differ_and_failed_retrieval_is_visible() {
    let (client, events, region) = enter();
    let next = || events.recv_timeout(WAIT).unwrap();
    client.start_inbox().unwrap();
    assert_eq!(next(), Event::Friends(None));
    assert_eq!(
        receive_reliable(&region).message,
        Message::RetrieveInstantMessages(AGENT)
    );
    reply(&region, 9, Message::CloseCircuit);
    assert_eq!(next(), Event::OfflineRequestUnconfirmed);
    assert_eq!(next(), Event::Closed(CloseReason::ClosedBySimulator));
    let (region, _server) = inbox_region(&client, &events, &[]);
    assert_eq!(next(), Event::Friends(Some(vec![])));
    reply(&region, 9, Message::CloseCircuit);
    assert_eq!(next(), Event::Closed(CloseReason::ClosedBySimulator));
}

#[test]
fn logout_reports_an_unconfirmed_offline_request_before_the_reply() {
    let (client, events, region) = enter();
    client.start_inbox().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Friends(None));
    let fetch = receive_reliable(&region);
    assert_eq!(fetch.message, Message::RetrieveInstantMessages(AGENT));
    client.log_out();
    loop {
        let packet = receive_reliable(&region);
        if packet.sequence != fetch.sequence {
            assert_eq!(packet.message, Message::LogoutRequest { agent: AGENT });
            break;
        }
    }
    logout_reply(&region);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::OfflineRequestUnconfirmed
    );
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed(CloseReason::LoggedOut)
    );
}

#[path = "client/pictures.rs"]
mod pictures;
