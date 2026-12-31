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
const ABOUT_SITTING: [&str; 6] = ["sit", "sits", "sitting", "seat", "seats", "seated"];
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
    /// The region offered no seat in time and did not refuse one. Regions often say nothing about
    /// an object that is unknown or too far away. The avatar can still sit down later.
    NoAnswer,
    /// The region offered a seat but did not show in time that the avatar sits there. She may sit
    /// there all the same.
    NotShown,
    /// A teleport, a logout or the end of the session came first.
    Interrupted,
}

impl std::fmt::Display for SitFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(reason) => write!(f, "the region refused the seat: {reason}"),
            Self::NoAnswer => f.write_str("the region offered no seat in time"),
            Self::NotShown => {
                f.write_str("the region offered a seat but did not show the avatar on it in time")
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
    /// The last one that ended without an answer. The avatar may sit there since.
    unsettled: Option<Attempt>,
    /// The region can still answer an ended attempt until then.
    late_answer_until: Duration,
    /// Words of another refusal that the program waits for.
    other_refusal: &'static [&'static str],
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
    /// Whether an [`Event::Sat`] told the program about it.
    known_to_program: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Attempt {
    request: SendId,
    object: ObjectId,
    deadline: Duration,
    /// The newest packet from the region at that time. Whatever is older cannot be an answer.
    asked_after: i64,
    /// The newest report at that time.
    known: Option<Report>,
    /// What the avatar was attached to, by the position of that report and of every one heard since.
    parents: BTreeMap<i64, u32>,
    offer: Option<Offer>,
    /// The first packet that the region can have sent after it heard [`Message::AgentSit`]. No older
    /// report can tell that she did not sit down.
    taken: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Offer {
    position: i64,
    seated: Seated,
}

impl Attempt {
    /// The seat's number and what the offer said, once both prove that she sits there.
    fn proof(&self, latest: Report) -> Option<(u32, Seated)> {
        let offer = self.offer?;
        let Report { position, parent } = latest;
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
        (parent != 0 && position > self.asked_after && is_new_seat)
            .then_some((parent, offer.seated))
    }

    fn unanswered(&self) -> SitFailure {
        match self.offer {
            Some(_) => SitFailure::NotShown,
            None => SitFailure::NoAnswer,
        }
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

    /// Why asking for this object now could pull her off a seat that the region has not shown.
    fn doubt(&self, object: ObjectId) -> Option<SitFailure> {
        let earlier = self.unsettled.as_ref()?;
        let may_sit = earlier.offer.is_some()
            || self.latest.is_none_or(|latest| {
                latest.position > earlier.asked_after
                    && latest.parent != 0
                    && earlier.object == object
            });
        may_sit.then(|| earlier.unanswered())
    }

    fn forget_if_settled(&mut self) {
        let latest = self.latest.map(|report| report.position);
        self.unsettled
            .take_if(|attempt| attempt.taken.is_some() && latest >= attempt.taken);
    }

    pub fn acknowledged(&mut self, position: i64) {
        if let Some(attempt) = self.attempt.as_mut().or(self.unsettled.as_mut())
            && attempt.offer.is_some()
        {
            attempt.taken = Some(position);
        }
        self.forget_if_settled();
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
    /// After [`SitFailure::NoAnswer`] or [`SitFailure::NotShown`] this returns
    /// [`SessionError::SitUnderWay`] for 30 seconds, because nothing would tell a late answer from a
    /// new one. A late offer starts that time again.
    ///
    /// After that, as long as the avatar may sit on a seat that the region offered and has not
    /// shown, nothing is sent, for any object, and [`SitFailure::NotShown`] follows at once. If the
    /// region has shown her there by then, success follows at once. Without an offer, the region is
    /// asked again unless it has not reported her or she may already be on that seat. If it had
    /// reported her before and its whole answer was lost, that can move her once.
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
        let doubt = here.posture.doubt(object);
        let result = match &mut here.posture.seat {
            Some(seat) if seat.object == object && !seat.told_to_leave => {
                seat.known_to_program = true;
                Ok(seat.seated)
            }
            _ => match doubt {
                Some(failure) => Err(failure),
                None => {
                    here.ask_to_sit(request, object, now);
                    return Ok(request);
                }
            },
        };
        self.events.push_back(Event::Sat { request, result });
        Ok(request)
    }

    pub(super) fn expire_sit(&mut self, now: Duration) {
        let Phase::Online(online) = &mut self.phase else {
            return;
        };
        let here = &mut online.here;
        if let Some(attempt) = &here.posture.attempt
            && attempt.deadline <= now
        {
            let failure = attempt.unanswered();
            here.fail_to_sit(failure, &mut self.events, now);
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
        self.posture.unsettled = None;
        self.own_avatar.asked_for_a_seat();
        self.posture.attempt = Some(Attempt {
            request,
            object,
            deadline: now + SIT_TIMEOUT,
            asked_after: self.circuit.newest_position(),
            known,
            parents: known.map(|r| (r.position, r.parent)).into_iter().collect(),
            offer: None,
            taken: None,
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
        self.posture.unsettled = None;
        for control_flags in [STAND_UP, 0] {
            self.update_agent(control_flags);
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
        let leaves = failure == SitFailure::Interrupted;
        if leaves {
            self.posture.unsettled = None;
            self.circuit.stop_resending(Purpose::Sit);
        }
        let Some(attempt) = self.posture.attempt.take() else {
            return;
        };
        if attempt.offer.is_none() {
            self.circuit.stop_resending(Purpose::Sit);
        }
        // An alert after an offer can be about something else.
        if attempt.offer.is_some() || !matches!(failure, SitFailure::Refused(_)) {
            self.posture.late_answer_until = now + LATE_ANSWER;
            self.posture.unsettled = (!leaves).then(|| attempt.clone());
            self.posture.forget_if_settled();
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
        let posture = &mut self.posture;
        let can_be_late = now < posture.late_answer_until;
        let late = posture.unsettled.as_mut().filter(|_| can_be_late);
        let Some(attempt) = posture.attempt.as_mut().or(late) else {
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
        if posture.attempt.is_none() {
            posture.late_answer_until = now + LATE_ANSWER;
        }
        self.circuit.stop_resending(Purpose::Sit);
        self.send_control(Message::AgentSit(self.agent), Purpose::Sit, now);
        self.sit_if_proven(events);
    }

    pub(super) fn objects_reported(
        &mut self,
        objects: &[SceneObject],
        position: i64,
        events: &mut VecDeque<Event>,
        now: Duration,
    ) {
        let Some(parent) = self.find_her(objects).map(|her| her.parent) else {
            return;
        };
        let posture = &mut self.posture;
        let is_newest = posture.latest.is_none_or(|r| r.position < position);
        let mut is_news = is_newest;
        if is_newest {
            posture.latest = Some(Report { position, parent });
        }
        if let Some(attempt) = &posture.attempt {
            is_news |= attempt.known.is_none_or(|r| r.position < position);
        }
        let is_too_late = posture.attempt.is_none() && now >= posture.late_answer_until;
        if let Some(attempt) = posture.attempt.as_mut().or(posture.unsettled.as_mut()) {
            if !is_too_late {
                attempt.parents.insert(position, parent);
            } else if attempt.offer.is_none() {
                attempt.parents.clear();
            }
        }
        if is_news
            && let Some(left) = posture.seat.take_if(|seat| seat.parent != parent)
            && left.known_to_program
        {
            events.push_back(Event::Stood);
        }
        self.sit_if_proven(events);
        let posture = &mut self.posture;
        posture.forget_if_settled();
        if is_newest && is_too_late {
            let is_since = |offer: Offer| offer.position < position;
            posture
                .unsettled
                .take_if(|a| a.taken.is_none() && a.offer.is_some_and(is_since));
        }
    }

    fn sit_if_proven(&mut self, events: &mut VecDeque<Event>) {
        let posture = &mut self.posture;
        let Some(latest) = posture.latest else {
            return;
        };
        let is_waiting = posture.attempt.is_some();
        let Some(attempt) = posture.attempt.as_ref().or(posture.unsettled.as_ref()) else {
            return;
        };
        let Some((parent, seated)) = attempt.proof(latest) else {
            return;
        };
        let is_known = posture.seat.as_ref().is_some_and(|s| s.known_to_program);
        posture.seat = Some(Seat {
            object: attempt.object,
            parent,
            seated,
            told_to_leave: false,
            known_to_program: is_waiting || is_known,
        });
        posture.unsettled = None;
        self.circuit.stop_resending(Purpose::Sit);
        events.extend(posture.attempt.take().map(|a| a.result(Ok(seated))));
    }

    pub(super) fn expect_alert_about(&mut self, words: &'static [&'static str]) {
        self.posture.other_refusal = words;
    }

    pub(super) fn may_refuse_to_sit(&self, alert: &Alert) -> bool {
        self.posture.attempt.is_some() && alert.has_word(&ABOUT_SITTING)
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
        if self.posture.attempt.as_ref().is_some_and(is_new)
            && self.may_refuse_to_sit(alert)
            && !alert.has_word(self.posture.other_refusal)
        {
            let reason = without_addresses(&alert.message, self.circuit_code);
            self.fail_to_sit(SitFailure::Refused(reason), events, now);
        }
    }
}
