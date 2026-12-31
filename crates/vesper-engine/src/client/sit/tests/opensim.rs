// SPDX-License-Identifier: MPL-2.0
use crate::{
    CloseReason, Event, Seated, SitError, SitFailure, Uuid,
    client::{
        support::{WAIT, region_password},
        teleport::tests::opensim::{Resident, talk, tell_console},
    },
};
use std::{
    thread,
    time::{Duration, Instant},
};

const CHAIR: Uuid = Uuid::from_u128(0xc4a10000_0000_4000_8000_000000000001);
const MIST: Uuid = Uuid::from_u128(0xc4a10000_0000_4000_8000_000000000002);
/// Linked to the chair, which the region names instead.
const CUSHION: Uuid = Uuid::from_u128(0xc4a10000_0000_4000_8000_000000000005);
const NOTHING: Uuid = Uuid::from_u128(0xc4a10000_0000_4000_8000_000000000003);
const CHAIR_AT: (u8, u8) = (140, 120);

fn sit(who: &Resident, object: Uuid) -> Result<Seated, SitFailure> {
    let asked = Instant::now();
    let id = who.client.sit(object).unwrap();
    let result = who.wait_for(Duration::from_secs(11), |event| match event {
        Event::Sat { request, result } if request == id => Some(result),
        _ => None,
    });
    println!("{result:?} after {:?}", asked.elapsed());
    result
}

fn is_soon_seen(other: &Resident, who: &Resident, at_chair: bool) {
    let started = Instant::now();
    loop {
        let nearby = other.client.nearby_avatars().unwrap();
        let mut others = nearby.others.iter();
        let seen = others.find(|avatar| avatar.id == who.id).is_some_and(|a| {
            let (x, y) = (a.position.x, a.position.y);
            let is_there = x.abs_diff(CHAIR_AT.0) <= 2 && y.abs_diff(CHAIR_AT.1) <= 2;
            is_there == at_chair
        });
        if seen {
            return;
        }
        assert!(started.elapsed() < WAIT, "at the chair: {}", !at_chair);
        thread::sleep(Duration::from_millis(50));
    }
}

fn hears_that_she_stood(who: &Resident) {
    who.wait_for(WAIT, |event| (event == Event::Stood).then_some(()));
}

#[test]
#[ignore = "scripts/test-chat --sit supplies the isolated regions, seats and disposable accounts"]
fn sit_in_region() {
    let password = region_password();
    let [ada, ben] = ["Ada", "Ben"].map(|name| Resident::enter(name, &password));
    talk(&ada, &ben, "standing");
    is_soon_seen(&ben, &ada, false);
    assert_eq!(sit(&ada, CHAIR), Ok(Seated { same_object: true }));
    is_soon_seen(&ben, &ada, true);
    talk(&ada, &ben, "seated");
    let reports = ada.client.avatar_reports().unwrap();
    println!("{reports}");
    assert!(reports.first_reported.is_some() && reports.attached == Some(true));
    assert_eq!((reports.seat_requests, reports.seat_offers), (1, 1));
    assert_eq!((reports.unreadable, reports.undecodable), (0, 0));

    let request = ada.client.teleport("Mesa").unwrap();
    hears_that_she_stood(&ada);
    assert_eq!(ada.result(request), Ok("Mesa".into()));
    println!("She left her seat and arrived in Mesa");
    ben.go("Mesa", &ada);
    talk(&ada, &ben, "in Mesa");
    ada.go("Welcome Area", &ben);
    ben.go("Welcome Area", &ada);
    assert_eq!(sit(&ada, CHAIR), Ok(Seated { same_object: true }));
    is_soon_seen(&ben, &ada, true);

    tell_console("stand user name Ada Resident");
    hears_that_she_stood(&ada);
    println!("The region stood her up and she heard it");
    let refused = sit(&ada, MIST);
    assert!(matches!(&refused, Err(SitFailure::Refused(reason)) if reason.contains("surface")));
    assert_eq!(sit(&ada, CUSHION), Ok(Seated { same_object: false }));
    talk(&ada, &ben, "seated again");
    assert_eq!(sit(&ada, NOTHING), Err(SitFailure::NoAnswer));
    assert_eq!(ada.client.sit(CHAIR), Err(SitError::Busy));
    talk(&ada, &ben, "after no answer");
    for resident in [ada, ben] {
        resident.client.log_out();
        let closed = resident.events.iter().find_map(|event| match event {
            Event::Closed(reason) => Some(reason),
            _ => None,
        });
        println!("{closed:?}");
        let reasons = [CloseReason::LoggedOut, CloseReason::LogoutUnconfirmed];
        assert!(reasons.contains(&closed.unwrap()));
    }
}
