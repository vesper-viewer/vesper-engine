// SPDX-License-Identifier: MPL-2.0

use super::simulator::{Simulator, chat_in, chat_out, pass};
use crate::{CloseReason, Event, Message, Outcomes, Packet, SendId, Session};
use stateright::{Checker, HasDiscoveries, Model, Property};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    hash::{Hash, Hasher},
    time::Duration,
};

const SETTLE: Duration = Duration::from_secs(4);
const LOGOUT_REPLY: Duration = Duration::from_secs(5);
const MOST_STEPS: usize = 5_000_000;

struct Limits {
    start_active: bool,
    logins: u8,
    viewer_chats: usize,
    chat_check: bool,
    region_chats: usize,
    region_resends: usize,
    log_out_of_first_login: bool,
    region_closes: bool,
    max_deliveries: u8,
    until: Duration,
}

#[derive(Clone, PartialEq)]
enum Action {
    StartLogin,
    LoginSucceeds,
    LoginFails,
    LogOut,
    ViewerChats,
    RegionChats,
    RegionResends(u32),
    ReachesRegion(Vec<u8>),
    ReachesViewer(Vec<u8>),
    RegionCloses,
    WaitForDeadline,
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
            Self::RegionResends(sequence) => write!(f, "region resends #{sequence}"),
            Self::StartLogin => f.write_str("start login"),
            Self::LoginSucceeds => f.write_str("login succeeds"),
            Self::LoginFails => f.write_str("login fails"),
            Self::LogOut => f.write_str("log out"),
            Self::ViewerChats => f.write_str("viewer sends \"ha\""),
            Self::RegionChats => f.write_str("region sends \"ha\""),
            Self::RegionCloses => f.write_str("region closes the circuit"),
            Self::WaitForDeadline => f.write_str("wait for the next deadline"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Login {
    #[default]
    None,
    Pending,
    Online,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct World {
    viewer: Session,
    outcomes: Outcomes<()>,
    now: Duration,
    region: Simulator,
    to_region: BTreeMap<Vec<u8>, u8>,
    to_viewer: BTreeMap<Vec<u8>, u8>,
    region_resends: usize,
    logins: u8,
    seen: CurrentLogin,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct CurrentLogin {
    login: Login,
    log_out_at: Option<Duration>,
    cancelled: bool,
    movement_sent: bool,
    logout_sent_at: Option<Duration>,
    logout_reply_received: bool,
    active: bool,
    greeted: bool,
    moved: bool,
    acknowledged: BTreeMap<SendId, u8>,
    unconfirmed: BTreeMap<SendId, u8>,
    sends: BTreeSet<SendId>,
    chat_packets: usize,
    region_chats: BTreeSet<u32>,
    chats_arrived: BTreeSet<u32>,
    chats_shown: usize,
    closed: Option<CloseReason>,
    overlapped_login: bool,
    login_result_refused: bool,
    sent_while_offline: bool,
}

impl Hash for World {
    fn hash<H: Hasher>(&self, state: &mut H) {
        format!("{self:?}").hash(state);
    }
}

impl World {
    fn collect_viewer_output(&mut self, max_deliveries: u8) {
        let was_online = self.seen.login == Login::Online;
        while let Some((_, datagram)) = self.viewer.poll_transmit() {
            self.seen.sent_while_offline |= !was_online;
            match Packet::decode(&datagram).unwrap().message {
                Message::StartPingCheck { .. } => continue,
                Message::ChatFromViewer { .. } => self.seen.chat_packets += 1,
                Message::CompleteAgentMovement { .. } => self.seen.movement_sent = true,
                Message::LogoutRequest { .. } => {
                    self.seen.logout_sent_at.get_or_insert(self.now);
                }
                _ => {}
            }
            self.to_region
                .insert(without_ignored_fields(&datagram), max_deliveries);
        }
        while let Some(event) = self.viewer.poll_event() {
            match event {
                Event::Active => self.seen.active = true,
                Event::Acknowledged(id) => {
                    self.outcomes.settle(id);
                    *self.seen.acknowledged.entry(id).or_default() += 1;
                }
                Event::Unconfirmed(id) => {
                    self.outcomes.settle(id);
                    *self.seen.unconfirmed.entry(id).or_default() += 1;
                }
                Event::Message {
                    message: Message::ChatFromSimulator { .. },
                    ..
                } => self.seen.chats_shown += 1,
                Event::Message { .. }
                | Event::Presence { .. }
                | Event::Locations { .. }
                | Event::Objects { .. }
                | Event::Teleported { .. }
                | Event::Sat { .. }
                | Event::Stood => {}
                Event::Closed(reason) => {
                    self.outcomes.close(Some(reason.clone()));
                    self.seen.closed = Some(reason);
                    self.seen.login = Login::None;
                }
            }
        }
    }

    /// An offline `Session` holds no times, so each login can start its own clock.
    fn for_next_login(self) -> Self {
        Self {
            viewer: self.viewer,
            outcomes: self.outcomes,
            logins: self.logins + 1,
            seen: CurrentLogin {
                login: Login::Pending,
                overlapped_login: self.seen.login != Login::None,
                ..CurrentLogin::default()
            },
            ..Self::default()
        }
    }

    fn drop_traffic_to_closed_ends(&mut self) {
        if self.seen.login != Login::Online {
            self.to_viewer.clear();
        }
        if self.region.logged_out {
            self.to_region.clear();
        }
    }

    fn settled(&self) -> BTreeSet<SendId> {
        let outcomes = self
            .seen
            .acknowledged
            .keys()
            .chain(self.seen.unconfirmed.keys());
        outcomes.copied().collect()
    }

    fn region_heard(&self, wanted: fn(&Message) -> bool) -> usize {
        self.region
            .reliable_messages
            .iter()
            .filter(|m| wanted(m))
            .count()
    }

    fn chats_heard(&self) -> usize {
        self.region_heard(|message| matches!(message, Message::ChatFromViewer { .. }))
    }
}

pub fn without_ignored_fields(datagram: &[u8]) -> Vec<u8> {
    let mut packet = Packet::decode(datagram).unwrap();
    packet.resent = false;
    if matches!(packet.message, Message::PacketAck(_)) {
        packet.sequence = 0;
    }
    packet.encode().unwrap()
}

fn take(datagrams: &mut BTreeMap<Vec<u8>, u8>, datagram: &[u8]) {
    let copies = datagrams.get_mut(datagram).unwrap();
    *copies -= 1;
    if *copies == 0 {
        datagrams.remove(datagram);
    }
}

impl Model for Limits {
    type State = World;
    type Action = Action;

    fn init_states(&self) -> Vec<World> {
        let mut world = World::default();
        if self.start_active {
            for action in [Action::StartLogin, Action::LoginSucceeds] {
                world = self.next_state(&world, action).unwrap();
            }
            while let Some(datagram) = world.to_region.keys().next().cloned() {
                world = self
                    .next_state(&world, Action::ReachesRegion(datagram))
                    .unwrap();
                world
                    .to_region
                    .retain(|_, copies| *copies == self.max_deliveries);
                while let Some(datagram) = world.to_viewer.keys().next().cloned() {
                    world = self
                        .next_state(&world, Action::ReachesViewer(datagram))
                        .unwrap();
                    world
                        .to_viewer
                        .retain(|_, copies| *copies == self.max_deliveries);
                }
            }
            assert!(world.seen.active);
        }
        vec![world]
    }

    fn actions(&self, world: &World, actions: &mut Vec<Action>) {
        if world.logins < self.logins {
            actions.push(Action::StartLogin);
        }
        if world.seen.login == Login::Pending {
            actions.extend([Action::LoginSucceeds, Action::LoginFails]);
        }
        if self.log_out_of_first_login
            && world.logins == 1
            && world.seen.log_out_at.is_none()
            && world.seen.login != Login::None
        {
            actions.push(Action::LogOut);
        }
        if world.seen.sends.len() < self.viewer_chats {
            actions.push(Action::ViewerChats);
        }
        let region_is_open = world.region.agent.is_some() && !world.region.logged_out;
        if region_is_open && world.seen.region_chats.len() < self.region_chats {
            actions.push(Action::RegionChats);
        }
        if region_is_open && self.region_closes {
            actions.push(Action::RegionCloses);
        }
        if region_is_open && world.region_resends < self.region_resends {
            actions.extend(
                world
                    .region
                    .unacknowledged
                    .keys()
                    .copied()
                    .map(Action::RegionResends),
            );
        }
        actions.extend(world.to_region.keys().cloned().map(Action::ReachesRegion));
        actions.extend(world.to_viewer.keys().cloned().map(Action::ReachesViewer));
        if world.viewer.deadline().is_some() {
            actions.push(Action::WaitForDeadline);
        }
    }

    fn next_state(&self, world: &World, action: Action) -> Option<World> {
        let mut world = world.clone();
        match action {
            Action::StartLogin => {
                world.viewer.start_login().ok()?;
                world = world.for_next_login();
            }
            Action::LoginSucceeds => {
                world.seen.login = Login::Online;
                world.outcomes.open(world.seen.cancelled);
                let pass = pass(world.logins);
                world.seen.login_result_refused = if self.chat_check {
                    world.viewer.login_succeeded_with_cleanup(pass, world.now)
                } else {
                    world.viewer.login_succeeded(pass, world.now)
                }
                .is_err();
            }
            Action::LoginFails => {
                world.seen.login_result_refused = world.viewer.login_failed().is_err();
                world.seen.login = Login::None;
            }
            Action::LogOut => {
                world.seen.cancelled = !world.seen.active;
                world.seen.log_out_at = Some(world.now);
                world.outcomes.log_out();
                world.viewer.log_out(world.now);
            }
            Action::ViewerChats => {
                let chat = chat_out(world.logins, "ha");
                let id = if self.chat_check {
                    world.viewer.send_once(chat, world.now)
                } else {
                    world.viewer.send(chat, world.now)
                };
                let id = id.ok()?;
                world.outcomes.accepted(id, ());
                world.seen.sends.insert(id);
            }
            Action::RegionChats => {
                let datagram = world.region.send(chat_in("ha"));
                let sequence = Packet::decode(&datagram).unwrap().sequence;
                world.seen.region_chats.insert(sequence);
                world.to_viewer.insert(datagram, self.max_deliveries);
            }
            Action::RegionCloses => {
                let datagram = world.region.send(Message::CloseCircuit);
                world.region.logged_out = true;
                world.to_viewer.insert(datagram, self.max_deliveries);
            }
            Action::RegionResends(sequence) => {
                world.region_resends += 1;
                world.to_viewer.insert(
                    without_ignored_fields(&world.region.resend(sequence)),
                    self.max_deliveries,
                );
            }
            Action::ReachesRegion(datagram) => {
                take(&mut world.to_region, &datagram);
                for reply in world.region.receive(&datagram) {
                    world.to_viewer.insert(reply, self.max_deliveries);
                }
            }
            Action::ReachesViewer(datagram) => {
                take(&mut world.to_viewer, &datagram);
                if world.seen.login == Login::Online {
                    let packet = Packet::decode(&datagram).unwrap();
                    match packet.message {
                        Message::LogoutReply { agent, .. } if agent == pass(world.logins).agent => {
                            world.seen.logout_reply_received = true;
                        }
                        Message::RegionHandshake(_) => world.seen.greeted = true,
                        Message::AgentMovementComplete { .. } => world.seen.moved = true,
                        Message::ChatFromSimulator { .. } => {
                            world.seen.chats_arrived.insert(packet.sequence);
                        }
                        _ => {}
                    }
                }
                let circuit = world.viewer.circuit().unwrap_or_default();
                world.viewer.receive(circuit, &datagram, world.now).unwrap();
            }
            Action::WaitForDeadline => {
                world.now = world.viewer.deadline()?;
                world.viewer.tick(world.now);
            }
        }
        world.collect_viewer_output(self.max_deliveries);
        world.drop_traffic_to_closed_ends();
        Some(world)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        let mut properties = vec![
            Property::always(
                "each send gets one outcome before the session closes",
                |_, w: &World| {
                    let outcomes = w
                        .seen
                        .acknowledged
                        .values()
                        .chain(w.seen.unconfirmed.values());
                    let settled = w.settled();
                    outcomes.map(|times| usize::from(*times)).sum::<usize>() == settled.len()
                        && settled.is_subset(&w.seen.sends)
                        && (w.seen.closed.is_none() || settled == w.seen.sends)
                },
            ),
            Property::always(
                "losing the session settles the remaining sends and closes once",
                |_, w: &World| {
                    let mut outcomes = w.outcomes.clone();
                    let lost = outcomes.close(None).map(|(sends, reason)| {
                        (sends.into_keys().collect::<BTreeSet<_>>(), reason)
                    });
                    let expected = (w.seen.login == Login::Online).then(|| {
                        let reason = if w.seen.log_out_at.is_some() {
                            CloseReason::LogoutUnconfirmed
                        } else {
                            CloseReason::TimedOut
                        };
                        (&w.seen.sends - &w.settled(), reason)
                    });
                    lost == expected && outcomes.close(None).is_none()
                },
            ),
            Property::always(
                "the region hears a send at most once, and always if acknowledged",
                |_, w: &World| {
                    (w.seen.acknowledged.len()..=w.seen.sends.len()).contains(&w.chats_heard())
                },
            ),
            Property::always(
                "each chat that arrives is shown once, and only then acknowledged",
                |_, w: &World| {
                    w.seen.chats_shown == w.seen.chats_arrived.len()
                        && w.region
                            .acknowledged
                            .intersection(&w.seen.region_chats)
                            .all(|sequence| w.seen.chats_arrived.contains(sequence))
                },
            ),
            Property::always("an admitted avatar becomes active", |_, w: &World| {
                w.seen.active
                    || !(w.seen.greeted && w.seen.moved)
                    || w.seen.log_out_at.is_some()
                    || w.seen.logout_sent_at.is_some()
                    || w.seen.login != Login::Online
            }),
            Property::always(
                "only a pending, uncancelled login can answer a challenge",
                |_, w: &World| {
                    w.viewer.can_answer_challenge()
                        == (w.seen.login == Login::Pending && !w.seen.cancelled)
                },
            ),
            Property::always("one login or circuit exists at a time", |_, w: &World| {
                !w.seen.overlapped_login
                    && !w.seen.login_result_refused
                    && !w.seen.sent_while_offline
            }),
            Property::always(
                "lost acknowledgements never end an active session",
                |_, w: &World| !w.seen.active || w.seen.closed != Some(CloseReason::Unreachable),
            ),
            Property::always(
                "logout is sent only after every send settles",
                |_, w: &World| w.seen.logout_sent_at.is_none() || w.settled() == w.seen.sends,
            ),
            Property::always(
                "a cancelled login never becomes active or sends chat",
                |_, w: &World| !w.seen.cancelled || (!w.seen.active && w.seen.sends.is_empty()),
            ),
            Property::always(
                "cancelled sessions send movement for presence cleanup",
                |_, w: &World| {
                    !w.seen.cancelled || w.seen.logout_sent_at.is_none() || w.seen.movement_sent
                },
            ),
            Property::always(
                "an open session always has a later deadline",
                |_, w: &World| {
                    (w.seen.login == Login::Online) == w.viewer.deadline().is_some()
                        && w.viewer.deadline().is_none_or(|deadline| deadline > w.now)
                },
            ),
            Property::always(
                "a late success requests logout immediately",
                |_, w: &World| {
                    !w.seen.cancelled
                        || w.seen.login != Login::Online
                        || w.seen.logout_sent_at == w.seen.log_out_at
                },
            ),
            Property::always("logout is sent within four seconds", |_, w: &World| {
                w.seen.login != Login::Online
                    || w.seen.log_out_at.is_none_or(|at| {
                        w.seen
                            .logout_sent_at
                            .map_or(w.now < at + SETTLE, |sent| sent <= at + SETTLE)
                    })
            }),
            Property::always("only a matching reply confirms logout", |_, w: &World| {
                w.seen.closed != Some(CloseReason::LoggedOut) || w.seen.logout_reply_received
            }),
            Property::always(
                "the reply wait lasts at most five seconds",
                |_, w: &World| {
                    w.seen.login != Login::Online
                        || w.seen
                            .logout_sent_at
                            .is_none_or(|sent| w.now < sent + LOGOUT_REPLY)
                },
            ),
        ];
        if self.chat_check {
            properties.push(Property::always(
                "one datagram per accepted single send",
                |_, w: &World| w.seen.chat_packets == w.seen.sends.len(),
            ));
        }
        if self.chat_check && !self.start_active {
            properties.extend([
                Property::always(
                    "a failed chat entry requests logout before closing",
                    |_, w: &World| {
                        w.seen.active || w.seen.closed.is_none() || w.seen.logout_sent_at.is_some()
                    },
                ),
                Property::always(
                    "automatic logout preserves the entry failure",
                    |_, w: &World| w.viewer.entry_failed() == w.seen.logout_sent_at.is_some(),
                ),
                Property::always(
                    "late entry replies cannot activate chat after automatic logout",
                    |_, w: &World| w.seen.logout_sent_at.is_none() || !w.seen.active,
                ),
                Property::sometimes(
                    "a region can confirm cleanup without chat becoming active",
                    |_, w: &World| !w.seen.active && w.seen.closed == Some(CloseReason::LoggedOut),
                ),
                Property::sometimes(
                    "an unanswered entry and logout finish within nine seconds",
                    |_, w: &World| {
                        w.region.agent.is_none()
                            && w.seen.closed == Some(CloseReason::LogoutUnconfirmed)
                    },
                ),
            ]);
        }
        if self.viewer_chats > 0 {
            properties.extend([
                Property::sometimes(
                    "every send is acknowledged",
                    |limits: &Limits, w: &World| w.seen.acknowledged.len() == limits.viewer_chats,
                ),
                Property::sometimes("a send arrives without confirmation", |_, w: &World| {
                    !w.seen.unconfirmed.is_empty() && w.chats_heard() == w.seen.sends.len()
                }),
            ]);
        }
        if self.region_chats > 0 {
            properties.push(Property::sometimes(
                "every region chat is shown",
                |limits: &Limits, w: &World| w.seen.chats_shown == limits.region_chats,
            ));
        }
        if self.log_out_of_first_login {
            properties.extend([
                Property::sometimes("logout is confirmed", |_, w: &World| {
                    w.seen.closed == Some(CloseReason::LoggedOut)
                }),
                Property::sometimes("logout goes unanswered", |_, w: &World| {
                    w.seen.closed == Some(CloseReason::LogoutUnconfirmed)
                }),
            ]);
        }
        if self.logins > 1 {
            properties.extend([
                Property::sometimes("a cancelled login logs out", |_, w: &World| {
                    w.seen.cancelled && w.seen.closed == Some(CloseReason::LoggedOut)
                }),
                Property::sometimes(
                    "the last login becomes active",
                    |limits: &Limits, w: &World| w.logins == limits.logins && w.seen.active,
                ),
            ]);
        }
        properties
    }

    fn within_boundary(&self, world: &World) -> bool {
        world.now <= self.until
    }
}

/// A search keeps every state in memory, so one that takes more than `most_steps` is stopped.
pub(super) fn check<M>(name: &str, most_steps: usize, limits: M)
where
    M: Model + Send + Sync + 'static,
    M::State: Clone + fmt::Debug + Hash + PartialEq + Send + Sync,
    M::Action: Clone + fmt::Debug + PartialEq + Send + Sync,
{
    let checker = limits
        .checker()
        .threads(std::thread::available_parallelism().map_or(1, usize::from))
        .finish_when(HasDiscoveries::AnyFailures)
        .target_state_count(most_steps)
        .spawn_bfs()
        .join();
    println!(
        "{name}: {} states, {} steps, depth {}",
        checker.unique_state_count(),
        checker.state_count(),
        checker.max_depth()
    );
    assert!(
        checker.state_count() < most_steps,
        "{name} is too large, so it was stopped to protect the memory. Lower its limits."
    );
    checker.assert_properties();
}

#[test]
fn sends_survive_loss_repeats_and_reordering() {
    check(
        "sends",
        MOST_STEPS,
        Limits {
            start_active: true,
            logins: 1,
            chat_check: false,
            viewer_chats: 2,
            region_chats: 0,
            region_resends: 0,
            log_out_of_first_login: false,
            region_closes: false,
            max_deliveries: 2,
            until: Duration::from_secs(5),
        },
    );
}

#[test]
fn incoming_chat_survives_loss_repeats_and_reordering() {
    check(
        "incoming",
        MOST_STEPS,
        Limits {
            start_active: true,
            logins: 1,
            chat_check: false,
            viewer_chats: 0,
            region_chats: 2,
            region_resends: 2,
            log_out_of_first_login: false,
            region_closes: false,
            max_deliveries: 2,
            until: Duration::from_secs(1),
        },
    );
}

#[test]
fn logout_settles_sends_first() {
    check(
        "logout",
        MOST_STEPS,
        Limits {
            start_active: true,
            logins: 1,
            chat_check: false,
            viewer_chats: 1,
            region_chats: 1,
            region_resends: 0,
            log_out_of_first_login: true,
            region_closes: true,
            max_deliveries: 2,
            until: Duration::from_secs(10),
        },
    );
}

#[test]
fn logins_never_overlap() {
    check(
        "logins",
        MOST_STEPS,
        Limits {
            start_active: false,
            logins: 2,
            chat_check: false,
            viewer_chats: 0,
            region_chats: 0,
            region_resends: 0,
            log_out_of_first_login: true,
            region_closes: false,
            max_deliveries: 1,
            until: Duration::from_secs(5),
        },
    );
}

#[test]
fn single_send_settles_without_retransmission() {
    check(
        "single send",
        MOST_STEPS,
        Limits {
            start_active: true,
            logins: 1,
            viewer_chats: 1,
            chat_check: true,
            region_chats: 0,
            region_resends: 0,
            log_out_of_first_login: true,
            region_closes: true,
            max_deliveries: 2,
            until: Duration::from_secs(10),
        },
    );
}

#[test]
fn failed_chat_entry_keeps_the_grant_until_logout() {
    check(
        "chat entry",
        MOST_STEPS,
        Limits {
            start_active: false,
            logins: 1,
            viewer_chats: 0,
            chat_check: true,
            region_chats: 0,
            region_resends: 0,
            log_out_of_first_login: false,
            region_closes: false,
            max_deliveries: 1,
            until: Duration::from_secs(9),
        },
    );
}
