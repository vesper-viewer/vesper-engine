// SPDX-License-Identifier: MPL-2.0

use super::model::{check, without_ignored_fields};
use super::simulator::{Simulator, alert, attached_to, offer, pass, standing};
use crate::{
    CloseReason, Event, Message, Outcomes, Packet, Seated, SendId, Session, SitFailure, Uuid,
};
use stateright::{Model, Property};
use std::{
    collections::{BTreeSet, VecDeque},
    fmt,
    hash::{Hash, Hasher},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(10);
const LATE_ANSWER: Duration = Duration::from_secs(30);
const BENCH: Uuid = [1; 16];
const CHAIR: Uuid = [2; 16];
/// The region can put her here by itself.
const STOOL: Uuid = [3; 16];
const THERE: Seated = Seated { same_object: true };
const STAND_UP: u32 = 0x0001_0000;
const MOST_STEPS: usize = 2_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Region {
    /// As OpenSimulator does.
    OffersThenSeats,
    SeatsThenOffers,
    SeatsWhenTheOfferIsTaken,
}

struct Limits {
    region: Region,
    wanted: &'static [Uuid],
    starts_on_first: bool,
    unseats: u8,
    /// Reports without news. Regions send them for many reasons.
    repeats: u8,
    /// How often the region moves her to another seat before the last request.
    moves: u8,
    log_out: bool,
    closes: bool,
    waits: u8,
    /// The program asks again after a request without an answer.
    asks_again: bool,
    /// The program also waits for an attachment. The region refuses that once, in words that could
    /// be about the seat too.
    attaches: bool,
}

#[derive(Clone, PartialEq)]
enum Action {
    Sit,
    LogOut,
    Offers,
    Refuses,
    RefusesToAttach,
    Unseats,
    Repeats,
    Moves,
    Closes,
    ReachesRegion(Vec<u8>),
    ReachesViewer(Vec<u8>),
    WaitForDeadline,
    Silence,
    TimesOut,
    LosesTheRest,
}

impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut packet = |to: &str, datagram: &[u8]| {
            let packet = Packet::decode(datagram).unwrap();
            write!(f, "{to} #{}: {:?}", packet.sequence, packet.message)
        };
        match self {
            Self::ReachesRegion(datagram) => packet("region receives", datagram),
            Self::ReachesViewer(datagram) => packet("viewer receives", datagram),
            Self::Sit => f.write_str("ask to sit"),
            Self::LogOut => f.write_str("log out"),
            Self::Offers => f.write_str("region offers the seat"),
            Self::Refuses => f.write_str("region refuses"),
            Self::RefusesToAttach => f.write_str("region refuses an attachment"),
            Self::Repeats => f.write_str("region repeats its last report"),
            Self::Moves => f.write_str("region moves the avatar to a stool"),
            Self::Unseats => f.write_str("region unseats the avatar"),
            Self::Closes => f.write_str("region closes the circuit"),
            Self::WaitForDeadline => f.write_str("wait for the next deadline"),
            Self::TimesOut => f.write_str("the request ends with packets on their way"),
            Self::LosesTheRest => {
                f.write_str("the time for a late answer passes and nothing more arrives")
            }
            Self::Silence => f.write_str("silence until the attempt ends"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct World {
    viewer: Session,
    outcomes: Outcomes<()>,
    now: Duration,
    waits: u8,
    region: Simulator,
    /// As Second Life does. That multiplies the states, so only the search that needs it does so.
    numbers_acks: bool,
    to_region: BTreeSet<Vec<u8>>,
    to_viewer: BTreeSet<Vec<u8>>,
    owed: VecDeque<(usize, Uuid)>,
    offered: Option<Uuid>,
    seat: Option<Uuid>,
    seen: Seen,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Seen {
    attempts: Vec<Attempt>,
    requests: Vec<(u32, usize)>,
    refused: BTreeSet<usize>,
    refused_to_attach: bool,
    unseated: u8,
    repeated: u8,
    /// The news that the region moved her by itself.
    moves: Vec<Vec<u8>>,
    /// The newest packet that reached the viewer.
    newest_heard: u32,
    /// At the last request that news was still on its way. The viewer had heard nothing newer and
    /// knew of no seat.
    asked_blind: bool,
    /// A request succeeded without a seat, because nothing that arrived could tell that news from
    /// the seat.
    misled: bool,
    believed: Option<Uuid>,
    told_to_stand: bool,
    stood: bool,
    latest_heard: usize,
    silenced: bool,
    /// The newest report that reached the viewer, and what it has her attached to.
    newest_report: Option<(u32, u32)>,
    /// The report that she sat down where she sits now.
    seat_report: u32,
    /// The viewer has heard an offer since the last request that reached the region.
    heard_offer: bool,
    /// A new request or a control went out while she had a seat that was not shown to the viewer.
    was_told_to_leave_unshown: bool,
    /// The same, after an offer that the viewer heard.
    was_told_to_leave_offered: bool,
    logging_out: bool,
    closed: Vec<CloseReason>,
    after_close: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Attempt {
    id: SendId,
    object: Uuid,
    asked_at: Duration,
    seats_since_request: BTreeSet<Uuid>,
    ended: Option<(Duration, Result<Seated, SitFailure>)>,
    results: u8,
}

impl Hash for World {
    fn hash<H: Hasher>(&self, state: &mut H) {
        format!("{self:?}").hash(state);
    }
}

impl World {
    fn active() -> Self {
        let mut viewer = Session::new();
        viewer.start_login().unwrap();
        viewer.login_succeeded(pass(1), Duration::ZERO).unwrap();
        let mut outcomes = Outcomes::default();
        outcomes.open(false);
        let mut region = Simulator::default();
        let circuit = viewer.circuit().unwrap();
        while let Some((_, datagram)) = viewer.poll_transmit() {
            for reply in region.receive(&datagram) {
                viewer.receive(circuit, &reply, Duration::ZERO).unwrap();
            }
        }
        while viewer.poll_event().is_some() {}
        Self {
            viewer,
            outcomes,
            now: Duration::ZERO,
            waits: 0,
            region,
            numbers_acks: false,
            to_region: BTreeSet::new(),
            to_viewer: BTreeSet::new(),
            owed: VecDeque::new(),
            offered: None,
            seat: None,
            seen: Seen::default(),
        }
    }

    fn open(&self) -> bool {
        self.seen.closed.is_empty()
    }

    fn waiting(&self) -> bool {
        self.seen.attempts.last().is_some_and(|a| a.ended.is_none())
    }

    fn result(&self) -> Option<&Result<Seated, SitFailure>> {
        let (_, result) = self.seen.attempts.last()?.ended.as_ref()?;
        Some(result)
    }

    fn sit(&mut self, object: Uuid) -> Option<()> {
        let id = self.viewer.sit(object, self.now).ok()?;
        self.outcomes.accepted(id, ());
        let mut seats: BTreeSet<_> = self.seat.into_iter().collect();
        let is_told_to_stand = self.seen.told_to_stand;
        seats.extend(self.seen.believed.filter(|_| !is_told_to_stand));
        // A seat offered since she was told to stand can be shown late, and the news that she left
        // it can be lost.
        if !is_told_to_stand || self.seen.heard_offer {
            let earlier = self.seen.attempts.last().map(|attempt| attempt.object);
            let shown = self.seen.newest_report.map(|(_, parent)| parent);
            seats.extend(earlier.filter(|object| shown == Some(object[0].into())));
        }
        self.seen.asked_blind = self.seen.believed.is_none()
            && self.seen.moves.iter().any(|news| {
                let sequence = Packet::decode(news).unwrap().sequence;
                self.to_viewer.contains(news) && sequence > self.seen.newest_heard
            });
        self.seen.attempts.push(Attempt {
            id,
            object,
            asked_at: self.now,
            seats_since_request: seats,
            ended: None,
            results: 0,
        });
        Some(())
    }

    fn says(&mut self, message: Message) {
        let datagram = self.region.send(message);
        self.to_viewer.insert(datagram);
    }

    fn take_seat(&mut self, object: Uuid) {
        self.seat = Some(object);
        for attempt in &mut self.seen.attempts {
            attempt.seats_since_request.insert(object);
        }
        let datagram = self.region.send(attached_to(object[0].into()));
        self.seen.seat_report = Packet::decode(&datagram).unwrap().sequence;
        self.to_viewer.insert(datagram);
    }

    fn is_told_to_leave(&mut self) {
        let newest = self.seen.newest_report.map(|(sequence, _)| sequence);
        let is_unshown = self.seat.is_some() && newest < Some(self.seen.seat_report);
        self.seen.was_told_to_leave_unshown |= is_unshown;
        self.seen.was_told_to_leave_offered |= is_unshown && self.seen.heard_offer;
    }

    fn stand(&mut self) {
        if self.seat.take().is_some() {
            self.says(standing());
        }
    }

    fn offers(&mut self, region: Region) -> Option<()> {
        let (_, object) = self.owed.pop_front()?;
        if region != Region::SeatsWhenTheOfferIsTaken {
            self.stand();
        }
        match region {
            Region::OffersThenSeats => {
                self.says(offer(object));
                self.take_seat(object);
            }
            Region::SeatsThenOffers => {
                self.take_seat(object);
                self.says(offer(object));
            }
            Region::SeatsWhenTheOfferIsTaken => {
                self.offered = Some(object);
                self.says(offer(object));
            }
        }
        Some(())
    }

    fn reach_region(&mut self, datagram: &[u8]) {
        let packet = Packet::decode(datagram).unwrap();
        let heard = self.region.reliable_messages.len();
        let replies = self.region.receive(datagram);
        for reply in replies {
            match Packet::decode(&reply).unwrap().message {
                acks @ Message::PacketAck(_) if self.numbers_acks => self.says(acks),
                _ => self.to_viewer.extend([reply]),
            }
        }
        let is_new = self.region.reliable_messages.len() > heard;
        match packet.message {
            Message::AgentRequestSit { object, .. } if is_new => {
                let mut requests = self.seen.requests.iter();
                let (_, attempt) = *requests.find(|(s, _)| *s == packet.sequence).unwrap();
                self.seen.latest_heard = attempt;
                // OpenSimulator says nothing if the avatar already sits there.
                if self.seat != Some(object.0) {
                    self.owed.push_back((attempt, object.0));
                }
            }
            Message::AgentSit(_) if is_new => {
                if let Some(object) = self.offered.take() {
                    self.take_seat(object);
                }
            }
            Message::AgentUpdate { control_flags, .. } if control_flags & STAND_UP != 0 => {
                self.stand();
            }
            _ => {}
        }
    }

    fn reach_viewer(&mut self, datagram: &[u8]) {
        if let Some(circuit) = self.viewer.circuit() {
            self.viewer.receive(circuit, datagram, self.now).unwrap();
            let Packet {
                sequence, message, ..
            } = Packet::decode(datagram).unwrap();
            self.seen.newest_heard = self.seen.newest_heard.max(sequence);
            self.seen.heard_offer |= matches!(message, Message::AvatarSitResponse(_));
            if let Message::ObjectUpdate(objects) = message {
                let report = Some((sequence, objects[0].parent));
                self.seen.newest_report = self.seen.newest_report.max(report);
            }
        }
    }

    fn collect(&mut self) {
        while let Some((_, datagram)) = self.viewer.poll_transmit() {
            let packet = Packet::decode(&datagram).unwrap();
            match packet.message {
                Message::StartPingCheck { .. }
                | Message::CompletePingCheck { .. }
                | Message::PacketAck(_)
                | Message::RegionHandshakeReply { .. }
                | Message::AgentUpdate {
                    control_flags: 0, ..
                }
                | Message::CloseCircuit => continue,
                Message::AgentRequestSit { .. } => {
                    let request = (packet.sequence, self.seen.attempts.len() - 1);
                    if !self.seen.requests.contains(&request) {
                        self.seen.requests.push(request);
                        self.is_told_to_leave();
                        self.seen.heard_offer = false;
                    }
                }
                Message::AgentUpdate { .. } => {
                    self.seen.told_to_stand = true;
                    self.is_told_to_leave();
                }
                _ => {}
            }
            if !self.region.logged_out {
                self.to_region.insert(without_ignored_fields(&datagram));
            }
        }
        while let Some(event) = self.viewer.poll_event() {
            self.seen.after_close |= !self.open();
            match event {
                Event::Sat { request, result } => {
                    self.outcomes.settle(request);
                    let attempts = &mut self.seen.attempts;
                    let attempt = attempts.iter_mut().find(|a| a.id == request).unwrap();
                    if result.is_ok() {
                        let mut moves = self.seen.moves.iter();
                        let is_unheard = moves.any(|news| self.to_viewer.contains(news));
                        self.seen.misled |= !attempt.seats_since_request.contains(&attempt.object)
                            && (is_unheard || self.seen.asked_blind);
                        self.seen.believed = Some(attempt.object);
                        self.seen.told_to_stand = false;
                    }
                    attempt.results += 1;
                    attempt.ended = Some((self.now, result));
                }
                Event::Stood => {
                    self.seen.stood = true;
                    self.seen.believed = None;
                }
                Event::Closed(reason) => {
                    self.outcomes.close(Some(reason.clone()));
                    self.seen.closed.push(reason);
                }
                Event::Active
                | Event::Message { .. }
                | Event::Presence { .. }
                | Event::Locations { .. }
                | Event::Objects { .. }
                | Event::Acknowledged(_)
                | Event::Unconfirmed(_)
                | Event::Teleported { .. } => {}
            }
        }
        if !self.open() {
            self.to_viewer.clear();
        }
    }

    fn is_too_old_to_arrive(&self, datagram: &[u8]) -> bool {
        let sequence = Packet::decode(datagram).unwrap().sequence;
        let mut requests = self.seen.requests.iter();
        requests.any(|(s, attempt)| *s == sequence && *attempt < self.seen.latest_heard)
    }

    fn settle(&mut self, region: Region) {
        while !(self.to_region.is_empty() && self.to_viewer.is_empty() && self.owed.is_empty()) {
            while let Some(datagram) = self.to_region.pop_first() {
                self.reach_region(&datagram);
            }
            self.offers(region);
            while let Some(datagram) = self.to_viewer.pop_first() {
                self.reach_viewer(&datagram);
            }
            self.collect();
        }
    }

    fn passes(&mut self, end: Duration) {
        while let Some(deadline) = self.viewer.deadline().filter(|d| *d <= end) {
            self.now = deadline;
            self.viewer.tick(self.now);
            self.collect();
        }
        self.now = end;
    }

    /// When the last request ended, if it got no answer and one could still be on its way.
    fn unanswered_at(&self) -> Option<Duration> {
        let (at, result) = self.seen.attempts.last()?.ended.as_ref()?;
        let is_unanswered = matches!(result, Err(SitFailure::NoAnswer | SitFailure::NotShown));
        (is_unanswered && self.now < *at + LATE_ANSWER).then_some(*at)
    }

    fn silence(&mut self) {
        self.seen.silenced = true;
        self.to_viewer.clear();
        while self.waiting() {
            self.to_region.clear();
            self.now = self.viewer.deadline().unwrap();
            self.viewer.tick(self.now);
            self.collect();
        }
    }
}

impl Limits {
    /// Nothing after the last request matters to a search for what it takes from her.
    fn ends_with_the_last_request(&self) -> bool {
        self.asks_again && self.starts_on_first
    }
}

impl Model for Limits {
    type State = World;
    type Action = Action;

    fn init_states(&self) -> Vec<World> {
        let mut world = World::active();
        world.numbers_acks = self.ends_with_the_last_request();
        if self.attaches {
            let circuit = world.viewer.circuit().unwrap();
            world.viewer.expect_alert_about(circuit, &["attach"]);
        }
        if self.starts_on_first {
            world.sit(self.wanted[0]).unwrap();
            world.collect();
            world.settle(self.region);
            assert_eq!(world.result(), Some(&Ok(THERE)));
        }
        vec![world]
    }

    fn actions(&self, world: &World, actions: &mut Vec<Action>) {
        if self.ends_with_the_last_request() && world.seen.attempts.len() == self.wanted.len() {
            return;
        }
        if world.open() {
            if world.seen.attempts.len() < self.wanted.len() && !world.waiting() {
                actions.push(Action::Sit);
            }
            if self.log_out && !world.seen.logging_out {
                actions.push(Action::LogOut);
            }
            if world.waiting() {
                actions.push(Action::Silence);
                if self.asks_again {
                    actions.push(Action::TimesOut);
                }
            }
            let can_ask_again = world.seen.attempts.len() < self.wanted.len();
            if self.asks_again && can_ask_again && world.unanswered_at().is_some() {
                actions.push(Action::LosesTheRest);
            }
            if world.waits < self.waits {
                actions.push(Action::WaitForDeadline);
            }
        }
        if !world.region.logged_out {
            if !world.owed.is_empty() {
                actions.extend([Action::Offers, Action::Refuses]);
            }
            if self.attaches && !world.seen.refused_to_attach {
                actions.push(Action::RefusesToAttach);
            }
            if world.seat.is_some() && world.seen.unseated < self.unseats {
                actions.push(Action::Unseats);
            }
            if world.seat.is_some() && world.seen.repeated < self.repeats {
                actions.push(Action::Repeats);
            }
            if !world.waiting()
                && world.seen.attempts.len() < self.wanted.len()
                && world.seen.moves.len() < self.moves.into()
            {
                actions.push(Action::Moves);
            }
            if self.closes {
                actions.push(Action::Closes);
            }
        }
        let arriving = world
            .to_region
            .iter()
            .filter(|d| !world.is_too_old_to_arrive(d));
        actions.extend(arriving.cloned().map(Action::ReachesRegion));
        actions.extend(world.to_viewer.iter().cloned().map(Action::ReachesViewer));
    }

    fn next_state(&self, world: &World, action: Action) -> Option<World> {
        let mut world = world.clone();
        match action {
            Action::Sit => world.sit(self.wanted[world.seen.attempts.len()])?,
            Action::LogOut => {
                world.seen.logging_out = true;
                world.outcomes.log_out();
                world.viewer.log_out(world.now);
            }
            Action::Offers => world.offers(self.region)?,
            Action::Refuses => {
                let (attempt, _) = world.owed.pop_front()?;
                world.stand();
                world.seen.refused.insert(attempt);
                world.says(alert("No room to sit here"));
            }
            Action::RefusesToAttach => {
                world.seen.refused_to_attach = true;
                world.says(alert("Cannot attach Sit HUD"));
            }
            Action::Unseats => {
                world.seen.unseated += 1;
                world.stand();
            }
            Action::Repeats => {
                world.seen.repeated += 1;
                world.says(attached_to(world.seat?[0].into()));
            }
            Action::Moves => {
                let known = world.to_viewer.clone();
                world.take_seat(STOOL);
                let news = world.to_viewer.difference(&known).cloned();
                world.seen.moves.extend(news);
            }
            Action::Closes => {
                world.says(Message::CloseCircuit);
                world.region.logged_out = true;
                world.to_region.clear();
            }
            Action::ReachesRegion(datagram) => {
                world.to_region.remove(&datagram);
                world.reach_region(&datagram);
            }
            Action::ReachesViewer(datagram) => {
                world.to_viewer.remove(&datagram);
                world.reach_viewer(&datagram);
            }
            Action::WaitForDeadline => {
                world.waits += 1;
                world.now = world.viewer.deadline()?;
                world.viewer.tick(world.now);
            }
            Action::Silence => world.silence(),
            Action::TimesOut => {
                let end = world.seen.attempts.last()?.asked_at + LIMIT;
                world.passes(end);
            }
            Action::LosesTheRest => {
                let end = world.unanswered_at()? + LATE_ANSWER;
                world.seen.silenced |= !world.to_viewer.is_empty();
                world.to_viewer.clear();
                world.to_region.clear();
                world.owed.clear();
                world.passes(end);
                world.to_region.clear();
            }
        }
        world.collect();
        Some(world)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        let mut properties = vec![
            Property::always(
                "each request to sit gets one result in ten seconds",
                |_, w: &World| {
                    w.seen.attempts.iter().all(|attempt| match &attempt.ended {
                        Some((at, _)) => attempt.results == 1 && *at <= attempt.asked_at + LIMIT,
                        None => w.open() && w.now < attempt.asked_at + LIMIT,
                    })
                },
            ),
            Property::always(
                "success means that the region seated her there since the request",
                |_, w: &World| {
                    w.seen.misled
                        || w.seen.attempts.iter().all(|attempt| {
                            !matches!(attempt.ended, Some((_, Ok(_))))
                                || attempt.seats_since_request.contains(&attempt.object)
                        })
                },
            ),
            Property::always(
                "a refusal of an earlier request does not end this one",
                |_, w: &World| {
                    w.seen.attempts.iter().enumerate().all(|(index, attempt)| {
                        !matches!(&attempt.ended, Some((_, Err(SitFailure::Refused(_))))
                            if !w.seen.refused.contains(&index))
                    })
                },
            ),
            Property::always(
                "she sits where the program thinks once all news has arrived",
                |_, w: &World| {
                    let settled = w.to_viewer.is_empty() && w.open() && !w.seen.logging_out;
                    !settled
                        || w.seen.silenced
                        || w.seen.misled
                        || w.seen.believed.is_none()
                        || w.seen.believed == w.seat
                },
            ),
            Property::always(
                "she is not left waiting once she sits there and all news has arrived",
                |_, w: &World| {
                    let settled =
                        w.to_viewer.is_empty() && w.to_region.is_empty() && w.owed.is_empty();
                    let last = w.seen.attempts.last();
                    w.seen.silenced
                        || !(settled
                            && w.waiting()
                            && last.is_some_and(|a| w.seat == Some(a.object)))
                },
            ),
            Property::always(
                "asking again never takes a seat from her that the region has not shown",
                |m: &Self, w: &World| {
                    !m.asks_again
                        || !w.seen.was_told_to_leave_offered
                            && (m.starts_on_first || !w.seen.was_told_to_leave_unshown)
                },
            ),
            Property::always(
                "losing the session settles the rest and closes once",
                |_, w: &World| {
                    let mut outcomes = w.outcomes.clone();
                    let waiting = w.seen.attempts.iter().filter(|a| a.ended.is_none());
                    let expected: BTreeSet<_> = waiting.map(|a| a.id).collect();
                    match outcomes.close(None) {
                        Some((ids, _)) => {
                            w.open() && ids.into_keys().collect::<BTreeSet<_>>() == expected
                        }
                        None => !w.open() && expected.is_empty(),
                    }
                },
            ),
            Property::always(
                "the session closes once and says nothing more",
                |_, w: &World| w.seen.closed.len() <= 1 && !w.seen.after_close,
            ),
            Property::always(
                "an open session always has a later deadline",
                |_, w: &World| {
                    w.open() == w.viewer.deadline().is_some()
                        && w.viewer.deadline().is_none_or(|deadline| deadline > w.now)
                },
            ),
            Property::sometimes("the region refuses", |_, w: &World| {
                matches!(w.result(), Some(Err(SitFailure::Refused(_))))
            }),
            Property::sometimes("a request goes unanswered", |_, w: &World| {
                w.result() == Some(&Err(SitFailure::NoAnswer))
            }),
        ];
        properties.push(Property::sometimes("she sits down", |_, w: &World| {
            w.result() == Some(&Ok(THERE))
        }));
        if self.wanted.len() > 1 && !self.ends_with_the_last_request() {
            properties.push(Property::sometimes(
                "the last request succeeds after an earlier answer",
                |_, w: &World| {
                    w.result() == Some(&Ok(THERE))
                        && w.region
                            .reliable_messages
                            .iter()
                            .filter(|m| matches!(m, Message::AgentRequestSit { .. }))
                            .count()
                            == w.seen.attempts.len()
                },
            ));
        }
        if self.asks_again {
            properties.push(Property::sometimes(
                "an offered seat is not shown",
                |_, w: &World| w.result() == Some(&Err(SitFailure::NotShown)),
            ));
        }
        if self.unseats > 0 {
            properties.push(Property::sometimes("she is unseated", |_, w: &World| {
                w.seen.stood && w.seat.is_none()
            }));
        }
        if self.log_out {
            properties.push(Property::sometimes(
                "a logout ends a request first",
                |_, w: &World| {
                    w.result() == Some(&Err(SitFailure::Interrupted))
                        && w.seen.closed == [CloseReason::LoggedOut]
                },
            ));
        }
        properties
    }
}

const REGIONS: [Region; 3] = [
    Region::OffersThenSeats,
    Region::SeatsThenOffers,
    Region::SeatsWhenTheOfferIsTaken,
];

#[test]
fn a_seat_the_region_chose_is_not_mistaken_for_another() {
    for (name, wanted, starts_on_first) in [
        ("move to a stool, then sit", &[BENCH][..], false),
        ("move to a stool, then change seats", &[BENCH, CHAIR], true),
    ] {
        check_with_each_region(name, |region| Limits {
            region,
            wanted,
            starts_on_first,
            unseats: 0,
            repeats: 2,
            moves: 1,
            log_out: false,
            closes: false,
            waits: 0,
            asks_again: false,
            attaches: false,
        });
    }
}

fn check_with_each_region(name: &'static str, limits: impl Fn(Region) -> Limits) {
    for region in REGIONS {
        println!("{region:?}");
        check(name, MOST_STEPS, limits(region));
    }
}

#[test]
fn sitting_settles_once_whatever_ends_it() {
    check_with_each_region("sit once", |region| Limits {
        region,
        wanted: &[BENCH],
        starts_on_first: false,
        unseats: 1,
        repeats: 1,
        moves: 0,
        log_out: true,
        closes: true,
        waits: 2,
        asks_again: false,
        attaches: false,
    });
}

#[test]
fn an_alert_that_could_be_about_an_attachment_ends_no_request_to_sit() {
    check_with_each_region("sit and attach", |region| Limits {
        region,
        wanted: &[BENCH, CHAIR],
        starts_on_first: false,
        unseats: 0,
        repeats: 0,
        moves: 0,
        log_out: false,
        closes: false,
        waits: 0,
        asks_again: false,
        attaches: true,
    });
}

#[test]
fn seats_can_be_changed() {
    check_with_each_region("change seats", |region| Limits {
        region,
        wanted: &[BENCH, CHAIR],
        starts_on_first: false,
        unseats: 1,
        repeats: 1,
        moves: 0,
        log_out: false,
        closes: false,
        waits: 0,
        asks_again: false,
        attaches: false,
    });
}

#[test]
fn a_seat_that_was_left_can_be_taken_again() {
    check_with_each_region("back to the first seat", |region| Limits {
        region,
        wanted: &[BENCH, CHAIR, BENCH],
        starts_on_first: true,
        unseats: 1,
        repeats: 0,
        moves: 0,
        log_out: false,
        closes: false,
        waits: 0,
        asks_again: false,
        attaches: false,
    });
}

#[test]
fn asking_again_after_silence_cannot_unseat_her() {
    for wanted in [&[BENCH, BENCH], &[BENCH, CHAIR]] {
        check_with_each_region("ask again after silence", |region| Limits {
            region,
            wanted,
            starts_on_first: false,
            unseats: 1,
            repeats: 0,
            moves: 0,
            log_out: false,
            closes: false,
            waits: 0,
            asks_again: true,
            attaches: false,
        });
    }
}

/// If the region's whole answer is lost, an older report of her cannot tell that she moved.
#[test]
fn asking_again_after_an_offer_cannot_unseat_her() {
    for wanted in [&[BENCH, CHAIR, CHAIR], &[BENCH, CHAIR, BENCH]] {
        check_with_each_region("change seats, then ask again", |region| Limits {
            region,
            wanted,
            starts_on_first: true,
            unseats: 0,
            repeats: 1,
            moves: 0,
            log_out: false,
            closes: false,
            waits: 0,
            asks_again: true,
            attaches: false,
        });
    }
}
