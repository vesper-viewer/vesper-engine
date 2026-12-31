// SPDX-License-Identifier: MPL-2.0
mod own_avatar;
mod posture;
mod teleport;
#[cfg(test)]
mod tests;

use crate::{
    AgentData, Alert, AnnouncedObject, CoarseLocations, Error, MapBlock, Message, Packet,
    SceneObject, Uuid,
    circuit::{Circuit, Purpose, Receipt},
    message::{KILL_OBJECT, OBJECT_UPDATE, OBJECT_UPDATE_CACHED, OBJECT_UPDATE_COMPRESSED},
};
pub use own_avatar::AvatarReports;
use own_avatar::OwnAvatar;
use posture::Posture;
pub use posture::{Seated, SitFailure};
use std::{collections::VecDeque, time::Duration};
pub use teleport::TeleportFailure;
use teleport::{Journey, without_addresses};

/// OpenSimulator drops a silent client after this time (`AckTimeout`). LibreMetaverse allows as
/// long for a region's handshake (`LoginTimeout`).
const CIRCUIT_TIMEOUT: Duration = Duration::from_secs(60);
const SEND_GRACE: Duration = Duration::from_secs(4);
/// LibreMetaverse's `LogoutTimeout`.
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(5);
const DISABLE_SIMULATOR: u32 = 0xffff_0098;

/// The part of a successful login that opens a circuit. It is consumed by the session that uses it.
#[derive(Debug, PartialEq, Eq)]
pub struct SessionPass {
    pub agent: AgentData,
    pub circuit_code: u32,
}

/// Names one send, capability request, teleport or request to sit. Never reused by the same [`Session`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SendId(u64);

/// Names one connection to one region. Never reused by the same [`Session`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CircuitId(u32);

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The avatar is in the region. [`Session::send`] works from here until
    /// logout or [`Event::Closed`].
    Active,
    /// A message from the simulator of this circuit, in arrival order. Packets can arrive out of
    /// order. A repeated packet gives one message, unless at least 155 seconds pass between two
    /// copies.
    Message {
        circuit: CircuitId,
        message: Message,
    },
    /// Compare positions within one circuit only, separately for each avatar.
    Presence {
        circuit: CircuitId,
        position: i64,
        online: bool,
        avatars: Vec<crate::Uuid>,
    },
    /// Where the avatars in the region of this circuit are. The position orders these reports as it
    /// does for [`Presence`](Self::Presence). None arrives once logout has begun. During a
    /// teleport either region can report, so compare the circuit with
    /// [`Session::residence`].
    Locations {
        circuit: CircuitId,
        position: i64,
        locations: CoarseLocations,
    },
    /// The region of this circuit said something about its objects. The position orders these
    /// reports as it does for [`Presence`](Self::Presence). None arrives once logout has begun.
    Objects {
        circuit: CircuitId,
        position: i64,
        report: ObjectReport,
    },
    /// The simulator received this send. It says nothing about the recipient.
    Acknowledged(SendId),
    /// No acknowledgement arrived for this send. The message may have.
    Unconfirmed(SendId),
    /// The one result of a [`Session::teleport`]. On success it carries the name of the region
    /// the avatar is in now. Otherwise the avatar stays where it was, unless
    /// [`Event::Closed`] follows.
    Teleported {
        request: SendId,
        result: Result<String, TeleportFailure>,
    },
    /// The one result of a [`Session::sit`].
    Sat {
        request: SendId,
        result: Result<Seated, SitFailure>,
    },
    /// The avatar no longer sits where the last successful [`Event::Sat`] put it. It may sit
    /// elsewhere. Arriving in another region ends the seat too, without this event.
    Stood,
    /// The session ended. Every send, teleport and request to sit has had its outcome by now.
    Closed(CloseReason),
}

