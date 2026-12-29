// SPDX-License-Identifier: MPL-2.0

use super::{
    Connection, Event, Message, Phase, Purpose, SendId, Session, SessionError, Stage,
    teleport::without_addresses,
};
use crate::{Alert, ObjectId, SceneObject, Uuid};
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

const SIT_TIMEOUT: Duration = Duration::from_secs(10);
const LATE_ANSWER: Duration = Duration::from_secs(30);
const STAND_UP: u32 = 0x0001_0000;

/// The avatar sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seated {
    /// Whether the region's offer named the object that was asked for. If it named a different
    /// one, that is normally the root of a linked object, but it can be another seat.
    pub same_object: bool,
}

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
    /// The region can still answer an ended attempt until then.
    late_answer_until: Duration,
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
    seated: Seated,
    told_to_leave: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Attempt {
    request: SendId,
    object: ObjectId,
    deadline: Duration,
    /// The newest packet from the region at that time. Whatever is older cannot be an answer.
    asked_after: i64,
    /// What the avatar was attached to, by the position of each report. The first is the newest
    /// one known at that time.
    parents: BTreeMap<i64, u32>,
    offer: Option<Offer>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Offer {
    position: i64,
    seated: Seated,
}

impl Attempt {
    /// The seat's number and what the offer said, once both prove that she sits there.
    fn proof(&self) -> Option<(u32, Seated)> {
        let offer = self.offer?;
        let (&position, &parent) = self.parents.last_key_value()?;
        let parent_at = |end| {
            let mut until_then = self.parents.range(..=end);
            until_then.next_back().map_or(0, |(_, parent)| *parent)
        };
        let has_stood = || {
            let mut since = self.parents.range(self.asked_after + 1..);
            since.any(|(_, parent)| *parent == 0)
        };
        let is_new_seat = parent_at(self.asked_after) == 0
            || has_stood()
            || (position > offer.position && parent_at(offer.position) != parent);
        (parent != 0 && is_new_seat).then_some((parent, offer.seated))
    }

    fn result(self, result: Result<Seated, SitFailure>) -> Event {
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
}

impl Session {
    /// Sits on the object with this ID in the avatar's region, where the object itself puts
    /// people. Exactly one [`Event::Sat`] follows within ten seconds, before any
    /// [`Event::Closed`]. If the avatar already sits there, it follows at once. An avatar who
    /// sits elsewhere stands up first.
    ///
    /// After [`SitFailure::NoAnswer`] this returns [`SessionError::SitUnderWay`] for 30 seconds,
    /// because nothing would tell a late answer from a new one.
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
        if here.posture.attempt.is_some() || now < here.posture.late_answer_until {
            return Err(SessionError::SitUnderWay);
        }
        let object = ObjectId(object);
        let request = SendId(self.sends);
        self.sends += 1;
        match &here.posture.seat {
            Some(seat) if seat.object == object && !seat.told_to_leave => {
                self.events.push_back(Event::Sat {
                    request,
                    result: Ok(seat.seated),
                });
            }
            _ => here.ask_to_sit(request, object, now),
        }
        Ok(request)
    }

    pub(super) fn expire_sit(&mut self, now: Duration) {
        let Phase::Online(online) = &mut self.phase else {
            return;
        };
        if online.here.posture.deadline().is_some_and(|due| due <= now) {
            online
                .here
                .fail_to_sit(SitFailure::NoAnswer, &mut self.events, now);
        }
    }
}

impl Connection {
    fn ask_to_sit(&mut self, request: SendId, object: ObjectId, now: Duration) {
        let known = self.posture.latest;
        if known.is_some_and(|report| report.parent != 0) {
            self.stand_up();
        }
        self.posture.asked_before = true;
        self.posture.attempt = Some(Attempt {
            request,
            object,
            deadline: now + SIT_TIMEOUT,
            asked_after: self.circuit.newest_position(),
            parents: known.map(|r| (r.position, r.parent)).into_iter().collect(),
            offer: None,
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
        if !matches!(failure, SitFailure::Refused(_)) {
            self.posture.late_answer_until = now + LATE_ANSWER;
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
        if attempt.offer.is_some() || position <= attempt.asked_after {
            return;
        }
        let same_object = attempt.object == object;
        attempt.offer = Some(Offer {
            position,
            seated: Seated { same_object },
        });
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
        let mut is_news = posture.latest.is_none_or(|r| r.position < position);
        if is_news {
            posture.latest = Some(Report { position, parent });
        }
        if let Some(attempt) = &mut posture.attempt {
            let first = attempt.parents.first_key_value();
            is_news |= first.is_none_or(|(first, _)| *first < position);
            if is_news {
                attempt.parents.insert(position, parent);
            }
        }
        if is_news && posture.seat.take_if(|seat| seat.parent != parent).is_some() {
            events.push_back(Event::Stood);
        }
        self.sit_if_proven(events);
    }

    fn sit_if_proven(&mut self, events: &mut VecDeque<Event>) {
        let posture = &mut self.posture;
        let Some(attempt) = &posture.attempt else {
            return;
        };
        let Some((parent, seated)) = attempt.proof() else {
            return;
        };
        posture.seat = Some(Seat {
            object: attempt.object,
            parent,
            seated,
            told_to_leave: false,
        });
        self.circuit.stop_resending(Purpose::Sit);
        events.extend(posture.attempt.take().map(|a| a.result(Ok(seated))));
    }

    /// Regions refuse with an alert, which does not say what it is about. Only its words can tell.
    pub(super) fn alerted(
        &mut self,
        alert: &Alert,
        position: i64,
        events: &mut VecDeque<Event>,
        now: Duration,
    ) {
        let is_new = |attempt: &Attempt| position > attempt.asked_after;
        let mut texts = std::iter::once(&alert.message).chain(&alert.notices);
        if self.posture.attempt.as_ref().is_some_and(is_new)
            && texts.any(|text| is_about_sitting(text))
        {
            let reason = without_addresses(&alert.message, self.circuit_code);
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
    let mut after_lowercase = false;
    for c in text.chars() {
        if !c.is_alphabetic() || (c.is_uppercase() && after_lowercase) {
            words.push(' ');
        }
        words.extend(c.to_lowercase().filter(|c| c.is_alphabetic()));
        after_lowercase = c.is_lowercase();
    }
    words
}
