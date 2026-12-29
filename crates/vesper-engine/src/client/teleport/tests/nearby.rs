// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    Nearby, NearbyEvent, Position,
    client::nearby::tests::{appeared, listed, someone},
};

const ADA: Uuid = Uuid::from_u128(7);
const BEN: Uuid = Uuid::from_u128(8);
const THERE: [u8; 3] = [10, 20, 6];
const ELSEWHERE: [u8; 3] = [30, 40, 6];

fn nearby(region: &str, others: &[(Uuid, [u8; 3])]) -> Option<Nearby> {
    Some(Nearby {
        region: region.into(),
        me: Some(Position {
            x: 77,
            y: 88,
            height: Some(24),
        }),
        others: others
            .iter()
            .map(|(id, position)| someone(*id, *position, false))
            .collect(),
    })
}

fn with_ada() -> Trip {
    let mut trip = Trip::start();
    let nobody_yet = Nearby {
        region: "Harbor".into(),
        me: None,
        others: vec![],
    };
    assert_eq!(trip.client.nearby_avatars(), Some(nobody_yet));
    trip.harbor_says(listed(&[(ADA, THERE)]));
    assert_eq!(trip.next(), appeared(ADA, THERE));
    trip
}

/// Mesa reports before it admits her.
fn mesa_lists_ben(trip: &Trip) {
    let mesa = &trip.mesa.socket;
    let (_, client) = mesa.peek_from(&mut [0; 4096]).unwrap();
    let early = Packet::new(30, listed(&[(BEN, THERE)])).encode().unwrap();
    mesa.send_to(&early, client).unwrap();
}

fn is_quiet(trip: &Trip) {
    let next = trip.events.recv_timeout(QUIET);
    assert_eq!(next, Err(RecvTimeoutError::Timeout));
}

#[test]
fn a_new_region_starts_over_with_its_own_avatars() {
    let mut trip = with_ada();
    let (waiting, request) = trip.ask();
    trip.agree();
    mesa_lists_ben(&trip);
    trip.harbor_says(listed(&[(ADA, ELSEWHERE)]));
    is_quiet(&trip);
    assert_eq!(
        trip.client.nearby_avatars(),
        nearby("Harbor", &[(ADA, ELSEWHERE)])
    );

    let socket = trip.mesa.socket.try_clone().unwrap();
    trip.mesa.socket = admit(socket, "Mesa");
    assert_eq!(trip.next(), Event::Unconfirmed(waiting));
    assert_eq!(trip.next(), arrived(request, "Mesa"));
    assert_eq!(trip.next(), appeared(BEN, THERE));
    trip.harbor_says(listed(&[(ADA, THERE)]));
    is_quiet(&trip);
    assert_eq!(
        trip.client.nearby_avatars(),
        nearby("Mesa", &[(BEN, THERE)])
    );
}

#[test]
fn a_refused_move_changes_nothing() {
    let mut trip = with_ada();
    let (_, request) = trip.ask();
    trip.agree();
    mesa_lists_ben(&trip);
    let refusal = queued(2, "TeleportFailed", &refused_info("Region full"));
    trip.harbor.poll().respond(refusal).unwrap();
    let refused = failed(request, TeleportFailure::Refused("Region full".into()));
    assert_eq!(trip.next(), refused);
    trip.harbor_says(listed(&[(ADA, ELSEWHERE)]));
    is_quiet(&trip);
    assert_eq!(
        trip.client.nearby_avatars(),
        nearby("Harbor", &[(ADA, ELSEWHERE)])
    );
}

#[test]
fn someone_who_is_no_longer_listed_leaves() {
    let mut trip = with_ada();
    trip.harbor_says(listed(&[]));
    trip.later(Duration::from_secs(29));
    is_quiet(&trip);
    trip.later(Duration::from_secs(31));
    assert_eq!(trip.next(), Event::Nearby(NearbyEvent::Left(ADA)));
    assert_eq!(trip.client.nearby_avatars(), nearby("Harbor", &[]));
}

#[test]
fn a_report_still_waiting_after_a_pause_is_heard_first() {
    let mut trip = with_ada();
    trip.harbor_says(listed(&[]));
    is_quiet(&trip);
    let later = clock::now() + Duration::from_secs(31);
    let ping = Message::StartPingCheck {
        ping_id: 1,
        oldest_unacked: 0,
    };
    let mut state = lock(&trip.client.state);
    let harbor = state.session.residence().unwrap();
    for (sequence, message) in [(80, ping), (81, listed(&[(ADA, THERE)]))] {
        let waiting = Packet::new(sequence, message).encode().unwrap();
        state.process(Some((harbor, &waiting)), later);
    }
    state.process(None, later);
    drop(state);
    is_quiet(&trip);
}

#[test]
fn logout_ends_the_list_and_the_next_login_starts_over() {
    let mut trip = with_ada();
    let id = trip.client.send(Conversation::Nearby, "waiting").unwrap();
    let sent = receive_reliable(&trip.harbor.socket).sequence;
    trip.client.log_out();
    assert_eq!(trip.client.nearby_avatars(), None);
    trip.harbor_says(listed(&[(ADA, THERE), (BEN, THERE)]));
    trip.harbor_says(Message::PacketAck(vec![sent]));
    assert_eq!(trip.next(), Event::Acknowledged(id));
    trip.harbor.finish_logout(&trip.events);
    assert_eq!(trip.client.nearby_avatars(), None);

    let again = Region::enter(&trip.client, &trip.events);
    reply(&again.socket, 6, listed(&[(ADA, THERE)]));
    assert_eq!(trip.next(), appeared(ADA, THERE));
}
