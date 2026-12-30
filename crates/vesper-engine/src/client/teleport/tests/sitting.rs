// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    SitError, SitFailure,
    client::{
        crash_tests::hears_where_she_looks,
        sit::tests::{CHAIR, THERE, attached_to, offer, sat},
        support::receive,
    },
};

fn hears_a_request_to_sit(region: &UdpSocket, sequence: u32) {
    let packet = receive_reliable(region);
    reply(region, sequence, Message::PacketAck(vec![packet.sequence]));
    assert!(matches!(packet.message, Message::AgentRequestSit { .. }));
}

fn stands_before_leaving(trip: &mut Trip) -> bool {
    let mut stood = false;
    loop {
        let packet = receive(&trip.harbor.socket);
        if packet.reliable {
            trip.harbor_says(Message::PacketAck(vec![packet.sequence]));
        }
        match packet.message {
            Message::AgentUpdate { control_flags, .. } => stood |= control_flags == 0x0001_0000,
            Message::TeleportLocationRequest { .. } => return stood,
            _ => {}
        }
    }
}

fn leave(trip: &mut Trip) -> SendId {
    let request = trip.client.teleport("Mesa").unwrap();
    assert_eq!(trip.client.sit(CHAIR), Err(SitError::Busy));
    while !matches!(trip.harbor_hears(), Message::MapNameRequest { .. }) {}
    trip.map(13);
    request
}

#[test]
fn she_stands_up_to_leave_and_sits_again_where_she_arrives() {
    let mut trip = Trip::start();
    let request = trip.client.sit(CHAIR).unwrap();
    hears_a_request_to_sit(&trip.harbor.socket, 30);
    trip.harbor_says(offer(CHAIR));
    trip.harbor_says(attached_to(5));
    assert_eq!(trip.next(), sat(request, Ok(THERE)));

    let request = leave(&mut trip);
    assert!(stands_before_leaving(&mut trip));
    trip.harbor_says(attached_to(0));
    assert_eq!(trip.next(), Event::Stood);
    trip.arrive();
    assert_eq!(trip.next(), arrived(request, "Mesa"));
    hears_where_she_looks(&trip.mesa.socket);
    let reports = trip.client.avatar_reports().unwrap();
    assert_eq!((reports.first_reported, reports.seat_requests), (None, 0));

    let request = trip.client.sit(CHAIR).unwrap();
    hears_a_request_to_sit(&trip.mesa.socket, 30);
    trip.harbor_says(attached_to(5));
    reply(&trip.mesa.socket, 31, offer(CHAIR));
    assert_eq!(
        trip.events.recv_timeout(QUIET),
        Err(RecvTimeoutError::Timeout)
    );
    reply(&trip.mesa.socket, 32, attached_to(9));
    assert_eq!(trip.next(), sat(request, Ok(THERE)));
}

#[test]
fn leaving_ends_a_waiting_request_to_sit() {
    let mut trip = Trip::start();
    let sitting = trip.client.sit(CHAIR).unwrap();
    hears_a_request_to_sit(&trip.harbor.socket, 30);
    let request = leave(&mut trip);
    assert!(stands_before_leaving(&mut trip));
    assert_eq!(trip.next(), sat(sitting, Err(SitFailure::Interrupted)));
    trip.arrive();
    assert_eq!(trip.next(), arrived(request, "Mesa"));
}
