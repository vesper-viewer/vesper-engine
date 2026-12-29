// SPDX-License-Identifier: MPL-2.0
#[cfg(test)]
pub(crate) mod tests;

use super::{
    Client, Event, Link, MAX_TEXT, Owed, SendError, SendKind, Shared, State, lock, lock_owed,
};
use crate::{
    ConferenceEvent, ConferenceNews, JoinError, Person, SendId, clock,
    conference::{self, Address, Answer, Attempt, NotInvited, Request},
    events::{RegionEvent, Source},
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Weak,
    thread,
    time::Duration,
};
use uuid::Uuid;
use vesper_proto::{InstantMessage, Message, Session, SessionError};

pub(super) const SAY: u8 = 17;
const LEAVE: u8 = 18;

/// Why nothing was asked of a conference. Nothing follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConferenceError {
    /// Joining and sending work only between [`Event::Active`] and logout, and not while a
    /// teleport moves the avatar between regions.
    NotActive,
    /// The avatar has no open invitation with this ID.
    NotInvited,
    /// The avatar is not in this conference.
    NotJoined,
    /// The text takes more than 1023 bytes as UTF-8.
    TooLong,
    /// The text contains a zero character.
    InvalidText,
}

impl std::fmt::Display for ConferenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotActive => SendError::NotActive.fmt(f),
            Self::NotInvited => f.write_str("not invited to this conference"),
            Self::NotJoined => f.write_str("not in this conference"),
            Self::TooLong => SendError::TooLong.fmt(f),
            Self::InvalidText => SendError::InvalidText.fmt(f),
        }
    }
}

impl std::error::Error for ConferenceError {}

impl From<SendError> for ConferenceError {
    fn from(error: SendError) -> Self {
        match error {
            SendError::NotActive | SendError::LeftRegion => Self::NotActive,
            SendError::TooLong => Self::TooLong,
            SendError::InvalidText => Self::InvalidText,
        }
    }
}

impl From<NotInvited> for ConferenceError {
    fn from(_: NotInvited) -> Self {
        Self::NotInvited
    }
}

impl Client {
    /// Joins the conference of an [`Invited`](ConferenceNews::Invited). Exactly one
    /// [`Joined`](ConferenceNews::Joined) follows, in about a minute at most. Lines spoken
    /// meanwhile follow it. Nothing happens if the avatar is already there or on its way.
    pub fn accept_conference(&self, conference: Uuid) -> Result<(), ConferenceError> {
        let mut state = lock(&self.state);
        if state.session.capability_request().is_err() {
            return Err(ConferenceError::NotActive);
        }
        let known = state.conferences.as_mut();
        let answer = known.ok_or(NotInvited)?.accept(conference)?;
        let Some(attempt) = answer else {
            return Ok(());
        };
        lock_owed(&state.owed).joining.insert(conference);
        let source = state.inbox.event_source();
        let shared = std::sync::Arc::downgrade(&self.state);
        let started = source.and_then(|source| {
            let attempt = attempt.clone();
            let join = move || join(&shared, &source, conference, &attempt);
            thread::Builder::new().spawn(join).ok()
        });
        if started.is_none() {
            state.answer_conference(conference, &attempt, Answer::Unavailable);
        }
        Ok(())
    }

    /// Sends text once. Exactly one [`Event::Acknowledged`] or [`Event::Unconfirmed`] with this ID
    /// follows, even if the conference ends or the avatar leaves first. An acknowledgement says
    /// only that the region received the text, not that the conference passed it on.
    pub fn send_to_conference(
        &self,
        conference: Uuid,
        text: &str,
    ) -> Result<SendId, ConferenceError> {
        if text.len() > MAX_TEXT {
            return Err(ConferenceError::TooLong);
        }
        let mut state = lock(&self.state);
        let link = state.link.as_ref().ok_or(ConferenceError::NotActive)?;
        let known = state.conferences.as_ref();
        let joined = known.and_then(|known| known.joined(conference));
        let address = joined.ok_or(ConferenceError::NotJoined)?;
        let message = message(&state.session, link, address, SAY, text);
        let id = state.send(message, SendKind::Message)?;
        state.flush_and_wake();
        Ok(id)
    }

