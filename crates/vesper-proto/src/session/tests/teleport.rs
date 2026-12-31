// SPDX-License-Identifier: MPL-2.0

use super::super::CircuitId;
use super::simulator::{
    NEXT_HANDLE, NEXT_REGION, REGION, Simulator, agent, chat_in, chat_out, map, map_reply, pass,
    refusal, region_id,
};
use crate::{CloseReason, Event, Message, Packet, SendId, Session, SessionError, TeleportFailure};
use std::time::Duration;

const SECOND: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_secs(30);
const NOWHERE: CircuitId = CircuitId(0);

/// Two regions. Nothing travels until a test carries it.
#[derive(Clone)]
pub(super) struct Trip {
    pub viewer: Session,
    pub old: Simulator,
    pub old_circuit: CircuitId,
    pub new: Simulator,
    pub now: Duration,
}

impl Trip {
    pub fn active() -> Self {
        let mut viewer = Session::new();
        viewer.start_login().unwrap();
        viewer.login_succeeded(pass(1), Duration::ZERO).unwrap();
        let mut trip = Self {
            old_circuit: viewer.circuit().unwrap(),
            viewer,
            old: Simulator::default(),
            new: Simulator::named(NEXT_REGION),
            now: Duration::ZERO,
        };
        trip.carry();
        assert_eq!(trip.events().last(), Some(&Event::Active));
        trip
    }

    /// Carries everything both ways until nobody has anything to say.
    pub fn carry(&mut self) {
        while let Some((circuit, datagram)) = self.viewer.poll_transmit() {
            let region = if circuit == self.old_circuit {
                &mut self.old
            } else {
                &mut self.new
            };
            for reply in region.receive(&datagram) {
                self.viewer.receive(circuit, &reply, self.now).unwrap();
            }
        }
    }

    pub fn lose(&mut self) -> Vec<(CircuitId, Message)> {
        std::iter::from_fn(|| self.viewer.poll_transmit())
            .map(|(circuit, datagram)| (circuit, Packet::decode(&datagram).unwrap().message))
            .collect()
    }

    pub fn events(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.viewer.poll_event())
            .filter(|event| {
                !matches!(event, Event::Objects { .. })
                    && !matches!(event, Event::Message { message, .. }
                        if !matches!(message, Message::ChatFromSimulator { .. }))
            })
            .collect()
    }

    pub fn old_says(&mut self, message: Message) {
        let datagram = self.old.send(message);
        self.viewer
            .receive(self.old_circuit, &datagram, self.now)
            .unwrap();
    }

    pub fn new_says(&mut self, message: Message) {
        let circuit = self.viewer.circuit().unwrap();
        let datagram = self.new.send(message);
        self.viewer.receive(circuit, &datagram, self.now).unwrap();
    }

    pub fn chat(&mut self, text: &str) -> SendId {
        self.viewer.send(chat_out(1, text), self.now).unwrap()
    }

    /// A message the old region never confirms, then an accepted request for the new region.
    pub fn ask(&mut self) -> (SendId, SendId) {
        let waiting = self.viewer.send_once(chat_out(1, "waiting"), self.now);
        self.lose();
        let request = self.viewer.teleport("mesa", self.now).unwrap();
        self.carry();
        (waiting.unwrap(), request)
    }

    pub fn granted(&mut self) -> Option<CircuitId> {
        self.viewer
            .begin_move(agent(1).agent_id, NEXT_HANDLE, self.now)
    }

    /// Ticks through every deadline while everything sent is lost, until this many events appear.
    pub fn wait_for(&mut self, count: usize) -> Vec<Event> {
        let mut events = self.events();
        while events.len() < count {
            self.now = self.viewer.deadline().unwrap();
            self.viewer.tick(self.now);
            self.lose();
            events.extend(self.events());
        }
        events
    }

    pub fn still_chats_in(&mut self, region: &str) {
        assert_eq!(self.viewer.region(), Some(region));
        assert_eq!(self.viewer.region_id(), Some(region_id(region)));
        let id = self.chat("after");
        self.carry();
        assert_eq!(self.events(), [Event::Acknowledged(id)]);
        let heard = |region: &Simulator| {
            let chats = region.reliable_messages.iter();
            chats.filter(|m| **m == chat_out(1, "after")).count()
        };
        let (old, new) = (heard(&self.old), heard(&self.new));
        assert_eq!((old, new), if region == REGION { (1, 0) } else { (0, 1) });
    }
}