/// Objects are named by the region's own numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjectReport {
    Described(Vec<SceneObject>),
    /// The region did not describe these, or not readably.
    Announced(Vec<AnnouncedObject>),
    Removed(Vec<u32>),
    /// The region reported objects, but not even their numbers could be read.
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// The simulator replied to the logout request for this agent and session.
    LoggedOut,
    /// No answer to the logout arrived. The grid may keep the avatar online for a while.
    LogoutUnconfirmed,
    /// The simulator did not acknowledge the circuit code or the request to enter the region.
    Unreachable,
    /// No readable packet arrived for a minute, or the region did not admit the avatar in that time.
    TimedOut,
    Kicked(String),
    ClosedBySimulator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    /// A login or session is already under way.
    Busy,
    /// A login result arrived with no login under way.
    NoLogin,
    /// Sending works only between [`Event::Active`] and logout or [`Event::Closed`], and not
    /// while the avatar is between two regions.
    NotActive,
    /// The avatar has left the region this send was only for, or the session with it has ended.
    /// Nothing was sent. Coming back opens another circuit, so this answer never changes.
    LeftRegion,
    /// One teleport at a time.
    TeleportUnderWay,
    /// One request to sit at a time. After one that the region did not answer, the next has to
    /// wait for the 30 seconds in which that answer can still arrive.
    SitUnderWay,
    /// The session sends this message itself.
    Reserved,
    Packet(Error),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => f.write_str("a login or session is already under way"),
            Self::NoLogin => f.write_str("no login is under way"),
            Self::NotActive => f.write_str("the session is not active"),
            Self::LeftRegion => f.write_str("the avatar has left that region"),
            Self::TeleportUnderWay => f.write_str("a teleport is already under way"),
            Self::SitUnderWay => f.write_str("an earlier request to sit can still be answered"),
            Self::Reserved => f.write_str("the session sends this message itself"),
            Self::Packet(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SessionError {}

/// One avatar's session, from login to logout. It holds at most one login or circuit at a time,
/// except that a [teleport](Self::teleport) holds the old region's circuit until the avatar has
/// arrived in the new one.
///
/// The caller does the I/O. After each call, send every datagram from [`poll_transmit`], then
/// handle every event from [`poll_event`]. Call [`tick`] at [`deadline`]. If a datagram is ready
/// when the deadline is due, tick first except when [silence alone would close active chat](Self::idle_timeout_due).
/// In that case read queued simulator input before ticking. Open a new socket for each circuit and read only
/// datagrams from that simulator's address. A caller that never teleports has one circuit.
///
/// `now` is the time since any fixed moment, from a clock that never goes back and keeps counting
/// while the device sleeps.
///
/// ```no_run
/// # use std::{io::ErrorKind, net::UdpSocket, time::Instant};
/// # use vesper_proto::{Session, SessionPass};
/// # fn run(
/// #     mut session: Session,
/// #     socket: UdpSocket,
/// #     pass: SessionPass,
/// #     clock: Instant,
/// # ) -> Result<(), Box<dyn std::error::Error>> {
/// session.start_login()?;
/// // Request the login here, then connect the socket to the simulator.
/// session.login_succeeded(pass, clock.elapsed())?;
/// let circuit = session.circuit().expect("login succeeded");
/// let mut buffer = [0; 65_536];
/// let mut pending = None;
/// let mut queued = 0;
/// loop {
///     while let Some((_, datagram)) = session.poll_transmit() {
///         socket.send(&datagram)?;
///     }
///     while let Some(event) = session.poll_event() {
///         println!("{event:?}");
///     }
///     let Some(deadline) = session.deadline() else {
///         return Ok(());
///     };
///     let now = clock.elapsed();
///     // Check the socket even if we were suspended before the blocking read.
///     // Limit the drain so unreadable datagrams cannot defer the timeout forever.
///     let drain = session.idle_timeout_due(now) && queued < 64;
///     if drain && pending.is_none() {
///         socket.set_nonblocking(true)?;
///         let result = socket.recv(&mut buffer);
///         socket.set_nonblocking(false)?;
///         match result {
///             Ok(length) => pending = Some(length),
///             Err(e) if e.kind() == ErrorKind::WouldBlock => {}
///             Err(e) => return Err(e.into()),
///         }
///     }
///     if now >= deadline && !(drain && pending.is_some()) {
///         session.tick(now);
///     } else if let Some(length) = pending.take() {
///         queued += 1;
///         if let Err(error) = session.receive(circuit, &buffer[..length], now) {
///             eprintln!("ignored a datagram: {error}");
///         }
///     } else {
///         queued = 0;
///         socket.set_read_timeout(Some(deadline - now))?;
///         match socket.recv(&mut buffer) {
///             Ok(length) => pending = Some(length),
///             Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {}
///             Err(e) => return Err(e.into()),
///         }
///     }
/// }
/// # }
/// ```
///
/// [`poll_transmit`]: Self::poll_transmit
/// [`poll_event`]: Self::poll_event
/// [`tick`]: Self::tick
/// [`deadline`]: Self::deadline
#[derive(Default)]
#[cfg_attr(test, derive(Clone, Debug, PartialEq))]
pub struct Session {
    phase: Phase,
    entry_failed: bool,
    farewell: VecDeque<(CircuitId, Vec<u8>)>,
    events: VecDeque<Event>,
    sends: u64,
    circuits: u32,
    reports_own_avatar: bool,
}

#[cfg(not(test))]
impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Session([hidden])")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Offline,
    LoggingIn {
        cancelled: bool,
    },
    Online(Box<Online>),
}

