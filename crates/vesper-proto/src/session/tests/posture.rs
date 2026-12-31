// SPDX-License-Identifier: MPL-2.0

use super::simulator::{
    NEXT_REGION, REGION, agent, alert, attached_to, chat_in, map, map_reply, offer, refusal,
    standing,
};
use super::teleport::Trip;
use crate::{
    Alert, CloseReason, Event, Message, ObjectId, Packet, Seated, SendId, SessionError, SitFailure,
    TeleportFailure, Uuid,
};
use std::time::Duration;

const SECOND: Duration = Duration::from_secs(1);
const BENCH: Uuid = [0xb0; 16];
const CHAIR: Uuid = [0xc0; 16];
const THERE: Seated = Seated { same_object: true };
const STAND_UP: u32 = 0x0001_0000;

fn sat(request: SendId, result: Result<Seated, SitFailure>) -> Event {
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

    fn receives(&mut self, datagram: &[u8]) {
        let circuit = self.old_circuit;
        self.viewer.receive(circuit, datagram, self.now).unwrap();
    }

    fn seated_on(&mut self, object: Uuid, number: u32) {
        let request = self.sit(object);
        self.sent();
        self.old_says(offer(object));
        self.old_says(attached_to(number));
        self.sent();
        assert_eq!(self.events().last(), Some(&sat(request, Ok(THERE))));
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
        assert_eq!(trip.events(), [sat(request, Ok(THERE))]);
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
fn success_says_when_the_offer_named_something_else() {
    let mut trip = Trip::active();
    let request = trip.sit(BENCH);
    trip.old_says(offer(CHAIR));
    trip.old_says(attached_to(5));
    let elsewhere = Seated { same_object: false };
    assert_eq!(trip.events(), [sat(request, Ok(elsewhere))]);
    let again = trip.sit(BENCH);
    assert_eq!(trip.events(), [sat(again, Ok(elsewhere))]);
}

#[test]
fn half_a_proof_is_no_answer() {
    let someone_else = Message::ObjectUpdate(vec![crate::SceneObject {
        number: 9,
        id: ObjectId([0x33; 16]),
        parent: 5,
        state: 0,
        item: None,
    }]);
    for (answers, failure) in [
        (vec![], SitFailure::NoAnswer),
        (vec![attached_to(5)], SitFailure::NoAnswer),
        (vec![offer(BENCH)], SitFailure::NotShown),
        (vec![offer(BENCH), standing()], SitFailure::NotShown),
        (vec![offer(BENCH), someone_else], SitFailure::NotShown),
    ] {
        let mut trip = Trip::active();
        let request = trip.sit(BENCH);
        for answer in answers {
            trip.old_says(answer);
        }
        trip.wait(Duration::from_millis(9_999));
        assert_eq!(trip.events(), []);
        trip.wait(Duration::from_millis(1));
        assert_eq!(trip.events(), [sat(request, Err(failure))]);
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
        [Event::Message {
            circuit: trip.old_circuit,
            message: chat_in("You cannot sit here")
        }]
    );
    trip.old_says(alert(
        " No room to sit on b0b0b0b0-b0b0-b0b0-b0b0-b0b0b0b0b0b0, try another spot.",
    ));
    let refused = SitFailure::Refused("No room to sit on [hidden] try another spot.".into());
    assert_eq!(trip.events(), [sat(request, Err(refused))]);
    trip.old_says(alert("You are sitting too far away"));
    assert_eq!(trip.events(), []);

    let request = trip.sit(BENCH);
    trip.old_says(Message::AlertMessage(Alert {
        message: "Try elsewhere".into(),
        notices: vec!["CannotSitHere".into()],
    }));
    let refused = SitFailure::Refused("Try elsewhere".into());
    assert_eq!(trip.events(), [sat(request, Err(refused))]);

    let request = trip.sit(BENCH);
    trip.old_says(alert("CANNOT SIT HERE"));
    let refused = SitFailure::Refused("CANNOT SIT HERE".into());
    assert_eq!(trip.events(), [sat(request, Err(refused))]);
}

#[test]
fn a_seat_found_too_late_is_kept() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.wait(SECOND * 10);
    trip.sent();
    trip.events();
    trip.old_says(offer(BENCH));
    assert_eq!(trip.sent(), [Message::AgentSit(agent(1))]);
    trip.old_says(attached_to(5));
    trip.wait(SECOND * 30);
    trip.sent();
    let request = trip.sit(BENCH);
    assert_eq!(trip.events(), [sat(request, Ok(THERE))]);
    assert_eq!(trip.sent(), []);

    let other = trip.sit(CHAIR);
    assert!(stands(&trip.sent()));
    trip.old_says(offer(CHAIR));
    trip.old_says(attached_to(6));
    assert_eq!(trip.events(), [Event::Stood, sat(other, Ok(THERE))]);
}

/// What the region said while a request waited, and whether it can be asked again after that. If
/// not, a failure follows without a word to the region.
#[test]
fn the_region_is_asked_again_only_if_that_cannot_unseat_her() {
    let (asks, silent) = (None, Some(SitFailure::NoAnswer));
    let not_shown = Some(SitFailure::NotShown);
    for (before, answers, bench, chair) in [
        (None, vec![], &silent, &silent),
        (None, vec![offer(BENCH)], &not_shown, &not_shown),
        (Some(standing()), vec![offer(BENCH)], &not_shown, &not_shown),
        (
            Some(attached_to(7)),
            vec![offer(BENCH)],
            &not_shown,
            &not_shown,
        ),
        (None, vec![attached_to(5)], &silent, &asks),
        (Some(standing()), vec![], &asks, &asks),
        (Some(standing()), vec![attached_to(5)], &silent, &asks),
        (None, vec![offer(BENCH), standing()], &asks, &asks),
        (
            Some(attached_to(7)),
            vec![offer(BENCH), attached_to(7)],
            &asks,
            &asks,
        ),
    ] {
        for (object, expected) in [(BENCH, bench), (CHAIR, chair)] {
            let mut trip = Trip::active();
            if let Some(report) = before.clone() {
                trip.old_says(report);
            }
            trip.sit(BENCH);
            for answer in answers.clone() {
                trip.old_says(answer);
                trip.carry();
            }
            trip.wait(SECOND * 40);
            trip.events();
            trip.sent();
            let again = trip.sit(object);
            let sent = trip.sent();
            match expected {
                None => assert_eq!(requests(&sent), [object], "{before:?} {answers:?}"),
                Some(failure) => {
                    assert_eq!(sent, [], "{before:?} {answers:?}");
                    let failed = sat(again, Err(failure.clone()));
                    assert_eq!(trip.events(), [failed]);
                }
            }
        }
    }
}

#[test]
fn a_new_region_has_nothing_to_do_with_a_seat_in_the_old_one() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.old_says(offer(BENCH));
    trip.wait(SECOND * 40);
    trip.viewer.teleport(NEXT_REGION, trip.now).unwrap();
    trip.carry();
    trip.granted().unwrap();
    trip.carry();
    trip.sit(BENCH);
    assert_eq!(requests(&trip.sent()), [BENCH]);
}

