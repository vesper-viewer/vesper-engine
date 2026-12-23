// SPDX-License-Identifier: MPL-2.0
use super::{Prompts, authorize, check_terminal, device, submit};
use crate::{Client, Conversation, Event, SendError, SendId, Uuid, login::Grant};
use std::sync::mpsc::Receiver;

/// A separate chat disclosure must name this peer and describe public Nearby.
pub trait ChatPrompts: Prompts {
    fn peer(&self) -> Uuid;
}

/// One supervised chat session. The caller cannot open an inbox, change peer
/// or reuse the circuit for another login.
pub struct Chat {
    client: Client,
    peer: Uuid,
    me: Uuid,
}

impl Chat {
    /// The terminal must disclose public Nearby and the chosen IM recipient
    /// before confirming this attempt. Read events through closure even on cancellation.
    pub fn sign_in(prompts: &impl ChatPrompts) -> Result<(Self, Receiver<Event>), &'static str> {
        check_terminal()?;
        let peer = prompts.peer();
        if peer.is_nil() {
            return Err("Choose a peer before signing in.");
        }
        let (grant, _) = authorize(&device::Linux, prompts, submit)?;
        Self::enter(grant, peer, || prompts.cancelled())
    }

    pub(super) fn enter(
        grant: Grant,
        peer: Uuid,
        cancelled: impl Fn() -> bool,
    ) -> Result<(Self, Receiver<Event>), &'static str> {
        let (client, events) = Client::new();
        let me = Uuid::from_bytes(grant.pass.agent.agent_id);
        client.enter_supervised(grant, || cancelled() || peer == me)
            .map_err(|_| "Login accepted. Logout unconfirmed. Check account status before any further attempt.")?;
        Ok((Self { client, peer, me }, events))
    }

    pub fn avatar(&self) -> Uuid {
        self.me
    }

    pub fn send_nearby(&self, text: &str) -> Result<SendId, SendError> {
        self.client.send(Conversation::Nearby, text)
    }

    pub fn send_im(&self, text: &str) -> Result<SendId, SendError> {
        self.client.send(Conversation::Im(self.peer), text)
    }

    pub fn log_out(&self) {
        self.client.log_out();
    }
}
