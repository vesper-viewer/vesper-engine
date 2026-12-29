// SPDX-License-Identifier: MPL-2.0

use super::{
    CircuitId, Connection, Event, Message, Phase, Purpose, SEND_GRACE, SendId, Session,
    SessionError, SessionPass, Stage,
};
use crate::{CloseReason, Error, MapBlock, Uuid};
use std::time::Duration;

/// A program retries every 30 seconds, so an attempt has to end before that.
const TELEPORT_TIMEOUT: Duration = Duration::from_secs(25);
/// More time once the region has agreed. OpenSimulator waits 25 seconds for the avatar to arrive.
/// Only then does it refuse and keep her, which saves the session.
const ENTRY_GRACE: Duration = Duration::from_secs(4);
/// LibreMetaverse's `SimAccess.Down` and `SimAccess.NonExistent`.
const DOWN: u8 = 254;
const NON_EXISTENT: u8 = 255;
const REGION_METERS: u64 = 256;
const LANDING: [f32; 3] = [128., 128., 25.];
const FACING: [f32; 3] = [1., 0., 0.];
const MAX_REASON: usize = 200;

/// Why a teleport did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TeleportFailure {
    /// The simulator refused, in its own words. Text that holds an address or ID is left out.
    Refused(String),
    /// The world map lists the region as down.
    Offline,
    /// The world map has no region with this name.
    UnknownRegion,
    /// No answer came in time.
    NoAnswer,
    /// The simulator agreed, but the new region never answered or turned the avatar away.
    Unreachable,
    /// Logout began first, or [`Event::Closed`] follows because the move broke halfway.
    Closed,
}

impl std::fmt::Display for TeleportFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(reason) => write!(f, "the teleport was refused: {reason}"),
            Self::Offline => f.write_str("the region is offline"),
            Self::UnknownRegion => f.write_str("no region has this name"),
            Self::NoAnswer => f.write_str("the teleport got no answer"),
            Self::Unreachable => f.write_str("the new region did not respond"),
            Self::Closed => f.write_str("the session ended before the teleport"),
        }
    }
}

impl std::error::Error for TeleportFailure {}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Journey {
    request: SendId,
    name: String,
    deadline: Duration,
    step: Step,
    doubtful_refusal: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// The map can answer in several packets. After its closing block, wait a moment for a match
    /// that was overtaken.
    Finding {
        missing_at: Option<Duration>,
    },
    Asked {
        region_handle: u64,
    },
    Crossing,
}

impl Journey {
    pub fn deadline(&self) -> Duration {
        match self.step {
            Step::Finding {
                missing_at: Some(at),
            } => at.min(self.deadline),
            _ => self.deadline,
        }
    }

    pub fn result(self, result: Result<String, TeleportFailure>) -> Event {
        Event::Teleported {
            request: self.request,
            result,
        }
    }
}

impl Session {
    /// Goes to the region with this exact name, ignoring case. Exactly one
    /// [`Event::Teleported`] follows in less than 30 seconds, before any [`Event::Closed`]. If
    /// the avatar is already there, it follows at once.
    ///
    /// Once the region agrees, its answer names the new region's address. Report that with
    /// [`begin_move`](Self::begin_move). Messages still waiting when the avatar arrives become
    /// unconfirmed, because the new region never sees them.
    pub fn teleport(&mut self, region: &str, now: Duration) -> Result<SendId, SessionError> {
        let Phase::Online(online) = &mut self.phase else {
            return Err(SessionError::NotActive);
        };
        if online.journey.is_some() {
            return Err(SessionError::TeleportUnderWay);
        }
        let here = &mut online.here;
        if here.stage != Stage::Active {
            return Err(SessionError::NotActive);
        }
        let name = region.trim();
        if name.is_empty() {
            return Err(SessionError::Packet(Error::InvalidText));
        }
        let current = here.region.clone().filter(|current| same(current, name));
        if current.is_none() {
            // A cancellation sent again now could end this attempt.
            here.circuit.stop_teleport();
            let request = Message::MapNameRequest {
                agent: here.agent,
                name: name.to_owned(),
            };
            here.circuit
                .send_reliable(request, Purpose::Teleport, now, None)
                .map_err(SessionError::Packet)?;
        }
        let request = SendId(self.sends);
        self.sends += 1;
        let journey = Journey {
            request,
            name: name.to_owned(),
            deadline: now + TELEPORT_TIMEOUT,
            step: Step::Finding { missing_at: None },
            doubtful_refusal: None,
        };
        match current {
            Some(current) => self.events.push_back(journey.result(Ok(current))),
            None => online.journey = Some(journey),
        }
        Ok(request)
    }