#[derive(Clone, Debug, PartialEq)]
struct Online {
    /// Sends use this circuit once it is active.
    here: Connection,
    /// The region the avatar is leaving, until it has arrived.
    left: Option<Connection>,
    journey: Option<Journey>,
    /// Until then, a refusal may answer an earlier teleport request.
    doubt_refusals_until: Duration,
    logout_unconfirmed: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Connection {
    id: CircuitId,
    region: Option<String>,
    region_id: Uuid,
    agent: AgentData,
    circuit_code: u32,
    circuit: Circuit,
    stage: Stage,
    posture: Posture,
    own_avatar: OwnAvatar,
    cleanup_on_entry_failure: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    /// The region can greet the avatar before the acknowledgement of the circuit code arrives.
    Opening {
        greeted: bool,
    },
    Entering {
        moved: bool,
        greeted: bool,
        deadline: Duration,
    },
    Active,
    /// Logout waits for earlier packets, because the simulator drops the circuit once it logs out.
    Finishing {
        deadline: Duration,
    },
    LoggingOut {
        deadline: Duration,
        cancelled: bool,
    },
}

/// What a message means for the session beyond its circuit.
enum Turn {
    Entered,
    Ended(CloseReason),
    Map(Vec<MapBlock>),
    TeleportFailed(String),
}

impl Session {
    pub fn new() -> Self {
        Self::default()
    }

    /// Claims the session before the login request is sent. Report its result with
    /// [`login_succeeded`](Self::login_succeeded) or [`login_failed`](Self::login_failed), even
    /// after [`log_out`](Self::log_out). Datagrams the previous session has not sent are dropped.
    pub fn start_login(&mut self) -> Result<(), SessionError> {
        if self.phase != Phase::Offline {
            return Err(SessionError::Busy);
        }
        self.farewell.clear();
        self.entry_failed = false;
        self.phase = Phase::LoggingIn { cancelled: false };
        Ok(())
    }

    /// True if region entry failed and started automatic logout. A later
    /// cancellation or logout reply cannot erase this result. Reset by the next login.
    pub fn entry_failed(&self) -> bool {
        self.entry_failed
    }

    /// A challenge may continue only the pending login, before cancellation.
    pub fn can_answer_challenge(&self) -> bool {
        matches!(self.phase, Phase::LoggingIn { cancelled: false })
    }

    pub fn login_failed(&mut self) -> Result<(), SessionError> {
        let Phase::LoggingIn { .. } = self.phase else {
            return Err(SessionError::NoLogin);
        };
        self.phase = Phase::Offline;
        Ok(())
    }

    /// Opens the circuit. A cancelled login completes movement for server cleanup and requests
    /// logout in the same batch, without becoming active.
    pub fn login_succeeded(
        &mut self,
        pass: SessionPass,
        now: Duration,
    ) -> Result<(), SessionError> {
        self.open(pass, now, false)
    }

    /// Like [`Self::login_succeeded`], but request bounded logout if the region
    /// never acknowledges the circuit or finishes admitting this avatar.
    pub fn login_succeeded_with_cleanup(
        &mut self,
        pass: SessionPass,
        now: Duration,
    ) -> Result<(), SessionError> {
        self.open(pass, now, true)
    }

    fn open(
        &mut self,
        pass: SessionPass,
        now: Duration,
        cleanup_on_entry_failure: bool,
    ) -> Result<(), SessionError> {
        let Phase::LoggingIn { cancelled } = self.phase else {
            return Err(SessionError::NoLogin);
        };
        let mut here = Connection::open(self.next_circuit(), pass, now);
        here.own_avatar.wanted = self.reports_own_avatar;
        here.cleanup_on_entry_failure = cleanup_on_entry_failure;
        if cancelled {
            here.request_logout(now);
        }
        self.phase = Phase::Online(Box::new(Online {
            here,
            left: None,
            journey: None,
            doubt_refusals_until: Duration::ZERO,
            logout_unconfirmed: false,
        }));
        Ok(())
    }

    fn next_circuit(&mut self) -> CircuitId {
        self.circuits += 1;
        CircuitId(self.circuits)
    }

    fn next_id(&mut self) -> SendId {
        let id = SendId(self.sends);
        self.sends += 1;
        id
    }

    /// The circuit that a login opened, or the one a teleport moved to.
    pub fn circuit(&self) -> Option<CircuitId> {
        match &self.phase {
            Phase::Online(online) => Some(online.here.id),
            _ => None,
        }
    }

    /// Whether datagrams on this circuit still matter. Once false, send what
    /// [`poll_transmit`](Self::poll_transmit) returns, then close its socket.
    pub fn holds(&self, circuit: CircuitId) -> bool {
        matches!(&self.phase, Phase::Online(online) if online.held().any(|c| c.id == circuit))
    }