fn failed(request: SendId, failure: TeleportFailure) -> Event {
    Event::Teleported {
        request,
        result: Err(failure),
    }
}

fn arrived(request: SendId, region: &str) -> Event {
    Event::Teleported {
        request,
        result: Ok(region.into()),
    }
}

#[test]
fn arriving_settles_the_old_region_and_moves_the_session() {
    let mut trip = Trip::active();
    let (waiting, request) = trip.ask();
    assert!(matches!(
        trip.old.reliable_messages.last(),
        Some(Message::TeleportLocationRequest { region_handle, .. }) if *region_handle == NEXT_HANDLE
    ));
    let new = trip.granted().unwrap();
    assert!(trip.viewer.holds(trip.old_circuit) && trip.viewer.holds(new));
    assert_eq!(trip.viewer.region(), Some(REGION));
    assert_eq!(
        trip.viewer.send(chat_out(1, "between"), trip.now),
        Err(SessionError::NotActive)
    );
    trip.old_says(chat_in("last words"));
    trip.carry();
    assert_eq!(
        trip.events(),
        [
            Event::Message {
                circuit: trip.old_circuit,
                message: chat_in("last words")
            },
            Event::Unconfirmed(waiting),
            arrived(request, NEXT_REGION)
        ]
    );
    assert!(!trip.viewer.holds(trip.old_circuit));
    assert!(
        trip.old
            .reliable_messages
            .iter()
            .all(|m| *m != Message::CloseCircuit)
    );

    trip.old_says(chat_in("late"));
    trip.old_says(refusal("late"));
    trip.old_says(Message::CloseCircuit);
    assert_eq!(trip.granted(), None);
    assert_eq!(trip.events(), []);
    trip.still_chats_in(NEXT_REGION);
}

#[test]
fn a_refusal_keeps_the_session_and_says_why() {
    for halfway in [false, true] {
        let mut trip = Trip::active();
        let (waiting, request) = trip.ask();
        let new = halfway.then(|| trip.granted().unwrap());
        trip.lose();
        trip.old_says(refusal("Region full"));
        let refused = TeleportFailure::Refused("Region full".into());
        assert_eq!(trip.events(), [failed(request, refused)]);
        assert!(!trip.viewer.holds(new.unwrap_or(NOWHERE)));
        assert_eq!(trip.granted(), None);
        let sent = trip.lose();
        assert!(sent.iter().all(|(circuit, message)| match message {
            Message::PacketAck(_) => *circuit == trip.old_circuit,
            Message::CloseCircuit => Some(*circuit) == new,
            _ => false,
        }));
        assert_eq!(trip.wait_for(1), [Event::Unconfirmed(waiting)]);
        trip.still_chats_in(REGION);
    }
}

#[test]
fn a_refusal_through_the_event_queue_counts_too() {
    let mut trip = Trip::active();
    let (_, request) = trip.ask();
    let reason = || "Region full".to_owned();
    let here = trip.old_circuit;
    trip.viewer
        .teleport_refused(here, [9; 16], reason(), trip.now);
    assert_eq!(trip.events(), []);
    let me = agent(1).agent_id;
    trip.viewer
        .teleport_refused(NOWHERE, me, reason(), trip.now);
    assert_eq!(trip.events(), []);
    trip.viewer.teleport_refused(here, me, reason(), trip.now);
    trip.viewer.teleport_refused(here, me, reason(), trip.now);
    let refused = TeleportFailure::Refused(reason());
    assert_eq!(trip.events(), [failed(request, refused)]);
}

