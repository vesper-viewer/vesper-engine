// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    ConferenceError, ConferenceNews,
    client::conferences::tests::{BEN, ROOM, invite, invited, line, news, no_groups, report, said},
};

fn events(id: i32, list: &[(&str, String)]) -> Response<std::io::Cursor<Vec<u8>>> {
    crate::client::conferences::tests::queued(id, list)
}

fn send_from_mesa(trip: &Trip, text: &str) -> SendId {
    let id = trip.client.send_to_conference(ROOM, text).unwrap();
    let packet = receive_reliable(&trip.mesa.socket);
    let Message::ImprovedInstantMessage(im) = packet.message else {
        panic!("{:?}", packet.message);
    };
    assert_eq!((im.id, im.message.as_str()), (ROOM.into_bytes(), text));
    let ack = Message::PacketAck(vec![packet.sequence]);
    reply(&trip.mesa.socket, 90, ack);
    id
}

#[test]
fn she_stays_in_the_conference_and_a_pending_line_is_unconfirmed() {
    let mut trip = Trip::start();
    let arrival = events(8, &[invite("come")]);
    trip.harbor.poll().respond(arrival).unwrap();
    assert_eq!(trip.harbor_hears(), Message::AgentDataUpdateRequest(AGENT));
    let list = events(9, &[no_groups()]);
    trip.harbor.poll().respond(list).unwrap();
    assert_eq!(trip.next(), invited("come"));
    let held = trip.harbor.poll();
    trip.client.accept_conference(ROOM).unwrap();
    let members = format!("<key>agents</key><array><uuid>{BEN}</uuid></array>");
    trip.harbor.let_in(&members);
    assert_eq!(trip.next(), news(ConferenceNews::Joined(Ok(()))));
    assert_eq!(trip.next(), news(ConferenceNews::Listeners(Some(1))));
    report(trip.next());

    let pending = trip.client.send_to_conference(ROOM, "pending").unwrap();
    receive_reliable(&trip.harbor.socket);
    let (waiting, request) = trip.ask();
    let finish = trip.finish().info();
    held.respond(queued(2, "TeleportFinish", &finish)).unwrap();
    let opening = receive_reliable(&trip.mesa.socket);
    let between = trip.client.send_to_conference(ROOM, "between");
    assert_eq!(between, Err(ConferenceError::NotActive));
    assert_eq!(
        trip.client.accept_conference(ROOM),
        Err(ConferenceError::NotActive)
    );
    trip.harbor_says(line(BEN, "on the way"));
    assert_eq!(trip.next(), said("on the way"));
    drop(opening);
    let socket = trip.mesa.socket.try_clone().unwrap();
    trip.mesa.socket = admit(socket, "Mesa");
    let mut left = vec![Event::Unconfirmed(pending), Event::Unconfirmed(waiting)];
    for _ in 0..2 {
        let event = trip.next();
        left.retain(|expected| *expected != event);
    }
    assert_eq!(left, []);
    assert_eq!(trip.next(), arrived(request, "Mesa"));

    let id = send_from_mesa(&trip, "here now");
    assert_eq!(trip.next(), Event::Acknowledged(id));
    reply(&trip.mesa.socket, 91, line(BEN, "welcome"));
    assert_eq!(trip.next(), said("welcome"));
}

#[test]
fn an_unsorted_invitation_is_sorted_in_the_new_region() {
    let mut trip = Trip::start();
    let queue = events(9, &[invite("come")]);
    trip.harbor.poll().respond(queue).unwrap();
    assert_eq!(trip.harbor_hears(), Message::AgentDataUpdateRequest(AGENT));
    let (_, request) = trip.ask();
    trip.arrive();
    while trip.next() != arrived(request, "Mesa") {}
    assert_eq!(
        receive_reliable(&trip.mesa.socket).message,
        Message::AgentDataUpdateRequest(AGENT)
    );
    trip.mesa.open_queue();
    let list = events(1, &[no_groups()]);
    trip.mesa.poll().respond(list).unwrap();
    assert_eq!(trip.next(), invited("come"));
}

#[test]
fn a_refused_teleport_does_not_make_an_old_list_the_answer() {
    let mut trip = Trip::start();
    let (_, request) = trip.ask();
    let info = refused_info("Region full");
    let refusal = format!("<map><key>Info</key><array><map>{info}</map></array></map>");
    let batch = [invite("come"), ("TeleportFailed", refusal), no_groups()];
    trip.harbor.poll().respond(events(1, &batch)).unwrap();
    assert_eq!(trip.harbor_hears(), Message::AgentDataUpdateRequest(AGENT));
    let refused = failed(request, TeleportFailure::Refused("Region full".into()));
    let held = trip.harbor.poll();
    while trip.next() != refused {}
    let accepted = trip.client.accept_conference(ROOM);
    assert_eq!(accepted, Err(ConferenceError::NotInvited));
    let list = events(2, &[no_groups()]);
    held.respond(list).unwrap();
    while trip.next() != invited("come") {}
}
