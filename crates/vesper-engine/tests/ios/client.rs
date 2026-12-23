// SPDX-License-Identifier: MPL-2.0
use super::{Client, Conversation, Credentials, Event, LoginError, Mode, SendError, lock};
use crate::{CloseReason, Uuid, ios, login};
use std::net::UdpSocket;
use vesper_proto::Message;

#[path = "../support/mod.rs"]
mod support;
use support::{AGENT, WAIT, activate, credentials, grant, logout_reply, receive_reliable, reply};

const SYNTHETIC: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

#[cfg(not(all(target_os = "ios", target_arch = "aarch64", target_abi = "")))]
#[test]
fn host_rejects_device_sign_in_before_entering_login() {
    let (client, _) = Client::new();
    assert!(matches!(
        client.log_in_ios(credentials(), SYNTHETIC, || panic!()),
        Err(LoginError::Request(error)) if error.to_string().contains("physical device")
    ));
}

#[test]
fn challenge_uses_the_same_identity_and_destination_once() {
    let hex = SYNTHETIC.map(|b| format!("{b:02x}")).concat();
    #[cfg(all(
        feature = "ios-login-proof",
        any(target_os = "linux", target_os = "macos")
    ))]
    {
        assert!(ios::ios_login_proof(SYNTHETIC, &hex));
        assert!(!ios::ios_login_proof([1; 16], &hex));
    }
    let mut tokens = ["", "012345"].into_iter();
    let result = ios::authenticate(
        credentials(),
        ios::Route::Device(SYNTHETIC),
        None,
        || true,
        || Ok("012345".into()),
        |url, body| {
            assert_eq!(url, "https://login.agni.lindenlab.com/cgi-bin/login.cgi");
            let xml = roxmltree::Document::parse(&body).unwrap();
            let fields = xml
                .descendants()
                .filter(|n| n.has_tag_name("name"))
                .map(|n| {
                    (
                        n.text().unwrap(),
                        n.next_sibling_element()
                            .unwrap()
                            .first_element_child()
                            .unwrap()
                            .text()
                            .unwrap_or_default(),
                    )
                })
                .collect::<std::collections::HashMap<_, _>>();
            assert_eq!(fields["channel"], "Vesper Viewer iOS");
            assert_eq!(fields["version"], "0.1.0.1");
            assert_eq!(fields["platform"], "ios");
            assert_eq!(fields["platform_string"], "iOS");
            assert_eq!(fields["address_size"], "64");
            assert!(fields["id0"] == hex);
            assert!(fields["token"] == tokens.next().unwrap());
            assert!(fields["mfa_hash"].is_empty());
            assert!(fields["passwd"].starts_with("$1$") && !body.contains("test-only"));
            assert!(!fields.contains_key("mac") && !body.contains("Linux"));
            assert_eq!(fields["agree_to_tos"], "0");
            assert_eq!(fields["read_critical"], "0");
            if fields["token"].is_empty() {
                Err(LoginError::MfaRequired)
            } else {
                // Parse a grant in memory. Never connect to its address.
                let mut response = login::parse_response(&grant("8.8.8.8", 13000), false)?;
                response.inbox.seed = Some("https://example.invalid/seed".into());
                Ok(response)
            }
        },
    );
    let grant = result.unwrap();
    assert!(tokens.next().is_none());
    assert!(grant.inbox.seed.is_none() && grant.inbox.origin.is_none());
}

#[test]
fn no_fallback_identity_or_challenge_loop_or_local_destination() {
    assert!(matches!(
        ios::authenticate(
            credentials(),
            ios::Route::Device([0; 16]),
            None,
            || true,
            || panic!(),
            |_, _| panic!()
        ),
        Err(LoginError::Request(_))
    ));
    let mut sends = 0;
    let repeated = ios::authenticate(
        credentials(),
        ios::Route::Device(SYNTHETIC),
        None,
        || true,
        || Ok("123456".into()),
        |_, _| {
            sends += 1;
            Err(LoginError::MfaRequired)
        },
    );
    assert!(matches!(repeated, Err(LoginError::MfaRequired)));
    assert_eq!(sends, 2);
    let rejected = ios::authenticate(
        credentials(),
        ios::Route::Device(SYNTHETIC),
        None,
        || true,
        || panic!(),
        |_, _| login::parse_response(&grant("127.0.0.1", 13000), false),
    );
    assert!(matches!(rejected, Err(LoginError::InvalidResponse(_))));
}

