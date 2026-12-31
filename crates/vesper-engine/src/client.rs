// SPDX-License-Identifier: MPL-2.0
#[cfg(feature = "conferences")]
mod conferences;
#[cfg(test)]
mod crash_tests;
#[cfg(test)]
mod loudness_tests;
mod names;
#[cfg(feature = "nearby-avatars")]
mod nearby;
#[cfg(feature = "outfit")]
mod outfit;
mod picture;
#[cfg(feature = "region-events")]
mod region_events;
#[cfg(feature = "sitting")]
mod sit;
#[cfg(all(
    test,
    feature = "display-names",
    feature = "region-events",
    feature = "unattended-login",
    target_os = "linux"
))]
pub(crate) use names::tests as name_tests;
#[cfg(all(
    test,
    feature = "nearby-avatars",
    feature = "region-events",
    feature = "unattended-login",
    target_os = "linux"
))]
pub(crate) use nearby::tests as nearby_tests;
#[cfg(all(
    test,
    feature = "outfit",
    feature = "region-events",
    feature = "unattended-login",
    target_os = "linux"
))]
pub(crate) use outfit::tests as outfit_tests;
#[cfg(all(
    test,
    feature = "sitting",
    feature = "unattended-login",
    target_os = "linux"
))]
pub(crate) use sit::tests as sit_tests;
#[cfg(all(
    test,
    feature = "region-events",
    feature = "unattended-login",
    target_os = "linux"
))]
pub(crate) use teleport::tests as teleport_tests;
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
pub(crate) mod support;
#[cfg(feature = "region-events")]
mod teleport;
#[cfg(feature = "conferences")]
pub use conferences::ConferenceError;
#[cfg(feature = "display-names")]
pub use names::{AvatarName, DisplayName, NameError};
#[cfg(feature = "outfit")]
pub use outfit::OutfitError;
pub use picture::PictureError;
#[cfg(feature = "sitting")]
pub use sit::SitError;
#[cfg(feature = "region-events")]
pub use teleport::TeleportError;

#[cfg(all(feature = "unattended-login", target_os = "linux"))]
use crate::unattended;
use crate::{
    Friend, clock,
    inbox::Inbox,
    login::{self, Credentials, Grant, LoginError},
};
use mio::{Interest, Poll, Registry, Token, Waker, net::UdpSocket};
use std::{
    collections::{BTreeMap, HashMap},
    io,
    net::{Ipv4Addr, SocketAddr},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::Duration,
};
use uuid::Uuid;
use vesper_proto::{
    AgentData, AvatarProperties, CircuitId, CloseReason, Estate, InstantMessage, Message, Outcomes,
    SendId, Session, SessionError,
};

/// The simulator cuts longer text. A terminating zero takes the last of 1024 bytes.
const MAX_TEXT: usize = 1023;
const MAX_DATAGRAM: usize = u16::MAX as usize;

const WHISPER: u8 = 0;
const SAY: u8 = 1;
const SHOUT: u8 = 2;
const START_TYPING: u8 = 4;
const STOP_TYPING: u8 = 5;

const FULLY_AUDIBLE: u8 = 1;

const FROM_AVATAR: u8 = 1;
const FROM_OBJECT: u8 = 2;

const IM_FROM_AVATAR: u8 = 0;
const IM_FROM_OBJECT: u8 = 19;
const IM_AUTOMATIC_REPLY: u8 = 20;
const IM_START_TYPING: u8 = 41;
const IM_STOP_TYPING: u8 = 42;

/// `Debug` hides who it is.
#[derive(Clone, PartialEq, Eq)]
pub struct Person {
    pub id: Uuid,
    pub name: String,
}

impl std::fmt::Debug for Person {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Person([hidden])")
    }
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

/// How loudly nearby chat was spoken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Volume {
    Whisper,
    Say,
    Shout,
    /// Any other kind, such as an object's message to its owner, and any unknown one.
    Other,
}

/// One stay of the avatar in one region, from arriving to leaving. Coming back is another visit,
/// because the people there may have changed. So is the next login. No region or avatar can be
/// told from it.
///
/// Get one from [`Heard::visit`] or [`Client::visit`] and pass it to [`Client::send_in`]. The
/// default is over from the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Visit {
    client: u64,
    circuit: CircuitId,
}

/// How a line of nearby chat reached the avatar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heard {
    pub volume: Volume,
    /// True only if the region said the avatar could fully hear it. An unknown answer is false.
    pub fully: bool,
    /// Where the line was heard. An answer through [`Client::send_in`] is said there or not at all.
    /// Everyone within earshot hears it, as with any nearby chat.
    pub visit: Visit,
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
    /// Replace the roster. None means the grid supplied no usable list.
    Friends(Option<Vec<Friend>>),
    /// Replace the entry with this ID. Names need not be unique.
    FriendChanged(Friend),
    /// On-demand JPEG, JPEG 2000 codestream or JP2, at most 2 MiB. None means unavailable.
    /// Discard on logout and match both IDs before displaying a result.
    FriendPicture {
        request: SendId,
        avatar: Uuid,
        image: Option<Vec<u8>>,
    },
    /// A stored IM. The timestamp is Unix seconds, or zero if unspecified.
    OfflineMessage {
        from: Speaker,
        text: String,
        timestamp: u32,
    },
    /// The simulator did not acknowledge the offline request. Some messages may still arrive.
    OfflineRequestUnconfirmed,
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
        /// How nearby chat reached the avatar. None for an instant message.
        heard: Option<Heard>,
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
    /// The one result of a [`Client::teleport`], in less than 30 seconds. On success it names the
    /// region the avatar is in now. Otherwise the avatar stays where it was, unless
    /// [`Event::Closed`] follows.
    #[cfg(feature = "region-events")]
    Teleported {
        request: SendId,
        result: Result<String, vesper_proto::TeleportFailure>,
    },
    /// The one result of a [`Client::sit`], within ten seconds.
    #[cfg(feature = "sitting")]
    Sat {
        request: SendId,
        result: Result<vesper_proto::Seated, vesper_proto::SitFailure>,
    },
    /// The avatar no longer sits where the last successful [`Event::Sat`] put it. It may sit
    /// elsewhere. A teleport stands the avatar up when the region is asked, so this can come
    /// before a teleport that then fails. Arriving in another region ends the seat too, with or
    /// without this event.
    #[cfg(feature = "sitting")]
    Stood,
    /// The one answer to a [`Client::request_display_name`].
    #[cfg(feature = "display-names")]
    DisplayName {
        request: SendId,
        result: Result<AvatarName, NameError>,
    },
    /// News about a conference, a private chat with several people. It needs
    /// [`Client::listen_for_region_events`]. A teleport keeps the avatar in its conferences.
    /// [`Event::Closed`] ends them all without further news, so a later login needs new
    /// invitations.
    #[cfg(feature = "conferences")]
    Conference(crate::ConferenceEvent),
    /// Someone else came to the avatar's region or left it. The first ones after
    /// [`Event::Active`] name those who were there already. The list starts over, without a
    /// [`Left`](crate::NearbyEvent::Left) for anyone, when a teleport moves the avatar to another
    /// region and when the session ends.
    #[cfg(feature = "nearby-avatars")]
    Nearby(crate::NearbyEvent),
    /// The one result of a [`Client::check_outfit`] or [`Client::wear_missing`].
    #[cfg(feature = "outfit")]
    Outfit {
        request: SendId,
        outfit: crate::Outfit,
    },
    /// The session ended, and every send has had its outcome. The client can log in again, unless
    /// the engine itself failed. The reason is then [`CloseReason::TimedOut`], or
    /// [`CloseReason::LogoutUnconfirmed`] after a logout request, and only a new [`Client`] can
    /// log in. The grid may still count the avatar as online and refuse the first attempt.
    Closed(CloseReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// Sending works only between [`Event::Active`] and logout, and not while a teleport moves
    /// the avatar between regions.
    NotActive,
    /// Only from [`Client::send_in`]. The avatar has left the region the text was meant for, or
    /// that session has ended. Nothing was sent, and no later attempt with this visit can succeed.
    LeftRegion,
    /// The text takes more than 1023 bytes as UTF-8.
    TooLong,
    /// The text contains a zero character.
    InvalidText,
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotActive => "not in a region",
            Self::LeftRegion => "no longer in that region",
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
    state: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    owed: Arc<Mutex<Owed>>,
}

