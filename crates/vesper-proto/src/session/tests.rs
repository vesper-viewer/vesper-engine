// SPDX-License-Identifier: MPL-2.0
mod model;
mod objects;
mod own_avatar;
mod posture;
mod posture_model;
mod received;

mod simulator;
mod teleport;
mod teleport_model;
mod visits;

use crate::{
    CloseReason, CoarseLocations, Event, InstantMessage, Message, Packet, Session, SessionError,
    Uuid,
};
use simulator::{REGION, Simulator, agent, chat_in, chat_out, pass};
use std::time::Duration;

const SECOND: Duration = Duration::from_secs(1);

struct World {
    viewer: Session,
    region: Simulator,
    now: Duration,
}

impl World {
    fn logging_in() -> Self {
        let mut viewer = Session::new();
        viewer.start_login().unwrap();
        Self {
            viewer,
            region: Simulator::default(),
            now: Duration::ZERO,
        }
    }

    fn active() -> Self {
        let mut world = Self::logging_in();
        world.viewer.login_succeeded(pass(1), world.now).unwrap();
        world.deliver_all();
        assert_eq!(world.events().last(), Some(&Event::Active));
        world
    }

    fn take_outgoing(&mut self) -> Vec<Vec<u8>> {
        std::iter::from_fn(|| self.viewer.poll_transmit())
            .map(|(_, datagram)| datagram)
            .collect()
    }

    fn events(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.viewer.poll_event()).collect()
    }

    fn give_region(&mut self, datagrams: &[Vec<u8>]) -> Vec<Vec<u8>> {
        datagrams
            .iter()
            .flat_map(|datagram| self.region.receive(datagram))
            .collect()
    }

    fn give_viewer(&mut self, datagrams: &[Vec<u8>]) {
        for datagram in datagrams {
            let circuit = self.viewer.circuit().unwrap_or_default();
            self.viewer.receive(circuit, datagram, self.now).unwrap();
        }
    }

    fn deliver_all(&mut self) {
        loop {
            let datagrams = self.take_outgoing();
            if datagrams.is_empty() {
                return;
            }
            let replies = self.give_region(&datagrams);
            self.give_viewer(&replies);
        }
    }

    fn wait_for_deadline(&mut self) {
        self.now = self.viewer.deadline().unwrap();
        self.viewer.tick(self.now);
    }

    fn region_chats(&self) -> Vec<&str> {
        self.region
            .reliable_messages
            .iter()
            .filter_map(|message| match message {
                Message::ChatFromViewer { message, .. } => Some(message.as_str()),
                _ => None,
            })
            .collect()
    }
}

fn chats(events: &[Event]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Message {
                message: Message::ChatFromSimulator { message, .. },
                ..
            } => Some(message.as_str()),
            _ => None,
        })
        .collect()
}

fn messages(datagrams: &[Vec<u8>]) -> Vec<Message> {
    datagrams
        .iter()
        .map(|datagram| Packet::decode(datagram).unwrap().message)
        .collect()
}

#[test]
fn entering_a_region_reports_its_name_then_allows_sending() {
    let mut world = World::logging_in();
    world.viewer.login_succeeded(pass(1), world.now).unwrap();
    assert_eq!(
        world.viewer.send(chat_out(1, "early"), world.now),
        Err(SessionError::NotActive)
    );
    world.deliver_all();
    let events = world.events();
    assert!(events.iter().any(|event| matches!(
        event,
        Event::Message { message: Message::RegionHandshake(region), .. } if region.sim_name == REGION
    )));
    assert_eq!(events.last(), Some(&Event::Active));

    let id = world.viewer.send(chat_out(1, "hello"), world.now).unwrap();
    world.deliver_all();
    assert_eq!(world.region_chats(), ["hello"]);
    assert_eq!(world.events(), [Event::Acknowledged(id)]);
}

#[test]
fn instant_messages_reach_both_sides() {
    let im = |from: Uuid, to: Uuid, text: &str| {
        Message::ImprovedInstantMessage(InstantMessage {
            agent: agent(1),
            from_group: false,
            to_agent_id: to,
            parent_estate_id: 0,
            region_id: [0; 16],
            position: [0.; 3],
            offline: 0,
            dialog: 0,
            id: from,
            timestamp: 0,
            from_agent_name: "Ada Resident".into(),
            message: text.into(),
            binary_bucket: Vec::new(),
            estate: None,
        })
    };
    let mut world = World::active();
    let sent = im([0x11; 16], [0x33; 16], "hi");
    let id = world.viewer.send(sent.clone(), world.now).unwrap();
    world.deliver_all();
    assert_eq!(world.region.reliable_messages.last(), Some(&sent));

    let reply = im([0x33; 16], [0x11; 16], "hi back");
    let datagram = world.region.send(reply.clone());
    world.give_viewer(&[datagram]);
    assert_eq!(
        world.events(),
        [
            Event::Acknowledged(id),
            Event::Message {
                circuit: world.viewer.circuit().unwrap(),
                message: reply
            }
        ]
    );
}