#[test]
fn the_map_can_say_that_a_region_is_offline_or_unknown() {
    let search = |trip: &mut Trip| {
        let waiting = trip.chat("waiting");
        let request = trip.viewer.teleport(" Mesa ", trip.now).unwrap();
        trip.lose();
        (waiting, request)
    };

    let mut trip = Trip::active();
    let (waiting, request) = search(&mut trip);
    trip.old_says(map_reply(map(254, "Mesa")));
    assert_eq!(trip.events(), [failed(request, TeleportFailure::Offline)]);
    trip.now += SECOND * 2;
    trip.viewer.tick(trip.now);
    let search_again = |(_, m): &(_, Message)| matches!(m, Message::MapNameRequest { .. });
    assert!(!trip.lose().iter().any(search_again));
    assert_eq!(trip.wait_for(1), [Event::Unconfirmed(waiting)]);

    let mut trip = Trip::active();
    let (waiting, request) = search(&mut trip);
    let [partial, _, last]: [_; 3] = map(13, "Mesa").try_into().unwrap();
    trip.old_says(map_reply(vec![partial, last]));
    assert_eq!(trip.events(), []);
    let events = trip.wait_for(2);
    assert!(events.contains(&Event::Unconfirmed(waiting)));
    assert!(events.contains(&failed(request, TeleportFailure::UnknownRegion)));
    assert!(trip.now <= SECOND * 5);
    trip.still_chats_in(REGION);
}

#[test]
fn a_name_matches_in_any_case() {
    let mut trip = Trip::active();
    trip.viewer.teleport("CAFÉ MESA", trip.now).unwrap();
    trip.lose();
    trip.old_says(map_reply(map(254, "Café Mesa")));
    assert_eq!(trip.events(), []);
    let mut found = map(13, "CAFÉ MESA");
    found[1].name = "Café Mesa".into();
    trip.old_says(map_reply(found));
    let sent = trip.lose();
    assert!(
        sent.iter()
            .any(|(_, m)| matches!(m, Message::TeleportLocationRequest { .. }))
    );
}

#[test]
fn a_match_overtaken_by_the_end_of_the_map_is_still_found() {
    let mut trip = Trip::active();
    trip.viewer.teleport("Mesa", trip.now).unwrap();
    trip.lose();
    let [_, found, last]: [_; 3] = map(13, "Mesa").try_into().unwrap();
    trip.old_says(map_reply(vec![last]));
    trip.old_says(map_reply(vec![found.clone()]));
    trip.old_says(map_reply(vec![found]));
    let sent = trip.lose();
    let asked = sent
        .iter()
        .filter(|(_, m)| matches!(m, Message::TeleportLocationRequest { .. }));
    assert_eq!(asked.count(), 1);
}

#[test]
fn no_answer_ends_the_attempt_in_time_and_a_late_one_changes_nothing() {
    let mut trip = Trip::active();
    let (waiting, request) = trip.ask();
    let asked_at = trip.now;
    let events = trip.wait_for(2);
    assert_eq!(
        events,
        [
            Event::Unconfirmed(waiting),
            failed(request, TeleportFailure::NoAnswer)
        ]
    );
    assert!(trip.now - asked_at < RETRY);
    assert_eq!(trip.granted(), None);
    trip.old_says(refusal("too late"));
    assert_eq!(trip.events(), []);
    trip.still_chats_in(REGION);
}

#[test]
fn an_answer_that_waited_past_the_limit_is_late() {
    let mut trip = Trip::active();
    let (_, request) = trip.ask();
    trip.now += SECOND * 25;
    assert_eq!(trip.granted(), None);
    assert_eq!(trip.events(), [failed(request, TeleportFailure::NoAnswer)]);
}

#[test]
fn a_late_refusal_does_not_end_the_next_attempt() {
    let mut trip = Trip::active();
    trip.ask();
    trip.wait_for(2);
    let (_, request) = trip.ask();
    trip.old_says(refusal("for the first attempt"));
    assert_eq!(trip.events(), []);
    trip.granted().unwrap();
    trip.carry();
    assert_eq!(trip.events().last(), Some(&arrived(request, NEXT_REGION)));
}

