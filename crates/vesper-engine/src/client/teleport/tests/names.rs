// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    NameError,
    client::names::tests::{chosen, failed as no_name, page, row},
};
use tiny_http::Request;

const AVATAR: Uuid = Uuid::from_u128(7);

fn look_up_and_leave() -> (Trip, Request, Request, SendId, SendId) {
    let mut trip = Trip::start();
    let queue = trip.harbor.poll();
    let name = trip.client.request_display_name(AVATAR).unwrap();
    trip.harbor.open_names();
    let (lookup, _) = trip.harbor.asked();
    let (_, teleport) = trip.ask();
    (trip, queue, lookup, name, teleport)
}

fn arrive(trip: &mut Trip, queue: Request) {
    let finish = queued(1, "TeleportFinish", &trip.finish().info());
    queue.respond(finish).unwrap();
    let socket = trip.mesa.socket.try_clone().unwrap();
    trip.mesa.socket = admit(socket, "Mesa");
}

fn next_name(trip: &Trip) -> Event {
    loop {
        let event = trip.next();
        if matches!(event, Event::DisplayName { .. }) {
            return event;
        }
        assert!(!matches!(event, Event::Closed(_)));
    }
}

fn answer(region: &Region, name: &str) {
    region.open_names();
    let (request, ids) = region.asked();
    assert_eq!(ids, [AVATAR]);
    request.respond(page(&row(AVATAR, name, ""))).unwrap();
}

#[test]
fn a_lookup_under_way_when_she_arrives_is_asked_again_there() {
    let (mut trip, queue, late, name, teleport) = look_up_and_leave();
    arrive(&mut trip, queue);
    while trip.next() != arrived(teleport, "Mesa") {}
    answer(&trip.mesa, "Ada");
    assert_eq!(next_name(&trip), chosen(name, "Ada"));
    late.respond(page(&row(AVATAR, "Late", ""))).unwrap();
    let after = trip.events.recv_timeout(QUIET);
    assert_eq!(after, Err(RecvTimeoutError::Timeout));
}

#[test]
fn a_service_found_in_the_old_region_is_not_asked_after_she_arrives() {
    let mut trip = Trip::start();
    let queue = trip.harbor.poll();
    let name = trip.client.request_display_name(AVATAR).unwrap();
    let seed = trip.harbor.asked_for_service();
    let (_, teleport) = trip.ask();
    arrive(&mut trip, queue);
    while trip.next() != arrived(teleport, "Mesa") {}
    seed.respond(trip.harbor.service()).unwrap();
    trip.harbor.no_name_is_asked_for();
    answer(&trip.mesa, "Ada");
    assert_eq!(next_name(&trip), chosen(name, "Ada"));
}

#[test]
fn a_lookup_that_the_old_region_drops_waits_for_the_new_one() {
    let (mut trip, queue, lookup, name, teleport) = look_up_and_leave();
    lookup.respond(Response::empty(503)).unwrap();
    trip.harbor.quiet();
    arrive(&mut trip, queue);
    loop {
        let event = trip.next();
        assert!(!matches!(event, Event::DisplayName { .. }));
        if event == arrived(teleport, "Mesa") {
            break;
        }
    }
    answer(&trip.mesa, "Ada");
    assert_eq!(next_name(&trip), chosen(name, "Ada"));
}

#[test]
fn a_refused_teleport_repeats_a_failed_lookup_once() {
    let (trip, queue, lookup, name, teleport) = look_up_and_leave();
    lookup.respond(Response::empty(503)).unwrap();
    trip.harbor.quiet();
    let refusal = queued(1, "TeleportFailed", &refused_info("Region full"));
    queue.respond(refusal).unwrap();
    let refused = failed(teleport, TeleportFailure::Refused("Region full".into()));
    while trip.next() != refused {}
    trip.harbor.open_names();
    let (lookup, _) = trip.harbor.asked();
    lookup.respond(Response::empty(503)).unwrap();
    assert_eq!(next_name(&trip), no_name(name, NameError::Unavailable));
}

#[test]
fn a_logout_during_a_move_answers_the_name_once() {
    let (trip, queue, lookup, name, _) = look_up_and_leave();
    let finish = queued(1, "TeleportFinish", &trip.finish().info());
    queue.respond(finish).unwrap();
    receive_reliable(&trip.mesa.socket);
    trip.client.log_out();
    assert_eq!(next_name(&trip), no_name(name, NameError::Closed));
    lookup.respond(page(&row(AVATAR, "Late", ""))).unwrap();
    let mut rest = std::iter::from_fn(|| trip.events.recv_timeout(QUIET).ok());
    assert!(!rest.any(|event| matches!(event, Event::DisplayName { .. })));
}