    /// The name of the region the avatar is in. It changes when a teleport arrives. Nothing is
    /// certain if the old region closes before that.
    pub fn region(&self) -> Option<&str> {
        self.current()?.region.as_deref()
    }

    /// The ID of the region that [`region`](Self::region) names.
    pub fn region_id(&self) -> Option<Uuid> {
        let current = self.current()?;
        current.region.as_ref().map(|_| current.region_id)
    }

    /// The circuit of the region that has admitted the avatar, until logout begins. During a
    /// teleport this is still the region the avatar is leaving, or none once that region closes
    /// its circuit.
    pub fn residence(&self) -> Option<CircuitId> {
        let current = self.current()?;
        (current.stage == Stage::Active).then_some(current.id)
    }

    /// What an alert says, if it has one of these words. The words are in lowercase. Regions refuse
    /// with an alert, which does not say what it is about. `[hidden]` replaces anything that could
    /// be an address, a code or an ID.
    ///
    /// None if the alert is also about sitting while a request to sit is waiting.
    pub fn alert_about(&self, alert: &Alert, words: &[&str]) -> Option<String> {
        let current = self.current().filter(|_| alert.has_word(words))?;
        if current.may_refuse_to_sit(alert) {
            return None;
        }
        Some(without_addresses(&alert.message, current.circuit_code))
    }

    /// The lowercase words of a refusal that the program waits for from this region, besides one to
    /// sit. An alert that has one of them does not end a request to sit, because it could be about
    /// either. An empty list means that the program waits for none.
    pub fn expect_alert_about(&mut self, circuit: CircuitId, words: &'static [&'static str]) {
        if let Some(connection) = self.phase.connection(circuit) {
            connection.expect_alert_about(words);
        }
    }

    fn current(&self) -> Option<&Connection> {
        let Phase::Online(online) = &self.phase else {
            return None;
        };
        match &online.left {
            None if online.is_crossing() => None,
            left => Some(left.as_ref().unwrap_or(&online.here)),
        }
    }

    /// Waits up to four seconds for pending sends, then up to five for the logout reply.
    /// A cancelled login that succeeds queues circuit setup, movement and logout together.
    /// [`Event::Closed`] follows, unless a cancelled login fails.
    pub fn log_out(&mut self, now: Duration) {
        match &mut self.phase {
            Phase::Offline => {}
            Phase::LoggingIn { cancelled } => *cancelled = true,
            Phase::Online(_) => {
                self.leave_journey(now);
                let Phase::Online(online) = &mut self.phase else {
                    return;
                };
                for connection in online.held_mut() {
                    connection.fail_to_sit(SitFailure::Interrupted, &mut self.events, now);
                    connection.log_out(now);
                }
            }
        }
    }

    /// Sends a message reliably. Exactly one [`Event::Acknowledged`] or [`Event::Unconfirmed`]
    /// follows. Sending the same message again is a new send.
    pub fn send(&mut self, message: Message, now: Duration) -> Result<SendId, SessionError> {
        self.send_tracked(None, message, now, None)
    }

    /// Like [`send`](Self::send), but only into the region on this circuit. While a teleport is
    /// between regions this is [`SessionError::NotActive`], because the avatar may still stay.
    /// Once the session no longer [holds](Self::holds) the circuit it is
    /// [`SessionError::LeftRegion`].
    ///
    /// A packet belongs to one circuit from the moment this returns. A teleport that starts later
    /// never takes it along. It gets its outcome in the old region if the avatar stays there, and
    /// becomes unconfirmed when the avatar arrives elsewhere.
    pub fn send_in(
        &mut self,
        circuit: CircuitId,
        message: Message,
        now: Duration,
    ) -> Result<SendId, SessionError> {
        self.send_tracked(Some(circuit), message, now, None)
    }

    /// Request an acknowledgement but never transmit this message twice.
    /// An unanswered send becomes unconfirmed after the normal logout grace period.
    pub fn send_once(&mut self, message: Message, now: Duration) -> Result<SendId, SessionError> {
        self.send_tracked(None, message, now, Some(now + SEND_GRACE))
    }

    /// Like [`send_once`](Self::send_once), but only into one region, as [`send_in`](Self::send_in)
    /// does.
    pub fn send_once_in(
        &mut self,
        circuit: CircuitId,
        message: Message,
        now: Duration,
    ) -> Result<SendId, SessionError> {
        self.send_tracked(Some(circuit), message, now, Some(now + SEND_GRACE))
    }

    /// Allocate an ID for a capability request without queuing a UDP packet.
    /// The caller owns completion. This produces no session events or retries.
    pub fn capability_request(&mut self) -> Result<SendId, SessionError> {
        if !matches!(&self.phase, Phase::Online(o) if o.here.stage == Stage::Active) {
            return Err(SessionError::NotActive);
        }
        Ok(self.next_id())
    }

