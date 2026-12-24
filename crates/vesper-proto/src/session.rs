// SPDX-License-Identifier: MPL-2.0
#[cfg(test)]
mod tests;

use crate::{
    AgentData, Error, Message, Packet,
    circuit::{Circuit, Purpose, Receipt},
};
use std::{collections::VecDeque, time::Duration};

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

/// Names one send or capability request. Never reused by the same [`Session`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SendId(u64);

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The avatar is in the region. [`Session::send`] works from here until
    /// logout or [`Event::Closed`].
    Active,
    /// A message from the simulator, once per packet, in arrival order. Packets can arrive out of
    /// order.
    Message(Message),
    /// Compare positions within this circuit only, separately for each avatar.
    Presence {
        position: i64,
        online: bool,
        avatars: Vec<crate::Uuid>,
    },
    /// The simulator received this send. It says nothing about the recipient.
    Acknowledged(SendId),
    /// No acknowledgement arrived for this send. The message may have.
    Unconfirmed(SendId),
    /// The session ended. Every send has had its outcome by now.
    Closed(CloseReason),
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
    /// Sending works only between [`Event::Active`] and logout or [`Event::Closed`].
    NotActive,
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
            Self::Reserved => f.write_str("the session sends this message itself"),
            Self::Packet(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SessionError {}

/// One avatar's session, from login to logout. It holds at most one login or circuit at a time.
///
/// The caller does the I/O. After each call, send every datagram from [`poll_transmit`], then
/// handle every event from [`poll_event`]. Call [`tick`] at [`deadline`]. If a datagram is ready
/// when the deadline is due, tick first except when [silence alone would close active chat](Self::idle_timeout_due).
/// In that case read queued simulator input before ticking. Open a new socket for each login and read only
/// datagrams from the simulator's address.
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
/// let mut buffer = [0; 65_536];
/// let mut pending = None;
/// let mut queued = 0;
/// loop {
///     while let Some(datagram) = session.poll_transmit() {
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
///         if let Err(error) = session.receive(&buffer[..length], now) {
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
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone, PartialEq))]
pub struct Session {
    phase: Phase,
    entry_failed: bool,
    farewell: VecDeque<Vec<u8>>,
    events: VecDeque<Event>,
    sends: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Offline,
    LoggingIn {
        cancelled: bool,
    },
    Online(Box<Connection>),
}

