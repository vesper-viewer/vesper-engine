// SPDX-License-Identifier: MPL-2.0
#[cfg(all(
    feature = "region-events",
    feature = "unattended-login",
    target_os = "linux"
))]
mod secrets;

#[cfg(all(
    feature = "display-names",
    feature = "region-events",
    target_os = "linux"
))]
mod opensim;
#[cfg(all(
    feature = "region-events",
    feature = "unattended-login",
    target_os = "linux"
))]
pub(crate) use secrets::{SECRETS, debug_output};

use super::OutfitError;
use crate::{
    Client, CloseReason, Conversation, Event, Outfit, PieceState, SendId, Uuid,
    client::{
        crash_tests::{CRASHES, crash_on_next_packet, hears_where_she_looks, log_in, until_closed},
        lock,
        support::{AGENT, WAIT, activate, logout_reply, receive_reliable, reply},
    },
    clock,
    outfit::tests::{attached, avatar, saved, wear_item},
};
#[cfg(feature = "sitting")]
use crate::{
    SitFailure,
    client::sit::tests::{CHAIR, THERE, attached_to, offer, sat},
};
use std::{net::UdpSocket, sync::mpsc::Receiver, time::Duration};
use vesper_proto::{Alert, Message};

pub(crate) const HAT: u128 = 1;
pub(crate) const SCARF: u128 = 2;
const TAIL: u128 = 3;
/// The sitting test reports her with this number too.
const HER_NUMBER: u32 = 9;
const ON: PieceState = PieceState::Worn { point: 7 };

pub(crate) fn dressed(items: &[u128]) -> Message {
    let items = items.iter().map(|item| attached(*item, HER_NUMBER));
    let her = avatar(Uuid::from_bytes(AGENT.agent_id), HER_NUMBER);
    Message::ObjectUpdate(std::iter::once(her).chain(items).collect())
}

pub(crate) fn puts_on(item: u128) -> Message {
    Message::ObjectUpdate(vec![attached(item, HER_NUMBER)])
}

