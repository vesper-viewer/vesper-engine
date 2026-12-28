// SPDX-License-Identifier: MPL-2.0
use super::{
    Client, Conversation, Crash, Credentials, Event, LoginError, PictureError, ProfileError,
    SendError, Uuid, lock,
};
use crate::CloseReason;
use std::{
    net::UdpSocket,
    sync::mpsc::{Receiver, RecvTimeoutError},
    thread,
    time::Duration,
};
use tiny_http::{Response, Server};
use vesper_proto::Message;

#[path = "../../tests/support/mod.rs"]
mod support;
use support::{AGENT, WAIT, activate, credentials, grant, logout_reply, receive_reliable, reply};

const CRASHES: [Crash; 2] = [Crash::Waiting, Crash::Reading];
const QUIET: Duration = Duration::from_millis(300);

fn log_in(client: &Client) -> UdpSocket {
    let region = UdpSocket::bind("127.0.0.1:0").unwrap();
    region.set_read_timeout(Some(WAIT)).unwrap();
    let port = region.local_addr().unwrap().port();
    let server = Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.server_addr());
    thread::scope(|threads| {
        let attempt = threads.spawn(|| client.log_in(&url, credentials()));
        let request = server.recv_timeout(WAIT).unwrap().unwrap();
        request
            .respond(Response::from_string(grant("127.0.0.1", port)))
            .unwrap();
        attempt.join().unwrap().unwrap();
    });
    region
}

fn crash_on_next_packet(client: &Client, crash: Crash) {
    lock(&client.state).crash = Some(crash);
}

fn until_closed(events: &Receiver<Event>) -> Vec<Event> {
    let mut seen = Vec::new();
    while !matches!(seen.last(), Some(Event::Closed(_))) {
        seen.push(events.recv_timeout(WAIT).unwrap());
    }
    seen
}

fn is_over(client: &Client, events: &Receiver<Event>) {
    let avatar = Uuid::from_u128(3);
    assert_eq!(
        client.send(Conversation::Nearby, "late"),
        Err(SendError::NotActive)
    );
    assert_eq!(
        client.set_typing(Conversation::Im(avatar), true),
        Err(SendError::NotActive)
    );
    assert_eq!(client.start_inbox(), Err(SendError::NotActive));
    assert_eq!(client.request_profile(avatar), Err(SendError::NotActive));
    assert_eq!(
        client.request_friend_picture(avatar),
        Err(PictureError::NotActive)
    );
    assert!(!client.entry_failed());
    client.log_out();
    assert!(matches!(
        client.log_in("http://127.0.0.1:1/", credentials()),
        Err(LoginError::Request(_))
    ));
    assert_eq!(
        events.recv_timeout(QUIET),
        Err(RecvTimeoutError::Timeout),
        "nothing follows the closed event"
    );
}

fn a_new_client_can_chat() {
    let (client, events) = Client::new();
    let region = activate(log_in(&client), &events);
    let id = client.send(Conversation::Nearby, "back").unwrap();
    let packet = receive_reliable(&region);
    reply(&region, 6, Message::PacketAck(vec![packet.sequence]));
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Acknowledged(id));
    client.log_out();
    receive_reliable(&region);
    logout_reply(&region);
    assert_eq!(
        until_closed(&events),
        [Event::Closed(CloseReason::LoggedOut)]
    );
}

#[test]
fn a_crash_while_entering_the_region_closes_once() {
    for crash in CRASHES {
        let (client, events) = Client::new();
        let region = log_in(&client);
        let open = receive_reliable(&region);
        crash_on_next_packet(&client, crash);
        reply(&region, 1, Message::PacketAck(vec![open.sequence]));
        assert_eq!(
            until_closed(&events),
            [Event::Closed(CloseReason::TimedOut)],
            "{crash:?}"
        );
        is_over(&client, &events);
        a_new_client_can_chat();
    }
}

#[test]
fn a_crash_gives_every_pending_request_one_outcome_before_closing() {
    for crash in CRASHES {
        let (client, events) = Client::new();
        let region = activate(log_in(&client), &events);
        let say = |text| client.send(Conversation::Nearby, text).unwrap();
        let peer = Uuid::from_u128(3);
        let settled = say("settled");
        let packet = receive_reliable(&region);
        reply(&region, 6, Message::PacketAck(vec![packet.sequence]));
        assert_eq!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Acknowledged(settled)
        );

        let confirmed_too_late = say("ha");
        let packet = receive_reliable(&region);
        client.start_inbox().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Friends(None));
        client.set_typing(Conversation::Nearby, true).unwrap();
        let direct = client.send(Conversation::Im(peer), "ha").unwrap();
        let profile = client.request_profile(peer).unwrap();
        crash_on_next_packet(&client, crash);
        reply(&region, 7, Message::PacketAck(vec![packet.sequence]));
        assert_eq!(
            until_closed(&events),
            [
                Event::Unconfirmed(confirmed_too_late),
                Event::OfflineRequestUnconfirmed,
                Event::Unconfirmed(direct),
                Event::Profile {
                    request: profile,
                    avatar: peer,
                    result: Err(ProfileError::Closed),
                },
                Event::Closed(CloseReason::TimedOut),
            ],
            "{crash:?}"
        );
        is_over(&client, &events);
        a_new_client_can_chat();
    }
}

#[test]
fn a_crash_during_logout_leaves_it_unconfirmed() {
    for crash in CRASHES {
        for wait_for_reply in [false, true] {
            let (client, events) = Client::new();
            let region = activate(log_in(&client), &events);
            let mut expected = vec![Event::Closed(CloseReason::LogoutUnconfirmed)];
            if !wait_for_reply {
                let id = client.send(Conversation::Nearby, "bye").unwrap();
                receive_reliable(&region);
                expected.insert(0, Event::Unconfirmed(id));
            }
            client.log_out();
            if wait_for_reply {
                assert_eq!(
                    receive_reliable(&region).message,
                    Message::LogoutRequest { agent: AGENT }
                );
            }
            crash_on_next_packet(&client, crash);
            logout_reply(&region);
            assert_eq!(until_closed(&events), expected, "{crash:?}");
            is_over(&client, &events);
        }
        a_new_client_can_chat();
    }
}

#[test]
fn a_call_that_finds_damaged_state_ends_the_session() {
    let (client, events) = Client::new();
    let _region = activate(log_in(&client), &events);
    let id = client.send(Conversation::Nearby, "ha").unwrap();
    thread::scope(|threads| {
        let holder = threads.spawn(|| {
            let _state = lock(&client.state);
            panic!("the test damages the state");
        });
        assert!(holder.join().is_err());
    });
    assert_eq!(
        client.send(Conversation::Nearby, "late"),
        Err(SendError::NotActive)
    );
    assert_eq!(
        until_closed(&events),
        [Event::Unconfirmed(id), Event::Closed(CloseReason::TimedOut)]
    );
    is_over(&client, &events);
}
