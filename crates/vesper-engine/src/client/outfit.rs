// SPDX-License-Identifier: MPL-2.0
#[cfg(test)]
pub(crate) mod tests;

use super::{Client, Event, Message, Owed, SendId, SendKind, Shared, State, lock, lock_owed};
use crate::{
    clock,
    inbox::{
        self,
        outfit::{SavedPiece, Source},
    },
    login,
    outfit::{Step, Task},
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Weak,
    thread,
    time::Duration,
};
use uuid::Uuid;
use vesper_proto::{Alert, CircuitId};

const _: () = assert!(
    log::STATIC_MAX_LEVEL as usize <= log::LevelFilter::Info as usize,
    "debug and trace logging in the HTTP client would expose item names and service addresses"
);

/// For all requests to the inventory together. Second Life gives no number.
const READING: Duration = Duration::from_secs(60);
const MAX_ANSWER: u64 = 2 * 1024 * 1024;

/// A region refuses with an alert that names no piece. These words are a guess at what it says.
const ABOUT_WEARING: [&str; 10] = [
    "attach",
    "attached",
    "attaching",
    "attachment",
    "attachments",
    "wear",
    "wearing",
    "worn",
    "rez",
    "rezzing",
];

/// Why the outfit was not looked at. No [`Event::Outfit`] follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutfitError {
    NotActive,
    /// Another check or repair, or a teleport, has not had its result.
    Busy,
    /// The system has no thread to read the inventory with.
    System,
}

impl std::fmt::Display for OutfitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotActive => "not in a region",
            Self::Busy => "an earlier look at the outfit or a teleport is not settled yet",
            Self::System => "the system could not start a thread to read the inventory",
        })
    }
}

impl std::error::Error for OutfitError {}

pub(super) struct Request {
    id: SendId,
    circuit: CircuitId,
    task: Task,
    look_again: Duration,
}

impl Client {
    /// Compares the saved outfit with what the region shows on the avatar. Exactly one
    /// [`Event::Outfit`] follows, within about two minutes. It changes nothing.
    ///
    /// It reads the names of the top folders of the inventory, the outfit folder and the items
    /// that the folder names. It also asks the region to describe objects that it only mentioned.
    ///
    /// The answer comes at once if the region shows every piece. Otherwise it waits for the
    /// [evidence](crate::Evidence::complete) that a piece is missing. A piece that is not seen
    /// without that evidence is [`Unknown`](crate::PieceState::Unknown).
    ///
    /// A teleport, a logout or the end of the session ends it early. The result is then marked as
    /// interrupted.
    pub fn check_outfit(&self) -> Result<SendId, OutfitError> {
        self.look_at_outfit(false, clock::now())
    }

    /// Like [`check_outfit`](Self::check_outfit), and then asks the region for each piece that is
    /// missing. Exactly one [`Event::Outfit`] follows, with the result for each piece.
    /// [`Piece::asks`](crate::Piece::asks) says how often it was asked for.
    ///
    /// Pieces are asked for one at a time, where they were last worn and next to what is there.
    /// Each gets ten seconds to appear. What is still missing is asked for again after 30 seconds
    /// and once more 90 seconds after that. That includes a piece that came and went again, if it is
    /// not there when the next round begins. It all takes less than 20 minutes. It ends as soon as
    /// nothing is missing, and also when a piece that it did not ask for comes off or the region
    /// leaves open what she wears.
    ///
    /// If a check in this region found something missing less than 20 seconds ago, and nothing on
    /// her changed since, the repair uses that check and asks at once. Otherwise, or if the evidence
    /// is no longer complete or the inventory did not answer for every piece, it reads the inventory
    /// and waits for the evidence again.
    ///
    /// Nothing that she wears is asked for, taken off or replaced, and the saved outfit stays as
    /// it is.
    pub fn wear_missing(&self) -> Result<SendId, OutfitError> {
        self.look_at_outfit(true, clock::now())
    }

    pub(super) fn look_at_outfit(
        &self,
        repairs: bool,
        now: Duration,
    ) -> Result<SendId, OutfitError> {
        let mut state = lock(&self.state);
        let circuit = state.session.circuit().ok_or(OutfitError::NotActive)?;
        if state.outfit.is_some() || state.session.is_teleporting() {
            return Err(OutfitError::Busy);
        }
        let id = state.session.capability_request();
        let id = id.map_err(|_| OutfitError::NotActive)?;
        let link = state.link.as_ref().ok_or(OutfitError::NotActive)?;
        let me = Uuid::from_bytes(link.agent.agent_id);
        let source = state.inbox.outfit_source(me);
        let line = state.line_mut(circuit).ok_or(OutfitError::NotActive)?;
        let check = line.wardrobe.take_check(now).filter(|_| repairs);
        line.wardrobe.ask_again();
        let task = if let Some(check) = check {
            Task::after(check, now)
        } else {
            let mut task = Task::new(repairs, now);
            if let Some(source) = source {
                let shared = std::sync::Arc::downgrade(&self.state);
                thread::Builder::new()
                    .spawn(move || read(&shared, id, &source))
                    .map_err(|_| OutfitError::System)?;
            } else {
                task.saved(None, now);
            }
            task
        };
        state.outfit = Some(Request {
            id,
            circuit,
            task,
            look_again: now,
        });
        lock_owed(&state.owed).outfit = Some((id, crate::Outfit::default()));
        state.tend_outfit(now);
        state.flush_and_wake();
        Ok(id)
    }
}

