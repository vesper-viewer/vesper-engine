// SPDX-License-Identifier: MPL-2.0

use super::simulator::{
    NEXT_REGION, REGION, agent, alert, attached_to, chat_in, map, map_reply, offer, refusal,
    standing,
};
use super::teleport::Trip;
use crate::{
    CloseReason, Event, Message, ObjectId, SendId, SessionError, SitFailure, TeleportFailure, Uuid,
};
use std::time::Duration;

const SECOND: Duration = Duration::from_secs(1);
const BENCH: Uuid = [0xb0; 16];
const CHAIR: Uuid = [0xc0; 16];
const STAND_UP: u32 = 0x0001_0000;

fn sat(request: SendId, result: Result<(), SitFailure>) -> Event {
    Event::Sat { request, result }
}

fn requests(sent: &[Message]) -> Vec<Uuid> {
    let objects = sent.iter().filter_map(|message| match message {
        Message::AgentRequestSit { object, .. } => Some(object.0),
        _ => None,
    });
    objects.collect()
}

fn stands(sent: &[Message]) -> bool {
    let controls = sent.iter().filter_map(|message| match message {
        Message::AgentUpdate { control_flags, .. } => Some(*control_flags),
        _ => None,
    });
    let controls: Vec<_> = controls.collect();
    assert!(controls.is_empty() || controls == [STAND_UP, 0]);
    !controls.is_empty()
}

impl Trip {
    fn sit(&mut self, object: Uuid) -> SendId {
        self.viewer.sit(object, self.now).unwrap()
    }

    fn sent(&mut self) -> Vec<Message> {
        let sent = self.lose().into_iter().map(|(_, message)| message);
        sent.filter(|m| !matches!(m, Message::PacketAck(_)))
            .collect()
    }

    fn seated_on(&mut self, object: Uuid, number: u32) {
        let request = self.sit(object);
        self.sent();
        self.old_says(offer(object));
        self.old_says(attached_to(number));
        self.sent();
        assert_eq!(self.events().last(), Some(&sat(request, Ok(()))));
    }

    fn wait(&mut self, time: Duration) {
        let end = self.now + time;
        while self.viewer.deadline().is_some_and(|due| due < end) {
            self.now = self.viewer.deadline().unwrap();
            self.viewer.tick(self.now);
        }
        self.now = end;
        self.viewer.tick(end);
    }
}

#[test]
fn an_offer_and_a_report_in_either_order_prove_the_seat() {
    for report_first in [false, true] {
        let mut trip = Trip::active();
        trip.old_says(standing());
        let request = trip.sit(BENCH);
        assert_eq!(
            trip.sent(),
            [Message::AgentRequestSit {
                agent: agent(1),
                object: ObjectId(BENCH)
            }]
        );
        assert_eq!(
            trip.viewer.sit(CHAIR, trip.now),
            Err(SessionError::SitUnderWay)
        );
        let mut answers = [offer(BENCH), attached_to(5)];
        if report_first {
            answers.reverse();
        }
        let [first, second] = answers;
        trip.old_says(first);
        assert_eq!(trip.events(), []);
        trip.old_says(second);
        assert_eq!(trip.events(), [sat(request, Ok(()))]);
        assert_eq!(trip.sent(), [Message::AgentSit(agent(1))]);
        trip.wait(SECOND * 12);
        assert!(
            trip.sent()
                .iter()
                .all(|m| matches!(m, Message::StartPingCheck { .. }))
        );

        trip.old_says(attached_to(5));
        assert_eq!(trip.events(), []);
        trip.old_says(standing());
        assert_eq!(trip.events(), [Event::Stood]);
        trip.still_chats_in(REGION);
    }
}

