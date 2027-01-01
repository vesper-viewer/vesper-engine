// SPDX-License-Identifier: MPL-2.0
use super::{Evidence, Step, Worn};
use crate::inbox::outfit::SavedPiece;
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    time::Duration,
};
use uuid::Uuid;
use vesper_proto::{ItemId, ObjectId, ObjectReport, SceneObject};

/// Regions report attachments one by one after her. At two sign-ins on Second Life the last one
/// came 4 seconds after her and the longest gap was 2 seconds. Both waits are 2.5 times that.
const ARRIVING: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_secs(5);
/// Instead of [`ARRIVING`] while the region lists more on her than it has shown.
const ARRIVING_LISTED: Duration = Duration::from_secs(60);
/// How long a repair can go on from a check.
const CHECK_LASTS: Duration = Duration::from_secs(20);

/// Second Life allows 38.
const MOST_WORN: usize = 256;
const MOST_CANDIDATES: usize = 1024;
const MOST_ANNOUNCED: usize = 4096;
const MOST_EXCLUDED: usize = 4096;

/// As many as one message can name.
const DESCRIBE_AT_ONCE: usize = u8::MAX as usize;
const BETWEEN_REQUESTS: Duration = Duration::from_secs(1);
const DESCRIBE_TIMEOUT: Duration = Duration::from_secs(10);
const DESCRIBE_ASKS: u8 = 2;

/// What one region shows on the avatar. It keeps her own attachments only. Objects have to wait
/// for judgment while the region has not reported her or has not described them.
pub(crate) struct Wardrobe {
    me: ObjectId,
    avatar: Option<Avatar>,
    worn: BTreeMap<u32, Attached>,
    candidates: BTreeMap<u32, Attached>,
    announced: BTreeMap<u32, Announced>,
    /// The latest objects that were not on her, or were removed, and when. An older report that
    /// says otherwise can still arrive.
    excluded: BTreeMap<u32, i64>,
    /// The latest position that `excluded` had no room for.
    forgotten: Option<i64>,
    changed: Duration,
    next_request: Duration,
    lost_track: bool,
    listed: Option<Vec<ObjectId>>,
    check: Option<Check>,
    /// News since the last [`take_news`](Self::take_news).
    news: bool,
}

/// A check that found something missing here, for a repair that follows at once.
pub(crate) struct Check {
    pub saved: Vec<SavedPiece>,
    pub answered: Duration,
    pub ended: Duration,
}

struct Avatar {
    number: u32,
    first: i64,
    position: i64,
    since: Duration,
}

struct Attached {
    position: i64,
    /// When the region first showed this object on her.
    shown: Duration,
    parent: u32,
    id: ObjectId,
    item: Option<ItemId>,
    point: u8,
}

struct Announced {
    position: i64,
    yours: bool,
    asks: u8,
    ask_again: Duration,
}

impl Announced {
    fn may_answer(&self, now: Duration) -> bool {
        self.asks < DESCRIBE_ASKS || self.ask_again > now
    }
}

fn remove_older<T>(map: &mut BTreeMap<u32, T>, number: u32, is_older: impl Fn(&T) -> bool) -> bool {
    map.get(&number).is_some_and(is_older) && map.remove(&number).is_some()
}

impl Wardrobe {
    pub fn new(me: Uuid) -> Self {
        Self {
            me: ObjectId(me.into_bytes()),
            avatar: None,
            worn: BTreeMap::new(),
            candidates: BTreeMap::new(),
            announced: BTreeMap::new(),
            excluded: BTreeMap::new(),
            forgotten: None,
            changed: Duration::ZERO,
            next_request: Duration::ZERO,
            lost_track: false,
            listed: None,
            check: None,
            news: false,
        }
    }

    pub fn take_news(&mut self) -> bool {
        std::mem::take(&mut self.news)
    }