#[test]
fn an_offer_from_before_the_last_known_report_is_not_taken() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    let late_offer = trip.old.send(offer(BENCH));
    trip.old_says(attached_to(5));
    trip.old_says(standing());
    trip.wait(SECOND * 40);
    trip.events();
    trip.sit(BENCH);
    trip.sent();
    let here = trip.old_circuit;
    trip.viewer.receive(here, &late_offer, trip.now).unwrap();
    trip.old_says(attached_to(6));
    assert_eq!((trip.sent(), trip.events()), (vec![], vec![]));
}

#[test]
fn a_report_that_still_names_the_old_seat_does_not_prove_the_new_one() {
    let mut trip = Trip::active();
    trip.seated_on(BENCH, 5);
    let request = trip.sit(CHAIR);
    trip.old_says(offer(CHAIR));
    trip.old_says(attached_to(5));
    assert_eq!(trip.events(), []);
    trip.old_says(attached_to(6));
    assert_eq!(trip.events(), [Event::Stood, sat(request, Ok(THERE))]);
}

#[test]
fn no_seat_can_be_asked_for_until_an_old_answer_is_too_late() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.wait(Duration::from_millis(39_999));
    trip.events();
    trip.sent();
    for object in [BENCH, CHAIR] {
        let refused = trip.viewer.sit(object, trip.now);
        assert_eq!(refused, Err(SessionError::SitUnderWay));
    }
    let mut without_offer = trip.clone();
    without_offer.wait(Duration::from_millis(1));
    without_offer.sit(BENCH);

    trip.old_says(alert("No room to sit on the bench"));
    trip.old_says(offer(BENCH));
    trip.old_says(attached_to(5));
    trip.old_says(standing());
    let taken = vec![Message::AgentSit(agent(1))];
    assert_eq!((trip.sent(), trip.events()), (taken, vec![]));
    trip.wait(SECOND * 30);
    trip.sent();
    let request = trip.sit(BENCH);
    trip.old_says(offer(BENCH));
    trip.old_says(attached_to(5));
    assert_eq!(trip.events(), [sat(request, Ok(THERE))]);
}