impl Shared {
    fn discard(&self) {
        drop(self.replace_damaged(self.state.lock().unwrap_or_else(PoisonError::into_inner)));
    }

    fn replace_damaged<'a>(&self, mut state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        let replacement = State {
            crashed: true,
            ..State::new(Arc::clone(&self.owed))
        };
        let damaged = std::mem::replace(&mut *state, replacement);
        if let Some(link) = &damaged.link {
            _ = link.waker.wake();
        }
        self.state.clear_poison();
        lock_owed(&self.owed).close(None);
        state
    }
}

#[derive(Clone, Copy)]
enum SendKind {
    Message,
    Silent,
    OfflineRequest,
    #[cfg(feature = "region-events")]
    Teleport,
    #[cfg(feature = "sitting")]
    Sit,
}

struct Owed {
    sends: Outcomes<SendKind>,
    profile: Option<PendingProfile>,
    #[cfg(feature = "display-names")]
    names: BTreeMap<SendId, names::PendingName>,
    #[cfg(feature = "conferences")]
    joining: std::collections::BTreeSet<Uuid>,
    /// What to report if this ends early.
    #[cfg(feature = "outfit")]
    outfit: Option<(SendId, crate::Outfit)>,
    events: Sender<Event>,
}

impl Owed {
    fn settle(&mut self, id: SendId, acknowledged: bool) {
        let Some(kind) = self.sends.settle(id) else {
            return;
        };
        if !acknowledged && self.profile.as_ref().is_some_and(|p| p.request == id) {
            self.finish_profile(Err(ProfileError::Unavailable));
        }
        self.report(id, kind, acknowledged);
    }

    fn report(&self, id: SendId, kind: SendKind, acknowledged: bool) {
        _ = self.events.send(match (kind, acknowledged) {
            (SendKind::Message, true) => Event::Acknowledged(id),
            (SendKind::Message, false) => Event::Unconfirmed(id),
            (SendKind::OfflineRequest, false) => Event::OfflineRequestUnconfirmed,
            (SendKind::OfflineRequest, true) | (SendKind::Silent, _) => return,
            #[cfg(feature = "region-events")]
            (SendKind::Teleport, _) => Event::Teleported {
                request: id,
                result: Err(vesper_proto::TeleportFailure::Closed),
            },
            #[cfg(feature = "sitting")]
            (SendKind::Sit, _) => Event::Sat {
                request: id,
                result: Err(vesper_proto::SitFailure::Interrupted),
            },
        });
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

    fn close(&mut self, reason: Option<CloseReason>) {
        let Some((unsettled, reason)) = self.sends.close(reason) else {
            return;
        };
        for (id, kind) in unsettled {
            self.report(id, kind, false);
        }
        self.end_requests();
        _ = self.events.send(Event::Closed(reason));
    }

    fn end_requests(&mut self) {
        self.finish_profile(Err(ProfileError::Closed));
        #[cfg(feature = "display-names")]
        self.answer_names(|_| Some(Err(NameError::Closed)));
        #[cfg(feature = "conferences")]
        self.stop_joining();
        #[cfg(feature = "outfit")]
        self.interrupt_outfit();
    }

    fn expire(&mut self, now: Duration) {
        if self.deadline().is_none_or(|deadline| deadline > now) {
            return;
        }
        if self.profile.as_ref().is_some_and(|p| p.deadline <= now) {
            self.finish_profile(Err(ProfileError::Unavailable));
        }
        #[cfg(feature = "display-names")]
        self.answer_names(|name| (name.deadline <= now).then_some(Err(NameError::Unavailable)));
    }

    fn deadline(&self) -> Option<Duration> {
        let profile = self.profile.as_ref().map(|p| p.deadline);
        #[cfg(feature = "display-names")]
        let name = self.names.first_key_value().map(|(_, name)| name.deadline);
        #[cfg(not(feature = "display-names"))]
        let name = None;
        profile.into_iter().chain(name).min()
    }
}

/// Every client numbers its circuits from one, so a [`Visit`] also names its client.
static CLIENTS: AtomicU64 = AtomicU64::new(1);

struct State {
    session: Session,
    number: u64,
    inbox: Inbox,
    link: Option<Link>,
    owed: Arc<Mutex<Owed>>,
    pictures: HashMap<Uuid, picture::Pending>,
    // Logout clears recipients, but an HTTP transfer may still be running.
    picture_workers: usize,
    events: Sender<Event>,
    crashed: bool,
    #[cfg(feature = "region-events")]
    listens: bool,
    #[cfg(feature = "region-events")]
    next_listener: Option<region_events::Listener>,
    #[cfg(feature = "conferences")]
    conferences: Option<crate::conference::Conferences>,
    #[cfg(feature = "outfit")]
    outfit: Option<outfit::Request>,
    #[cfg(test)]
    crash: Option<Crash>,
    #[cfg(all(test, feature = "region-events"))]
    region_events: Vec<(String, Option<String>)>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
enum Crash {
    Unlocked,
    BeforeFlush,
    #[cfg(feature = "region-events")]
    Listener,
    #[cfg(feature = "region-events")]
    ListenerUnlocked,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Local,
    #[cfg(feature = "chat-rehearsal")]
    Rehearsal,
    #[cfg(any(
        all(feature = "supervised-chat", target_os = "linux"),
        all(feature = "unattended-login", target_os = "linux"),
        all(feature = "ios-login", unix)
    ))]
    Grid,
}

