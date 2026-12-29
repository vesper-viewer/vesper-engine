// SPDX-License-Identifier: MPL-2.0

use super::{
    Connection, Event, Message, Phase, Purpose, SendId, Session, SessionError, Stage,
    teleport::without_addresses,
};
use crate::{ObjectId, SceneObject, Uuid};
use std::{collections::VecDeque, time::Duration};

const SIT_TIMEOUT: Duration = Duration::from_secs(10);
const LATE_ANSWER: Duration = Duration::from_secs(30);
const STAND_UP: u32 = 0x0001_0000;

/// Why the avatar did not sit down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SitFailure {
    /// The region refused, in its own words. `[hidden]` replaces anything that could be an
    /// address, a code or an ID.
    Refused(String),
    /// The region did not show in time that the avatar sits there. Regions often say nothing
    /// about an object that is unknown or too far away. The avatar can still sit down later.
    NoAnswer,
    /// A teleport, a logout or the end of the session came first.
    Interrupted,
}

impl std::fmt::Display for SitFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(reason) => write!(f, "the region refused the seat: {reason}"),
            Self::NoAnswer => {
                f.write_str("the region did not show in time that the avatar sits there")
            }
            Self::Interrupted => f.write_str("the avatar left before sitting down"),
        }
    }
}

impl std::error::Error for SitFailure {}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Posture {
    asked_before: bool,
    latest: Option<Report>,
    seat: Option<Seat>,
    attempt: Option<Attempt>,
    unanswered: Option<Unanswered>,
}

