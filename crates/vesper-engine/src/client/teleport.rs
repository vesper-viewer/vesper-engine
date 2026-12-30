// SPDX-License-Identifier: MPL-2.0
#[cfg(test)]
pub(crate) mod tests;

use super::{
    Client, Event, Interest, Line, Mode, ProfileError, SendId, SendKind, Shared, SocketAddr, State,
    Token, UdpSocket, io, lock, lock_owed, new_socket, region_events::Listener, retired,
};
use crate::{
    clock,
    events::RegionEvent,
    inbox::{child, field},
};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use roxmltree::Node;
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::Arc,
};
use uuid::Uuid;
use vesper_proto::{CircuitId, SessionError, TeleportFailure};

/// Why a teleport was not asked for. No [`Event::Teleported`] follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeleportError {
    NotActive,
    /// Call [`Client::listen_for_region_events`] before logging in. A region names the next one
    /// only there.
    NotListening,
    /// Another teleport has not had its result.
    Busy,
    InvalidName,
    /// The system has no thread to listen to the next region with.
    System,
}

impl std::fmt::Display for TeleportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotActive => "not in a region",
            Self::NotListening => "not listening for region events",
            Self::Busy => "a teleport is already under way",
            Self::InvalidName => "this cannot be the name of a region",
            Self::System => "the system could not start a listening thread",
        })
    }
}

impl std::error::Error for TeleportError {}

impl Client {
    /// Goes to the region with this exact name, ignoring case, and lands near its center. Exactly
    /// one [`Event::Teleported`] follows in less than 30 seconds. If the avatar is already there,
    /// it follows at once.
    ///
    /// Only one teleport runs at a time. Everything works as usual until the region agrees. Then
    /// sending returns [`SendError::NotActive`](crate::SendError::NotActive) until the result
    /// arrives, usually well under a second later. Messages still waiting when she arrives become
    /// [`Event::Unconfirmed`] and are not sent again.
    ///
    /// If the avatar may be in either region, the session ends with [`Event::Closed`] after the
    /// result. Log in again.
    pub fn teleport(&self, region: &str) -> Result<SendId, TeleportError> {
        let next = Listener::prepare().map_err(|_| TeleportError::System)?;
        let mut state = lock(&self.state);
        let link = state.link.as_ref().ok_or(TeleportError::NotActive)?;
        if link.lines.iter().all(|line| line.listener.is_none()) {
            return Err(TeleportError::NotListening);
        }
        let request =
            state
                .session
                .teleport(region, clock::now())
                .map_err(|error| match error {
                    SessionError::TeleportUnderWay => TeleportError::Busy,
                    SessionError::Packet(_) => TeleportError::InvalidName,
                    _ => TeleportError::NotActive,
                })?;
        lock_owed(&state.owed)
            .sends
            .accepted(request, SendKind::Teleport);
        state.next_listener = Some(next);
        #[cfg(feature = "outfit")]
        state.interrupt_outfit();
        state.flush_and_wake();
        Ok(request)
    }
}

struct Destination {
    agent: Uuid,
    region_handle: u64,
    simulator: SocketAddrV4,
    seed: String,
}

impl Destination {
    fn read(body: Node<'_, '_>) -> Option<Self> {
        let info = child(field(body, "Info")?, "map")?;
        let text = |name, tag: &str| {
            field(info, name)
                .filter(|value| value.has_tag_name(tag))?
                .text()
        };
        let address: [u8; 4] = binary(info, "SimIP")?;
        let port = text("SimPort", "integer")?.trim().parse().ok()?;
        Some(Self {
            agent: Uuid::parse_str(text("AgentID", "uuid")?.trim()).ok()?,
            region_handle: u64::from_be_bytes(binary(info, "RegionHandle")?),
            simulator: SocketAddrV4::new(Ipv4Addr::from(address), port),
            seed: text("SeedCapability", "string")?.to_owned(),
        })
    }
}

fn binary<const N: usize>(map: Node<'_, '_>, name: &str) -> Option<[u8; N]> {
    let value = field(map, name).filter(|value| value.has_tag_name("binary"))?;
    let bytes = BASE64_STANDARD.decode(value.text()?.trim()).ok()?;
    bytes.try_into().ok()
}