#[test]
fn cancellation_during_code_prevents_a_second_request() {
    let (client, _) = Client::new();
    let mut sends = 0;
    let result = client.enter(
        Mode::Grid,
        || false,
        || {
            ios::authenticate(
                credentials(),
                ios::Route::Device(SYNTHETIC),
                None,
                || lock(&client.state).session.can_answer_challenge(),
                || {
                    client.log_out();
                    Ok("012345".into())
                },
                |_, _| {
                    sends += 1;
                    Err(LoginError::MfaRequired)
                },
            )
        },
    );
    assert!(matches!(result, Err(LoginError::Cancelled)));
    assert_eq!(sends, 1);
}

// Inject only the result of authorization. The physical device API has no endpoint parameter.
fn region(client: &Client, cancel: bool) -> UdpSocket {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_read_timeout(Some(WAIT)).unwrap();
    let (_, trust) = client
        .enter(
            Mode::Grid,
            || false,
            || {
                if cancel {
                    client.log_out();
                }
                let mut result = login::parse_response(
                    &grant("127.0.0.1", socket.local_addr().unwrap().port()),
                    false,
                )?;
                result.new_trust = Some("fixture".into());
                Ok(result)
            },
        )
        .unwrap();
    assert_eq!(trust.is_none(), cancel);
    socket
}

