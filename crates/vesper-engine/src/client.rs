// SPDX-License-Identifier: MPL-2.0
use crate::{
    clock,
    login::{self, Credentials, Grant, LoginError, Target},
};
use mio::{Interest, Poll, Token, Waker, net::UdpSocket};
use std::{
    collections::{BTreeMap, HashSet},
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex, MutexGuard,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::Duration,
};
use uuid::Uuid;
use vesper_proto::{
    AgentData, AvatarProperties, CloseReason, Estate, InstantMessage, Message, SendId, Session,
    SessionError,
};

/// The simulator cuts longer text. A terminating zero takes the last of 1024 bytes.
const MAX_TEXT: usize = 1023;
const MAX_DATAGRAM: usize = u16::MAX as usize;

const SAY: u8 = 1;
const START_TYPING: u8 = 4;
const STOP_TYPING: u8 = 5;

const FROM_AVATAR: u8 = 1;
const FROM_OBJECT: u8 = 2;

const IM_FROM_AVATAR: u8 = 0;
const IM_FROM_OBJECT: u8 = 19;
const IM_AUTOMATIC_REPLY: u8 = 20;
const IM_START_TYPING: u8 = 41;
const IM_STOP_TYPING: u8 = 42;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub id: Uuid,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Conversation {
    Nearby,
    /// Instant messages with the avatar who has this ID.
    Im(Uuid),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeakerKind {
    Avatar,
    /// A scripted object. In an instant message, the ID can be its owner's.
    Object,
    /// The grid, or an automatic reply such as "User is not logged in". In an instant message, the
    /// ID is the other avatar's but the name may not be.
    System,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Speaker {
    /// For an avatar, the same in nearby chat, in instant messages and across logins.
    pub id: Uuid,
    pub name: String,
    pub kind: SpeakerKind,
}

/// Text supplied by the region. Empty fields are absent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub about: Option<String>,
    pub born_on: Option<String>,
}

impl Profile {
    fn from_reply(reply: AvatarProperties) -> Result<Self, ProfileError> {
        // OpenSimulator's basic profile module returns a placeholder for an unknown avatar.
        if reply.charter_member == b"Avatar\0"
            && reply.born_on == "1/1/1970"
            && reply.profile_url == "No profile data"
        {
            return Err(ProfileError::Unavailable);
        }
        let field = |value: &str| {
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_owned())
        };
        Ok(Self {
            about: field(&reply.about),
            born_on: field(&reply.born_on),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileError {
    Unavailable,
    Superseded,
    Closed,
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "The profile is unavailable.",
            Self::Superseded => "A newer profile request replaced this one.",
            Self::Closed => "The session ended before the profile arrived.",
        })
    }
}

impl std::error::Error for ProfileError {}

struct PendingProfile {
    request: SendId,
    avatar: Uuid,
    deadline: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Profile {
        request: SendId,
        avatar: Uuid,
        result: Result<Profile, ProfileError>,
    },
    /// The avatar is in the region. [`Client::send`] works from here until logout.
    Active { region: String },
    /// Someone else said this. The avatar's own nearby lines are left out, because
    /// [`Client::send`] already accepted them.
    Message {
        conversation: Conversation,
        from: Speaker,
        text: String,
    },
    Typing {
        conversation: Conversation,
        from: Speaker,
        typing: bool,
    },
    /// The region received this send. It says nothing about the recipient.
    Acknowledged(SendId),
    /// The region never acknowledged this send. It may still have arrived, so sending it again can
    /// post it twice.
    Unconfirmed(SendId),
    /// The session ended, and every send has had its outcome. The client can log in again.
    Closed(CloseReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// Sending works only between [`Event::Active`] and logout.
    NotActive,
    /// The text takes more than 1023 bytes as UTF-8.
    TooLong,
    /// The text contains a zero character.
    InvalidText,
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotActive => "not in a region",
            Self::TooLong => "the text is longer than 1023 bytes",
            Self::InvalidText => "the text contains a zero character",
        })
    }
}

impl std::error::Error for SendError {}

/// One avatar. Its methods can be called from any thread.
///
/// Dropping the client logs out in the background. To know that logout finished, call
/// [`log_out`](Self::log_out) and wait for [`Event::Closed`].
pub struct Client {
    state: Arc<Mutex<State>>,
}

struct State {
    session: Session,
    link: Option<Link>,
    internal: HashSet<SendId>,
    profile: Option<PendingProfile>,
    events: Sender<Event>,
}

struct Link {
    socket: UdpSocket,
    waker: Waker,
    agent: AgentData,
    name: String,
    region: String,
}