#[test]
fn half_a_proof_is_no_answer() {
    let someone_else = Message::ObjectUpdate(vec![crate::SceneObject {
        id: ObjectId([0x33; 16]),
        parent: 5,
    }]);
    for answers in [
        vec![],
        vec![offer(BENCH)],
        vec![offer(BENCH), standing()],
        vec![offer(BENCH), someone_else],
        vec![attached_to(5)],
    ] {
        let mut trip = Trip::active();
        let request = trip.sit(BENCH);
        for answer in answers {
            trip.old_says(answer);
        }
        trip.wait(Duration::from_millis(9_999));
        assert_eq!(trip.events(), []);
        trip.wait(Duration::from_millis(1));
        assert_eq!(trip.events(), [sat(request, Err(SitFailure::NoAnswer))]);
        trip.sent();
        trip.wait(SECOND * 20);
        assert_eq!(requests(&trip.sent()), [] as [Uuid; 0]);
        trip.still_chats_in(REGION);
    }
}

#[test]
fn a_lost_request_is_sent_again_until_the_limit() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.wait(SECOND * 10);
    assert_eq!(requests(&trip.sent()), [BENCH; 4]);
}

#[test]
fn a_refusal_says_why_without_naming_anything() {
    let mut trip = Trip::active();
    let request = trip.sit(BENCH);
    trip.old_says(alert("Welcome to the site. Please visit us."));
    trip.old_says(chat_in("You cannot sit here"));
    assert_eq!(
        trip.events(),
        [Event::Message(chat_in("You cannot sit here"))]
    );
    trip.old_says(alert(
        " No room to sit on b0b0b0b0-b0b0-b0b0-b0b0-b0b0b0b0b0b0, try another spot.",
    ));
    let refused = SitFailure::Refused("No room to sit on [hidden] try another spot.".into());
    assert_eq!(trip.events(), [sat(request, Err(refused))]);
    trip.old_says(alert("You are sitting too far away"));
    assert_eq!(trip.events(), []);

    let request = trip.sit(BENCH);
    trip.old_says(Message::AlertMessage {
        message: "Try elsewhere".into(),
        notices: vec!["CannotSitHere".into()],
    });
    let refused = SitFailure::Refused("Try elsewhere".into());
    assert_eq!(trip.events(), [sat(request, Err(refused))]);
}

#[test]
fn late_answers_about_another_seat_change_nothing() {
    let mut trip = Trip::active();
    let first = trip.sit(BENCH);
    trip.wait(SECOND * 10);
    assert_eq!(trip.events(), [sat(first, Err(SitFailure::NoAnswer))]);

    let second = trip.sit(CHAIR);
    trip.sent();
    trip.old_says(alert("No room to sit here"));
    trip.old_says(offer(BENCH));
    trip.old_says(attached_to(5));
    assert_eq!(trip.sent(), []);
    trip.old_says(standing());
    trip.old_says(attached_to(5));
    trip.old_says(offer(CHAIR));
    assert_eq!(trip.events(), []);
    trip.old_says(attached_to(6));
    assert_eq!(trip.events(), [sat(second, Ok(()))]);
}

#[test]
fn unanswered_requests_for_two_seats_leave_only_a_third_provable() {
    for (wanted, result) in [(BENCH, Err(SitFailure::NoAnswer)), ([0xd0; 16], Ok(()))] {
        let mut trip = Trip::active();
        for object in [BENCH, CHAIR] {
            trip.sit(object);
            trip.wait(SECOND * 10);
        }
        trip.events();
        let request = trip.sit(wanted);
        trip.old_says(offer(BENCH));
        trip.old_says(attached_to(6));
        assert_eq!(trip.events(), []);
        trip.old_says(offer(wanted));
        trip.old_says(attached_to(7));
        trip.wait(SECOND * 10);
        assert_eq!(trip.events(), [sat(request, result)]);
    }
}

#[test]
fn each_unanswered_seat_is_forgotten_in_its_own_time() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.wait(SECOND * 25);
    trip.sit(CHAIR);
    trip.wait(SECOND * 15);
    trip.events();
    let request = trip.sit(BENCH);
    trip.old_says(offer(BENCH));
    trip.old_says(attached_to(5));
    assert_eq!(trip.events(), [sat(request, Ok(()))]);
}