    /// The event queue reported that this avatar may enter the region with this handle. Returns
    /// the new circuit if the current teleport asked for that region. Connect a new socket to
    /// the region's address for it, or call [`cannot_move`](Self::cannot_move). A repeated or
    /// late report returns nothing.
    pub fn begin_move(
        &mut self,
        agent_id: Uuid,
        region_handle: u64,
        now: Duration,
    ) -> Option<CircuitId> {
        self.expire_journey(now);
        let id = CircuitId(self.circuits + 1);
        let Phase::Online(online) = &mut self.phase else {
            return None;
        };
        let journey = online.journey.as_mut()?;
        if journey.step != (Step::Asked { region_handle }) || online.here.agent.agent_id != agent_id
        {
            return None;
        }
        self.circuits += 1;
        journey.step = Step::Crossing;
        journey.deadline += ENTRY_GRACE;
        online.here.circuit.stop_teleport();
        let pass = SessionPass {
            agent: online.here.agent,
            circuit_code: online.here.circuit_code,
        };
        let next = Connection::open(id, pass, now);
        online.left = Some(std::mem::replace(&mut online.here, next));
        Some(id)
    }

    /// No socket could be opened for [`begin_move`](Self::begin_move).
    pub fn cannot_move(&mut self, now: Duration) {
        self.fail_journey(TeleportFailure::Unreachable, now);
    }

    /// The old region refused, either on its circuit or through its event queue. A refusal does
    /// not say which attempt it answers. While an earlier attempt could still be refused, this
    /// one goes on and reports the refusal only if nothing better arrives in time.
    pub fn teleport_refused(&mut self, agent_id: Uuid, reason: String, now: Duration) {
        self.expire_journey(now);
        let Phase::Online(online) = &mut self.phase else {
            return;
        };
        if online.here.agent.agent_id != agent_id {
            return;
        }
        let possibly_late = online.unanswered > 0;
        online.unanswered = online.unanswered.saturating_sub(1);
        let Some(journey) = &mut online.journey else {
            return;
        };
        let reason = without_addresses(reason);
        match journey.step {
            Step::Finding { .. } => {}
            Step::Asked { .. } | Step::Crossing if possibly_late => {
                journey.doubtful_refusal = Some(reason);
            }
            Step::Crossing if online.left.is_none() => {}
            Step::Asked { .. } | Step::Crossing => {
                self.fail_journey(TeleportFailure::Refused(reason), now);
            }
        }
    }

    /// The circuit that carries answers to a teleport request.
    pub(super) fn answers_teleports(&self, circuit: CircuitId) -> bool {
        let Phase::Online(online) = &self.phase else {
            return false;
        };
        match &online.journey {
            Some(journey) if journey.step == Step::Crossing => {
                online.left.as_ref().is_some_and(|left| left.id == circuit)
            }
            _ => online.here.id == circuit,
        }
    }

    pub(super) fn found(&mut self, regions: &[MapBlock], now: Duration) {
        let Phase::Online(online) = &mut self.phase else {
            return;
        };
        let Some(journey) = &mut online.journey else {
            return;
        };
        let Step::Finding { missing_at } = &mut journey.step else {
            return;
        };
        let named = |last: bool| {
            let name = &journey.name;
            regions
                .iter()
                .find(|r| ((r.x, r.y) == (0, 0)) == last && same(&r.name, name))
        };
        // Partial matches come first. The last block repeats the request at zero coordinates.
        let Some(region) = named(false) else {
            if named(true).is_some() {
                missing_at.get_or_insert(now + SEND_GRACE);
            }
            return;
        };
        match region.access {
            DOWN => self.fail_journey(TeleportFailure::Offline, now),
            NON_EXISTENT => self.fail_journey(TeleportFailure::UnknownRegion, now),
            _ => {
                let corner = |regions: u16| u64::from(regions) * REGION_METERS;
                let region_handle = corner(region.x) << 32 | corner(region.y);
                journey.step = Step::Asked { region_handle };
                let here = &mut online.here;
                here.circuit.stop_teleport();
                here.send_control(
                    Message::TeleportLocationRequest {
                        agent: here.agent,
                        region_handle,
                        position: LANDING,
                        look_at: FACING,
                    },
                    Purpose::Teleport,
                    now,
                );
            }
        }
    }