impl Client {
    /// Read events continuously until closure. The queue has no size limit and skips no events.
    pub fn new() -> (Self, Receiver<Event>) {
        let (events, receiver) = channel();
        let state = State {
            session: Session::new(),
            link: None,
            internal: HashSet::new(),
            profile: None,
            events,
        };
        let state = Arc::new(Mutex::new(state));
        (Self { state }, receiver)
    }

    /// Logs in at an IPv4 loopback address such as `http://127.0.0.1:9000/`.
    /// Use disposable accounts only. The HTTP request can block for a minute.
    /// Call this off the UI thread.
    /// [`Event::Active`] or [`Event::Closed`] follows.
    ///
    /// Calling [`log_out`](Self::log_out) meanwhile cancels. If the grid accepts the login anyway,
    /// the server briefly admits the avatar to clear its presence at logout. The client
    /// never becomes active.
    pub fn log_in(&self, url: &str, credentials: Credentials) -> Result<Person, LoginError> {
        self.log_in_with_mfa(url, credentials, || Err(LoginError::MfaRequired))
    }

    /// Like [`Self::log_in`], with a single code prompt on an HTTPS challenge.
    /// Return six digits or [`LoginError::Cancelled`] to decline. The prompt runs without the session lock.
    /// Cancellation suppresses the retry when the prompt returns.
    pub fn log_in_with_mfa(
        &self,
        url: &str,
        credentials: Credentials,
        prompt: impl FnOnce() -> Result<String, LoginError>,
    ) -> Result<Person, LoginError> {
        self.start(Target::Chat(url), credentials, prompt)
    }

    /// Exercise login on a disposable HTTPS server at 127.0.0.1, then immediately
    /// request logout without entering chat. Wait for `Event::Closed` to check the reply.
    /// Use synthetic credentials only. The Linux device fields are also synthetic.
    pub fn rehearse_login(
        &self,
        port: std::num::NonZeroU16,
        credentials: Credentials,
        prompt: impl FnOnce() -> Result<String, LoginError>,
    ) -> Result<(), LoginError> {
        self.start(Target::Rehearsal(port), credentials, prompt)
            .map(|_| ())
    }

    fn start(
        &self,
        target: Target<'_>,
        credentials: Credentials,
        prompt: impl FnOnce() -> Result<String, LoginError>,
    ) -> Result<Person, LoginError> {
        lock(&self.state)
            .session
            .start_login()
            .map_err(|_| LoginError::Busy)?;
        let connected = connect(target, &credentials, || {
            if !lock(&self.state).session.can_answer_challenge() {
                return Err(LoginError::Cancelled);
            }
            let code = prompt();
            if !lock(&self.state).session.can_answer_challenge() {
                return Err(LoginError::Cancelled);
            }
            code
        });
        drop(credentials);
        let mut state = lock(&self.state);
        let (grant, socket, poll, waker) = match connected {
            Ok(connected) => connected,
            Err(error) => {
                state.session.login_failed().expect("login was started");
                return Err(error);
            }
        };
        let person = Person {
            id: Uuid::from_bytes(grant.pass.agent.agent_id),
            name: grant.name,
        };
        state.link = Some(Link {
            socket,
            waker,
            agent: grant.pass.agent,
            name: person.name.clone(),
            region: String::new(),
        });
        state
            .session
            .login_succeeded(grant.pass, clock::now())
            .expect("login was started");
        if matches!(target, Target::Rehearsal(_)) {
            // Queue movement and logout before the receiver can admit any chat.
            state.session.log_out(clock::now());
        }
        state.flush();
        let shared = Arc::clone(&self.state);
        thread::spawn(move || run(&shared, poll));
        Ok(person)
    }

    /// Sends text once. Exactly one [`Event::Acknowledged`] or [`Event::Unconfirmed`] with this ID
    /// follows. Show the text when this returns, because it never comes back as an event.
    pub fn send(&self, to: Conversation, text: &str) -> Result<SendId, SendError> {
        if text.len() > MAX_TEXT {
            return Err(SendError::TooLong);
        }
        let mut state = lock(&self.state);
        let id = match to {
            Conversation::Nearby => state.send_chat(SAY, text),
            Conversation::Im(peer) => state.send_im(peer, IM_FROM_AVATAR, text),
        }?;
        state.flush_and_wake();
        Ok(id)
    }