struct Link {
    lines: Vec<Line>,
    #[cfg_attr(not(feature = "region-events"), expect(dead_code))]
    registry: Registry,
    waker: Arc<Waker>,
    agent: AgentData,
    name: String,
    mode: Mode,
}

/// What belongs to one region. A teleport holds two until the avatar arrives.
struct Line {
    circuit: CircuitId,
    socket: UdpSocket,
    simulator: SocketAddr,
    #[cfg(feature = "region-events")]
    listener: Option<region_events::Listener>,
    /// Where names and pictures come from once the avatar arrives.
    #[cfg(feature = "region-events")]
    services: Option<crate::inbox::Services>,
    #[cfg(feature = "nearby-avatars")]
    crowd: crate::nearby::Crowd,
    #[cfg(feature = "outfit")]
    wardrobe: crate::outfit::Wardrobe,
}

impl Link {
    fn instant_message(&self, to: Uuid, id: Uuid, dialog: u8, text: &str) -> InstantMessage {
        InstantMessage {
            agent: self.agent,
            from_group: false,
            to_agent_id: to.into_bytes(),
            parent_estate_id: 0,
            region_id: [0; 16],
            position: [0.0; 3],
            offline: 0,
            dialog,
            id: id.into_bytes(),
            timestamp: 0,
            from_agent_name: self.name.clone(),
            message: text.to_owned(),
            binary_bucket: Vec::new(),
            estate: Some(Estate {
                estate_id: 0,
                metadata: Some(Vec::new()),
            }),
        }
    }

    fn line(&self, circuit: CircuitId) -> Option<&Line> {
        self.lines.iter().find(|line| line.circuit == circuit)
    }

    fn receive(&self, buffer: &mut [u8]) -> Option<(CircuitId, usize)> {
        self.lines
            .iter()
            .find_map(|line| Some((line.circuit, line.receive(buffer)?)))
    }
}

impl Line {
    fn receive(&self, buffer: &mut [u8]) -> Option<usize> {
        loop {
            match self.socket.recv_from(buffer) {
                Ok((length, source)) if source == self.simulator => return Some(length),
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::ConnectionRefused
                    ) => {}
                Err(_) => return None,
            }
        }
    }
}

