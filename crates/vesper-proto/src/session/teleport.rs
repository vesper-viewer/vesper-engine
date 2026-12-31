// SPDX-License-Identifier: MPL-2.0

use super::{
    CircuitId, Connection, Event, Message, Online, Phase, Purpose, SEND_GRACE, SendId, Session,
    SessionError, SessionPass, Stage,
};
use crate::{CloseReason, Error, MapBlock, Uuid};
use std::time::Duration;

/// A program retries every 30 seconds, so an attempt has to end before that.
const TELEPORT_TIMEOUT: Duration = Duration::from_secs(25);
/// More time once the region has agreed. OpenSimulator waits 25 seconds for the avatar to arrive.
/// Only then does it refuse and keep her, which saves the session.
const ENTRY_GRACE: Duration = Duration::from_secs(4);
/// A region can still refuse this long after an attempt ended without its answer.
const LATE_REFUSAL: Duration = Duration::from_secs(30);
/// A refusal the region has already sent can still arrive this much later. The event queue pauses
/// for up to 8 seconds after a failure.
const REFUSAL_ON_THE_WAY: Duration = Duration::from_secs(10);
/// LibreMetaverse's `SimAccess.Down` and `SimAccess.NonExistent`.
const DOWN: u8 = 254;
const NON_EXISTENT: u8 = 255;
const REGION_METERS: u64 = 256;
const LANDING: [f32; 3] = [128., 128., 25.];
const FACING: [f32; 3] = [1., 0., 0.];
const MAX_REASON: usize = 200;
const LONGEST_WORD: usize = 30;

/// Why a teleport did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TeleportFailure {
    /// The simulator refused, in its own words. `[hidden]` replaces anything that could be an
    /// address, a code or an ID.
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
            here.circuit.stop_resending(Purpose::Teleport);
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

    /// Whether a teleport still has to get its result.
    pub fn is_teleporting(&self) -> bool {
        matches!(&self.phase, Phase::Online(online) if online.journey.is_some())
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
        journey.doubtful_refusal = None;
        online.here.circuit.stop_resending(Purpose::Teleport);
        let pass = SessionPass {
            agent: online.here.agent,
            circuit_code: online.here.circuit_code,
        };
        let mut next = Connection::open(id, pass, now);
        next.own_avatar.wanted = online.here.own_avatar.wanted;
        online.left = Some(std::mem::replace(&mut online.here, next));
        Some(id)
    }

    /// No socket could be opened for [`begin_move`](Self::begin_move).
    pub fn cannot_move(&mut self, now: Duration) {
        if let Phase::Online(online) = &self.phase
            && online.is_crossing()
        {
            self.end(online.here.id, CloseReason::Unreachable, false, now);
        }
    }

    /// The region on this circuit refused, either there or through its event queue. Only the
    /// region that was asked can refuse. A refusal does not say which attempt it answers. While
    /// it could belong to an earlier attempt, this one goes on. The refusal is reported at the
    /// time limit if the region has not agreed, or the new one has not admitted the avatar.
    pub fn teleport_refused(
        &mut self,
        circuit: CircuitId,
        agent_id: Uuid,
        reason: String,
        now: Duration,
    ) {
        self.expire_journey(now);
        if !self.answers_teleports(circuit) {
            return;
        }
        let Phase::Online(online) = &mut self.phase else {
            return;
        };
        if online.here.agent.agent_id != agent_id {
            return;
        }
        let possibly_late = now < online.doubt_refusals_until;
        let Some(journey) = &mut online.journey else {
            return;
        };
        let reason = without_addresses(&reason, online.here.circuit_code);
        match journey.step {
            Step::Finding { .. } => {}
            _ if possibly_late => journey.doubtful_refusal = Some(reason),
            Step::Asked { .. } | Step::Crossing => {
                self.fail_journey(TeleportFailure::Refused(reason), now);
            }
        }
    }

    /// The circuit that carries answers to a teleport request.
    fn answers_teleports(&self, circuit: CircuitId) -> bool {
        let Phase::Online(online) = &self.phase else {
            return false;
        };
        let region = if online.is_crossing() {
            online.left.as_ref()
        } else {
            Some(&online.here)
        };
        region.is_some_and(|region| region.id == circuit)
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
                here.circuit.stop_resending(Purpose::Teleport);
                here.stand_up_before_teleport(&mut self.events, now);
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
        online.doubt_refusals_until = Duration::ZERO;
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
        online.here.circuit.stop_resending(Purpose::Teleport);
        let asked = !matches!(journey.step, Step::Finding { .. });
        if asked && matches!(failure, TeleportFailure::Refused(_)) && now < journey.deadline {
            online.doubt_refusals_until = now + REFUSAL_ON_THE_WAY;
        } else if asked {
            online.doubt_refusals_until = now + LATE_REFUSAL;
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

    /// Once the new region was asked to admit the avatar, only a refusal shows that the old one
    /// still has it. Without that, neither circuit can be trusted and the session ends. A refusal
    /// that may be late is enough here, because the new region had until now to admit the avatar.
    /// If that is wrong, the old circuit soon closes or times out.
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
        let refused = journey.doubtful_refusal.take();
        let failure = match (journey.step, refused) {
            (Step::Finding { missing_at: None }, _) => TeleportFailure::NoAnswer,
            (Step::Finding { .. }, _) => TeleportFailure::UnknownRegion,
            (Step::Asked { .. }, None) => TeleportFailure::NoAnswer,
            (Step::Asked { .. }, Some(reason)) => TeleportFailure::Refused(reason),
            (Step::Crossing, Some(reason)) if online.left.is_some() => {
                TeleportFailure::Refused(reason)
            }
            (Step::Crossing, _)
                if online.left.is_some() && matches!(online.here.stage, Stage::Opening { .. }) =>
            {
                TeleportFailure::Unreachable
            }
            (Step::Crossing, _) => return self.close(CloseReason::TimedOut, true),
        };
        self.fail_journey(failure, now);
    }
}

impl Online {
    pub fn is_crossing(&self) -> bool {
        self.journey
            .as_ref()
            .is_some_and(|journey| journey.step == Step::Crossing)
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

/// A refusal is shown and logged by programs, so it must not carry an address, a code or an ID.
/// Only plain words and small numbers are certain not to.
pub(super) fn without_addresses(reason: &str, circuit_code: u32) -> String {
    let words = reason.split_whitespace().map(|word| {
        if is_plain(word, circuit_code) {
            word
        } else {
            "[hidden]"
        }
    });
    let text = words.collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return "no reason given".into();
    }
    text.chars().take(MAX_REASON).collect()
}

fn is_plain(word: &str, circuit_code: u32) -> bool {
    if word.contains("::") {
        return false;
    }
    let around = "()[]\"'“”‘’.,;!?";
    let word = word.trim_start_matches(|c| around.contains(c));
    let word = word.trim_end_matches(|c| c == ':' || around.contains(c));
    let number = word.len() <= 3 && word.bytes().all(|b| b.is_ascii_digit());
    let text = word.len() <= LONGEST_WORD
        && !word.eq_ignore_ascii_case("localhost")
        && word
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, '-' | '\'' | '’'));
    text || (number && word.parse() != Ok(circuit_code))
}