    fn send_tracked(
        &mut self,
        only: Option<CircuitId>,
        message: Message,
        now: Duration,
        no_retry_deadline: Option<Duration>,
    ) -> Result<SendId, SessionError> {
        if only.is_some_and(|circuit| !self.holds(circuit)) {
            return Err(SessionError::LeftRegion);
        }
        let Phase::Online(online) = &mut self.phase else {
            return Err(SessionError::NotActive);
        };
        let connection = &mut online.here;
        if connection.stage != Stage::Active || only.is_some_and(|only| only != connection.id) {
            return Err(SessionError::NotActive);
        }
        if matches!(
            message,
            Message::PacketAck(_)
                | Message::StartPingCheck { .. }
                | Message::CompletePingCheck { .. }
                | Message::UseCircuitCode { .. }
                | Message::CompleteAgentMovement { .. }
                | Message::RegionHandshakeReply { .. }
                | Message::LogoutRequest { .. }
                | Message::CloseCircuit
                | Message::MapNameRequest { .. }
                | Message::TeleportLocationRequest { .. }
                | Message::TeleportCancel(_)
                | Message::AgentRequestSit { .. }
                | Message::AgentSit(_)
                | Message::AgentUpdate { .. }
                | Message::AgentThrottle { .. }
        ) {
            return Err(SessionError::Reserved);
        }
        let id = SendId(self.sends);
        connection
            .circuit
            .send_reliable(message, Purpose::Send(id), now, no_retry_deadline)
            .map_err(SessionError::Packet)?;
        self.sends += 1;
        Ok(id)
    }

    /// Handles one datagram from a circuit's simulator. An unreadable one is only counted for
    /// [`avatar_reports`](Self::avatar_reports). One from a circuit the session no longer
    /// [holds](Self::holds) changes nothing.
    pub fn receive(
        &mut self,
        circuit: CircuitId,
        datagram: &[u8],
        now: Duration,
    ) -> Result<(), Error> {
        if !self.holds(circuit) {
            return Ok(());
        }
        let packet = Packet::decode(datagram).inspect_err(|_| {
            if let Some(connection) = self.phase.connection(circuit) {
                connection.own_avatar.hear_undecodable();
            }
        })?;
        self.expire_journey(now);
        self.expire_sit(now);
        let Some(connection) = self.phase.connection(circuit) else {
            return Ok(());
        };
        let (agent_id, sequence) = (connection.agent.agent_id, packet.sequence);
        let Receipt {
            acknowledged,
            new_message,
        } = connection.circuit.receive(packet, now);
        for purpose in acknowledged {
            match purpose {
                Purpose::OpenCircuit => connection.opened(now),
                Purpose::Send(id) => self.events.push_back(Event::Acknowledged(id)),
                Purpose::Sit => {
                    // OpenSimulator does not number its acknowledgements.
                    let position = match sequence {
                        0 => connection.circuit.newest_position() + 1,
                        _ => connection.circuit.position(sequence),
                    };
                    connection.posture.acknowledged(position);
                }
                Purpose::EnterRegion | Purpose::Teleport | Purpose::Other => {}
            }
        }
        if let Some(message) = &new_message {
            connection.own_avatar.hear(message);
        }
        let turn = new_message
            .and_then(|message| connection.handle(message, sequence, &mut self.events, now));
        match turn {
            Some(Turn::Entered) => self.entered(),
            Some(Turn::Ended(reason)) => self.end(circuit, reason, false, now),
            Some(Turn::Map(regions)) => self.found(&regions, now),
            Some(Turn::TeleportFailed(reason)) => {
                self.teleport_refused(circuit, agent_id, reason, now);
            }
            None => {}
        }
        if let Some(connection) = self.phase.connection(circuit) {
            connection.finish_if_settled(now);
        }
        Ok(())
    }

    /// A suspended reader may already have a reply or a kick waiting on the socket.
    /// Entry, pending logout and sign-out deadlines still take precedence over input.
    pub fn idle_timeout_due(&self, now: Duration) -> bool {
        matches!(&self.phase, Phase::Online(online)
            if online.held().any(|c| c.stage == Stage::Active && c.timeout() <= now))
    }

    /// Resends, pings and gives up as needed. Safe to call at any time.
    pub fn tick(&mut self, now: Duration) {
        self.expire_journey(now);
        self.expire_sit(now);
        self.phase.update_agents(now);
        let Phase::Online(online) = &self.phase else {
            return;
        };
        let held: Vec<_> = online.held().map(|connection| connection.id).collect();
        for circuit in held {
            self.tick_circuit(circuit, now);
        }
    }