impl Client {
    /// Read events continuously until closure. The queue has no size limit and skips no events.
    pub fn new() -> (Self, Receiver<Event>) {
        let (events, receiver) = channel();
        let owed = Arc::new(Mutex::new(Owed {
            sends: Outcomes::default(),
            profile: None,
            #[cfg(feature = "display-names")]
            names: BTreeMap::new(),
            #[cfg(feature = "conferences")]
            joining: Default::default(),
            #[cfg(feature = "outfit")]
            outfit: None,
            events,
        }));
        let state = Arc::new(Shared {
            state: Mutex::new(State::new(Arc::clone(&owed))),
            owed,
        });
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
        self.enter(
            Mode::Local,
            || false,
            || {
                let grant = login::request(url, &credentials, || {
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
                grant
            },
        )
        .map(|(person, _)| person)
    }

    /// Sign in from a physical iPhone to the fixed Second Life service.
    /// Pass the app-specific 16-byte digest, never the vendor UUID. Use
    /// Resident as the last name for a single username. Call off the UI
    /// thread. The prompt can supply one six-digit code or return Cancelled.
    /// Use [`Self::log_out`] to cancel even while the prompt is open.
    #[cfg(all(feature = "ios-login", unix))]
    pub fn log_in_ios(
        &self,
        credentials: Credentials,
        id0: [u8; 16],
        prompt: impl FnOnce() -> Result<String, LoginError>,
    ) -> Result<Person, LoginError> {
        self.log_in_ios_with_trust(credentials, id0, None, prompt)
            .map(|login| login.person)
    }

    /// Submit only a grant saved for this account, grid and device. A challenge always
    /// requires a fresh code. Discard new trust unless opted in and still active.
    #[cfg(all(feature = "ios-login", unix))]
    pub fn log_in_ios_with_trust(
        &self,
        credentials: Credentials,
        id0: [u8; 16],
        remembered: Option<&str>,
        prompt: impl FnOnce() -> Result<String, LoginError>,
    ) -> Result<crate::IosLogin, LoginError> {
        if !cfg!(all(
            target_os = "ios",
            target_arch = "aarch64",
            target_abi = ""
        )) {
            return Err(LoginError::Request(
                "iPhone sign-in requires a physical device".into(),
            ));
        }
        self.ios_login(
            credentials,
            crate::ios::Route::Device(id0),
            remembered,
            prompt,
        )
    }

    /// Synthetic inputs only. Uses the host's HTTPS trust on IPv4 loopback.
    #[cfg(all(
        feature = "ios-login-fixture",
        any(
            target_os = "linux",
            target_os = "macos",
            all(target_os = "ios", target_abi = "sim")
        )
    ))]
    pub fn log_in_ios_fixture(
        &self,
        port: u16,
        credentials: Credentials,
        remembered: Option<&str>,
        prompt: impl FnOnce() -> Result<String, LoginError>,
    ) -> Result<crate::IosLogin, LoginError> {
        self.ios_login(
            credentials,
            crate::ios::Route::Fixture(port),
            remembered,
            prompt,
        )
    }

    #[cfg(all(feature = "ios-login", unix))]
    fn ios_login(
        &self,
        credentials: Credentials,
        route: crate::ios::Route,
        remembered: Option<&str>,
        prompt: impl FnOnce() -> Result<String, LoginError>,
    ) -> Result<crate::IosLogin, LoginError> {
        let (person, new_trust) = self.enter(
            Mode::Grid,
            || false,
            || {
                let agent = login::agent("https")?;
                crate::ios::authenticate(
                    credentials,
                    route,
                    remembered,
                    || lock(&self.state).session.can_answer_challenge(),
                    prompt,
                    |endpoint, request| login::submit(&agent, endpoint, request, true),
                )
            },
        )?;
        Ok(crate::IosLogin { person, new_trust })
    }

    /// Sign in with nobody at the keyboard. Terms and notices that the login server requires
    /// are accepted and reported. Call this off the UI thread, because each of up to three
    /// requests can block for a minute. [`Event::Active`] or [`Event::Closed`] follows.
    /// [`Self::log_out`] cancels as it does for [`Self::log_in`].
    #[cfg(all(feature = "unattended-login", target_os = "linux"))]
    pub fn log_in_unattended(
        &self,
        destination: unattended::Destination<'_>,
        login: &unattended::Login,
    ) -> Result<unattended::SignedIn, unattended::Refused> {
        let mut accepted = unattended::Accepted::default();
        let result = if lock(&self.state).crashed {
            Err(unattended::Refusal::ClientFailed)
        } else {
            self.enter(
                Mode::Grid,
                || false,
                || {
                    unattended::authenticate(
                        &unattended::Route::to(destination)?,
                        login,
                        || lock(&self.state).session.can_answer_challenge(),
                        login::exchange,
                        &mut accepted,
                    )
                },
            )
        };
        match result {
            Ok((person, _)) => Ok(unattended::SignedIn { person, accepted }),
            Err(reason) => Err(unattended::Refused { reason, accepted }),
        }
    }

    /// Enter a disposable loopback region for the interactive chat rehearsal.
    /// Cancellation during login closes a late grant without enabling chat.
    #[cfg(feature = "chat-rehearsal")]
    pub fn rehearse_chat(
        &self,
        fixture: login::Fixture,
        credentials: Credentials,
        cancelled: impl Fn() -> bool,
        prompt: impl FnOnce() -> Result<String, LoginError>,
    ) -> Result<Person, LoginError> {
        self.enter(Mode::Rehearsal, &cancelled, || {
            login::fixture_login(
                fixture,
                credentials,
                || cancelled() || !lock(&self.state).session.can_answer_challenge(),
                prompt,
            )
        })
        .map(|(person, _)| person)
    }

    #[cfg(all(feature = "supervised-chat", target_os = "linux"))]
    pub(crate) fn enter_supervised(
        &self,
        peer: Uuid,
        cancelled: impl Fn() -> bool,
        authorize: impl FnOnce() -> Result<Grant, &'static str>,
    ) -> Result<Person, &'static str> {
        let mode = Mode::Grid;
        let transport = open_socket(mode)
            .map_err(|_| "Could not prepare the simulator connection. Nothing sent.")?;
        let grant = authorize()?;
        let Ok(transport) = transport.connect_grid(grant.simulator.into()) else {
            return Err(if crate::logout::immediate_logout(grant).unwrap_or(false) {
                "Could not enter the region. Logout confirmed."
            } else {
                "Login accepted. Logout unconfirmed. Check account status before any further attempt."
            });
        };
        let cancelled = cancelled() || peer.as_bytes() == &grant.pass.agent.agent_id;
        lock(&self.state).session.start_login().expect("new client");
        Ok(self
            .activate(
                mode,
                grant,
                transport,
                cancelled,
                #[cfg(feature = "region-events")]
                None,
            )
            .0)
    }

    fn enter<E: From<LoginError>>(
        &self,
        mode: Mode,
        cancelled: impl Fn() -> bool,
        request: impl FnOnce() -> Result<Grant, E>,
    ) -> Result<(Person, Option<String>), E> {
        #[cfg(feature = "region-events")]
        let listener = self.listener().map_err(LoginError::Socket)?;
        {
            let mut state = lock(&self.state);
            if state.crashed {
                return Err(LoginError::Request(
                    "the last session failed, use a new client".into(),
                )
                .into());
            }
            state.session.start_login().map_err(|_| LoginError::Busy)?;
        }
        match connect(mode, request) {
            Ok((grant, transport)) => Ok(self.activate(
                mode,
                grant,
                transport,
                cancelled(),
                #[cfg(feature = "region-events")]
                listener,
            )),
            Err(error) => {
                lock(&self.state)
                    .session
                    .login_failed()
                    .expect("login was started");
                Err(error)
            }
        }
    }

    fn activate(
        &self,
        mode: Mode,
        grant: Grant,
        Transport {
            socket,
            registry,
            start,
            waker,
        }: Transport,
        cancelled: bool,
        #[cfg(feature = "region-events")] listener: Option<region_events::Listener>,
    ) -> (Person, Option<String>) {
        let mut state = lock(&self.state);
        let person = Person {
            id: Uuid::from_bytes(grant.pass.agent.agent_id),
            name: grant.name,
        };
        state.inbox = grant.inbox;
        if cancelled {
            state.session.log_out(clock::now());
        }
        let wanted = state.session.can_answer_challenge();
        let new_trust = grant.new_trust.filter(|_| wanted);
        lock_owed(&state.owed).sends.open(!wanted);
        let now = clock::now();
        let agent = grant.pass.agent;
        if mode == Mode::Local {
            state.session.login_succeeded(grant.pass, now)
        } else {
            state.session.login_succeeded_with_cleanup(grant.pass, now)
        }
        .expect("login was started");
        let circuit = state.session.circuit().expect("login succeeded");
        #[cfg(feature = "region-events")]
        let listener = listener
            .filter(|_| wanted)
            .zip(state.inbox.event_source())
            .and_then(|(listener, source)| listener.start(&self.state, circuit, source));
        #[cfg(feature = "conferences")]
        {
            state.conferences = listener
                .is_some()
                .then(|| crate::conference::Conferences::new(person.id));
        }
        state.link = Some(Link {
            lines: vec![Line {
                circuit,
                socket,
                simulator: grant.simulator.into(),
                #[cfg(feature = "region-events")]
                listener,
                #[cfg(feature = "region-events")]
                services: None,
                #[cfg(feature = "nearby-avatars")]
                crowd: crate::nearby::Crowd::new(person.id),
                #[cfg(feature = "outfit")]
                wardrobe: crate::outfit::Wardrobe::new(person.id),
            }],
            registry,
            waker,
            agent,
            name: person.name.clone(),
            mode,
        });
        state.flush();
        start
            .send(Arc::clone(&self.state))
            .expect("network worker waiting");
        (person, new_trust)
    }

    /// Sends text once. Exactly one [`Event::Acknowledged`] or [`Event::Unconfirmed`] with this ID
    /// follows. Show the text when this returns, because it never comes back as an event.
    ///
    /// Nearby text goes to whichever region the avatar is in now. To answer someone, use
    /// [`send_in`](Self::send_in).
    pub fn send(&self, to: Conversation, text: &str) -> Result<SendId, SendError> {
        if text.len() > MAX_TEXT {
            return Err(SendError::TooLong);
        }
        let mut state = lock(&self.state);
        let id = match to {
            Conversation::Nearby => state.send_chat(SAY, text, SendKind::Message, None),
            Conversation::Im(peer) => state.send_im(peer, IM_FROM_AVATAR, text, SendKind::Message),
        }?;
        state.flush_and_wake();
        Ok(id)
    }

    /// Like [`send`](Self::send) with [`Conversation::Nearby`], but only if the avatar is still on
    /// this visit. Otherwise nothing is sent.
    ///
    /// - [`SendError::LeftRegion`] is final. She has left, even if she has come back since.
    /// - [`SendError::NotActive`] can change while a teleport is moving her, because it may still
    ///   fail. Try again after its result. During logout it does not change until
    ///   [`Event::Closed`], so drop the text.
    ///
    /// The engine never holds text back for later. Accepted text is already on its way to that
    /// region and no other. If she leaves before the region confirms it, it becomes
    /// [`Event::Unconfirmed`]. Name the same visit for each part of a long answer.
    pub fn send_in(&self, visit: Visit, text: &str) -> Result<SendId, SendError> {
        if text.len() > MAX_TEXT {
            return Err(SendError::TooLong);
        }
        let mut state = lock(&self.state);
        let id = state.send_chat(SAY, text, SendKind::Message, Some(visit))?;
        state.flush_and_wake();
        Ok(id)
    }

    /// The visit the avatar is on, to say something nearby that answers nobody. None before
    /// [`Event::Active`] and once logout begins. During a teleport it is the one she is leaving,
    /// until she arrives. If that region closes the connection first, it is none until then.
    pub fn visit(&self) -> Option<Visit> {
        let state = lock(&self.state);
        let circuit = state.session.residence()?;
        Some(state.visit_on(circuit))
    }

    /// Call after each [`Event::Active`] to receive [`Event::Friends`], subsequent
    /// changes and stored IMs. Repeated calls during the session have no effect.
    /// Discard the roster on [`Event::Closed`]. Display names are best effort.
    pub fn start_inbox(&self) -> Result<(), SendError> {
        let mut state = lock(&self.state);
        let agent = state.link.as_ref().ok_or(SendError::NotActive)?.agent;
        if state.inbox.request.is_some() {
            return Ok(());
        }
        let request = state.send(
            Message::RetrieveInstantMessages(agent),
            SendKind::OfflineRequest,
        )?;
        state.inbox.request = Some(request);
        let friends = state.inbox.snapshot();
        let ids: Vec<_> = friends.iter().flatten().map(|friend| friend.id).collect();
        _ = state.events.send(Event::Friends(friends));
        state.inbox.names.unanswered_friends = (!ids.is_empty()).then_some(ids);
        state.flush_and_wake();
        Ok(())
    }

    /// Requests one avatar's profile. Each accepted request produces one [`Event::Profile`]
    /// instead of a chat acknowledgement. Selecting again supersedes the prior request.
    /// The wire identifies the avatar but cannot distinguish two replies for the same avatar.
    pub fn request_profile(&self, avatar: Uuid) -> Result<SendId, SendError> {
        let mut state = lock(&self.state);
        let agent = state.link.as_ref().ok_or(SendError::NotActive)?.agent;
        let deadline = clock::now() + crate::REQUEST_TIMEOUT;
        let request = state.send(
            Message::AvatarPropertiesRequest {
                agent,
                avatar_id: avatar.into_bytes(),
            },
            SendKind::Silent,
        )?;
        {
            let mut owed = lock_owed(&state.owed);
            owed.finish_profile(Err(ProfileError::Superseded));
            owed.profile = Some(PendingProfile {
                request,
                avatar,
                deadline,
            });
        }
        state.flush_and_wake();
        Ok(request)
    }

    /// Tells the others that the avatar started or stopped typing. It has no outcome event.
    pub fn set_typing(&self, to: Conversation, typing: bool) -> Result<(), SendError> {
        let mut state = lock(&self.state);
        match (to, typing) {
            (Conversation::Nearby, true) => {
                state.send_chat(START_TYPING, "", SendKind::Silent, None)
            }
            (Conversation::Nearby, false) => {
                state.send_chat(STOP_TYPING, "", SendKind::Silent, None)
            }
            (Conversation::Im(peer), true) => {
                state.send_im(peer, IM_START_TYPING, "typing", SendKind::Silent)
            }
            (Conversation::Im(peer), false) => {
                state.send_im(peer, IM_STOP_TYPING, "typing", SendKind::Silent)
            }
        }?;
        state.flush_and_wake();
        Ok(())
    }

    /// What the region was told about the avatar and what it has reported since she entered it, to
    /// find out why `sit` or `check_outfit` lacks evidence. None
    /// outside a region, so ask before a logout. The counts start over in the next region. It has
    /// no names, IDs or positions, and `Display` gives one line for a log.
    #[cfg(any(feature = "sitting", feature = "outfit"))]
    pub fn avatar_reports(&self) -> Option<vesper_proto::AvatarReports> {
        lock(&self.state).session.avatar_reports(clock::now())
    }

    /// Whether the current or most recent login reached automatic cleanup
    /// because region entry failed. Independent of logout confirmation.
    pub fn entry_failed(&self) -> bool {
        lock(&self.state).session.entry_failed()
    }

    /// Logs out, or cancels a login under way. The session allows up to four seconds
    /// for pending sends, then five for the logout reply.
    /// [`Event::Closed`] follows if a login had succeeded.
    pub fn log_out(&self) {
        let mut state = lock(&self.state);
        {
            let mut owed = lock_owed(&state.owed);
            owed.end_requests();
            owed.sends.log_out();
        }
        state.pictures.clear();
        state.inbox = Inbox::default();
        #[cfg(feature = "region-events")]
        state.stop_listening();
        #[cfg(feature = "conferences")]
        state.leave_conferences();
        #[cfg(feature = "outfit")]
        {
            state.outfit = None;
        }
        state.session.log_out(clock::now());
        state.flush_and_wake();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.log_out();
    }
}

