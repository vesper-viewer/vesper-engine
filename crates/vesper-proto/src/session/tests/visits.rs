// SPDX-License-Identifier: MPL-2.0
//! Sends that name the region they are for.

use super::simulator::{
    NEXT_REGION, REGION, Simulator, agent, chat_out, map, map_reply, pass, refusal,
};
use super::teleport::Trip;
use crate::{CircuitId, CloseReason, Event, Message, SendId, SessionError};
use std::time::Duration;

const HANDLE: u64 = (1000 * 256) << 32 | (1000 * 256);

impl Trip {
    fn say_in(&mut self, circuit: CircuitId, text: &str) -> Result<SendId, SessionError> {
        self.viewer.send_in(circuit, chat_out(1, text), self.now)
    }

    fn move_to_mesa(&mut self) -> CircuitId {
        self.ask();
        let new = self.granted().unwrap();
        self.carry();
        self.events();
        assert_eq!(self.viewer.region(), Some(NEXT_REGION));
        new
    }

    /// From Mesa. The old region is then Mesa and the new one Harbor.
    fn move_back(&mut self) -> CircuitId {
        self.old_circuit = self.viewer.circuit().unwrap();
        self.old = std::mem::replace(&mut self.new, Simulator::named(REGION));
        self.viewer.teleport(REGION, self.now).unwrap();
        self.carry();
        let mut found = map(13, REGION);
        found[1].name = REGION.into();
        found[1].x = 1000;
        self.old_says(map_reply(found));
        self.carry();
        let me = agent(1).agent_id;
        let back = self.viewer.begin_move(me, HANDLE, self.now).unwrap();
        self.carry();
        self.events();
        assert_eq!(self.viewer.region(), Some(REGION));
        back
    }
}

fn heard(region: &Simulator) -> Vec<&str> {
    let messages = region.reliable_messages.iter();
    messages
        .filter_map(|message| match message {
            Message::ChatFromViewer { message, .. } => Some(message.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_send_reaches_only_the_region_it_names() {
    let mut trip = Trip::active();
    let old = trip.old_circuit;
    trip.say_in(old, "before").unwrap();
    trip.carry();
    trip.viewer.teleport("Mesa", trip.now).unwrap();
    trip.carry();
    trip.say_in(old, "asked").unwrap();
    trip.carry();

    let new = trip.granted().unwrap();
    for region in [old, new] {
        assert_eq!(trip.say_in(region, "between"), Err(SessionError::NotActive));
    }
    trip.carry();
    assert_eq!(trip.viewer.region(), Some(NEXT_REGION));
    assert_eq!(trip.say_in(old, "after"), Err(SessionError::LeftRegion));
    trip.say_in(new, "here").unwrap();
    trip.carry();
    assert_eq!(heard(&trip.old), ["before", "asked"]);
    assert_eq!(heard(&trip.new), ["here"]);
}

#[test]
fn a_refused_teleport_leaves_the_region_open_for_an_answer() {
    let mut trip = Trip::active();
    let old = trip.old_circuit;
    trip.ask();
    let new = trip.granted().unwrap();
    assert_eq!(trip.say_in(old, "answer"), Err(SessionError::NotActive));
    trip.lose();
    trip.old_says(refusal("full"));
    trip.events();
    assert_eq!(trip.say_in(new, "stray"), Err(SessionError::LeftRegion));
    let id = trip.say_in(old, "answer").unwrap();
    trip.carry();
    assert_eq!(trip.events(), [Event::Acknowledged(id)]);
    assert_eq!(heard(&trip.old), ["answer"]);
}

#[test]
fn coming_back_to_a_region_is_another_visit() {
    let mut trip = Trip::active();
    let first = trip.old_circuit;
    let away = trip.move_to_mesa();
    let back = trip.move_back();
    for over in [first, away] {
        assert_eq!(trip.say_in(over, "stale"), Err(SessionError::LeftRegion));
    }
    trip.say_in(back, "fresh").unwrap();
    trip.carry();
    assert_eq!(heard(&trip.new), ["fresh"]);
}

/// The old region hears nothing from the second part on. Later copies must not go elsewhere.
#[test]
fn no_part_of_a_long_answer_follows_a_teleport() {
    let mut trip = Trip::active();
    let old = trip.old_circuit;
    let first = trip.say_in(old, "part 1").unwrap();
    trip.carry();
    assert_eq!(trip.events(), [Event::Acknowledged(first)]);
    let second = trip.say_in(old, "part 2").unwrap();
    let third = trip
        .viewer
        .send_once_in(old, chat_out(1, "part 3"), trip.now)
        .unwrap();
    trip.viewer.teleport("Mesa", trip.now).unwrap();
    let mut waiting = Vec::new();
    while let Some((circuit, datagram)) = trip.viewer.poll_transmit() {
        assert_eq!(circuit, old);
        waiting.push(datagram);
    }
    let chat = |bytes: &Vec<u8>| {
        let message = crate::Packet::decode(bytes).unwrap().message;
        matches!(message, Message::ChatFromViewer { .. })
    };
    assert_eq!(waiting.iter().filter(|bytes| chat(bytes)).count(), 2);
    for datagram in waiting.iter().filter(|bytes| !chat(bytes)) {
        for reply in trip.old.receive(datagram) {
            trip.viewer.receive(old, &reply, trip.now).unwrap();
        }
    }
    trip.carry();
    trip.granted().unwrap();
    assert_eq!(trip.say_in(old, "part 4"), Err(SessionError::NotActive));
    trip.carry();
    let events = trip.events();
    for part in [second, third] {
        assert!(events.contains(&Event::Unconfirmed(part)));
    }
    assert_eq!(trip.say_in(old, "part 4"), Err(SessionError::LeftRegion));
    let arrived = trip.now;
    while trip.now < arrived + Duration::from_secs(20) {
        trip.now = trip.viewer.deadline().unwrap();
        trip.viewer.tick(trip.now);
        trip.carry();
    }
    assert_eq!(heard(&trip.new), [] as [&str; 0]);
    assert_eq!(trip.events(), []);
}

#[test]
fn a_visit_ends_with_the_session() {
    let mut trip = Trip::active();
    let visit = trip.old_circuit;
    let waiting = trip.say_in(visit, "goodbye").unwrap();
    trip.viewer.log_out(trip.now);
    assert_eq!(trip.say_in(visit, "late"), Err(SessionError::NotActive));
    trip.carry();
    assert_eq!(
        trip.events(),
        [
            Event::Acknowledged(waiting),
            Event::Closed(CloseReason::LoggedOut)
        ]
    );
    assert_eq!(trip.say_in(visit, "gone"), Err(SessionError::LeftRegion));
    assert_eq!(heard(&trip.old), ["goodbye"]);

    trip.viewer.start_login().unwrap();
    assert_eq!(trip.say_in(visit, "gone"), Err(SessionError::LeftRegion));
    trip.viewer.login_succeeded(pass(2), trip.now).unwrap();
    trip.old_circuit = trip.viewer.circuit().unwrap();
    trip.old = Simulator::default();
    trip.carry();
    assert_eq!(trip.events().last(), Some(&Event::Active));
    assert_eq!(trip.say_in(visit, "gone"), Err(SessionError::LeftRegion));
    trip.carry();
    assert_eq!(heard(&trip.old), [] as [&str; 0]);
}