    fn tick_circuit(&mut self, circuit: CircuitId, now: Duration) {
        let crossing = matches!(&self.phase, Phase::Online(online) if online.left.is_some());
        let Some(connection) = self.phase.connection(circuit) else {
            return;
        };
        let expire_sends = match connection.stage {
            Stage::Finishing { deadline } => deadline <= now,
            Stage::LoggingOut { deadline, .. } if deadline <= now => {
                return self.end(circuit, CloseReason::LogoutUnconfirmed, true, now);
            }
            Stage::Opening { .. } | Stage::Entering { .. }
                if connection.cleanup_on_entry_failure && connection.timeout() <= now =>
            {
                self.entry_failed = true;
                connection.request_logout(now);
                false
            }
            _ if connection.timeout() <= now => {
                return self.end(circuit, CloseReason::TimedOut, true, now);
            }
            _ => false,
        };
        let mut unreachable = false;
        for purpose in connection.circuit.resend_or_abandon(now, expire_sends) {
            match purpose {
                Purpose::OpenCircuit => {
                    unreachable = matches!(connection.stage, Stage::Opening { .. })
                }
                // Halfway through a teleport, the region may have admitted the avatar all the same.
                Purpose::EnterRegion => {
                    unreachable |= !crossing
                        && matches!(connection.stage, Stage::Entering { moved: false, .. });
                }
                Purpose::Send(id) => self.events.push_back(Event::Unconfirmed(id)),
                Purpose::Teleport | Purpose::Sit | Purpose::Other => {}
            }
        }
        connection.circuit.ping_if_due(now);
        if unreachable && connection.cleanup_on_entry_failure {
            self.entry_failed = true;
            connection.request_logout(now);
        } else if unreachable {
            self.end(circuit, CloseReason::Unreachable, true, now);
        } else {
            connection.finish_if_settled(now);
        }
    }

    /// When to call [`tick`](Self::tick) next. It can change after any call that takes the time.
    pub fn deadline(&self) -> Option<Duration> {
        let Phase::Online(online) = &self.phase else {
            return None;
        };
        online
            .held()
            .flat_map(|connection| {
                [
                    Some(connection.timeout()),
                    connection.circuit.deadline(),
                    connection.next_agent_update(),
                ]
            })
            .chain([
                online.journey.as_ref().map(Journey::deadline),
                online.here.posture.deadline(),
            ])
            .flatten()
            .min()
    }

    /// The next datagram to send and the circuit it belongs to, including the last ones of a
    /// circuit that has closed.
    pub fn poll_transmit(&mut self) -> Option<(CircuitId, Vec<u8>)> {
        if let Some(last) = self.farewell.pop_front() {
            return Some(last);
        }
        let Phase::Online(online) = &mut self.phase else {
            return None;
        };
        online
            .held_mut()
            .find_map(|c| c.circuit.poll_transmit().map(|datagram| (c.id, datagram)))
    }

    pub fn poll_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// The avatar was admitted to the region on the current circuit.
    fn entered(&mut self) {
        if !self.arrive() {
            self.events.push_back(Event::Active);
        }
    }

    /// One circuit is over. The session lasts as long as it holds another.
    fn end(
        &mut self,
        circuit: CircuitId,
        reason: CloseReason,
        tell_simulator: bool,
        now: Duration,
    ) {
        let Phase::Online(online) = &mut self.phase else {
            return;
        };
        if online.left.is_none() || matches!(reason, CloseReason::Kicked(_)) {
            return self.close(reason, tell_simulator);
        }
        if online.journey.is_some() && online.here.id == circuit {
            // Once the avatar asked to enter, only a refusal proves that it stayed.
            if matches!(online.here.stage, Stage::Opening { .. }) {
                self.fail_journey(TeleportFailure::Unreachable, now);
            }
            return;
        }
        online.logout_unconfirmed |= reason != CloseReason::LoggedOut;
        let mut ended = online.left.take().expect("checked above");
        if online.here.id == circuit {
            std::mem::swap(&mut online.here, &mut ended);
        }
        self.retire(ended, tell_simulator);
    }

    fn retire(&mut self, mut connection: Connection, tell_simulator: bool) {
        if tell_simulator {
            connection.circuit.send_unreliable(Message::CloseCircuit);
        }
        let last = std::iter::from_fn(|| connection.circuit.poll_transmit());
        self.farewell
            .extend(last.map(|datagram| (connection.id, datagram)));
        self.events.extend(connection.posture.interrupt());
        for purpose in connection.circuit.into_unacknowledged() {
            if let Purpose::Send(id) = purpose {
                self.events.push_back(Event::Unconfirmed(id));
            }
        }
    }