fn lock(shared: &Shared) -> MutexGuard<'_, State> {
    shared
        .state
        .lock()
        .unwrap_or_else(|damaged| shared.replace_damaged(damaged.into_inner()))
}

fn lock_owed(owed: &Mutex<Owed>) -> MutexGuard<'_, Owed> {
    owed.lock().expect("nothing can fail under this lock")
}

struct Transport {
    socket: UdpSocket,
    registry: Registry,
    start: Sender<Arc<Shared>>,
    waker: Arc<Waker>,
}

fn connect<E: From<LoginError>>(
    mode: Mode,
    request: impl FnOnce() -> Result<Grant, E>,
) -> Result<(Grant, Transport), E> {
    let transport = open_socket(mode).map_err(LoginError::Socket)?;
    let grant = request()?;
    #[cfg(any(
        all(feature = "unattended-login", target_os = "linux"),
        all(feature = "ios-login", unix)
    ))]
    if mode == Mode::Grid {
        return match transport.connect_grid(grant.simulator.into()) {
            Ok(transport) => Ok((grant, transport)),
            Err(_) => Err(LoginError::Request(
                if crate::logout::immediate_logout(grant).unwrap_or(false) {
                    "region entry failed, logout confirmed"
                } else {
                    "region entry failed, logout unconfirmed"
                }
                .into(),
            )
            .into()),
        };
    }
    transport
        .socket
        .connect(SocketAddr::V4(grant.simulator))
        .map_err(LoginError::Socket)?;
    Ok((grant, transport))
}

// Profile replies identify the two avatars but carry no session ID. Keep a retired
// port out of circulation for the reply window, even if the viewer replaces Client.
static RETIRED_PORTS: Mutex<BTreeMap<u16, Duration>> = Mutex::new(BTreeMap::new());

