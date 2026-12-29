// SPDX-License-Identifier: MPL-2.0
#[cfg(target_os = "linux")]
mod opensim;

use crate::{Client, Event, NearbyAvatar, NearbyEvent, Position, Uuid, client::support::AGENT};
use vesper_proto::{CoarseLocations, Message};

pub(crate) fn listed(others: &[(Uuid, [u8; 3])]) -> Message {
    let me = (Uuid::from_bytes(AGENT.agent_id), [77, 88, 6]);
    let everyone = || [me].into_iter().chain(others.iter().copied());
    Message::CoarseLocationUpdate(CoarseLocations {
        positions: everyone().map(|(_, position)| position).collect(),
        you: 0,
        prey: -1,
        avatars: everyone().map(|(id, _)| id.into_bytes()).collect(),
    })
}

pub(crate) fn someone(id: Uuid, [x, y, units]: [u8; 3], arrived: bool) -> NearbyAvatar {
    NearbyAvatar {
        id,
        position: Position {
            x,
            y,
            height: Some(u16::from(units) * 4),
        },
        arrived,
    }
}

pub(crate) fn appeared(id: Uuid, position: [u8; 3]) -> Event {
    Event::Nearby(NearbyEvent::Appeared(someone(id, position, false)))
}

/// As if whoever is missing had been missing this much longer.
pub(crate) fn age(client: &Client, seconds: u64) {
    let mut state = crate::client::lock(&client.state);
    let line = state.residence().unwrap();
    line.crowd.age(std::time::Duration::from_secs(seconds));
}

/// Everything a program can print about who is nearby.
#[cfg(all(feature = "unattended-login", target_os = "linux"))]
pub(crate) fn debug_output(
    client: &Client,
    events: &std::sync::mpsc::Receiver<Event>,
    region: &std::net::UdpSocket,
) -> String {
    use crate::client::support::{WAIT, reply};
    const ADA: Uuid = Uuid::from_u128(0xada0_5ec2);
    reply(region, 40, listed(&[(ADA, [201, 202, 50])]));
    let event = events.recv_timeout(WAIT).unwrap();
    assert_eq!(event, appeared(ADA, [201, 202, 50]));
    let nearby = client.nearby_avatars().unwrap();
    let shown = format!("{event:?} {nearby:?} {:?}", nearby.others);
    for secret in [
        &ADA.to_string(),
        "ada05ec2",
        "201",
        "202",
        "200",
        "77",
        "88",
    ] {
        assert!(!shown.contains(secret), "found {secret}");
    }
    shown
}
