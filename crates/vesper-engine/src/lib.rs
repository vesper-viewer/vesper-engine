// SPDX-License-Identifier: MPL-2.0
//! Exchanges nearby chat and instant messages on a local OpenSimulator region.
//! The engine has no user interface and requests no textures or other world detail.
//!
//! Each [`Client`] is one avatar. Logging in returns who it is. Everything after that arrives, in
//! order, on the receiver made with the client.

const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

mod client;
mod clock;
mod inbox;
mod login;
mod logout;

#[cfg(all(feature = "supervised-login", target_os = "linux"))]
pub mod supervised;

pub use client::{
    Client, Conversation, Event, Person, Profile, ProfileError, SendError, Speaker, SpeakerKind,
};
pub use inbox::Friend;
#[cfg(feature = "chat-rehearsal")]
pub use login::Fixture;
pub use login::{Credentials, LoginError, VIEWER_CHANNEL, VIEWER_VERSION, rehearse_login};
pub use uuid::Uuid;
pub use vesper_proto::{CloseReason, SendId};
