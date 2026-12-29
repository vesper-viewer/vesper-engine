// SPDX-License-Identifier: MPL-2.0
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, btree_map::Entry},
    time::Duration,
};
use uuid::Uuid;
use vesper_proto::CoarseLocations;

/// A report can leave someone out by mistake, and reports can be lost. Silence proves nothing.
const GONE_AFTER: Duration = Duration::from_secs(30);
/// The first report in a region may not list everyone yet.
const SETTLING: Duration = Duration::from_secs(10);
/// A list this long may be cut short. OpenSimulator stops here, and an ordinary datagram has room
/// for only two more.
const MAY_BE_CUT: usize = 60;
/// As many as one report can list.
const MOST: usize = u8::MAX as usize;
const HEIGHT_STEP: u16 = 4;

/// Roughly where an avatar is in its region. `Debug` hides it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// Whole meters from the region's western edge.
    pub x: u8,
    /// Whole meters from the region's southern edge.
    pub y: u8,
    /// Meters above the bottom of the region, rounded down to a multiple of four. None if the
    /// region gave no usable height. That is always so from 1,020 meters up and below four.
    pub height: Option<u16>,
}

impl Position {
    /// Second Life reports 255 for every height it cannot express. It once reported zero, and
    /// OpenSimulator still does.
    fn read([x, y, height]: [u8; 3]) -> Self {
        Self {
            x,
            y,
            height: (!matches!(height, 0 | u8::MAX)).then(|| u16::from(height) * HEIGHT_STEP),
        }
    }
}

/// Another avatar in the same region, at any distance. `Debug` hides who and where it is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct NearbyAvatar {
    pub id: Uuid,
    /// The last one that the region reported.
    pub position: Position,
    /// True if this avatar seems to have come after the client's own avatar did. The first 10
    /// seconds of reports did not list it, or it left and came back. Otherwise false, and also
    /// while a recent report may have been cut short.
    pub arrived: bool,
}

/// Who is in the region now. `Debug` hides it.
#[derive(Clone, PartialEq, Eq)]
pub struct Nearby {
    pub region: String,
    /// The avatar's own position. None until the region reports it.
    pub me: Option<Position>,
    /// Everyone else.
    pub others: Vec<NearbyAvatar>,
}

/// Someone came or went. `Debug` hides who and where.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NearbyEvent {
    /// This avatar is in the region. See [`NearbyAvatar::arrived`] for whether it just came.
    Appeared(NearbyAvatar),
    /// The avatar with this ID left. Reports 30 seconds apart did not list it, and none between
    /// them did. It is sooner if the list would otherwise pass 255 others, counting those missing.
    Left(Uuid),
}

impl std::fmt::Debug for Position {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Position([hidden])")
    }
}

impl std::fmt::Debug for NearbyAvatar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NearbyAvatar([hidden])")
    }
}

impl std::fmt::Debug for Nearby {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Nearby([hidden])")
    }
}

impl std::fmt::Debug for NearbyEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Appeared(_) => "Appeared([hidden])",
            Self::Left(_) => "Left([hidden])",
        })
    }
}

struct Other {
    position: Position,
    arrived: bool,
    missing_since: Option<Duration>,
}

/// Everyone in one region, from its reports.
pub(crate) struct Crowd {
    me: Uuid,
    my_position: Option<Position>,
    others: BTreeMap<Uuid, Other>,
    newest_report: Option<i64>,
    heard_at: Duration,
    settled_at: Option<Duration>,
    /// None until the avatar is here to be told.
    news: Option<Vec<NearbyEvent>>,
}

impl Crowd {
    pub fn new(me: Uuid) -> Self {
        Self {
            me,
            my_position: None,
            others: BTreeMap::new(),
            newest_report: None,
            heard_at: Duration::ZERO,
            settled_at: None,
            news: None,
        }
    }

    /// `order` tells which of two reports is newer. The region can report before it has
    /// `admitted` the avatar. Whoever is listed then was there first.
    pub fn hear(&mut self, order: i64, report: &CoarseLocations, admitted: bool, now: Duration) {
        let outdated = self.newest_report.is_some_and(|newest| order <= newest);
        if outdated || report.positions.len() != report.avatars.len() {
            return;
        }
        self.newest_report = Some(order);
        self.heard_at = now;
        let may_be_cut = report.avatars.len() >= MAY_BE_CUT;
        if admitted && (may_be_cut || self.settled_at.is_none()) {
            self.settled_at = Some(now + SETTLING);
        }
        let arrived = self.settled_at.is_some_and(|at| at <= now);
        for other in self.others.values_mut() {
            other.missing_since.get_or_insert(now);
        }
        for (avatar, position) in report.avatars.iter().zip(&report.positions) {
            let id = Uuid::from_bytes(*avatar);
            let position = Position::read(*position);
            if id == self.me {
                self.my_position = Some(position);
            } else if !id.is_nil() {
                self.see(id, position, arrived);
            }
        }
        self.forget_surplus();
    }

    fn see(&mut self, id: Uuid, position: Position, arrived: bool) {
        match self.others.entry(id) {
            Entry::Occupied(mut known) => {
                let known = known.get_mut();
                known.position = position;
                known.missing_since = None;
            }
            Entry::Vacant(new) => {
                new.insert(Other {
                    position,
                    arrived,
                    missing_since: None,
                });
                let news = NearbyAvatar {
                    id,
                    position,
                    arrived,
                };
                if let Some(told) = &mut self.news {
                    told.push(NearbyEvent::Appeared(news));
                }
            }
        }
    }

    fn forget_surplus(&mut self) {
        while self.others.len() > MOST {
            let missing = self.others.iter();
            let longest = missing
                .filter_map(|(id, other)| Some((other.missing_since?, *id)))
                .min();
            let (_, id) = longest.expect("one report lists no more than this");
            self.others.remove(&id);
            self.leave(id);
        }
    }

    /// Call when no report is waiting to be heard.
    pub fn expire(&mut self) {
        let latest = self.heard_at;
        let gone = |_: &Uuid, other: &mut Other| {
            other
                .missing_since
                .is_some_and(|since| since + GONE_AFTER <= latest)
        };
        let gone: Vec<_> = self.others.extract_if(.., gone).collect();
        for (id, _) in gone {
            self.leave(id);
        }
    }

    fn leave(&mut self, id: Uuid) {
        if let Some(news) = &mut self.news {
            news.push(NearbyEvent::Left(id));
        }
    }

    /// Call once the avatar is here. The first news is everyone who is.
    pub fn take_news(&mut self) -> Vec<NearbyEvent> {
        match self.news.replace(Vec::new()) {
            Some(news) => news,
            None => self.everyone().map(NearbyEvent::Appeared).collect(),
        }
    }

    fn everyone(&self) -> impl Iterator<Item = NearbyAvatar> {
        self.others.iter().map(|(id, other)| NearbyAvatar {
            id: *id,
            position: other.position,
            arrived: other.arrived,
        })
    }

    pub fn snapshot(&self, region: String) -> Nearby {
        Nearby {
            region,
            me: self.my_position,
            others: self.everyone().collect(),
        }
    }
}