#[test]
fn the_same_seat_needs_no_request_and_another_one_is_left_first() {
    let mut trip = Trip::active();
    trip.seated_on(BENCH, 5);
    let again = trip.sit(BENCH);
    assert_eq!(trip.events(), [sat(again, Ok(THERE))]);
    assert_eq!(trip.sent(), []);

    let other = trip.sit(CHAIR);
    let sent = trip.sent();
    assert!(stands(&sent));
    assert_eq!(requests(&sent), [CHAIR]);
    trip.old_says(attached_to(5));
    trip.old_says(offer(CHAIR));
    assert_eq!(trip.events(), []);
    trip.old_says(attached_to(6));
    assert_eq!(trip.events(), [Event::Stood, sat(other, Ok(THERE))]);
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
    assert_eq!(trip.events(), [Event::Stood, sat(back, Ok(THERE))]);
}

/// The region moves her while its news is delayed, and then sends something newer.
fn moved_before_asking(newer: Message) -> (Trip, SendId, [Vec<u8>; 2]) {
    let mut trip = Trip::active();
    trip.seated_on(BENCH, 5);
    let late = [standing(), attached_to(7)].map(|report| trip.old.send(report));
    trip.old_says(newer);
    trip.events();
    let request = trip.sit(CHAIR);
    (trip, request, late)
}

#[test]
fn a_report_from_before_the_request_does_not_prove_the_seat() {
    for newer in [
        chat_in("already moved"),
        Message::CompletePingCheck { ping_id: 0 },
    ] {
        for repeats in [false, true] {
            let (mut trip, request, late) = moved_before_asking(newer.clone());
            for datagram in late {
                trip.receives(&datagram);
            }
            if repeats {
                trip.old_says(attached_to(7));
            }
            trip.old_says(offer(CHAIR));
            assert_eq!(trip.events(), [Event::Stood]);
            trip.old_says(attached_to(6));
            assert_eq!(trip.events(), [sat(request, Ok(THERE))]);
        }
    }
}

#[test]
fn a_first_report_that_arrives_late_does_not_prove_the_seat() {
    let mut trip = Trip::active();
    let late = trip.old.send(attached_to(7));
    trip.old_says(Message::CompletePingCheck { ping_id: 0 });
    let request = trip.sit(CHAIR);
    trip.old_says(attached_to(7));
    trip.receives(&late);
    trip.old_says(offer(CHAIR));
    assert_eq!(trip.events(), []);
    trip.old_says(attached_to(6));
    assert_eq!(trip.events(), [sat(request, Ok(THERE))]);
}

#[test]
fn a_new_parent_proves_the_seat_only_after_the_offer() {
    let mut trip = Trip::active();
    trip.seated_on(BENCH, 5);
    let late = trip.old.send(attached_to(7));
    let request = trip.sit(CHAIR);
    trip.old_says(offer(CHAIR));
    trip.receives(&late);
    trip.old_says(attached_to(7));
    assert_eq!(trip.events(), [Event::Stood]);
    trip.old_says(attached_to(6));
    assert_eq!(trip.events(), [sat(request, Ok(THERE))]);
}

#[test]
fn a_refusal_from_before_the_request_does_not_end_it() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    let late = trip.old.send(alert("Cannot sit on the bench"));
    trip.old_says(alert("Cannot sit on the bench"));
    trip.events();
    let request = trip.sit(CHAIR);
    trip.receives(&late);
    trip.old_says(offer(CHAIR));
    trip.old_says(attached_to(6));
    assert_eq!(trip.events(), [sat(request, Ok(THERE))]);
}

#[test]
fn a_standing_report_that_arrives_last_still_counts() {
    let mut trip = Trip::active();
    trip.seated_on(BENCH, 5);
    trip.sit(CHAIR);
    trip.old_says(alert("Cannot sit here"));
    trip.events();
    let back = trip.sit(BENCH);
    let stood = trip.old.send(standing());
    trip.old_says(offer(BENCH));
    trip.old_says(attached_to(5));
    trip.receives(&stood);
    assert_eq!(trip.events(), [Event::Stood, sat(back, Ok(THERE))]);
}

