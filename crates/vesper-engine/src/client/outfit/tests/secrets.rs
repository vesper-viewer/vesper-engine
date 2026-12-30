// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    client::lock_owed,
    inbox::outfit::tests::{Inventory, ROOT, link, object},
};
use tiny_http::Response;

const ITEM: u128 = 0xa11ce;
/// What [`debug_output`] must not show.
pub(crate) const SECRETS: [&str; 3] = ["a11c", "Secret Scarf", "Cannot attach"];

pub(crate) fn debug_output(
    client: &Client,
    events: &Receiver<Event>,
    region: &UdpSocket,
    http: &tiny_http::Server,
) -> String {
    const GONE: u128 = ITEM + 1;
    let item = Uuid::from_u128(ITEM).to_string();
    let number_while_sitting = 9;
    reply(region, 51, Message::KillObject(vec![number_while_sitting]));
    reply(region, 52, dressed(&[HAT]));
    wait_until_dressed(client);
    lock(&client.state).inbox.inventory_root = Some(ROOT);
    let mut inventory = Inventory::new(
        vec![link(101, ITEM), link(102, GONE), link(103, HAT)],
        [ITEM, HAT].map(|id| {
            let mut item = object(id);
            item.name = "Secret Scarf";
            item
        }),
    );
    inventory.origin = format!("http://{}", http.server_addr());
    let request = client.wear_missing().unwrap();
    let mut shown = format!("{:?}", client.check_outfit().unwrap_err());
    let mut left = 4;
    while left > 0 {
        let mut asked = http.recv_timeout(WAIT).unwrap().unwrap();
        let mut body = String::new();
        asked.as_reader().read_to_string(&mut body).unwrap();
        let path = asked.url().to_owned();
        if body.contains("FetchInventoryDescendents2") || path == "/folders" || path == "/items" {
            let answer = inventory.answer(&path, &body);
            asked.respond(Response::from_string(answer)).unwrap();
            left -= 1;
        } else {
            asked.respond(Response::empty(500)).unwrap();
        }
    }
    let is_unread = || {
        let state = lock(&client.state);
        let owed = lock_owed(&state.owed);
        owed.outfit.as_ref().unwrap().1.pieces.is_none()
    };
    while is_unread() {
        std::thread::sleep(Duration::from_millis(5));
    }
    much_later(client, 61);
    let asked = receive_reliable(region).message;
    assert!(matches!(asked, Message::RezSingleAttachmentFromInv { .. }));
    let alert = Message::AlertMessage(Alert {
        message: format!("Cannot attach Secret Scarf {item}"),
        notices: Vec::new(),
    });
    shown += &format!("{asked:?} {alert:?}");
    reply(region, 53, alert);
    let is_asking = || {
        lock(&client.state)
            .outfit
            .as_ref()
            .unwrap()
            .task
            .is_asking()
    };
    while is_asking() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut later = 61;
    let event = loop {
        later += 100;
        much_later(client, later);
        if let Ok(event) = events.try_recv() {
            break event;
        }
    };
    shown += &format!("{event:?}");
    let refused = PieceState::Refused("Cannot attach Secret Scarf [hidden]".into());
    let found = states(&looked(event, request));
    assert_eq!(found, [refused, PieceState::Gone, ON]);
    for _second_and_third_ask in 0..2 {
        receive_reliable(region);
    }
    shown
}