    /// Leaves a conference or declines an invitation. It takes effect at once and has no outcome
    /// event, except that an [`accept_conference`](Self::accept_conference) under way is
    /// [`Closed`](JoinError::Closed). Sends under way still get their results. The grid can
    /// invite the avatar again.
    pub fn leave_conference(&self, conference: Uuid) -> Result<(), ConferenceError> {
        let mut state = lock(&self.state);
        let known = state.conferences.as_mut();
        if !known.is_some_and(|known| known.leave(conference)) {
            return Err(ConferenceError::NotJoined);
        }
        state.flush_and_wake();
        Ok(())
    }
}

fn join(shared: &Weak<Shared>, source: &Source, conference: Uuid, attempt: &Attempt) {
    let wanted = || {
        shared.upgrade().is_some_and(|shared| {
            let state = lock(&shared);
            let known = state.conferences.as_ref();
            known.is_some_and(|known| known.is_joining(conference, attempt))
        })
    };
    let request = conference::accept_request(conference);
    let answer = catch_unwind(AssertUnwindSafe(|| {
        let answer = source.ask(conference::CAPABILITY, &request, wanted)?;
        let members = conference::members(&answer);
        Some(Answer::Admitted { members })
    }));
    let answer = answer.ok().flatten().unwrap_or(Answer::Unavailable);
    if let Some(shared) = shared.upgrade() {
        lock(&shared).answer_conference(conference, attempt, answer);
    }
}

impl Owed {
    pub(super) fn stop_joining(&mut self) {
        for conference in std::mem::take(&mut self.joining) {
            let news = ConferenceNews::Joined(Err(JoinError::Closed));
            _ = self
                .events
                .send(Event::Conference(ConferenceEvent { conference, news }));
        }
    }
}

impl State {
    /// The caller sends requests after the whole batch, because nothing in it can answer them.
    pub(super) fn conference_event(&mut self, event: &RegionEvent<'_>) {
        if let Some(conferences) = &mut self.conferences {
            conferences.handle(event.name, event.body, clock::now());
            self.report_conferences();
        }
    }

    pub(super) fn conference_line(&mut self, im: InstantMessage) {
        if let Some(conferences) = &mut self.conferences {
            let from = Person {
                id: Uuid::from_bytes(im.agent.agent_id),
                name: im.from_agent_name,
            };
            conferences.heard(Uuid::from_bytes(im.id), from, im.message, clock::now());
            self.report_conferences();
        }
    }

    fn answer_conference(&mut self, conference: Uuid, attempt: &Attempt, answer: Answer) {
        if let Some(conferences) = &mut self.conferences {
            conferences.answered(conference, attempt, answer, clock::now());
            self.flush_and_wake();
        }
    }

    pub(super) fn expire_conferences(&mut self, now: Duration) -> Option<Duration> {
        self.conferences.as_mut()?.expire(now);
        self.report_conferences();
        self.conferences.as_ref()?.deadline()
    }

    fn report_conferences(&mut self) {
        let Some(conferences) = &mut self.conferences else {
            return;
        };
        for event in conferences.news.drain(..) {
            if matches!(event.news, ConferenceNews::Joined(_)) {
                lock_owed(&self.owed).joining.remove(&event.conference);
            }
            _ = self.events.send(Event::Conference(event));
        }
    }

    /// The requests change nothing when repeated, so they are sent until acknowledged.
    pub(super) fn tend_conferences(&mut self) {
        self.report_conferences();
        while let Some(link) = &self.link
            && let Some(conferences) = &mut self.conferences
            && let Some(request) = conferences.next_request()
        {
            let message = match request {
                Request::GroupList => Message::AgentDataUpdateRequest(link.agent),
                Request::Leave(address) => message(&self.session, link, address, LEAVE, ""),
            };
            if self.session.send(message, clock::now()) == Err(SessionError::NotActive) {
                break;
            }
            conferences.sent(request);
        }
        self.transmit();
    }

    /// The grid can keep an avatar in a conference after it logs out.
    pub(super) fn leave_conferences(&mut self) {
        if let Some(conferences) = &mut self.conferences {
            conferences.leave_all();
        }
        self.tend_conferences();
        self.conferences = None;
    }
}

fn message(session: &Session, link: &Link, to: Address, dialog: u8, text: &str) -> Message {
    Message::ImprovedInstantMessage(InstantMessage {
        region_id: session.region_id().unwrap_or_default(),
        binary_bucket: vec![0],
        ..link.instant_message(to.inviter, to.conference, dialog, text)
    })
}