#[test]
fn a_refusal_that_may_be_late_is_reported_only_at_the_limit() {
    let mut trip = Trip::active();
    trip.ask();
    trip.wait_for(2);
    let refused = |text: &str| TeleportFailure::Refused(text.into());
    for reason in ["for the first attempt", "for the second attempt"] {
        let (_, request) = trip.ask();
        let asked_at = trip.now;
        trip.old_says(refusal(reason));
        trip.old_says(refusal(reason));
        assert_eq!(trip.events(), []);
        assert_eq!(trip.wait_for(2)[1], failed(request, refused(reason)));
        assert!((SECOND * 25..RETRY).contains(&(trip.now - asked_at)));
    }

    trip.now += RETRY;
    let (_, request) = trip.ask();
    trip.old_says(refusal("full"));
    assert_eq!(trip.events(), [failed(request, refused("full"))]);
}

#[test]
fn a_repeated_refusal_does_not_end_the_next_attempt() {
    let mut trip = Trip::active();
    let (_, first) = trip.ask();
    trip.old_says(refusal("full"));
    let refused = TeleportFailure::Refused("full".into());
    assert_eq!(trip.events(), [failed(first, refused)]);
    let (_, second) = trip.ask();
    trip.now += SECOND * 9;
    trip.old_says(refusal("full"));
    let ended = |event: &Event| matches!(event, Event::Teleported { .. });
    assert!(!trip.events().iter().any(ended));
    trip.granted().unwrap();
    trip.carry();
    assert_eq!(trip.events().last(), Some(&arrived(second, NEXT_REGION)));
}

#[test]
fn a_refusal_that_may_be_late_does_not_stop_a_move() {
    for later in [0, 11, 24] {
        let mut trip = Trip::active();
        trip.ask();
        trip.wait_for(2);
        trip.now += SECOND * 5;
        let (_, request) = trip.ask();
        trip.granted().unwrap();
        trip.now += SECOND * later;
        trip.old_says(refusal("for the first attempt"));
        trip.carry();
        assert_eq!(trip.events().last(), Some(&arrived(request, NEXT_REGION)));
    }
}

/// OpenSimulator refuses 25 seconds after it agreed if the avatar did not arrive.
#[test]
fn a_refusal_after_a_retry_was_granted_keeps_the_session() {
    for (pause, delay) in [(0, 5), (0, 25), (5, 5), (5, 25)] {
        let mut trip = Trip::active();
        trip.ask();
        trip.wait_for(2);
        trip.now += SECOND * pause;
        let (_, request) = trip.ask();
        let asked_at = trip.now;
        let new = trip.granted().unwrap();
        let opening = trip.viewer.poll_transmit().unwrap().1;
        let ack = trip.new.receive(&opening).remove(0);
        trip.viewer.receive(new, &ack, trip.now).unwrap();
        trip.now += SECOND * delay;
        trip.old_says(refusal("full"));
        let refused = TeleportFailure::Refused("full".into());
        assert!(trip.wait_for(2).contains(&failed(request, refused)));
        assert!(trip.now - asked_at < RETRY);
        assert!(!trip.viewer.holds(new));
        trip.still_chats_in(REGION);
    }
}

#[test]
fn a_refusal_from_before_the_region_agreed_does_not_hide_a_broken_move() {
    let mut trip = Trip::active();
    trip.ask();
    trip.wait_for(2);
    let (_, request) = trip.ask();
    trip.old_says(refusal("full"));
    let new = trip.granted().unwrap();
    let opening = trip.viewer.poll_transmit().unwrap().1;
    let ack = trip.new.receive(&opening).remove(0);
    trip.viewer.receive(new, &ack, trip.now).unwrap();
    let events = trip.wait_for(3);
    assert!(events.contains(&failed(request, TeleportFailure::Closed)));
    assert_eq!(events.last(), Some(&Event::Closed(CloseReason::TimedOut)));
}

#[test]
fn a_new_region_that_never_answers_leaves_the_session_in_the_old_one() {
    let mut trip = Trip::active();
    let (waiting, request) = trip.ask();
    let new = trip.granted().unwrap();
    let events = trip.wait_for(2);
    assert!(events.contains(&Event::Unconfirmed(waiting)));
    assert!(events.contains(&failed(request, TeleportFailure::Unreachable)));
    assert!(!trip.viewer.holds(new));
    trip.still_chats_in(REGION);
}