/// Returns once the client knows what the region shows on her.
#[cfg(feature = "region-events")]
pub(crate) fn wait_until_dressed(client: &Client) {
    let is_dressed = || {
        let state = lock(&client.state);
        let mut lines = state.link.iter().flat_map(|link| &link.lines);
        lines.any(|line| !line.wardrobe.items().is_empty())
    };
    let started = clock::now();
    while !is_dressed() {
        assert!(clock::now() < started + WAIT, "nothing was put on her");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The inventory answers with these items.
pub(crate) fn read_as(client: &Client, request: SendId, items: &[u128]) {
    lock(&client.state).outfit_read(request, Some(saved(items)));
}

pub(crate) fn much_later(client: &Client, seconds: u64) {
    let later = clock::now() + Duration::from_secs(seconds);
    let mut state = lock(&client.state);
    if let Some(request) = &mut state.outfit {
        request.look_again = Duration::ZERO;
    }
    state.tend_outfit(later);
}

pub(crate) fn looked(event: Event, expected: SendId) -> Outfit {
    match event {
        Event::Outfit { request, outfit } if request == expected => outfit,
        other => panic!("{other:?}"),
    }
}

pub(crate) fn states(outfit: &Outfit) -> Vec<PieceState> {
    let pieces = outfit.pieces.iter().flatten();
    pieces.map(|piece| piece.state.clone()).collect()
}

struct Room {
    client: Client,
    events: Receiver<Event>,
    region: UdpSocket,
    sequence: u32,
}

impl Room {
    fn enter(worn: &[u128]) -> Self {
        let (client, events) = Client::new();
        Self::arrive(client, events, worn)
    }

    fn arrive(client: Client, events: Receiver<Event>, worn: &[u128]) -> Self {
        let region = activate(log_in(&client), &events);
        let mut room = Self {
            client,
            events,
            region,
            sequence: 20,
        };
        room.says(dressed(worn));
        room.still_chats();
        room
    }

    fn says(&mut self, message: Message) {
        self.sequence += 1;
        reply(&self.region, self.sequence, message);
    }

    fn hears(&mut self) -> Message {
        let packet = receive_reliable(&self.region);
        self.says(Message::PacketAck(vec![packet.sequence]));
        packet.message
    }

    fn next(&self) -> Event {
        self.events.recv_timeout(WAIT).unwrap()
    }

    fn still_chats(&mut self) {
        let id = self.client.send(Conversation::Nearby, "after").unwrap();
        assert!(matches!(self.hears(), Message::ChatFromViewer { .. }));
        assert_eq!(self.next(), Event::Acknowledged(id));
    }

    fn is_asked_for(&mut self, item: u128) {
        let wear = wear_item(Uuid::from_u128(item));
        let agent = AGENT;
        assert_eq!(
            self.hears(),
            Message::RezSingleAttachmentFromInv { agent, wear }
        );
    }

    /// She wears a hat, and the region has been asked for her scarf.
    fn repairing() -> (Self, SendId) {
        let mut room = Self::enter(&[HAT]);
        let request = room.client.wear_missing().unwrap();
        read_as(&room.client, request, &[HAT, SCARF]);
        much_later(&room.client, 61);
        room.is_asked_for(SCARF);
        (room, request)
    }

    fn refuses(&mut self, text: &str) {
        self.says(Message::AlertMessage(Alert {
            message: text.into(),
            notices: Vec::new(),
        }));
    }
}

#[test]
fn a_check_changes_nothing_and_a_repair_asks_only_for_what_is_missing() {
    let mut room = Room::enter(&[HAT]);
    let check = room.client.check_outfit().unwrap();
    assert_eq!(room.client.check_outfit(), Err(OutfitError::Busy));
    assert_eq!(room.client.wear_missing(), Err(OutfitError::Busy));
    read_as(&room.client, check, &[HAT, SCARF, TAIL]);
    much_later(&room.client, 61);
    let outfit = looked(room.next(), check);
    let missing = PieceState::Missing;
    assert_eq!(states(&outfit), [ON, missing.clone(), missing]);
    assert!(outfit.evidence.complete);
    room.still_chats();

    let repair = room.client.wear_missing().unwrap();
    read_as(&room.client, repair, &[HAT, SCARF, TAIL]);
    much_later(&room.client, 61);
    room.is_asked_for(SCARF);
    room.still_chats();
    room.says(puts_on(SCARF));
    room.is_asked_for(TAIL);
    room.says(puts_on(TAIL));
    let outfit = looked(room.next(), repair);
    assert_eq!(states(&outfit), [ON, ON, ON]);
    let asks = outfit.pieces.unwrap().into_iter().map(|piece| piece.asks);
    assert_eq!(asks.collect::<Vec<_>>(), [0, 1, 1]);
    room.still_chats();
}

#[test]
fn a_repair_right_after_a_check_asks_at_once() {
    let mut room = Room::enter(&[HAT]);
    let check = room.client.check_outfit().unwrap();
    read_as(&room.client, check, &[HAT, SCARF]);
    much_later(&room.client, 61);
    looked(room.next(), check);
    let soon = clock::now() + Duration::from_secs(62);
    let repair = room.client.look_at_outfit(true, soon).unwrap();
    room.is_asked_for(SCARF);
    room.says(puts_on(SCARF));
    assert_eq!(states(&looked(room.next(), repair)), [ON, ON]);
}

#[test]
fn a_repair_right_after_a_check_still_asks_about_what_was_only_mentioned() {
    let mut room = Room::enter(&[HAT]);
    let number = attached(SCARF, HER_NUMBER).number;
    let yours = false;
    room.says(Message::ObjectUpdateCached(vec![
        vesper_proto::AnnouncedObject { number, yours },
    ]));
    room.still_chats();
    let described = Message::RequestMultipleObjects {
        agent: AGENT,
        objects: vec![number],
    };
    let check = room.client.check_outfit().unwrap();
    read_as(&room.client, check, &[HAT, SCARF]);
    assert_eq!(room.hears(), described);
    much_later(&room.client, 11);
    assert_eq!(room.hears(), described);
    much_later(&room.client, 61);
    let outfit = looked(room.next(), check);
    assert_eq!(states(&outfit), [ON, PieceState::Missing]);

    let soon = clock::now() + Duration::from_secs(62);
    let repair = room.client.look_at_outfit(true, soon).unwrap();
    assert_eq!(room.hears(), described);
    room.says(puts_on(SCARF));
    let outfit = looked(room.next(), repair);
    assert_eq!(states(&outfit), [ON, ON]);
    assert_eq!(outfit.pieces.unwrap()[1].asks, 0);
}

#[test]
fn a_new_check_replaces_the_last_one() {
    let mut room = Room::enter(&[HAT]);
    let check = room.client.check_outfit().unwrap();
    read_as(&room.client, check, &[HAT, SCARF]);
    much_later(&room.client, 61);
    looked(room.next(), check);
    let soon = clock::now() + Duration::from_secs(62);
    let check = room.client.look_at_outfit(false, soon).unwrap();
    read_as(&room.client, check, &[HAT]);
    assert_eq!(states(&looked(room.next(), check)), [ON]);
    let repair = room.client.look_at_outfit(true, soon).unwrap();
    room.still_chats();
    read_as(&room.client, repair, &[HAT]);
    assert_eq!(states(&looked(room.next(), repair)), [ON]);
}

#[test]
fn a_region_that_waits_to_hear_where_she_looks_shows_her_outfit() {
    let (client, events) = Client::new();
    let region = activate(log_in(&client), &events);
    let check = client.check_outfit().unwrap();
    read_as(&client, check, &[HAT, SCARF]);
    hears_where_she_looks(&region);
    reply(&region, 21, dressed(&[HAT, SCARF]));
    let outfit = looked(events.recv_timeout(WAIT).unwrap(), check);
    assert!(outfit.evidence.avatar_reported);
    assert_eq!(states(&outfit), [ON, ON]);
}

#[test]
fn a_refusal_carries_the_reason_and_no_id() {
    let (mut room, request) = Room::repairing();
    room.says(Message::AlertMessage(Alert {
        message: "The region restarts soon.".into(),
        notices: Vec::new(),
    }));
    room.refuses(&format!("Cannot attach {} here.", Uuid::from_u128(SCARF)));
    room.still_chats();
    for (later, round) in [(100, 2), (300, 3)] {
        much_later(&room.client, later);
        room.is_asked_for(SCARF);
        room.refuses(&format!("Cannot attach it, try {round}."));
        room.still_chats();
    }
    much_later(&room.client, 400);
    let outfit = looked(room.next(), request);
    let refused = PieceState::Refused("Cannot attach it, try 3.".into());
    assert_eq!(states(&outfit), [ON, refused]);
}

#[cfg(feature = "sitting")]
#[test]
fn an_alert_about_a_piece_and_a_seat_refuses_neither() {
    let (mut room, repair) = Room::repairing();
    let seat = room.client.sit(CHAIR).unwrap();
    assert!(matches!(room.hears(), Message::AgentRequestSit { .. }));
    room.refuses("Cannot attach Sit HUD.");
    room.still_chats();
    room.says(offer(CHAIR));
    assert_eq!(room.hears(), Message::AgentSit(AGENT));
    room.says(attached_to(5));
    assert_eq!(room.next(), sat(seat, Ok(THERE)));

    much_later(&room.client, 100);
    much_later(&room.client, 200);
    room.is_asked_for(SCARF);
    room.refuses("Cannot attach Sit HUD.");
    room.still_chats();
    room.client.log_out();
    let outfit = looked(room.next(), repair);
    let refused = PieceState::Refused("Cannot attach Sit HUD.".into());
    assert_eq!(
        states(&outfit),
        [ON, refused],
        "no seat is waiting any more"
    );

    let (mut room, repair) = Room::repairing();
    let seat = room.client.sit(CHAIR).unwrap();
    assert!(matches!(room.hears(), Message::AgentRequestSit { .. }));
    room.refuses("Cannot attach Sit HUD.");
    room.still_chats();
    room.client.log_out();
    let (sits, outfits): (Vec<_>, Vec<_>) = [room.next(), room.next()]
        .into_iter()
        .partition(|event| matches!(event, Event::Sat { .. }));
    assert_eq!(sits, [sat(seat, Err(SitFailure::Interrupted))]);
    is_interrupted(outfits.into_iter().next().unwrap(), repair);
}

#[cfg(feature = "sitting")]
#[test]
fn an_alert_about_one_of_a_piece_and_a_seat_refuses_that_one() {
    let (mut room, repair) = Room::repairing();
    let seat = room.client.sit(CHAIR).unwrap();
    assert!(matches!(room.hears(), Message::AgentRequestSit { .. }));
    room.refuses("Cannot attach it.");
    room.still_chats();
    room.refuses("No room to sit.");
    let refused = SitFailure::Refused("No room to sit.".into());
    assert_eq!(room.next(), sat(seat, Err(refused)));
    room.client.log_out();
    let outfit = looked(room.next(), repair);
    let refused = PieceState::Refused("Cannot attach it.".into());
    assert_eq!(states(&outfit), [ON, refused]);
}

#[test]
fn a_piece_that_a_region_only_mentioned_is_asked_about() {
    let mut room = Room::enter(&[HAT]);
    let scarf = attached(SCARF, HER_NUMBER).number;
    let yours = true;
    room.says(Message::ObjectUpdateCached(vec![
        vesper_proto::AnnouncedObject {
            number: scarf,
            yours,
        },
    ]));
    room.still_chats();
    let request = room.client.check_outfit().unwrap();
    read_as(&room.client, request, &[HAT, SCARF]);
    let objects = vec![scarf];
    let agent = AGENT;
    assert_eq!(
        room.hears(),
        Message::RequestMultipleObjects { agent, objects }
    );
    room.says(puts_on(SCARF));
    assert_eq!(states(&looked(room.next(), request)), [ON, ON]);
}

#[test]
fn a_removal_by_the_region_is_forgotten_on_the_next_arrival() {
    let (mut room, repair) = Room::repairing();
    room.says(Message::KillObject(vec![HER_NUMBER]));
    room.says(dressed(&[HAT]));
    looked(room.next(), repair);
    room.still_chats();
    let check = room.client.check_outfit().unwrap();
    read_as(&room.client, check, &[HAT, SCARF]);
    much_later(&room.client, 121);
    let found = states(&looked(room.next(), check));
    assert_eq!(found, [ON, PieceState::Unknown]);
    room.client.log_out();
    assert_eq!(room.hears(), Message::LogoutRequest { agent: AGENT });
    logout_reply(&room.region);
    let closed = [Event::Closed(CloseReason::LoggedOut)];
    assert_eq!(until_closed(&room.events), closed);

    let mut room = Room::arrive(room.client, room.events, &[HAT]);
    let check = room.client.check_outfit().unwrap();
    read_as(&room.client, check, &[HAT, SCARF]);
    much_later(&room.client, 61);
    let found = states(&looked(room.next(), check));
    assert_eq!(found, [ON, PieceState::Missing]);
    let repair = room.client.wear_missing().unwrap();
    read_as(&room.client, repair, &[HAT, SCARF]);
    much_later(&room.client, 61);
    room.is_asked_for(SCARF);
    room.says(puts_on(SCARF));
    assert_eq!(states(&looked(room.next(), repair)), [ON, ON]);
}

fn is_interrupted(event: Event, request: SendId) {
    let outfit = looked(event, request);
    assert!(outfit.interrupted);
    assert_eq!(states(&outfit), [ON, PieceState::NoAnswer]);
}

#[test]
fn a_logout_and_a_closing_region_end_a_repair_first() {
    let (mut room, request) = Room::repairing();
    room.client.log_out();
    is_interrupted(room.next(), request);
    assert_eq!(room.client.check_outfit(), Err(OutfitError::NotActive));
    assert_eq!(room.hears(), Message::LogoutRequest { agent: AGENT });
    logout_reply(&room.region);
    let closed = [Event::Closed(CloseReason::LoggedOut)];
    assert_eq!(until_closed(&room.events), closed);

    let (mut room, request) = Room::repairing();
    room.says(Message::CloseCircuit);
    is_interrupted(room.next(), request);
    let closed = [Event::Closed(CloseReason::ClosedBySimulator)];
    assert_eq!(until_closed(&room.events), closed);
}

#[test]
fn a_crash_ends_a_repair_before_closing() {
    for crash in CRASHES {
        let (mut room, request) = Room::repairing();
        crash_on_next_packet(&room.client, crash);
        room.says(puts_on(SCARF));
        is_interrupted(room.next(), request);
        let closed = [Event::Closed(CloseReason::TimedOut)];
        assert_eq!(until_closed(&room.events), closed, "{crash:?}");
        assert_eq!(room.client.wear_missing(), Err(OutfitError::NotActive));
    }
}

#[test]
fn a_logout_before_the_inventory_answers_leaves_nothing_behind() {
    let room = Room::enter(&[HAT]);
    let request = room.client.check_outfit().unwrap();
    room.client.log_out();
    let outfit = looked(room.next(), request);
    assert!(outfit.interrupted && outfit.pieces.is_none());
    assert_eq!(outfit.worn.len(), 1);
    read_as(&room.client, request, &[HAT]);
    logout_reply(&room.region);
    let closed = [Event::Closed(CloseReason::LoggedOut)];
    assert_eq!(until_closed(&room.events), closed);
}