#[test]
fn a_long_history_of_reports_still_tells_an_old_seat_from_a_new_one() {
    let mut trip = Trip::active();
    trip.old_says(attached_to(7));
    trip.sit(CHAIR);
    for _ in 0..100 {
        trip.old_says(attached_to(7));
    }
    trip.old_says(attached_to(5));
    trip.old_says(offer(CHAIR));
    trip.old_says(attached_to(5));
    assert_eq!(trip.events(), []);
}

#[test]
fn an_offer_that_many_reports_overtake_still_proves_the_seat() {
    let mut trip = Trip::active();
    trip.seated_on(BENCH, 5);
    let request = trip.sit(CHAIR);
    trip.old_says(attached_to(5));
    let late = trip.old.send(offer(CHAIR));
    for _ in 0..100 {
        trip.old_says(attached_to(6));
    }
    trip.receives(&late);
    assert_eq!(trip.events(), [Event::Stood, sat(request, Ok(THERE))]);
}

/// The region sent that report before it heard that she takes the seat.
#[test]
fn a_report_from_before_she_took_the_seat_does_not_allow_another_request() {
    for (before, repeat) in [(standing(), standing()), (attached_to(7), attached_to(7))] {
        let mut trip = Trip::active();
        trip.old_says(before);
        trip.sit(CHAIR);
        trip.sent();
        trip.old_says(offer(CHAIR));
        trip.old_says(repeat);
        trip.carry();
        trip.wait(SECOND * 40);
        trip.events();
        trip.sent();
        let again = trip.sit(CHAIR);
        assert_eq!(trip.sent(), []);
        assert_eq!(trip.events(), [sat(again, Err(SitFailure::NotShown))]);
    }
}

#[test]
fn a_compressed_report_counts_like_a_full_one() {
    let compressed = |report| match report {
        Message::ObjectUpdate(objects) => Message::ObjectUpdateCompressed {
            objects,
            unread: vec![],
        },
        _ => unreachable!(),
    };
    let mut trip = Trip::active();
    trip.old_says(compressed(standing()));
    let request = trip.sit(BENCH);
    trip.old_says(offer(BENCH));
    trip.old_says(compressed(attached_to(5)));
    assert_eq!(trip.events().last(), Some(&sat(request, Ok(THERE))));
}

#[test]
fn an_alert_after_an_offer_does_not_allow_another_request() {
    let mut trip = Trip::active();
    trip.old_says(standing());
    trip.sit(BENCH);
    trip.old_says(offer(BENCH));
    trip.old_says(alert("Please take a seat"));
    let too_soon = trip.viewer.sit(BENCH, trip.now);
    assert_eq!(too_soon, Err(SessionError::SitUnderWay));
    trip.wait(SECOND * 30);
    trip.sent();
    trip.events();
    let again = trip.sit(BENCH);
    assert_eq!(trip.sent(), []);
    assert_eq!(trip.events(), [sat(again, Err(SitFailure::NotShown))]);
}

#[test]
fn a_report_after_the_time_for_answers_allows_another_request() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.old_says(offer(BENCH));
    trip.wait(SECOND * 40);
    trip.old_says(standing());
    trip.sent();
    trip.sit(BENCH);
    assert_eq!(requests(&trip.sent()), [BENCH]);
}

#[test]
fn a_very_late_report_from_before_the_offer_does_not_allow_another_request() {
    let mut trip = Trip::active();
    trip.old_says(standing());
    trip.sit(BENCH);
    let old = trip.old.send(standing());
    trip.old_says(offer(BENCH));
    trip.wait(SECOND * 40);
    trip.receives(&old);
    trip.events();
    trip.sent();
    let again = trip.sit(CHAIR);
    assert_eq!(trip.sent(), []);
    assert_eq!(trip.events(), [sat(again, Err(SitFailure::NotShown))]);
}

#[test]
fn the_time_for_answers_starts_again_when_she_takes_a_late_offer() {
    let mut trip = Trip::active();
    trip.old_says(standing());
    trip.sit(BENCH);
    trip.wait(SECOND * 39);
    trip.old_says(offer(BENCH));
    trip.wait(SECOND);
    trip.old_says(standing());
    trip.events();
    trip.sent();
    let too_soon = trip.viewer.sit(CHAIR, trip.now);
    assert_eq!(too_soon, Err(SessionError::SitUnderWay));
    trip.wait(SECOND * 29);
    trip.sent();
    let again = trip.sit(CHAIR);
    assert_eq!(trip.sent(), []);
    assert_eq!(trip.events(), [sat(again, Err(SitFailure::NotShown))]);
}