#[test]
fn a_socket_that_cannot_open_leaves_the_session_in_the_old_region() {
    let mut trip = Trip::active();
    let (_, request) = trip.ask();
    trip.granted().unwrap();
    trip.viewer.cannot_move(trip.now);
    let unreachable = failed(request, TeleportFailure::Unreachable);
    assert_eq!(trip.events(), [unreachable]);
    trip.still_chats_in(REGION);
}

#[test]
fn a_socket_that_cannot_open_after_the_old_region_closed_ends_the_session() {
    let mut trip = Trip::active();
    let (waiting, request) = trip.ask();
    trip.granted().unwrap();
    trip.old_says(Message::CloseCircuit);
    trip.viewer.cannot_move(trip.now);
    assert_eq!(
        trip.events(),
        [
            Event::Unconfirmed(waiting),
            failed(request, TeleportFailure::Closed),
            Event::Closed(CloseReason::Unreachable)
        ]
    );
}

#[test]
fn losing_both_regions_halfway_closes_once() {
    let mut trip = Trip::active();
    let (waiting, request) = trip.ask();
    let old = trip.old_circuit;
    trip.granted().unwrap();
    trip.old_says(Message::CloseCircuit);
    assert_eq!(trip.events(), [Event::Unconfirmed(waiting)]);
    assert!(!trip.viewer.holds(old));
    assert_eq!(
        trip.wait_for(2),
        [
            failed(request, TeleportFailure::Closed),
            Event::Closed(CloseReason::Unreachable)
        ]
    );
    assert_eq!(trip.viewer.deadline(), None);
}

#[test]
fn the_move_goes_on_when_only_the_old_region_is_gone() {
    let mut trip = Trip::active();
    let (_, request) = trip.ask();
    let new = trip.granted().unwrap();
    trip.old_says(Message::CloseCircuit);
    let mut sent = std::iter::from_fn(|| trip.viewer.poll_transmit());
    let (_, opening) = sent.find(|(circuit, _)| *circuit == new).unwrap();
    for reply in trip.new.receive(&opening) {
        trip.viewer.receive(new, &reply, trip.now).unwrap();
    }
    assert_eq!(
        (trip.viewer.region(), trip.viewer.region_id()),
        (None, None)
    );
    let (me, old) = (agent(1).agent_id, trip.old_circuit);
    trip.viewer
        .teleport_refused(old, me, "no longer matters".into(), trip.now);
    trip.carry();
    assert_eq!(trip.events().last(), Some(&arrived(request, NEXT_REGION)));
    trip.still_chats_in(NEXT_REGION);
    trip.viewer.log_out(trip.now);
    trip.carry();
    assert_eq!(trip.events(), [Event::Closed(CloseReason::LoggedOut)]);
}

/// The new region may have the avatar while the old one still answers, so staying is a guess.
#[test]
fn an_unconfirmed_admission_ends_the_session() {
    let mut trip = Trip::active();
    let (waiting, request) = trip.ask();
    let asked_at = trip.now;
    let new = trip.granted().unwrap();
    let opening = trip.viewer.poll_transmit().unwrap().1;
    let ack = trip.new.receive(&opening).remove(0);
    trip.viewer.receive(new, &ack, trip.now).unwrap();
    let events = trip.wait_for(2);
    assert_eq!(
        events,
        [
            Event::Unconfirmed(waiting),
            failed(request, TeleportFailure::Closed),
            Event::Closed(CloseReason::TimedOut)
        ]
    );
    assert!(trip.now - asked_at < RETRY);
}

#[test]
fn a_new_region_that_closes_after_the_request_to_enter_proves_nothing() {
    for refused in [true, false] {
        let mut trip = Trip::active();
        let (_, request) = trip.ask();
        let new = trip.granted().unwrap();
        let opening = trip.viewer.poll_transmit().unwrap().1;
        let ack = trip.new.receive(&opening).remove(0);
        trip.viewer.receive(new, &ack, trip.now).unwrap();
        trip.new_says(Message::CloseCircuit);
        assert_eq!(trip.events(), []);
        if refused {
            trip.now += Duration::from_millis(25_500);
            trip.old_says(refusal("Problems connecting"));
            let reason = TeleportFailure::Refused("Problems connecting".into());
            assert_eq!(trip.events(), [failed(request, reason)]);
        } else {
            let last = trip.wait_for(3).pop();
            assert_eq!(last, Some(Event::Closed(CloseReason::TimedOut)));
        }
    }
}