#[test]
fn a_lost_message_is_resent_and_arrives_once() {
    let mut world = World::active();
    let id = world.viewer.send(chat_out(1, "hello"), world.now).unwrap();
    let lost = Packet::decode(&world.take_outgoing()[0]).unwrap();
    world.wait_for_deadline();
    assert_eq!(world.now, SECOND);
    let resent = world.take_outgoing();
    let copy = Packet::decode(&resent[0]).unwrap();
    assert_eq!(
        copy,
        Packet {
            resent: true,
            ..lost
        }
    );

    world.give_region(&resent);
    world.wait_for_deadline();
    world.deliver_all();
    assert_eq!(world.region_chats(), ["hello"]);
    assert_eq!(world.events(), [Event::Acknowledged(id)]);
}

#[test]
fn identical_messages_sent_twice_stay_two_messages() {
    let mut world = World::active();
    let first = world.viewer.send(chat_out(1, "ha"), world.now).unwrap();
    let second = world.viewer.send(chat_out(1, "ha"), world.now).unwrap();
    let datagrams = world.take_outgoing();
    world.give_region(&datagrams);
    let replies = world.give_region(&datagrams);
    world.give_viewer(&replies);
    assert_eq!(world.region_chats(), ["ha", "ha"]);
    assert_eq!(
        world.events(),
        [Event::Acknowledged(first), Event::Acknowledged(second)]
    );

    let incoming = [
        world.region.send(chat_in("ha")),
        world.region.send(chat_in("ha")),
    ];
    world.give_viewer(&incoming);
    world.give_viewer(&incoming);
    assert_eq!(chats(&world.events()), ["ha", "ha"]);
}

#[test]
fn a_repeated_message_is_shown_once_and_acknowledged_again() {
    let mut world = World::active();
    let datagram = world.region.send(chat_in("hello"));
    let sequence = Packet::decode(&datagram).unwrap().sequence;
    world.give_viewer(std::slice::from_ref(&datagram));
    let lost_ack = messages(&world.take_outgoing());
    assert_eq!(lost_ack, [Message::PacketAck(vec![sequence])]);

    let resent = world.region.resend(sequence);
    world.give_viewer(&[resent]);
    assert_eq!(chats(&world.events()), ["hello"]);
    world.deliver_all();
    assert!(world.region.unacknowledged.is_empty());
}

#[test]
fn reordered_messages_are_all_shown_once() {
    let mut world = World::active();
    let [a, b, c] = ["a", "b", "c"].map(|text| world.region.send(chat_in(text)));
    world.give_viewer(&[c.clone(), a.clone(), b, a, c]);
    assert_eq!(chats(&world.events()), ["c", "a", "b"]);
}

#[test]
fn chat_continues_after_the_simulator_restarts_its_numbering() {
    let mut world = World::active();
    for sequence in [0x40_0000, 0x80_0000, 0xc0_0000, 0xff_ffff, 1, 2, 1] {
        let packet = Packet::new(sequence, chat_in(&sequence.to_string()));
        world.give_viewer(&[packet.encode().unwrap()]);
    }
    assert_eq!(
        chats(&world.events()),
        ["4194304", "8388608", "12582912", "16777215", "1", "2"]
    );
}

#[test]
fn an_unanswered_message_is_reported_after_three_resends() {
    let mut world = World::active();
    let id = world.viewer.send(chat_out(1, "hello"), world.now).unwrap();
    let mut copies = 0;
    while world.now < 4 * SECOND {
        copies += messages(&world.take_outgoing())
            .iter()
            .filter(|message| matches!(message, Message::ChatFromViewer { .. }))
            .count();
        assert_eq!(world.events(), []);
        world.wait_for_deadline();
    }
    assert_eq!(copies, 4);
    assert_eq!(world.events(), [Event::Unconfirmed(id)]);

    let next = world.viewer.send(chat_out(1, "again"), world.now).unwrap();
    world.deliver_all();
    assert_eq!(world.events(), [Event::Acknowledged(next)]);
}