/// The report was sent with or after the acknowledgement, so she did not sit down.
#[test]
fn a_report_that_overtakes_or_carries_the_acknowledgement_settles_the_offer() {
    for is_carried in [false, true] {
        let mut trip = Trip::active();
        trip.old_says(standing());
        trip.sit(BENCH);
        trip.sent();
        trip.old_says(offer(BENCH));
        let mut taken = Vec::new();
        while let Some((_, datagram)) = trip.viewer.poll_transmit() {
            let packet = Packet::decode(&datagram).unwrap();
            if matches!(packet.message, Message::AgentSit(_)) {
                taken.push(packet.sequence);
            }
        }
        assert_eq!(taken.len(), 1);
        if is_carried {
            let mut report = Packet::decode(&trip.old.send(standing())).unwrap();
            report.appended_acks = taken;
            trip.receives(&report.encode().unwrap());
        } else {
            let acknowledgement = trip.old.send(Message::PacketAck(taken));
            trip.old_says(standing());
            trip.receives(&acknowledgement);
        }
        trip.wait(SECOND * 40);
        trip.old_says(attached_to(7));
        trip.events();
        trip.sent();
        trip.sit(BENCH);
        assert_eq!(trip.events(), [], "{is_carried}");
        assert_eq!(requests(&trip.sent()), [BENCH], "{is_carried}");
    }
}

#[test]
fn an_old_offer_does_not_prove_a_seat_she_takes_after_standing() {
    let mut trip = Trip::active();
    trip.old_says(standing());
    trip.sit(BENCH);
    trip.old_says(offer(BENCH));
    trip.carry();
    trip.wait(SECOND * 10);
    trip.old_says(standing());
    trip.wait(SECOND * 30);
    trip.old_says(attached_to(7));
    trip.events();
    trip.sent();
    trip.sit(BENCH);
    assert_eq!(trip.events(), []);
    assert_eq!(requests(&trip.sent()), [BENCH]);
}

#[test]
fn a_late_offer_is_not_taken_once_she_leaves() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.chat("still on its way");
    trip.viewer.log_out(trip.now);
    trip.sent();
    trip.old_says(offer(BENCH));
    assert!(!trip.sent().contains(&Message::AgentSit(agent(1))));

    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.wait(SECOND * 10);
    trip.sent();
    trip.old_says(offer(BENCH));
    assert_eq!(trip.sent(), [Message::AgentSit(agent(1))]);
    trip.viewer.teleport(NEXT_REGION, trip.now).unwrap();
    trip.old_says(map_reply(map(13, NEXT_REGION)));
    assert!(stands(&trip.sent()));
    trip.wait(SECOND * 5);
    assert!(!trip.sent().contains(&Message::AgentSit(agent(1))));
}

#[test]
fn a_late_proof_does_not_hide_that_she_leaves_a_seat_the_program_knows() {
    let mut trip = Trip::active();
    trip.seated_on(BENCH, 5);
    trip.sit(CHAIR);
    trip.old_says(alert("No room to sit here"));
    let request = trip.sit(BENCH);
    trip.events();
    let stood = trip.old.send(standing());
    trip.old_says(offer(BENCH));
    trip.old_says(attached_to(5));
    trip.wait(SECOND * 11);
    assert_eq!(trip.events(), [sat(request, Err(SitFailure::NotShown))]);
    trip.receives(&stood);
    assert_eq!(trip.events(), []);
    trip.old_says(standing());
    assert_eq!(trip.events(), [Event::Stood]);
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
        assert_eq!(trip.events(), [sat(request, Ok(THERE))]);
        trip.still_chats_in(NEXT_REGION);
    }
}

#[test]
fn a_teleport_the_region_refuses_leaves_an_old_answer_possible() {
    let mut trip = Trip::active();
    trip.sit(BENCH);
    trip.viewer.teleport(NEXT_REGION, trip.now).unwrap();
    trip.old_says(map_reply(map(13, NEXT_REGION)));
    trip.old_says(refusal("Region full"));
    let refused = trip.viewer.sit(CHAIR, trip.now);
    assert_eq!(refused, Err(SessionError::SitUnderWay));
    trip.wait(Duration::from_secs(30));
    trip.viewer.sit(CHAIR, trip.now).unwrap();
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
            camera: [0.; 3],
            control_flags: STAND_UP,
        },
    ] {
        assert_eq!(
            trip.viewer.send(message, trip.now),
            Err(SessionError::Reserved)
        );
    }
}