#[test]
fn an_answer_just_before_the_limit_still_has_time_to_move() {
    let mut trip = Trip::active();
    let (_, request) = trip.ask();
    trip.now += SECOND * 25 - Duration::from_millis(1);
    trip.granted().unwrap();
    trip.now += SECOND;
    trip.viewer.tick(trip.now);
    trip.carry();
    assert_eq!(trip.events().last(), Some(&arrived(request, NEXT_REGION)));
}

#[test]
fn only_one_attempt_runs_and_only_from_an_active_region() {
    let mut trip = Trip::active();
    for bad in ["", "  ", "nul\0", &"x".repeat(255)] {
        let refused = trip.viewer.teleport(bad, trip.now);
        assert!(matches!(refused, Err(SessionError::Packet(_))), "{bad:?}");
    }
    trip.ask();
    assert_eq!(
        trip.viewer.teleport("Mesa", trip.now),
        Err(SessionError::TeleportUnderWay)
    );
    trip.viewer.log_out(trip.now);
    assert_eq!(
        trip.viewer.teleport("Mesa", trip.now),
        Err(SessionError::NotActive)
    );
    assert_eq!(
        Session::new().teleport("Mesa", trip.now),
        Err(SessionError::NotActive)
    );
}

#[test]
fn going_to_the_current_region_arrives_without_asking() {
    let mut trip = Trip::active();
    let request = trip.viewer.teleport("harbor", trip.now).unwrap();
    assert_eq!(trip.events(), [arrived(request, REGION)]);
    assert_eq!(trip.lose(), []);
}

#[test]
fn only_the_region_that_was_asked_for_can_take_the_avatar() {
    let mut trip = Trip::active();
    trip.ask();
    let me = agent(1).agent_id;
    let elsewhere = trip.viewer.begin_move(me, NEXT_HANDLE + 256, trip.now);
    let someone = trip.viewer.begin_move([9; 16], NEXT_HANDLE, trip.now);
    assert_eq!((elsewhere, someone), (None, None));
    assert!(trip.granted().is_some());
    assert_eq!(trip.granted(), None);
}

#[test]
fn a_program_cannot_send_the_teleport_messages_itself() {
    let mut trip = Trip::active();
    for message in [
        Message::TeleportCancel(agent(1)),
        Message::MapNameRequest {
            agent: agent(1),
            name: "Mesa".into(),
        },
        Message::TeleportLocationRequest {
            agent: agent(1),
            region_handle: NEXT_HANDLE,
            position: [0.; 3],
            look_at: [0.; 3],
        },
    ] {
        let sent = trip.viewer.send(message, trip.now);
        assert_eq!(sent, Err(SessionError::Reserved));
    }
}

#[test]
fn a_kick_from_either_region_ends_everything() {
    for from_new in [false, true] {
        let mut trip = Trip::active();
        let (waiting, request) = trip.ask();
        trip.granted().unwrap();
        let kick = Message::KickUser {
            target_ip: [0; 4],
            target_port: 0,
            agent: agent(1),
            reason: "maintenance".into(),
        };
        if from_new {
            trip.new_says(kick);
        } else {
            trip.old_says(kick);
        }
        assert_eq!(
            trip.events(),
            [
                Event::Unconfirmed(waiting),
                failed(request, TeleportFailure::Closed),
                Event::Closed(CloseReason::Kicked("maintenance".into()))
            ]
        );
    }
}

#[test]
fn logging_out_halfway_needs_an_answer_from_both_regions() {
    for new_answers in [true, false] {
        let mut trip = Trip::active();
        let request = trip.viewer.teleport("Mesa", trip.now).unwrap();
        trip.carry();
        trip.granted().unwrap();
        trip.viewer.log_out(trip.now);
        trip.new.logged_out = !new_answers;
        trip.carry();
        let events = trip.wait_for(2);
        let reason = if new_answers {
            CloseReason::LoggedOut
        } else {
            CloseReason::LogoutUnconfirmed
        };
        assert_eq!(
            events,
            [
                failed(request, TeleportFailure::Closed),
                Event::Closed(reason)
            ]
        );
        assert!(trip.now <= SECOND * 5);
    }
}

