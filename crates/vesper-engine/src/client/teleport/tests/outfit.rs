// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    Outfit, OutfitError, PieceState,
    client::outfit::tests::{
        HAT, SCARF, dressed, looked, much_later, puts_on, read_as, states, wait_until_dressed,
    },
};

#[test]
fn leaving_ends_a_repair_and_the_next_region_is_looked_at_afresh() {
    let mut trip = Trip::start();
    trip.harbor_says(dressed(&[HAT]));
    wait_until_dressed(&trip.client);
    let repair = trip.client.wear_missing().unwrap();
    read_as(&trip.client, repair, &[HAT, SCARF]);
    much_later(&trip.client, 61);
    while !matches!(
        trip.harbor_hears(),
        Message::RezSingleAttachmentFromInv { .. }
    ) {}

    let request = trip.client.teleport("Mesa").unwrap();
    let outfit = looked(trip.next(), repair);
    assert!(outfit.interrupted);
    let on = PieceState::Worn { point: 7 };
    assert_eq!(states(&outfit), [on.clone(), PieceState::NoAnswer]);
    assert_eq!(trip.client.check_outfit(), Err(OutfitError::Busy));
    while !matches!(trip.harbor_hears(), Message::MapNameRequest { .. }) {}
    trip.harbor_says(puts_on(SCARF));
    trip.map(13);
    while !matches!(trip.harbor_hears(), Message::TeleportLocationRequest { .. }) {}
    trip.arrive();
    assert_eq!(trip.next(), arrived(request, "Mesa"));

    let check = trip.client.check_outfit().unwrap();
    read_as(&trip.client, check, &[SCARF]);
    much_later(&trip.client, 121);
    let outfit = looked(trip.next(), check);
    assert_eq!(states(&outfit), [PieceState::Unknown]);
    let Outfit { worn, evidence, .. } = outfit;
    assert!(worn.is_empty() && !evidence.avatar_reported);

    let check = trip.client.check_outfit().unwrap();
    read_as(&trip.client, check, &[SCARF]);
    reply(&trip.mesa.socket, 40, dressed(&[SCARF]));
    let outfit = looked(trip.next(), check);
    assert_eq!(states(&outfit), [on]);
    assert!(!outfit.interrupted);
}

#[test]
fn a_check_and_its_times_stay_in_their_region() {
    let mut trip = Trip::start();
    trip.harbor_says(dressed(&[HAT]));
    wait_until_dressed(&trip.client);
    let check = trip.client.check_outfit().unwrap();
    read_as(&trip.client, check, &[HAT, SCARF]);
    much_later(&trip.client, 121);
    let outfit = looked(trip.next(), check);
    assert!(outfit.evidence.complete);

    let request = trip.client.teleport("Mesa").unwrap();
    while !matches!(trip.harbor_hears(), Message::MapNameRequest { .. }) {}
    trip.map(13);
    while !matches!(trip.harbor_hears(), Message::TeleportLocationRequest { .. }) {}
    trip.arrive();
    assert_eq!(trip.next(), arrived(request, "Mesa"));
    reply(&trip.mesa.socket, 40, dressed(&[HAT]));
    wait_until_dressed(&trip.client);
    let soon = clock::now() + Duration::from_secs(122);
    let repair = trip.client.look_at_outfit(true, soon).unwrap();
    trip.still_in("Mesa");
    read_as(&trip.client, repair, &[HAT]);
    let outfit = looked(trip.next(), repair);
    assert_eq!(outfit.worn[0].after, Duration::ZERO);
}