fn slow_circuit() -> World {
    let mut world = World::active();
    world.wait_for_deadline();
    let ping = world.take_outgoing();
    let [Message::StartPingCheck { ping_id, .. }] = messages(&ping)[..] else {
        panic!("expected a ping");
    };
    let sent = world.now;
    world.now += Duration::from_millis(500);
    let answer = Packet::new(1, Message::CompletePingCheck { ping_id });
    world.give_viewer(&[answer.encode().unwrap()]);
    assert_eq!(world.viewer.deadline(), Some(sent + 5 * SECOND));

    world
}

#[test]
fn a_slow_circuit_waits_longer_before_resending() {
    let mut world = slow_circuit();
    world.viewer.send(chat_out(1, "hello"), world.now).unwrap();
    assert_eq!(
        world.viewer.deadline(),
        Some(world.now + Duration::from_millis(2500))
    );
}

#[test]
fn every_simulator_ping_is_answered() {
    let mut world = World::active();
    for ping_id in [7, 7, 8] {
        let ping = Message::StartPingCheck {
            ping_id,
            oldest_unacked: 0,
        };
        world.give_viewer(&[Packet::new(0, ping).encode().unwrap()]);
        assert_eq!(
            messages(&world.take_outgoing()),
            [Message::CompletePingCheck { ping_id }]
        );
    }
}

#[test]
fn logout_waits_for_a_lost_message_to_arrive() {
    let mut world = World::active();
    let id = world.viewer.send(chat_out(1, "bye"), world.now).unwrap();
    world.take_outgoing();
    world.viewer.log_out(world.now);
    assert!(world.take_outgoing().is_empty());
    assert_eq!(
        world.viewer.send(chat_out(1, "late"), world.now),
        Err(SessionError::NotActive)
    );
    world.wait_for_deadline();
    world.deliver_all();
    assert_eq!(world.region_chats(), ["bye"]);
    assert_eq!(
        world.events(),
        [
            Event::Acknowledged(id),
            Event::Closed(CloseReason::LoggedOut)
        ]
    );
    assert!(world.region.logged_out);
    assert_eq!(world.viewer.deadline(), None);
}

#[test]
fn logout_limits_slow_sends_to_four_seconds_then_waits_five_for_a_reply() {
    let mut world = slow_circuit();
    let start = world.now;
    let id = world.viewer.send(chat_out(1, "bye"), start).unwrap();
    let sent = world.take_outgoing();
    let late_ack = world.give_region(&sent);
    world.viewer.log_out(start);
    world.wait_for_deadline();
    assert_eq!(messages(&world.take_outgoing()), [chat_out(1, "bye")]);
    assert!(world.events().is_empty());
    world.viewer.log_out(world.now);
    world.wait_for_deadline();
    assert_eq!(world.now, start + 4 * SECOND);
    assert_eq!(world.events(), [Event::Unconfirmed(id)]);
    assert_eq!(
        messages(&world.take_outgoing()),
        [Message::LogoutRequest { agent: agent(1) }]
    );
    world.give_viewer(&late_ack);
    while world.viewer.deadline().is_some() {
        world.wait_for_deadline();
        assert!(!messages(&world.take_outgoing()).contains(&chat_out(1, "bye")));
    }
    assert_eq!(world.now, start + 9 * SECOND);
    assert_eq!(
        world.events(),
        [Event::Closed(CloseReason::LogoutUnconfirmed)]
    );
}

#[test]
fn closing_the_circuit_does_not_confirm_logout() {
    for message in [
        Message::CloseCircuit,
        Message::Unknown {
            id: 0xffff_0098,
            payload: Vec::new(),
        },
    ] {
        let mut world = World::active();
        world.viewer.log_out(world.now);
        assert_eq!(
            messages(&world.take_outgoing()),
            [Message::LogoutRequest { agent: agent(1) }]
        );
        let datagram = world.region.send(message);
        world.give_viewer(&[datagram]);
        assert_eq!(
            world.events(),
            [Event::Closed(CloseReason::LogoutUnconfirmed)]
        );
    }
}

#[test]
fn logout_ends_without_an_answer() {
    let mut world = World::active();
    world.viewer.log_out(world.now);
    let mut sent = Vec::new();
    let mut events = Vec::new();
    while world.viewer.deadline().is_some() {
        sent = messages(&world.take_outgoing());
        world.wait_for_deadline();
        events = world.events();
    }
    sent.extend(messages(&world.take_outgoing()));
    assert_eq!(world.now, 5 * SECOND);
    assert_eq!(events, [Event::Closed(CloseReason::LogoutUnconfirmed)]);
    assert_eq!(sent.last(), Some(&Message::CloseCircuit));
}

