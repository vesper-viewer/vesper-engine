// SPDX-License-Identifier: MPL-2.0
use super::super::{
    Conversation, Crash,
    region_events::tests::{QUIET, Region, listener_is_gone, listening},
    support::{AGENT, WAIT, activate, logout_reply, receive_reliable, reply},
};
use super::*;
use crate::{
    CloseReason,
    conference::tests::{about, groups, invitation, moves},
};
use ConferenceNews::{Ended, Invited, Joined, Listeners};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use tiny_http::{Request, Response};
use vesper_proto::Packet;

pub(crate) const ROOM: Uuid = Uuid::from_u128(0xa1);
pub(crate) const BEN: Uuid = Uuid::from_u128(2);
pub(crate) const ME: Uuid = Uuid::from_bytes(AGENT.agent_id);

pub(crate) fn queued(id: i32, events: &[(&str, String)]) -> Response<std::io::Cursor<Vec<u8>>> {
    let events = events.iter().map(|(name, body)| {
        format!("<map><key>message</key><string>{name}</string><key>body</key>{body}</map>")
    });
    Response::from_string(format!(
        "<llsd><map><key>events</key><array>{}</array><key>id</key><integer>{id}</integer>\
         </map></llsd>",
        events.collect::<String>()
    ))
}

pub(crate) fn invite(text: &str) -> (&'static str, String) {
    ("ChatterBoxInvitation", invitation(ROOM, BEN, text, ""))
}

pub(crate) fn no_groups() -> (&'static str, String) {
    ("AgentGroupDataUpdate", groups(ME, &[]))
}

pub(crate) fn news(news: ConferenceNews) -> Event {
    let conference = ROOM;
    Event::Conference(ConferenceEvent { conference, news })
}

pub(crate) fn invited(text: &str) -> Event {
    let (by, text) = (ben(), text.into());
    news(Invited { by, text })
}

fn ben() -> Person {
    Person {
        id: BEN,
        name: "Ben".into(),
    }
}

pub(crate) fn said(text: &str) -> Event {
    let (from, text) = (ben(), text.into());
    news(ConferenceNews::Message { from, text })
}

/// The report that says why the count is known or not.
pub(crate) fn report(event: Event) -> String {
    let Event::Conference(event) = event else {
        panic!("{event:?}");
    };
    let ConferenceNews::MemberReport(report) = event.news else {
        panic!("{event:?}");
    };
    report.to_string()
}

pub(crate) fn line(from: Uuid, text: &str) -> Message {
    Message::ImprovedInstantMessage(InstantMessage {
        agent: vesper_proto::AgentData {
            agent_id: from.into_bytes(),
            session_id: [0; 16],
        },
        from_group: false,
        to_agent_id: AGENT.agent_id,
        parent_estate_id: 0,
        region_id: [0; 16],
        position: [0.; 3],
        offline: 0,
        dialog: SAY,
        id: ROOM.into_bytes(),
        timestamp: 0,
        from_agent_name: "Ben".into(),
        message: text.into(),
        binary_bucket: Vec::new(),
        estate: None,
    })
}

fn sent(packet: &Packet, dialog: u8, text: &str) {
    let Message::ImprovedInstantMessage(im) = &packet.message else {
        panic!("{:?}", packet.message);
    };
    let to = (im.to_agent_id, im.id);
    assert_eq!(to, (BEN.into_bytes(), ROOM.into_bytes()));
    assert_eq!((im.dialog, im.message.as_str()), (dialog, text));
    assert_eq!((im.agent, im.from_group), (AGENT, false));
    assert_eq!(im.binary_bucket, [0]);
}

pub(crate) struct Visit {
    pub client: Client,
    pub events: Receiver<Event>,
    pub region: Region,
    sequence: u32,
}

impl Visit {
    fn start() -> Self {
        let (client, events) = listening();
        let region = Region::enter(&client, &events);
        Self {
            client,
            events,
            region,
            sequence: 20,
        }
    }

    fn next(&self) -> Event {
        self.events.recv_timeout(WAIT).unwrap()
    }

    fn quiet(&self) {
        let next = self.events.recv_timeout(QUIET);
        assert_eq!(next, Err(RecvTimeoutError::Timeout));
    }

    fn says(&mut self, message: Message) {
        self.sequence += 1;
        reply(&self.region.socket, self.sequence, message);
    }

    fn hears(&mut self) -> Packet {
        let packet = receive_reliable(&self.region.socket);
        self.says(Message::PacketAck(vec![packet.sequence]));
        packet
    }