#[test]
fn a_refusal_that_may_be_late_waits_for_the_limit() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.wait(SECOND * 10);
    trip.events();
    for _ in 0..2 {
        let request = trip.sit(BENCH);
        trip.old_says(alert("No room to sit here"));
        assert_eq!(trip.events(), []);
        trip.wait(SECOND * 10);
        let refused = SitFailure::Refused("No room to sit here".into());
        assert_eq!(trip.events(), [sat(request, Err(refused))]);
    }
    trip.wait(SECOND * 30);
    let request = trip.sit(BENCH);
    trip.old_says(alert("No room to sit here"));
    let refused = SitFailure::Refused("No room to sit here".into());
    assert_eq!(trip.events(), [sat(request, Err(refused))]);
}

#[test]
fn a_late_offer_of_the_same_seat_still_counts() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.wait(SECOND * 10);
    trip.events();
    let request = trip.sit(BENCH);
    trip.old_says(attached_to(5));
    trip.old_says(offer(BENCH));
    assert_eq!(trip.events(), [sat(request, Ok(()))]);
}

#[test]
fn a_seat_found_too_late_is_left_and_taken_again() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.wait(SECOND * 10);
    trip.old_says(offer(BENCH));
    trip.old_says(attached_to(5));
    trip.events();
    trip.sent();
    let request = trip.sit(BENCH);
    let sent = trip.sent();
    assert!(stands(&sent) && matches!(sent.last(), Some(Message::AgentRequestSit { .. })));
    trip.old_says(standing());
    trip.old_says(attached_to(5));
    assert_eq!(trip.events(), []);
    trip.old_says(offer(BENCH));
    assert_eq!(trip.events(), [sat(request, Ok(()))]);
}

#[test]
fn a_report_from_before_the_request_proves_nothing() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.wait(SECOND * 10);
    let late_offer = trip.old.send(offer(BENCH));
    trip.old_says(attached_to(5));
    trip.events();
    let request = trip.sit(BENCH);
    let here = trip.old_circuit;
    trip.viewer.receive(here, &late_offer, trip.now).unwrap();
    assert_eq!(trip.events(), []);
    trip.old_says(standing());
    trip.old_says(attached_to(5));
    assert_eq!(trip.events(), [sat(request, Ok(()))]);
}

#[test]
fn the_same_seat_needs_no_request_and_another_one_is_left_first() {
    let mut trip = Trip::active();
    trip.seated_on(BENCH, 5);
    let again = trip.sit(BENCH);
    assert_eq!(trip.events(), [sat(again, Ok(()))]);
    assert_eq!(trip.sent(), []);

    let other = trip.sit(CHAIR);
    let sent = trip.sent();
    assert!(stands(&sent));
    assert_eq!(requests(&sent), [CHAIR]);
    trip.old_says(attached_to(5));
    trip.old_says(offer(CHAIR));
    assert_eq!(trip.events(), []);
    trip.old_says(attached_to(6));
    assert_eq!(trip.events(), [Event::Stood, sat(other, Ok(()))]);
}

#[test]
fn a_seat_she_was_told_to_leave_is_asked_for_again() {
    let mut trip = Trip::active();
    trip.seated_on(BENCH, 5);
    trip.sit(CHAIR);
    trip.sent();
    trip.old_says(alert("No room to sit here"));
    trip.events();

    let back = trip.sit(BENCH);
    let sent = trip.sent();
    assert!(stands(&sent));
    assert_eq!(requests(&sent), [BENCH]);
    assert_eq!(trip.events(), []);
    trip.old_says(standing());
    trip.old_says(offer(BENCH));
    trip.old_says(attached_to(5));
    assert_eq!(trip.events(), [Event::Stood, sat(back, Ok(()))]);
}

#[test]
fn an_old_report_that_arrives_late_does_not_unseat_her() {
    let mut trip = Trip::active();
    let standing = trip.old.send(standing());
    trip.seated_on(BENCH, 5);
    let here = trip.old_circuit;
    trip.viewer.receive(here, &standing, trip.now).unwrap();
    assert_eq!(trip.events(), []);
}

