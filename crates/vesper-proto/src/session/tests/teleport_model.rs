// SPDX-License-Identifier: MPL-2.0

use super::super::CircuitId;
use super::model::{check, without_ignored_fields};
use super::simulator::{
    NEXT_HANDLE, NEXT_REGION, REGION, Simulator, agent, chat_in, chat_out, pass, refusal,
};
use crate::{
    CloseReason, Event, Message, Outcomes, Packet, SendId, Session, SessionError, TeleportFailure,
};
use stateright::{Model, Property};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt,
    hash::{Hash, Hasher},
    time::Duration,
};

const RETRY: Duration = Duration::from_secs(30);
const LIMIT: Duration = Duration::from_secs(25);
/// The largest search here takes about half as many. This many need up to 4 GB of memory.
const MOST_STEPS: usize = 2_000_000;

struct Limits {
    attempts: usize,
    /// Start when the old region has the request. Another search covers the steps before that.
    asked: bool,
    /// Start after attempts that got no answer in time. The region may still answer the last one.
    /// It refused each earlier one during the next.
    unanswered: usize,
    viewer_chats: usize,
    /// Each chat answers someone in the old region and names it.
    answers: bool,
    region_chats: usize,
    log_out: bool,
    old_region_closes: bool,
    /// A region can refuse both on the circuit and through its event queue.
    copies_of_a_refusal: u8,
    waits: u8,
    asks_to_sit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Old,
    New,
}

#[derive(Clone, PartialEq)]
enum Action {
    Go,
    Chat,
    LogOut,
    RegionChats,
    Grants,
    Refuses,
    GrantArrives,
    OldCloses,
    NewTurnsAway,
    ReachesRegion(Place, Vec<u8>),
    ReachesViewer(Place, Vec<u8>),
    WaitForDeadline,
    /// Everything on the way, and everything sent meanwhile, is lost until the attempt ends.
    Silence,
}

impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut packet = |to: &str, place: &Place, datagram: &[u8]| {
            let packet = Packet::decode(datagram).unwrap();
            write!(
                f,
                "{place:?} {to} #{}: {:?}",
                packet.sequence, packet.message
            )
        };
        match self {
            Self::ReachesRegion(place, datagram) => packet("region receives", place, datagram),
            Self::ReachesViewer(place, datagram) => packet("circuit delivers", place, datagram),
            Self::Go => f.write_str("ask to teleport"),
            Self::Chat => f.write_str("viewer sends \"ha\""),
            Self::LogOut => f.write_str("log out"),
            Self::RegionChats => f.write_str("old region sends \"ha\""),
            Self::Grants => f.write_str("old region agrees"),
            Self::Refuses => f.write_str("old region refuses"),
            Self::GrantArrives => f.write_str("event queue delivers the new region"),
            Self::OldCloses => f.write_str("old region closes the circuit"),
            Self::NewTurnsAway => f.write_str("new region closes the circuit"),
            Self::WaitForDeadline => f.write_str("wait for the next deadline"),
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
    old: Simulator,
    new: Simulator,
    circuits: BTreeMap<Place, CircuitId>,
    to_region: BTreeSet<(Place, Vec<u8>)>,
    to_viewer: BTreeSet<(Place, Vec<u8>)>,
    /// Requests the old region has not answered, by attempt.
    owed: VecDeque<usize>,
    granted: bool,
    grants_on_the_way: usize,
    /// Which region has the avatar, whatever the viewer believes.
    holder: Place,
    seen: Seen,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Seen {
    attempts: Vec<Attempt>,
    asks: BTreeMap<u32, usize>,
    refused_attempts: BTreeSet<usize>,
    chats: BTreeSet<SendId>,
    settled: BTreeMap<SendId, u8>,
    acknowledged: BTreeSet<SendId>,
    /// An answer came back because its region was left.
    answer_refused: bool,
    region_chats: usize,
    chats_arrived: usize,
    chats_shown: usize,
    logging_out: bool,
    closed: Vec<CloseReason>,
    stray_requests: bool,
    sit: Option<SendId>,
    sit_results: u8,
    after_close: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Attempt {
    id: SendId,
    asked_at: Duration,
    ended: Option<(Duration, Result<String, TeleportFailure>)>,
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
        let old = viewer.circuit().unwrap();
        let mut world = Self {
            viewer,
            outcomes,
            now: Duration::ZERO,
            waits: 0,
            old: Simulator::default(),
            new: Simulator::named(NEXT_REGION),
            circuits: BTreeMap::from([(Place::Old, old)]),
            to_region: BTreeSet::new(),
            to_viewer: BTreeSet::new(),
            owed: VecDeque::new(),
            granted: false,
            grants_on_the_way: 0,
            holder: Place::Old,
            seen: Seen::default(),
        };
        world.collect();
        world.deliver_all();
        world
    }

    fn deliver_all(&mut self) {
        loop {
            if let Some((place, datagram)) = self.to_viewer.pop_first() {
                self.reach_viewer(place, &datagram);
                self.collect();
            } else if let Some((place, datagram)) = self.to_region.pop_first() {
                self.reach_region(place, &datagram);
            } else {
                break;
            }
        }
    }

    fn go(&mut self) -> Option<()> {
        let id = self.viewer.teleport(NEXT_REGION, self.now).ok()?;
        self.outcomes.accepted(id, ());
        self.seen.attempts.push(Attempt {
            id,
            asked_at: self.now,
            ended: None,
            results: 0,
        });
        Some(())
    }

    fn ask(&mut self) {
        self.go().unwrap();
        self.collect();
        self.deliver_all();
        assert_eq!(self.owed.back(), Some(&self.seen.attempts.len()));
    }

    fn attempt_is_open(&self) -> bool {
        self.seen
            .attempts
            .last()
            .is_some_and(|attempt| attempt.ended.is_none())
    }

    fn reach_region(&mut self, place: Place, datagram: &[u8]) {
        let packet = Packet::decode(datagram).unwrap();
        let region = match place {
            Place::Old => &mut self.old,
            Place::New if self.granted => &mut self.new,
            Place::New => return,
        };
        let heard = region.reliable_messages.len();
        let replies = region.receive(datagram);
        let is_new = region.reliable_messages.len() > heard;
        self.to_viewer
            .extend(replies.into_iter().map(|reply| (place, reply)));
        if !is_new {
            return;
        }
        match packet.message {
            Message::TeleportLocationRequest { .. } => {
                self.owed.push_back(self.seen.asks[&packet.sequence]);
            }
            Message::TeleportCancel(_) if self.holder == Place::Old => {
                self.owed.clear();
                self.withdraw();
            }
            Message::CompleteAgentMovement { .. } if place == Place::New => {
                self.holder = Place::New;
            }
            _ => {}
        }
    }

    fn withdraw(&mut self) {
        if self.granted {
            self.granted = false;
            self.new.logged_out = true;
        }
    }

    fn reach_viewer(&mut self, place: Place, datagram: &[u8]) {
        let circuit = self.circuits[&place];
        let chat = matches!(
            Packet::decode(datagram).unwrap().message,
            Message::ChatFromSimulator { .. }
        );
        self.seen.chats_arrived += usize::from(chat && self.viewer.holds(circuit));
        self.viewer.receive(circuit, datagram, self.now).unwrap();
    }

    fn place(&self, circuit: CircuitId) -> Place {
        if self.circuits[&Place::Old] == circuit {
            Place::Old
        } else {
            Place::New
        }
    }

    fn collect(&mut self) {
        while let Some((circuit, datagram)) = self.viewer.poll_transmit() {
            let packet = Packet::decode(&datagram).unwrap();
            match packet.message {
                Message::StartPingCheck { .. }
                | Message::CompletePingCheck { .. }
                | Message::PacketAck(_)
                | Message::RegionHandshakeReply { .. }
                | Message::CloseCircuit => continue,
                Message::MapNameRequest { .. } => {
                    self.seen.stray_requests |= !self.attempt_is_open();
                }
                Message::TeleportLocationRequest { .. } => {
                    self.seen.stray_requests |= !self.attempt_is_open();
                    let attempt = self.seen.attempts.len();
                    self.seen.asks.entry(packet.sequence).or_insert(attempt);
                }
                _ => {}
            }
            self.to_region
                .insert((self.place(circuit), without_ignored_fields(&datagram)));
        }
        while let Some(event) = self.viewer.poll_event() {
            self.seen.after_close |= !self.seen.closed.is_empty();
            match event {
                Event::Acknowledged(id) | Event::Unconfirmed(id) => {
                    self.outcomes.settle(id);
                    *self.seen.settled.entry(id).or_default() += 1;
                    if event == Event::Acknowledged(id) {
                        self.seen.acknowledged.insert(id);
                    }
                }
                Event::Teleported { request, result } => {
                    self.outcomes.settle(request);
                    let now = self.now;
                    let attempts = &mut self.seen.attempts;
                    let attempt = attempts.iter_mut().find(|a| a.id == request).unwrap();
                    attempt.results += 1;
                    attempt.ended = Some((now, result));
                }
                Event::Message {
                    message: Message::ChatFromSimulator { .. },
                    ..
                } => self.seen.chats_shown += 1,
                Event::Active
                | Event::Message { .. }
                | Event::Presence { .. }
                | Event::Locations { .. }
                | Event::Objects { .. }
                | Event::Stood => {}
                Event::Sat { request, .. } => {
                    self.outcomes.settle(request);
                    self.seen.sit_results += 1;
                }
                Event::Closed(reason) => {
                    self.outcomes.close(Some(reason.clone()));
                    self.seen.closed.push(reason);
                }
            }
        }
        // A region that no longer listens and a circuit nobody holds change nothing.
        let deaf = |place: &Place| match place {
            Place::Old => self.old.logged_out,
            Place::New => self.new.logged_out,
        };
        let lost: Vec<_> = self
            .to_region
            .iter()
            .filter(|(p, _)| deaf(p))
            .cloned()
            .collect();
        for datagram in lost {
            self.to_region.remove(&datagram);
        }
        if !self.seen.closed.is_empty() {
            self.to_viewer.clear();
            self.grants_on_the_way = 0;
        }
    }

    fn silence(&mut self) {
        let attempt = self.seen.attempts.len() - 1;
        self.to_viewer.clear();
        while self.seen.attempts[attempt].ended.is_none() {
            self.to_region.clear();
            self.now = self.viewer.deadline().unwrap();
            self.viewer.tick(self.now);
            self.collect();
        }
    }

    fn chats_heard(&self) -> usize {
        let regions = [&self.old, &self.new].into_iter();
        let heard = regions.flat_map(|region| &region.reliable_messages);
        heard
            .filter(|m| matches!(m, Message::ChatFromViewer { .. }))
            .count()
    }

    fn result(&self) -> Option<&Result<String, TeleportFailure>> {
        let last = self.seen.attempts.last()?;
        last.ended.as_ref().map(|(_, result)| result)
    }

    /// On a retry the region can refuse one request and grant the other. If the new region then
    /// has the avatar but none of its answers arrive in time, the viewer has heard only a refusal.
    fn stayed_on_a_late_refusal(&self) -> bool {
        let refused_at_the_limit = self.seen.attempts.last().is_some_and(|attempt| {
            matches!(&attempt.ended, Some((at, Err(TeleportFailure::Refused(_))))
                if *at > attempt.asked_at + LIMIT)
        });
        self.holder == Place::New && self.seen.attempts.len() > 1 && refused_at_the_limit
    }

    fn open(&self) -> bool {
        self.seen.closed.is_empty()
    }
}

impl Model for Limits {
    type State = World;
    type Action = Action;

    fn init_states(&self) -> Vec<World> {
        let mut world = World::active();
        // The cancellations are still on their way.
        let mut on_the_way = BTreeSet::new();
        for earlier in 0..self.unanswered {
            world.ask();
            let mut expected = TeleportFailure::NoAnswer;
            if earlier > 0 {
                world = self.next_state(&world, Action::Refuses).unwrap();
                world.deliver_all();
                expected = TeleportFailure::Refused("no".into());
            }
            world.silence();
            assert_eq!(world.result(), Some(&Err(expected)));
            on_the_way.append(&mut world.to_region);
        }
        if self.asks_to_sit {
            let request = world.viewer.sit([7; 16], world.now).unwrap();
            world.outcomes.accepted(request, ());
            world.seen.sit = Some(request);
            world.collect();
        }
        if self.asked {
            world.ask();
        }
        world.to_region.extend(on_the_way);
        vec![world]
    }

    fn actions(&self, world: &World, actions: &mut Vec<Action>) {
        if world.open() {
            if world.seen.attempts.len() < self.attempts && !world.attempt_is_open() {
                actions.push(Action::Go);
            }
            if world.seen.chats.len() < self.viewer_chats && !world.seen.answer_refused {
                actions.push(Action::Chat);
            }
            if self.log_out && !world.seen.logging_out {
                actions.push(Action::LogOut);
            }
            if world.attempt_is_open() {
                actions.push(Action::Silence);
            }
            if world.waits < self.waits {
                actions.push(Action::WaitForDeadline);
            }
            if world.grants_on_the_way > 0 {
                actions.push(Action::GrantArrives);
            }
        }
        if !world.old.logged_out {
            if world.seen.region_chats < self.region_chats {
                actions.push(Action::RegionChats);
            }
            if !world.owed.is_empty() && !world.granted {
                actions.push(Action::Grants);
            }
            if !world.owed.is_empty() || (world.granted && world.holder == Place::Old) {
                actions.push(Action::Refuses);
            }
            if self.old_region_closes {
                actions.push(Action::OldCloses);
            }
        }
        if world.granted
            && world.holder == Place::Old
            && world.new.agent.is_some()
            && !world.new.logged_out
        {
            actions.push(Action::NewTurnsAway);
        }
        let deliveries = |datagrams: &BTreeSet<(Place, Vec<u8>)>, action: fn(_, _) -> Action| {
            let each = datagrams.iter().cloned();
            each.map(|(place, d)| action(place, d)).collect::<Vec<_>>()
        };
        actions.extend(deliveries(&world.to_region, Action::ReachesRegion));
        actions.extend(deliveries(&world.to_viewer, Action::ReachesViewer));
    }

    fn next_state(&self, world: &World, action: Action) -> Option<World> {
        let mut world = world.clone();
        match action {
            Action::Go => world.go()?,
            Action::Chat => {
                let chat = chat_out(1, "ha");
                let sent = if self.answers {
                    let old = world.circuits[&Place::Old];
                    world.viewer.send_in(old, chat, world.now)
                } else {
                    world.viewer.send(chat, world.now)
                };
                match sent {
                    Ok(id) => {
                        world.outcomes.accepted(id, ());
                        world.seen.chats.insert(id);
                    }
                    Err(SessionError::LeftRegion) => world.seen.answer_refused = true,
                    Err(_) => return None,
                }
            }
            Action::LogOut => {
                world.seen.logging_out = true;
                world.outcomes.log_out();
                world.viewer.log_out(world.now);
            }
            Action::RegionChats => {
                world.seen.region_chats += 1;
                let datagram = world.old.send(chat_in("ha"));
                world.to_viewer.insert((Place::Old, datagram));
            }
            Action::Grants => {
                let attempt = world.owed.pop_front()?;
                world.granted = true;
                world.new = Simulator::named(NEXT_REGION);
                world.grants_on_the_way = 2;
                world.seen.refused_attempts.remove(&attempt);
            }
            Action::Refuses => {
                if let Some(attempt) = world.owed.pop_front() {
                    world.seen.refused_attempts.insert(attempt);
                } else {
                    world
                        .seen
                        .refused_attempts
                        .insert(world.seen.attempts.len());
                    world.withdraw();
                }
                for _ in 0..self.copies_of_a_refusal {
                    let datagram = world.old.send(refusal("no"));
                    world.to_viewer.insert((Place::Old, datagram));
                }
            }
            Action::GrantArrives => {
                world.grants_on_the_way -= 1;
                let me = agent(1).agent_id;
                if let Some(circuit) = world.viewer.begin_move(me, NEXT_HANDLE, world.now) {
                    world.circuits.insert(Place::New, circuit);
                }
            }
            Action::OldCloses => {
                let datagram = world.old.send(Message::CloseCircuit);
                world.old.logged_out = true;
                world.to_viewer.insert((Place::Old, datagram));
            }
            Action::NewTurnsAway => {
                let datagram = world.new.send(Message::CloseCircuit);
                world.withdraw();
                world.to_viewer.insert((Place::New, datagram));
            }
            Action::ReachesRegion(place, datagram) => {
                world.to_region.remove(&(place, datagram.clone()));
                world.reach_region(place, &datagram);
            }
            Action::ReachesViewer(place, datagram) => {
                world.to_viewer.remove(&(place, datagram.clone()));
                world.reach_viewer(place, &datagram);
            }
            Action::WaitForDeadline => {
                world.waits += 1;
                world.now = world.viewer.deadline()?;
                world.viewer.tick(world.now);
            }
            Action::Silence => world.silence(),
        }
        world.collect();
        Some(world)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        let mut properties = vec![
            Property::always(
                "each send gets one outcome before the session closes",
                |_, w: &World| {
                    w.seen.settled.values().all(|times| *times == 1)
                        && w.seen.settled.keys().all(|id| w.seen.chats.contains(id))
                        && (w.open() || w.seen.settled.len() == w.seen.chats.len())
                },
            ),
            Property::always(
                "a send is heard at most once across both regions",
                |_, w: &World| {
                    (w.seen.acknowledged.len()..=w.seen.chats.len()).contains(&w.chats_heard())
                },
            ),
            Property::always(
                "chat is shown once, and never from a region that was left",
                |_, w: &World| w.seen.chats_shown == w.seen.chats_arrived,
            ),
            Property::always(
                "each attempt gets one result within 30 seconds",
                |_, w: &World| {
                    w.seen.attempts.iter().all(|attempt| match &attempt.ended {
                        Some((at, _)) => attempt.results == 1 && *at < attempt.asked_at + RETRY,
                        None => w.open() && w.now < attempt.asked_at + RETRY,
                    })
                },
            ),
            Property::always(
                "losing the session settles the rest and closes once",
                |_, w: &World| {
                    let mut outcomes = w.outcomes.clone();
                    let lost = outcomes.close(None);
                    let waiting = w
                        .seen
                        .chats
                        .iter()
                        .filter(|id| !w.seen.settled.contains_key(id));
                    let attempts = w.seen.attempts.iter().filter(|a| a.ended.is_none());
                    let sit = w.seen.sit.filter(|_| w.seen.sit_results == 0);
                    let expected: BTreeSet<_> = waiting
                        .copied()
                        .chain(attempts.map(|a| a.id))
                        .chain(sit)
                        .collect();
                    match lost {
                        Some((ids, _)) => {
                            w.open() && ids.into_keys().collect::<BTreeSet<_>>() == expected
                        }
                        None => !w.open(),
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
            Property::always(
                "the region it names is the one that has the avatar",
                |_, w: &World| {
                    if !w.open() || w.attempt_is_open() || w.seen.logging_out {
                        return true;
                    }
                    if w.stayed_on_a_late_refusal() {
                        return w.viewer.region() == Some(REGION);
                    }
                    let name = match w.holder {
                        Place::Old => REGION,
                        Place::New => NEXT_REGION,
                    };
                    w.viewer.region() == Some(name)
                        && w.viewer.circuit() == w.circuits.get(&w.holder).copied()
                },
            ),
            Property::always(
                "who is nearby comes from the region that admitted the avatar",
                |_, w: &World| {
                    if !w.open() || w.seen.logging_out {
                        return w.viewer.residence().is_none();
                    }
                    let place = match w.result() {
                        Some(Ok(_)) => Place::New,
                        _ => Place::Old,
                    };
                    match w.viewer.residence() {
                        Some(circuit) => Some(&circuit) == w.circuits.get(&place),
                        None => w.attempt_is_open() && w.old.logged_out,
                    }
                },
            ),
            Property::always(
                "two circuits exist only during a move or logout",
                |_, w: &World| {
                    let held = w
                        .circuits
                        .values()
                        .filter(|circuit| w.viewer.holds(**circuit));
                    held.count() < 2 || w.attempt_is_open() || w.seen.logging_out
                },
            ),
            Property::always(
                "a request to sit gets one result before the old region is asked",
                |_, w: &World| {
                    let due = !w.seen.asks.is_empty() || !w.open();
                    w.seen.sit_results <= 1
                        && (w.seen.sit.is_none() || !due || w.seen.sit_results == 1)
                },
            ),
            Property::always("nothing is asked without an attempt", |_, w: &World| {
                !w.seen.stray_requests
            }),
            Property::always(
                "a refusal of an earlier attempt does not end this one",
                |_, w: &World| {
                    let last = w.seen.attempts.len();
                    let ended = w
                        .seen
                        .attempts
                        .last()
                        .and_then(|a| Some((a.asked_at, a.ended.as_ref()?)));
                    !matches!(ended, Some((asked_at, (at, Err(TeleportFailure::Refused(_)))))
                    if *at < asked_at + LIMIT && !w.seen.refused_attempts.contains(&last))
                },
            ),
            Property::always(
                "logout is confirmed only by the region that has the avatar",
                |_, w: &World| {
                    let region = match w.holder {
                        Place::Old => &w.old,
                        Place::New => &w.new,
                    };
                    w.seen.closed != [CloseReason::LoggedOut]
                        || region
                            .reliable_messages
                            .contains(&Message::LogoutRequest { agent: agent(1) })
                },
            ),
            Property::sometimes("the avatar arrives", |_, w: &World| {
                w.result().is_some_and(Result::is_ok)
            }),
            Property::sometimes("the region refuses", |_, w: &World| {
                matches!(w.result(), Some(Err(TeleportFailure::Refused(_))))
            }),
            Property::sometimes("a request goes unanswered", |_, w: &World| {
                w.result() == Some(&Err(TeleportFailure::NoAnswer))
            }),
            Property::sometimes("the new region never answers", |_, w: &World| {
                w.result() == Some(&Err(TeleportFailure::Unreachable))
            }),
            Property::sometimes(
                "an unconfirmed admission ends the session",
                |_, w: &World| w.holder == Place::New && w.seen.closed == [CloseReason::TimedOut],
            ),
        ];
        if self.viewer_chats > 0 {
            properties.push(Property::sometimes(
                "a chat the old region heard is unconfirmed after the move",
                |_, w: &World| {
                    w.result().is_some_and(Result::is_ok)
                        && w.seen.acknowledged.is_empty()
                        && w.seen.settled.len() == 1
                        && w.chats_heard() == 1
                },
            ));
        }
        if self.answers {
            properties.extend([
                Property::always(
                    "an answer is never heard in a region it does not name",
                    |_, w: &World| !w.new.reliable_messages.contains(&chat_out(1, "ha")),
                ),
                Property::always(
                    "an answer comes back only once its region is left for good",
                    |_, w: &World| {
                        !w.seen.answer_refused
                            || w.old.logged_out
                            || w.result().is_some_and(Result::is_ok)
                    },
                ),
                Property::sometimes("an answer comes back after the move", |_, w: &World| {
                    w.seen.answer_refused && w.result().is_some_and(Result::is_ok)
                }),
                Property::sometimes("an answer is heard after a refused move", |_, w: &World| {
                    matches!(w.result(), Some(Err(TeleportFailure::Refused(_))))
                        && !w.seen.acknowledged.is_empty()
                }),
            ]);
        }
        if self.old_region_closes {
            properties.extend([
                Property::sometimes(
                    "the avatar arrives after the old region closed",
                    |_, w: &World| w.old.logged_out && w.result().is_some_and(Result::is_ok),
                ),
                Property::sometimes("both regions are lost halfway", |_, w: &World| {
                    w.old.logged_out && w.seen.closed == [CloseReason::Unreachable]
                }),
            ]);
        }
        if self.log_out {
            properties.extend([
                Property::sometimes("both regions confirm a logout halfway", |_, w: &World| {
                    w.holder == Place::New
                        && w.seen.closed == [CloseReason::LoggedOut]
                        && w.result() == Some(&Err(TeleportFailure::Closed))
                }),
                Property::sometimes("a logout halfway stays unconfirmed", |_, w: &World| {
                    w.granted
                        && w.seen.closed == [CloseReason::LogoutUnconfirmed]
                        && w.result() == Some(&Err(TeleportFailure::Closed))
                }),
            ]);
        }
        properties
    }
}

const ONE_ATTEMPT: Limits = Limits {
    attempts: 1,
    asked: false,
    unanswered: 0,
    viewer_chats: 0,
    answers: false,
    region_chats: 0,
    log_out: false,
    old_region_closes: false,
    copies_of_a_refusal: 1,
    waits: 0,
    asks_to_sit: false,
};

#[test]
fn a_teleport_settles_chat_once() {
    check(
        "teleport with chat",
        MOST_STEPS,
        Limits {
            viewer_chats: 1,
            region_chats: 1,
            ..ONE_ATTEMPT
        },
    );
}

#[test]
fn an_answer_stays_in_the_region_it_names() {
    check(
        "teleport with an answer",
        MOST_STEPS,
        Limits {
            viewer_chats: 1,
            answers: true,
            old_region_closes: true,
            asked: true,
            waits: 1,
            ..ONE_ATTEMPT
        },
    );
}

#[test]
fn a_teleport_ends_a_waiting_request_to_sit() {
    check(
        "teleport while asking to sit",
        MOST_STEPS,
        Limits {
            asks_to_sit: true,
            ..ONE_ATTEMPT
        },
    );
}

#[test]
fn a_teleport_survives_losing_the_old_region() {
    check(
        "teleport with a closing region",
        MOST_STEPS,
        Limits {
            viewer_chats: 1,
            region_chats: 1,
            old_region_closes: true,
            asked: true,
            waits: 1,
            ..ONE_ATTEMPT
        },
    );
}

#[test]
fn a_teleport_and_a_logout_can_cross() {
    check(
        "teleport with logout",
        MOST_STEPS,
        Limits {
            viewer_chats: 1,
            log_out: true,
            asked: true,
            waits: 1,
            ..ONE_ATTEMPT
        },
    );
}

#[test]
fn a_late_answer_does_not_disturb_the_next_teleport() {
    check(
        "second teleport",
        MOST_STEPS,
        Limits {
            attempts: 2,
            asked: true,
            unanswered: 1,
            copies_of_a_refusal: 2,
            waits: 1,
            ..ONE_ATTEMPT
        },
    );
}

#[test]
fn a_late_refusal_does_not_disturb_any_later_teleport() {
    check(
        "third teleport",
        MOST_STEPS,
        Limits {
            attempts: 3,
            asked: true,
            unanswered: 2,
            copies_of_a_refusal: 2,
            waits: 1,
            ..ONE_ATTEMPT
        },
    );
}
