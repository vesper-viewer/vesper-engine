// SPDX-License-Identifier: MPL-2.0
use super::{Client, Event, InternalSend, Message, SendId, Uuid, lock};
use std::{
    sync::{
        Arc,
        mpsc::{Sender, channel},
    },
    thread,
    time::Duration,
};

const MAX_PENDING: usize = 4;
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureError {
    NotActive,
    NotFriend,
    Busy,
    Unavailable,
}

impl std::fmt::Display for PictureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotActive => "the friend list is not active",
            Self::NotFriend => "the avatar is not on the friend list",
            Self::Busy => "a picture request is already pending or all slots are busy",
            Self::Unavailable => "the picture is unavailable",
        })
    }
}

impl std::error::Error for PictureError {}

pub(super) struct Pending {
    pub request: SendId,
    pub reply: Option<Sender<Uuid>>,
}

impl Client {
    /// Request a picture only while this friend is visible. Keep the placeholder until
    /// the matching event. Each client has four slots. Logout discards results,
    /// but transfers in progress keep their slots until they finish or time out.
    pub fn request_friend_picture(&self, avatar: Uuid) -> Result<SendId, PictureError> {
        let mut state = lock(&self.state);
        let agent = state.link.as_ref().ok_or(PictureError::NotActive)?.agent;
        if state.inbox.request.is_none() {
            return Err(PictureError::NotActive);
        }
        if !state.inbox.contains(avatar) {
            return Err(PictureError::NotFriend);
        }
        if state.picture_workers >= MAX_PENDING || state.pictures.contains_key(&avatar) {
            return Err(PictureError::Busy);
        }
        let source = state
            .inbox
            .picture_source()
            .ok_or(PictureError::Unavailable)?;
        let (reply, metadata) = channel();
        let request = state
            .send(Message::AvatarPropertiesRequest {
                agent,
                avatar_id: avatar.into_bytes(),
            })
            .map_err(|_| PictureError::NotActive)?;
        state.internal.insert(request, InternalSend::Silent);
        state.pictures.insert(
            avatar,
            Pending {
                request,
                reply: Some(reply),
            },
        );
        let shared = Arc::downgrade(&self.state);
        state.picture_workers += 1;
        let worker = thread::Builder::new().spawn(move || {
            let current = || {
                shared.upgrade().is_some_and(|s| {
                    lock(&s)
                        .pictures
                        .get(&avatar)
                        .is_some_and(|p| p.request == request)
                })
            };
            let image = metadata
                .recv_timeout(REPLY_TIMEOUT)
                .ok()
                .and_then(|id| source.load(id, current));
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let mut state = lock(&shared);
            state.picture_workers -= 1;
            if state
                .pictures
                .get(&avatar)
                .is_some_and(|p| p.request == request)
            {
                state.pictures.remove(&avatar);
                _ = state.events.send(Event::FriendPicture {
                    request,
                    avatar,
                    image,
                });
            }
        });
        state.flush_and_wake();
        if worker.is_err() {
            state.picture_workers -= 1;
            state.pictures.remove(&avatar);
            return Err(PictureError::Unavailable);
        }
        Ok(request)
    }
}