    fn close(&mut self, mut reason: CloseReason, tell_simulator: bool) {
        let Phase::Online(online) = std::mem::take(&mut self.phase) else {
            return;
        };
        if online.logout_unconfirmed && reason == CloseReason::LoggedOut {
            reason = CloseReason::LogoutUnconfirmed;
        }
        for connection in [Some(online.here), online.left].into_iter().flatten() {
            self.retire(connection, tell_simulator);
        }
        if let Some(journey) = online.journey {
            self.events
                .push_back(journey.result(Err(TeleportFailure::Closed)));
        }
        self.events.push_back(Event::Closed(reason));
    }
}

impl Phase {
    fn connection(&mut self, circuit: CircuitId) -> Option<&mut Connection> {
        match self {
            Self::Online(online) => online.held_mut().find(|c| c.id == circuit),
            _ => None,
        }
    }
}

impl Online {
    fn held(&self) -> impl Iterator<Item = &Connection> {
        std::iter::once(&self.here).chain(&self.left)
    }

    fn held_mut(&mut self) -> impl Iterator<Item = &mut Connection> {
        std::iter::once(&mut self.here).chain(&mut self.left)
    }
}

impl Connection {
    fn open(
        id: CircuitId,
        SessionPass {
            agent,
            circuit_code,
        }: SessionPass,
        now: Duration,
    ) -> Self {
        let mut connection = Self {
            id,
            region: None,
            region_id: Uuid::default(),
            agent,
            circuit_code,
            circuit: Circuit::new(now),
            stage: Stage::Opening { greeted: false },
            posture: Posture::default(),
            own_avatar: OwnAvatar::default(),
            cleanup_on_entry_failure: false,
        };
        connection.send_control(
            Message::UseCircuitCode {
                agent,
                circuit_code,
            },
            Purpose::OpenCircuit,
            now,
        );
        connection
    }

    fn send_control(&mut self, message: Message, purpose: Purpose, now: Duration) {
        self.circuit
            .send_reliable(message, purpose, now, None)
            .expect("control messages fit one datagram");
    }

    /// The simulator ignores everything until it has the circuit code, so entering waits for that
    /// acknowledgement.
    fn opened(&mut self, now: Duration) {
        let Stage::Opening { greeted } = self.stage else {
            return;
        };
        self.stage = Stage::Entering {
            moved: false,
            greeted,
            deadline: now + CIRCUIT_TIMEOUT,
        };
        self.complete_movement(now);
        self.circuit.start_pings(now);
    }

    fn complete_movement(&mut self, now: Duration) {
        self.send_control(
            Message::CompleteAgentMovement {
                agent: self.agent,
                circuit_code: self.circuit_code,
            },
            Purpose::EnterRegion,
            now,
        );
    }

    fn hear_of_objects(
        &mut self,
        message: Message,
        position: i64,
        events: &mut VecDeque<Event>,
        now: Duration,
    ) {
        if let Message::ObjectUpdate(objects) | Message::ObjectUpdateCompressed { objects, .. } =
            &message
            && let Some(her) = self.find_her(objects)
        {
            self.own_avatar.described(her, position, now);
        }
        let mut tell = |report| {
            events.push_back(Event::Objects {
                circuit: self.id,
                position,
                report,
            });
        };
        match message {
            Message::ObjectUpdate(objects) => {
                tell(ObjectReport::Described(objects.clone()));
                self.objects_reported(&objects, position, events, now);
            }
            Message::ObjectUpdateCompressed { objects, unread } => {
                tell(ObjectReport::Described(objects.clone()));
                if !unread.is_empty() {
                    tell(ObjectReport::Announced(unread));
                }
                self.objects_reported(&objects, position, events, now);
            }
            Message::ObjectUpdateCached(objects) => tell(ObjectReport::Announced(objects)),
            Message::KillObject(numbers) => tell(ObjectReport::Removed(numbers)),
            _ => tell(ObjectReport::Unreadable),
        }
    }

    fn timeout(&self) -> Duration {
        let silence = self.circuit.last_heard() + CIRCUIT_TIMEOUT;
        match self.stage {
            Stage::Finishing { deadline } | Stage::LoggingOut { deadline, .. } => deadline,
            Stage::Entering { deadline, .. } => deadline.min(silence),
            Stage::Opening { .. } | Stage::Active => silence,
        }
    }

    fn finish_if_settled(&mut self, now: Duration) {
        if matches!(self.stage, Stage::Finishing { .. }) && !self.circuit.has_pending_sends() {
            self.request_logout(now);
        }
    }

