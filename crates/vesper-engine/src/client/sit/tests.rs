// SPDX-License-Identifier: MPL-2.0
#[cfg(all(
    feature = "display-names",
    feature = "nearby-avatars",
    feature = "region-events",
    target_os = "linux"
))]
mod opensim;

use super::SitError;
use crate::{
    Client, CloseReason, Conversation, Event, Seated, SendId, SitFailure, Uuid,
    client::{
        crash_tests::{
            CRASHES, QUIET, crash_on_next_packet, hears_where_she_looks, log_in, until_closed,
        },
        lock,
        support::{AGENT, WAIT, activate, logout_reply, receive_reliable, reply},
    },
    clock,
};
use std::{
    net::UdpSocket,
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::Duration,
};
use vesper_proto::{Alert, Message, ObjectId, SceneObject};

pub(crate) const CHAIR: Uuid = Uuid::from_u128(0xc4a1_12ab);
pub(crate) const THERE: Seated = Seated { same_object: true };
const BENCH: Uuid = Uuid::from_u128(0xbe4c_12ab);

pub(crate) fn sat(request: SendId, result: Result<Seated, SitFailure>) -> Event {
    Event::Sat { request, result }
}

pub(crate) fn offer(object: Uuid) -> Message {
    Message::AvatarSitResponse(ObjectId(object.into_bytes()))
}

pub(crate) fn attached_to(parent: u32) -> Message {
    Message::ObjectUpdate(vec![SceneObject {
        number: 9,
        id: ObjectId(AGENT.agent_id),
        parent,
        state: 0,
        item: None,
    }])
}

struct Room {
    client: Client,
    events: Receiver<Event>,
    region: UdpSocket,
    sequence: u32,
}

impl Room {
    fn enter() -> Self {
        let (client, events) = Client::new();
        let region = activate(log_in(&client), &events);
        Self {
            client,
            events,
            region,
            sequence: 20,
        }
    }

    fn says(&mut self, message: Message) {
        self.sequence += 1;
        reply(&self.region, self.sequence, message);
    }

    fn hears(&mut self) -> Message {
        let packet = receive_reliable(&self.region);
        self.says(Message::PacketAck(vec![packet.sequence]));
        packet.message
    }

    fn next(&self) -> Event {
        self.events.recv_timeout(WAIT).unwrap()
    }

    fn is_quiet(&self) {
        let next = self.events.recv_timeout(QUIET);
        assert_eq!(next, Err(RecvTimeoutError::Timeout));
    }

    fn ask(&mut self, object: Uuid) -> SendId {
        let request = self.client.sit(object).unwrap();
        assert_eq!(
            self.hears(),
            Message::AgentRequestSit {
                agent: AGENT,
                object: ObjectId(object.into_bytes())
            }
        );
        request
    }

    fn ends_unanswered(&mut self, request: SendId, failure: SitFailure) {
        self.is_quiet();
        let later = clock::now() + Duration::from_secs(10);
        lock(&self.client.state).process(None, later);
        assert_eq!(self.next(), sat(request, Err(failure)));
    }

    fn still_chats(&mut self) {
        let id = self.client.send(Conversation::Nearby, "after").unwrap();
        while !matches!(self.hears(), Message::ChatFromViewer { .. }) {}
        assert_eq!(self.next(), Event::Acknowledged(id));
    }
}

#[test]
fn she_sits_and_the_program_hears_when_she_no_longer_does() {
    let mut room = Room::enter();
    let request = room.ask(CHAIR);
    assert_eq!(room.client.sit(BENCH), Err(SitError::Busy));
    room.says(offer(CHAIR));
    assert_eq!(room.hears(), Message::AgentSit(AGENT));
    room.is_quiet();
    room.says(attached_to(5));
    assert_eq!(room.next(), sat(request, Ok(THERE)));
    room.still_chats();

    let again = room.client.sit(CHAIR).unwrap();
    assert_eq!(room.next(), sat(again, Ok(THERE)));
    room.says(attached_to(0));
    assert_eq!(room.next(), Event::Stood);
    room.still_chats();
}

#[test]
fn a_region_that_waits_to_hear_where_she_looks_shows_her_seat() {
    let mut room = Room::enter();
    let before = room.client.avatar_reports().unwrap();
    assert_eq!(before.first_reported, None);
    hears_where_she_looks(&room.region);
    room.says(attached_to(0));
    let request = room.ask(CHAIR);
    room.says(offer(CHAIR));
    assert_eq!(room.hears(), Message::AgentSit(AGENT));
    hears_where_she_looks(&room.region);
    room.says(attached_to(5));
    assert_eq!(room.next(), sat(request, Ok(THERE)));

    let reports = room.client.avatar_reports().unwrap();
    assert!(reports.updates_sent >= 2);
    assert!(reports.first_reported <= Some(reports.since_entry));
    assert_eq!((reports.full, reports.about_her), (2, 2));
    assert_eq!(reports.attached, Some(true));
    assert_eq!((reports.seat_requests, reports.seat_offers), (1, 1));
}