#[test]
fn the_old_region_alone_cannot_confirm_a_logout_halfway() {
    let mut trip = Trip::active();
    trip.ask();
    trip.granted().unwrap();
    trip.viewer.log_out(trip.now);
    trip.wait_for(2);
    let request = loop {
        trip.now = trip.viewer.deadline().unwrap();
        trip.viewer.tick(trip.now);
        let sent = std::iter::from_fn(|| trip.viewer.poll_transmit());
        let mut old = sent.filter(|(circuit, _)| *circuit == trip.old_circuit);
        if trip.now >= SECOND * 5
            && let Some((_, last)) = old.find(|(_, datagram)| {
                let packet = Packet::decode(datagram).unwrap();
                packet.message == Message::LogoutRequest { agent: agent(1) }
            })
        {
            break last;
        }
    };
    for reply in trip.old.receive(&request) {
        trip.viewer
            .receive(trip.old_circuit, &reply, trip.now)
            .unwrap();
    }
    assert_eq!(
        trip.events(),
        [Event::Closed(CloseReason::LogoutUnconfirmed)]
    );
}

#[test]
fn a_refusal_does_not_repeat_addresses_or_ids() {
    for private in [
        "http://sim.example:9000/",
        "192.0.2.7:13000.",
        "127.1",
        "[2001:db8::7]:13000",
        "[2001:db8::]:13000",
        "2001:0:0:0:0:0:0:1:13000",
        "fe80::1%eth0",
        "::1",
        "fe::",
        "sim.internal",
        "sim1234",
        "ip-10-0-12-34",
        "(localhost)",
        "{simhost:13000}",
        "`simhost:13000`",
        ":13000",
        "11111111-2222-3333-4444-555555555555",
        "aaaaaaaa_bbbb_cccc_dddd_eeeeeeeeeeee",
        "abcdefabcdefabcdefabcdefabcdefab",
        "/CAPS/AbCdEfGhIjKl",
        "3141592653",
        "12345",
        "1",
        "\u{1b}[31m",
        "\u{202e}",
    ] {
        let mut trip = Trip::active();
        let (_, request) = trip.ask();
        trip.old_says(refusal(&format!("Could not\nuse {private} here")));
        let refused = TeleportFailure::Refused("Could not use [hidden] here".into());
        assert_eq!(trip.events(), [failed(request, refused)], "{private}");
    }
}

#[test]
fn an_ordinary_refusal_is_repeated_as_it_is() {
    for (reason, shown) in [
        (
            "Couldn't teleport to \"Mesa Verde 2\": the region is full (limit 100). Try again!",
            None,
        ),
        (
            "Región llena – espere.",
            Some("Región llena [hidden] espere."),
        ),
        (" ", Some("no reason given")),
    ] {
        let mut trip = Trip::active();
        let (_, request) = trip.ask();
        trip.old_says(refusal(reason));
        let refused = TeleportFailure::Refused(shown.unwrap_or(reason).into());
        assert_eq!(trip.events(), [failed(request, refused)]);
    }
}

/// A program can retry every 30 seconds for days.
#[test]
fn thousands_of_teleports_leave_nothing_behind() {
    let mut trip = Trip::active();
    let round = |trip: &mut Trip| {
        for reason in [None, Some("full"), None] {
            let (_, request) = trip.ask();
            if let Some(reason) = reason {
                trip.old_says(refusal(reason));
            }
            let results = trip.wait_for(2);
            assert!(results.iter().any(
                |event| matches!(event, Event::Teleported { request: r, .. } if *r == request)
            ));
            trip.now += RETRY;
            trip.viewer.tick(trip.now);
            trip.carry();
            trip.events();
        }
        format!("{:?}", trip.viewer).len()
    };
    let early = (0..20).map(|_| round(&mut trip)).max().unwrap();
    let late = (0..2_000).map(|_| round(&mut trip)).max().unwrap();
    assert!(late < early + 200, "{early} grew to {late}");
}
