// SPDX-License-Identifier: MPL-2.0

use super::simulator::{
    NEXT_REGION, REGION, Simulator, agent, attached_to, chat_in, offer, pass, refusal, standing,
};
use super::teleport::Trip;
use crate::{
    AnnouncedObject, AvatarReports, CircuitId, Event, Message, Packet, Seated, SendId, Session,
    SitFailure, Uuid,
};
use std::time::Duration;

const SECOND: Duration = Duration::from_secs(1);
const BENCH: Uuid = [0xb0; 16];
const UPDATE: Message = Message::AgentUpdate {
    agent: agent(1),
    camera: [128., 128., 25.],
    control_flags: 0,
};

impl Trip {
    /// A region that reports her only once it has heard where she looks from, as Second Life seems
    /// to. Packets for which `is_lost` is true never reach it.
    fn silent(is_lost: impl FnMut(&Message) -> bool) -> Self {
        let mut viewer = Session::new();
        viewer.report_own_avatar();
        viewer.start_login().unwrap();
        viewer.login_succeeded(pass(1), Duration::ZERO).unwrap();
        let mut trip = Self {
            old_circuit: viewer.circuit().unwrap(),
            viewer,
            old: Simulator::default(),
            new: Simulator::named(NEXT_REGION),
            now: Duration::ZERO,
        };
        trip.meet(is_lost);
        trip
    }

    fn meet(&mut self, mut is_lost: impl FnMut(&Message) -> bool) {
        while let Some((circuit, datagram)) = self.viewer.poll_transmit() {
            let message = Packet::decode(&datagram).unwrap().message;
            if is_lost(&message) {
                continue;
            }
            let region = if circuit == self.old_circuit {
                &mut self.old
            } else {
                &mut self.new
            };
            let mut replies = region.receive(&datagram);
            if message == UPDATE {
                replies.push(region.send(standing()));
            }
            for reply in replies {
                self.viewer.receive(circuit, &reply, self.now).unwrap();
            }
        }
    }

    fn pass_time(&mut self, time: Duration) -> Vec<(CircuitId, Message)> {
        let end = self.now + time;
        let mut sent = Vec::new();
        while let Some(due) = self.viewer.deadline().filter(|due| *due <= end) {
            assert!(due >= self.now);
            self.now = due;
            self.viewer.tick(due);
            assert!(self.viewer.deadline().is_none_or(|next| next > due));
            sent.extend(self.lose());
        }
        self.now = end;
        sent
    }

    fn reports(&self) -> AvatarReports {
        self.viewer.avatar_reports(self.now).unwrap()
    }
}

fn updates(sent: &[(CircuitId, Message)]) -> usize {
    sent.iter()
        .filter(|(_, message)| *message == UPDATE)
        .count()
}

#[test]
fn a_region_that_waits_for_an_update_reports_her_and_a_seat_can_be_proven() {
    let mut trip = Trip::silent(|_| false);
    assert!(
        trip.old
            .reliable_messages
            .iter()
            .any(|message| matches!(message, Message::RegionHandshakeReply { flags: 4, .. }))
    );
    assert!(trip.old.reliable_messages.iter().any(|message| matches!(
        message,
        Message::AgentThrottle { circuit_code: 1, rates, .. } if rates[1] > 10_000. && rates[4] > 10_000.
    )));
    let reports = trip.reports();
    assert_eq!(reports.first_reported, Some(Duration::ZERO));
    assert_eq!((reports.updates_sent, reports.attached), (1, Some(false)));

    trip.events();
    let request = trip.viewer.sit(BENCH, trip.now).unwrap();
    trip.old_says(offer(BENCH));
    trip.old_says(attached_to(5));
    let result = Ok(Seated { same_object: true });
    assert_eq!(trip.events(), [Event::Sat { request, result }]);
    let reports = trip.reports();
    assert_eq!((reports.seat_requests, reports.seat_offers), (1, 1));
    assert_eq!((reports.about_her, reports.attached), (2, Some(true)));
    trip.still_chats_in(REGION);
}

