// SPDX-License-Identifier: MPL-2.0

use crate::{
    AgentData, Alert, MapBlock, Message, ObjectId, Packet, RegionHandshake, SceneObject,
    SessionPass, Uuid,
};
use std::collections::{BTreeMap, BTreeSet};

pub const REGION: &str = "Harbor";
pub const NEXT_REGION: &str = "Mesa";
pub const NEXT_HANDLE: u64 = (1001 * 256) << 32 | (1000 * 256);

/// How the map answers a search for [`NEXT_REGION`]. A partial match comes first and the search
/// text comes last, as on Second Life.
pub fn map(access: u8, wanted: &str) -> Vec<MapBlock> {
    let block = |x, y, name: &str, access| MapBlock {
        x,
        y,
        name: name.into(),
        access,
        region_flags: 0,
        water_height: 20,
        agents: 0,
        image_id: [0; 16],
    };
    vec![
        block(990, 990, "Mesa Verde", 13),
        block(1001, 1000, NEXT_REGION, access),
        block(0, 0, wanted, 255),
    ]
}

pub fn map_reply(regions: Vec<MapBlock>) -> Message {
    Message::MapBlockReply {
        agent_id: agent(1).agent_id,
        flags: 0,
        regions,
    }
}

pub fn refusal(reason: &str) -> Message {
    Message::TeleportFailed {
        agent_id: agent(1).agent_id,
        reason: reason.into(),
    }
}

pub fn offer(object: Uuid) -> Message {
    Message::AvatarSitResponse(ObjectId(object))
}

pub fn standing() -> Message {
    attached_to(0)
}

pub fn attached_to(parent: u32) -> Message {
    let report = |id, parent| SceneObject {
        number: 9,
        id: ObjectId(id),
        parent,
        state: 0,
        item: None,
    };
    Message::ObjectUpdate(vec![
        report(agent(1).agent_id, parent),
        report([0x33; 16], 77),
    ])
}

pub fn alert(message: &str) -> Message {
    Message::AlertMessage(Alert {
        message: message.into(),
        notices: Vec::new(),
    })
}

pub const fn agent(login: u8) -> AgentData {
    AgentData {
        agent_id: [0x11; 16],
        session_id: [login; 16],
    }
}

pub fn pass(login: u8) -> SessionPass {
    SessionPass {
        agent: agent(login),
        circuit_code: u32::from(login),
    }
}

pub fn chat_out(login: u8, text: &str) -> Message {
    Message::ChatFromViewer {
        agent: agent(login),
        message: text.into(),
        chat_type: 1,
        channel: 0,
    }
}

pub fn chat_in(text: &str) -> Message {
    Message::ChatFromSimulator {
        from_name: "Ada Resident".into(),
        source_id: [0x33; 16],
        owner_id: [0x33; 16],
        source_type: 1,
        chat_type: 1,
        audible: 1,
        position: [0.; 3],
        message: text.into(),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Simulator {
    name: Option<&'static str>,
    pub agent: Option<AgentData>,
    pub logged_out: bool,
    pub reliable_messages: Vec<Message>,
    pub acknowledged: BTreeSet<u32>,
    pub unacknowledged: BTreeMap<u32, Packet>,
    seen: BTreeSet<u32>,
    sequence: u32,
}

impl Simulator {
    pub fn named(name: &'static str) -> Self {
        Self {
            name: Some(name),
            ..Self::default()
        }
    }

    pub fn send(&mut self, message: Message) -> Vec<u8> {
        self.sequence += 1;
        let mut packet = Packet::new(self.sequence, message);
        packet.reliable = true;
        let datagram = packet.encode().unwrap();
        packet.resent = true;
        self.unacknowledged.insert(self.sequence, packet);
        datagram
    }

    pub fn resend(&self, sequence: u32) -> Vec<u8> {
        self.unacknowledged[&sequence].encode().unwrap()
    }

    pub fn receive(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        let packet = Packet::decode(datagram).unwrap();
        let opening = matches!(packet.message, Message::UseCircuitCode { .. });
        if self.logged_out || (self.agent.is_none() && !opening) {
            return Vec::new();
        }
        if let Message::PacketAck(acks) = &packet.message {
            for ack in acks {
                self.unacknowledged.remove(ack);
                self.acknowledged.insert(*ack);
            }
        }
        if !packet.reliable {
            return Vec::new();
        }
        // OpenSimulator leaves the number of an acknowledgement at zero (`LLUDPServer.SendAckImmediate`).
        let mut replies = vec![
            Packet::new(0, Message::PacketAck(vec![packet.sequence]))
                .encode()
                .unwrap(),
        ];
        if !self.seen.insert(packet.sequence) {
            return replies;
        }
        match &packet.message {
            Message::UseCircuitCode { agent, .. } => {
                self.agent = Some(*agent);
                replies.push(self.send(region_handshake(self.name.unwrap_or(REGION))));
            }
            Message::CompleteAgentMovement { agent, .. } => {
                replies.push(self.send(Message::AgentMovementComplete {
                    agent: *agent,
                    position: [128., 128., 25.],
                    look_at: [1., 0., 0.],
                    region_handle: 1,
                    timestamp: 1,
                    channel_version: "Test".into(),
                }));
            }
            Message::MapNameRequest { name, .. } => {
                let regions = map(13, name);
                replies.push(self.send(map_reply(regions)));
            }
            Message::LogoutRequest { agent } => {
                replies.push(self.send(Message::LogoutReply {
                    agent: *agent,
                    inventory: Vec::new(),
                }));
                self.logged_out = true;
            }
            _ => {}
        }
        self.reliable_messages.push(packet.message);
        replies
    }
}

pub fn region_id(name: &str) -> crate::Uuid {
    [name.as_bytes()[0]; 16]
}

fn region_handshake(name: &str) -> Message {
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
        region_id: region_id(name),
        cpu_class_id: 0,
        cpu_ratio: 0,
        colo_name: String::new(),
        product_sku: String::new(),
        product_name: String::new(),
        region_info4: None,
    }))
}