#[test]
fn a_cancelled_login_logs_out_before_another_can_start() {
    let mut world = World::logging_in();
    world.viewer.log_out(world.now);
    assert_eq!(world.viewer.start_login(), Err(SessionError::Busy));
    world.viewer.login_succeeded(pass(1), world.now).unwrap();
    assert_eq!(world.viewer.start_login(), Err(SessionError::Busy));
    let outgoing = world.take_outgoing();
    assert_eq!(
        messages(&outgoing),
        [
            Message::UseCircuitCode {
                agent: agent(1),
                circuit_code: 1
            },
            Message::CompleteAgentMovement {
                agent: agent(1),
                circuit_code: 1
            },
            Message::LogoutRequest { agent: agent(1) }
        ]
    );
    let replies = world.give_region(&outgoing);
    world.give_viewer(&replies);
    world.deliver_all();
    assert!(world.region.logged_out);
    assert_eq!(
        world.events().last(),
        Some(&Event::Closed(CloseReason::LoggedOut))
    );
    assert_eq!(world.viewer.start_login(), Ok(()));
}

#[test]
fn a_failed_login_can_be_retried() {
    let mut world = World::logging_in();
    world.viewer.login_failed().unwrap();
    assert_eq!(
        world.viewer.login_succeeded(pass(1), world.now),
        Err(SessionError::NoLogin)
    );
    assert_eq!(world.viewer.start_login(), Ok(()));
}

#[test]
fn an_unreachable_simulator_ends_the_attempt() {
    let mut world = World::logging_in();
    world.viewer.login_succeeded(pass(1), world.now).unwrap();
    while world.viewer.deadline().is_some() {
        world.wait_for_deadline();
    }
    assert_eq!(world.now, 4 * SECOND);
    assert_eq!(world.events(), [Event::Closed(CloseReason::Unreachable)]);
}

#[test]
fn lost_acknowledgements_do_not_end_an_active_session() {
    let mut world = World::logging_in();
    world.viewer.login_succeeded(pass(1), world.now).unwrap();
    let circuit_code = world.take_outgoing();
    let replies = world.give_region(&circuit_code);
    world.give_viewer(&replies);
    let entry = world.take_outgoing();
    let replies = world.give_region(&entry);
    let without_acknowledgements: Vec<_> = replies
        .into_iter()
        .filter(|datagram| {
            !matches!(
                Packet::decode(datagram).unwrap().message,
                Message::PacketAck(_)
            )
        })
        .collect();
    world.give_viewer(&without_acknowledgements);
    assert_eq!(world.events().last(), Some(&Event::Active));
    while world.now < 5 * SECOND {
        world.wait_for_deadline();
    }
    assert_eq!(world.events(), []);
    assert!(world.viewer.send(chat_out(1, "hello"), world.now).is_ok());
}

#[test]
fn a_silent_simulator_ends_the_session() {
    let mut world = World::active();
    let id = world.viewer.send(chat_out(1, "hello"), world.now).unwrap();
    world.now += 60 * SECOND;
    world.viewer.tick(world.now);
    assert_eq!(
        world.events(),
        [Event::Unconfirmed(id), Event::Closed(CloseReason::TimedOut)]
    );
}

#[test]
fn the_simulator_can_end_the_session() {
    let kick = Message::KickUser {
        target_ip: [0; 4],
        target_port: 0,
        agent: agent(1),
        reason: "Region restarting".into(),
    };
    let disable = Message::Unknown {
        id: 0xffff_0098,
        payload: Vec::new(),
    };
    for (message, reason) in [
        (kick, CloseReason::Kicked("Region restarting".into())),
        (Message::CloseCircuit, CloseReason::ClosedBySimulator),
        (disable, CloseReason::ClosedBySimulator),
    ] {
        let mut world = World::active();
        let id = world.viewer.send(chat_out(1, "hello"), world.now).unwrap();
        let datagram = world.region.send(message);
        world.give_viewer(&[datagram]);
        assert_eq!(
            world.events(),
            [Event::Unconfirmed(id), Event::Closed(reason)]
        );
        world.deliver_all();
        assert!(world.region.unacknowledged.is_empty());
    }
}

#[test]
fn unreadable_datagrams_are_only_counted_and_reserved_messages_change_nothing() {
    let mut world = World::active();
    let circuit = world.viewer.circuit().unwrap();
    let mut counted = world.viewer.clone();
    let region = counted.phase.connection(circuit).unwrap();
    region.own_avatar.hear_undecodable();
    assert!(
        world
            .viewer
            .receive(circuit, &[0x40, 0, 0], world.now)
            .is_err()
    );
    for message in [
        Message::CloseCircuit,
        Message::LogoutRequest { agent: agent(1) },
    ] {
        assert_eq!(
            world.viewer.send(message, world.now),
            Err(SessionError::Reserved)
        );
    }
    assert!(world.viewer.send(chat_out(1, "nul\0"), world.now).is_err());
    assert!(world.viewer == counted);
}

