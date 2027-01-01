// SPDX-License-Identifier: MPL-2.0
use super::{Check, Outfit, Piece, PieceState, Wardrobe};
use crate::inbox::outfit::{Found, SavedPiece};
use std::time::Duration;
use vesper_proto::WearItem;

const GIVE_UP: Duration = Duration::from_secs(120);
/// OpenSimulator shows an attachment well within a second. For Second Life this is a guess.
const ANSWER: Duration = Duration::from_secs(10);
/// After each round over the missing pieces. The last one is for late answers.
const PAUSES: [Duration; 3] = [
    Duration::from_secs(30),
    Duration::from_secs(90),
    Duration::from_secs(20),
];
const LONGEST_REPAIR: Duration = Duration::from_secs(15 * 60);

/// One check of the outfit, with the repair if it is wanted.
pub(crate) struct Task {
    repairs: bool,
    started: Duration,
    answered: Option<Duration>,
    pieces: Option<Vec<Tried>>,
    complete: bool,
    phase: Phase,
}

struct Tried {
    saved: SavedPiece,
    asks: u8,
    refusal: Option<String>,
    is_on: bool,
    was_on: bool,
}

#[derive(Clone, Copy)]
enum Phase {
    Looking,
    Asking {
        round: usize,
        piece: usize,
        until: Duration,
    },
    Pausing {
        round: usize,
        until: Duration,
    },
}

pub(crate) enum Step {
    Describe(Vec<u32>),
    Wear(WearItem),
    Wait(Duration),
    Done,
}

impl Tried {
    fn can_be_asked_for(&self) -> bool {
        !self.is_on && matches!(self.saved.found, Found::Item(_))
    }

    fn absent(&self, complete: bool) -> PieceState {
        match (&self.saved.found, &self.refusal) {
            (Found::Gone, _) => PieceState::Gone,
            _ if self.was_on => PieceState::CameOff,
            (_, Some(reason)) => PieceState::Refused(reason.clone()),
            _ if self.asks > 0 => PieceState::NoAnswer,
            (Found::Item(_), _) if complete => PieceState::Missing,
            _ => PieceState::Unknown,
        }
    }
}

impl Task {
    pub fn new(repairs: bool, now: Duration) -> Self {
        Self {
            repairs,
            started: now,
            answered: None,
            pieces: None,
            complete: false,
            phase: Phase::Looking,
        }
    }

    /// A repair of what this check found missing.
    pub fn after(check: Check, now: Duration) -> Self {
        let mut task = Self::new(true, now);
        task.saved(Some(check.saved), check.answered);
        task
    }

    /// What the inventory says the saved outfit is.
    pub fn saved(&mut self, saved: Option<Vec<SavedPiece>>, now: Duration) {
        self.answered = Some(now);
        self.pieces = saved.map(|saved| {
            let pieces = saved.into_iter().map(|saved| Tried {
                saved,
                asks: 0,
                refusal: None,
                is_on: false,
                was_on: false,
            });
            pieces.collect()
        });
    }

    pub fn is_asking(&self) -> bool {
        matches!(self.phase, Phase::Asking { .. })
    }

    /// Whether an alert could be about a piece, also a late one.
    pub fn has_asked(&self) -> bool {
        !matches!(self.phase, Phase::Looking)
    }

    /// The region refused something while a piece was asked for.
    pub fn refused(&mut self, reason: String) {
        if let Phase::Asking { piece, until, .. } = &mut self.phase
            && let Some(piece) = self.pieces.iter_mut().flatten().nth(*piece)
        {
            piece.refusal = Some(reason);
            *until = Duration::ZERO;
        }
    }

    pub fn step(&mut self, wardrobe: &mut Wardrobe, now: Duration) -> Step {
        let (round, first) = match self.phase {
            Phase::Looking => match self.look(wardrobe, now) {
                Some(step) => return step,
                None => (0, 0),
            },
            Phase::Asking {
                round,
                piece,
                until,
            } => {
                if self.is_settled(wardrobe, now) {
                    return Step::Done;
                }
                let asked = self.pieces.iter().flatten().nth(piece);
                if until > now && asked.is_some_and(|piece| !piece.is_on) {
                    return wardrobe.wait(until, now);
                }
                (round, piece + 1)
            }
            Phase::Pausing { round, until } => {
                if self.is_settled(wardrobe, now) {
                    return Step::Done;
                }
                if until > now {
                    return wardrobe.wait(until, now);
                }
                if round + 1 == PAUSES.len() {
                    return Step::Done;
                }
                (round + 1, 0)
            }
        };
        self.ask(round, first, wardrobe, now)
    }