impl Drop for Line {
    fn drop(&mut self) {
        if let Ok(address) = self.socket.local_addr() {
            let now = clock::now();
            let mut ports = RETIRED_PORTS.lock().expect("retired ports");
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
        if !retired(port) {
            return Ok(socket);
        }
        // Keep rejected candidates bound so the OS cannot offer the same port twice.
        skipped.push(socket);
    }
}

fn retired(port: u16) -> bool {
    let now = clock::now();
    RETIRED_PORTS
        .lock()
        .expect("retired ports")
        .get(&port)
        .is_some_and(|expires| *expires > now)
}

#[cfg(any(
    all(feature = "supervised-chat", target_os = "linux"),
    all(feature = "unattended-login", target_os = "linux"),
    all(feature = "ios-login", unix)
))]
impl Transport {
    fn connect_grid(mut self, simulator: SocketAddr) -> io::Result<Self> {
        let mut skipped = Vec::new();
        loop {
            self.socket.connect(simulator)?;
            if !retired(self.socket.local_addr()?.port()) {
                return Ok(self);
            }
            skipped.push(self.socket);
            self = open_socket(Mode::Grid)?;
        }
    }
}

fn new_socket(mode: Mode) -> io::Result<UdpSocket> {
    match mode {
        #[cfg(any(
            all(feature = "supervised-chat", target_os = "linux"),
            all(feature = "unattended-login", target_os = "linux"),
            all(feature = "ios-login", unix)
        ))]
        Mode::Grid => {
            use rustix::net::{AddressFamily, SocketType, ipproto};
            #[cfg(target_os = "linux")]
            let fd = {
                use rustix::net::{SocketFlags, socket_with};
                socket_with(
                    AddressFamily::INET,
                    SocketType::DGRAM,
                    SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
                    Some(ipproto::UDP),
                )?
            };
            #[cfg(not(target_os = "linux"))]
            let fd = {
                use rustix::io::{FdFlags, fcntl_setfd};
                let fd = rustix::net::socket(
                    AddressFamily::INET,
                    SocketType::DGRAM,
                    Some(ipproto::UDP),
                )?;
                fcntl_setfd(&fd, FdFlags::CLOEXEC)?;
                fd
            };
            let socket = std::net::UdpSocket::from(fd);
            #[cfg(not(target_os = "linux"))]
            socket.set_nonblocking(true)?;
            Ok(UdpSocket::from_std(socket))
        }
        _ => fresh_socket(|| UdpSocket::bind((Ipv4Addr::LOCALHOST, 0).into())),
    }
}

fn open_socket(mode: Mode) -> io::Result<Transport> {
    let poll = Poll::new()?;
    let registry = poll.registry().try_clone()?;
    let mut socket = new_socket(mode)?;
    registry.register(&mut socket, Token(0), Interest::READABLE)?;
    let waker = Arc::new(Waker::new(poll.registry(), Token(1))?);
    let kept = Arc::clone(&waker);
    let (start, ready) = channel::<Arc<Shared>>();
    thread::Builder::new().spawn(move || {
        // Linux drops a wake whose descriptor closes before the thread runs.
        let kept = kept;
        if let Ok(shared) = ready.recv()
            && catch_unwind(AssertUnwindSafe(|| run(&shared, poll, &kept))).is_err()
        {
            shared.discard();
        }
    })?;
    Ok(Transport {
        socket,
        registry,
        waker,
        start,
    })
}

/// Serves the link with this waker until the link is gone, even if a later login has another.
fn run(shared: &Arc<Shared>, mut poll: Poll, waker: &Arc<Waker>) {
    let mut ready = mio::Events::with_capacity(2);
    let mut buffer = vec![0; MAX_DATAGRAM];
    let mut deadline = clock::now();
    loop {
        if let Err(error) = poll.poll(&mut ready, Some(deadline.saturating_sub(clock::now())))
            && error.kind() != io::ErrorKind::Interrupted
        {
            panic!("waiting for the network failed: {error}");
        }
        let mut queued = 0;
        loop {
            let mut state = lock(shared);
            #[cfg(test)]
            if state.crash == Some(Crash::Unlocked) {
                drop(state);
                panic!("the test crashes the network thread");
            }
            let own = |link: &&Link| Arc::ptr_eq(&link.waker, waker);
            let Some(link) = state.link.as_ref().filter(own) else {
                return;
            };
            let now = clock::now();
            let data = link
                .receive(&mut buffer)
                .map(|(circuit, length)| (circuit, &buffer[..length]));
            let Some(next) = state.process(data, now) else {
                return;
            };
            state.start_lookup(shared);
            if data.is_none() {
                #[cfg(feature = "nearby-avatars")]
                state.expire_nearby();
                deadline = next;
                break;
            }
            // A stream of unreadable packets must not postpone a timeout indefinitely.
            queued += 1;
            if queued == 64 {
                if state.process(None, now).is_none() {
                    return;
                }
                queued = 0;
            }
        }
    }
}

impl State {
    fn new(owed: Arc<Mutex<Owed>>) -> Self {
        let events = lock_owed(&owed).events.clone();
        let mut session = Session::new();
        if cfg!(any(feature = "sitting", feature = "outfit")) {
            session.report_own_avatar();
        }
        Self {
            session,
            number: CLIENTS.fetch_add(1, Ordering::Relaxed),
            inbox: Inbox::default(),
            link: None,
            pictures: HashMap::new(),
            picture_workers: 0,
            events,
            owed,
            crashed: false,
            #[cfg(feature = "region-events")]
            listens: false,
            #[cfg(feature = "region-events")]
            next_listener: None,
            #[cfg(feature = "conferences")]
            conferences: None,
            #[cfg(feature = "outfit")]
            outfit: None,
            #[cfg(test)]
            crash: None,
            #[cfg(all(test, feature = "region-events"))]
            region_events: Vec::new(),
        }
    }

    fn process(&mut self, data: Option<(CircuitId, &[u8])>, now: Duration) -> Option<Duration> {
        if self.session.deadline()? <= now
            && !(data.is_some() && self.session.idle_timeout_due(now))
        {
            self.session.tick(now);
            #[cfg(feature = "region-events")]
            if self.session.entry_failed() {
                self.stop_listening();
                #[cfg(feature = "conferences")]
                {
                    self.conferences = None;
                }
            }
            self.flush();
            self.session.deadline()?;
        }
        lock_owed(&self.owed).expire(now);
        if let Some((circuit, bytes)) = data {
            #[cfg(feature = "outfit")]
            self.expect_refusal(circuit);
            _ = self.session.receive(circuit, bytes, now);
            #[cfg(test)]
            assert!(self.crash != Some(Crash::BeforeFlush));
            self.flush();
        }
        #[cfg(feature = "outfit")]
        let outfit = self.tend_outfit(now);
        let deadline = self.session.deadline()?;
        #[cfg(feature = "outfit")]
        let deadline = outfit.map_or(deadline, |due| due.min(deadline));
        #[cfg(feature = "conferences")]
        let deadline = self
            .expire_conferences(now)
            .map_or(deadline, |due| due.min(deadline));
        let owed = lock_owed(&self.owed).deadline();
        Some(owed.map_or(deadline, |owed| owed.min(deadline)))
    }