#[derive(Clone, Debug, PartialEq)]
struct Unanswered {
    until: Duration,
    objects: Vec<ObjectId>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Doubt {
    Nothing,
    LateRefusal,
    LateOfferOfAnotherSeat,
    LateOfferOfAnySeat,
}

impl Doubt {
    fn includes_offers(self) -> bool {
        matches!(
            self,
            Self::LateOfferOfAnotherSeat | Self::LateOfferOfAnySeat
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Report {
    position: i64,
    parent: u32,
}

#[derive(Clone, Debug, PartialEq)]
struct Seat {
    object: ObjectId,
    parent: u32,
    told_to_leave: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Attempt {
    request: SendId,
    object: ObjectId,
    deadline: Duration,
    doubt: Doubt,
    offered: bool,
    latest_before: i64,
    proof_after: Option<i64>,
    doubtful_refusal: Option<String>,
}

impl Attempt {
    fn result(self, result: Result<(), SitFailure>) -> Event {
        Event::Sat {
            request: self.request,
            result,
        }
    }
}

impl Posture {
    pub fn deadline(&self) -> Option<Duration> {
        self.attempt.as_ref().map(|attempt| attempt.deadline)
    }

    pub fn interrupt(&mut self) -> Option<Event> {
        let attempt = self.attempt.take()?;
        Some(attempt.result(Err(SitFailure::Interrupted)))
    }

    fn doubt(&self, object: ObjectId, now: Duration) -> Doubt {
        match &self.unanswered {
            Some(earlier) if now < earlier.until => {
                match (earlier.objects.contains(&object), earlier.objects.len()) {
                    (true, 1) => Doubt::LateRefusal,
                    (true, _) => Doubt::LateOfferOfAnySeat,
                    (false, _) => Doubt::LateOfferOfAnotherSeat,
                }
            }
            _ => Doubt::Nothing,
        }
    }

    fn is_attached(&self) -> bool {
        self.latest.is_some_and(|report| report.parent != 0)
    }
}

impl Session {
    /// Sits on the object with this ID in the avatar's region, where the object itself puts
    /// people. Exactly one [`Event::Sat`] follows within ten seconds, before any
    /// [`Event::Closed`]. If the avatar already sits there, it follows at once. An avatar who
    /// sits elsewhere stands up first.
    ///
    /// Success means that the region answered with a seat and then, or just before, reported the
    /// avatar as attached to something. The avatar's reported position plays no part.
    pub fn sit(&mut self, object: Uuid, now: Duration) -> Result<SendId, SessionError> {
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
        if here.posture.attempt.is_some() {
            return Err(SessionError::SitUnderWay);
        }
        let request = SendId(self.sends);
        self.sends += 1;
        let object = ObjectId(object);
        let seat = here.posture.seat.as_ref();
        if seat.is_some_and(|seat| seat.object == object && !seat.told_to_leave) {
            self.events.push_back(Event::Sat {
                request,
                result: Ok(()),
            });
        } else {
            here.ask_to_sit(request, object, now);
        }
        Ok(request)
    }

    pub(super) fn expire_sit(&mut self, now: Duration) {
        let Phase::Online(online) = &mut self.phase else {
            return;
        };
        let posture = &mut online.here.posture;
        let Some(attempt) = posture.attempt.as_mut().filter(|a| a.deadline <= now) else {
            return;
        };
        let refused = attempt.doubtful_refusal.take();
        let failure = refused.map_or(SitFailure::NoAnswer, SitFailure::Refused);
        online.here.fail_to_sit(failure, &mut self.events, now);
    }
}

impl Connection {
    fn ask_to_sit(&mut self, request: SendId, object: ObjectId, now: Duration) {
        if self.posture.is_attached() {
            self.stand_up();
        }
        let posture = &mut self.posture;
        let doubt = posture.doubt(object, now);
        let certain = !doubt.includes_offers() && !posture.is_attached();
        let latest_before = posture.latest.map_or(i64::MIN, |report| report.position);
        posture.asked_before = true;
        posture.attempt = Some(Attempt {
            request,
            object,
            deadline: now + SIT_TIMEOUT,
            doubt,
            offered: false,
            latest_before,
            proof_after: certain.then_some(latest_before),
            doubtful_refusal: None,
        });
        self.send_control(
            Message::AgentRequestSit {
                agent: self.agent,
                object,
            },
            Purpose::Sit,
            now,
        );
    }

    /// Unreliable, because a copy sent again later could unseat the avatar. The second update
    /// releases the control.
    fn stand_up(&mut self) {
        if let Some(seat) = &mut self.posture.seat {
            seat.told_to_leave = true;
        }
        for control_flags in [STAND_UP, 0] {
            self.circuit.send_unreliable(Message::AgentUpdate {
                agent: self.agent,
                control_flags,
            });
        }
    }

    pub(super) fn stand_up_before_teleport(&mut self, events: &mut VecDeque<Event>, now: Duration) {
        self.fail_to_sit(SitFailure::Interrupted, events, now);
        if self.posture.asked_before {
            self.stand_up();
        }
    }

    pub(super) fn fail_to_sit(
        &mut self,
        failure: SitFailure,
        events: &mut VecDeque<Event>,
        now: Duration,
    ) {
        let Some(attempt) = self.posture.attempt.take() else {
            return;
        };
        self.circuit.stop_resending(Purpose::Sit);
        if attempt.doubt != Doubt::Nothing || !matches!(failure, SitFailure::Refused(_)) {
            let earlier = self.posture.unanswered.take();
            let mut objects = earlier
                .filter(|_| attempt.doubt != Doubt::Nothing)
                .map_or_else(Vec::new, |earlier| earlier.objects);
            if !objects.contains(&attempt.object) {
                objects.push(attempt.object);
            }
            self.posture.unanswered = Some(Unanswered {
                until: now + LATE_ANSWER,
                objects,
            });
        }
        events.push_back(attempt.result(Err(failure)));
    }

    /// An offer can name a linked object by its root.
    pub(super) fn seat_offered(
        &mut self,
        object: ObjectId,
        position: i64,
        events: &mut VecDeque<Event>,
        now: Duration,
    ) {
        let Some(attempt) = &mut self.posture.attempt else {
            return;
        };
        let answers_this_attempt = match attempt.doubt {
            Doubt::Nothing | Doubt::LateRefusal => true,
            Doubt::LateOfferOfAnotherSeat => attempt.object == object,
            Doubt::LateOfferOfAnySeat => false,
        };
        if attempt.offered || !answers_this_attempt {
            return;
        }
        attempt.offered = true;
        attempt
            .proof_after
            .get_or_insert(position.max(attempt.latest_before));
        self.circuit.stop_resending(Purpose::Sit);
        self.send_control(Message::AgentSit(self.agent), Purpose::Sit, now);
        self.sit_if_proven(events);
    }

    pub(super) fn objects_reported(
        &mut self,
        objects: &[SceneObject],
        position: i64,
        events: &mut VecDeque<Event>,
    ) {
        let me = ObjectId(self.agent.agent_id);
        let Some(parent) = objects.iter().rfind(|o| o.id == me).map(|o| o.parent) else {
            return;
        };
        let posture = &mut self.posture;
        if posture
            .latest
            .is_some_and(|latest| latest.position >= position)
        {
            return;
        }
        posture.latest = Some(Report { position, parent });
        if posture.seat.take_if(|seat| seat.parent != parent).is_some() {
            events.push_back(Event::Stood);
        }
        if parent == 0
            && let Some(attempt) = posture
                .attempt
                .as_mut()
                .filter(|a| !a.doubt.includes_offers())
        {
            attempt.proof_after.get_or_insert(position);
        }
        self.sit_if_proven(events);
    }

    fn sit_if_proven(&mut self, events: &mut VecDeque<Event>) {
        let posture = &mut self.posture;
        let Some(Report { position, parent }) = posture.latest.filter(|r| r.parent != 0) else {
            return;
        };
        let proven = |attempt: &mut Attempt| {
            attempt.offered && attempt.proof_after.is_some_and(|after| position > after)
        };
        let Some(attempt) = posture.attempt.take_if(proven) else {
            return;
        };
        posture.seat = Some(Seat {
            object: attempt.object,
            parent,
            told_to_leave: false,
        });
        self.circuit.stop_resending(Purpose::Sit);
        events.push_back(attempt.result(Ok(())));
    }

    /// Regions refuse with an alert, which does not say what it is about. Only its words can tell.
    pub(super) fn alerted(
        &mut self,
        message: &str,
        notices: &[String],
        events: &mut VecDeque<Event>,
        now: Duration,
    ) {
        let Some(attempt) = &mut self.posture.attempt else {
            return;
        };
        if !std::iter::once(message)
            .chain(notices.iter().map(String::as_str))
            .any(is_about_sitting)
        {
            return;
        }
        let reason = without_addresses(message, self.circuit_code);
        if attempt.doubt != Doubt::Nothing {
            attempt.doubtful_refusal = Some(reason);
        } else {
            self.fail_to_sit(SitFailure::Refused(reason), events, now);
        }
    }
}

fn is_about_sitting(text: &str) -> bool {
    words_and_notice_name_parts(text).split(' ').any(|word| {
        matches!(
            word,
            "sit" | "sits" | "sitting" | "seat" | "seats" | "seated"
        )
    })
}

fn words_and_notice_name_parts(text: &str) -> String {
    let mut words = String::new();
    for c in text.chars() {
        if !c.is_lowercase() {
            words.push(' ');
        }
        words.extend(c.to_lowercase().filter(|c| c.is_alphabetic()));
    }
    words
}