    fn invited() -> Self {
        let mut visit = Self::start();
        visit
            .region
            .poll()
            .respond(queued(1, &[invite("come")]))
            .unwrap();
        let asked = visit.hears().message;
        assert_eq!(asked, Message::AgentDataUpdateRequest(AGENT));
        visit.quiet();
        visit
            .region
            .poll()
            .respond(queued(2, &[no_groups()]))
            .unwrap();
        assert_eq!(visit.next(), invited("come"));
        visit
    }

    fn joined() -> (Self, Request) {
        let visit = Self::invited();
        let held = visit.region.poll();
        visit.client.accept_conference(ROOM).unwrap();
        visit.region.let_in(&format!(
            "<key>agents</key><array><uuid>{BEN}</uuid></array>"
        ));
        assert_eq!(visit.next(), news(Joined(Ok(()))));
        assert_eq!(visit.next(), news(Listeners(Some(1))));
        assert!(report(visit.next()).ends_with("First member update: none yet."));
        (visit, held)
    }
}

impl Region {
    fn asked_for_conferences(&self) -> Request {
        let mut request = self.http.recv_timeout(WAIT).unwrap().unwrap();
        assert!(request.url().ends_with("seed"));
        let mut body = String::new();
        request.as_reader().read_to_string(&mut body).unwrap();
        assert!(
            body.contains("<string>ChatSessionRequest</string>"),
            "{body}"
        );
        request
    }

    pub(crate) fn asked_to_join(&self) -> Request {
        let request = self.asked_for_conferences();
        request.respond(self.conference_service()).unwrap();
        let mut request = self.http.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(request.url(), "/conference");
        let mut body = String::new();
        request.as_reader().read_to_string(&mut body).unwrap();
        assert_eq!(body, crate::conference::accept_request(ROOM));
        request
    }

    fn conference_service(&self) -> Response<std::io::Cursor<Vec<u8>>> {
        Response::from_string(format!(
            "<llsd><map><key>ChatSessionRequest</key><string>http://{}/conference</string>\
             </map></llsd>",
            self.http.server_addr()
        ))
    }

    pub(crate) fn let_in(&self, members: &str) {
        let answer = format!("<llsd><map>{members}</map></llsd>");
        self.asked_to_join()
            .respond(Response::from_string(answer))
            .unwrap();
    }
}

#[test]
fn an_invitation_before_she_is_in_the_region_waits_for_the_region_and_the_list() {
    let (client, events) = listening();
    let mut region = Region::admit(&client);
    region.open_queue();
    region.poll().respond(queued(1, &[invite("come")])).unwrap();
    let held = region.poll();
    assert_eq!(
        client.accept_conference(ROOM),
        Err(ConferenceError::NotActive)
    );
    region.socket = activate(region.socket, &events);
    let asked = receive_reliable(&region.socket).message;
    assert_eq!(asked, Message::AgentDataUpdateRequest(AGENT));
    assert_eq!(
        client.accept_conference(ROOM),
        Err(ConferenceError::NotInvited)
    );
    held.respond(queued(2, &[no_groups()])).unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), invited("come"));
}

#[test]
fn a_list_in_the_same_batch_as_the_invitation_is_not_the_answer() {
    let mut visit = Visit::start();
    let batch = queued(1, &[invite("come"), no_groups()]);
    visit.region.poll().respond(batch).unwrap();
    let asked = visit.hears().message;
    assert_eq!(asked, Message::AgentDataUpdateRequest(AGENT));
    let held = visit.region.poll();
    visit.quiet();
    held.respond(queued(2, &[("AgentGroupDataUpdate", groups(ME, &[ROOM]))]))
        .unwrap();
    let _held = visit.region.poll();
    visit.quiet();
    let accepted = visit.client.accept_conference(ROOM);
    assert_eq!(accepted, Err(ConferenceError::NotInvited));
}

#[test]
fn no_list_within_a_minute_means_unclear() {
    let visit = Visit::start();
    visit
        .region
        .poll()
        .respond(queued(1, &[invite("come")]))
        .unwrap();
    receive_reliable(&visit.region.socket);
    let _held = visit.region.poll();
    let mut state = lock(&visit.client.state);
    let due = state.conferences.as_ref().unwrap().deadline().unwrap();
    let circuit = state.session.circuit().unwrap();
    let chatter = Packet::new(30, line(BEN, "elsewhere")).encode().unwrap();
    let mut hear_at = |now| state.process(Some((circuit, &chatter)), now);
    assert!(hear_at(due - Duration::from_millis(1)).unwrap() <= due);
    visit.quiet();
    hear_at(due);
    drop(state);
    assert_eq!(visit.next(), news(ConferenceNews::Unclear));
    let accepted = visit.client.accept_conference(ROOM);
    assert_eq!(accepted, Err(ConferenceError::NotInvited));
}