    #[cfg(feature = "nearby-avatars")]
    fn residence(&mut self) -> Option<&mut Line> {
        let here = self.session.residence()?;
        self.line_mut(here)
    }

    #[cfg(any(feature = "nearby-avatars", feature = "outfit"))]
    fn line_mut(&mut self, circuit: CircuitId) -> Option<&mut Line> {
        let mut lines = self.link.as_mut()?.lines.iter_mut();
        lines.find(|line| line.circuit == circuit)
    }

    fn visit_on(&self, circuit: CircuitId) -> Visit {
        Visit {
            client: self.number,
            circuit,
        }
    }

    fn send_chat(
        &mut self,
        chat_type: u8,
        text: &str,
        kind: SendKind,
        visit: Option<Visit>,
    ) -> Result<SendId, SendError> {
        let (circuit, offline) = match visit {
            None => (self.session.circuit(), SendError::NotActive),
            Some(Visit { client, circuit }) if client == self.number => {
                (Some(circuit), SendError::LeftRegion)
            }
            Some(_) => return Err(SendError::LeftRegion),
        };
        let (Some(circuit), Some(link)) = (circuit, &self.link) else {
            return Err(offline);
        };
        let message = Message::ChatFromViewer {
            agent: link.agent,
            message: text.to_owned(),
            chat_type,
            channel: 0,
        };
        self.send_on(circuit, message, kind)
    }

    fn send_im(
        &mut self,
        peer: Uuid,
        dialog: u8,
        text: &str,
        kind: SendKind,
    ) -> Result<SendId, SendError> {
        let link = self.link.as_ref().ok_or(SendError::NotActive)?;
        let me = Uuid::from_bytes(link.agent.agent_id);
        // Both sides of a conversation derive the same ID.
        let id = Uuid::from_u128(me.as_u128() ^ peer.as_u128());
        let message = Message::ImprovedInstantMessage(link.instant_message(peer, id, dialog, text));
        self.send(message, kind)
    }

    fn send(&mut self, message: Message, kind: SendKind) -> Result<SendId, SendError> {
        let circuit = self.session.circuit().ok_or(SendError::NotActive)?;
        self.send_on(circuit, message, kind)
    }