#[test]
fn a_lost_update_is_made_up_for_a_second_later() {
    let mut trip = Trip::silent(|message| *message == UPDATE);
    assert_eq!(trip.reports().first_reported, None);
    trip.now = trip.viewer.deadline().unwrap();
    assert_eq!(trip.now, SECOND);
    trip.viewer.tick(trip.now);
    trip.meet(|_| false);
    assert_eq!(trip.reports().first_reported, Some(SECOND));
}

#[test]
fn she_sends_one_update_a_second_until_logout() {
    let mut trip = Trip::silent(|_| false);
    assert_eq!(updates(&trip.pass_time(SECOND * 30)), 30);
    trip.now += SECOND * 20;
    trip.viewer.tick(trip.now);
    assert_eq!(updates(&trip.lose()), 1, "a pause is not made up for");

    trip.chat("pending");
    trip.viewer.log_out(trip.now);
    assert_eq!(updates(&trip.pass_time(SECOND * 3)), 0);
}

/// The region numbers everything it sends, as Second Life does, and one packet in 50 is lost.
#[test]
fn two_days_in_a_region_leave_nothing_behind() {
    let mut trip = Trip::silent(|_| false);
    trip.viewer.sit(BENCH, trip.now).unwrap();
    let before = format!("{:?}", trip.viewer).len();
    for _ in 0..500 {
        trip.old_says(standing());
    }
    let mut largest_by_hour = [0; 48];
    let mut updates = 0;
    for second in 1..=48 * 60 * 60 {
        trip.now = SECOND * second;
        trip.viewer.tick(trip.now);
        let mut says = Vec::new();
        for (_, message) in trip.lose() {
            match message {
                Message::StartPingCheck { ping_id, .. } => {
                    says.push(Message::CompletePingCheck { ping_id });
                }
                message => updates += usize::from(message == UPDATE),
            }
        }
        if second % 5 == 0 {
            says.push(Message::StartPingCheck {
                ping_id: second as u8,
                oldest_unacked: 0,
            });
        }
        if second % 7 == 0 {
            says.extend([standing(), chat_in("hello")]);
        }
        for message in says {
            let datagram = trip.old.send(message);
            if !Packet::decode(&datagram)
                .unwrap()
                .sequence
                .is_multiple_of(50)
            {
                trip.viewer
                    .receive(trip.old_circuit, &datagram, trip.now)
                    .unwrap();
            }
        }
        trip.old.unacknowledged.clear();
        trip.events();
        if second % 60 == 0 {
            let hour = (second as usize - 1) / 3600;
            let size = format!("{:?}", trip.viewer).len();
            largest_by_hour[hour] = size.max(largest_by_hour[hour]);
        }
    }
    assert_eq!(updates, 48 * 60 * 60);
    let [first, .., last] = largest_by_hour;
    assert!(last < first + first / 4, "{largest_by_hour:?}");
    assert!(last < 2 * before, "{before} {largest_by_hour:?}");
}

#[test]
fn a_session_that_did_not_ask_sends_nothing_new() {
    let mut trip = Trip::active();
    assert!(
        trip.old
            .reliable_messages
            .iter()
            .all(|message| match message {
                Message::RegionHandshakeReply { flags, .. } => *flags == 0,
                message => !matches!(message, Message::AgentThrottle { .. }),
            })
    );
    let sent = trip.pass_time(SECOND * 30);
    assert!(
        sent.iter()
            .all(|(_, message)| matches!(message, Message::StartPingCheck { .. }))
    );
}

#[test]
fn each_region_gets_its_own_updates_and_counts() {
    let mut trip = Trip::silent(|_| false);
    let old = trip.old_circuit;
    trip.pass_time(SECOND * 7);
    trip.viewer.teleport(NEXT_REGION, trip.now).unwrap();
    trip.meet(|_| false);
    let new = trip.granted().unwrap();
    trip.lose();
    let crossing = trip.pass_time(SECOND * 2);
    assert_eq!(updates(&crossing), 2);
    assert!(crossing.iter().all(|(c, m)| *m != UPDATE || *c == old));
    while trip.viewer.residence() != Some(new) {
        trip.now = trip.viewer.deadline().unwrap();
        trip.viewer.tick(trip.now);
        trip.meet(|_| false);
    }
    let reports = trip.reports();
    assert_eq!(reports.since_entry, Duration::ZERO);
    assert_eq!((reports.updates_sent, reports.about_her), (1, 1));
    let after = trip.pass_time(SECOND * 5);
    assert_eq!(updates(&after), 5);
    assert!(after.iter().all(|(circuit, _)| *circuit == new));
}