#[test]
fn a_teleport_stands_her_up_and_ends_a_waiting_request() {
    for seated in [false, true] {
        let mut trip = Trip::active();
        let mut expected = Vec::new();
        if seated {
            trip.seated_on(BENCH, 5);
        } else {
            let request = trip.sit(BENCH);
            expected.push(sat(request, Err(SitFailure::Interrupted)));
        }
        trip.sent();
        let teleport = trip.viewer.teleport(NEXT_REGION, trip.now).unwrap();
        assert_eq!(
            trip.viewer.sit(CHAIR, trip.now),
            Err(SessionError::TeleportUnderWay)
        );
        assert!(!stands(&trip.sent()));
        trip.old_says(map_reply(map(13, NEXT_REGION)));
        let sent = trip.sent();
        assert!(stands(&sent));
        assert!(matches!(
            sent.last(),
            Some(Message::TeleportLocationRequest { .. })
        ));
        assert_eq!(trip.events(), expected);
        trip.old_says(offer(BENCH));
        trip.old_says(standing());
        assert_eq!(
            trip.events(),
            if seated { vec![Event::Stood] } else { vec![] }
        );

        trip.granted().unwrap();
        trip.carry();
        assert_eq!(
            trip.events(),
            [Event::Teleported {
                request: teleport,
                result: Ok(NEXT_REGION.into())
            }]
        );
        let request = trip.sit(BENCH);
        assert!(!stands(&trip.sent()));
        trip.new_says(attached_to(9));
        trip.new_says(offer(BENCH));
        assert_eq!(trip.events(), [sat(request, Ok(()))]);
        trip.still_chats_in(NEXT_REGION);
    }
}

#[test]
fn she_keeps_her_seat_until_the_region_is_asked() {
    let mut trip = Trip::active();
    trip.seated_on(BENCH, 5);
    trip.viewer.teleport(NEXT_REGION, trip.now).unwrap();
    trip.sent();
    trip.old_says(map_reply(map(254, NEXT_REGION)));
    assert!(!stands(&trip.sent()));
    assert!(matches!(
        trip.events()[..],
        [Event::Teleported {
            result: Err(TeleportFailure::Offline),
            ..
        }]
    ));

    trip.viewer.teleport(NEXT_REGION, trip.now).unwrap();
    trip.old_says(map_reply(map(13, NEXT_REGION)));
    trip.old_says(standing());
    trip.old_says(refusal("Region full"));
    assert!(matches!(
        trip.events()[..],
        [
            Event::Stood,
            Event::Teleported {
                result: Err(TeleportFailure::Refused(_)),
                ..
            }
        ]
    ));
    trip.seated_on(BENCH, 5);
}

#[test]
fn a_session_that_never_asked_sends_no_controls() {
    let mut trip = Trip::active();
    trip.old_says(attached_to(5));
    trip.viewer.teleport(NEXT_REGION, trip.now).unwrap();
    trip.old_says(map_reply(map(13, NEXT_REGION)));
    assert!(!stands(&trip.sent()));
}

#[test]
fn leaving_or_losing_the_session_ends_a_waiting_request_first() {
    let mut trip = Trip::active();
    let request = trip.sit(BENCH);
    trip.viewer.log_out(trip.now);
    assert_eq!(trip.events(), [sat(request, Err(SitFailure::Interrupted))]);
    trip.old_says(offer(BENCH));
    trip.old_says(attached_to(5));
    assert_eq!(
        trip.viewer.sit(BENCH, trip.now),
        Err(SessionError::NotActive)
    );
    assert_eq!(
        trip.wait_for(1),
        [Event::Closed(CloseReason::LogoutUnconfirmed)]
    );

    let mut trip = Trip::active();
    let request = trip.sit(BENCH);
    trip.old_says(Message::CloseCircuit);
    assert_eq!(
        trip.events(),
        [
            sat(request, Err(SitFailure::Interrupted)),
            Event::Closed(CloseReason::ClosedBySimulator)
        ]
    );
}

#[test]
fn only_the_session_controls_the_seat() {
    let mut trip = Trip::active();
    for message in [
        Message::AgentSit(agent(1)),
        Message::AgentRequestSit {
            agent: agent(1),
            object: ObjectId(BENCH),
        },
        Message::AgentUpdate {
            agent: agent(1),
            control_flags: STAND_UP,
        },
    ] {
        assert_eq!(
            trip.viewer.send(message, trip.now),
            Err(SessionError::Reserved)
        );
    }
}