    /// The session checks the circuit as it commits the packet to it.
    fn send_on(
        &mut self,
        circuit: CircuitId,
        message: Message,
        kind: SendKind,
    ) -> Result<SendId, SendError> {
        let now = clock::now();
        let result = match self.link.as_ref().ok_or(SendError::NotActive)?.mode {
            Mode::Local => self.session.send_in(circuit, message, now),
            #[cfg(feature = "chat-rehearsal")]
            Mode::Rehearsal => self.session.send_once_in(circuit, message, now),
            #[cfg(any(
                all(feature = "supervised-chat", target_os = "linux"),
                all(feature = "unattended-login", target_os = "linux"),
                all(feature = "ios-login", unix)
            ))]
            Mode::Grid => self.session.send_once_in(circuit, message, now),
        };
        let id = result.map_err(|error| match error {
            SessionError::Packet(_) => SendError::InvalidText,
            SessionError::LeftRegion => SendError::LeftRegion,
            _ => SendError::NotActive,
        })?;
        lock_owed(&self.owed).sends.accepted(id, kind);
        Ok(id)
    }

    fn flush_and_wake(&mut self) {
        self.flush();
        if let Some(link) = &self.link {
            link.waker.wake().expect("the network thread is waiting");
        }
    }

    fn flush(&mut self) {
        if self.link.is_none() {
            return;
        }
        self.transmit();
        while let Some(event) = self.session.poll_event() {
            if let Some(event) = self.translate(event) {
                _ = self.events.send(event);
            }
        }
        #[cfg(feature = "conferences")]
        self.tend_conferences();
        #[cfg(feature = "nearby-avatars")]
        self.tell_who_is_nearby();
        if let Some(link) = &mut self.link {
            link.lines.retain(|line| self.session.holds(line.circuit));
        }
    }

    fn transmit(&mut self) {
        let Some(link) = &self.link else { return };
        while let Some((circuit, datagram)) = self.session.poll_transmit() {
            if let Some(line) = link.line(circuit) {
                _ = line.socket.send(&datagram);
            }
        }
    }

    fn translate(&mut self, event: vesper_proto::Event) -> Option<Event> {
        use vesper_proto::Event as Proto;
        match event {
            Proto::Presence {
                circuit,
                position,
                online,
                avatars,
            } => {
                self.inbox
                    .presence(avatars, (circuit, position), online, &self.events);
                None
            }
            #[cfg(feature = "nearby-avatars")]
            Proto::Locations {
                circuit,
                position,
                locations,
            } => {
                self.hear_locations(circuit, position, &locations);
                None
            }
            #[cfg(not(feature = "nearby-avatars"))]
            Proto::Locations { .. } => None,
            #[cfg(feature = "outfit")]
            Proto::Objects {
                circuit,
                position,
                report,
            } => {
                if let Some(line) = self.line_mut(circuit) {
                    line.wardrobe.hear(position, report, clock::now());
                }
                None
            }
            #[cfg(not(feature = "outfit"))]
            Proto::Objects { .. } => None,
            Proto::Active => Some(Event::Active {
                region: self.session.region().unwrap_or_default().to_owned(),
            }),
            #[cfg(feature = "region-events")]
            Proto::Teleported { request, result } => self.teleported(request, result),
            #[cfg(not(feature = "region-events"))]
            Proto::Teleported { .. } => None,
            #[cfg(feature = "sitting")]
            Proto::Sat { request, result } => {
                lock_owed(&self.owed).sends.settle(request)?;
                Some(Event::Sat { request, result })
            }
            #[cfg(feature = "sitting")]
            Proto::Stood => Some(Event::Stood),
            #[cfg(not(feature = "sitting"))]
            Proto::Sat { .. } | Proto::Stood => None,
            Proto::Acknowledged(id) => {
                lock_owed(&self.owed).settle(id, true);
                None
            }
            Proto::Unconfirmed(id) => {
                if let Some(picture) = self
                    .pictures
                    .values_mut()
                    .find(|p| p.reply.as_ref().is_some_and(|(send, _)| *send == id))
                {
                    picture.reply = None;
                }
                lock_owed(&self.owed).settle(id, false);
                None
            }
            Proto::Closed(reason) => {
                self.pictures.clear();
                self.inbox = Inbox::default();
                #[cfg(feature = "outfit")]
                {
                    self.outfit = None;
                }
                #[cfg(feature = "conferences")]
                {
                    self.conferences = None;
                }
                if let Some(link) = self.link.take() {
                    _ = link.waker.wake();
                }
                lock_owed(&self.owed).close(Some(reason));
                None
            }
            Proto::Message {
                message: Message::UuidNameReply(names),
                ..
            } => {
                for (id, first, last) in names {
                    if let Some(friend) = self.inbox.account(Uuid::from_bytes(id), first, last) {
                        _ = self.events.send(Event::FriendChanged(friend));
                    }
                }
                None
            }
            Proto::Message {
                message: Message::AvatarPropertiesReply(reply),
                ..
            } => {
                if reply.agent_id != self.link.as_ref()?.agent.agent_id {
                    return None;
                }
                let avatar = Uuid::from_bytes(reply.avatar_id);
                if let Some((_, sender)) =
                    self.pictures.get_mut(&avatar).and_then(|p| p.reply.take())
                {
                    _ = sender.send(Uuid::from_bytes(reply.image_id));
                }
                if lock_owed(&self.owed).profile.as_ref()?.avatar != avatar {
                    return None;
                }
                let result = Profile::from_reply(reply);
                lock_owed(&self.owed).finish_profile(result);
                None
            }
            #[cfg(feature = "conferences")]
            Proto::Message {
                message: Message::ImprovedInstantMessage(im),
                ..
            } if im.dialog == conferences::SAY => {
                self.conference_line(im);
                None
            }
            #[cfg(feature = "outfit")]
            Proto::Message {
                circuit,
                message: Message::AlertMessage(alert),
            } => {
                self.refused_to_attach(circuit, &alert);
                None
            }
            #[cfg(feature = "outfit")]
            Proto::Message {
                circuit,
                message:
                    Message::AvatarAppearance {
                        avatar,
                        attachments,
                    },
            } => {
                let line = self.line_mut(circuit)?;
                line.wardrobe.listed(avatar, attachments);
                None
            }
            Proto::Message { circuit, message } => self.translate_message(circuit, message),
        }
    }

    fn translate_message(&self, circuit: CircuitId, message: Message) -> Option<Event> {
        match message {
            Message::ChatFromSimulator {
                from_name,
                source_id,
                source_type,
                chat_type,
                audible,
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
                        heard: Some(Heard {
                            volume: match chat_type {
                                WHISPER => Volume::Whisper,
                                SAY => Volume::Say,
                                SHOUT => Volume::Shout,
                                _ => Volume::Other,
                            },
                            fully: audible == FULLY_AUDIBLE,
                            visit: self.visit_on(circuit),
                        }),
                    },
                })
            }
            Message::ImprovedInstantMessage(im) => {
                let link = self.link.as_ref()?;
                let me = link.agent.agent_id;
                let own = im.agent.agent_id == me;
                if link.mode != Mode::Local
                    && (im.from_group
                        || (im.to_agent_id != me && !(own && im.dialog == IM_AUTOMATIC_REPLY)))
                {
                    return None;
                }
                if im.offline == 1
                    && (im.to_agent_id != me || im.from_group || im.agent.agent_id == [0; 16])
                {
                    return None;
                }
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
                    kind: match im.dialog {
                        IM_FROM_OBJECT => SpeakerKind::Object,
                        IM_FROM_AVATAR
                            if im.offline == 0
                                && im.from_agent_name == "System"
                                && im.message.starts_with("User is not logged in. Message ") =>
                        {
                            SpeakerKind::System
                        }
                        IM_AUTOMATIC_REPLY => SpeakerKind::System,
                        _ => SpeakerKind::Avatar,
                    },
                    name: im.from_agent_name,
                };
                match im.dialog {
                    IM_FROM_AVATAR | IM_FROM_OBJECT if im.offline == 1 => {
                        Some(Event::OfflineMessage {
                            from,
                            text: im.message,
                            timestamp: im.timestamp,
                        })
                    }
                    IM_START_TYPING | IM_STOP_TYPING if im.offline == 1 => None,
                    IM_FROM_AVATAR | IM_FROM_OBJECT | IM_AUTOMATIC_REPLY => Some(Event::Message {
                        conversation,
                        from,
                        text: im.message,
                        heard: None,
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
    let Transport {
        socket,
        registry,
        start: _start,
        waker,
    } = open_socket(Mode::Local).unwrap();
    socket.connect(region.local_addr().unwrap()).unwrap();
    let mut state = lock(&client.state);
    state.session.start_login().unwrap();
    state.session.log_out(Duration::ZERO);
    lock_owed(&state.owed).sends.open(true);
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
    let circuit = state.session.circuit().unwrap();
    state.link = Some(Link {
        lines: vec![Line {
            circuit,
            socket,
            simulator: region.local_addr().unwrap(),
            #[cfg(feature = "region-events")]
            listener: None,
            #[cfg(feature = "region-events")]
            services: None,
            #[cfg(feature = "nearby-avatars")]
            crowd: crate::nearby::Crowd::new(Uuid::from_bytes(agent.agent_id)),
            #[cfg(feature = "outfit")]
            wardrobe: crate::outfit::Wardrobe::new(Uuid::from_bytes(agent.agent_id)),
        }],
        registry,
        waker,
        agent,
        name: "Ada Resident".into(),
        mode: Mode::Local,
    });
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
        state.process(Some((circuit, &late)), Duration::from_millis(5001)),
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
    drop(Line {
        circuit: CircuitId::default(),
        socket: UdpSocket::from_std(retired.try_clone().unwrap()),
        simulator: old,
        #[cfg(feature = "region-events")]
        listener: None,
        #[cfg(feature = "region-events")]
        services: None,
        #[cfg(feature = "nearby-avatars")]
        crowd: crate::nearby::Crowd::new(Uuid::nil()),
        #[cfg(feature = "outfit")]
        wardrobe: crate::outfit::Wardrobe::new(Uuid::nil()),
    });
    let mut first = Some(UdpSocket::from_std(retired));
    let socket = fresh_socket(|| match first.take() {
        Some(socket) => Ok(socket),
        None => UdpSocket::bind((Ipv4Addr::LOCALHOST, 0).into()),
    })
    .unwrap();
    assert_ne!(socket.local_addr().unwrap(), old);
}

#[cfg(any(
    all(feature = "supervised-chat", target_os = "linux"),
    all(feature = "unattended-login", target_os = "linux"),
    all(feature = "ios-login", unix)
))]
#[test]
fn chat_reserves_no_udp_port_while_waiting_for_approval() {
    let transport = open_socket(Mode::Grid).unwrap();
    assert_eq!(transport.socket.local_addr().unwrap().port(), 0);
}

#[cfg(all(test, feature = "ios-login", unix))]
#[path = "../tests/ios/client.rs"]
mod ios_tests;