    pub fn hear(&mut self, position: i64, report: ObjectReport, now: Duration) {
        match report {
            ObjectReport::Described(objects) => {
                for object in objects {
                    self.described(&object, position, now);
                }
            }
            ObjectReport::Announced(objects) => {
                for object in objects {
                    self.announced(object.number, object.yours, position);
                }
            }
            ObjectReport::Removed(numbers) => {
                for number in numbers {
                    self.removed(number, position, now);
                }
            }
            ObjectReport::Unreadable => self.lose_track(),
        }
    }

    pub fn listed(&mut self, avatar: ObjectId, attachments: Option<Vec<ObjectId>>) {
        if avatar == self.me && attachments.is_some() {
            self.listed = attachments;
            self.news = true;
        }
    }

    fn lose_track(&mut self) {
        self.lost_track = true;
        self.news = true;
    }

    fn is_excluded(&self, number: u32, position: i64) -> bool {
        let last = self.excluded.get(&number);
        last.is_some_and(|last| *last > position)
    }

    fn described(&mut self, object: &SceneObject, position: i64, now: Duration) {
        let number = object.number;
        if self.is_excluded(number, position) {
            if object.id == self.me {
                // The region has removed her since.
                self.lose_track();
            }
            return;
        }
        if self.forgotten >= Some(position) && !self.excluded.contains_key(&number) {
            let her = self.avatar.as_ref();
            let yours = her.is_none_or(|her| object.parent == her.number);
            return self.announced(number, yours, position);
        }
        if remove_older(&mut self.announced, number, |held| {
            held.position <= position
        }) {
            self.news = true;
        }
        if object.id == self.me {
            self.met_her(number, position, now);
            return;
        }
        let attached = Attached {
            position,
            shown: now,
            parent: object.parent,
            id: object.id,
            item: object.item,
            point: object.state.rotate_left(4),
        };
        match &self.avatar {
            Some(her) if object.parent == her.number => self.put_on(number, attached, now),
            Some(_) => {
                self.exclude(number, position);
                self.take_off(number, position, now);
            }
            None if object.parent != 0 && (object.item.is_some() || object.state != 0) => {
                self.consider(number, attached);
            }
            None => {
                self.exclude(number, position);
                remove_older(&mut self.candidates, number, |held| {
                    held.position <= position
                });
            }
        }
    }

    fn met_her(&mut self, number: u32, position: i64, now: Duration) {
        if let Some(her) = &mut self.avatar {
            her.first = her.first.min(position);
            let is_older = her.position > position;
            her.position = her.position.max(position);
            if her.number == number {
                return;
            }
            // What was put on one of the numbers until now has been overlooked.
            self.lose_track();
            if is_older {
                return;
            }
            self.worn.clear();
        }
        self.avatar = Some(Avatar {
            number,
            first: position,
            position,
            since: now,
        });
        self.changed = now;
        self.news = true;
        for (held, attached) in std::mem::take(&mut self.candidates) {
            if attached.parent == number {
                self.put_on(held, attached, now);
            } else {
                self.exclude(held, attached.position);
            }
        }
    }

    fn put_on(&mut self, number: u32, mut attached: Attached, now: Duration) {
        if self.is_excluded(attached.parent, attached.position) {
            // It was on something that the region has removed since.
            return;
        }
        let full = self.worn.len() >= MOST_WORN;
        match self.worn.entry(number) {
            Entry::Occupied(mut worn) => {
                let old = worn.get();
                if old.position > attached.position {
                    return;
                }
                let same =
                    (old.id, old.item, old.point) == (attached.id, attached.item, attached.point);
                if old.id == attached.id {
                    attached.shown = old.shown;
                }
                worn.insert(attached);
                if same {
                    return;
                }
            }
            Entry::Vacant(_) if full => return self.lose_track(),
            Entry::Vacant(free) => {
                free.insert(attached);
            }
        }
        self.changed = now;
        self.news = true;
    }