#[test]
fn an_offered_seat_that_is_never_shown_is_not_the_same_as_silence() {
    let mut room = Room::enter();
    let request = room.ask(CHAIR);
    room.says(offer(CHAIR));
    assert_eq!(room.hears(), Message::AgentSit(AGENT));
    room.ends_unanswered(request, SitFailure::NotShown);
    assert_eq!(room.client.sit(CHAIR), Err(SitError::Busy));
    let reports = room.client.avatar_reports().unwrap();
    assert_eq!((reports.seat_requests, reports.seat_offers), (1, 1));
    assert_eq!(reports.first_reported, None);
}

#[test]
fn a_refusal_carries_the_reason_and_no_id() {
    let mut room = Room::enter();
    let request = room.ask(CHAIR);
    room.says(Message::AlertMessage(Alert {
        message: format!("No room to sit on {CHAIR}."),
        notices: Vec::new(),
    }));
    let refused = SitFailure::Refused("No room to sit on [hidden]".into());
    assert_eq!(room.next(), sat(request, Err(refused)));
    room.still_chats();
}

#[test]
fn an_unknown_object_gets_no_answer_and_a_late_one_changes_nothing() {
    let mut room = Room::enter();
    let unknown = room.ask(BENCH);
    room.ends_unanswered(unknown, SitFailure::NoAnswer);
    for object in [BENCH, CHAIR] {
        assert_eq!(room.client.sit(object), Err(SitError::Busy));
    }
    room.says(offer(BENCH));
    room.says(attached_to(4));
    room.is_quiet();
    room.still_chats();
}

#[test]
fn a_logout_and_a_closing_region_end_a_request_first() {
    let mut room = Room::enter();
    let request = room.ask(CHAIR);
    room.client.log_out();
    assert_eq!(room.next(), sat(request, Err(SitFailure::Interrupted)));
    assert_eq!(room.client.sit(CHAIR), Err(SitError::NotActive));
    assert_eq!(room.hears(), Message::LogoutRequest { agent: AGENT });
    logout_reply(&room.region);
    let closed = [Event::Closed(CloseReason::LoggedOut)];
    assert_eq!(until_closed(&room.events), closed);

    let mut room = Room::enter();
    let request = room.ask(CHAIR);
    room.says(Message::CloseCircuit);
    assert_eq!(
        until_closed(&room.events),
        [
            sat(request, Err(SitFailure::Interrupted)),
            Event::Closed(CloseReason::ClosedBySimulator)
        ]
    );
}

#[test]
fn a_crash_ends_a_request_before_closing() {
    for crash in CRASHES {
        let mut room = Room::enter();
        let request = room.ask(CHAIR);
        crash_on_next_packet(&room.client, crash);
        room.says(offer(CHAIR));
        assert_eq!(
            until_closed(&room.events),
            [
                sat(request, Err(SitFailure::Interrupted)),
                Event::Closed(CloseReason::TimedOut)
            ],
            "{crash:?}"
        );
        assert_eq!(room.client.sit(CHAIR), Err(SitError::NotActive));
    }
}

#[cfg(all(feature = "unattended-login", target_os = "linux"))]
pub(crate) fn debug_output(
    client: &Client,
    events: &Receiver<Event>,
    region: &UdpSocket,
) -> String {
    let next = || events.recv_timeout(WAIT).unwrap();
    let request = client.sit(CHAIR).unwrap();
    let asked = receive_reliable(region);
    let alert = Message::AlertMessage(Alert {
        message: format!("You cannot sit on {CHAIR}, {}", CHAIR.simple()),
        notices: Vec::new(),
    });
    reply(region, 41, alert);
    let refused = next();
    let reason = "You cannot sit on [hidden] [hidden]";
    let failure = SitFailure::Refused(reason.into());
    assert_eq!(refused, sat(request, Err(failure.clone())));

    client.sit(CHAIR).unwrap();
    receive_reliable(region);
    let busy = client.sit(CHAIR).unwrap_err();
    reply(region, 42, offer(CHAIR));
    assert_eq!(receive_reliable(region).message, Message::AgentSit(AGENT));
    reply(region, 43, attached_to(5));
    let seated = next();
    assert!(matches!(seated, Event::Sat { result: Ok(_), .. }));
    reply(region, 44, attached_to(0));
    let stood = next();
    assert_eq!(stood, Event::Stood);

    let reports = client.avatar_reports().unwrap();
    let Message::AgentRequestSit { object, .. } = asked.message else {
        panic!("{asked:?}");
    };
    let shown = format!(
        "{refused:?} {failure} {failure:?} {busy} {busy:?} {seated:?} {stood:?} {object:?} {reports} \
         {reports:?} {:?} {:?}",
        offer(CHAIR),
        attached_to(5)
    );
    for secret in [
        &CHAIR.to_string(),
        &CHAIR.simple().to_string(),
        "c4a112ab",
        "196",
    ] {
        assert!(!shown.contains(secret), "found {secret}");
    }
    shown
}
