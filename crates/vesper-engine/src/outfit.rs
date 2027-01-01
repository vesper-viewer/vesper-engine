// SPDX-License-Identifier: MPL-2.0
mod task;
#[cfg(test)]
pub(crate) mod tests;
mod wardrobe;

pub(crate) use task::{Step, Task};
pub(crate) use wardrobe::{Check, Wardrobe};

use std::time::Duration;
use uuid::Uuid;

/// The attachments in the saved outfit, next to what the region shows on the avatar. Body shape,
/// skin and clothing layers are not attachments and are left out.
///
/// `Debug` and `Display` hide names, IDs and the region's words, so both are fit for a log.
/// `Display` has a line of counts, a line for each piece by its place in the list, the sorted times
/// from [`Worn::after`] and the evidence.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outfit {
    /// One entry for each attachment in the saved outfit, in the inventory's order. None if the
    /// inventory did not give it, or not in time.
    pub pieces: Option<Vec<Piece>>,
    /// Everything that the region shows on her, saved or not.
    pub worn: Vec<Worn>,
    pub evidence: Evidence,
    /// True if a teleport, a logout or the end of the session came first. Each piece then has the
    /// last state that was known.
    pub interrupted: bool,
}

/// One attachment in the saved outfit. `Debug` hides which one.
#[derive(Clone, PartialEq, Eq)]
pub struct Piece {
    /// The inventory item. A link in the saved outfit has been followed.
    pub item: Uuid,
    /// The inventory's name for it. The name of the link if the item itself was not found.
    pub name: String,
    pub state: PieceState,
    /// How often [`Client::wear_missing`](crate::Client::wear_missing) asked the region for it.
    pub asks: u8,
}

/// `Debug` hides the region's words, because they can name the piece.
#[derive(Clone, PartialEq, Eq)]
pub enum PieceState {
    /// The region reported an object that came from this item and is attached to her.
    Worn {
        /// Where on the body, by Second Life's number.
        point: u8,
    },
    /// The region has shown what she wears, and this was not part of it. See
    /// [`Evidence::complete`].
    Missing,
    /// It was asked for. The region said this in reply, or at least at that time. Anything that
    /// could be an address, a code or an ID reads `[hidden]`.
    Refused(String),
    /// It was asked for, and the region neither showed it on her nor said anything about it.
    NoAnswer,
    /// She wore it when the repair began or during it, and then no longer. If the repair had not
    /// asked for it, it stopped. Otherwise it went on, and asked again if a round was left.
    CameOff,
    /// The saved outfit names it, and the inventory no longer has it.
    Gone,
    /// Not seen on her, but the evidence is too thin to call it missing.
    Unknown,
}

/// Something that the region shows on the avatar. `Debug` hides the item.
#[derive(Clone, PartialEq, Eq)]
pub struct Worn {
    /// The inventory item. None if the region did not say. For something that a script attached
    /// for a while, this can be an ID that no inventory has.
    pub item: Option<Uuid>,
    /// Where on the body, by Second Life's number.
    pub point: u8,
    /// How long after the region first reported her it first showed this on her. Zero if it came
    /// before her or with her.
    ///
    /// A repeated report changes nothing. If this came off and went back on, the time is from when
    /// it came back. In the next region, or if the region removes her and reports her again, all
    /// times start again from its first report of her there.
    pub after: Duration,
}

/// What the region has said, to judge an [`Outfit`] by. All of it is counts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Evidence {
    /// True if it was enough to call a piece missing. That takes all of this:
    ///
    /// - The region reported her at least 10 seconds ago, and at least one attachment on her. While
    ///   [`listed`](Self::listed) is higher than [`listed_and_worn`](Self::listed_and_worn), it
    ///   takes 60 seconds.
    /// - Nothing on her changed for 5 seconds, which also passed since the inventory answered.
    /// - Each attachment on her names its item.
    /// - No report was unreadable or too much to keep, and the region has not removed her.
    /// - Nothing of hers waits in [`undescribed`](Self::undescribed).
    pub complete: bool,
    /// Whether the region has reported her at all.
    pub avatar_reported: bool,
    /// Objects that the region mentioned and did not describe, even when asked. One of them could
    /// be on her.
    pub undescribed: usize,
    /// True if a report was unreadable, if there was too much to keep, or if the region removed her
    /// after it had described her. It stays true until she arrives in a region again.
    pub lost_track: bool,
    /// How many attachments the region lists in its latest summary of her looks. Second Life's
    /// documentation does not say how it makes this list. OpenSimulator sends none.
    pub listed: Option<usize>,
    /// How many of those the region also shows on her.
    pub listed_and_worn: usize,
}

impl std::fmt::Display for Outfit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.interrupted {
            writeln!(f, "Interrupted. This was known until then.")?;
        }
        match &self.pieces {
            None => writeln!(f, "The saved outfit could not be read.")?,
            Some(pieces) => {
                let count = |wanted: fn(&PieceState) -> bool| {
                    pieces.iter().filter(|piece| wanted(&piece.state)).count()
                };
                writeln!(
                    f,
                    "Saved attachments: {}. Worn: {}. Missing: {}. Gone: {}. Unknown: {}. \
                     Refused: {}. No answer: {}. Came off: {}.",
                    pieces.len(),
                    count(|state| matches!(state, PieceState::Worn { .. })),
                    count(|state| *state == PieceState::Missing),
                    count(|state| *state == PieceState::Gone),
                    count(|state| *state == PieceState::Unknown),
                    count(|state| matches!(state, PieceState::Refused(_))),
                    count(|state| *state == PieceState::NoAnswer),
                    count(|state| *state == PieceState::CameOff),
                )?;
                for (index, piece) in pieces.iter().enumerate() {
                    writeln!(f, "{}: {:?}, asked {}", index + 1, piece.state, piece.asks)?;
                }
            }
        }
        let saved = |worn: &&Worn| {
            let mut pieces = self.pieces.iter().flatten();
            pieces.any(|piece| Some(piece.item) == worn.item)
        };
        writeln!(
            f,
            "Shown on her: {}. In the saved outfit: {}. Without an item: {}.",
            self.worn.len(),
            self.worn.iter().filter(saved).count(),
            self.worn.iter().filter(|worn| worn.item.is_none()).count(),
        )?;
        let mut times: Vec<Duration> = self.worn.iter().map(|worn| worn.after).collect();
        times.sort_unstable();
        if !times.is_empty() {
            let times = times
                .iter()
                .map(|time| format!("{:.1}", time.as_secs_f64()));
            let times: Vec<String> = times.collect();
            writeln!(f, "Shown after: {} s.", times.join(", "))?;
        }
        write!(f, "{:?}", self.evidence)
    }
}

impl std::fmt::Debug for Piece {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut piece = f.debug_struct("Piece");
        piece.field("state", &self.state).field("asks", &self.asks);
        piece.finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PieceState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Worn { point } => return write!(f, "Worn {{ point: {point} }}"),
            Self::Missing => "Missing",
            Self::Refused(_) => "Refused([hidden])",
            Self::NoAnswer => "NoAnswer",
            Self::CameOff => "CameOff",
            Self::Gone => "Gone",
            Self::Unknown => "Unknown",
        })
    }
}

impl std::fmt::Debug for Worn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut worn = f.debug_struct("Worn");
        worn.field("point", &self.point).field("after", &self.after);
        worn.finish_non_exhaustive()
    }
}