    /// None once there is something to ask for.
    fn look(&mut self, wardrobe: &mut Wardrobe, now: Duration) -> Option<Step> {
        let give_up = self.started + GIVE_UP;
        let mut look_again = give_up;
        if let Some(answered) = self.answered {
            let worn = wardrobe.items();
            let mut pieces = self.pieces.iter().flatten();
            let all_worn = self.pieces.is_some()
                && pieces.all(|piece| {
                    worn.contains_key(&piece.saved.item) || matches!(piece.saved.found, Found::Gone)
                });
            if all_worn {
                self.complete = wardrobe.is_complete(answered, now).is_ok();
                return Some(Step::Done);
            }
            match wardrobe.is_complete(answered, now) {
                Ok(()) => {
                    self.complete = true;
                    let Some(pieces) = &self.pieces else {
                        return Some(Step::Done);
                    };
                    if !self.repairs {
                        let saved: Vec<_> = pieces.iter().map(|p| p.saved.clone()).collect();
                        // The inventory can still answer for the others when it is read again.
                        if saved.iter().all(|p| !matches!(p.found, Found::Unanswered)) {
                            wardrobe.keep_check(Check {
                                saved,
                                answered,
                                ended: now,
                            });
                        }
                        return Some(Step::Done);
                    }
                    self.note_worn(wardrobe);
                    return None;
                }
                Err(due) => look_again = due.map_or(give_up, |due| due.min(give_up)),
            }
        }
        if now >= give_up {
            return Some(Step::Done);
        }
        Some(wardrobe.wait(look_again, now))
    }

    /// Asks for one piece at a time, so that an alert has at most one piece to be about. Asks for
    /// nothing while a missing piece could be on her after all.
    fn ask(&mut self, round: usize, first: usize, wardrobe: &mut Wardrobe, now: Duration) -> Step {
        if !self.is_something_missing() || self.is_too_late(now) {
            return Step::Done;
        }
        if let Some(until) = wardrobe.describing_until(now) {
            return wardrobe.wait(until, now);
        }
        if !wardrobe.is_certain() {
            return Step::Done;
        }
        let pieces = self.pieces.iter_mut().flatten().enumerate();
        let mut missing = pieces.filter(|(_, piece)| piece.can_be_asked_for());
        if let Some((index, piece)) = missing.find(|(index, _)| *index >= first)
            && let Found::Item(wear) = &piece.saved.found
        {
            piece.asks += 1;
            self.phase = Phase::Asking {
                round,
                piece: index,
                until: now + ANSWER,
            };
            return Step::Wear(wear.clone());
        }
        let until = now + PAUSES[round];
        self.phase = Phase::Pausing { round, until };
        wardrobe.wait(until, now)
    }

    /// Whether the repair ends, because nothing is missing, something that it did not ask for came
    /// off or it took too long.
    fn is_settled(&mut self, wardrobe: &Wardrobe, now: Duration) -> bool {
        let came_off = self.note_worn(wardrobe);
        came_off || !self.is_something_missing() || self.is_too_late(now)
    }

    fn is_too_late(&self, now: Duration) -> bool {
        now >= self.started + GIVE_UP + LONGEST_REPAIR
    }

    fn is_something_missing(&self) -> bool {
        let mut pieces = self.pieces.iter().flatten();
        pieces.any(Tried::can_be_asked_for)
    }

    /// Whether something came off that the repair did not ask for. The region itself can take off a
    /// piece that was asked for, when it puts back one of its own at the same point.
    fn note_worn(&mut self, wardrobe: &Wardrobe) -> bool {
        let worn = wardrobe.items();
        let mut came_off = false;
        for piece in self.pieces.iter_mut().flatten() {
            piece.is_on = worn.contains_key(&piece.saved.item);
            piece.was_on |= piece.is_on;
            came_off |= piece.was_on && !piece.is_on && piece.asks == 0;
        }
        came_off
    }

    pub fn outfit(&self, wardrobe: &Wardrobe) -> Outfit {
        let worn = wardrobe.items();
        let complete = self.complete && wardrobe.is_certain();
        let pieces = self.pieces.as_ref().map(|pieces| {
            let pieces = pieces.iter().map(|piece| Piece {
                item: piece.saved.item,
                name: piece.saved.name.clone(),
                state: match worn.get(&piece.saved.item) {
                    Some(&point) => PieceState::Worn { point },
                    None => piece.absent(complete),
                },
                asks: piece.asks,
            });
            pieces.collect()
        });
        Outfit {
            pieces,
            worn: wardrobe.worn(),
            evidence: wardrobe.evidence(complete),
            interrupted: false,
        }
    }
}