#[test]
fn a_refused_teleport_changes_nothing_for_the_old_region() {
    let mut trip = Trip::silent(|_| false);
    trip.viewer.teleport(NEXT_REGION, trip.now).unwrap();
    trip.meet(|_| false);
    trip.granted().unwrap();
    trip.old_says(refusal("Region full"));
    trip.lose();
    let after = trip.pass_time(SECOND * 5);
    assert_eq!(updates(&after), 5);
    assert_eq!(trip.reports().since_entry, SECOND * 5);
}

#[test]
fn everything_a_region_reports_is_counted_once_by_kind() {
    let unknown = |id| Message::Unknown {
        id,
        payload: vec![1],
    };
    let mut trip = Trip::silent(|message| *message == UPDATE);
    trip.now += SECOND * 40;
    let Message::ObjectUpdate(objects) = attached_to(5) else {
        unreachable!()
    };
    let far = AnnouncedObject {
        number: 40,
        yours: false,
    };
    let late_standing = trip.old.send(standing());
    for message in [
        Message::ObjectUpdateCompressed {
            objects,
            unread: Vec::new(),
        },
        Message::ObjectUpdateCached(vec![far]),
        unknown(15),
        unknown(12),
        unknown(21),
        Message::KillObject(vec![40]),
    ] {
        trip.old_says(message);
    }
    let here = trip.old_circuit;
    for _ in 0..2 {
        trip.viewer.receive(here, &late_standing, trip.now).unwrap();
    }
    trip.viewer.receive(here, &[0; 3], trip.now).unwrap_err();
    let reports = trip.reports();
    assert_eq!(
        reports,
        AvatarReports {
            since_entry: SECOND * 40,
            updates_sent: 1,
            first_reported: Some(SECOND * 40),
            about_her: 2,
            attached: Some(true),
            full: 1,
            compressed: 1,
            cached: 1,
            terse: 1,
            removed: 1,
            unreadable: 2,
            undecodable: 1,
            seat_requests: 0,
            seat_offers: 0,
        }
    );
    assert_eq!(
        reports.to_string(),
        "In the region for 40.0 s. AgentUpdate sent: 1. Own avatar: first reported after 40.0 s, \
         2 times, attached: yes. Object reports: 1 full, 1 compressed, 1 cached, 1 terse, \
         1 removed, 2 unreadable. Undecodable datagrams: 1. Seats: 0 requested, 0 offered."
    );
    trip.viewer.log_out(trip.now);
    trip.old_says(Message::CloseCircuit);
    assert_eq!(trip.viewer.avatar_reports(trip.now), None);
}

/// A region that shows nothing until long after the request, as on Second Life.
#[test]
fn a_seat_shown_late_is_found_without_asking_the_region_again() {
    let mut trip = Trip::silent(|message| *message == UPDATE);
    trip.events();
    let sat = |request: SendId, result| Event::Sat { request, result };
    let request = trip.viewer.sit(BENCH, trip.now).unwrap();
    trip.old_says(offer(BENCH));
    trip.pass_time(SECOND * 10);
    assert_eq!(trip.events(), [sat(request, Err(SitFailure::NotShown))]);
    trip.pass_time(SECOND * 30);
    let is_harmless = |sent: Vec<(_, Message)>| sent.iter().all(|(_, m)| *m == UPDATE);
    for _ in 0..3 {
        let again = trip.viewer.sit(BENCH, trip.now).unwrap();
        assert_eq!(trip.events(), [sat(again, Err(SitFailure::NotShown))]);
        assert!(is_harmless(trip.lose()));
    }
    trip.old_says(attached_to(5));
    assert_eq!(trip.events(), []);
    let again = trip.viewer.sit(BENCH, trip.now).unwrap();
    let there = Seated { same_object: true };
    assert_eq!(trip.events(), [sat(again, Ok(there))]);
    assert_eq!(trip.reports().seat_requests, 1);
    trip.old_says(standing());
    assert_eq!(trip.events(), [Event::Stood]);
}
