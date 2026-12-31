// SPDX-License-Identifier: MPL-2.0
use super::{Client, Event, Outfit, PieceState, Uuid, WAIT, lock, wear_item};
use crate::client::{
    support::region_password,
    teleport::tests::opensim::{Resident, talk},
};
use std::{
    collections::BTreeMap,
    thread,
    time::{Duration, Instant},
};
use vesper_proto::Message;

const DELETED: Uuid = item(0x999);
const REMOVED: Uuid = item(3);
/// OpenSimulator saves what an avatar wears five seconds after it changed.
const SAVED: Duration = Duration::from_secs(7);
const LONGEST_CHECK: Duration = Duration::from_secs(125);

/// `tools/opensim/outfit.py` numbers the items.
const fn item(index: u128) -> Uuid {
    Uuid::from_u128(0xc4a20001_0000_4000_8000_000000000000 + index)
}

/// What the region shows on her, by item, with the ID of each object.
fn objects(client: &Client) -> BTreeMap<Uuid, Uuid> {
    let state = lock(&client.state);
    let line = &state.link.as_ref().unwrap().lines[0];
    line.wardrobe.objects()
}

fn waits_until_she_wears(client: &Client, count: usize) -> Duration {
    let started = Instant::now();
    while objects(client).len() != count {
        assert!(started.elapsed() < WAIT * 4, "{}", objects(client).len());
        thread::sleep(Duration::from_millis(5));
    }
    started.elapsed()
}

fn result(who: &Resident, repairs: bool) -> Outfit {
    let started = Instant::now();
    let asked = if repairs {
        who.client.wear_missing()
    } else {
        who.client.check_outfit()
    };
    let outfit = who.wait_for(LONGEST_CHECK, |event| match event {
        Event::Outfit { request, outfit } if Ok(request) == asked => Some(outfit),
        _ => None,
    });
    println!("After {:?}:\n{outfit}", started.elapsed());
    assert!(!outfit.interrupted);
    outfit
}

fn count(outfit: &Outfit, state: impl Fn(&PieceState) -> bool) -> usize {
    let pieces = outfit.pieces.as_ref().unwrap();
    pieces.iter().filter(|piece| state(&piece.state)).count()
}

fn state(outfit: &Outfit, item: Uuid) -> (&PieceState, u8) {
    let mut pieces = outfit.pieces.as_ref().unwrap().iter();
    let piece = pieces.find(|piece| piece.item == item).unwrap();
    (&piece.state, piece.asks)
}

fn is_worn(state: &PieceState) -> bool {
    matches!(state, PieceState::Worn { .. })
}

fn send(client: &Client, message: impl Fn(vesper_proto::AgentData) -> Message) {
    let mut state = lock(&client.state);
    let agent = state.link.as_ref().unwrap().agent;
    state
        .send(message(agent), crate::client::SendKind::Silent)
        .unwrap();
    state.flush_and_wake();
}

fn take_off(client: &Client, item: Uuid) {
    const DETACH_ATTACHMENT_INTO_INV: u32 = 0xffff_018d;
    send(client, |agent| Message::Unknown {
        id: DETACH_ATTACHMENT_INTO_INV,
        payload: [agent.agent_id, item.into_bytes()].concat(),
    });
}

fn resident_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status
        .lines()
        .find(|line| line.starts_with("VmRSS"))
        .unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn number_of_pieces() -> usize {
    std::env::var("VESPER_PIECES").unwrap().parse().unwrap()
}

fn leave(resident: Resident) {
    resident.client.log_out();
    while !matches!(resident.events.recv_timeout(WAIT * 2), Ok(Event::Closed(_))) {}
}

#[test]
#[ignore = "scripts/test-chat --outfit supplies the isolated region, a saved outfit and disposable accounts"]
fn dress_in_region() {
    let pieces = number_of_pieces();
    let ada = Resident::enter("Ada", &region_password());
    for index in 1..=pieces {
        let wear = wear_item(item(index.try_into().unwrap()));
        send(&ada.client, |agent| Message::RezSingleAttachmentFromInv {
            agent,
            wear: wear.clone(),
        });
    }
    let took = waits_until_she_wears(&ada.client, pieces);
    println!("Dressed her in {pieces} pieces in {took:?}");
    thread::sleep(SAVED);
    leave(ada);
}

#[test]
#[ignore = "scripts/test-chat --outfit runs this after dress_in_region"]
fn outfit_in_region() {
    let password = region_password();
    let pieces = number_of_pieces();
    let ben = Resident::enter("Ben", &password);
    let ada = Resident::enter("Ada", &password);
    let before = resident_kib();
    let took = waits_until_she_wears(&ada.client, pieces);
    println!("The region put {pieces} pieces back on by itself in {took:?}");
    let outfit = result(&ada, false);
    let after = resident_kib();
    println!("Memory went from {before} KiB to {after} KiB with the check");
    assert_eq!(outfit.pieces.as_ref().unwrap().len(), pieces + 1);
    assert_eq!(count(&outfit, is_worn), pieces);
    assert_eq!(state(&outfit, DELETED), (&PieceState::Gone, 0));
    assert_eq!(outfit.worn.len(), pieces);

    let untouched = {
        let mut objects = objects(&ada.client);
        objects.remove(&REMOVED).unwrap();
        objects
    };
    take_off(&ada.client, REMOVED);
    waits_until_she_wears(&ada.client, pieces - 1);
    let outfit = result(&ada, false);
    assert!(outfit.evidence.complete);
    assert_eq!(state(&outfit, REMOVED), (&PieceState::Missing, 0));
    assert_eq!(count(&outfit, is_worn), pieces - 1);
    assert_eq!(objects(&ada.client), untouched, "a check changes nothing");
    talk(&ada, &ben, "after the check");

    let started = Instant::now();
    let outfit = result(&ada, true);
    assert!(started.elapsed() < WAIT, "it looked again first");
    let (back, asks) = state(&outfit, REMOVED);
    assert!(is_worn(back) && asks == 1);
    assert_eq!(count(&outfit, is_worn), pieces);
    let mut now = objects(&ada.client);
    assert!(now.remove(&REMOVED).is_some());
    assert_eq!(now, untouched, "the others are the same objects");
    talk(&ada, &ben, "after the repair");
    println!("Memory is now {} KiB", resident_kib());
    println!("She leaves before the region saves that, so it will not restore the piece.");
    leave(ada);
    leave(ben);
}