    /// Requests one avatar's profile. Each accepted request produces one [`Event::Profile`]
    /// instead of a chat acknowledgement. Selecting again supersedes the prior request.
    /// The wire identifies the avatar but cannot distinguish two replies for the same avatar.
    pub fn request_profile(&self, avatar: Uuid) -> Result<SendId, SendError> {
        let mut state = lock(&self.state);
        let agent = state.link.as_ref().ok_or(SendError::NotActive)?.agent;
        let request = state.send(Message::AvatarPropertiesRequest {
            agent,
            avatar_id: avatar.into_bytes(),
        })?;
        state.finish_profile(Err(ProfileError::Superseded));
        state.internal.insert(request);
        state.profile = Some(PendingProfile {
            request,
            avatar,
            deadline: clock::now() + crate::REQUEST_TIMEOUT,
        });
        state.flush_and_wake();
        Ok(request)
    }

    /// Tells the others that the avatar started or stopped typing. It has no outcome event.
    pub fn set_typing(&self, to: Conversation, typing: bool) -> Result<(), SendError> {
        let mut state = lock(&self.state);
        let id = match (to, typing) {
            (Conversation::Nearby, true) => state.send_chat(START_TYPING, ""),
            (Conversation::Nearby, false) => state.send_chat(STOP_TYPING, ""),
            (Conversation::Im(peer), true) => state.send_im(peer, IM_START_TYPING, "typing"),
            (Conversation::Im(peer), false) => state.send_im(peer, IM_STOP_TYPING, "typing"),
        }?;
        state.internal.insert(id);
        state.flush_and_wake();
        Ok(())
    }

    /// Logs out, or cancels a login under way. The session allows up to four seconds
    /// for pending sends, then five for the logout reply.
    /// [`Event::Closed`] follows if a login had succeeded.
    pub fn log_out(&self) {
        let mut state = lock(&self.state);
        state.finish_profile(Err(ProfileError::Closed));
        state.session.log_out(clock::now());
        state.flush_and_wake();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.log_out();
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().expect("client lock poisoned")
}

fn connect(
    target: Target<'_>,
    credentials: &Credentials,
    prompt: impl FnOnce() -> Result<String, LoginError>,
) -> Result<(Grant, UdpSocket, Poll, Waker), LoginError> {
    let (socket, poll, waker) = open_socket().map_err(LoginError::Socket)?;
    let grant = login::request(target, credentials, prompt)?;
    socket
        .connect(SocketAddr::V4(grant.simulator))
        .map_err(LoginError::Socket)?;
    Ok((grant, socket, poll, waker))
}

// Profile replies identify the two avatars but carry no session ID. Keep a retired
// port out of circulation for the reply window, even if the viewer replaces Client.
static RETIRED_PORTS: Mutex<BTreeMap<u16, Duration>> = Mutex::new(BTreeMap::new());

impl Drop for Link {
    fn drop(&mut self) {
        if let Ok(address) = self.socket.local_addr() {
            let now = clock::now();
            let mut ports = lock(&RETIRED_PORTS);
            ports.retain(|_, expires| *expires > now);
            ports.insert(address.port(), now + crate::REQUEST_TIMEOUT);
        }
    }
}

fn fresh_socket(mut bind: impl FnMut() -> io::Result<UdpSocket>) -> io::Result<UdpSocket> {
    let mut skipped = Vec::new();
    loop {
        let socket = bind()?;
        let port = socket.local_addr()?.port();
        if lock(&RETIRED_PORTS)
            .get(&port)
            .is_none_or(|expires| *expires <= clock::now())
        {
            return Ok(socket);
        }
        // Keep rejected candidates bound so the OS cannot offer the same port twice.
        skipped.push(socket);
    }
}

fn open_socket() -> io::Result<(UdpSocket, Poll, Waker)> {
    let poll = Poll::new()?;
    let mut socket = fresh_socket(|| UdpSocket::bind((Ipv4Addr::LOCALHOST, 0).into()))?;
    poll.registry()
        .register(&mut socket, Token(0), Interest::READABLE)?;
    let waker = Waker::new(poll.registry(), Token(1))?;
    Ok((socket, poll, waker))
}

fn run(state: &Mutex<State>, mut poll: Poll) {
    let mut ready = mio::Events::with_capacity(2);
    let mut buffer = vec![0; MAX_DATAGRAM];
    let mut deadline = clock::now();
    loop {
        if let Err(error) = poll.poll(&mut ready, Some(deadline.saturating_sub(clock::now())))
            && error.kind() != io::ErrorKind::Interrupted
        {
            panic!("waiting for the network failed: {error}");
        }
        loop {
            let mut state = lock(state);
            let Some(link) = &state.link else { return };
            let data = match link.socket.recv(&mut buffer) {
                Ok(length) => Some(&buffer[..length]),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    continue;
                }
                Err(_) => None,
            };
            let Some(next) = state.process(data, clock::now()) else {
                return;
            };
            if data.is_none() {
                deadline = next;
                break;
            }
        }
    }
}