    fn take_off(&mut self, number: u32, position: i64, now: Duration) {
        if remove_older(&mut self.worn, number, |worn| worn.position <= position) {
            self.changed = now;
            self.news = true;
        }
    }

    fn consider(&mut self, number: u32, attached: Attached) {
        let full = self.candidates.len() >= MOST_CANDIDATES;
        match self.candidates.entry(number) {
            Entry::Occupied(mut held) if held.get().position <= attached.position => {
                held.insert(attached);
            }
            Entry::Occupied(_) => {}
            Entry::Vacant(_) if full => self.lose_track(),
            Entry::Vacant(free) => {
                free.insert(attached);
            }
        }
    }

    fn announced(&mut self, number: u32, yours: bool, position: i64) {
        let known = self.worn.get(&number).or(self.candidates.get(&number));
        if self.is_excluded(number, position)
            || known.is_some_and(|known| known.position > position)
        {
            return;
        }
        let full = self.announced.len() >= MOST_ANNOUNCED;
        match self.announced.entry(number) {
            Entry::Occupied(mut held) => {
                let held = held.get_mut();
                held.position = held.position.max(position);
                held.yours |= yours;
            }
            Entry::Vacant(_) if full => self.lose_track(),
            Entry::Vacant(free) => {
                free.insert(Announced {
                    position,
                    yours,
                    asks: 0,
                    ask_again: Duration::ZERO,
                });
                self.news = true;
            }
        }
    }

    fn exclude(&mut self, number: u32, position: i64) {
        let last = self.excluded.entry(number).or_insert(position);
        *last = position.max(*last);
        if self.excluded.len() > 2 * MOST_EXCLUDED {
            let mut positions: Vec<i64> = self.excluded.values().copied().collect();
            positions.sort_unstable();
            let forgotten = positions[MOST_EXCLUDED];
            self.excluded.retain(|_, last| *last > forgotten);
            self.forgotten = self.forgotten.max(Some(forgotten));
        }
    }

    fn removed(&mut self, number: u32, position: i64, now: Duration) {
        self.exclude(number, position);
        if remove_older(&mut self.announced, number, |held| {
            held.position <= position
        }) {
            self.news = true;
        }
        remove_older(&mut self.candidates, number, |held| {
            held.position <= position
        });
        self.take_off(number, position, now);
        let Some(her) = self.avatar.as_ref().filter(|her| her.number == number) else {
            return;
        };
        if her.first < position {
            self.avatar = None;
            self.worn.clear();
            self.lose_track();
        } else {
            self.worn.retain(|_, worn| worn.position >= position);
            self.changed = now;
            self.news = true;
        }
    }

    /// Lets the region be asked again about objects that it never described.
    pub fn ask_again(&mut self) {
        for announced in self.announced.values_mut() {
            announced.asks = 0;
            announced.ask_again = Duration::ZERO;
        }
    }

    /// The numbers to have described now.
    fn take_undescribed(&mut self, now: Duration) -> Vec<u32> {
        if now < self.next_request {
            return Vec::new();
        }
        let due = self
            .announced
            .iter_mut()
            .filter(|(_, announced)| announced.asks < DESCRIBE_ASKS && announced.ask_again <= now);
        let numbers: Vec<u32> = due
            .take(DESCRIBE_AT_ONCE)
            .map(|(number, announced)| {
                announced.asks += 1;
                announced.ask_again = now + DESCRIBE_TIMEOUT;
                *number
            })
            .collect();
        if !numbers.is_empty() {
            self.next_request = now + BETWEEN_REQUESTS;
        }
        numbers
    }

    /// Waits, and has the region describe what it only mentioned.
    pub fn wait(&mut self, until: Duration, now: Duration) -> Step {
        let numbers = self.take_undescribed(now);
        if !numbers.is_empty() {
            return Step::Describe(numbers);
        }
        let describing = self.describing_until(now);
        Step::Wait(describing.map_or(until, |due| due.min(until)))
    }

