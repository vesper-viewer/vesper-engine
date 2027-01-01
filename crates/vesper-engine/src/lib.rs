// SPDX-License-Identifier: MPL-2.0
//! Exchanges nearby chat and instant messages with a simulator.
//! The engine has no user interface and requests no world detail, except about an outfit on
//! request. With the `sitting` or `outfit` feature it has each region report the avatar herself.
//! Friend pictures load only on explicit request.
//!
//! Each [`Client`] is one avatar. Logging in returns who it is. Everything after that arrives, in
//! order, on the receiver made with the client.

const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

mod client;
mod clock;
#[cfg(feature = "conferences")]
mod conference;
#[cfg(all(
    any(feature = "supervised-login", feature = "unattended-login"),
    target_os = "linux"
))]
mod device;
#[cfg(feature = "region-events")]
mod events;
#[cfg(any(
    all(feature = "supervised-login", target_os = "linux"),
    all(feature = "unattended-login", target_os = "linux"),
    all(feature = "ios-login", unix),
    feature = "region-events"
))]
mod grid;
mod inbox;
#[cfg(any(
    all(feature = "ios-login", unix),
    all(
        feature = "ios-login-proof",
        any(target_os = "linux", target_os = "macos")
    )
))]
mod ios;
#[cfg(all(
    feature = "ios-login-proof",
    any(target_os = "linux", target_os = "macos")
))]
pub use ios::ios_login_proof;
#[cfg(all(feature = "ios-login", unix))]
pub use ios::{IOS_CHANNEL, IosLogin};
mod login;
mod logout;
#[cfg(feature = "nearby-avatars")]
mod nearby;
#[cfg(feature = "outfit")]
mod outfit;

#[cfg(all(feature = "supervised-login", target_os = "linux"))]
pub mod supervised;
#[cfg(all(feature = "unattended-login", target_os = "linux"))]
pub mod unattended;

#[cfg(feature = "conferences")]
pub use client::ConferenceError;
#[cfg(feature = "outfit")]
pub use client::OutfitError;
#[cfg(feature = "sitting")]
pub use client::SitError;
#[cfg(feature = "region-events")]
pub use client::TeleportError;
#[cfg(feature = "display-names")]
pub use client::{AvatarName, DisplayName, NameError};
pub use client::{
    Client, Conversation, Event, Heard, Person, PictureError, Profile, ProfileError, SendError,
    Speaker, SpeakerKind, Visit, Volume,
};
#[cfg(feature = "conferences")]
pub use conference::{ConferenceEvent, ConferenceNews, JoinError, MemberReport};
pub use inbox::Friend;
#[cfg(feature = "chat-rehearsal")]
pub use login::Fixture;
pub use login::{Credentials, LoginError, VIEWER_CHANNEL, VIEWER_VERSION, rehearse_login};
#[cfg(feature = "nearby-avatars")]
pub use nearby::{Nearby, NearbyAvatar, NearbyEvent, Position};
#[cfg(feature = "outfit")]
pub use outfit::{Evidence, Outfit, Piece, PieceState, Worn};
pub use uuid::Uuid;
#[cfg(any(feature = "sitting", feature = "outfit"))]
pub use vesper_proto::AvatarReports;
#[cfg(feature = "region-events")]
pub use vesper_proto::TeleportFailure;
pub use vesper_proto::{CloseReason, SendId};
#[cfg(feature = "sitting")]
pub use vesper_proto::{Seated, SitFailure};