impl State {
    fn process(&mut self, data: Option<&[u8]>, now: Duration) -> Option<Duration> {
        if self.session.deadline()? <= now {
            self.session.tick(now);
            self.flush();
            self.session.deadline()?;
        }
        if self.profile.as_ref().is_some_and(|p| p.deadline <= now) {
            self.finish_profile(Err(ProfileError::Unavailable));
        }
        if let Some(bytes) = data {
            _ = self.session.receive(bytes, now);
            self.flush();
        }
        let deadline = self.session.deadline()?;
        Some(
            self.profile
                .as_ref()
                .map_or(deadline, |p| p.deadline.min(deadline)),
        )
    }

    fn finish_profile(&mut self, result: Result<Profile, ProfileError>) {
        if let Some(pending) = self.profile.take() {
            _ = self.events.send(Event::Profile {
                request: pending.request,
                avatar: pending.avatar,
                result,
            });
        }
    }

    fn send_chat(&mut self, chat_type: u8, text: &str) -> Result<SendId, SendError> {
        let link = self.link.as_ref().ok_or(SendError::NotActive)?;
        let message = Message::ChatFromViewer {
            agent: link.agent,
            message: text.to_owned(),
            chat_type,
            channel: 0,
        };
        self.send(message)
    }

    fn send_im(&mut self, peer: Uuid, dialog: u8, text: &str) -> Result<SendId, SendError> {
        let link = self.link.as_ref().ok_or(SendError::NotActive)?;
        let me = Uuid::from_bytes(link.agent.agent_id);
        let message = Message::ImprovedInstantMessage(InstantMessage {
            agent: link.agent,
            from_group: false,
            to_agent_id: peer.into_bytes(),
            parent_estate_id: 0,
            region_id: [0; 16],
            position: [0.0; 3],
            offline: 0,
            dialog,
            // Both sides of a conversation derive the same ID.
            id: (me.as_u128() ^ peer.as_u128()).to_be_bytes(),
            timestamp: 0,
            from_agent_name: link.name.clone(),
            message: text.to_owned(),
            binary_bucket: Vec::new(),
            estate: Some(Estate {
                estate_id: 0,
                metadata: Some(Vec::new()),
            }),
        });
        self.send(message)
    }

    fn send(&mut self, message: Message) -> Result<SendId, SendError> {
        self.session
            .send(message, clock::now())
            .map_err(|error| match error {
                SessionError::Packet(_) => SendError::InvalidText,
                _ => SendError::NotActive,
            })
    }

    fn flush_and_wake(&mut self) {
        self.flush();
        if let Some(link) = &self.link {
            link.waker.wake().expect("the network thread is waiting");
        }
    }

    fn flush(&mut self) {
        let Some(link) = &self.link else { return };
        while let Some(datagram) = self.session.poll_transmit() {
            _ = link.socket.send(&datagram);
        }
        while let Some(event) = self.session.poll_event() {
            if let Some(event) = self.translate(event) {
                _ = self.events.send(event);
            }
        }
    }

    fn translate(&mut self, event: vesper_proto::Event) -> Option<Event> {
        use vesper_proto::Event as Proto;
        match event {
            Proto::Active => Some(Event::Active {
                region: self.link.as_ref()?.region.clone(),
            }),
            Proto::Acknowledged(id) => {
                (!self.internal.remove(&id)).then_some(Event::Acknowledged(id))
            }
            Proto::Unconfirmed(id) => {
                if self.profile.as_ref().is_some_and(|p| p.request == id) {
                    self.finish_profile(Err(ProfileError::Unavailable));
                }
                (!self.internal.remove(&id)).then_some(Event::Unconfirmed(id))
            }
            Proto::Closed(reason) => {
                self.finish_profile(Err(ProfileError::Closed));
                self.link = None;
                Some(Event::Closed(reason))
            }
            Proto::Message(Message::RegionHandshake(greeting)) => {
                self.link.as_mut()?.region = greeting.sim_name;
                None
            }
            Proto::Message(Message::AvatarPropertiesReply(reply)) => {
                let selected = self.profile.as_ref()?;
                if reply.agent_id != self.link.as_ref()?.agent.agent_id
                    || reply.avatar_id != selected.avatar.into_bytes()
                {
                    return None;
                }
                self.finish_profile(Profile::from_reply(reply));
                None
            }
            Proto::Message(message) => self.translate_message(message),
        }
    }