    /// When [`take_undescribed`](Self::take_undescribed) can have more, or the last answer is
    /// overdue. None if nothing more can come.
    pub fn describing_until(&self, now: Duration) -> Option<Duration> {
        let waiting = self.announced.values();
        let waiting = waiting.filter(|announced| announced.may_answer(now));
        waiting
            .map(|announced| announced.ask_again.max(self.next_request))
            .min()
    }

    /// Whether the region has left nothing open that could be on her.
    pub fn is_certain(&self) -> bool {
        self.avatar.is_some()
            && !self.lost_track
            && !self.worn.is_empty()
            && self.worn.values().all(|worn| worn.item.is_some())
            && self.announced.values().all(|announced| !announced.yours)
    }

    /// Whether everything on her has been reported, so that what is not there is missing. An error
    /// is the earliest time that this can change without another report.
    pub fn is_complete(&self, answered: Duration, now: Duration) -> Result<(), Option<Duration>> {
        let her = self.avatar.as_ref().ok_or(None)?;
        if let Some(until) = self.describing_until(now) {
            return Err(Some(until));
        }
        if !self.is_certain() {
            return Err(None);
        }
        let listed = self.listed.as_ref().map_or(0, Vec::len);
        let arriving = if listed > self.listed_and_worn() {
            ARRIVING_LISTED
        } else {
            ARRIVING
        };
        let due = (her.since + arriving).max(self.changed.max(answered) + QUIET);
        if due <= now { Ok(()) } else { Err(Some(due)) }
    }

    pub fn keep_check(&mut self, check: Check) {
        self.check = Some(check);
    }

    /// The last check, if a repair can go on from it.
    pub fn take_check(&mut self, now: Duration) -> Option<Check> {
        let check = self.check.take()?;
        let is_current = self.changed < check.ended && now < check.ended + CHECK_LASTS;
        (is_current && self.is_complete(check.answered, now).is_ok()).then_some(check)
    }

    /// The items she wears and where.
    pub fn items(&self) -> BTreeMap<Uuid, u8> {
        let named = self.worn.values().filter_map(|worn| {
            let ItemId(item) = worn.item?;
            Some((Uuid::from_bytes(item), worn.point))
        });
        named.collect()
    }

    #[cfg(all(
        test,
        feature = "display-names",
        feature = "region-events",
        target_os = "linux"
    ))]
    pub fn objects(&self) -> BTreeMap<Uuid, Uuid> {
        let named = self.worn.values().filter_map(|worn| {
            let ItemId(item) = worn.item?;
            Some((Uuid::from_bytes(item), Uuid::from_bytes(worn.id.0)))
        });
        named.collect()
    }

    pub fn worn(&self) -> Vec<Worn> {
        let Some(her) = &self.avatar else {
            return Vec::new();
        };
        let worn = self.worn.values().map(|worn| Worn {
            item: worn.item.map(|ItemId(item)| Uuid::from_bytes(item)),
            point: worn.point,
            after: worn.shown.saturating_sub(her.since),
        });
        worn.collect()
    }

    fn listed_and_worn(&self) -> usize {
        let shown = self.worn.values().flat_map(|worn| {
            let item = worn.item.map(|ItemId(item)| item);
            [Some(worn.id.0), item].into_iter().flatten()
        });
        let shown: BTreeSet<_> = shown.collect();
        let listed = self.listed.iter().flatten();
        listed.filter(|id| shown.contains(&id.0)).count()
    }

    pub fn evidence(&self, complete: bool) -> Evidence {
        Evidence {
            complete,
            avatar_reported: self.avatar.is_some(),
            undescribed: self.announced.len(),
            lost_track: self.lost_track,
            listed: self.listed.as_ref().map(Vec::len),
            listed_and_worn: self.listed_and_worn(),
        }
    }
}
