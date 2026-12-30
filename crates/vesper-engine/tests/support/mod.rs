// SPDX-License-Identifier: MPL-2.0
use super::{Client, Credentials, Event, LoginError, Uuid};
use std::{net::UdpSocket, sync::mpsc::Receiver, time::Duration};
use vesper_proto::{AgentData, Message, Packet, RegionHandshake};

pub(crate) const WAIT: Duration = Duration::from_secs(5);
pub(crate) const AGENT: AgentData = AgentData {
    agent_id: [0x11; 16],
    session_id: [0x22; 16],
};

pub(crate) fn credentials() -> Credentials {
    Credentials {
        first_name: "A&B".into(),
        last_name: "Resident".into(),
        password: "test-only".into(),
    }
}

pub(crate) fn region_password() -> String {
    let mut password = String::new();
    std::io::stdin().read_line(&mut password).unwrap();
    password.trim_end().into()
}

pub(crate) fn enter_opensim(
    name: &str,
    password: &str,
) -> Result<(Client, Receiver<Event>, Uuid), LoginError> {
    let (client, events) = Client::new();
    let id = enter_opensim_with(&client, &events, name, password)?;
    Ok((client, events, id))
}

pub(crate) fn enter_opensim_with(
    client: &Client,
    events: &Receiver<Event>,
    name: &str,
    password: &str,
) -> Result<Uuid, LoginError> {
    let person = client.log_in(
        "http://127.0.0.1:9000/",
        Credentials {
            first_name: name.into(),
            last_name: "Resident".into(),
            password: password.into(),
        },
    )?;
    loop {
        match events.recv_timeout(Duration::from_secs(20)).unwrap() {
            Event::Active { .. } => return Ok(person.id),
            Event::Closed(reason) => panic!("{reason:?}"),
            _ => {}
        }
    }
}

pub(crate) fn grant(address: &str, port: u16) -> String {
    format!(
        r#"<methodResponse><params><param><value><struct>
          <member><name>login</name><value>true</value></member>
          <member><name>agent_id</name><value>11111111-1111-1111-1111-111111111111</value></member>
          <member><name>session_id</name><value>22222222-2222-2222-2222-222222222222</value></member>
          <member><name>circuit_code</name><value><i4>-1</i4></value></member>
          <member><name>sim_ip</name><value>{address}</value></member>
          <member><name>sim_port</name><value>{port}</value></member>
          <member><name>first_name</name><value>"A&amp;B"</value></member>
          <member><name>last_name</name><value>Resident</value></member>
        </struct></value></param></params></methodResponse>"#
    )
}

/// Another test's client can still send to a port that this region now has. The region hears only
/// the client that opens a circuit with it. A resent opening belongs to another client, because its
/// own client's first one is never lost here.
pub(crate) fn receive(region: &UdpSocket) -> Packet {
    let mut bytes = [0; 4096];
    let mut skipped = Vec::new();
    loop {
        let (n, peer) = region.recv_from(&mut bytes).unwrap();
        let known = region.peer_addr().ok();
        if known.is_some_and(|known| known != peer) {
            continue;
        }
        let packet = Packet::decode(&bytes[..n]).unwrap();
        if known.is_none() {
            if packet.resent || !matches!(packet.message, Message::UseCircuitCode { .. }) {
                skipped.push(peer);
                continue;
            }
            assert!(!skipped.contains(&peer), "a client opens its circuit first");
            region.connect(peer).unwrap();
        }
        return packet;
    }
}

pub(crate) fn receive_reliable(region: &UdpSocket) -> Packet {
    loop {
        let packet = receive(region);
        if let Message::AgentThrottle { .. } = packet.message {
            reply(region, 0, Message::PacketAck(vec![packet.sequence]));
        } else if packet.reliable {
            return packet;
        }
    }
}

pub(crate) fn reply(region: &UdpSocket, sequence: u32, message: Message) {
    region
        .send(&Packet::new(sequence, message).encode().unwrap())
        .unwrap();
}

pub(crate) fn logout_reply(region: &UdpSocket) {
    reply(
        region,
        10,
        Message::LogoutReply {
            agent: AGENT,
            inventory: Vec::new(),
        },
    );
}

pub(crate) fn activate(region: UdpSocket, events: &Receiver<Event>) -> UdpSocket {
    let region = admit(region, "Harbor");
    let next = || events.recv_timeout(WAIT).unwrap();
    assert_eq!(
        next(),
        Event::Active {
            region: "Harbor".into()
        }
    );
    region
}

pub(crate) fn admit(region: UdpSocket, name: &str) -> UdpSocket {
    let open = receive_reliable(&region);
    reply(&region, 1, Message::PacketAck(vec![open.sequence]));
    let movement = receive_reliable(&region);
    reply(&region, 2, Message::PacketAck(vec![movement.sequence]));
    greet(&region, name);
    region
}

/// Puts the avatar in the region and hears that she knows it.
pub(crate) fn greet(region: &UdpSocket, name: &str) {
    reply(
        region,
        3,
        Message::AgentMovementComplete {
            agent: AGENT,
            position: [0.; 3],
            look_at: [0.; 3],
            region_handle: 1,
            timestamp: 0,
            channel_version: "Test".into(),
        },
    );
    reply(
        region,
        4,
        Message::RegionHandshake(Box::new(RegionHandshake {
            region_flags: 0,
            sim_access: 13,
            sim_name: name.into(),
            sim_owner: [0; 16],
            is_estate_manager: false,
            water_height: 20.,
            billable_factor: 1.,
            cache_id: [0; 16],
            terrain_base: [[0; 16]; 4],
            terrain_detail: [[0; 16]; 4],
            terrain_start_height: [0.; 4],
            terrain_height_range: [0.; 4],
            region_id: [0; 16],
            cpu_class_id: 0,
            cpu_ratio: 0,
            colo_name: String::new(),
            product_sku: String::new(),
            product_name: String::new(),
            region_info4: None,
        })),
    );
    let greeting = receive_reliable(region);
    reply(region, 5, Message::PacketAck(vec![greeting.sequence]));
}