    /// Ends a teleport whose new region admitted the avatar. False if there was none.
    pub(super) fn arrive(&mut self) -> bool {
        let Phase::Online(online) = &mut self.phase else {
            return false;
        };
        let Some(journey) = online.journey.take() else {
            return false;
        };
        online.unanswered = 0;
        online.logout_unconfirmed = false;
        let region = online.here.region.clone().unwrap_or_default();
        if let Some(left) = online.left.take() {
            self.retire(left, true);
        }
        self.events.push_back(journey.result(Ok(region)));
        true
    }

    /// Stays in the old region, which must still be held.
    pub(super) fn fail_journey(&mut self, failure: TeleportFailure, now: Duration) {
        let Phase::Online(online) = &mut self.phase else {
            return;
        };
        let Some(journey) = online.journey.take() else {
            return;
        };
        let next = online
            .left
            .take()
            .map(|left| std::mem::replace(&mut online.here, left));
        online.here.circuit.stop_teleport();
        if !matches!(journey.step, Step::Finding { .. })
            && !matches!(failure, TeleportFailure::Refused(_))
        {
            online.unanswered = online.unanswered.saturating_add(1);
            online.here.cancel_teleport(now);
        }
        if let Some(next) = next {
            self.retire(next, true);
        }
        self.events.push_back(journey.result(Err(failure)));
    }

    /// Logout ends a teleport first. Halfway, either region may hold the avatar, so both
    /// circuits stay and are logged out.
    pub(super) fn leave_journey(&mut self, now: Duration) {
        let Phase::Online(online) = &mut self.phase else {
            return;
        };
        let Some(journey) = online.journey.take() else {
            return;
        };
        if matches!(journey.step, Step::Asked { .. }) {
            online.here.cancel_teleport(now);
        }
        self.events
            .push_back(journey.result(Err(TeleportFailure::Closed)));
    }

    /// Once the new region was asked to admit the avatar, only a refusal proves that the old one
    /// still has it. Without that, neither circuit can be trusted and the session ends.
    pub(super) fn expire_journey(&mut self, now: Duration) {
        let Phase::Online(online) = &mut self.phase else {
            return;
        };
        let Some(journey) = online
            .journey
            .as_mut()
            .filter(|journey| journey.deadline() <= now)
        else {
            return;
        };
        let failure = match journey.step {
            Step::Finding { missing_at: None } => TeleportFailure::NoAnswer,
            Step::Finding { .. } => TeleportFailure::UnknownRegion,
            Step::Asked { .. } => journey
                .doubtful_refusal
                .take()
                .map_or(TeleportFailure::NoAnswer, TeleportFailure::Refused),
            Step::Crossing
                if online.left.is_some() && matches!(online.here.stage, Stage::Opening { .. }) =>
            {
                TeleportFailure::Unreachable
            }
            Step::Crossing => return self.close(CloseReason::TimedOut, true),
        };
        self.fail_journey(failure, now);
    }
}

impl Connection {
    fn cancel_teleport(&mut self, now: Duration) {
        self.send_control(Message::TeleportCancel(self.agent), Purpose::Teleport, now);
    }
}

fn same(one: &str, other: &str) -> bool {
    one.trim().to_lowercase() == other.trim().to_lowercase()
}

/// A refusal is shown and logged by programs, so it must not carry a service address or an ID.
fn without_addresses(reason: String) -> String {
    let private = reason.contains("://")
        || reason
            .split(|c: char| c.is_whitespace() || "()[]<>,;=/'\"".contains(c))
            .any(names_a_host)
        || reason
            .split(|c: char| !(c.is_ascii_hexdigit() || matches!(c, '.' | '-')))
            .map(|word| word.trim_matches(|c| matches!(c, '.' | '-')))
            .any(|word| {
                word.parse::<std::net::Ipv4Addr>().is_ok()
                    || (word.len() >= 32 && word.bytes().all(|b| b != b'.'))
            });
    if private || reason.trim().is_empty() {
        return "no reason given".into();
    }
    reason.chars().take(MAX_REASON).collect()
}

fn names_a_host(word: &str) -> bool {
    let word = word.trim_end_matches(['.', ':', '!', '?']);
    let dotted = word.trim_start_matches('.').contains('.') && word.parse::<f64>().is_err();
    let port = word
        .rsplit_once(':')
        .is_some_and(|(_, port)| port.parse::<u16>().is_ok());
    dotted || port || word.parse::<std::net::Ipv6Addr>().is_ok()
}