fn refusal(body: Node<'_, '_>) -> Option<(Uuid, String)> {
    let info = child(field(body, "Info")?, "map")?;
    let agent = Uuid::parse_str(field(info, "AgentID")?.text()?.trim()).ok()?;
    let reason = field(info, "Reason")?.text().unwrap_or_default();
    Some((agent, reason.to_owned()))
}

impl State {
    /// A region can repeat an event. The session ignores one that answers no current teleport.
    pub(super) fn teleport_event(
        &mut self,
        shared: &Arc<Shared>,
        region: CircuitId,
        event: &RegionEvent<'_>,
    ) {
        let now = clock::now();
        match event.name {
            "TeleportFinish" => {
                let Some(destination) = Destination::read(event.body) else {
                    return;
                };
                let agent = destination.agent.into_bytes();
                let circuit = self
                    .session
                    .begin_move(agent, destination.region_handle, now);
                if let Some(circuit) = circuit
                    && self.open_line(shared, circuit, &destination).is_none()
                {
                    self.session.cannot_move(now);
                }
            }
            "TeleportFailed" => {
                let Some((agent, reason)) = refusal(event.body) else {
                    return;
                };
                self.session
                    .teleport_refused(region, agent.into_bytes(), reason, now);
            }
            _ => return,
        }
        self.flush_and_wake();
    }

    fn open_line(
        &mut self,
        shared: &Arc<Shared>,
        circuit: CircuitId,
        destination: &Destination,
    ) -> Option<()> {
        let services = self
            .inbox
            .next_region(destination.simulator, &destination.seed)?;
        let link = self.link.as_mut()?;
        let simulator = destination.simulator.into();
        let mut socket = connect(link.mode, simulator).ok()?;
        link.registry
            .register(&mut socket, Token(0), Interest::READABLE)
            .ok()?;
        let listener = self.next_listener.take()?;
        let listener = listener.start(shared, circuit, services.event_source()?)?;
        link.lines.push(Line {
            circuit,
            socket,
            simulator,
            listener: Some(listener),
            services: Some(services),
            #[cfg(feature = "nearby-avatars")]
            crowd: crate::nearby::Crowd::new(Uuid::from_bytes(link.agent.agent_id)),
            #[cfg(feature = "outfit")]
            wardrobe: crate::outfit::Wardrobe::new(Uuid::from_bytes(link.agent.agent_id)),
        });
        Some(())
    }

    pub(super) fn teleported(
        &mut self,
        request: SendId,
        result: Result<String, TeleportFailure>,
    ) -> Option<Event> {
        self.next_listener = None;
        if result.is_ok() {
            self.arrived();
        }
        if let Some(circuit) = self.session.circuit() {
            self.inbox.keep_circuit(circuit);
        }
        lock_owed(&self.owed).sends.settle(request)?;
        Some(Event::Teleported { request, result })
    }

    fn arrived(&mut self) {
        let here = self.session.circuit();
        let lines = self.link.iter_mut().flat_map(|link| &mut link.lines);
        let Some(services) = lines
            .filter(|line| Some(line.circuit) == here)
            .find_map(|line| line.services.take())
        else {
            return;
        };
        self.inbox.move_to(services);
        #[cfg(feature = "conferences")]
        if let Some(conferences) = &mut self.conferences {
            conferences.ask_again_in_new_region();
        }
        for picture in self.pictures.values_mut() {
            picture.reply = None;
        }
        lock_owed(&self.owed).finish_profile(Err(ProfileError::Unavailable));
    }
}

/// The system chooses the port when it connects, so check it afterwards.
fn connect(mode: Mode, simulator: SocketAddr) -> io::Result<UdpSocket> {
    let mut skipped = Vec::new();
    loop {
        let socket = new_socket(mode)?;
        socket.connect(simulator)?;
        if !retired(socket.local_addr()?.port()) {
            return Ok(socket);
        }
        skipped.push(socket);
    }
}