fn read(shared: &Weak<Shared>, id: SendId, source: &Source) {
    let end = clock::now() + READING;
    let is_wanted = || {
        let shared = shared.upgrade();
        shared.is_some_and(|shared| lock(&shared).is_looking(id))
    };
    let saved = catch_unwind(AssertUnwindSafe(|| {
        let agent = login::agent(source.scheme()).ok()?;
        source.read(|url, request| {
            let left = end.checked_sub(clock::now()).filter(|_| is_wanted())?;
            inbox::post(&agent, url, request, left, MAX_ANSWER).ok()
        })
    }));
    if let Some(shared) = shared.upgrade() {
        lock(&shared).outfit_read(id, saved.ok().flatten());
    }
}

impl Owed {
    pub(super) fn interrupt_outfit(&mut self) {
        if let Some((request, outfit)) = self.outfit.take() {
            let outfit = crate::Outfit {
                interrupted: true,
                ..outfit
            };
            _ = self.events.send(Event::Outfit { request, outfit });
        }
    }
}

impl State {
    fn is_looking(&self, id: SendId) -> bool {
        self.outfit.as_ref().is_some_and(|request| request.id == id)
    }

    fn outfit_read(&mut self, id: SendId, saved: Option<Vec<SavedPiece>>) {
        let now = clock::now();
        if let Some(request) = self.outfit.as_mut().filter(|request| request.id == id) {
            request.task.saved(saved, now);
            request.look_again = now;
            self.tend_outfit(now);
            self.flush_and_wake();
        }
    }

    #[cfg(feature = "region-events")]
    pub(super) fn interrupt_outfit(&mut self) {
        self.outfit = None;
        lock_owed(&self.owed).interrupt_outfit();
    }

    /// Tells the session before each packet whether an alert could be about a piece.
    pub(super) fn expect_refusal(&mut self, circuit: CircuitId) {
        let mut request = self.outfit.iter();
        let has_asked = request.any(|r| r.circuit == circuit && r.task.has_asked());
        let words: &[&str] = if has_asked { &ABOUT_WEARING } else { &[] };
        self.session.expect_alert_about(circuit, words);
    }

    pub(super) fn refused_to_attach(&mut self, circuit: CircuitId, alert: &Alert) {
        if let Some(request) = &mut self.outfit
            && request.circuit == circuit
            && request.task.is_asking()
            && let Some(reason) = self.session.alert_about(alert, &ABOUT_WEARING)
        {
            request.task.refused(reason);
            request.look_again = Duration::ZERO;
        }
    }

    /// Takes the next steps and says when to look again.
    pub(super) fn tend_outfit(&mut self, now: Duration) -> Option<Duration> {
        let circuit = self.outfit.as_ref()?.circuit;
        loop {
            let link = self.link.as_mut()?;
            let agent = link.agent;
            let mut lines = link.lines.iter_mut();
            let line = lines.find(|line| line.circuit == circuit)?;
            let request = self.outfit.as_mut()?;
            if !line.wardrobe.take_news() && now < request.look_again {
                return Some(request.look_again);
            }
            let step = request.task.step(&mut line.wardrobe, now);
            let outfit = request.task.outfit(&line.wardrobe);
            let message = match step {
                Step::Describe(objects) => Message::RequestMultipleObjects { agent, objects },
                Step::Wear(wear) => Message::RezSingleAttachmentFromInv { agent, wear },
                Step::Wait(until) => {
                    request.look_again = until;
                    lock_owed(&self.owed).outfit = Some((request.id, outfit));
                    return Some(until);
                }
                Step::Done => {
                    let request = self.outfit.take()?.id;
                    lock_owed(&self.owed).outfit = None;
                    _ = self.events.send(Event::Outfit { request, outfit });
                    return None;
                }
            };
            request.look_again = Duration::ZERO;
            // A resent request could arrive after the region has shown the piece.
            if let Ok(id) = self.session.send_once_in(circuit, message, now) {
                lock_owed(&self.owed).sends.accepted(id, SendKind::Silent);
            }
            self.transmit();
        }
    }
}