#[test]
fn late_grant_closes_without_enabling_chat() {
    let (client, events) = Client::new();
    let region = region(&client, true);
    assert_eq!(
        client.send(Conversation::Nearby, "late"),
        Err(SendError::NotActive)
    );
    assert!(matches!(
        receive_reliable(&region).message,
        Message::UseCircuitCode { .. }
    ));
    assert!(matches!(
        receive_reliable(&region).message,
        Message::CompleteAgentMovement { .. }
    ));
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

#[test]
fn connected_chat_keeps_public_and_direct_sends_separate_through_logout() {
    let (client, events) = Client::new();
    let region = activate(region(&client, false), &events);
    let next = || events.recv_timeout(WAIT).unwrap();
    let peer = Uuid::from_u128(3);
    let public = client.send(Conversation::Nearby, "hello").unwrap();
    let chat = receive_reliable(&region);
    assert!(
        matches!(chat.message, Message::ChatFromViewer{channel:0,message,..} if message=="hello")
    );
    reply(&region, 6, Message::PacketAck(vec![chat.sequence]));
    assert_eq!(next(), Event::Acknowledged(public));
    reply(
        &region,
        7,
        Message::ChatFromSimulator {
            from_name: "Test".into(),
            source_id: peer.into_bytes(),
            owner_id: peer.into_bytes(),
            source_type: 1,
            chat_type: 1,
            audible: 1,
            position: [0.; 3],
            message: "hi".into(),
        },
    );
    assert!(
        matches!(next(),Event::Message{conversation:Conversation::Nearby,from,text} if from.id==peer && text=="hi")
    );
    let private = client.send(Conversation::Im(peer), "direct").unwrap();
    let packet = receive_reliable(&region);
    let Message::ImprovedInstantMessage(mut im) = packet.message else {
        panic!()
    };
    assert_eq!(im.to_agent_id, peer.into_bytes());
    assert_eq!(im.message, "direct");
    im.agent.agent_id = peer.into_bytes();
    im.agent.session_id = [0; 16];
    im.message = "answer".into();
    reply(&region, 8, Message::ImprovedInstantMessage(im.clone()));
    im.to_agent_id = AGENT.agent_id;
    reply(&region, 9, Message::ImprovedInstantMessage(im));
    assert!(
        matches!(next(),Event::Message{conversation:Conversation::Im(id),from,text} if id==peer && from.id==peer && text=="answer")
    );
    client.log_out();
    reply(&region, 11, Message::PacketAck(vec![packet.sequence]));
    assert_eq!(next(), Event::Acknowledged(private));
    assert_eq!(
        receive_reliable(&region).message,
        Message::LogoutRequest { agent: AGENT }
    );
    logout_reply(&region);
    assert_eq!(next(), Event::Closed(CloseReason::LoggedOut));
}

#[test]
fn resume_checks_queued_packets_before_declaring_the_region_silent() {
    use std::time::Duration;
    use vesper_proto::Packet;
    let kick = Message::KickUser {
        target_ip: [0; 4],
        target_port: 0,
        agent: AGENT,
        reason: "Region restarting".into(),
    };
    for (message, expected) in [
        (Some(kick), CloseReason::Kicked("Region restarting".into())),
        (Some(Message::CloseCircuit), CloseReason::ClosedBySimulator),
        (None, CloseReason::TimedOut),
    ] {
        let (client, events) = Client::new();
        let _peer = activate(region(&client, false), &events);
        let mut state = lock(&client.state);
        let resumed = crate::clock::now() + Duration::from_secs(600);
        let bytes = message.map(|m| Packet::new(6, m).encode().unwrap());
        state.process(Some(&[0]), resumed);
        state.process(bytes.as_deref(), resumed);
        drop(state);
        assert_eq!(events.try_recv().unwrap(), Event::Closed(expected));
    }
}

#[test]
fn queued_reply_keeps_chat_active_after_a_pause() {
    use std::time::Duration;
    use vesper_proto::Packet;
    let (client, events) = Client::new();
    let peer = activate(region(&client, false), &events);
    let id = client.send(Conversation::Nearby, "before pause").unwrap();
    let packet = receive_reliable(&peer);
    let ack = Packet::new(6, Message::PacketAck(vec![packet.sequence]))
        .encode()
        .unwrap();
    let mut state = lock(&client.state);
    let resumed = crate::clock::now() + Duration::from_secs(600);
    state.process(Some(&ack), resumed);
    let active = state.process(None, resumed).is_some();
    let after = state.send_chat(1, "still here");
    state.process(None, resumed + Duration::from_secs(61));
    drop(state);
    assert_eq!(events.try_recv().unwrap(), Event::Acknowledged(id));
    assert!(active && after.is_ok());
    assert!(matches!(events.try_recv().unwrap(), Event::Unconfirmed(_)));
    assert_eq!(
        events.try_recv().unwrap(),
        Event::Closed(CloseReason::TimedOut)
    );
}

fn trust_reply(value: &str) -> String {
    grant("8.8.8.8", 13000).replace(
        "</struct>",
        &format!(
            "<member><name>mfa_hash</name><value><string>{value}</string></value></member></struct>"
        ),
    )
}

#[test]
fn a_new_challenge_supersedes_saved_trust_and_never_reuses_the_code() {
    for previous in [None, Some("fixture&amp;old"), Some("012345")] {
        let mut first = true;
        let accepted = ios::authenticate(
            credentials(),
            ios::Route::Device(SYNTHETIC),
            previous,
            || true,
            || Ok("012345".into()),
            |endpoint, body| {
                assert_eq!(endpoint, crate::grid::ENDPOINT);
                let expected = if first && previous == Some("fixture&amp;old") {
                    "fixture&amp;amp;old"
                } else {
                    ""
                };
                assert!(body.contains(&format!(
                    "<name>mfa_hash</name><value><string>{expected}</string>"
                )));
                if first {
                    first = false;
                    assert!(!body.contains("012345</string>"));
                    return Err(LoginError::MfaRequired);
                }
                assert!(body.contains("<name>token</name><value><string>012345</string>"));
                login::parse_response(&trust_reply("fixture-new"), true)
            },
        )
        .unwrap();
        assert!(accepted.new_trust.as_deref() == Some("fixture-new"));
    }
}

#[test]
fn no_trust_from_ordinary_login_reuse_invalid_values_or_cancellation() {
    assert!(
        login::parse_response(&trust_reply("fixture"), false)
            .unwrap()
            .new_trust
            .is_none()
    );
    for value in ["", "012345", "bad&#10;value", &"x".repeat(4097)] {
        assert!(
            login::parse_response(&trust_reply(value), true)
                .unwrap()
                .new_trust
                .is_none()
        );
    }
    let reused = ios::authenticate(
        credentials(),
        ios::Route::Device(SYNTHETIC),
        Some("fixture-old"),
        || true,
        || panic!(),
        |_, body| {
            assert!(body.contains("<name>mfa_hash</name><value><string>fixture-old</string>"));
            login::parse_response(&trust_reply("fixture-new"), true)
        },
    )
    .unwrap();
    assert!(reused.new_trust.is_none());
    let pending = std::cell::Cell::new(true);
    let late = ios::authenticate(
        credentials(),
        ios::Route::Device(SYNTHETIC),
        None,
        || pending.get(),
        || Ok("012345".into()),
        |_, body| {
            if !body.contains("012345</string>") {
                return Err(LoginError::MfaRequired);
            }
            pending.set(false);
            login::parse_response(&trust_reply("fixture-new"), true)
        },
    )
    .unwrap();
    assert!(late.new_trust.is_none());
}

#[cfg(all(
    feature = "ios-login-fixture",
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "ios", target_abi = "sim")
    )
))]
#[test]
fn fixture_is_loopback_only_and_never_uses_device_identity() {
    for address in ["127.0.0.1", "8.8.8.8"] {
        let result = ios::authenticate(
            credentials(),
            ios::Route::Fixture(9443),
            Some("fixture"),
            || true,
            || panic!(),
            |url, body| {
                assert_eq!(url, "https://127.0.0.1:9443/");
                assert!(!body.contains("<name>id0") && !body.contains(ios::IOS_CHANNEL));
                assert!(body.contains("<name>mfa_hash</name><value><string>fixture</string>"));
                login::parse_response(&grant(address, 13000), true)
            },
        );
        assert_eq!(result.is_ok(), address == "127.0.0.1");
    }
}