    fn translate_message(&self, message: Message) -> Option<Event> {
        match message {
            Message::ChatFromSimulator {
                from_name,
                source_id,
                source_type,
                chat_type,
                message,
                ..
            } => {
                if source_type == FROM_AVATAR && source_id == self.link.as_ref()?.agent.agent_id {
                    return None;
                }
                let from = Speaker {
                    id: Uuid::from_bytes(source_id),
                    name: from_name,
                    kind: match source_type {
                        FROM_AVATAR => SpeakerKind::Avatar,
                        FROM_OBJECT => SpeakerKind::Object,
                        _ => SpeakerKind::System,
                    },
                };
                let conversation = Conversation::Nearby;
                Some(match chat_type {
                    START_TYPING | STOP_TYPING => Event::Typing {
                        conversation,
                        from,
                        typing: chat_type == START_TYPING,
                    },
                    _ => Event::Message {
                        conversation,
                        from,
                        text: message,
                    },
                })
            }
            Message::ImprovedInstantMessage(im) => {
                let own = im.agent.agent_id == self.link.as_ref()?.agent.agent_id;
                if own && matches!(im.dialog, IM_FROM_AVATAR | IM_START_TYPING | IM_STOP_TYPING) {
                    return None;
                }
                // OpenSimulator sends delivery failures from our ID to the intended recipient.
                let id = Uuid::from_bytes(if own && im.dialog == IM_AUTOMATIC_REPLY {
                    im.to_agent_id
                } else {
                    im.agent.agent_id
                });
                let conversation = Conversation::Im(id);
                let from = Speaker {
                    id,
                    name: im.from_agent_name,
                    kind: match im.dialog {
                        IM_FROM_OBJECT => SpeakerKind::Object,
                        IM_AUTOMATIC_REPLY => SpeakerKind::System,
                        _ => SpeakerKind::Avatar,
                    },
                };
                match im.dialog {
                    IM_FROM_AVATAR | IM_FROM_OBJECT | IM_AUTOMATIC_REPLY => Some(Event::Message {
                        conversation,
                        from,
                        text: im.message,
                    }),
                    IM_START_TYPING | IM_STOP_TYPING => Some(Event::Typing {
                        conversation,
                        from,
                        typing: im.dialog == IM_START_TYPING,
                    }),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

#[test]
fn expired_logout_wins_over_a_reply_waiting_on_the_socket() {
    use vesper_proto::{Packet, SessionPass};

    let (client, events) = Client::new();
    let agent = AgentData {
        agent_id: [1; 16],
        session_id: [2; 16],
    };
    let region = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let (socket, _poll, waker) = open_socket().unwrap();
    socket.connect(region.local_addr().unwrap()).unwrap();
    let mut state = lock(&client.state);
    state.link = Some(Link {
        socket,
        waker,
        agent,
        name: "Ada Resident".into(),
        region: String::new(),
    });
    state.session.start_login().unwrap();
    state.session.log_out(Duration::ZERO);
    state
        .session
        .login_succeeded(
            SessionPass {
                agent,
                circuit_code: 1,
            },
            Duration::ZERO,
        )
        .unwrap();
    state.flush();

    let late = Packet::new(
        1,
        Message::LogoutReply {
            agent,
            inventory: Vec::new(),
        },
    )
    .encode()
    .unwrap();
    assert_eq!(
        state.process(Some(&late), Duration::from_millis(5001)),
        None
    );
    assert_eq!(
        events.try_recv().unwrap(),
        Event::Closed(CloseReason::LogoutUnconfirmed)
    );
}

#[test]
fn a_new_login_skips_a_recently_retired_port() {
    let retired = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    retired.set_nonblocking(true).unwrap();
    let old = retired.local_addr().unwrap();
    let poll = Poll::new().unwrap();
    drop(Link {
        socket: UdpSocket::from_std(retired.try_clone().unwrap()),
        waker: Waker::new(poll.registry(), Token(1)).unwrap(),
        agent: AgentData {
            agent_id: [1; 16],
            session_id: [2; 16],
        },
        name: String::new(),
        region: String::new(),
    });
    let mut first = Some(UdpSocket::from_std(retired));
    let socket = fresh_socket(|| match first.take() {
        Some(socket) => Ok(socket),
        None => UdpSocket::bind((Ipv4Addr::LOCALHOST, 0).into()),
    })
    .unwrap();
    assert_ne!(socket.local_addr().unwrap(), old);
}