#[test]
fn she_joins_hears_sends_and_leaves() {
    let (mut visit, held) = Visit::joined();
    visit.says(line(BEN, "hi"));
    assert_eq!(visit.next(), said("hi"));
    let id = visit.client.send_to_conference(ROOM, "hello").unwrap();
    sent(&visit.hears(), SAY, "hello");
    assert_eq!(visit.next(), Event::Acknowledged(id));
    visit.says(line(ME, "hello"));
    let change = moves(ROOM, &[(Uuid::from_u128(3), "ENTER")]);
    held.respond(queued(3, &[("ChatterBoxSessionAgentListUpdates", change)]))
        .unwrap();
    assert_eq!(
        visit.next(),
        news(Listeners(Some(2))),
        "her own line is left out"
    );
    assert!(report(visit.next()).contains("agents 1, unreadable 0"));
    visit.client.accept_conference(ROOM).unwrap();
    visit.client.leave_conference(ROOM).unwrap();
    sent(&visit.hears(), LEAVE, "");
    visit.says(line(BEN, "bye"));
    visit.quiet();
    let not_joined = Err(ConferenceError::NotJoined);
    assert_eq!(visit.client.leave_conference(ROOM), not_joined);
    let send = visit.client.send_to_conference(ROOM, "late");
    assert_eq!(send, Err(ConferenceError::NotJoined));
}

#[test]
fn a_line_she_cannot_send_is_refused_at_once() {
    let (visit, _held) = Visit::joined();
    let send = |text: &str| visit.client.send_to_conference(ROOM, text);
    assert_eq!(send(&"a".repeat(1024)), Err(ConferenceError::TooLong));
    assert_eq!(send("a\0b"), Err(ConferenceError::InvalidText));
    assert!(send(&"a".repeat(1023)).is_ok());
}

#[test]
fn a_send_gets_its_one_result_when_the_conference_ends_first() {
    for leaves in [false, true] {
        let (mut visit, held) = Visit::joined();
        let first = visit.client.send_to_conference(ROOM, "one").unwrap();
        let second = visit.client.send_to_conference(ROOM, "two").unwrap();
        let packets = [(); 2].map(|()| receive_reliable(&visit.region.socket));
        if leaves {
            visit.client.leave_conference(ROOM).unwrap();
            sent(&receive_reliable(&visit.region.socket), LEAVE, "");
        } else {
            let close = ("ForceCloseChatterBoxSession", about(ROOM, ""));
            held.respond(queued(3, &[close.clone(), close])).unwrap();
            assert_eq!(visit.next(), news(Ended));
        }
        visit.says(Message::PacketAck(vec![packets[0].sequence]));
        assert_eq!(visit.next(), Event::Acknowledged(first));
        reply(&visit.region.socket, 90, Message::CloseCircuit);
        assert_eq!(visit.next(), Event::Unconfirmed(second));
        assert_eq!(visit.next(), Event::Closed(CloseReason::ClosedBySimulator));
        visit.quiet();
    }
}

#[test]
fn a_refused_accept_can_be_tried_again() {
    let mut visit = Visit::invited();
    let _held = visit.region.poll();
    visit.client.accept_conference(ROOM).unwrap();
    visit.client.accept_conference(ROOM).unwrap();
    let request = visit.region.asked_to_join();
    request.respond(Response::empty(500)).unwrap();
    let refused = news(Joined(Err(JoinError::Unavailable)));
    assert_eq!(visit.next(), refused);
    visit.region.quiet();

    visit.client.accept_conference(ROOM).unwrap();
    let request = visit.region.asked_to_join();
    visit.says(line(BEN, "hi"));
    let id = visit.client.send(Conversation::Nearby, "passes").unwrap();
    while !matches!(visit.hears().message, Message::ChatFromViewer { .. }) {}
    assert_eq!(visit.next(), Event::Acknowledged(id));
    request.respond(Response::from_string("odd")).unwrap();
    assert_eq!(visit.next(), news(Joined(Ok(()))));
    assert_eq!(visit.next(), news(Listeners(None)));
    assert!(report(visit.next()).contains("agents missing, unreadable 1"));
    assert_eq!(visit.next(), said("hi"));
}

#[test]
fn leaving_during_the_accept_reaches_the_grid_after_it() {
    let mut visit = Visit::invited();
    let _held = visit.region.poll();
    visit.client.accept_conference(ROOM).unwrap();
    let request = visit.region.asked_to_join();
    visit.client.leave_conference(ROOM).unwrap();
    assert_eq!(visit.next(), news(Joined(Err(JoinError::Closed))));
    let id = visit.client.send(Conversation::Nearby, "first").unwrap();
    let first = visit.hears().message;
    assert!(matches!(first, Message::ChatFromViewer { .. }), "{first:?}");
    assert_eq!(visit.next(), Event::Acknowledged(id));
    request.respond(Response::from_string("<llsd/>")).unwrap();
    sent(&visit.hears(), LEAVE, "");
    visit.quiet();
}