#[test]
fn a_missing_greeting_logs_out_the_avatar_that_completed_movement() {
    check_missing_greeting(true);
    check_missing_greeting(false);
}

fn check_missing_greeting(cleanup: bool) {
    let mut world = World::logging_in();
    if cleanup {
        world
            .viewer
            .login_succeeded_with_cleanup(pass(1), world.now)
            .unwrap();
    } else {
        world.viewer.login_succeeded(pass(1), world.now).unwrap();
    }
    let opening = world.take_outgoing();
    let mut replies = world.give_region(&opening);
    replies.retain(|bytes| {
        matches!(
            Packet::decode(bytes).unwrap().message,
            Message::PacketAck(_)
        )
    });
    world.give_viewer(&replies);
    world.deliver_all();
    assert!(world.events().iter().any(|event| matches!(
        event,
        Event::Message {
            message: Message::AgentMovementComplete { .. },
            ..
        }
    )));
    world.now = 60 * SECOND;
    world.viewer.tick(world.now);
    if !cleanup {
        assert_eq!(world.events(), [Event::Closed(CloseReason::TimedOut)]);
        return;
    }
    assert!(world.viewer.entry_failed());
    world.viewer.log_out(world.now);
    assert!(world.viewer.deadline().is_some_and(|due| due > world.now));
    world.deliver_all();
    assert!(
        world.region.logged_out,
        "region received no logout after entry timed out"
    );
    assert_eq!(world.events(), [Event::Closed(CloseReason::LoggedOut)]);
    assert!(world.viewer.entry_failed());
    world.viewer.start_login().unwrap();
    assert!(!world.viewer.entry_failed());
}

#[test]
fn capability_requests_share_ids_but_do_not_participate_in_udp_delivery() {
    let mut world = World::logging_in();
    assert_eq!(
        world.viewer.capability_request(),
        Err(SessionError::NotActive)
    );
    world.viewer.login_succeeded(pass(1), world.now).unwrap();
    world.deliver_all();
    world.events();
    let first = world.viewer.capability_request().unwrap();
    assert!(world.take_outgoing().is_empty());
    let chat = world.viewer.send(chat_out(1, "hello"), world.now).unwrap();
    let next = world.viewer.capability_request().unwrap();
    assert!(first < chat && chat < next);
    world.deliver_all();
    assert_eq!(world.events(), [Event::Acknowledged(chat)]);
    world.viewer.log_out(world.now);
    assert_eq!(
        world.viewer.capability_request(),
        Err(SessionError::NotActive)
    );
    world.deliver_all();
    assert_eq!(world.events(), [Event::Closed(CloseReason::LoggedOut)]);
}

#[test]
fn locations_are_reported_once_until_logout_begins() {
    let mut world = World::active();
    let circuit = world.viewer.circuit();
    assert_eq!(world.viewer.residence(), circuit);
    let everyone = CoarseLocations {
        positions: vec![[1, 2, 3]],
        you: 0,
        prey: -1,
        avatars: vec![agent(1).agent_id],
    };
    let mut report = || {
        let message = Message::CoarseLocationUpdate(everyone.clone());
        world.region.send(message)
    };
    let (first, second, late) = (report(), report(), report());
    world.give_viewer(&[second, first.clone(), first]);
    let places: Vec<_> = world
        .events()
        .into_iter()
        .map(|event| match event {
            Event::Locations {
                circuit: from,
                position,
                locations,
            } => {
                assert_eq!((Some(from), &locations), (circuit, &everyone));
                position
            }
            other => panic!("{other:?}"),
        })
        .collect();
    assert!(matches!(places[..], [newer, older] if older < newer));

    let mut cut = late.clone();
    cut.pop();
    world.take_outgoing();
    world.give_viewer(&[cut]);
    let answer = Packet::decode(&world.take_outgoing()[0]).unwrap().message;
    assert!(matches!(answer, Message::PacketAck(acks) if acks.len() == 1));
    assert!(matches!(
        world.events()[..],
        [Event::Message {
            message: Message::Unknown { .. },
            ..
        }]
    ));

    world.viewer.send(chat_out(1, "wait"), world.now).unwrap();
    world.viewer.log_out(world.now);
    assert_eq!(world.viewer.residence(), None);
    let late = world
        .region
        .send(Message::CoarseLocationUpdate(everyone.clone()));
    world.give_viewer(&[late]);
    assert_eq!(world.events(), []);
}