    fn log_out(&mut self, now: Duration) {
        match self.stage {
            Stage::Opening { .. } | Stage::Entering { .. } => self.request_logout(now),
            Stage::Active => {
                self.circuit.stop_region_entry();
                self.stage = Stage::Finishing {
                    deadline: now + SEND_GRACE,
                };
                self.finish_if_settled(now);
            }
            Stage::Finishing { .. } | Stage::LoggingOut { .. } => {}
        }
    }

    fn request_logout(&mut self, now: Duration) {
        // OpenSimulator only clears grid presence when a root agent logs out.
        if matches!(self.stage, Stage::Opening { .. }) {
            self.complete_movement(now);
        }
        self.stage = Stage::LoggingOut {
            deadline: now + LOGOUT_TIMEOUT,
            cancelled: matches!(self.stage, Stage::Opening { .. } | Stage::Entering { .. }),
        };
        self.send_control(
            Message::LogoutRequest { agent: self.agent },
            Purpose::Other,
            now,
        );
    }

    fn handle(
        &mut self,
        message: Message,
        sequence: u32,
        events: &mut VecDeque<Event>,
        now: Duration,
    ) -> Option<Turn> {
        let logging_out = matches!(self.stage, Stage::LoggingOut { .. });
        match message {
            Message::LogoutReply { agent, .. } => {
                return (logging_out && agent == self.agent)
                    .then_some(Turn::Ended(CloseReason::LoggedOut));
            }
            Message::KickUser { reason, .. } => {
                return Some(Turn::Ended(CloseReason::Kicked(reason)));
            }
            Message::CloseCircuit
            | Message::Unknown {
                id: DISABLE_SIMULATOR,
                ..
            } => {
                return Some(Turn::Ended(if logging_out {
                    CloseReason::LogoutUnconfirmed
                } else {
                    CloseReason::ClosedBySimulator
                }));
            }
            Message::MapBlockReply {
                agent_id, regions, ..
            } => return (agent_id == self.agent.agent_id).then_some(Turn::Map(regions)),
            Message::TeleportFailed { agent_id, reason } => {
                return (agent_id == self.agent.agent_id).then_some(Turn::TeleportFailed(reason));
            }
            _ => {}
        }
        if let Stage::LoggingOut {
            cancelled: true, ..
        } = self.stage
        {
            return None;
        }
        let leaving = matches!(
            self.stage,
            Stage::Finishing { .. } | Stage::LoggingOut { .. }
        );
        let position = self.circuit.position(sequence);
        match message {
            Message::CoarseLocationUpdate(locations) => {
                if !leaving {
                    events.push_back(Event::Locations {
                        circuit: self.id,
                        position,
                        locations,
                    });
                }
                return None;
            }
            Message::AvatarSitResponse(object) => {
                self.seat_offered(object, position, events, now);
                return None;
            }
            Message::ObjectUpdate(_)
            | Message::ObjectUpdateCompressed { .. }
            | Message::ObjectUpdateCached(_)
            | Message::KillObject(_)
            | Message::Unknown {
                id: OBJECT_UPDATE | OBJECT_UPDATE_COMPRESSED | OBJECT_UPDATE_CACHED | KILL_OBJECT,
                ..
            } => {
                if !leaving {
                    self.hear_of_objects(message, position, events, now);
                }
                return None;
            }
            Message::AlertMessage(ref alert) => self.alerted(alert, position, events, now),
            _ => {}
        }
        let online = matches!(message, Message::OnlineNotification(_));
        if let Message::OnlineNotification(avatars) | Message::OfflineNotification(avatars) =
            message
        {
            if !leaving {
                events.push_back(Event::Presence {
                    circuit: self.id,
                    position,
                    online,
                    avatars,
                });
            }
            return None;
        }
        let entered = matches!(&message, Message::AgentMovementComplete { agent, .. } if *agent == self.agent);
        if let Message::AgentMovementComplete { position, .. } = &message
            && entered
        {
            self.own_avatar.camera = *position;
        }
        let greeting = if let Message::RegionHandshake(region) = &message {
            self.region = Some(region.sim_name.clone());
            self.region_id = region.region_id;
            true
        } else {
            false
        };
        events.push_back(Event::Message {
            circuit: self.id,
            message,
        });
        if greeting && !leaving {
            self.send_control(
                Message::RegionHandshakeReply {
                    agent: self.agent,
                    flags: self.own_avatar.handshake_flags(),
                },
                Purpose::Other,
                now,
            );
        }
        match &mut self.stage {
            Stage::Opening { greeted } => *greeted |= greeting,
            Stage::Entering { moved, greeted, .. } => {
                *moved |= entered;
                *greeted |= greeting;
                if *moved && *greeted {
                    self.enter(now);
                    return Some(Turn::Entered);
                }
            }
            Stage::Active | Stage::Finishing { .. } | Stage::LoggingOut { .. } => {}
        }
        None
    }
}