#[test]
fn leaving_before_the_accept_is_sent_stops_it() {
    let mut visit = Visit::invited();
    let _held = visit.region.poll();
    visit.client.accept_conference(ROOM).unwrap();
    let request = visit.region.asked_for_conferences();
    visit.client.leave_conference(ROOM).unwrap();
    assert_eq!(visit.next(), news(Joined(Err(JoinError::Closed))));
    let service = visit.region.conference_service();
    request.respond(service).unwrap();
    sent(&visit.hears(), LEAVE, "");
    visit.region.quiet();
}

#[test]
fn logout_leaves_first_and_a_new_login_needs_a_new_invitation() {
    let (mut visit, held) = Visit::joined();
    let id = visit.client.send_to_conference(ROOM, "bye").unwrap();
    let bye = receive_reliable(&visit.region.socket);
    visit.client.log_out();
    let leave = receive_reliable(&visit.region.socket);
    sent(&leave, LEAVE, "");
    visit.says(line(BEN, "too late"));
    visit.says(Message::PacketAck(vec![leave.sequence, bye.sequence]));
    assert_eq!(visit.next(), Event::Acknowledged(id));
    visit.region.finish_logout(&visit.events);
    drop(held);

    visit.region = Region::enter(&visit.client, &visit.events);
    let send = visit.client.send_to_conference(ROOM, "still there?");
    assert_eq!(send, Err(ConferenceError::NotJoined));
    reply(&visit.region.socket, 40, line(BEN, "hello?"));
    let _held = visit.region.poll();
    visit.quiet();
}

#[test]
fn logout_answers_an_accept_under_way() {
    let visit = Visit::invited();
    let _held = visit.region.poll();
    visit.client.accept_conference(ROOM).unwrap();
    let request = visit.region.asked_to_join();
    visit.client.log_out();
    assert_eq!(visit.next(), news(Joined(Err(JoinError::Closed))));
    let leave = receive_reliable(&visit.region.socket);
    sent(&leave, LEAVE, "");
    reply(
        &visit.region.socket,
        40,
        Message::PacketAck(vec![leave.sequence]),
    );
    _ = request.respond(Response::from_string("<llsd/>"));
    receive_reliable(&visit.region.socket);
    logout_reply(&visit.region.socket);
    assert_eq!(visit.next(), Event::Closed(CloseReason::LoggedOut));
    visit.quiet();
    listener_is_gone(&visit.client);
}

#[test]
fn a_crash_answers_the_accept_and_every_send_before_it_closes() {
    for crash in [Crash::Unlocked, Crash::BeforeFlush, Crash::Listener] {
        let visit = Visit::invited();
        let held = visit.region.poll();
        visit.client.accept_conference(ROOM).unwrap();
        let request = visit.region.asked_to_join();
        let id = visit.client.send(Conversation::Nearby, "hi").unwrap();
        lock(&visit.client.state).crash = Some(crash);
        if crash == Crash::Listener {
            held.respond(queued(3, &[invite("again")])).unwrap();
        } else {
            reply(&visit.region.socket, 40, Message::PacketAck(vec![]));
        }
        assert_eq!(visit.next(), Event::Unconfirmed(id), "{crash:?}");
        assert_eq!(visit.next(), news(Joined(Err(JoinError::Closed))));
        assert_eq!(visit.next(), Event::Closed(CloseReason::TimedOut));
        _ = request.respond(Response::from_string("<llsd/>"));
        visit.quiet();
        listener_is_gone(&visit.client);
        let accepted = visit.client.accept_conference(ROOM);
        assert_eq!(accepted, Err(ConferenceError::NotActive));
    }
}

#[test]
fn a_crash_settles_a_line_to_a_conference() {
    let (visit, _held) = Visit::joined();
    let id = visit.client.send_to_conference(ROOM, "hi").unwrap();
    lock(&visit.client.state).crash = Some(Crash::BeforeFlush);
    reply(&visit.region.socket, 40, Message::PacketAck(vec![]));
    assert_eq!(visit.next(), Event::Unconfirmed(id));
    assert_eq!(visit.next(), Event::Closed(CloseReason::TimedOut));
    visit.quiet();
}

#[test]
fn without_listening_nothing_is_asked_and_nobody_invites_her() {
    let (client, events) = Client::new();
    let mut region = Region::admit(&client);
    region.socket = activate(region.socket, &events);
    reply(&region.socket, 20, line(BEN, "hi"));
    assert_eq!(events.recv_timeout(QUIET), Err(RecvTimeoutError::Timeout));
    assert_eq!(
        client.accept_conference(ROOM),
        Err(ConferenceError::NotInvited)
    );
    region.quiet();
}