#[derive(Clone, Debug, PartialEq)]
struct Connection {
    agent: AgentData,
    circuit_code: u32,
    circuit: Circuit,
    stage: Stage,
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
        let SessionPass {
            agent,
            circuit_code,
        } = pass;
        let mut connection = Connection {
            agent,
            circuit_code,
            circuit: Circuit::new(now),
            stage: Stage::Opening { greeted: false },
            cleanup_on_entry_failure,
        };
        connection.send_control(
            Message::UseCircuitCode {
                agent,
                circuit_code,
            },
            Purpose::OpenCircuit,
            now,
        );
        if cancelled {
            connection.request_logout(now);
        }
        self.phase = Phase::Online(Box::new(connection));
        Ok(())
    }

    /// Waits up to four seconds for pending sends, then up to five for the logout reply.
    /// A cancelled login that succeeds queues circuit setup, movement and logout together.
    /// [`Event::Closed`] follows, unless a cancelled login fails.
    pub fn log_out(&mut self, now: Duration) {
        match &mut self.phase {
            Phase::Offline => {}
            Phase::LoggingIn { cancelled } => *cancelled = true,
            Phase::Online(connection) => match connection.stage {
                Stage::Opening { .. } | Stage::Entering { .. } => connection.request_logout(now),
                Stage::Active => {
                    connection.circuit.stop_region_entry();
                    connection.stage = Stage::Finishing {
                        deadline: now + SEND_GRACE,
                    };
                    connection.finish_if_settled(now);
                }
                Stage::Finishing { .. } | Stage::LoggingOut { .. } => {}
            },
        }
    }

    /// Sends a message reliably. Exactly one [`Event::Acknowledged`] or [`Event::Unconfirmed`]
    /// follows. Sending the same message again is a new send.
    pub fn send(&mut self, message: Message, now: Duration) -> Result<SendId, SessionError> {
        self.send_tracked(message, now, None)
    }

    /// Request an acknowledgement but never transmit this message twice.
    /// An unanswered send becomes unconfirmed after the normal logout grace period.
    pub fn send_once(&mut self, message: Message, now: Duration) -> Result<SendId, SessionError> {
        self.send_tracked(message, now, Some(now + SEND_GRACE))
    }

    /// Allocate an ID for a capability request without queuing a UDP packet.
    /// The caller owns completion. This produces no session events or retries.
    pub fn capability_request(&mut self) -> Result<SendId, SessionError> {
        if !matches!(&self.phase, Phase::Online(c) if c.stage == Stage::Active) {
            return Err(SessionError::NotActive);
        }
        let id = SendId(self.sends);
        self.sends += 1;
        Ok(id)
    }

    fn send_tracked(
        &mut self,
        message: Message,
        now: Duration,
        no_retry_deadline: Option<Duration>,
    ) -> Result<SendId, SessionError> {
        let Phase::Online(connection) = &mut self.phase else {
            return Err(SessionError::NotActive);
        };
        if connection.stage != Stage::Active {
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

    /// Handles one datagram from the simulator. An unreadable one changes nothing.
    pub fn receive(&mut self, datagram: &[u8], now: Duration) -> Result<(), Error> {
        let Phase::Online(connection) = &mut self.phase else {
            return Ok(());
        };
        let packet = Packet::decode(datagram)?;
        let sequence = packet.sequence;
        let Receipt {
            acknowledged,
            new_message,
        } = connection.circuit.receive(packet, now);
        for purpose in acknowledged {
            match purpose {
                Purpose::OpenCircuit => connection.opened(now),
                Purpose::Send(id) => self.events.push_back(Event::Acknowledged(id)),
                Purpose::EnterRegion | Purpose::Other => {}
            }
        }
        if let Some(message) = new_message
            && let Some(reason) = connection.handle(message, sequence, &mut self.events, now)
        {
            self.close(reason, false);
        } else {
            connection.finish_if_settled(now);
        }
        Ok(())
    }

    /// A suspended reader may already have a reply or a kick waiting on the socket.
    /// Entry, pending logout and sign-out deadlines still take precedence over input.
    pub fn idle_timeout_due(&self, now: Duration) -> bool {
        matches!(&self.phase, Phase::Online(c) if c.stage == Stage::Active && c.timeout() <= now)
    }

    /// Resends, pings and gives up as needed. Safe to call at any time.
    pub fn tick(&mut self, now: Duration) {
        let Phase::Online(connection) = &mut self.phase else {
            return;
        };
        let expire_sends = match connection.stage {
            Stage::Finishing { deadline } => deadline <= now,
            Stage::LoggingOut { deadline, .. } if deadline <= now => {
                return self.close(CloseReason::LogoutUnconfirmed, true);
            }
            Stage::Opening { .. } | Stage::Entering { .. }
                if connection.cleanup_on_entry_failure && connection.timeout() <= now =>
            {
                self.entry_failed = true;
                connection.request_logout(now);
                false
            }
            _ if connection.timeout() <= now => return self.close(CloseReason::TimedOut, true),
            _ => false,
        };
        let mut unreachable = false;
        for purpose in connection.circuit.resend_or_abandon(now, expire_sends) {
            match purpose {
                Purpose::OpenCircuit => {
                    unreachable = matches!(connection.stage, Stage::Opening { .. })
                }
                Purpose::EnterRegion => {
                    unreachable |= matches!(connection.stage, Stage::Entering { moved: false, .. });
                }
                Purpose::Send(id) => self.events.push_back(Event::Unconfirmed(id)),
                Purpose::Other => {}
            }
        }
        connection.circuit.ping_if_due(now);
        if unreachable && connection.cleanup_on_entry_failure {
            self.entry_failed = true;
            connection.request_logout(now);
        } else if unreachable {
            self.close(CloseReason::Unreachable, true);
        } else {
            connection.finish_if_settled(now);
        }
    }

    /// When to call [`tick`](Self::tick) next. It can change after any call to [`receive`](Self::receive),
    /// [`send`](Self::send), [`log_out`](Self::log_out) or a login result.
    pub fn deadline(&self) -> Option<Duration> {
        let Phase::Online(connection) = &self.phase else {
            return None;
        };
        Some(
            connection
                .circuit
                .deadline()
                .map_or(connection.timeout(), |due| due.min(connection.timeout())),
        )
    }

    /// The next datagram to send, including the last ones of a closed session.
    pub fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        match &mut self.phase {
            Phase::Online(connection) => connection.circuit.poll_transmit(),
            Phase::Offline | Phase::LoggingIn { .. } => self.farewell.pop_front(),
        }
    }

    pub fn poll_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    fn close(&mut self, reason: CloseReason, tell_simulator: bool) {
        let Phase::Online(mut connection) = std::mem::take(&mut self.phase) else {
            return;
        };
        if tell_simulator {
            connection.circuit.send_unreliable(Message::CloseCircuit);
        }
        self.farewell
            .extend(std::iter::from_fn(|| connection.circuit.poll_transmit()));
        for purpose in connection.circuit.into_unacknowledged() {
            if let Purpose::Send(id) = purpose {
                self.events.push_back(Event::Unconfirmed(id));
            }
        }
        self.events.push_back(Event::Closed(reason));
    }
}

impl Connection {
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
    ) -> Option<CloseReason> {
        let logging_out = matches!(self.stage, Stage::LoggingOut { .. });
        match message {
            Message::LogoutReply { agent, .. } => {
                return (logging_out && agent == self.agent).then_some(CloseReason::LoggedOut);
            }
            Message::KickUser { reason, .. } => return Some(CloseReason::Kicked(reason)),
            Message::CloseCircuit
            | Message::Unknown {
                id: DISABLE_SIMULATOR,
                ..
            } => {
                return Some(if logging_out {
                    CloseReason::LogoutUnconfirmed
                } else {
                    CloseReason::ClosedBySimulator
                });
            }
            _ => {}
        }
        if let Stage::LoggingOut {
            cancelled: true, ..
        } = self.stage
        {
            return None;
        }
        let online = matches!(message, Message::OnlineNotification(_));
        if let Message::OnlineNotification(avatars) | Message::OfflineNotification(avatars) =
            message
        {
            if !matches!(
                self.stage,
                Stage::Finishing { .. } | Stage::LoggingOut { .. }
            ) {
                events.push_back(Event::Presence {
                    position: self.circuit.position(sequence),
                    online,
                    avatars,
                });
            }
            return None;
        }
        let entered = matches!(&message, Message::AgentMovementComplete { agent, .. } if *agent == self.agent);
        let greeting = matches!(message, Message::RegionHandshake(_));
        events.push_back(Event::Message(message));
        if greeting
            && !matches!(
                self.stage,
                Stage::Finishing { .. } | Stage::LoggingOut { .. }
            )
        {
            self.send_control(
                Message::RegionHandshakeReply {
                    agent: self.agent,
                    flags: 0,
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
                    self.stage = Stage::Active;
                    events.push_back(Event::Active);
                }
            }
            Stage::Active | Stage::Finishing { .. } | Stage::LoggingOut { .. } => {}
        }
        None
    }
}
