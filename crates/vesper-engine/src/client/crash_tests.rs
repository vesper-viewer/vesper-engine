// SPDX-License-Identifier: MPL-2.0
use super::{
    Client, Conversation, Crash, Event, LoginError, PictureError, ProfileError, SAY, SendError,
    SendKind, Uuid, lock,
};
use crate::CloseReason;
use std::{
    net::UdpSocket,
    sync::mpsc::{Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};
use tiny_http::{Response, Server};
use vesper_proto::Message;

use super::support::{
    AGENT, WAIT, activate, credentials, enter_opensim, grant, logout_reply, receive_reliable,
    region_password, reply,
};

pub(super) const CRASHES: [Crash; 2] = [Crash::Unlocked, Crash::BeforeFlush];
pub(super) const QUIET: Duration = Duration::from_millis(300);

/// Returns once the client has said where she looks, as some regions want before they report her.
#[cfg(any(feature = "sitting", feature = "outfit"))]
pub(super) fn hears_where_she_looks(region: &UdpSocket) {
    loop {
        let packet = super::support::receive(region);
        if packet.reliable {
            reply(region, 0, Message::PacketAck(vec![packet.sequence]));
        }
        if matches!(
            packet.message,
            Message::AgentUpdate {
                control_flags: 0,
                ..
            }
        ) {
            return;
        }
    }
}

pub(super) fn log_in(client: &Client) -> UdpSocket {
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

pub(super) fn crash_on_next_packet(client: &Client, crash: Crash) {
    lock(&client.state).crash = Some(crash);
}

pub(super) fn until_closed(events: &Receiver<Event>) -> Vec<Event> {
    let mut seen = Vec::new();
    while !matches!(seen.last(), Some(Event::Closed(_))) {
        seen.push(events.recv_timeout(WAIT * 2).unwrap());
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

#[test]
#[ignore = "scripts/test-chat supplies the isolated region and disposable accounts"]
fn crash_in_region() {
    let password = region_password();
    let enter = |name| enter_opensim(name, &password);
    let hear = |events: &Receiver<Event>, speaker: Uuid, line: &str| {
        wait_undisturbed_for(
            events,
            |event| matches!(event, Event::Message { from, text, .. } if from.id == speaker && text == line),
        );
    };
    let (ada, ada_events, ada_id) = enter("Ada").unwrap();
    let (ben, ben_events, ben_id) = enter("Ben").unwrap();
    ben.send(Conversation::Nearby, "before the crash").unwrap();
    hear(&ada_events, ben_id, "before the crash");

    let id = {
        let mut state = lock(&ada.state);
        let id = state
            .send_chat(SAY, "last words", SendKind::Message, None)
            .unwrap();
        state.flush_and_wake();
        state.crash = Some(Crash::BeforeFlush);
        id
    };
    let ending = until_closed(&ada_events);
    println!("Ada's session crashed: {ending:?}");
    assert_eq!(
        ending,
        [Event::Unconfirmed(id), Event::Closed(CloseReason::TimedOut)]
    );
    is_over(&ada, &ada_events);

    let crashed = Instant::now();
    let (ada, ada_events, again) = loop {
        match enter("Ada") {
            Ok(entered) => break entered,
            Err(error) => {
                println!("Refused after {:?}: {error}", crashed.elapsed());
                assert!(crashed.elapsed() < Duration::from_secs(60));
                thread::sleep(Duration::from_secs(1));
            }
        }
    };
    println!("Ada signed back in after {:?}", crashed.elapsed());
    assert_eq!(again, ada_id);
    ben.send(Conversation::Nearby, "after the crash").unwrap();
    hear(&ada_events, ben_id, "after the crash");
    ada.send(Conversation::Im(ben_id), "back again").unwrap();
    hear(&ben_events, ada_id, "back again");
    println!("A new login for Ada chats with Ben, whose session never closed");
    for (client, events) in [(ada, ada_events), (ben, ben_events)] {
        client.log_out();
        println!("{:?}", until_closed(&events).last());
    }
}

fn wait_undisturbed_for(events: &Receiver<Event>, wanted: impl Fn(&Event) -> bool) {
    loop {
        let event = events.recv_timeout(Duration::from_secs(20)).unwrap();
        if wanted(&event) {
            return;
        }
        assert!(
            !matches!(event, Event::Closed(_) | Event::Unconfirmed(_)),
            "{event:?}"
        );
    }
}
